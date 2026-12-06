// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The card's files through [`nota_storage::Vfs`]: `std::fs` below the mount
//! point, with `utime` for `set_modified` (`File::set_modified` is unsupported on ESP-IDF)
//! and a directory scan that takes size and date from FatFs's `FILINFO`.

use std::ffi::CString;
use std::fs::File;
use std::io;

use esp_idf_svc::sys;
use nota_core::{LocalTime, UnixSecs};
use nota_storage::vfs::checked;
use nota_storage::{local_time_from_fat, DirEntry, DirItem, FileStat, StdVfs, Vfs};

use crate::sdcard::{self, MOUNT_POINT};

const AM_DIR: u8 = sys::AM_DIR as u8;

/// The longest name `f_readdir` reports with long file names off: 8 + 1 + 3 characters, and room.
const NAME_MAX: usize = 13;

/// One entry of [`FatVfs::scan_entries`], as `f_readdir` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FatEntry {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
    /// UTC instant of the entry's FAT time (stored as local time); `None` if never stamped.
    pub modified: Option<UnixSecs>,
    /// The raw FAT date and time fields (local time), for the log.
    pub fat_date: u16,
    pub fat_time: u16,
}

/// Files below `/sdcard`. Create it after the card is mounted; operations fail with I/O errors
/// while it is not. It cannot format and cannot leave the mount point (`StdVfs`).
#[derive(Debug, Clone)]
pub struct FatVfs {
    inner: StdVfs,
}

impl Default for FatVfs {
    fn default() -> Self {
        Self::new()
    }
}

impl FatVfs {
    pub fn new() -> FatVfs {
        FatVfs {
            inner: StdVfs::new(MOUNT_POINT),
        }
    }

    /// Free bytes of the mounted card (FatFs's cached cluster count, 0.07 ms), `None` when the
    /// query fails (no card mounted).
    pub fn free_bytes(&self) -> Option<u64> {
        sdcard::mount_usage().ok().map(|(_, free)| free)
    }

    /// Names, sizes and times of every entry of `dir` in one pass over the directory
    /// (`f_opendir`, `f_readdir`). The names and the order are those of [`Vfs::list_names`].
    /// [`Vfs::scan_dir`] on this type is the same pass without the raw FAT fields.
    pub fn scan_entries(&self, dir: &str) -> io::Result<Vec<FatEntry>> {
        let mut entries = Vec::new();
        self.walk(dir, &mut |info| entries.push(entry_from(info)))?;
        Ok(entries)
    }

    /// One `f_readdir` pass over `dir`: `each` sees the `FILINFO` of every entry in turn, so
    /// nothing is allocated per entry here.
    fn walk(&self, dir: &str, each: &mut dyn FnMut(&sys::FILINFO)) -> io::Result<()> {
        let dir = checked(dir)?;
        let drive_path =
            CString::new(format!("0:/{dir}")).map_err(|_| io::ErrorKind::InvalidInput)?;
        // SAFETY: both are plain C structures for which all-zero bytes are a valid value;
        // `f_opendir` initializes the directory object.
        let mut handle: sys::FF_DIR = unsafe { core::mem::zeroed() };
        let mut info = sys::FILINFO::default();
        // SAFETY: `handle` is a live directory object and the path is NUL-terminated.
        fat_result(unsafe { sys::f_opendir(&mut handle, drive_path.as_ptr()) })?;
        let outcome = loop {
            // SAFETY: `handle` was opened above and is closed only after this loop.
            let rc = unsafe { sys::f_readdir(&mut handle, &mut info) };
            if let Err(e) = fat_result(rc) {
                break Err(e);
            }
            if info.fname[0] == 0 {
                break Ok(());
            }
            each(&info);
        };
        // SAFETY: closes the object opened above, once.
        let closed = fat_result(unsafe { sys::f_closedir(&mut handle) });
        outcome.and(closed)
    }
}

fn fat_result(rc: sys::FRESULT) -> io::Result<()> {
    match rc {
        sys::FRESULT_FR_OK => Ok(()),
        sys::FRESULT_FR_NO_FILE | sys::FRESULT_FR_NO_PATH => Err(io::Error::new(
            io::ErrorKind::NotFound,
            "FatFs: no such path",
        )),
        other => Err(io::Error::other(format!("FatFs error {other}"))),
    }
}

fn entry_from(info: &sys::FILINFO) -> FatEntry {
    // `c_char` is `u8` on this target but `i8` elsewhere.
    #[allow(clippy::unnecessary_cast)]
    let name: Vec<u8> = info
        .fname
        .iter()
        .map(|&c| c as u8)
        .take_while(|&c| c != 0)
        .collect();
    FatEntry {
        name: String::from_utf8_lossy(&name).into_owned(),
        size: u64::from(info.fsize),
        is_dir: info.fattrib & AM_DIR != 0,
        modified: local_time_from_fat(info.fdate, info.ftime).and_then(unix_from_local),
        fat_date: info.fdate,
        fat_time: info.ftime,
    }
}

/// The UTC instant of a local wall-clock time under the process time zone, the conversion the
/// VFS layer does for `stat` (`mktime`, daylight saving decided by the rule).
pub(crate) fn unix_from_local(t: LocalTime) -> Option<UnixSecs> {
    let mut tm = sys::tm {
        tm_sec: i32::from(t.second()),
        tm_min: i32::from(t.minute()),
        tm_hour: i32::from(t.hour()),
        tm_mday: i32::from(t.day()),
        tm_mon: i32::from(t.month()) - 1,
        tm_year: i32::from(t.year()) - 1900,
        tm_isdst: -1,
        ..Default::default()
    };
    // SAFETY: `tm` is a valid, initialized structure that `mktime` normalizes in place.
    let secs = unsafe { sys::mktime(&mut tm) };
    (secs != -1).then(|| UnixSecs::new(secs))
}

impl Vfs for FatVfs {
    type File = File;

    fn list_names(&mut self, dir: &str) -> io::Result<Vec<String>> {
        self.inner.list_names(dir)
    }

    fn stat(&mut self, path: &str) -> io::Result<FileStat> {
        self.inner.stat(path)
    }

    fn visit_dir(&mut self, dir: &str, visit: &mut dyn FnMut(DirItem<'_>)) -> io::Result<()> {
        self.walk(dir, &mut |info| {
            // Without long file names (`CONFIG_FATFS_LFN_NONE`) a name is 8.3, at most 12 bytes.
            let mut name = [0_u8; NAME_MAX];
            let mut len = 0;
            for (slot, &c) in name.iter_mut().zip(info.fname.iter()) {
                if c == 0 {
                    break;
                }
                // `c_char` is `u8` on this target but `i8` elsewhere.
                #[allow(clippy::unnecessary_cast)]
                {
                    *slot = c as u8;
                }
                len += 1;
            }
            let name = String::from_utf8_lossy(&name[..len]);
            visit(DirItem {
                name: &name,
                size: u64::from(info.fsize),
                is_dir: info.fattrib & AM_DIR != 0,
                modified: local_time_from_fat(info.fdate, info.ftime).and_then(unix_from_local),
            });
        })
    }

    fn scan_dir(&mut self, dir: &str) -> io::Result<Vec<DirEntry>> {
        Ok(self
            .scan_entries(dir)?
            .into_iter()
            .map(|e| DirEntry {
                name: e.name,
                size: e.size,
                is_dir: e.is_dir,
                modified: e.modified,
            })
            .collect())
    }

    fn create_dir(&mut self, dir: &str) -> io::Result<()> {
        self.inner.create_dir(dir)
    }

    fn create_new(&mut self, path: &str) -> io::Result<File> {
        self.inner.create_new(path)
    }

    fn open_read(&mut self, path: &str) -> io::Result<File> {
        self.inner.open_read(path)
    }

    fn open_rw(&mut self, path: &str) -> io::Result<File> {
        self.inner.open_rw(path)
    }

    fn remove(&mut self, path: &str) -> io::Result<()> {
        self.inner.remove(path)
    }

    fn remove_dir(&mut self, dir: &str) -> io::Result<()> {
        self.inner.remove_dir(dir)
    }

    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        self.inner.rename(from, to)
    }

    fn set_modified(&mut self, path: &str, t: UnixSecs) -> io::Result<()> {
        let full = self.inner.resolve(path)?;
        let full = full.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        sdcard::set_modified(full, t.get())
    }
}

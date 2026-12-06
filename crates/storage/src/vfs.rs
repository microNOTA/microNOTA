// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The only file API the recording library uses, and its implementation over
//! `std::fs` rooted at one directory.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nota_core::UnixSecs;

/// What `stat` reports about a file or directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStat {
    pub size: u64,
    pub is_dir: bool,
    /// Modification time as a UTC instant; `None` if the file system has none.
    pub modified: Option<UnixSecs>,
}

/// One entry of a directory scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
    /// Modification time as a UTC instant; `None` if the file system has none.
    pub modified: Option<UnixSecs>,
}

/// One entry of a directory pass as [`Vfs::visit_dir`] hands it out: the name is borrowed, so
/// the pass itself allocates nothing per entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirItem<'a> {
    pub name: &'a str,
    pub size: u64,
    pub is_dir: bool,
    /// Modification time as a UTC instant; `None` if the file system has none.
    pub modified: Option<UnixSecs>,
}

/// An open file. `sync` pushes data and metadata to the medium (a checkpoint).
pub trait FileOps: Read + Write + Seek {
    fn sync(&mut self) -> io::Result<()>;
}

/// Files below one root. Paths are relative, `/`-separated, 8.3 names on the real card.
/// An implementation cannot format, repartition or touch anything outside its root.
pub trait Vfs {
    type File: FileOps;

    /// The names (not paths) of the entries of `dir`, files and directories, in no fixed order.
    fn list_names(&mut self, dir: &str) -> io::Result<Vec<String>>;

    fn stat(&mut self, path: &str) -> io::Result<FileStat>;

    /// Name, size, kind and time of every entry of `dir`. The default asks `stat` for each name,
    /// which on FAT costs more with every position in the directory: the card adapter
    /// overrides it with one pass over the directory. An entry that vanishes between the
    /// listing and its `stat` is left out; any other error ends the scan.
    fn scan_dir(&mut self, dir: &str) -> io::Result<Vec<DirEntry>> {
        let mut entries = Vec::new();
        for name in self.list_names(dir)? {
            let path = if dir.is_empty() {
                name.clone()
            } else {
                format!("{dir}/{name}")
            };
            match self.stat(&path) {
                Ok(stat) => entries.push(DirEntry {
                    name,
                    size: stat.size,
                    is_dir: stat.is_dir,
                    modified: stat.modified,
                }),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok(entries)
    }

    /// The same pass as [`Vfs::scan_dir`], entry by entry, without keeping the entries: the
    /// internal heap of the device is short, and 1000 recordings as `DirEntry` values cost it
    /// about 60 KB at the peak (T073c). The default walks `scan_dir`; the card adapter streams
    /// from the directory object.
    fn visit_dir(&mut self, dir: &str, visit: &mut dyn FnMut(DirItem<'_>)) -> io::Result<()> {
        for entry in self.scan_dir(dir)? {
            visit(DirItem {
                name: &entry.name,
                size: entry.size,
                is_dir: entry.is_dir,
                modified: entry.modified,
            });
        }
        Ok(())
    }

    /// One level; fails with `AlreadyExists` if the directory is there.
    fn create_dir(&mut self, dir: &str) -> io::Result<()>;

    /// Creates a new file for reading and writing and fails with `AlreadyExists` if the name is
    /// taken: an existing recording is never overwritten.
    fn create_new(&mut self, path: &str) -> io::Result<Self::File>;

    fn open_read(&mut self, path: &str) -> io::Result<Self::File>;

    /// Opens an existing file for reading and writing; never creates. Only for header repair.
    fn open_rw(&mut self, path: &str) -> io::Result<Self::File>;

    /// Removes a file. Never removes a directory.
    fn remove(&mut self, path: &str) -> io::Result<()>;

    /// Removes an empty directory (only the reset's wipe calls it). A directory
    /// that still holds an entry is an error. The default refuses, so an adapter that cannot
    /// remove directories stays correct.
    fn remove_dir(&mut self, _dir: &str) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    /// Renames a file or a folder (with everything in it) within its root; fails with
    /// `AlreadyExists` if `to` is taken, like FAT's `f_rename`: replacing a file is
    /// `remove` then `rename`, two steps, not one. The rename itself is one directory update
    /// (nothing is half renamed).
    fn rename(&mut self, from: &str, to: &str) -> io::Result<()>;

    /// Sets the modification time (the recording's start time).
    fn set_modified(&mut self, path: &str, t: UnixSecs) -> io::Result<()>;
}

impl FileOps for File {
    fn sync(&mut self) -> io::Result<()> {
        self.sync_all()
    }
}

/// [`Vfs`] over `std::fs` below `root`. On the host it serves tests and simulation; the device
/// mounts the card at a path and uses the same type, apart from `set_modified`.
#[derive(Debug, Clone)]
pub struct StdVfs {
    root: PathBuf,
}

impl StdVfs {
    pub fn new(root: impl Into<PathBuf>) -> StdVfs {
        StdVfs { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The path below the root; `""` is the root itself. Absolute paths, `.` and `..`, empty
    /// components, backslashes and NUL bytes are refused, so nothing can leave the root.
    pub fn resolve(&self, path: &str) -> io::Result<PathBuf> {
        let mut resolved = self.root.clone();
        let relative = checked(path)?;
        if !relative.is_empty() {
            resolved.push(relative);
        }
        Ok(resolved)
    }
}

/// `path` when it is a plain relative path (`""` is the root itself): no empty components, `.` or `..`,
/// no backslash or NUL. The check [`StdVfs::resolve`] and the FAT directory scan share.
pub fn checked(path: &str) -> io::Result<&str> {
    if path.is_empty() {
        return Ok(path);
    }
    for part in path.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.contains(['\\', '\0']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("path {path:?} is not a plain relative path"),
            ));
        }
    }
    Ok(path)
}

fn unix_from_system(t: SystemTime) -> UnixSecs {
    UnixSecs::new(match t.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_secs()).unwrap_or(i64::MAX),
        Err(before) => i64::try_from(before.duration().as_secs()).map_or(i64::MIN, |s| -s),
    })
}

fn system_from_unix(t: UnixSecs) -> SystemTime {
    let secs = Duration::from_secs(t.get().unsigned_abs());
    if t.get() >= 0 {
        UNIX_EPOCH + secs
    } else {
        UNIX_EPOCH - secs
    }
}

impl Vfs for StdVfs {
    type File = File;

    fn list_names(&mut self, dir: &str) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        for entry in fs::read_dir(self.resolve(dir)?)? {
            if let Ok(name) = entry?.file_name().into_string() {
                names.push(name);
            }
        }
        Ok(names)
    }

    fn stat(&mut self, path: &str) -> io::Result<FileStat> {
        let meta = fs::metadata(self.resolve(path)?)?;
        Ok(FileStat {
            size: meta.len(),
            is_dir: meta.is_dir(),
            modified: meta.modified().ok().map(unix_from_system),
        })
    }

    fn create_dir(&mut self, dir: &str) -> io::Result<()> {
        fs::create_dir(self.resolve(dir)?)
    }

    fn create_new(&mut self, path: &str) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(self.resolve(path)?)
    }

    fn open_read(&mut self, path: &str) -> io::Result<File> {
        File::open(self.resolve(path)?)
    }

    fn open_rw(&mut self, path: &str) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.resolve(path)?)
    }

    fn remove(&mut self, path: &str) -> io::Result<()> {
        fs::remove_file(self.resolve(path)?)
    }

    fn remove_dir(&mut self, dir: &str) -> io::Result<()> {
        if dir.is_empty() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        fs::remove_dir(self.resolve(dir)?)
    }

    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        let (from, to) = (self.resolve(from)?, self.resolve(to)?);
        if to.symlink_metadata().is_ok() {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        fs::rename(from, to)
    }

    fn set_modified(&mut self, path: &str, t: UnixSecs) -> io::Result<()> {
        OpenOptions::new()
            .write(true)
            .open(self.resolve(path)?)?
            .set_modified(system_from_unix(t))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::SeekFrom;

    fn temp_dir(test: &str) -> io::Result<PathBuf> {
        let dir = std::env::temp_dir().join(format!("nota-vfs-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    fn vfs(test: &str) -> io::Result<StdVfs> {
        let root = temp_dir(test)?.join("card");
        fs::create_dir_all(&root)?;
        Ok(StdVfs::new(root))
    }

    fn sorted(mut names: Vec<String>) -> Vec<String> {
        names.sort();
        names
    }

    fn cleanup(vfs: &StdVfs) -> io::Result<()> {
        match vfs.root().parent() {
            Some(parent) => fs::remove_dir_all(parent),
            None => Ok(()),
        }
    }

    #[test]
    fn create_write_sync_and_read_back() -> io::Result<()> {
        let mut v = vfs("roundtrip")?;
        v.create_dir(nota_core::card_root!())?;
        let mut f = v.create_new(nota_core::card_path!("R0000001.WAV"))?;
        f.write_all(b"RIFFdata")?;
        f.sync()?;
        drop(f);
        let mut text = String::new();
        v.open_read(nota_core::card_path!("R0000001.WAV"))?
            .read_to_string(&mut text)?;
        assert_eq!(text, "RIFFdata");
        let stat = v.stat(nota_core::card_path!("R0000001.WAV"))?;
        assert_eq!((stat.size, stat.is_dir), (8, false));
        assert!(stat.modified.is_some());
        cleanup(&v)
    }

    #[test]
    fn remove_dir_takes_only_an_empty_folder_and_never_the_root() -> io::Result<()> {
        let mut v = vfs("remove-dir")?;
        v.create_dir(nota_core::card_root!())?;
        v.create_new(nota_core::card_path!("A.WAV"))?
            .write_all(b"x")?;
        assert!(v.remove_dir(nota_core::card_root!()).is_err(), "not empty");
        assert!(v.remove_dir("").is_err(), "the root stays");
        v.remove(nota_core::card_path!("A.WAV"))?;
        v.remove_dir(nota_core::card_root!())?;
        assert_eq!(
            v.stat(nota_core::card_root!())
                .map(|_| ())
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        let wiped = crate::wipe::wipe_tree(&mut v, "")?;
        assert_eq!(wiped, crate::wipe::WipeReport::default());
        cleanup(&v)
    }

    #[test]
    fn create_new_never_overwrites() -> io::Result<()> {
        let mut v = vfs("exclusive")?;
        v.create_new("A.WAV")?.write_all(b"keep me")?;
        let err = v.create_new("A.WAV").map(|_| ()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(v.root().join("A.WAV"))?, "keep me");
        cleanup(&v)
    }

    #[test]
    fn open_read_cannot_write_and_open_rw_edits_in_place_without_creating() -> io::Result<()> {
        let mut v = vfs("modes")?;
        v.create_new("A.WAV")?.write_all(b"0123456789")?;
        assert!(v.open_read("A.WAV")?.write_all(b"x").is_err());
        let mut f = v.open_rw("A.WAV")?;
        f.seek(SeekFrom::Start(4))?;
        f.write_all(b"XX")?;
        drop(f);
        assert_eq!(fs::read_to_string(v.root().join("A.WAV"))?, "0123XX6789");
        assert_eq!(
            v.open_rw("MISSING.WAV").map(|_| ()).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert!(!v.root().join("MISSING.WAV").exists());
        assert_eq!(
            v.open_read("MISSING.WAV").map(|_| ()).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        cleanup(&v)
    }

    #[test]
    fn list_names_returns_names_of_files_and_directories() -> io::Result<()> {
        let mut v = vfs("list")?;
        v.create_dir(nota_core::card_root!())?;
        v.create_new(nota_core::card_path!("R0000002.WAV"))?;
        v.create_new(nota_core::card_path!("R0000001.WAV"))?;
        v.create_dir(nota_core::card_path!("LOG"))?;
        assert_eq!(
            sorted(v.list_names(nota_core::card_root!())?),
            ["LOG", "R0000001.WAV", "R0000002.WAV"]
        );
        assert_eq!(v.list_names("")?, [nota_core::card_root!()]);
        assert_eq!(
            v.list_names("NOPE").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        cleanup(&v)
    }

    #[test]
    fn scan_dir_reports_name_size_kind_and_time_of_every_entry() -> io::Result<()> {
        let mut v = vfs("scan")?;
        v.create_dir("D")?;
        v.create_dir("D/SUB")?;
        let mut f = v.create_new("D/A.BIN")?;
        f.write_all(&[7; 300])?;
        drop(f);
        v.set_modified("D/A.BIN", UnixSecs::new(1_700_000_000))?;
        let mut entries = v.scan_dir("D")?;
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(entries.len(), 2);
        assert_eq!(
            (entries[0].name.as_str(), entries[0].size, entries[0].is_dir),
            ("A.BIN", 300, false)
        );
        assert_eq!(entries[0].modified, Some(UnixSecs::new(1_700_000_000)));
        assert_eq!((entries[1].name.as_str(), entries[1].is_dir), ("SUB", true));
        assert_eq!(v.scan_dir("")?.len(), 1, "the root lists its one folder");
        assert_eq!(
            v.scan_dir("NOPE").map_err(|e| e.kind()),
            Err(io::ErrorKind::NotFound)
        );
        cleanup(&v)
    }

    #[test]
    fn visit_dir_hands_out_the_entries_of_scan_dir() -> io::Result<()> {
        let mut v = vfs("visit")?;
        v.create_dir("D")?;
        v.create_dir("D/SUB")?;
        let mut f = v.create_new("D/A.BIN")?;
        f.write_all(&[7; 300])?;
        drop(f);
        let mut seen = Vec::new();
        v.visit_dir("D", &mut |item| {
            seen.push((item.name.to_string(), item.size, item.is_dir, item.modified));
        })?;
        let mut scanned: Vec<_> = v
            .scan_dir("D")?
            .into_iter()
            .map(|e| (e.name, e.size, e.is_dir, e.modified))
            .collect();
        seen.sort();
        scanned.sort();
        assert_eq!(seen, scanned);
        assert_eq!(seen.len(), 2);
        assert_eq!(
            v.visit_dir("NOPE", &mut |_| {}).map_err(|e| e.kind()),
            Err(io::ErrorKind::NotFound)
        );
        cleanup(&v)
    }

    #[test]
    fn stat_tells_files_from_directories() -> io::Result<()> {
        let mut v = vfs("stat")?;
        v.create_dir(nota_core::card_root!())?;
        assert!(v.stat(nota_core::card_root!())?.is_dir);
        assert_eq!(v.stat("NOPE").unwrap_err().kind(), io::ErrorKind::NotFound);
        cleanup(&v)
    }

    #[test]
    fn create_dir_is_one_level_and_fails_when_present() -> io::Result<()> {
        let mut v = vfs("mkdir")?;
        v.create_dir(nota_core::card_root!())?;
        assert_eq!(
            v.create_dir(nota_core::card_root!()).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            v.create_dir("A/B").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        cleanup(&v)
    }

    #[test]
    fn remove_deletes_files_and_nothing_else() -> io::Result<()> {
        let mut v = vfs("remove")?;
        v.create_dir(nota_core::card_root!())?;
        v.create_new(nota_core::card_path!("A.WAV"))?;
        v.create_new(nota_core::card_path!("B.WAV"))?;
        v.remove(nota_core::card_path!("A.WAV"))?;
        assert_eq!(v.list_names(nota_core::card_root!())?, ["B.WAV"]);
        assert!(
            v.remove(nota_core::card_root!()).is_err(),
            "a directory is never removed"
        );
        assert!(v.stat(nota_core::card_root!())?.is_dir);
        assert_eq!(
            v.remove(nota_core::card_path!("A.WAV")).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        cleanup(&v)
    }

    #[test]
    fn rename_moves_a_file_and_never_replaces_one() -> io::Result<()> {
        let mut v = vfs("rename")?;
        v.create_dir(nota_core::card_root!())?;
        v.create_new(nota_core::card_path!("A.TMP"))?
            .write_all(b"new")?;
        v.create_new(nota_core::card_path!("A.TXT"))?
            .write_all(b"old")?;
        assert_eq!(
            v.rename(
                nota_core::card_path!("A.TMP"),
                nota_core::card_path!("A.TXT")
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            fs::read_to_string(v.root().join(nota_core::card_path!("A.TXT")))?,
            "old"
        );
        v.remove(nota_core::card_path!("A.TXT"))?;
        v.rename(
            nota_core::card_path!("A.TMP"),
            nota_core::card_path!("A.TXT"),
        )?;
        assert_eq!(
            fs::read_to_string(v.root().join(nota_core::card_path!("A.TXT")))?,
            "new"
        );
        assert_eq!(v.list_names(nota_core::card_root!())?, ["A.TXT"]);
        assert_eq!(
            v.rename(
                nota_core::card_path!("A.TMP"),
                nota_core::card_path!("B.TXT")
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::NotFound
        );
        cleanup(&v)
    }

    #[test]
    fn rename_moves_a_folder_with_its_files_and_never_onto_another() -> io::Result<()> {
        let mut v = vfs("rename-dir")?;
        v.create_dir("OLD")?;
        v.create_dir("OLD/SUB")?;
        v.create_new("OLD/SUB/A.TXT")?.write_all(b"kept")?;
        v.create_dir("TAKEN")?;
        assert_eq!(
            v.rename("OLD", "TAKEN").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        v.rename("OLD", "NEW")?;
        assert_eq!(fs::read_to_string(v.root().join("NEW/SUB/A.TXT"))?, "kept");
        assert_eq!(v.stat("OLD").unwrap_err().kind(), io::ErrorKind::NotFound);
        cleanup(&v)
    }

    #[test]
    fn set_modified_is_visible_through_stat() -> io::Result<()> {
        let mut v = vfs("mtime")?;
        v.create_new("A.WAV")?.write_all(b"data")?;
        let start = UnixSecs::new(1_760_711_528);
        v.set_modified("A.WAV", start)?;
        assert_eq!(v.stat("A.WAV")?.modified, Some(start));
        assert_eq!(
            v.set_modified("MISSING.WAV", start).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        cleanup(&v)
    }

    #[test]
    fn time_conversion_round_trips_around_the_epoch() {
        for secs in [-86_400, -1, 0, 1, 1_760_711_528] {
            let t = UnixSecs::new(secs);
            assert_eq!(unix_from_system(system_from_unix(t)), t);
        }
    }

    #[test]
    fn paths_cannot_leave_the_root() -> io::Result<()> {
        let mut v = vfs("escape")?;
        let outside = v.root().with_file_name("outside.txt");
        fs::write(&outside, "untouched")?;
        let bad = [
            "../outside.txt",
            nota_core::card_path!("../../outside.txt"),
            "/etc/passwd",
            "/",
            "./A.WAV",
            "A//B.WAV",
            "A.WAV/",
            "A\\B.WAV",
            "A\0.WAV",
            "..",
            ".",
        ];
        for path in bad {
            let invalid = |r: io::Result<()>| {
                assert_eq!(
                    r.unwrap_err().kind(),
                    io::ErrorKind::InvalidInput,
                    "{path:?}"
                );
            };
            invalid(v.remove(path));
            invalid(v.rename(path, "B.WAV"));
            invalid(v.rename("B.WAV", path));
            invalid(v.create_new(path).map(|_| ()));
            invalid(v.open_read(path).map(|_| ()));
            invalid(v.open_rw(path).map(|_| ()));
            invalid(v.create_dir(path));
            invalid(v.stat(path).map(|_| ()));
            invalid(v.set_modified(path, UnixSecs::new(0)));
            invalid(v.list_names(path).map(|_| ()));
        }
        assert_eq!(fs::read_to_string(&outside)?, "untouched");
        cleanup(&v)
    }
}

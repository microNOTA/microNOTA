// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The update's card files: `UpdFiles` over a [`Vfs`] holds `NOTA/UPD/NEW.TMP`
//! (the download, `Download` appends in `K_DL_CHUNK` pieces, each synced, so the file's length is what `Range` resumes from), `NEW.BIN`
//! (`promote`, or the owner's `NOTA/FIRMWARE.BIN` moved in), `OLD.BIN` (`write_old`: copied from a reader, read back against its
//! SHA-256) and `PLAN.TXT` (`PLAN.TMP`, `sync`, remove, rename; `read_plan` takes the complete `PLAN.TMP` when the cut came between
//! the remove and the rename). It implements B's `Card` port and A's `Staging` port. **`Vfs::rename` never replaces**, so every replace is a remove
//! and a rename, ordered so that the content wanted is on the card in some file after any cut. Bytes read back are outside bytes:
//! nothing here panics on them. Long loops call `pause::point()`; the calls run on the `store` thread.

use std::cell::RefCell;
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom, Write};

use nota_core::card_path;
use nota_core::params::{K_CARD_ROOT, K_DL_CHUNK, K_UPD_DIR};
use nota_core::update::flow::card::digest;
use nota_core::update::flow::ports::{Append, Keep, Part as WantedPart, Staging};
use nota_core::update::image::{ImageError, ImageSource};
use nota_core::update::plan::{Plan, MAX_LINE};
use nota_core::update::updater::{Card, CardError, File};

use crate::vfs::{FileOps, Vfs};

const NEW_TMP: &str = card_path!("UPD/NEW.TMP");
const NEW_BIN: &str = card_path!("UPD/NEW.BIN");
const OLD_BIN: &str = card_path!("UPD/OLD.BIN");
const PLAN_TXT: &str = card_path!("UPD/PLAN.TXT");
const PLAN_TMP: &str = card_path!("UPD/PLAN.TMP");
const FIRMWARE_BIN: &str = card_path!("FIRMWARE.BIN");

/// One write and sync of the download and one piece of `OLD.BIN`'s copy.
const CHUNK: usize = K_DL_CHUNK.get() as usize;

/// A file of the update's folder (or the owner's file) that is read as an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// `NOTA/UPD/NEW.TMP`, the download in progress.
    Tmp,
    /// `NOTA/UPD/NEW.BIN`.
    New,
    /// `NOTA/UPD/OLD.BIN`.
    Old,
    /// `NOTA/FIRMWARE.BIN`, the owner's file.
    Firmware,
}

impl Part {
    fn path(self) -> &'static str {
        match self {
            Part::Tmp => NEW_TMP,
            Part::New => NEW_BIN,
            Part::Old => OLD_BIN,
            Part::Firmware => FIRMWARE_BIN,
        }
    }
}

impl From<WantedPart> for Part {
    fn from(part: WantedPart) -> Part {
        match part {
            WantedPart::Tmp => Part::Tmp,
            WantedPart::New => Part::New,
            WantedPart::Old => Part::Old,
            WantedPart::Firmware => Part::Firmware,
        }
    }
}

impl From<File> for Part {
    fn from(file: File) -> Part {
        match file {
            File::New => Part::New,
            File::Old => Part::Old,
            File::Firmware => Part::Firmware,
        }
    }
}

/// Why `write_old` kept nothing.
#[derive(Debug)]
pub enum UpdError {
    /// The card failed.
    Card(io::Error),
    /// The reader of the image failed, or has nothing.
    Source,
    /// What the card holds is not what was written (the file is removed again).
    Mismatch,
}

impl fmt::Display for UpdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UpdError::Card(e) => write!(f, "card: {e}"),
            UpdError::Source => f.write_str("the image cannot be read"),
            UpdError::Mismatch => f.write_str("read-back differs"),
        }
    }
}

impl std::error::Error for UpdError {}

impl From<io::Error> for UpdError {
    fn from(e: io::Error) -> UpdError {
        UpdError::Card(e)
    }
}

struct Inner<V: Vfs> {
    vfs: V,
    /// The file the reads came from last, kept open: B reads an image in 4 KiB pieces and opening costs a directory walk.
    reader: Option<(Part, V::File)>,
}

/// The update's files on the card.
pub struct UpdFiles<V: Vfs> {
    inner: RefCell<Inner<V>>,
}

/// The download file, open for appending. After an `Err` drop it and call [`UpdFiles::download`] again: the file's length is the truth.
pub struct Download<F: FileOps> {
    file: F,
    len: u64,
}

/// A card file as an image (for `update::check::check`, `flow::card::digest`).
pub struct FileView<'a, V: Vfs> {
    files: &'a UpdFiles<V>,
    part: Part,
    len: u64,
}

fn not_found(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound
}

fn card_err(e: &io::Error) -> CardError {
    if e.kind() == io::ErrorKind::NotConnected {
        CardError::NoCard
    } else {
        CardError::Io
    }
}

fn remove_if_there<V: Vfs>(vfs: &mut V, path: &str) -> io::Result<()> {
    match vfs.remove(path) {
        Err(e) if not_found(&e) => Ok(()),
        other => other,
    }
}

impl<V: Vfs> Inner<V> {
    /// `NOTA/` and `NOTA/UPD/` (one level each).
    fn ensure_dir(&mut self) -> io::Result<()> {
        for dir in [K_CARD_ROOT, K_UPD_DIR] {
            match self.vfs.stat(dir) {
                Ok(_) => {}
                Err(e) if not_found(&e) => match self.vfs.create_dir(dir) {
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                    other => other?,
                },
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Writes `bytes` to a new file, synced and closed.
    fn put(&mut self, path: &str, bytes: &[u8]) -> io::Result<()> {
        remove_if_there(&mut self.vfs, path)?;
        let mut file = self.vfs.create_new(path)?;
        file.write_all(bytes)?;
        file.sync()
    }

    fn read_exact_at(&mut self, part: Part, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        if self.reader.as_ref().is_none_or(|(p, _)| *p != part) {
            self.reader = None;
            self.reader = Some((part, self.vfs.open_read(part.path())?));
        }
        let Some((_, file)) = self.reader.as_mut() else {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        };
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(buf)
    }

    fn size_of(&mut self, path: &str) -> io::Result<Option<u64>> {
        match self.vfs.stat(path) {
            Ok(stat) if stat.is_dir => Err(io::Error::from(io::ErrorKind::InvalidData)),
            Ok(stat) => Ok(Some(stat.size)),
            Err(e) if not_found(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// At most `MAX_LINE + 1` bytes: a longer file is no plan whatever follows.
    fn read_small(&mut self, path: &str) -> io::Result<Option<Vec<u8>>> {
        let mut file = match self.vfs.open_read(path) {
            Ok(file) => file,
            Err(e) if not_found(&e) => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut bytes = Vec::new();
        Read::take(&mut file, MAX_LINE as u64 + 1).read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    }

    /// `PLAN.TXT`, or the complete `PLAN.TMP` that a cut between the remove and the rename left (and then renamed).
    fn read_plan(&mut self) -> io::Result<Option<Vec<u8>>> {
        if let Some(bytes) = self.read_small(PLAN_TXT)? {
            return Ok(Some(bytes));
        }
        let Some(bytes) = self.read_small(PLAN_TMP)? else {
            return Ok(None);
        };
        // The closing newline is the sign of a whole line: a torn temp could still decode as a shorter `failed:` version.
        if bytes.last() != Some(&b'\n') || Plan::decode(&bytes).is_err() {
            return Ok(None);
        }
        self.reader = None;
        let _ = self.vfs.rename(PLAN_TMP, PLAN_TXT);
        Ok(Some(bytes))
    }

    fn write_plan(&mut self, line: &[u8]) -> io::Result<()> {
        self.reader = None;
        self.ensure_dir()?;
        self.put(PLAN_TMP, line)?;
        remove_if_there(&mut self.vfs, PLAN_TXT)?;
        self.vfs.rename(PLAN_TMP, PLAN_TXT)
    }
}

impl<V: Vfs> UpdFiles<V> {
    pub fn new(vfs: V) -> UpdFiles<V> {
        UpdFiles {
            inner: RefCell::new(Inner { vfs, reader: None }),
        }
    }

    pub fn into_vfs(self) -> V {
        self.inner.into_inner().vfs
    }

    fn with<R>(&self, f: impl FnOnce(&mut Inner<V>) -> io::Result<R>) -> io::Result<R> {
        let mut inner = self
            .inner
            .try_borrow_mut()
            .map_err(|_| io::Error::other("the update's files are in use"))?;
        f(&mut inner)
    }

    fn change<R>(&mut self, f: impl FnOnce(&mut Inner<V>) -> io::Result<R>) -> io::Result<R> {
        let inner = self.inner.get_mut();
        inner.reader = None;
        f(inner)
    }

    /// The download's length so far, `None` without a `NEW.TMP`: what a `Range` request resumes from.
    pub fn tmp_len(&self) -> io::Result<Option<u64>> {
        self.with(|i| i.size_of(NEW_TMP))
    }

    /// Opens `NEW.TMP` for appending (made when missing). `restart` throws what it holds away first: the server answered a
    /// resumed request with the whole body, or the length on the card is not trusted.
    pub fn download(&mut self, restart: bool) -> io::Result<Download<V::File>> {
        self.change(|i| {
            i.ensure_dir()?;
            if restart {
                remove_if_there(&mut i.vfs, NEW_TMP)?;
            }
            match i.vfs.open_rw(NEW_TMP) {
                Ok(mut file) => {
                    let len = file.seek(SeekFrom::End(0))?;
                    Ok(Download { file, len })
                }
                Err(e) if not_found(&e) => Ok(Download {
                    file: i.vfs.create_new(NEW_TMP)?,
                    len: 0,
                }),
                Err(e) => Err(e),
            }
        })
    }

    /// `NEW.TMP` (complete and checked) becomes `NEW.BIN`, replacing an older one. The temp is complete on the card before the old
    /// file goes, so after any cut the new image is in one of the two names.
    pub fn promote(&mut self) -> io::Result<()> {
        self.change(|i| {
            remove_if_there(&mut i.vfs, NEW_BIN)?;
            i.vfs.rename(NEW_TMP, NEW_BIN)
        })
    }

    /// Removes a file; one that is not there is fine. A download that fails its check is `remove(Part::Tmp)`.
    pub fn remove(&mut self, part: Part) -> io::Result<()> {
        self.change(|i| remove_if_there(&mut i.vfs, part.path()))
    }

    /// Removes `PLAN.TXT` and a `PLAN.TMP` left beside it (a shown `done` line goes).
    pub fn remove_plan(&mut self) -> io::Result<()> {
        self.change(|i| {
            remove_if_there(&mut i.vfs, PLAN_TXT)?;
            remove_if_there(&mut i.vfs, PLAN_TMP)
        })
    }

    /// A file as an image, `None` when it does not exist.
    pub fn source(&self, part: Part) -> io::Result<Option<FileView<'_, V>>> {
        Ok(self.with(|i| i.size_of(part.path()))?.map(|len| FileView {
            files: self,
            part,
            len,
        }))
    }

    /// Copies `src` (A's running image) to `OLD.BIN` and reads it back: the SHA-256 of the card's file must equal the reader's.
    /// Returns that hash, the plan's `old` field. `PLAN.TXT` names the file only after this returned, so a cut leaves a file nobody
    /// trusts; a failure removes it again.
    pub fn write_old<S: ImageSource + ?Sized>(&mut self, src: &S) -> Result<[u8; 32], UpdError> {
        if src.is_empty() {
            return Err(UpdError::Source);
        }
        let want = digest(src).map_err(|_| UpdError::Source)?;
        self.change(|i| {
            i.ensure_dir()?;
            remove_if_there(&mut i.vfs, OLD_BIN)
        })?;
        let verdict = self
            .copy_old(src)
            .and_then(|()| self.read_back(want, src.len()));
        if verdict.is_err() {
            let _ = self.remove(Part::Old);
        }
        verdict.map(|()| want)
    }

    fn copy_old<S: ImageSource + ?Sized>(&mut self, src: &S) -> Result<(), UpdError> {
        let inner = self.inner.get_mut();
        let mut file = inner.vfs.create_new(OLD_BIN)?;
        let mut buf = vec![0u8; CHUNK];
        let mut at = 0u64;
        while at < src.len() {
            let n = CHUNK.min(usize::try_from(src.len() - at).unwrap_or(CHUNK));
            src.read_at(at, &mut buf[..n])
                .map_err(|_| UpdError::Source)?;
            file.write_all(&buf[..n])?;
            at += n as u64;
            nota_core::pause::point();
        }
        file.sync()?;
        Ok(())
    }

    fn read_back(&self, want: [u8; 32], len: u64) -> Result<(), UpdError> {
        let view = self.source(Part::Old)?.ok_or(UpdError::Mismatch)?;
        if view.len() != len {
            return Err(UpdError::Mismatch);
        }
        match digest(&view) {
            Ok(sha) if sha == want => Ok(()),
            Ok(_) => Err(UpdError::Mismatch),
            Err(ImageError::Read) => Err(UpdError::Card(io::Error::other("read-back failed"))),
            Err(_) => Err(UpdError::Mismatch),
        }
    }
}

impl<F: FileOps> Download<F> {
    /// Bytes on the card (all synced).
    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Appends `bytes` in pieces of at most `K_DL_CHUNK`, each written and synced; `len` advances per piece.
    pub fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        for piece in bytes.chunks(CHUNK) {
            self.file.write_all(piece)?;
            self.file.sync()?;
            self.len += piece.len() as u64;
        }
        Ok(())
    }
}

impl<F: FileOps> Append for Download<F> {
    fn len(&self) -> u64 {
        self.len
    }

    fn append(&mut self, bytes: &[u8]) -> Result<(), CardError> {
        Download::append(self, bytes).map_err(|e| card_err(&e))
    }
}

/// A's side of the update: the same files, through the object-safe port the flow runs over.
impl<V: Vfs> Staging for UpdFiles<V> {
    fn tmp_len(&self) -> Result<Option<u64>, CardError> {
        UpdFiles::tmp_len(self).map_err(|e| card_err(&e))
    }

    fn download(&mut self, restart: bool) -> Result<Box<dyn Append + '_>, CardError> {
        let download = UpdFiles::download(self, restart).map_err(|e| card_err(&e))?;
        Ok(Box::new(download))
    }

    fn promote(&mut self) -> Result<(), CardError> {
        UpdFiles::promote(self).map_err(|e| card_err(&e))
    }

    fn remove(&mut self, part: WantedPart) -> Result<(), CardError> {
        UpdFiles::remove(self, part.into()).map_err(|e| card_err(&e))
    }

    fn remove_plan(&mut self) -> Result<(), CardError> {
        UpdFiles::remove_plan(self).map_err(|e| card_err(&e))
    }

    fn source(&self, part: WantedPart) -> Result<Option<Box<dyn ImageSource + '_>>, CardError> {
        let view = UpdFiles::source(self, part.into()).map_err(|e| card_err(&e))?;
        Ok(view.map(|v| Box::new(v) as Box<dyn ImageSource + '_>))
    }

    fn adopt_old(&mut self) -> Result<(), CardError> {
        self.change(|i| {
            i.vfs.stat(OLD_BIN)?;
            remove_if_there(&mut i.vfs, NEW_BIN)?;
            i.vfs.rename(OLD_BIN, NEW_BIN)
        })
        .map_err(|e| card_err(&e))
    }

    fn write_old(&mut self, src: &dyn ImageSource) -> Result<[u8; 32], Keep> {
        UpdFiles::write_old(self, src).map_err(|e| match e {
            UpdError::Card(_) => Keep::Card,
            UpdError::Source => Keep::Source,
            UpdError::Mismatch => Keep::Mismatch,
        })
    }
}

impl<V: Vfs> ImageSource for FileView<'_, V> {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ImageError> {
        self.files
            .with(|i| i.read_exact_at(self.part, offset, buf))
            .map_err(|_| ImageError::Read)
    }
}

impl<V: Vfs> Card for UpdFiles<V> {
    fn present(&self) -> bool {
        self.with(|i| match i.vfs.stat(K_CARD_ROOT) {
            Err(e) if !not_found(&e) => Err(e),
            _ => Ok(()),
        })
        .is_ok()
    }

    fn read_plan(&self) -> Result<Option<Vec<u8>>, CardError> {
        self.with(Inner::read_plan).map_err(|e| card_err(&e))
    }

    fn write_plan(&mut self, line: &[u8]) -> Result<(), CardError> {
        self.change(|i| i.write_plan(line))
            .map_err(|e| card_err(&e))
    }

    fn len(&self, file: File) -> Result<Option<u64>, CardError> {
        self.with(|i| i.size_of(Part::from(file).path()))
            .map_err(|e| card_err(&e))
    }

    fn read_at(&self, file: File, offset: u64, buf: &mut [u8]) -> Result<(), CardError> {
        self.with(|i| i.read_exact_at(file.into(), offset, buf))
            .map_err(|e| card_err(&e))
    }

    fn adopt_firmware(&mut self) -> Result<(), CardError> {
        self.change(|i| {
            i.ensure_dir()?;
            i.vfs.stat(FIRMWARE_BIN)?;
            remove_if_there(&mut i.vfs, NEW_BIN)?;
            i.vfs.rename(FIRMWARE_BIN, NEW_BIN)
        })
        .map_err(|e| card_err(&e))
    }
}

#[cfg(test)]
mod tests;

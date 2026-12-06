// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The reader registry of the web page: the
//! recordings that browsers are playing or downloading, each open as a registered handle.
//!
//! The `store` thread opens a reader ([`Readers::open`]) for a recording of the last scan that is
//! not being captured; a web worker then reads it piece by piece ([`Reader::read_at`]) with the
//! registry locked for the one read and not for the send. A device delete first calls
//! [`Readers::revoke`], which closes every file of that recording: FatFs must never unlink an
//! open file, and the delete never waits on a socket. The worker's next read answers
//! [`ReadError::Gone`] and the browser sees a broken transfer.

use std::fmt;
use std::io::{self, SeekFrom};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nota_core::params::K_WEB_WORKERS;
use nota_core::{RecordingId, UnixSecs};

use crate::library::{recording_path, Library};
use crate::vfs::{FileOps, Vfs};

/// Why a recording cannot be opened for a browser.
#[derive(Debug)]
pub enum OpenError {
    /// Not in the last scan, or the one being captured.
    NotFound,
    /// Every reader is in use.
    Busy,
    /// The file could not be opened.
    Io(io::Error),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenError::NotFound => f.write_str("no such recording"),
            OpenError::Busy => f.write_str("every reader is in use"),
            OpenError::Io(e) => write!(f, "the recording could not be opened: {e}"),
        }
    }
}

impl std::error::Error for OpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            OpenError::Io(e) => Some(e),
            _ => None,
        }
    }
}

/// Why a read failed.
#[derive(Debug)]
pub enum ReadError {
    /// The recording was deleted (or the card unmounted) while the transfer ran.
    Gone,
    Io(io::Error),
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadError::Gone => f.write_str("the recording is gone"),
            ReadError::Io(e) => write!(f, "the recording could not be read: {e}"),
        }
    }
}

impl std::error::Error for ReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ReadError::Io(e) => Some(e),
            ReadError::Gone => None,
        }
    }
}

impl From<ReadError> for io::Error {
    fn from(e: ReadError) -> io::Error {
        match e {
            ReadError::Gone => io::Error::new(io::ErrorKind::NotFound, "the recording is gone"),
            ReadError::Io(e) => e,
        }
    }
}

struct Entry<F> {
    handle: u32,
    id: RecordingId,
    size: u64,
    file: F,
    /// Where the file's own position is; `None` after a failed seek or read.
    pos: Option<u64>,
}

struct Inner<F> {
    next_handle: u32,
    entries: Vec<Entry<F>>,
}

/// The open recordings of all browsers. One lock covers the list: FatFs serializes the volume
/// anyway, and a read holds it for 4 to 8 ms.
pub struct Readers<F> {
    limit: usize,
    inner: Mutex<Inner<F>>,
}

impl<F: FileOps> Readers<F> {
    /// A registry for `K_WEB_WORKERS` readers: FatFs `max_files` leaves room for exactly these
    /// next to a capture or a playback and a spare.
    pub fn new() -> Arc<Readers<F>> {
        Readers::with_limit(K_WEB_WORKERS)
    }

    pub fn with_limit(limit: usize) -> Arc<Readers<F>> {
        Arc::new(Readers {
            limit,
            inner: Mutex::new(Inner {
                next_handle: 0,
                entries: Vec::new(),
            }),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner<F>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens recording `id` for reading. It must be in the last scan of `library` and must not be
    /// `capturing` (a file that is still being written is never opened by the page).
    /// The size is the scan's: the file is complete, so it is also the real one.
    pub fn open<V: Vfs<File = F>>(
        self: &Arc<Self>,
        library: &mut Library<V>,
        id: RecordingId,
        capturing: Option<RecordingId>,
    ) -> Result<Reader<F>, OpenError> {
        if capturing == Some(id) {
            return Err(OpenError::NotFound);
        }
        let meta = library.find(id).ok_or(OpenError::NotFound)?;
        if self.lock().entries.len() >= self.limit {
            return Err(OpenError::Busy);
        }
        let file = library
            .vfs_mut()
            .open_read(&recording_path(id))
            .map_err(|e| match e.kind() {
                io::ErrorKind::NotFound => OpenError::NotFound,
                _ => OpenError::Io(e),
            })?;
        let mut inner = self.lock();
        let handle = inner.next_handle;
        inner.next_handle = handle.wrapping_add(1);
        inner.entries.push(Entry {
            handle,
            id,
            size: meta.size_bytes(),
            file,
            pos: Some(0),
        });
        drop(inner);
        Ok(Reader {
            readers: Arc::clone(self),
            handle,
            id,
            size: meta.size_bytes(),
            recorded_at: meta.recorded_at(),
        })
    }

    /// Closes every file of recording `id`; the readers' next reads answer [`ReadError::Gone`].
    /// Returns how many were open. The device delete calls this before it unlinks.
    pub fn revoke(&self, id: RecordingId) -> usize {
        let mut inner = self.lock();
        let before = inner.entries.len();
        inner.entries.retain(|e| e.id != id);
        before - inner.entries.len()
    }

    /// Closes every file (the card is unmounted: no file may outlive the mount).
    pub fn revoke_all(&self) -> usize {
        let mut inner = self.lock();
        let open = inner.entries.len();
        inner.entries.clear();
        open
    }

    /// Files open now.
    pub fn open_count(&self) -> usize {
        self.lock().entries.len()
    }

    fn read_at(&self, handle: u32, offset: u64, buf: &mut [u8]) -> Result<usize, ReadError> {
        let mut inner = self.lock();
        let entry = inner
            .entries
            .iter_mut()
            .find(|e| e.handle == handle)
            .ok_or(ReadError::Gone)?;
        let remaining = entry.size.saturating_sub(offset);
        let want = usize::try_from(remaining).map_or(buf.len(), |r| r.min(buf.len()));
        if want == 0 {
            return Ok(0);
        }
        let result = fill(entry, offset, &mut buf[..want]);
        if result.is_err() {
            entry.pos = None;
        }
        result.map_err(ReadError::Io)
    }

    fn close(&self, handle: u32) {
        self.lock().entries.retain(|e| e.handle != handle);
    }
}

/// Reads until `buf` is full or the file ends, seeking only when the position is not where the
/// last read left it.
fn fill<F: FileOps>(entry: &mut Entry<F>, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
    if entry.pos != Some(offset) {
        entry.file.seek(SeekFrom::Start(offset))?;
        entry.pos = Some(offset);
    }
    let mut got = 0;
    while got < buf.len() {
        match entry.file.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    entry.pos = Some(offset + got as u64);
    Ok(got)
}

impl<F> fmt::Debug for Readers<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Readers")
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
}

/// One open recording of a browser. Dropping it closes the file.
pub struct Reader<F: FileOps> {
    readers: Arc<Readers<F>>,
    handle: u32,
    id: RecordingId,
    size: u64,
    recorded_at: Option<UnixSecs>,
}

impl<F: FileOps> Reader<F> {
    pub fn id(&self) -> RecordingId {
        self.id
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    /// `None` when the file has no valid date.
    pub fn recorded_at(&self) -> Option<UnixSecs> {
        self.recorded_at
    }

    /// Reads up to `buf.len()` bytes at `offset`; 0 only at the end of the file. The registry is
    /// locked for this call only.
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, ReadError> {
        self.readers.read_at(self.handle, offset, buf)
    }
}

impl<F: FileOps> Drop for Reader<F> {
    fn drop(&mut self) {
        self.readers.close(self.handle);
    }
}

impl<F: FileOps> fmt::Debug for Reader<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reader")
            .field("id", &self.id)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;
    use crate::library::Library;
    use crate::memvfs::{MemFile, MemVfs};
    use crate::test_support::id;
    use nota_core::wav::encode_header;
    use std::io::{Read, Seek, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A card that behaves like FatFs in the one way that matters here: it refuses to remove a
    /// file that is open.
    struct StrictVfs {
        inner: MemVfs,
        open: Arc<AtomicUsize>,
    }

    struct StrictFile {
        inner: MemFile,
        open: Arc<AtomicUsize>,
    }

    impl Read for StrictFile {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.inner.read(buf)
        }
    }

    impl Write for StrictFile {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.inner.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.inner.flush()
        }
    }

    impl Seek for StrictFile {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    impl FileOps for StrictFile {
        fn sync(&mut self) -> io::Result<()> {
            self.inner.sync()
        }
    }

    impl Drop for StrictFile {
        fn drop(&mut self) {
            self.open.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl Vfs for StrictVfs {
        type File = StrictFile;

        fn list_names(&mut self, dir: &str) -> io::Result<Vec<String>> {
            self.inner.list_names(dir)
        }
        fn stat(&mut self, path: &str) -> io::Result<crate::vfs::FileStat> {
            self.inner.stat(path)
        }
        fn create_dir(&mut self, dir: &str) -> io::Result<()> {
            self.inner.create_dir(dir)
        }
        fn create_new(&mut self, path: &str) -> io::Result<StrictFile> {
            let file = self.inner.create_new(path)?;
            Ok(self.wrap(file))
        }
        fn open_read(&mut self, path: &str) -> io::Result<StrictFile> {
            let file = self.inner.open_read(path)?;
            Ok(self.wrap(file))
        }
        fn open_rw(&mut self, path: &str) -> io::Result<StrictFile> {
            let file = self.inner.open_rw(path)?;
            Ok(self.wrap(file))
        }
        fn remove(&mut self, path: &str) -> io::Result<()> {
            if self.open.load(Ordering::SeqCst) > 0 {
                return Err(io::Error::other("a file is open (FatFs would corrupt it)"));
            }
            self.inner.remove(path)
        }
        fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
            if self.open.load(Ordering::SeqCst) > 0 {
                return Err(io::Error::other("a file is open (FatFs would corrupt it)"));
            }
            self.inner.rename(from, to)
        }
        fn set_modified(&mut self, path: &str, t: UnixSecs) -> io::Result<()> {
            self.inner.set_modified(path, t)
        }
    }

    impl StrictVfs {
        fn wrap(&self, inner: MemFile) -> StrictFile {
            self.open.fetch_add(1, Ordering::SeqCst);
            StrictFile {
                inner,
                open: Arc::clone(&self.open),
            }
        }
    }

    /// Audio bytes of recording `n` are `(i + n) % 251`, so two files never look alike.
    fn pattern(n: u32, len: usize) -> Vec<u8> {
        let mut bytes = encode_header(len as u32).to_vec();
        bytes.extend((0..len).map(|i| ((i + n as usize) % 251) as u8));
        bytes
    }

    fn library(numbers: &[u32], len: usize) -> (Library<StrictVfs>, Arc<AtomicUsize>) {
        let inner = MemVfs::new();
        inner.set_now(Some(UnixSecs::new(1_800_000_000)));
        for &n in numbers {
            inner.put(&recording_path(id(n)), &pattern(n, len));
        }
        let open = Arc::new(AtomicUsize::new(0));
        let mut library = Library::new(StrictVfs {
            inner,
            open: Arc::clone(&open),
        });
        library.scan().unwrap();
        (library, open)
    }

    fn read_all(reader: &Reader<StrictFile>, chunk: usize) -> Result<Vec<u8>, ReadError> {
        let mut out = Vec::new();
        let mut buf = vec![0u8; chunk];
        while (out.len() as u64) < reader.size() {
            let n = reader.read_at(out.len() as u64, &mut buf)?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        Ok(out)
    }

    #[test]
    fn a_recording_reads_back_whole_in_chunks_of_any_size() {
        let (mut lib, _) = library(&[4], 20_000);
        let readers = Readers::new();
        let reader = readers.open(&mut lib, id(4), None).unwrap();
        assert_eq!(reader.size(), 20_044);
        assert!(reader.recorded_at().is_some());
        for chunk in [1, 7, 8 * 1024, 20_044, 50_000] {
            assert_eq!(read_all(&reader, chunk).unwrap(), pattern(4, 20_000));
        }
    }

    #[test]
    fn two_handles_on_one_file_read_independently() {
        let (mut lib, open) = library(&[4], 3_000);
        let readers = Readers::new();
        let a = readers.open(&mut lib, id(4), None).unwrap();
        let b = readers.open(&mut lib, id(4), None).unwrap();
        assert_eq!(open.load(Ordering::SeqCst), 2);
        let (mut first, mut second) = ([0u8; 100], [0u8; 100]);
        assert_eq!(a.read_at(0, &mut first).unwrap(), 100);
        assert_eq!(b.read_at(2_000, &mut second).unwrap(), 100);
        assert_eq!(a.read_at(100, &mut first).unwrap(), 100);
        let whole = pattern(4, 3_000);
        assert_eq!(first[..], whole[100..200]);
        assert_eq!(second[..], whole[2_000..2_100]);
    }

    #[test]
    fn a_read_past_the_end_is_short_and_then_empty() {
        let (mut lib, _) = library(&[4], 1_000);
        let readers = Readers::new();
        let reader = readers.open(&mut lib, id(4), None).unwrap();
        let mut buf = [0u8; 100];
        assert_eq!(reader.read_at(1_000, &mut buf).unwrap(), 44);
        assert_eq!(reader.read_at(1_044, &mut buf).unwrap(), 0);
        assert_eq!(reader.read_at(u64::MAX, &mut buf).unwrap(), 0);
        assert_eq!(reader.read_at(0, &mut []).unwrap(), 0);
    }

    #[test]
    fn a_seek_back_and_forth_reads_the_right_bytes() {
        let (mut lib, _) = library(&[4], 5_000);
        let readers = Readers::new();
        let reader = readers.open(&mut lib, id(4), None).unwrap();
        let whole = pattern(4, 5_000);
        let mut buf = [0u8; 64];
        for offset in [4_000u64, 0, 1_234, 1_298, 10, 5_000] {
            let n = reader.read_at(offset, &mut buf).unwrap();
            let end = (offset as usize + n).min(whole.len());
            assert_eq!(buf[..n], whole[offset as usize..end], "at {offset}");
        }
    }

    #[test]
    fn the_capture_and_unknown_ids_are_refused() {
        let (mut lib, open) = library(&[1, 2, 3], 500);
        let readers = Readers::new();
        assert!(matches!(
            readers.open(&mut lib, id(3), Some(id(3))),
            Err(OpenError::NotFound)
        ));
        assert!(matches!(
            readers.open(&mut lib, id(9), None),
            Err(OpenError::NotFound)
        ));
        let _kept = readers.open(&mut lib, id(2), Some(id(3))).unwrap();
        assert_eq!(open.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_recording_deleted_since_the_scan_is_not_found() {
        let (mut lib, open) = library(&[1, 2], 500);
        lib.delete(id(2)).unwrap();
        let readers = Readers::new();
        assert!(matches!(
            readers.open(&mut lib, id(2), None),
            Err(OpenError::NotFound)
        ));
        assert_eq!(open.load(Ordering::SeqCst), 0);
        assert_eq!(readers.open_count(), 0);
    }

    #[test]
    fn no_more_readers_than_the_limit_and_a_drop_frees_one() {
        let (mut lib, open) = library(&[1, 2, 3, 4], 500);
        let readers = Readers::with_limit(3);
        let a = readers.open(&mut lib, id(1), None).unwrap();
        let _b = readers.open(&mut lib, id(2), None).unwrap();
        let _c = readers.open(&mut lib, id(3), None).unwrap();
        assert!(matches!(
            readers.open(&mut lib, id(4), None),
            Err(OpenError::Busy)
        ));
        drop(a);
        assert_eq!((readers.open_count(), open.load(Ordering::SeqCst)), (2, 2));
        assert!(readers.open(&mut lib, id(4), None).is_ok());
    }

    #[test]
    fn the_default_limit_is_the_number_of_workers() {
        let (mut lib, _) = library(&[1, 2, 3, 4, 5], 500);
        let readers = Readers::new();
        let held: Vec<_> = (1..=K_WEB_WORKERS as u32)
            .map(|n| readers.open(&mut lib, id(n), None).unwrap())
            .collect();
        assert!(matches!(
            readers.open(&mut lib, id(5), None),
            Err(OpenError::Busy)
        ));
        assert_eq!(held.len(), K_WEB_WORKERS);
    }

    #[test]
    fn a_revoke_closes_every_handle_of_the_id_and_only_those() {
        let (mut lib, open) = library(&[1, 2], 500);
        let readers = Readers::with_limit(3);
        let a = readers.open(&mut lib, id(1), None).unwrap();
        let b = readers.open(&mut lib, id(1), None).unwrap();
        let other = readers.open(&mut lib, id(2), None).unwrap();
        assert_eq!(readers.revoke(id(1)), 2);
        assert_eq!(open.load(Ordering::SeqCst), 1);
        let mut buf = [0u8; 10];
        assert!(matches!(a.read_at(0, &mut buf), Err(ReadError::Gone)));
        assert!(matches!(b.read_at(0, &mut buf), Err(ReadError::Gone)));
        assert_eq!(other.read_at(0, &mut buf).unwrap(), 10);
        assert_eq!(readers.revoke(id(1)), 0);
    }

    #[test]
    fn a_delete_after_the_revoke_works_where_an_open_file_would_refuse_it() {
        let (mut lib, _) = library(&[1], 500);
        let readers = Readers::new();
        let reader = readers.open(&mut lib, id(1), None).unwrap();
        assert!(lib.delete(id(1)).is_err(), "the strict card refuses");
        readers.revoke(id(1));
        lib.delete(id(1)).unwrap();
        let mut buf = [0u8; 10];
        assert!(matches!(reader.read_at(0, &mut buf), Err(ReadError::Gone)));
        let err: io::Error = reader.read_at(0, &mut buf).unwrap_err().into();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        drop(reader);
        assert_eq!(readers.open_count(), 0);
    }

    #[test]
    fn a_revoke_during_a_read_loop_ends_the_loop_with_gone() {
        let (mut lib, _) = library(&[1], 40_000);
        let readers = Readers::new();
        let reader = readers.open(&mut lib, id(1), None).unwrap();
        let mut buf = vec![0u8; 8 * 1024];
        let mut offset = 0u64;
        let mut outcome = None;
        for step in 0.. {
            if step == 2 {
                assert_eq!(readers.revoke(id(1)), 1);
            }
            match reader.read_at(offset, &mut buf) {
                Ok(0) => break,
                Ok(n) => offset += n as u64,
                Err(e) => {
                    outcome = Some(e);
                    break;
                }
            }
        }
        assert!(matches!(outcome, Some(ReadError::Gone)));
        assert_eq!(
            offset,
            16 * 1024,
            "two reads went through before the revoke"
        );
    }

    #[test]
    fn revoke_all_closes_everything_for_an_unmount() {
        let (mut lib, open) = library(&[1, 2], 500);
        let readers = Readers::new();
        let a = readers.open(&mut lib, id(1), None).unwrap();
        let _b = readers.open(&mut lib, id(2), None).unwrap();
        assert_eq!(readers.revoke_all(), 2);
        assert_eq!(open.load(Ordering::SeqCst), 0);
        assert!(matches!(a.read_at(0, &mut [0u8; 4]), Err(ReadError::Gone)));
    }

    #[test]
    fn a_failing_read_is_an_error_and_the_next_read_seeks_again() {
        let (mut lib, _) = library(&[1], 2_000);
        let readers = Readers::new();
        let reader = readers.open(&mut lib, id(1), None).unwrap();
        let mut buf = [0u8; 50];
        assert_eq!(reader.read_at(0, &mut buf).unwrap(), 50);
        lib.vfs_mut().inner.cut_power();
        assert!(matches!(
            reader.read_at(50, &mut buf),
            Err(ReadError::Io(_))
        ));
        assert!(matches!(
            reader.read_at(50, &mut buf),
            Err(ReadError::Io(_))
        ));
    }

    #[test]
    fn readers_on_several_threads_read_their_own_recordings() {
        let (mut lib, _) = library(&[1, 2, 3], 30_000);
        let readers = Readers::with_limit(3);
        let opened: Vec<_> = (1..=3)
            .map(|n| (n, readers.open(&mut lib, id(n), None).unwrap()))
            .collect();
        let threads: Vec<_> = opened
            .into_iter()
            .map(|(n, reader)| std::thread::spawn(move || (n, read_all(&reader, 4_096).unwrap())))
            .collect();
        for thread in threads {
            let (n, bytes) = thread.join().unwrap();
            assert_eq!(bytes, pattern(n, 30_000));
        }
        assert_eq!(readers.open_count(), 0);
    }
}

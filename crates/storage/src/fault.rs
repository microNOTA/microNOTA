// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A [`Vfs`] wrapper that breaks on command, for tests of the failure paths: a write that fails,
//! writes that fail from some point on (card full, I/O error), and a card that vanishes.
//!
//! The faults are armed through a [`FaultControl`] that stays with the test while the `FaultVfs`
//! moves into the code under test. A failing write writes nothing.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use nota_core::UnixSecs;

use crate::vfs::{DirEntry, DirItem, FileOps, FileStat, Vfs};

const NONE: usize = 0;

#[derive(Debug, Default)]
struct State {
    /// `write` calls so far, counting the failed ones.
    writes: AtomicUsize,
    /// 1-based number of the single write that fails, `NONE` if unarmed.
    fail_at: AtomicUsize,
    /// 1-based number of the first write of a run of failing writes, `NONE` if unarmed.
    fail_from: AtomicUsize,
    vanished: AtomicBool,
}

impl State {
    fn check_present(&self) -> io::Result<()> {
        if self.vanished.load(Ordering::SeqCst) {
            Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "injected fault: card vanished",
            ))
        } else {
            Ok(())
        }
    }

    fn check_write(&self) -> io::Result<()> {
        self.check_present()?;
        let number = self.writes.fetch_add(1, Ordering::SeqCst) + 1;
        let from = self.fail_from.load(Ordering::SeqCst);
        if number == self.fail_at.load(Ordering::SeqCst) || (from != NONE && number >= from) {
            return Err(io::Error::other("injected fault: write failed"));
        }
        Ok(())
    }
}

/// The test's handle on the faults of one [`FaultVfs`] and its files.
#[derive(Debug, Clone, Default)]
pub struct FaultControl {
    state: Arc<State>,
}

impl FaultControl {
    /// `write` calls seen so far, failed ones included.
    pub fn writes(&self) -> usize {
        self.state.writes.load(Ordering::SeqCst)
    }

    /// The `n`-th write from now on (1 = the next one) fails; the writes after it work again.
    pub fn fail_nth_write(&self, n: usize) {
        let at = self.writes() + n.max(1);
        self.state.fail_at.store(at, Ordering::SeqCst);
    }

    /// The next `n` writes work, then every write fails.
    pub fn fail_writes_after(&self, n: usize) {
        let from = self.writes() + n + 1;
        self.state.fail_from.store(from, Ordering::SeqCst);
    }

    /// The card is gone: every operation on the `FaultVfs` and its open files fails with
    /// `NotConnected` until [`FaultControl::clear`].
    pub fn vanish(&self) {
        self.state.vanished.store(true, Ordering::SeqCst);
    }

    /// Disarms every fault and brings the card back.
    pub fn clear(&self) {
        self.state.fail_at.store(NONE, Ordering::SeqCst);
        self.state.fail_from.store(NONE, Ordering::SeqCst);
        self.state.vanished.store(false, Ordering::SeqCst);
    }
}

/// Wraps a [`Vfs`] and applies the faults armed on its [`FaultControl`].
#[derive(Debug)]
pub struct FaultVfs<V> {
    inner: V,
    control: FaultControl,
}

impl<V: Vfs> FaultVfs<V> {
    pub fn new(inner: V) -> FaultVfs<V> {
        FaultVfs {
            inner,
            control: FaultControl::default(),
        }
    }

    pub fn control(&self) -> FaultControl {
        self.control.clone()
    }

    fn wrap(&self, file: V::File) -> FaultFile<V::File> {
        FaultFile {
            inner: file,
            state: Arc::clone(&self.control.state),
        }
    }

    fn present(&self) -> io::Result<()> {
        self.control.state.check_present()
    }
}

impl<V: Vfs> Vfs for FaultVfs<V> {
    type File = FaultFile<V::File>;

    fn list_names(&mut self, dir: &str) -> io::Result<Vec<String>> {
        self.present()?;
        self.inner.list_names(dir)
    }

    fn stat(&mut self, path: &str) -> io::Result<FileStat> {
        self.present()?;
        self.inner.stat(path)
    }

    fn scan_dir(&mut self, dir: &str) -> io::Result<Vec<DirEntry>> {
        self.present()?;
        self.inner.scan_dir(dir)
    }

    fn visit_dir(&mut self, dir: &str, visit: &mut dyn FnMut(DirItem<'_>)) -> io::Result<()> {
        self.present()?;
        self.inner.visit_dir(dir, visit)
    }

    fn create_dir(&mut self, dir: &str) -> io::Result<()> {
        self.present()?;
        self.inner.create_dir(dir)
    }

    fn create_new(&mut self, path: &str) -> io::Result<Self::File> {
        self.present()?;
        self.inner.create_new(path).map(|f| self.wrap(f))
    }

    fn open_read(&mut self, path: &str) -> io::Result<Self::File> {
        self.present()?;
        self.inner.open_read(path).map(|f| self.wrap(f))
    }

    fn open_rw(&mut self, path: &str) -> io::Result<Self::File> {
        self.present()?;
        self.inner.open_rw(path).map(|f| self.wrap(f))
    }

    fn remove(&mut self, path: &str) -> io::Result<()> {
        self.present()?;
        self.inner.remove(path)
    }

    fn remove_dir(&mut self, dir: &str) -> io::Result<()> {
        self.present()?;
        self.inner.remove_dir(dir)
    }

    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        self.control.state.check_write()?;
        self.inner.rename(from, to)
    }

    fn set_modified(&mut self, path: &str, t: UnixSecs) -> io::Result<()> {
        self.present()?;
        self.inner.set_modified(path, t)
    }
}

/// A file of a [`FaultVfs`].
#[derive(Debug)]
pub struct FaultFile<F> {
    inner: F,
    state: Arc<State>,
}

impl<F: Read> Read for FaultFile<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.state.check_present()?;
        self.inner.read(buf)
    }
}

impl<F: Write> Write for FaultFile<F> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.state.check_write()?;
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.state.check_present()?;
        self.inner.flush()
    }
}

impl<F: Seek> Seek for FaultFile<F> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.state.check_present()?;
        self.inner.seek(pos)
    }
}

impl<F: FileOps> FileOps for FaultFile<F> {
    fn sync(&mut self) -> io::Result<()> {
        self.state.check_present()?;
        self.inner.sync()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vfs::StdVfs;
    use std::fs;

    fn faulty(test: &str) -> io::Result<(FaultVfs<StdVfs>, FaultControl)> {
        let dir = std::env::temp_dir().join(format!("nota-fault-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        let vfs = FaultVfs::new(StdVfs::new(dir));
        let control = vfs.control();
        Ok((vfs, control))
    }

    fn content(vfs: &FaultVfs<StdVfs>, name: &str) -> io::Result<Vec<u8>> {
        fs::read(vfs.inner.root().join(name))
    }

    fn cleanup(vfs: &FaultVfs<StdVfs>) -> io::Result<()> {
        fs::remove_dir_all(vfs.inner.root())
    }

    #[test]
    fn without_faults_it_behaves_like_the_inner_vfs_and_counts_writes() -> io::Result<()> {
        let (mut v, c) = faulty("plain")?;
        let mut f = v.create_new("A.WAV")?;
        f.write_all(b"one")?;
        f.write_all(b"two")?;
        f.flush()?;
        f.sync()?;
        assert_eq!(c.writes(), 2);
        assert_eq!(content(&v, "A.WAV")?, b"onetwo");
        let mut text = String::new();
        v.open_read("A.WAV")?.read_to_string(&mut text)?;
        assert_eq!(text, "onetwo");
        assert_eq!(v.stat("A.WAV")?.size, 6);
        cleanup(&v)
    }

    #[test]
    fn the_nth_write_fails_once_and_writes_nothing() -> io::Result<()> {
        let (mut v, c) = faulty("nth")?;
        let mut f = v.create_new("A.WAV")?;
        f.write_all(b"a")?;
        c.fail_nth_write(2);
        f.write_all(b"b")?;
        assert!(f.write_all(b"X").is_err());
        f.write_all(b"c")?;
        assert_eq!(content(&v, "A.WAV")?, b"abc");
        assert_eq!(c.writes(), 4);
        cleanup(&v)
    }

    #[test]
    fn the_next_write_fails_when_n_is_one_or_zero() -> io::Result<()> {
        let (mut v, c) = faulty("next")?;
        let mut f = v.create_new("A.WAV")?;
        c.fail_nth_write(1);
        assert!(f.write_all(b"X").is_err());
        f.write_all(b"y")?;
        c.fail_nth_write(0);
        assert!(f.write_all(b"X").is_err());
        assert_eq!(content(&v, "A.WAV")?, b"y");
        cleanup(&v)
    }

    #[test]
    fn writes_fail_from_a_point_on_until_cleared() -> io::Result<()> {
        let (mut v, c) = faulty("after")?;
        let mut f = v.create_new("A.WAV")?;
        f.write_all(b"a")?;
        c.fail_writes_after(2);
        f.write_all(b"b")?;
        f.write_all(b"c")?;
        for _ in 0..3 {
            assert!(f.write_all(b"X").is_err());
        }
        assert_eq!(content(&v, "A.WAV")?, b"abc");
        c.clear();
        f.write_all(b"d")?;
        assert_eq!(content(&v, "A.WAV")?, b"abcd");
        cleanup(&v)
    }

    #[test]
    fn faults_apply_across_files_of_the_same_vfs() -> io::Result<()> {
        let (mut v, c) = faulty("shared")?;
        let mut a = v.create_new("A.WAV")?;
        let mut b = v.create_new("B.WAV")?;
        c.fail_nth_write(2);
        a.write_all(b"1")?;
        assert!(b.write_all(b"2").is_err());
        b.write_all(b"3")?;
        assert_eq!(
            (content(&v, "A.WAV")?, content(&v, "B.WAV")?),
            (b"1".to_vec(), b"3".to_vec())
        );
        cleanup(&v)
    }

    #[test]
    fn a_vanished_card_fails_everything_including_open_files() -> io::Result<()> {
        let (mut v, c) = faulty("vanish")?;
        v.create_dir(nota_core::card_root!())?;
        let mut f = v.create_new(nota_core::card_path!("A.WAV"))?;
        f.write_all(b"abc")?;
        c.vanish();
        let gone = io::ErrorKind::NotConnected;
        assert_eq!(f.write_all(b"d").unwrap_err().kind(), gone);
        assert_eq!(f.flush().unwrap_err().kind(), gone);
        assert_eq!(f.sync().unwrap_err().kind(), gone);
        assert_eq!(f.seek(SeekFrom::Start(0)).unwrap_err().kind(), gone);
        assert_eq!(f.read(&mut [0; 4]).unwrap_err().kind(), gone);
        assert_eq!(
            v.list_names(nota_core::card_root!()).unwrap_err().kind(),
            gone
        );
        assert_eq!(
            v.stat(nota_core::card_path!("A.WAV")).unwrap_err().kind(),
            gone
        );
        assert_eq!(v.create_dir("X").unwrap_err().kind(), gone);
        assert_eq!(v.create_new("B.WAV").map(|_| ()).unwrap_err().kind(), gone);
        assert_eq!(
            v.open_read(nota_core::card_path!("A.WAV"))
                .map(|_| ())
                .unwrap_err()
                .kind(),
            gone
        );
        assert_eq!(
            v.open_rw(nota_core::card_path!("A.WAV"))
                .map(|_| ())
                .unwrap_err()
                .kind(),
            gone
        );
        assert_eq!(
            v.remove(nota_core::card_path!("A.WAV")).unwrap_err().kind(),
            gone
        );
        assert_eq!(
            v.set_modified(nota_core::card_path!("A.WAV"), UnixSecs::new(1))
                .unwrap_err()
                .kind(),
            gone
        );
        assert_eq!(
            content(&v, nota_core::card_path!("A.WAV"))?,
            b"abc",
            "what was written stays"
        );
        c.clear();
        f.write_all(b"d")?;
        assert_eq!(content(&v, nota_core::card_path!("A.WAV"))?, b"abcd");
        cleanup(&v)
    }
}

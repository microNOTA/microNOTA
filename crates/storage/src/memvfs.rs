// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! An in-memory [`Vfs`] that can lose power, for tests and the simulation.
//!
//! It keeps two copies of every file: what was written (`live`) and what the last `sync` made
//! durable. [`MemVfs::cut_power_after`] kills the card after a number of state changes; every
//! later call fails with `NotConnected`, like a card whose supply is gone. [`MemVfs::reboot`]
//! then builds the card the next boot would find: with what had been synced (the worst case),
//! or with everything that had been written (the best case). Clones share one card.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex, MutexGuard};

use nota_core::UnixSecs;

use crate::vfs::{FileOps, FileStat, Vfs};

/// What survives a power cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Persistence {
    /// Only what the last `sync` of each file made durable; a file never synced is empty.
    Synced,
    /// Everything that was written, as if the card had finished its pending writes.
    Written,
}

/// The content of a [`MemVfs`] at one moment: directory names, then `(path, written, synced)`
/// of every file, in path order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardSnapshot {
    pub dirs: Vec<String>,
    pub files: Vec<(String, Vec<u8>, Vec<u8>)>,
}

#[derive(Debug, Clone, Default)]
struct Node {
    live: Vec<u8>,
    synced: Vec<u8>,
    modified: Option<UnixSecs>,
}

#[derive(Debug, Default)]
struct Card {
    dirs: BTreeSet<String>,
    files: BTreeMap<String, Node>,
    /// Stamp for files that are created or written; `None` leaves them without a date.
    now: Option<UnixSecs>,
    free: u64,
    events: usize,
    /// State changes that still work; `None` = no cut armed.
    budget: Option<usize>,
    torn: bool,
    dead: bool,
}

fn lock_card(card: &Mutex<Card>) -> MutexGuard<'_, Card> {
    card.lock().unwrap_or_else(|e| e.into_inner())
}

fn dead_error() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "power cut")
}

/// The rest of `path` (with its leading `/`) when it lies below `dir`.
fn below<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    path.strip_prefix(dir).filter(|rest| rest.starts_with('/'))
}

fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

impl Card {
    fn alive(&self) -> io::Result<()> {
        if self.dead {
            Err(dead_error())
        } else {
            Ok(())
        }
    }

    /// Counts one state change; `false` means the power went before it happened.
    fn change(&mut self) -> io::Result<()> {
        self.alive()?;
        if self.budget == Some(0) {
            self.dead = true;
            return Err(dead_error());
        }
        self.budget = self.budget.map(|b| b - 1);
        self.events += 1;
        Ok(())
    }

    fn has_dir(&self, dir: &str) -> bool {
        dir.is_empty() || self.dirs.contains(dir)
    }

    /// A folder and everything below it change their name in one state change, like FAT's one
    /// directory update.
    fn rename_dir(&mut self, from: &str, to: &str) -> io::Result<()> {
        if to == from || below(to, from).is_some() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        if self.files.contains_key(to) || self.dirs.contains(to) {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        if !self.has_dir(parent_of(to)) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no parent directory",
            ));
        }
        self.change()?;
        let moved = |path: &String| -> Option<String> {
            (path == from)
                .then(|| to.to_string())
                .or_else(|| below(path, from).map(|rest| format!("{to}{rest}")))
        };
        self.dirs = std::mem::take(&mut self.dirs)
            .into_iter()
            .map(|d| moved(&d).unwrap_or(d))
            .collect();
        self.files = std::mem::take(&mut self.files)
            .into_iter()
            .map(|(p, n)| (moved(&p).unwrap_or(p), n))
            .collect();
        Ok(())
    }

    fn node(&mut self, path: &str) -> io::Result<&mut Node> {
        self.files
            .get_mut(path)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such file"))
    }
}

/// The in-memory card.
#[derive(Debug, Clone, Default)]
pub struct MemVfs {
    card: Arc<Mutex<Card>>,
}

impl MemVfs {
    /// An empty card with 8 GiB free.
    pub fn new() -> MemVfs {
        let vfs = MemVfs::default();
        vfs.set_free(8 << 30);
        vfs
    }

    fn lock(&self) -> MutexGuard<'_, Card> {
        lock_card(&self.card)
    }

    /// The date given to files that are created or written from now on.
    pub fn set_now(&self, now: Option<UnixSecs>) {
        self.lock().now = now;
    }

    /// The free space `free_bytes` reports.
    pub fn set_free(&self, bytes: u64) {
        self.lock().free = bytes;
    }

    pub fn free_bytes(&self) -> u64 {
        self.lock().free
    }

    /// State changes so far (creates, writes, syncs, removals, date changes).
    pub fn events(&self) -> usize {
        self.lock().events
    }

    /// The card dies after `n` more state changes. With `torn` set, a write that hits the limit
    /// is half done: the first half of its bytes (rounded up) reaches the card and the call
    /// reports that many, the next call fails.
    pub fn cut_power_after(&self, n: usize, torn: bool) {
        let mut card = self.lock();
        card.budget = Some(n);
        card.torn = torn;
    }

    /// Kills the card now.
    pub fn cut_power(&self) {
        self.lock().dead = true;
    }

    pub fn is_dead(&self) -> bool {
        self.lock().dead
    }

    /// What the card holds after the power came back.
    pub fn reboot(&self, keep: Persistence) -> MemVfs {
        let old = self.lock();
        let files = old
            .files
            .iter()
            .map(|(path, node)| {
                let kept = match keep {
                    Persistence::Synced => node.synced.clone(),
                    Persistence::Written => node.live.clone(),
                };
                let fresh = Node {
                    live: kept.clone(),
                    synced: kept,
                    modified: node.modified,
                };
                (path.clone(), fresh)
            })
            .collect();
        MemVfs {
            card: Arc::new(Mutex::new(Card {
                dirs: old.dirs.clone(),
                files,
                now: old.now,
                free: old.free,
                ..Card::default()
            })),
        }
    }

    /// Everything the card holds: the directories, and every file's written and synced bytes.
    /// Two snapshots are equal when no file or directory was created, changed or removed in
    /// between.
    pub fn snapshot(&self) -> CardSnapshot {
        let card = self.lock();
        CardSnapshot {
            dirs: card.dirs.iter().cloned().collect(),
            files: card
                .files
                .iter()
                .map(|(path, node)| (path.clone(), node.live.clone(), node.synced.clone()))
                .collect(),
        }
    }

    /// The bytes of a file as written (not what was synced); `None` if there is no such file.
    pub fn contents(&self, path: &str) -> Option<Vec<u8>> {
        self.lock().files.get(path).map(|n| n.live.clone())
    }

    /// The bytes of a file as the last `sync` left them.
    pub fn synced_contents(&self, path: &str) -> Option<Vec<u8>> {
        self.lock().files.get(path).map(|n| n.synced.clone())
    }

    /// Puts a file on the card, durable, bypassing every fault (test setup).
    pub fn put(&self, path: &str, bytes: &[u8]) {
        let mut card = self.lock();
        let parent = parent_of(path).to_string();
        if !parent.is_empty() {
            card.dirs.insert(parent);
        }
        let modified = card.now;
        card.files.insert(
            path.to_string(),
            Node {
                live: bytes.to_vec(),
                synced: bytes.to_vec(),
                modified,
            },
        );
    }
}

impl Vfs for MemVfs {
    type File = MemFile;

    fn list_names(&mut self, dir: &str) -> io::Result<Vec<String>> {
        let card = self.lock();
        card.alive()?;
        if !card.has_dir(dir) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no such directory"));
        }
        let names = card
            .files
            .keys()
            .chain(card.dirs.iter())
            .filter(|p| parent_of(p) == dir)
            .map(|p| p.rsplit('/').next().unwrap_or(p).to_string())
            .collect();
        Ok(names)
    }

    fn stat(&mut self, path: &str) -> io::Result<FileStat> {
        let card = self.lock();
        card.alive()?;
        if let Some(node) = card.files.get(path) {
            return Ok(FileStat {
                size: node.live.len() as u64,
                is_dir: false,
                modified: node.modified,
            });
        }
        if card.dirs.contains(path) {
            return Ok(FileStat {
                size: 0,
                is_dir: true,
                modified: None,
            });
        }
        Err(io::Error::new(io::ErrorKind::NotFound, "no such file"))
    }

    fn create_dir(&mut self, dir: &str) -> io::Result<()> {
        let mut card = self.lock();
        card.alive()?;
        if card.dirs.contains(dir) || card.files.contains_key(dir) {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        if !card.has_dir(parent_of(dir)) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no parent directory",
            ));
        }
        card.change()?;
        card.dirs.insert(dir.to_string());
        Ok(())
    }

    fn create_new(&mut self, path: &str) -> io::Result<MemFile> {
        let mut card = self.lock();
        card.alive()?;
        if card.files.contains_key(path) || card.dirs.contains(path) {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        if !card.has_dir(parent_of(path)) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no parent directory",
            ));
        }
        card.change()?;
        let modified = card.now;
        card.files.insert(
            path.to_string(),
            Node {
                modified,
                ..Node::default()
            },
        );
        Ok(self.file(path, true))
    }

    fn open_read(&mut self, path: &str) -> io::Result<MemFile> {
        self.open(path, false)
    }

    fn open_rw(&mut self, path: &str) -> io::Result<MemFile> {
        self.open(path, true)
    }

    fn remove(&mut self, path: &str) -> io::Result<()> {
        let mut card = self.lock();
        card.alive()?;
        if !card.files.contains_key(path) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no such file"));
        }
        card.change()?;
        card.files.remove(path);
        Ok(())
    }

    fn remove_dir(&mut self, dir: &str) -> io::Result<()> {
        let mut card = self.lock();
        card.alive()?;
        if dir.is_empty() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        if !card.dirs.contains(dir) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no such directory"));
        }
        let used = card
            .files
            .keys()
            .chain(card.dirs.iter())
            .any(|p| parent_of(p) == dir);
        if used {
            return Err(io::Error::other("directory not empty"));
        }
        card.change()?;
        card.dirs.remove(dir);
        Ok(())
    }

    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        let mut card = self.lock();
        card.alive()?;
        if card.dirs.contains(from) {
            return card.rename_dir(from, to);
        }
        if !card.files.contains_key(from) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no such file"));
        }
        if card.files.contains_key(to) || card.dirs.contains(to) {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        if !card.has_dir(parent_of(to)) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no parent directory",
            ));
        }
        card.change()?;
        if let Some(node) = card.files.remove(from) {
            card.files.insert(to.to_string(), node);
        }
        Ok(())
    }

    fn set_modified(&mut self, path: &str, t: UnixSecs) -> io::Result<()> {
        let mut card = self.lock();
        card.alive()?;
        card.node(path)?;
        card.change()?;
        card.node(path)?.modified = Some(t);
        Ok(())
    }
}

impl MemVfs {
    fn open(&self, path: &str, writable: bool) -> io::Result<MemFile> {
        let mut card = self.lock();
        card.alive()?;
        card.node(path)?;
        drop(card);
        Ok(self.file(path, writable))
    }

    fn file(&self, path: &str, writable: bool) -> MemFile {
        MemFile {
            card: Arc::clone(&self.card),
            path: path.to_string(),
            pos: 0,
            writable,
        }
    }
}

/// An open file of a [`MemVfs`].
#[derive(Debug)]
pub struct MemFile {
    card: Arc<Mutex<Card>>,
    path: String,
    pos: u64,
    writable: bool,
}

impl Read for MemFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut card = lock_card(&self.card);
        card.alive()?;
        let node = card.node(&self.path)?;
        let start = usize::try_from(self.pos).unwrap_or(usize::MAX);
        let n = node.live.len().saturating_sub(start).min(buf.len());
        buf[..n].copy_from_slice(&node.live[start.min(node.live.len())..][..n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Write for MemFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if !self.writable {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        let mut card = lock_card(&self.card);
        card.alive()?;
        card.node(&self.path)?;
        let (accepted, outcome) = match card.change() {
            Ok(()) => (buf.len(), Ok(buf.len())),
            Err(_) if card.torn && !buf.is_empty() => {
                let half = buf.len().div_ceil(2);
                (half, Ok(half))
            }
            Err(e) => (0, Err(e)),
        };
        let now = card.now;
        let start = usize::try_from(self.pos).unwrap_or(usize::MAX);
        let node = card.node(&self.path)?;
        if accepted > 0 {
            if node.live.len() < start + accepted {
                node.live.resize(start + accepted, 0);
            }
            node.live[start..start + accepted].copy_from_slice(&buf[..accepted]);
            node.modified = now.or(node.modified);
        }
        if outcome.is_ok() {
            self.pos += accepted as u64;
        }
        outcome
    }

    fn flush(&mut self) -> io::Result<()> {
        lock_card(&self.card).alive()
    }
}

impl Seek for MemFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let mut card = lock_card(&self.card);
        card.alive()?;
        let len = card.node(&self.path)?.live.len() as i64;
        let target = match pos {
            SeekFrom::Start(n) => i64::try_from(n).unwrap_or(i64::MAX),
            SeekFrom::End(d) => len.saturating_add(d),
            SeekFrom::Current(d) => (self.pos as i64).saturating_add(d),
        };
        let target = u64::try_from(target).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before the start of the file",
            )
        })?;
        drop(card);
        self.pos = target;
        Ok(target)
    }
}

impl FileOps for MemFile {
    fn sync(&mut self) -> io::Result<()> {
        let mut card = lock_card(&self.card);
        card.alive()?;
        card.node(&self.path)?;
        card.change()?;
        let node = card.node(&self.path)?;
        node.synced = node.live.clone();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_are_live_until_synced() -> io::Result<()> {
        let mut vfs = MemVfs::new();
        vfs.create_dir(nota_core::card_root!())?;
        let mut f = vfs.create_new(nota_core::card_path!("A.WAV"))?;
        f.write_all(b"hello")?;
        assert_eq!(
            vfs.contents(nota_core::card_path!("A.WAV")).as_deref(),
            Some(&b"hello"[..])
        );
        assert_eq!(
            vfs.synced_contents(nota_core::card_path!("A.WAV")),
            Some(Vec::new())
        );
        f.sync()?;
        assert_eq!(
            vfs.synced_contents(nota_core::card_path!("A.WAV"))
                .as_deref(),
            Some(&b"hello"[..])
        );
        Ok(())
    }

    #[test]
    fn reboot_keeps_synced_or_written_bytes() -> io::Result<()> {
        let mut vfs = MemVfs::new();
        let mut f = vfs.create_new("A.WAV")?;
        f.write_all(b"abc")?;
        f.sync()?;
        f.write_all(b"def")?;
        vfs.cut_power();
        let mut worst = vfs.reboot(Persistence::Synced);
        let mut best = vfs.reboot(Persistence::Written);
        assert_eq!(worst.stat("A.WAV")?.size, 3);
        assert_eq!(best.stat("A.WAV")?.size, 6);
        Ok(())
    }

    #[test]
    fn a_dead_card_fails_everything_until_reboot() -> io::Result<()> {
        let mut vfs = MemVfs::new();
        let mut f = vfs.create_new("A.WAV")?;
        vfs.cut_power();
        assert!(f.write_all(b"x").is_err());
        assert!(vfs.stat("A.WAV").is_err());
        assert!(vfs.create_new("B.WAV").is_err());
        assert!(vfs.reboot(Persistence::Written).stat("A.WAV").is_ok());
        Ok(())
    }

    #[test]
    fn the_cut_takes_effect_after_the_given_number_of_changes() -> io::Result<()> {
        let mut vfs = MemVfs::new();
        vfs.cut_power_after(2, false);
        let mut f = vfs.create_new("A.WAV")?;
        f.write_all(b"one")?;
        assert!(f.write_all(b"two").is_err());
        assert!(vfs.is_dead());
        assert_eq!(vfs.contents("A.WAV").as_deref(), Some(&b"one"[..]));
        Ok(())
    }

    #[test]
    fn a_torn_write_lands_half_of_its_bytes() -> io::Result<()> {
        let mut vfs = MemVfs::new();
        vfs.cut_power_after(1, true);
        let mut f = vfs.create_new("A.WAV")?;
        assert!(f.write_all(b"abcdef").is_err());
        assert_eq!(vfs.contents("A.WAV").as_deref(), Some(&b"abc"[..]));
        Ok(())
    }

    #[test]
    fn create_new_never_overwrites_and_needs_its_folder() -> io::Result<()> {
        let mut vfs = MemVfs::new();
        assert_eq!(
            vfs.create_new(nota_core::card_path!("A.WAV"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        vfs.create_dir(nota_core::card_root!())?;
        vfs.create_new(nota_core::card_path!("A.WAV"))?;
        assert_eq!(
            vfs.create_new(nota_core::card_path!("A.WAV"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            vfs.create_dir(nota_core::card_root!()).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        Ok(())
    }

    #[test]
    fn listing_stat_read_seek_and_remove() -> io::Result<()> {
        let mut vfs = MemVfs::new();
        vfs.put(nota_core::card_path!("A.WAV"), b"0123456789");
        let mut names = vfs.list_names(nota_core::card_root!())?;
        names.sort();
        assert_eq!(names, ["A.WAV"]);
        assert!(vfs.stat(nota_core::card_root!())?.is_dir);
        let mut f = vfs.open_read(nota_core::card_path!("A.WAV"))?;
        f.seek(SeekFrom::Start(4))?;
        let mut four = [0u8; 4];
        f.read_exact(&mut four)?;
        assert_eq!(&four, b"4567");
        assert!(f.write_all(b"x").is_err());
        vfs.remove(nota_core::card_path!("A.WAV"))?;
        assert_eq!(
            vfs.stat(nota_core::card_path!("A.WAV")).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        Ok(())
    }

    #[test]
    fn rename_is_one_state_change_that_keeps_the_synced_bytes() -> io::Result<()> {
        let mut vfs = MemVfs::new();
        vfs.create_dir(nota_core::card_root!())?;
        let mut f = vfs.create_new(nota_core::card_path!("A.TMP"))?;
        f.write_all(b"text")?;
        f.sync()?;
        let before = vfs.events();
        vfs.rename(
            nota_core::card_path!("A.TMP"),
            nota_core::card_path!("A.TXT"),
        )?;
        assert_eq!(vfs.events(), before + 1);
        assert_eq!(vfs.contents(nota_core::card_path!("A.TMP")), None);
        assert_eq!(
            vfs.synced_contents(nota_core::card_path!("A.TXT"))
                .as_deref(),
            Some(&b"text"[..])
        );
        vfs.put(nota_core::card_path!("B.TMP"), b"x");
        assert_eq!(
            vfs.rename(
                nota_core::card_path!("B.TMP"),
                nota_core::card_path!("A.TXT")
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            vfs.rename(
                nota_core::card_path!("NONE"),
                nota_core::card_path!("C.TXT")
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            vfs.rename(nota_core::card_path!("B.TMP"), "GONE/C.TXT")
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        Ok(())
    }

    #[test]
    fn a_folder_changes_its_name_with_everything_below_it_in_one_state_change() -> io::Result<()> {
        let mut vfs = MemVfs::new();
        vfs.create_dir("OLD")?;
        vfs.create_dir("OLD/SUB")?;
        vfs.create_dir("OLDER")?;
        vfs.put("OLD/A.TXT", b"a");
        vfs.put("OLD/SUB/B.TXT", b"b");
        vfs.put("OLDER/C.TXT", b"c");
        let before = vfs.events();
        vfs.rename("OLD", "NEW")?;
        assert_eq!(vfs.events(), before + 1);
        let snapshot = vfs.snapshot();
        assert_eq!(snapshot.dirs, ["NEW", "NEW/SUB", "OLDER"]);
        let paths: Vec<&str> = snapshot.files.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(paths, ["NEW/A.TXT", "NEW/SUB/B.TXT", "OLDER/C.TXT"]);
        assert_eq!(
            vfs.synced_contents("NEW/SUB/B.TXT").as_deref(),
            Some(&b"b"[..])
        );
        let kind = |r: io::Result<()>| r.unwrap_err().kind();
        assert_eq!(
            kind(vfs.rename("NEW", "OLDER")),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            kind(vfs.rename("NEW", "NEW/IN")),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(kind(vfs.rename("NEW", "NEW")), io::ErrorKind::InvalidInput);
        assert_eq!(kind(vfs.rename("NEW", "GONE/X")), io::ErrorKind::NotFound);
        assert_eq!(kind(vfs.rename("NONE", "X")), io::ErrorKind::NotFound);
        Ok(())
    }

    #[test]
    fn a_power_cut_before_the_rename_leaves_the_old_name() -> io::Result<()> {
        let mut vfs = MemVfs::new();
        vfs.put("A.TMP", b"x");
        vfs.cut_power_after(0, false);
        assert!(vfs.rename("A.TMP", "A.TXT").is_err());
        let after = vfs.reboot(Persistence::Synced);
        assert!(after.contents("A.TMP").is_some() && after.contents("A.TXT").is_none());
        Ok(())
    }

    #[test]
    fn writes_stamp_the_file_unless_a_date_was_set() -> io::Result<()> {
        let mut vfs = MemVfs::new();
        vfs.set_now(Some(UnixSecs::new(1_700_000_000)));
        let mut f = vfs.create_new("A.WAV")?;
        f.write_all(b"x")?;
        assert_eq!(
            vfs.stat("A.WAV")?.modified,
            Some(UnixSecs::new(1_700_000_000))
        );
        vfs.set_modified("A.WAV", UnixSecs::new(5))?;
        assert_eq!(vfs.stat("A.WAV")?.modified, Some(UnixSecs::new(5)));
        Ok(())
    }
}

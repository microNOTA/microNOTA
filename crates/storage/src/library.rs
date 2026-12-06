// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The recordings on the card, derived from the card itself:
//! no catalog file, nothing here is the only copy of anything.
//!
//! [`Library::scan`] lists the recordings folder once; [`Library::meta`] asks for the size and
//! date of only the rows the screen needs; `repair` (see `repair.rs`) fixes headers. The library
//! owns its [`Vfs`]; capture and playback borrow it with [`Library::vfs_mut`].

use std::io;
use std::num::NonZeroU32;

use nota_core::format::is_plausible_time;
use nota_core::recording::WAV_HEADER_LEN;
use nota_core::{Meta, RecordingId, UnixSecs};

use crate::vfs::Vfs;

/// The recordings folder, created at the first capture and never at boot.
pub const RECORDINGS_DIR: &str = nota_core::card_root!();

/// The path of a recording on the card.
pub fn recording_path(id: RecordingId) -> String {
    format!("{RECORDINGS_DIR}/{}", id.file_name())
}

/// What the library found for the ids of one [`Library::meta`] request.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Fetched {
    /// Metadata in the order of the request.
    pub found: Vec<Meta>,
    /// Ids that are not usable recordings of the last scan (the app drops them from its list).
    pub unusable: Vec<RecordingId>,
}

/// Size and timestamp of one recording as the scan saw them, packed to 8 bytes because the
/// library keeps one per recording in the internal heap (T073c: 1000 recordings held 24 KB as
/// `(u64, Option<UnixSecs>)`). A FAT file is below 4 GiB, and a timestamp that does not fit
/// `u32` seconds (before 1970, after 2106) or is 0 is no date, which `meta` would drop anyway.
#[derive(Debug, Clone, Copy)]
struct Stat {
    size: u32,
    modified: Option<NonZeroU32>,
}

impl Stat {
    fn new(size: u64, modified: Option<UnixSecs>) -> Stat {
        Stat {
            size: u32::try_from(size).unwrap_or(u32::MAX),
            modified: modified
                .and_then(|t| u32::try_from(t.get()).ok())
                .and_then(NonZeroU32::new),
        }
    }
}

/// Room kept in the lists for recordings made since the last scan, so that a rescan after a
/// capture does not have to grow them (growing copies a list: 12 KB for 1000 recordings).
const SCAN_SLACK: usize = 8;

/// Sorts the two parallel lists by id, highest first, and drops repeated ids, all in place
/// (heapsort: no buffer, because the internal heap is what is scarce).
fn newest_first(ids: &mut Vec<RecordingId>, stats: &mut Vec<Stat>) {
    let n = ids.len();
    for root in (0..n / 2).rev() {
        sift_down(ids, stats, root, n);
    }
    for end in (1..n).rev() {
        ids.swap(0, end);
        stats.swap(0, end);
        sift_down(ids, stats, 0, end);
    }
    let mut kept = 0;
    for i in 0..n {
        if kept == 0 || ids[i] != ids[kept - 1] {
            ids[kept] = ids[i];
            stats[kept] = stats[i];
            kept += 1;
        }
    }
    ids.truncate(kept);
    stats.truncate(kept);
}

/// The heap is ordered so that the lowest id is at the root: the extraction then leaves the
/// highest id first.
fn sift_down(ids: &mut [RecordingId], stats: &mut [Stat], mut root: usize, end: usize) {
    loop {
        let mut child = 2 * root + 1;
        if child >= end {
            return;
        }
        if child + 1 < end && ids[child + 1] < ids[child] {
            child += 1;
        }
        if ids[child] >= ids[root] {
            return;
        }
        ids.swap(root, child);
        stats.swap(root, child);
        root = child;
    }
}

/// The recordings folder of one card.
#[derive(Debug)]
pub struct Library<V: Vfs> {
    pub(crate) vfs: V,
    /// Usable recordings, newest (highest number) first.
    pub(crate) ids: Vec<RecordingId>,
    /// Size and timestamp of `ids[i]` from the scan.
    stats: Vec<Stat>,
    /// Memos with a transcript (`R#######.TXT`, not empty), newest first.
    transcripts: Vec<RecordingId>,
    /// Leftovers of an interrupted transcript write (`R#######.TMP`), newest first.
    temps: Vec<RecordingId>,
    /// Highest number in any name of the right shape, usable or not: a name that is taken stays
    /// taken.
    highest_used: Option<u32>,
}

impl<V: Vfs> Library<V> {
    /// An empty library; call [`Library::scan`] before using it.
    pub fn new(vfs: V) -> Library<V> {
        Library {
            vfs,
            ids: Vec::new(),
            stats: Vec::new(),
            transcripts: Vec::new(),
            temps: Vec::new(),
            highest_used: None,
        }
    }

    /// The file API, for capture and playback.
    pub fn vfs_mut(&mut self) -> &mut V {
        &mut self.vfs
    }

    /// Reads the folder: a candidate is a file named `R` + 7 digits + `.WAV` with more than 44
    /// bytes. Everything else is left alone, not even opened; the names of
    /// transcripts (`.TXT`) and their leftovers (`.TMP`) are only noted. An absent folder is an
    /// empty library; any other error leaves an empty list (the card is not usable then).
    ///
    /// The folder is walked entry by entry and only a candidate's id and packed stat are kept
    /// (12 bytes). The two lists are rebuilt in the memory of the old ones, with room for
    /// [`SCAN_SLACK`] more recordings, and sorted in place: a rescan after a capture costs the
    /// internal heap nothing at the peak (T073c: copies of the lists took 25 to 33 KB of the
    /// 52 KB that were free with the codec open).
    pub fn scan(&mut self) -> io::Result<()> {
        let room = self.ids.len() + SCAN_SLACK;
        self.ids.clear();
        self.stats.clear();
        self.ids.reserve_exact(room);
        self.stats.reserve_exact(room);
        let (ids, stats) = (&mut self.ids, &mut self.stats);
        let (transcripts, temps) = (&mut self.transcripts, &mut self.temps);
        transcripts.clear();
        temps.clear();
        let mut highest: Option<u32> = None;
        let walked = self.vfs.visit_dir(RECORDINGS_DIR, &mut |entry| {
            let Some(id) = RecordingId::parse_file_name(entry.name) else {
                if entry.is_dir {
                    return;
                }
                if let Some(id) = RecordingId::parse_with_extension(entry.name, "TXT") {
                    if entry.size > 0 {
                        transcripts.push(id);
                    }
                } else if let Some(id) = RecordingId::parse_with_extension(entry.name, "TMP") {
                    temps.push(id);
                }
                return;
            };
            highest = highest.max(Some(id.number()));
            if !entry.is_dir && entry.size > WAV_HEADER_LEN {
                ids.push(id);
                stats.push(Stat::new(entry.size, entry.modified));
            }
        });
        match walked {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.clear_scan();
                highest = None;
            }
            Err(e) => {
                self.clear_scan();
                return Err(e);
            }
        }
        newest_first(&mut self.ids, &mut self.stats);
        self.transcripts.sort_unstable();
        self.transcripts.reverse();
        self.temps.sort_unstable();
        self.temps.reverse();
        // Only a clear surplus is given back: a shrink may move a list, which costs a copy.
        if self.ids.capacity() > self.ids.len() + 4 * SCAN_SLACK {
            self.ids.shrink_to(self.ids.len() + SCAN_SLACK);
            self.stats.shrink_to(self.stats.len() + SCAN_SLACK);
        }
        self.highest_used = highest;
        Ok(())
    }

    fn clear_scan(&mut self) {
        self.ids.clear();
        self.stats.clear();
        self.transcripts.clear();
        self.temps.clear();
    }

    /// Whether the last scan saw a transcript file for the memo.
    pub fn has_transcript(&self, id: RecordingId) -> bool {
        self.transcripts.binary_search_by(|p| id.cmp(p)).is_ok()
    }

    /// The memos with a transcript file at the last scan, newest first (not only those that
    /// still have a recording).
    pub fn transcript_ids(&self) -> &[RecordingId] {
        &self.transcripts
    }

    /// Transcript leftovers seen at the last scan, newest first.
    pub fn temp_ids(&self) -> &[RecordingId] {
        &self.temps
    }

    /// The usable recordings, newest first.
    pub fn ids(&self) -> &[RecordingId] {
        &self.ids
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// The number for the next capture: one above the highest name in the folder (1 for an empty
    /// or absent folder). `None` at the last number: the card counts as full.
    pub fn next_id(&self) -> Option<RecordingId> {
        match self.highest_used {
            None => Some(RecordingId::FIRST),
            Some(n) => RecordingId::new(n)?.next(),
        }
    }

    /// Removes a recording and nothing else: the file of that recording and no
    /// other file, no folder and nothing outside the recordings folder. The deletion cannot be
    /// undone. The list is not changed here; the caller rescans.
    pub fn delete(&mut self, id: RecordingId) -> io::Result<()> {
        self.vfs.remove(&recording_path(id))
    }

    /// Size and date of the requested recordings, from the last scan: no card access, so the
    /// first screen costs the one directory pass and nothing more (measured on the board: 164 ms for 1000
    /// files, a `stat` per row would add about 0.3 s against `P_LIST_TIME`). Lengths come from
    /// the file size, so they are right even before a header is repaired. A timestamp outside
    /// `P_RTC_YEAR` (the FAT default of 1980, a clock that was never set) is no date;
    /// converting an instant to local time is the view's job. Ids that are not in
    /// the last scan are reported as unusable.
    pub fn meta(&self, ids: &[RecordingId]) -> Fetched {
        let mut fetched = Fetched::default();
        for &id in ids {
            match self.find(id) {
                Some(meta) => fetched.found.push(meta),
                None => fetched.unusable.push(id),
            }
        }
        fetched
    }

    /// One recording of the last scan, as [`Library::meta`] reports it.
    pub fn find(&self, id: RecordingId) -> Option<Meta> {
        let at = self.ids.binary_search_by(|p| id.cmp(p)).ok()?;
        self.meta_at(at)
    }

    fn meta_at(&self, at: usize) -> Option<Meta> {
        let Stat { size, modified } = self.stats[at];
        let recorded_at = modified
            .map(|t| UnixSecs::new(i64::from(t.get())))
            .filter(|&t| is_plausible_time(t));
        Meta::new(self.ids[at], u64::from(size), recorded_at)
    }

    /// One page of the web list: the recordings of the last scan newest
    /// first from `offset`, at most `count`, without `skip` (the recording being captured; it
    /// does not count in the total either). Answered from memory, no card access.
    pub fn page(&self, offset: usize, count: usize, skip: Option<RecordingId>) -> Page {
        self.page_of(offset, count, skip, Pick::Every)
    }

    /// [`Library::page`] over some of the recordings: the total is
    /// the number of recordings the pick lets through that are on the card, not the one being
    /// captured.
    pub fn page_of(
        &self,
        offset: usize,
        count: usize,
        skip: Option<RecordingId>,
        pick: Pick<'_>,
    ) -> Page {
        let wanted = |at: usize| Some(self.ids[at]) != skip && pick.lets(self.ids[at]);
        let total = (0..self.ids.len()).filter(|&at| wanted(at)).count();
        let rows = (0..self.ids.len())
            .filter(|&at| wanted(at))
            .skip(offset)
            .take(count)
            .filter_map(|at| self.meta_at(at))
            .collect();
        Page {
            total,
            offset,
            rows,
        }
    }
}

/// Which recordings a page draws from. The slices are in recording order (ascending).
#[derive(Debug, Clone, Copy)]
pub enum Pick<'a> {
    Every,
    /// Every recording but these (the answers of questions are not memos).
    Without(&'a [RecordingId]),
    /// Only these (the memos a tag or a project names).
    Only(&'a [RecordingId]),
}

impl Pick<'_> {
    fn lets(&self, id: RecordingId) -> bool {
        match self {
            Pick::Every => true,
            Pick::Without(ids) => ids.binary_search(&id).is_err(),
            Pick::Only(ids) => ids.binary_search(&id).is_ok(),
        }
    }
}

/// One page of the recordings list for the web page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// Recordings in all, the one being captured not counted.
    pub total: usize,
    pub offset: usize,
    /// Newest first; empty when `offset` is past the end.
    pub rows: Vec<Meta>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fault::FaultVfs;
    use crate::test_support::{ensure_dir, id, write_plain, write_recording, TempCard};
    use crate::vfs::{FileStat, StdVfs};
    use nota_core::recording::WAV_HEADER_LEN;
    use nota_core::UnixSecs;
    use std::io::{Seek, Write};
    use std::sync::{Arc, Mutex};

    fn numbers<V: Vfs>(lib: &Library<V>) -> Vec<u32> {
        lib.ids().iter().map(|i| i.number()).collect()
    }

    #[test]
    fn an_absent_folder_is_an_empty_library_and_the_first_number_is_one() -> io::Result<()> {
        let card = TempCard::new("absent")?;
        let mut lib = Library::new(card.vfs());
        lib.scan()?;
        assert!(lib.is_empty());
        assert_eq!(lib.next_id(), Some(RecordingId::FIRST));
        assert!(
            !card.path(RECORDINGS_DIR).exists(),
            "scan never creates the folder"
        );
        Ok(())
    }

    #[test]
    fn an_empty_folder_is_an_empty_library() -> io::Result<()> {
        let card = TempCard::new("empty")?;
        let mut vfs = card.vfs();
        ensure_dir(&mut vfs)?;
        let mut lib = Library::new(vfs);
        lib.scan()?;
        assert_eq!((lib.len(), lib.next_id()), (0, Some(RecordingId::FIRST)));
        Ok(())
    }

    #[test]
    fn recordings_are_listed_newest_first_and_the_next_number_follows_the_highest() -> io::Result<()>
    {
        let card = TempCard::new("order")?;
        let mut vfs = card.vfs();
        for n in [3, 1, 12, 7] {
            write_recording(&mut vfs, n, 2_000, 2_000)?;
        }
        let mut lib = Library::new(vfs);
        lib.scan()?;
        assert_eq!(numbers(&lib), [12, 7, 3, 1]);
        assert_eq!(lib.next_id(), Some(id(13)));
        Ok(())
    }

    #[test]
    fn only_files_with_more_than_the_header_are_candidates() -> io::Result<()> {
        let card = TempCard::new("size")?;
        let mut vfs = card.vfs();
        write_plain(&mut vfs, &id(1).file_name(), 0)?;
        write_plain(&mut vfs, &id(2).file_name(), WAV_HEADER_LEN as usize)?;
        write_plain(&mut vfs, &id(3).file_name(), WAV_HEADER_LEN as usize + 1)?;
        write_recording(&mut vfs, 4, 2, 2)?;
        let mut lib = Library::new(vfs);
        lib.scan()?;
        assert_eq!(numbers(&lib), [4, 3]);
        Ok(())
    }

    #[test]
    fn foreign_files_are_ignored_and_never_touched() -> io::Result<()> {
        let card = TempCard::new("foreign")?;
        let mut vfs = card.vfs();
        let foreign = [
            "NOTES.TXT",
            "R000001.WAV",
            "R00000001.WAV",
            "R0000001.TXT",
            "R0000001.WAVE",
            "X0000001.WAV",
            "R000000A.WAV",
        ];
        for name in foreign {
            write_plain(&mut vfs, name, 500)?;
        }
        write_recording(&mut vfs, 5, 1_000, 1_000)?;
        let before: Vec<_> = foreign
            .iter()
            .map(|n| std::fs::read(card.path(&format!("{RECORDINGS_DIR}/{n}"))))
            .collect::<io::Result<_>>()?;
        let mut lib = Library::new(vfs);
        lib.scan()?;
        assert_eq!(numbers(&lib), [5]);
        assert_eq!(lib.next_id(), Some(id(6)));
        let after: Vec<_> = foreign
            .iter()
            .map(|n| std::fs::read(card.path(&format!("{RECORDINGS_DIR}/{n}"))))
            .collect::<io::Result<_>>()?;
        assert_eq!(before, after);
        let mut listed = std::fs::read_dir(card.path(RECORDINGS_DIR))?.count();
        listed -= foreign.len() + 1;
        assert_eq!(listed, 0, "no file was added or removed");
        Ok(())
    }

    #[test]
    fn a_folder_with_a_recording_name_is_not_a_recording_but_its_number_is_taken() -> io::Result<()>
    {
        let card = TempCard::new("dirname")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 2, 400, 400)?;
        vfs.create_dir(&format!("{RECORDINGS_DIR}/{}", id(9).file_name()))?;
        let mut lib = Library::new(vfs);
        lib.scan()?;
        assert_eq!(numbers(&lib), [2]);
        assert_eq!(lib.next_id(), Some(id(10)));
        Ok(())
    }

    #[test]
    fn an_unusable_file_keeps_its_number_taken() -> io::Result<()> {
        let card = TempCard::new("taken")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 2, 400, 400)?;
        write_plain(&mut vfs, &id(8).file_name(), 0)?;
        let mut lib = Library::new(vfs);
        lib.scan()?;
        assert_eq!(numbers(&lib), [2]);
        assert_eq!(
            lib.next_id(),
            Some(id(9)),
            "the next number skips the existing R0000008.WAV"
        );
        Ok(())
    }

    #[test]
    fn a_deleted_number_is_reused_only_when_nothing_higher_exists() -> io::Result<()> {
        let card = TempCard::new("reuse")?;
        let mut vfs = card.vfs();
        for n in [1, 2, 3] {
            write_recording(&mut vfs, n, 400, 400)?;
        }
        let mut lib = Library::new(vfs);
        lib.vfs_mut().remove(&recording_path(id(2)))?;
        lib.scan()?;
        assert_eq!(lib.next_id(), Some(id(4)), "2 is a gap below 3");
        lib.vfs_mut().remove(&recording_path(id(3)))?;
        lib.scan()?;
        assert_eq!(lib.next_id(), Some(id(2)), "nothing above 1 is left");
        Ok(())
    }

    #[test]
    fn the_last_number_is_refused() -> io::Result<()> {
        let card = TempCard::new("max")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, RecordingId::MAX, 400, 400)?;
        let mut lib = Library::new(vfs);
        lib.scan()?;
        assert_eq!(numbers(&lib), [RecordingId::MAX]);
        assert_eq!(lib.next_id(), None);
        Ok(())
    }

    #[test]
    fn a_thousand_files_are_listed_newest_first() -> io::Result<()> {
        let card = TempCard::new("thousand")?;
        let mut vfs = card.vfs();
        for n in 1..=1_000 {
            write_recording(&mut vfs, n, 2, 2)?;
        }
        write_plain(&mut vfs, "README.TXT", 10)?;
        let mut lib = Library::new(vfs);
        lib.scan()?;
        assert_eq!(lib.len(), 1_000);
        assert_eq!(numbers(&lib), (1..=1_000).rev().collect::<Vec<_>>());
        assert_eq!(lib.next_id(), Some(id(1_001)));
        Ok(())
    }

    #[test]
    fn a_rescan_sees_new_and_removed_files() -> io::Result<()> {
        let card = TempCard::new("rescan")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 400, 400)?;
        let mut lib = Library::new(vfs);
        lib.scan()?;
        assert_eq!(numbers(&lib), [1]);
        write_recording(lib.vfs_mut(), 2, 400, 400)?;
        lib.vfs_mut().remove(&recording_path(id(1)))?;
        lib.scan()?;
        assert_eq!(numbers(&lib), [2]);
        Ok(())
    }

    #[test]
    fn delete_removes_the_recording_and_nothing_else() -> io::Result<()> {
        let card = TempCard::new("delete")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 400, 400)?;
        write_recording(&mut vfs, 2, 400, 400)?;
        write_plain(&mut vfs, "NOTES.TXT", 100)?;
        let mut lib = Library::new(vfs);
        lib.scan()?;
        lib.delete(id(1))?;
        lib.scan()?;
        assert_eq!(numbers(&lib), [2]);
        assert!(card
            .path(&format!("{RECORDINGS_DIR}/{}", id(2).file_name()))
            .exists());
        assert!(card.path(&format!("{RECORDINGS_DIR}/NOTES.TXT")).exists());
        assert!(lib.delete(id(1)).is_err(), "it is gone");
        Ok(())
    }

    #[test]
    fn a_failing_card_is_an_error_and_leaves_an_empty_list() -> io::Result<()> {
        let card = TempCard::new("fault")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 400, 400)?;
        let vfs = FaultVfs::new(vfs);
        let control = vfs.control();
        let mut lib = Library::new(vfs);
        lib.scan()?;
        control.vanish();
        assert_eq!(
            lib.scan().map_err(|e| e.kind()),
            Err(io::ErrorKind::NotConnected)
        );
        assert!(lib.is_empty());
        control.clear();
        assert!(lib.scan().is_ok());
        assert_eq!(numbers(&lib), [1]);
        Ok(())
    }

    #[test]
    fn scanning_a_thousand_files_is_fast_on_the_host() -> io::Result<()> {
        let card = TempCard::new("bench")?;
        let mut vfs = card.vfs();
        for n in 1..=1_000 {
            write_recording(&mut vfs, n, 2, 2)?;
        }
        let mut lib = Library::new(vfs);
        let started = std::time::Instant::now();
        lib.scan()?;
        let took = started.elapsed();
        assert_eq!(lib.len(), 1_000);
        assert!(took.as_secs() < 2, "scan took {took:?}");
        println!("BENCH| scan of 1000 files: {took:?}");
        Ok(())
    }

    #[test]
    fn the_lists_of_a_scan_have_little_room_to_spare() {
        use crate::memvfs::MemVfs;
        let card = MemVfs::new();
        card.put(nota_core::card_path!("R0000999.WAV"), &[0; 100]);
        for n in 1..=1_000 {
            card.put(
                &format!("{}/R{n:07}.WAV", nota_core::card_root!()),
                &[0; 100],
            );
            card.put(
                &format!("{}/N{n:07}.TXT", nota_core::card_root!()),
                &[0; 100],
            );
        }
        let mut lib = Library::new(card);
        lib.scan().expect("scan");
        assert_eq!(lib.len(), 1_000);
        assert!(lib.ids.capacity() <= 1_000 + 4 * SCAN_SLACK);
        assert!(lib.stats.capacity() <= 1_000 + 4 * SCAN_SLACK);
        assert_eq!(std::mem::size_of::<Stat>(), 8, "8 bytes per recording");
    }

    #[test]
    fn a_rescan_after_a_capture_reuses_the_memory_of_the_lists() {
        use crate::memvfs::MemVfs;
        let card = MemVfs::new();
        for n in 1..=1_000 {
            card.put(
                &format!("{}/R{n:07}.WAV", nota_core::card_root!()),
                &[0; 100],
            );
        }
        let mut lib = Library::new(card.clone());
        lib.scan().expect("scan");
        let (ids_at, stats_at) = (lib.ids.as_ptr(), lib.stats.as_ptr());
        let (ids_cap, stats_cap) = (lib.ids.capacity(), lib.stats.capacity());
        for n in 1_001..=1_003 {
            card.put(
                &format!("{}/R{n:07}.WAV", nota_core::card_root!()),
                &[0; 100],
            );
            lib.scan().expect("rescan");
        }
        assert_eq!(lib.len(), 1_003);
        assert_eq!(lib.ids()[0].number(), 1_003);
        assert_eq!(
            (lib.ids.as_ptr(), lib.stats.as_ptr()),
            (ids_at, stats_at),
            "the lists were not moved"
        );
        assert!(lib.ids.capacity() <= ids_cap.max(1_003 + SCAN_SLACK));
        assert!(lib.stats.capacity() <= stats_cap.max(1_003 + SCAN_SLACK));
    }

    proptest::proptest! {
        #[test]
        fn newest_first_sorts_descending_drops_repeats_and_keeps_the_pairs(
            numbers in proptest::collection::vec(1_u32..60, 0..200)
        ) {
            let mut ids: Vec<RecordingId> = numbers.iter().filter_map(|&n| RecordingId::new(n)).collect();
            let mut stats: Vec<Stat> = numbers.iter().map(|&n| Stat::new(u64::from(n), None)).collect();
            newest_first(&mut ids, &mut stats);
            let mut expected: Vec<u32> = numbers.clone();
            expected.sort_unstable_by(|a, b| b.cmp(a));
            expected.dedup();
            proptest::prop_assert_eq!(ids.iter().map(|i| i.number()).collect::<Vec<_>>(), expected);
            proptest::prop_assert!(ids.iter().zip(&stats).all(|(i, s)| s.size == i.number()));
        }
    }

    #[test]
    fn a_packed_stat_keeps_a_size_below_4_gib_and_any_date_that_is_one() {
        let at = |t: i64| {
            Stat::new(1, Some(UnixSecs::new(t)))
                .modified
                .map(|m| m.get())
        };
        assert_eq!(Stat::new(3_000_000_000, None).size, 3_000_000_000);
        assert_eq!(Stat::new(u64::MAX, None).size, u32::MAX);
        assert_eq!(at(1_760_000_000), Some(1_760_000_000));
        assert_eq!(at(0), None);
        assert_eq!(at(-5), None);
        assert_eq!(at(1 << 33), None);
        assert_eq!(Stat::new(1, None).modified, None);
    }

    /// Counts the `stat` calls that reach the card, by path.
    struct CountingVfs {
        inner: StdVfs,
        stats: Arc<Mutex<Vec<String>>>,
    }

    impl Vfs for CountingVfs {
        type File = <StdVfs as Vfs>::File;

        fn list_names(&mut self, dir: &str) -> io::Result<Vec<String>> {
            self.inner.list_names(dir)
        }

        fn stat(&mut self, path: &str) -> io::Result<FileStat> {
            self.stats
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(path.to_string());
            self.inner.stat(path)
        }

        fn create_dir(&mut self, dir: &str) -> io::Result<()> {
            self.inner.create_dir(dir)
        }

        fn create_new(&mut self, path: &str) -> io::Result<Self::File> {
            self.inner.create_new(path)
        }

        fn open_read(&mut self, path: &str) -> io::Result<Self::File> {
            self.inner.open_read(path)
        }

        fn open_rw(&mut self, path: &str) -> io::Result<Self::File> {
            self.inner.open_rw(path)
        }

        fn remove(&mut self, path: &str) -> io::Result<()> {
            self.inner.remove(path)
        }

        fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
            self.inner.rename(from, to)
        }

        fn set_modified(&mut self, path: &str, t: UnixSecs) -> io::Result<()> {
            self.inner.set_modified(path, t)
        }
    }

    type StatLog = Arc<Mutex<Vec<String>>>;

    /// A library over a counting card; scan stats are not counted.
    fn counted(card: &TempCard) -> io::Result<(Library<CountingVfs>, StatLog)> {
        let stats = Arc::new(Mutex::new(Vec::new()));
        let mut lib = Library::new(CountingVfs {
            inner: card.vfs(),
            stats: Arc::clone(&stats),
        });
        lib.scan()?;
        stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        Ok((lib, stats))
    }

    fn stat_count(stats: &StatLog) -> usize {
        stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    const T2026: i64 = 1_768_478_400; // 2026-01-15 12:00:00 UTC

    #[test]
    fn meta_gives_length_from_the_size_and_the_date_from_the_timestamp() -> io::Result<()> {
        let card = TempCard::new("meta")?;
        let mut vfs = card.vfs();
        // 20 s and 31 999 bytes of audio (an odd count); the header lies about it.
        write_recording(&mut vfs, 7, 20 * 32_000 + 31_999, 2)?;
        vfs.set_modified(&recording_path(id(7)), UnixSecs::new(T2026))?;
        let mut lib = Library::new(vfs);
        lib.scan()?;
        let got = lib.meta(&[id(7)]);
        assert!(got.unusable.is_empty());
        let [meta] = got.found[..] else {
            panic!("one entry expected")
        };
        assert_eq!(meta.id(), id(7));
        assert_eq!(meta.length_secs(), 20);
        assert_eq!(meta.recorded_at(), Some(UnixSecs::new(T2026)));
        assert_eq!(meta.size_bytes(), WAV_HEADER_LEN + 20 * 32_000 + 31_999);
        Ok(())
    }

    #[test]
    fn an_implausible_timestamp_means_the_date_is_unknown() -> io::Result<()> {
        let card = TempCard::new("implausible")?;
        let mut vfs = card.vfs();
        for (n, secs) in [(1, 315_532_800), (2, 4_102_444_800), (3, T2026)] {
            write_recording(&mut vfs, n, 640, 640)?;
            vfs.set_modified(&recording_path(id(n)), UnixSecs::new(secs))?;
        }
        let mut lib = Library::new(vfs);
        lib.scan()?;
        let dates: Vec<_> = lib
            .meta(&[id(1), id(2), id(3)])
            .found
            .iter()
            .map(|m| m.recorded_at())
            .collect();
        assert_eq!(dates, [None, None, Some(UnixSecs::new(T2026))]);
        Ok(())
    }

    #[test]
    fn meta_follows_the_request_and_never_touches_the_card() -> io::Result<()> {
        let card = TempCard::new("window")?;
        let mut vfs = card.vfs();
        for n in 1..=50 {
            write_recording(&mut vfs, n, 640 * n as usize, 640)?;
        }
        let (lib, stats) = counted(&card)?;
        let got = lib.meta(&[id(50), id(2), id(49)]);
        let sizes: Vec<_> = got.found.iter().map(|m| (m.id(), m.size_bytes())).collect();
        assert_eq!(
            sizes,
            [
                (id(50), 44 + 32_000),
                (id(2), 44 + 1_280),
                (id(49), 44 + 31_360)
            ]
        );
        assert_eq!(stat_count(&stats), 0, "answered from the scan");
        assert_eq!(lib.meta(&[]), Fetched::default());
        Ok(())
    }

    #[test]
    fn meta_reflects_the_last_scan_and_a_rescan_updates_it() -> io::Result<()> {
        let card = TempCard::new("stale")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 640, 640)?;
        let mut lib = Library::new(vfs);
        lib.scan()?;
        assert_eq!(lib.meta(&[id(1)]).found[0].size_bytes(), 44 + 640);
        let mut f = lib.vfs_mut().open_rw(&recording_path(id(1)))?;
        f.seek(std::io::SeekFrom::End(0))?;
        f.write_all(&[0; 640])?;
        drop(f);
        assert_eq!(lib.meta(&[id(1)]).found[0].size_bytes(), 44 + 640);
        lib.scan()?;
        assert_eq!(lib.meta(&[id(1)]).found[0].size_bytes(), 44 + 1_280);
        Ok(())
    }

    #[test]
    fn an_id_outside_the_scan_is_unusable() -> io::Result<()> {
        let card = TempCard::new("unknown")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 2, 640, 640)?;
        write_plain(&mut vfs, &id(3).file_name(), 44)?;
        let mut lib = Library::new(vfs);
        lib.scan()?;
        let got = lib.meta(&[id(3), id(2), id(99)]);
        assert_eq!(
            got.found.iter().map(|m| m.id()).collect::<Vec<_>>(),
            [id(2)]
        );
        assert_eq!(got.unusable, [id(3), id(99)]);
        Ok(())
    }

    fn library_of(test: &str, numbers: &[u32]) -> io::Result<(TempCard, Library<StdVfs>)> {
        let card = TempCard::new(test)?;
        let mut vfs = card.vfs();
        for &n in numbers {
            write_recording(&mut vfs, n, 640, 640)?;
            vfs.set_modified(&recording_path(id(n)), UnixSecs::new(T2026 + i64::from(n)))?;
        }
        let mut lib = Library::new(vfs);
        lib.scan()?;
        Ok((card, lib))
    }

    fn page_numbers(page: &Page) -> Vec<u32> {
        page.rows.iter().map(|m| m.id().number()).collect()
    }

    #[test]
    fn a_page_is_newest_first_with_the_total_and_the_rows_from_the_offset() -> io::Result<()> {
        let numbers: Vec<u32> = (1..=12).collect();
        let (_card, lib) = library_of("page", &numbers)?;
        let first = lib.page(0, 5, None);
        assert_eq!((first.total, first.offset), (12, 0));
        assert_eq!(page_numbers(&first), [12, 11, 10, 9, 8]);
        assert_eq!(first.rows[0].recorded_at(), Some(UnixSecs::new(T2026 + 12)));
        assert_eq!(page_numbers(&lib.page(10, 5, None)), [2, 1]);
        let past = lib.page(40, 5, None);
        assert_eq!((past.total, past.rows.len()), (12, 0));
        assert!(lib.page(0, 0, None).rows.is_empty());
        Ok(())
    }

    #[test]
    fn a_page_can_leave_recordings_out_or_draw_from_some() -> io::Result<()> {
        let (_card, lib) = library_of("pick", &[1, 2, 3, 4, 5, 6])?;
        let out = [id(2), id(5), id(9)];
        let page = lib.page_of(0, 10, None, Pick::Without(&out));
        assert_eq!((page.total, page_numbers(&page)), (4, vec![6, 4, 3, 1]));
        let page = lib.page_of(1, 2, Some(id(6)), Pick::Without(&out));
        assert_eq!((page.total, page_numbers(&page)), (3, vec![3, 1]));
        let only = [id(1), id(4), id(9)];
        let page = lib.page_of(0, 10, None, Pick::Only(&only));
        assert_eq!((page.total, page_numbers(&page)), (2, vec![4, 1]));
        let page = lib.page_of(1, 1, None, Pick::Only(&only));
        assert_eq!((page.total, page_numbers(&page)), (2, vec![1]));
        assert_eq!(lib.page_of(0, 4, None, Pick::Every), lib.page(0, 4, None));
        Ok(())
    }

    #[test]
    fn the_recording_under_capture_is_neither_listed_nor_counted() -> io::Result<()> {
        let (_card, lib) = library_of("pageskip", &[1, 2, 3, 4, 5])?;
        let page = lib.page(0, 3, Some(id(5)));
        assert_eq!((page.total, page_numbers(&page)), (4, vec![4, 3, 2]));
        let page = lib.page(3, 3, Some(id(5)));
        assert_eq!((page.total, page_numbers(&page)), (4, vec![1]));
        let middle = lib.page(0, 10, Some(id(3)));
        assert_eq!((middle.total, page_numbers(&middle)), (4, vec![5, 4, 2, 1]));
        Ok(())
    }

    #[test]
    fn a_skipped_id_that_is_not_in_the_scan_changes_nothing() -> io::Result<()> {
        let (_card, lib) = library_of("pagenone", &[1, 2, 3])?;
        let page = lib.page(0, 10, Some(id(9)));
        assert_eq!((page.total, page_numbers(&page)), (3, vec![3, 2, 1]));
        Ok(())
    }

    #[test]
    fn an_empty_library_has_an_empty_page() -> io::Result<()> {
        let (_card, lib) = library_of("pageempty", &[])?;
        assert_eq!(
            lib.page(0, 50, None),
            Page {
                total: 0,
                offset: 0,
                rows: Vec::new()
            }
        );
        Ok(())
    }

    #[test]
    fn find_answers_from_the_scan_like_meta() -> io::Result<()> {
        let (_card, lib) = library_of("find", &[1, 2])?;
        let found = lib.find(id(2));
        assert_eq!(found.map(|m| m.size_bytes()), Some(684));
        assert_eq!(found, lib.meta(&[id(2)]).found.first().copied());
        assert_eq!(lib.find(id(3)), None);
        Ok(())
    }

    #[test]
    fn scan_and_window_of_a_thousand_files_on_the_host() -> io::Result<()> {
        let card = TempCard::new("benchmeta")?;
        let mut vfs = card.vfs();
        for n in 1..=1_000 {
            write_recording(&mut vfs, n, 640, 640)?;
            vfs.set_modified(&recording_path(id(n)), UnixSecs::new(T2026 + i64::from(n)))?;
        }
        let mut lib = Library::new(vfs);
        let started = std::time::Instant::now();
        lib.scan()?;
        let scanned = started.elapsed();
        let window: Vec<_> = (990..=1_000).rev().map(id).collect();
        let fetched = lib.meta(&window);
        let total = started.elapsed();
        assert_eq!(fetched.found.len(), 11);
        assert_eq!(
            fetched.found[0].recorded_at(),
            Some(UnixSecs::new(T2026 + 1_000))
        );
        assert!(total.as_secs() < 2, "scan + window took {total:?}");
        println!("BENCH| scan {scanned:?}, scan + 11 window rows {total:?} (1000 files, host, stat-per-name scan)");
        Ok(())
    }
}

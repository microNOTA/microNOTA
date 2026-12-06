// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The field log's files: text
//! appended once per session to `NOTA/LOG/FLD_nnnn.LOG` (events, crash records) and to
//! `NOTA/TELEM.TXT` (the session line), each file at most [`FILE_MAX`] bytes. Release builds
//! never call it.
//!
//! A write never takes the card below the room a recording needs, never creates
//! more than [`FILES_MAX`] event files (when the newest is full the lowest-numbered goes and the
//! numbering runs on, `FLD_0017.LOG`), and reports what it could not keep
//! instead of failing the session: the caller counts the loss in the next session line.

use std::io::{self, Seek, SeekFrom, Write};

use nota_core::params::{FLD_FILE_BYTES, K_FLD_FILES, P_FREE_START};

use crate::runlog::{file_name, parse_number};
use crate::vfs::{FileOps, Vfs};

/// The folder of the event files, inside our own folder.
pub const DIR: &str = nota_core::card_path!("LOG");
/// The tag of the event files: `FLD_0001.LOG`.
pub const TAG: &str = "FLD";
/// One file's size: the core's `FLD_FILE_BYTES`, 4 MiB, which `P_FLD_ROOM` is made of.
pub const FILE_MAX: u64 = FLD_FILE_BYTES;
/// The event files kept (`K_FLD_FILES`, 16 of [`FILE_MAX`] = `P_FLD_ROOM`): when the newest holds
/// [`FILE_MAX`] bytes the next number is used and the lowest-numbered file is removed first.
pub const FILES_MAX: u32 = K_FLD_FILES;
/// The numbers `FLD_nnnn.LOG` has room for.
const NUMBER_MAX: u32 = 9_999;

/// What became of one append.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// Written and synced.
    Written,
    /// Not written: the files are full, or the card has no room above the recording reserve.
    Dropped,
}

fn create_dir_if_missing<V: Vfs>(vfs: &mut V, dir: &str) -> io::Result<()> {
    match vfs.create_dir(dir) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    }
}

/// Appends `text` to `path` (created when missing) unless the file would pass [`FILE_MAX`].
/// Returns the file's size before the append, or `None` when it did not fit.
fn append_to<V: Vfs>(vfs: &mut V, path: &str, text: &str) -> io::Result<Option<u64>> {
    let mut file = match vfs.open_rw(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => vfs.create_new(path)?,
        Err(e) => return Err(e),
    };
    let size = file.seek(SeekFrom::End(0))?;
    if size + text.len() as u64 > FILE_MAX {
        return Ok(None);
    }
    file.write_all(text.as_bytes())?;
    file.sync()?;
    Ok(Some(size))
}

fn has_room(free: Option<u64>, len: usize) -> bool {
    free.is_none_or(|free| free >= P_FREE_START.get() + len as u64)
}

fn event_path(number: u32) -> String {
    format!("{DIR}/{}", file_name(TAG, number))
}

/// The numbers of the event files on the card, lowest first.
fn event_files<V: Vfs>(vfs: &mut V) -> io::Result<Vec<u32>> {
    let mut numbers: Vec<u32> = vfs
        .list_names(DIR)?
        .iter()
        .filter_map(|name| parse_number(TAG, name))
        .collect();
    numbers.sort_unstable();
    numbers.dedup();
    Ok(numbers)
}

/// Appends a block of event lines to the newest event file, or to the next number when it is full,
/// after the lowest-numbered files go beyond [`FILES_MAX`]. Dropped only when the card has no room
/// above the recording reserve, the block is larger than a file or the numbers are used up.
/// `free` is the card's free space when it is known.
pub fn append_events<V: Vfs>(vfs: &mut V, block: &str, free: Option<u64>) -> io::Result<Kept> {
    if block.len() as u64 > FILE_MAX || !has_room(free, block.len()) {
        return Ok(Kept::Dropped);
    }
    create_dir_if_missing(vfs, nota_core::card_root!())?;
    create_dir_if_missing(vfs, DIR)?;
    let mut files = event_files(vfs)?;
    let newest = files.last().copied().unwrap_or(1);
    if append_to(vfs, &event_path(newest), block)?.is_some() {
        return Ok(Kept::Written);
    }
    if newest >= NUMBER_MAX {
        return Ok(Kept::Dropped);
    }
    while files.len() >= FILES_MAX as usize {
        vfs.remove(&event_path(files.remove(0)))?;
    }
    let next = event_path(newest + 1);
    Ok(match append_to(vfs, &next, block)? {
        Some(_) => Kept::Written,
        None => Kept::Dropped,
    })
}

/// Appends a session line (and a newline) to `NOTA/TELEM.TXT`, which stops at [`FILE_MAX`] too.
pub fn append_session_line<V: Vfs>(vfs: &mut V, line: &str, free: Option<u64>) -> io::Result<Kept> {
    if !has_room(free, line.len() + 1) {
        return Ok(Kept::Dropped);
    }
    create_dir_if_missing(vfs, nota_core::card_root!())?;
    let text = format!("{line}\n");
    let kept = append_to(vfs, crate::telemetry::CARD_FILE, &text)?;
    Ok(if kept.is_some() {
        Kept::Written
    } else {
        Kept::Dropped
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memvfs::{MemVfs, Persistence};

    fn text(card: &MemVfs, path: &str) -> String {
        String::from_utf8(card.contents(path).unwrap_or_default()).unwrap_or_default()
    }

    const FIRST: &str = nota_core::card_path!("LOG/FLD_0001.LOG");
    const SECOND: &str = nota_core::card_path!("LOG/FLD_0002.LOG");

    #[test]
    fn the_first_block_makes_the_folders_and_the_file() {
        let mut card = MemVfs::new();
        assert_eq!(
            append_events(&mut card, "S,boot=1\n", None).unwrap(),
            Kept::Written
        );
        assert_eq!(text(&card, FIRST), "S,boot=1\n");
    }

    #[test]
    fn blocks_follow_each_other_and_survive_a_power_loss() {
        let mut card = MemVfs::new();
        append_events(&mut card, "S,boot=1\n", None).unwrap();
        append_events(&mut card, "S,boot=2\n", None).unwrap();
        let after = card.reboot(Persistence::Synced);
        assert_eq!(text(&after, FIRST), "S,boot=1\nS,boot=2\n");
    }

    #[test]
    fn a_full_file_moves_on_to_the_next_number() {
        let mut card = MemVfs::new();
        card.put(nota_core::card_path!("TELEM.TXT"), b"keep");
        card.put(FIRST, &vec![b'x'; FILE_MAX as usize - 10]);
        assert_eq!(
            append_events(&mut card, "0123456789\n", None).unwrap(),
            Kept::Written
        );
        assert_eq!(text(&card, SECOND), "0123456789\n");
        assert_eq!(
            append_events(&mut card, "next\n", None).unwrap(),
            Kept::Written
        );
        assert_eq!(text(&card, SECOND), "0123456789\nnext\n");
        assert_eq!(
            card.contents(nota_core::card_path!("TELEM.TXT")).unwrap(),
            b"keep"
        );
    }

    fn full(card: &mut MemVfs, numbers: std::ops::RangeInclusive<u32>) {
        for n in numbers {
            card.put(&event_path(n), &vec![b'x'; FILE_MAX as usize]);
        }
    }

    fn numbers(card: &mut MemVfs) -> Vec<u32> {
        event_files(card).unwrap()
    }

    #[test]
    fn the_room_is_sixteen_files_of_four_mib_and_the_core_agrees() {
        assert_eq!((FILES_MAX, FILE_MAX), (16, 4 * 1024 * 1024));
        assert_eq!(
            nota_core::params::P_FLD_ROOM.get(),
            u64::from(FILES_MAX) * FILE_MAX
        );
    }

    #[test]
    fn the_seventeenth_file_removes_the_first_and_the_numbers_run_on() {
        let mut card = MemVfs::new();
        card.put(nota_core::card_path!("LOG/X_0001.LOG"), b"other tag");
        full(&mut card, 1..=FILES_MAX);
        assert_eq!(numbers(&mut card), (1..=16).collect::<Vec<_>>());
        assert_eq!(
            append_events(&mut card, "S,boot=17\n", None).unwrap(),
            Kept::Written
        );
        assert_eq!(numbers(&mut card), (2..=17).collect::<Vec<_>>());
        assert_eq!(
            text(&card, nota_core::card_path!("LOG/FLD_0017.LOG")),
            "S,boot=17\n"
        );
        assert!(card.contents(FIRST).is_none());
        assert_eq!(
            text(&card, nota_core::card_path!("LOG/X_0001.LOG")),
            "other tag"
        );
        full(&mut card, 17..=17);
        append_events(&mut card, "S,boot=18\n", None).unwrap();
        assert_eq!(numbers(&mut card), (3..=18).collect::<Vec<_>>());
    }

    #[test]
    fn nothing_is_removed_while_the_files_fit_in_the_room() {
        let mut card = MemVfs::new();
        full(&mut card, 1..=FILES_MAX - 1);
        append_events(&mut card, "a\n", None).unwrap();
        assert_eq!(numbers(&mut card), (1..=16).collect::<Vec<_>>());
        assert_eq!(
            text(&card, nota_core::card_path!("LOG/FLD_0016.LOG")),
            "a\n"
        );
    }

    #[test]
    fn a_card_without_room_loses_nothing_it_has_and_a_big_block_is_dropped() {
        let mut card = MemVfs::new();
        full(&mut card, 1..=FILES_MAX);
        let reserve = P_FREE_START.get();
        assert_eq!(
            append_events(&mut card, "z\n", Some(reserve)).unwrap(),
            Kept::Dropped
        );
        assert_eq!(numbers(&mut card), (1..=16).collect::<Vec<_>>());
        let big = "y".repeat(FILE_MAX as usize + 1);
        assert_eq!(append_events(&mut card, &big, None).unwrap(), Kept::Dropped);
        assert_eq!(numbers(&mut card), (1..=16).collect::<Vec<_>>());
    }

    #[test]
    fn a_block_that_just_fits_is_written() {
        let mut card = MemVfs::new();
        card.put(FIRST, &vec![b'x'; FILE_MAX as usize - 3]);
        assert_eq!(
            append_events(&mut card, "abc", None).unwrap(),
            Kept::Written
        );
        assert_eq!(card.contents(FIRST).unwrap().len() as u64, FILE_MAX);
    }

    #[test]
    fn nothing_is_written_below_the_recording_reserve() {
        let mut card = MemVfs::new();
        let reserve = P_FREE_START.get();
        assert_eq!(
            append_events(&mut card, "S\n", Some(reserve)).unwrap(),
            Kept::Dropped
        );
        assert_eq!(
            append_session_line(&mut card, "T,boot=1", Some(reserve)).unwrap(),
            Kept::Dropped
        );
        assert!(
            card.contents(FIRST).is_none()
                && card.contents(nota_core::card_path!("TELEM.TXT")).is_none()
        );
        assert_eq!(
            append_events(&mut card, "S\n", Some(reserve + 2)).unwrap(),
            Kept::Written
        );
        assert_eq!(
            append_events(&mut card, "SS\n", Some(reserve + 2)).unwrap(),
            Kept::Dropped
        );
    }

    #[test]
    fn the_session_line_goes_to_the_telemetry_file_with_its_cap() {
        let mut card = MemVfs::new();
        assert_eq!(
            append_session_line(&mut card, "T,boot=1", None).unwrap(),
            Kept::Written
        );
        assert_eq!(
            text(&card, nota_core::card_path!("TELEM.TXT")),
            "T,boot=1\n"
        );
        card.put(
            nota_core::card_path!("TELEM.TXT"),
            &vec![b'x'; FILE_MAX as usize],
        );
        assert_eq!(
            append_session_line(&mut card, "T,boot=2", None).unwrap(),
            Kept::Dropped
        );
    }

    #[test]
    fn a_dead_card_is_an_error_and_other_files_stay() {
        let mut card = MemVfs::new();
        card.put(nota_core::card_path!("R0000001.WAV"), b"keep");
        append_events(&mut card, "S\n", None).unwrap();
        assert_eq!(
            card.contents(nota_core::card_path!("R0000001.WAV"))
                .unwrap(),
            b"keep"
        );
        card.cut_power();
        assert!(append_events(&mut card, "S\n", None).is_err());
    }

    #[test]
    fn the_names_are_fat_8_3_names() {
        for name in [file_name(TAG, 1), file_name(TAG, FILES_MAX)] {
            let (stem, extension) = name.split_once('.').unwrap_or_default();
            assert!((1..=8).contains(&stem.len()) && (1..=3).contains(&extension.len()));
        }
    }
}

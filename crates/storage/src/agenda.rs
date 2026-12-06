// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The master copy of the agenda on the card (the snapshot `NOTA/DATA/BASE.JSL`, the journal
//! `LOG.JSL`, the derived `INDEX.JSN`, a memo's open copy `NOTA/R0000123.ORG` and the organise
//! state `NOTA/ORG/R0000123.OGS`.
//!
//! The rules are `nota_core::agenda::journal`'s (what a line is, what a record does); this file
//! only keeps the bytes safe:
//!
//! * A record is one line with its checksum, written in one piece and `sync`ed ([`append`]). It is
//!   on the card whole or, after a power loss, a torn last line that [`load`] drops and heals away,
//!   so the memo it carried is *queued* again and nothing of it remains.
//! * A snapshot is written beside the old one and swapped in ([`compact`]); [`load`] finishes
//!   or undoes a swap that a power loss cut, whichever step it stopped at.
//! * Every other file is temp, `sync`, remove, `rename` (FAT's rename never replaces).
//!
//! Nothing here runs in the audio path; the `store` thread calls it between card jobs.
//! No error carries text from the data: a memo's words are private.

use std::collections::BTreeSet;
use std::io::{self, Read, Seek, SeekFrom, Write};

use nota_core::agenda::index::Index;
use nota_core::agenda::journal::{
    decode_record, encode_record, fold, read_snapshot, result_json, snapshot_lines, snapshot_tie,
    Folded, Record, Snapshot,
};
use nota_core::agenda::model::image::{decode as decode_image, Tie};
use nota_core::agenda::model::Agenda;
use nota_core::app::AgendaFailure;
use nota_core::organise::queue::{Entry as OrgEntry, StateFile, Stored, Unmentioned};
use nota_core::params::{K_AGENDA_DIR, K_ORG_DIR, P_ORG_MODEL};
use nota_core::{RecordingId, UnixSecs};

use crate::library::{Library, RECORDINGS_DIR};
use crate::transcript::{ignore_missing, replace_file, write_synced};
use crate::vfs::{FileOps, Vfs};

mod ogs;

pub use ogs::{Damaged, OgsEntry, OgsFile, OgsLine, OgsState};

/// The master copy's folder.
pub const DATA_DIR: &str = K_AGENDA_DIR;
/// The organise state files' folder.
pub const ORG_DIR: &str = K_ORG_DIR;

pub const BASE_PATH: &str = nota_core::card_path!("DATA/BASE.JSL");
pub const BASE_TEMP_PATH: &str = nota_core::card_path!("DATA/BASE.TMP");
pub const JOURNAL_PATH: &str = nota_core::card_path!("DATA/LOG.JSL");
pub const JOURNAL_TEMP_PATH: &str = nota_core::card_path!("DATA/LOG.TMP");
pub const INDEX_PATH: &str = nota_core::card_path!("DATA/INDEX.JSN");
pub const INDEX_TEMP_PATH: &str = nota_core::card_path!("DATA/INDEX.TMP");
/// The derived binary image of the folded agenda: a cache beside the snapshot it was
/// folded from, never read as the master copy.
pub const IMAGE_PATH: &str = nota_core::card_path!("DATA/BASE.IMG");
pub const IMAGE_TEMP_PATH: &str = nota_core::card_path!("DATA/BASE.IMT");

/// A full agenda's snapshot is 1.25 MB; a larger file is not ours.
const SNAPSHOT_READ_MAX: u64 = 4 << 20;
/// The journal passes `K_JOURNAL_COMPACT` (256 KiB) until a quiet moment; 16 times that is a file
/// that never compacts.
const JOURNAL_READ_MAX: u64 = 4 << 20;
/// The image of a full agenda is 0.6 MB; the snapshot's own limit is more than it can be.
const IMAGE_READ_MAX: u64 = SNAPSHOT_READ_MAX;
/// The end line of a snapshot is about 40 bytes; this many of the file's last bytes hold it.
const TIE_TAIL: usize = 128;
/// More than the derived index can be (titles of `P_CAPACITY` memos and a few dozen lines).
const INDEX_READ_MAX: u64 = 1 << 20;
/// The snapshot is written in pieces of this size.
const WRITE_CHUNK: usize = 4096;
/// A file is read in pieces of this size, with a tick after each (the full load runs in
/// 8 KiB pieces, so the watchdog is fed and a long read is a string of short card jobs).
const READ_PIECE: usize = 8 * 1024;

/// `NOTA/R0000123.ORG`, the memo's open copy beside its recording.
pub fn result_path(id: RecordingId) -> String {
    format!("{RECORDINGS_DIR}/{}.ORG", id.base_name())
}

/// The result being written. Not `.TMP`: that name is the transcript's and its scan removes it.
pub fn result_temp_path(id: RecordingId) -> String {
    format!("{RECORDINGS_DIR}/{}.OTM", id.base_name())
}

pub fn ogs_path(id: RecordingId) -> String {
    format!("{ORG_DIR}/{}.OGS", id.base_name())
}

fn ogs_temp_path(id: RecordingId) -> String {
    format!("{ORG_DIR}/{}.TMP", id.base_name())
}

fn invalid(e: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

pub(crate) fn ensure_dir<V: Vfs>(vfs: &mut V, dir: &str) -> io::Result<()> {
    match vfs.create_dir(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

/// `NOTA/DATA` with its parent: a card that has never held a recording has no `NOTA` yet, and
/// `create_dir` makes one level only (the first page edit failed once for that). Only a journal
/// record makes the folders: the index and a compaction follow a record, and the index written at
/// the load must not create a folder on a card that refuses to record (`app_record.rs`, "not even
/// the folder was made"). A memo's `.ORG` and `.OGS` need no such care: their recording made it.
fn ensure_data_dir<V: Vfs>(vfs: &mut V) -> io::Result<()> {
    ensure_dir(vfs, RECORDINGS_DIR)?;
    ensure_dir(vfs, DATA_DIR)
}

pub(crate) fn exists<V: Vfs>(vfs: &mut V, path: &str) -> io::Result<bool> {
    match vfs.stat(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// The whole file, or `None` if there is none; larger than `max` is `InvalidData`. Read in
/// [`READ_PIECE`]s; `tick` runs after each.
pub(crate) fn read_file<V: Vfs>(
    vfs: &mut V,
    path: &str,
    max: u64,
    tick: &mut dyn FnMut(),
) -> io::Result<Option<Vec<u8>>> {
    let size = match vfs.stat(path) {
        Ok(stat) => stat.size,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let too_large = || io::Error::new(io::ErrorKind::InvalidData, "file too large");
    if size > max {
        return Err(too_large());
    }
    let len = usize::try_from(size).map_err(|_| too_large())?;
    let mut file = vfs.open_read(path)?;
    let mut bytes = vec![0u8; len];
    let mut at = 0;
    while at < len {
        let end = (at + READ_PIECE).min(len);
        let n = file.read(&mut bytes[at..end])?;
        if n == 0 {
            break;
        }
        at += n;
        tick();
    }
    bytes.truncate(at);
    Ok(Some(bytes))
}

fn read_snapshot_file<V: Vfs>(
    vfs: &mut V,
    path: &str,
    tick: &mut dyn FnMut(),
) -> io::Result<Option<Snapshot>> {
    let Some(bytes) = read_file(vfs, path, SNAPSHOT_READ_MAX, tick)? else {
        return Ok(None);
    };
    let text =
        String::from_utf8(bytes).map_err(|_| invalid(nota_core::agenda::journal::Error::Syntax))?;
    read_snapshot(&text).map(Some).map_err(invalid)
}

// --- the journal ------------------------------------------------------------------------------

/// The journal as it was found.
struct Log {
    /// The records up to the first line that does not check.
    records: Vec<Record>,
    /// A line that does not check, and what follows it, was dropped.
    torn: bool,
    /// The bytes the file should hold instead, when it is not clean: the good lines, each with its
    /// line end.
    rewrite: Option<Vec<u8>>,
}

/// Reads records up to the first line that does not check. Returns them with the end of the good
/// part and whether anything after it was dropped.
fn parse_lines(bytes: &[u8]) -> (Vec<Record>, usize, bool) {
    let mut records = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let line_end = bytes[at..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(bytes.len(), |n| at + n);
        let record = std::str::from_utf8(&bytes[at..line_end])
            .ok()
            .and_then(|line| decode_record(line).ok());
        let Some(record) = record else {
            return (records, at, true);
        };
        records.push(record);
        at = (line_end + 1).min(bytes.len());
    }
    (records, at, false)
}

fn read_log<V: Vfs>(vfs: &mut V, tick: &mut dyn FnMut()) -> io::Result<Log> {
    let Some(mut bytes) = read_file(vfs, JOURNAL_PATH, JOURNAL_READ_MAX, tick)? else {
        return Ok(Log {
            records: Vec::new(),
            torn: false,
            rewrite: None,
        });
    };
    let (records, good_end, torn) = parse_lines(&bytes);
    let unterminated = bytes.last().is_some_and(|&b| b != b'\n');
    let rewrite = (torn || unterminated).then(|| {
        bytes.truncate(good_end);
        if bytes.last().is_some_and(|&b| b != b'\n') {
            bytes.push(b'\n');
        }
        bytes
    });
    Ok(Log {
        records,
        torn,
        rewrite,
    })
}

/// Replaces the journal by `content` through a temp file; nothing is left of the journal if
/// `content` is empty. A cut after the old journal is removed leaves a complete `LOG.TMP`, which
/// [`load`] promotes.
fn rewrite_log<V: Vfs>(vfs: &mut V, content: &[u8]) -> io::Result<()> {
    if content.is_empty() {
        ignore_missing(vfs.remove(JOURNAL_TEMP_PATH))?;
        return ignore_missing(vfs.remove(JOURNAL_PATH));
    }
    replace_file(vfs, JOURNAL_TEMP_PATH, JOURNAL_PATH, content)
}

/// What a power loss between the steps of a snapshot swap or a journal rewrite left behind.
fn tidy_temps<V: Vfs>(vfs: &mut V, tick: &mut dyn FnMut()) -> io::Result<()> {
    if exists(vfs, BASE_TEMP_PATH)? {
        let complete = if exists(vfs, BASE_PATH)? {
            false
        } else {
            match read_snapshot_file(vfs, BASE_TEMP_PATH, tick) {
                Ok(found) => found.is_some(),
                Err(e) if e.kind() == io::ErrorKind::InvalidData => false,
                Err(e) => return Err(e),
            }
        };
        if complete {
            vfs.rename(BASE_TEMP_PATH, BASE_PATH)?;
        } else {
            ignore_missing(vfs.remove(BASE_TEMP_PATH))?;
        }
    }
    ignore_missing(vfs.remove(IMAGE_TEMP_PATH))?;
    if let Some(bytes) = read_file(vfs, JOURNAL_TEMP_PATH, JOURNAL_READ_MAX, tick)? {
        let (_, good_end, torn) = parse_lines(&bytes);
        let whole = !torn && good_end == bytes.len() && bytes.last() == Some(&b'\n');
        if whole && !exists(vfs, JOURNAL_PATH)? {
            vfs.rename(JOURNAL_TEMP_PATH, JOURNAL_PATH)?;
        } else {
            ignore_missing(vfs.remove(JOURNAL_TEMP_PATH))?;
        }
    }
    Ok(())
}

/// What the card holds of the master copy.
#[derive(Debug)]
pub struct Loaded {
    /// `BASE.JSL`, or the empty agenda with `seq` 0 on a card with none.
    pub snapshot: Snapshot,
    /// The journal's records in order, those at or below the snapshot's `seq` included (the fold
    /// skips them) unless none is newer, when the journal is removed and none is returned.
    pub records: Vec<Record>,
    /// A last line that did not check (a power loss during [`append`]) was dropped. The journal is
    /// healed, so a second load reports `false`; the line's content is never reported.
    pub torn_tail: bool,
    /// `snapshot` came from the binary image, not from `BASE.JSL`'s text.
    pub from_image: bool,
}

/// Reads the snapshot and the journal, after finishing or undoing what a power loss cut:
///
/// * `BASE.TMP` beside a `BASE.JSL`, or one that is not whole, is removed; a whole one without
///   `BASE.JSL` is the new snapshot and is renamed.
/// * A line of the journal that does not check ends the journal there; it and what follows are
///   cut off the file, so the next [`append`] starts on a clean line.
/// * A journal with no record above the snapshot's `seq` is what a cut compaction leaves; it is
///   removed.
///
/// A `BASE.JSL` that does not check is an error (`InvalidData`), not an empty agenda: nothing is
/// written over a master copy the firmware cannot read.
pub fn load<V: Vfs>(vfs: &mut V) -> io::Result<Loaded> {
    load_ticking(vfs, &mut || {})
}

/// [`load`] with `tick` called after every 8 KiB piece read: the `store` thread feeds its
/// watchdog there.
pub fn load_ticking<V: Vfs>(vfs: &mut V, tick: &mut dyn FnMut()) -> io::Result<Loaded> {
    tidy_temps(vfs, tick)?;
    let image = read_image(vfs, tick);
    let from_image = image.is_some();
    let snapshot = match image {
        Some(snapshot) => snapshot,
        None => read_snapshot_file(vfs, BASE_PATH, tick)?.unwrap_or_else(Snapshot::empty),
    };
    let mut log = read_log(vfs, tick)?;
    let stale = log.records.iter().all(|r| r.seq <= snapshot.seq);
    if stale {
        if log.rewrite.is_some() || exists(vfs, JOURNAL_PATH)? {
            rewrite_log(vfs, &[])?;
        }
        log.records.clear();
    } else if let Some(content) = &log.rewrite {
        rewrite_log(vfs, content)?;
    }
    Ok(Loaded {
        snapshot,
        records: log.records,
        torn_tail: log.torn,
        from_image,
    })
}

/// The tie of the snapshot on the card: its length and its end line, read from the file's last
/// bytes (the lines before it are not read). `None` with no snapshot or no end line.
fn snapshot_tie_on_card<V: Vfs>(vfs: &mut V) -> io::Result<Option<Tie>> {
    let size = match vfs.stat(BASE_PATH) {
        Ok(stat) => stat.size,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let tail = TIE_TAIL.min(usize::try_from(size).unwrap_or(TIE_TAIL));
    let mut file = vfs.open_read(BASE_PATH)?;
    file.seek(SeekFrom::End(-(tail as i64)))?;
    let mut bytes = vec![0u8; tail];
    file.read_exact(&mut bytes)?;
    Ok(snapshot_tie(size, &bytes))
}

/// The snapshot from the binary image, when there is an image that belongs to the `BASE.JSL` now
/// on the card (its tie) and checks; `None` in every other case, whatever the reason (no image,
/// another snapshot, a damaged or cut file, another schema, a read error): the caller then reads
/// the text, which reports its own errors. The image is a cache, never the master copy.
fn read_image<V: Vfs>(vfs: &mut V, tick: &mut dyn FnMut()) -> Option<Snapshot> {
    if !exists(vfs, IMAGE_PATH).unwrap_or(false) {
        return None;
    }
    let tie = snapshot_tie_on_card(vfs).ok().flatten()?;
    let bytes = read_file(vfs, IMAGE_PATH, IMAGE_READ_MAX, tick)
        .ok()
        .flatten()?;
    let (seq, agenda) = decode_image(&bytes, tie).ok()?;
    Some(Snapshot { seq, agenda })
}

/// The journal's size, for deciding to [`compact`]; 0 with none.
pub fn journal_len<V: Vfs>(vfs: &mut V) -> io::Result<u64> {
    match vfs.stat(JOURNAL_PATH) {
        Ok(stat) => Ok(stat.size),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(e),
    }
}

/// Whether the journal ends on a line end (or is empty or absent): after a failed [`append`] it may
/// not.
fn journal_is_clean<V: Vfs>(vfs: &mut V) -> io::Result<bool> {
    let size = journal_len(vfs)?;
    if size == 0 {
        return Ok(true);
    }
    let mut file = vfs.open_read(JOURNAL_PATH)?;
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0u8; 1];
    file.read_exact(&mut last)?;
    Ok(last[0] == b'\n')
}

/// Adds one record to the journal: its line and checksum in one write, then `sync` (the commit
/// point). Creates `NOTA/DATA` and the file when needed. A journal that does not end
/// on a line end, which only a failed earlier append leaves, is healed first, so a line never
/// starts in the middle of another.
///
/// The record must have been checked with `validate` against the agenda it will be applied to.
pub fn append<V: Vfs>(vfs: &mut V, record: &Record) -> io::Result<()> {
    let line = encode_record(record).map_err(invalid)?;
    ensure_data_dir(vfs)?;
    if !journal_is_clean(vfs)? {
        if let Some(content) = read_log(vfs, &mut || {})?.rewrite {
            rewrite_log(vfs, &content)?;
        }
    }
    match vfs.open_rw(JOURNAL_PATH) {
        Ok(mut file) => {
            file.seek(SeekFrom::End(0))?;
            file.write_all(line.as_bytes())?;
            file.sync()
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            write_synced(vfs, JOURNAL_PATH, line.as_bytes())
        }
        Err(e) => Err(e),
    }
}

// --- the snapshot -----------------------------------------------------------------------------

fn write_snapshot<V: Vfs>(vfs: &mut V, agenda: &Agenda, seq: u64) -> io::Result<()> {
    let mut file = vfs.create_new(BASE_TEMP_PATH)?;
    let mut chunk = Vec::with_capacity(WRITE_CHUNK + 512);
    for line in snapshot_lines(agenda, seq) {
        chunk.extend_from_slice(line.map_err(invalid)?.as_bytes());
        if chunk.len() >= WRITE_CHUNK {
            file.write_all(&chunk)?;
            chunk.clear();
        }
    }
    file.write_all(&chunk)?;
    file.sync()
}

fn write_snapshot_text<V: Vfs>(
    vfs: &mut V,
    text: &str,
    keep_going: &mut dyn FnMut() -> bool,
) -> io::Result<()> {
    let mut file = vfs.create_new(BASE_TEMP_PATH)?;
    for piece in text.as_bytes().chunks(WRITE_CHUNK) {
        if !keep_going() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "compaction aborted",
            ));
        }
        file.write_all(piece)?;
    }
    file.sync()
}

/// Folds the journal into a new snapshot. `seq` is the `seq` of the last record applied to
/// `agenda`; the records at or below it are skipped at the next load, which is what makes every
/// step safe to cut:
///
/// 1. `BASE.TMP` is written whole and `sync`ed (the old files are untouched until then),
/// 2. `BASE.JSL` is removed, 3. `BASE.TMP` is renamed to `BASE.JSL`, 4. `LOG.JSL` is removed.
///
/// An error before step 2 leaves no trace; after it the card is still valid ([`load`] promotes a
/// whole `BASE.TMP`), and so it is after an error in step 4, which the caller may retry later.
/// The caller picks the quiet moment: no capture, no playback.
pub fn compact<V: Vfs>(vfs: &mut V, agenda: &Agenda, seq: u64) -> io::Result<()> {
    swap_in_snapshot(vfs, |vfs| write_snapshot(vfs, agenda, seq))
}

/// [`compact`] for a snapshot that the `app` thread already wrote out (`snapshot_lines` joined, the
/// end line last): the `store` thread does not hold the agenda. The text is not
/// checked here; [`load`] rejects a snapshot that does not check, and a cut leaves the old one.
pub fn compact_text<V: Vfs>(vfs: &mut V, snapshot: &str) -> io::Result<()> {
    compact_text_until(vfs, snapshot, &mut || true)
}

/// [`compact_text`] that asks `keep_going` before every 4 KiB piece it writes and stops with
/// `Interrupted` when it answers `false`: a capture or a playback is waiting for the card.
/// Nothing but `BASE.TMP` has been touched until the last piece is
/// written, and that is removed, so the old snapshot and journal stay as they were.
pub fn compact_text_until<V: Vfs>(
    vfs: &mut V,
    snapshot: &str,
    keep_going: &mut dyn FnMut() -> bool,
) -> io::Result<()> {
    swap_in_snapshot(vfs, |vfs| write_snapshot_text(vfs, snapshot, keep_going))
}

fn swap_in_snapshot<V: Vfs>(
    vfs: &mut V,
    write: impl FnOnce(&mut V) -> io::Result<()>,
) -> io::Result<()> {
    ensure_dir(vfs, DATA_DIR)?;
    ignore_missing(vfs.remove(BASE_TEMP_PATH))?;
    if let Err(e) = write(vfs) {
        // A leftover is removed by the next compaction or load; the write's error is the one to report.
        let _ = vfs.remove(BASE_TEMP_PATH);
        return Err(e);
    }
    ignore_missing(vfs.remove(BASE_PATH))?;
    vfs.rename(BASE_TEMP_PATH, BASE_PATH)?;
    ignore_missing(vfs.remove(JOURNAL_PATH))
}

/// Writes the binary image of the folded agenda beside the snapshot it was made for:
/// temp, `sync`, remove the old, `rename`. Call it after [`compact_text_until`] has swapped the
/// snapshot in. A cut at any step leaves the old image, which no longer matches the snapshot, or
/// none, and [`load`] reads the text then; a `BASE.IMT` left behind is removed at the next load.
/// `keep_going` is asked before every 4 KiB piece as in [`compact_text_until`]; `Interrupted` when
/// it answers `false`, with the old image untouched.
pub fn write_image_until<V: Vfs>(
    vfs: &mut V,
    image: &[u8],
    keep_going: &mut dyn FnMut() -> bool,
) -> io::Result<()> {
    ensure_dir(vfs, DATA_DIR)?;
    ignore_missing(vfs.remove(IMAGE_TEMP_PATH))?;
    if let Err(e) = write_image_temp(vfs, image, keep_going) {
        let _ = vfs.remove(IMAGE_TEMP_PATH);
        return Err(e);
    }
    ignore_missing(vfs.remove(IMAGE_PATH))?;
    vfs.rename(IMAGE_TEMP_PATH, IMAGE_PATH)
}

fn write_image_temp<V: Vfs>(
    vfs: &mut V,
    image: &[u8],
    keep_going: &mut dyn FnMut() -> bool,
) -> io::Result<()> {
    let mut file = vfs.create_new(IMAGE_TEMP_PATH)?;
    for piece in image.chunks(WRITE_CHUNK) {
        if !keep_going() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "image write aborted",
            ));
        }
        file.write_all(piece)?;
    }
    file.sync()
}

/// Removes the image: a compaction that could not make one must not leave the old one to be read
/// against a snapshot it is not tied to (it would be refused, but it holds 0.6 MB).
pub fn remove_image<V: Vfs>(vfs: &mut V) -> io::Result<()> {
    ignore_missing(vfs.remove(IMAGE_PATH))
}

// --- what the `app` is told ---------------------------------------------------

/// The master copy folded, with the size of the journal, for `StoreEvent::AgendaLoaded`.
pub fn load_folded<V: Vfs>(vfs: &mut V) -> io::Result<(Folded, u64)> {
    load_folded_ticking(vfs, &mut || {})
}

/// [`load_folded`] with the tick of [`load_ticking`].
pub fn load_folded_ticking<V: Vfs>(
    vfs: &mut V,
    tick: &mut dyn FnMut(),
) -> io::Result<(Folded, u64)> {
    let (folded, journal, _) = load_folded_with_source(vfs, tick)?;
    Ok((folded, journal))
}

/// [`load_folded_ticking`] that also says whether the snapshot came from the binary image,
/// for the `store` thread's trace line.
pub fn load_folded_with_source<V: Vfs>(
    vfs: &mut V,
    tick: &mut dyn FnMut(),
) -> io::Result<(Folded, u64, bool)> {
    let loaded = load_ticking(vfs, tick)?;
    let journal = journal_len(vfs)?;
    let from_image = loaded.from_image;
    Ok((fold(loaded.snapshot, loaded.records), journal, from_image))
}

/// [`load_folded`] that folds only the records up to `fold_to` and hands back the ones after it,
/// in order: the outlet's outbox has derived the journal up to its `jseq`,
/// and the `app` applies the rest one at a time and derives from them. `None` folds everything.
/// A record at or below the snapshot is neither folded nor in the tail.
pub fn load_folded_to<V: Vfs>(
    vfs: &mut V,
    fold_to: Option<u64>,
    tick: &mut dyn FnMut(),
) -> io::Result<(Folded, Vec<Record>, u64, bool)> {
    let loaded = load_ticking(vfs, tick)?;
    let journal = journal_len(vfs)?;
    let from_image = loaded.from_image;
    let floor = fold_to.map_or(u64::MAX, |to| to.max(loaded.snapshot.seq));
    let (head, tail): (Vec<Record>, Vec<Record>) =
        loaded.records.into_iter().partition(|r| r.seq <= floor);
    Ok((fold(loaded.snapshot, head), tail, journal, from_image))
}

/// The `seq` of the last record of the master copy, the snapshot's when the journal holds none.
pub fn last_seq<V: Vfs>(vfs: &mut V) -> io::Result<u64> {
    let loaded = load_ticking(vfs, &mut || {})?;
    let last = loaded.records.iter().map(|r| r.seq).max().unwrap_or(0);
    Ok(last.max(loaded.snapshot.seq))
}

/// Which `AgendaFailure` an error of [`load`] or [`load_folded`] is: a `BASE.JSL` that does not
/// check is `Damaged` (nothing is written over it), anything else may pass.
pub fn load_failure(error: &io::Error) -> AgendaFailure {
    if error.kind() == io::ErrorKind::InvalidData {
        AgendaFailure::Damaged
    } else {
        AgendaFailure::Load
    }
}

/// The derived index for `StoreEvent::Index`; `None` when there is none or it cannot be read or
/// decoded (the `app` then reads the whole agenda).
pub fn load_index<V: Vfs>(vfs: &mut V) -> Option<Index> {
    let text = read_index(vfs).ok().flatten()?;
    Index::decode(&text).ok()
}

/// The state of every recording for `StoreEvent::OrgStates`: its `.OGS` file and whether its
/// transcript is there (the transcript scan has the transcript, this one the state files). A recording
/// with neither is listed as `Absent`, because a committed memo has no file at all.
pub fn org_entries<V: Vfs>(library: &mut Library<V>) -> io::Result<Vec<OrgEntry>> {
    let mut files = std::collections::BTreeMap::new();
    for entry in scan_org(library)? {
        let file = match entry.file {
            OgsFile::Present(line) => match line.state() {
                OgsState::Queued => StateFile::Queued,
                OgsState::Retry(fails) => StateFile::Retry(fails),
                OgsState::Failed(reason) => StateFile::Failed(reason),
                OgsState::SetAside(reason) => StateFile::SetAside(reason),
            },
            OgsFile::Damaged => StateFile::Damaged,
        };
        files.insert(entry.id, file);
    }
    let ids = library.ids().to_vec();
    Ok(ids
        .into_iter()
        .map(|id| OrgEntry {
            id,
            file: files.get(&id).copied().unwrap_or(StateFile::Absent),
            has_transcript: library.has_transcript(id),
        })
        .collect())
}

/// The transcripts that no state file and no result (`.ORG`) mentions, with the time of their `.TXS`
/// line, out of the entries [`org_entries`] just gave: the boot repair compares
/// the times with `orgsince`. A memo whose `.TXS` has no time is not listed. The card is read for
/// these few only (a committed memo has its `.ORG`), after one walk of the folder.
pub fn org_unmentioned<V: Vfs>(
    library: &mut Library<V>,
    entries: &[OrgEntry],
) -> io::Result<Vec<Unmentioned>> {
    let results = result_ids(library.vfs_mut())?;
    let mut lost = Vec::new();
    for entry in entries {
        if !entry.has_transcript || entry.file != StateFile::Absent || results.contains(&entry.id) {
            continue;
        }
        let at = crate::transcript::read_stored(library.vfs_mut(), entry.id)
            .ok()
            .flatten()
            .and_then(|stored| stored.at());
        lost.extend(at.map(|at| (entry.id, at)));
    }
    Ok(lost)
}

/// The memos that have an open copy of their result (`.ORG`) beside the recording.
fn result_ids<V: Vfs>(vfs: &mut V) -> io::Result<BTreeSet<RecordingId>> {
    let mut ids = BTreeSet::new();
    let walked = vfs.visit_dir(RECORDINGS_DIR, &mut |entry| {
        if let Some(id) =
            RecordingId::parse_with_extension(entry.name, "ORG").filter(|_| !entry.is_dir)
        {
            ids.insert(id);
        }
    });
    match walked {
        Ok(()) => Ok(ids),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(ids),
        Err(e) => Err(e),
    }
}

/// The state line for `AgendaStore::MarkOrg`: the model id is the one constant.
pub fn org_line(state: Stored, at: Option<UnixSecs>) -> OgsLine {
    let state = match state {
        Stored::Queued => OgsState::Queued,
        Stored::Retry(fails) => OgsState::Retry(fails),
        Stored::Failed(reason) => OgsState::Failed(reason),
        Stored::SetAside(reason) => OgsState::SetAside(reason),
    };
    OgsLine::new(state, at, P_ORG_MODEL)
}

// --- the index --------------------------------------------------------------------------------

/// Stores the derived index (`nota_core::agenda::index`) as its serialized text; temp,
/// `sync`, rename. The window between the old file's removal and the rename leaves no index,
/// which a reader rebuilds from the agenda.
pub fn write_index<V: Vfs>(vfs: &mut V, text: &str) -> io::Result<()> {
    ensure_dir(vfs, DATA_DIR)?;
    replace_file(vfs, INDEX_TEMP_PATH, INDEX_PATH, text.as_bytes())
}

/// The index text as stored; `None` when there is none. A file that is not UTF-8 or is larger than
/// any index can be is `InvalidData`: the caller rebuilds it.
pub fn read_index<V: Vfs>(vfs: &mut V) -> io::Result<Option<String>> {
    match read_file(vfs, INDEX_PATH, INDEX_READ_MAX, &mut || {})? {
        Some(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "index is not text")),
        None => Ok(None),
    }
}

// --- a memo's open copy -----------------------------------------------------------------------

/// Writes `R0000123.ORG` from the agenda's record of the memo: pretty JSON, temp,
/// `sync`, rename. `NotFound` if the agenda has no such memo.
pub fn write_result<V: Vfs>(vfs: &mut V, agenda: &Agenda, id: RecordingId) -> io::Result<()> {
    let text = result_json(agenda, id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such memo in the agenda"))?;
    write_result_text(vfs, id, &text)
}

/// [`write_result`] for the text the `app` thread made with `result_json` (the `store` thread does
/// not hold the agenda).
pub fn write_result_text<V: Vfs>(vfs: &mut V, id: RecordingId, text: &str) -> io::Result<()> {
    replace_file(
        vfs,
        &result_temp_path(id),
        &result_path(id),
        text.as_bytes(),
    )
}

/// Removes the open copy and a leftover of its writing; the first error is reported after all are
/// tried.
pub fn remove_result<V: Vfs>(vfs: &mut V, id: RecordingId) -> io::Result<()> {
    let first = ignore_missing(vfs.remove(&result_path(id)));
    let second = ignore_missing(vfs.remove(&result_temp_path(id)));
    first.and(second)
}

// --- the organise state files -----------------------------------------------------------------

/// Stores the state line of a memo, creating `NOTA/ORG` when needed.
pub fn write_org_state<V: Vfs>(vfs: &mut V, id: RecordingId, line: &OgsLine) -> io::Result<()> {
    ensure_dir(vfs, ORG_DIR)?;
    let text = format!("{}\n", line.print());
    replace_file(vfs, &ogs_temp_path(id), &ogs_path(id), text.as_bytes())
}

/// A transcribed memo's two state lines in the order that loses nothing: the
/// organise *queued* line first, then the done line. A cut between them leaves a queued memo; a
/// refused first write still writes the second (the transcript is on the card, and the boot repair
/// queues the memo again). The first error is returned.
pub fn write_done_queued<V: Vfs>(
    vfs: &mut V,
    id: RecordingId,
    done: &nota_core::transcribe::state::Stored,
    at: Option<UnixSecs>,
) -> io::Result<()> {
    let queued = write_org_state(vfs, id, &org_line(Stored::Queued, at));
    let done = crate::transcript::write_state(vfs, id, done);
    queued.and(done)
}

/// Removes the state line and a leftover of its writing (a memo that committed, or was deleted).
pub fn remove_org_state<V: Vfs>(vfs: &mut V, id: RecordingId) -> io::Result<()> {
    let first = ignore_missing(vfs.remove(&ogs_path(id)));
    let second = ignore_missing(vfs.remove(&ogs_temp_path(id)));
    first.and(second)
}

/// More than any state line is long; a longer file is damaged.
const OGS_READ_MAX: u64 = 512;

fn read_ogs<V: Vfs>(vfs: &mut V, path: &str) -> io::Result<Option<OgsFile>> {
    let mut bytes = Vec::new();
    match vfs.open_read(path) {
        Ok(file) => file.take(OGS_READ_MAX + 1).read_to_end(&mut bytes)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok(Some(
        if u64::try_from(bytes.len()).map_or(true, |n| n > OGS_READ_MAX) {
            OgsFile::Damaged
        } else {
            OgsFile::read(&bytes)
        },
    ))
}

/// The names in `NOTA/ORG` that are state files and temp files, by memo.
fn list_org_dir<V: Vfs>(vfs: &mut V) -> io::Result<(BTreeSet<RecordingId>, BTreeSet<RecordingId>)> {
    let mut states = BTreeSet::new();
    let mut temps = BTreeSet::new();
    let walked = vfs.visit_dir(ORG_DIR, &mut |entry| {
        if entry.is_dir {
            return;
        }
        if let Some(id) = RecordingId::parse_with_extension(entry.name, "OGS") {
            states.insert(id);
        } else if let Some(id) = RecordingId::parse_with_extension(entry.name, "TMP") {
            temps.insert(id);
        }
    });
    match walked {
        Ok(()) => Ok((states, temps)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(e),
    }
}

/// The organise state files of the memos of the last library scan, newest first, for
/// `OrgQueue`'s rebuild; an unreadable one is [`OgsFile::Damaged`] (the memo reads as queued).
///
/// Also tidies up: a `.TMP` is promoted when its state file is missing and it is complete (the
/// replace was cut between its `remove` and `rename`), else removed. A failed tidy-up is left for
/// the next scan.
pub fn scan_org<V: Vfs>(library: &mut Library<V>) -> io::Result<Vec<OgsEntry>> {
    let (mut states, temps) = list_org_dir(library.vfs_mut())?;
    for id in temps {
        let vfs = library.vfs_mut();
        let temp = ogs_temp_path(id);
        let promote =
            !states.contains(&id) && matches!(read_ogs(vfs, &temp), Ok(Some(OgsFile::Present(_))));
        let tidied = if promote {
            vfs.rename(&temp, &ogs_path(id))
        } else {
            vfs.remove(&temp)
        };
        if tidied.is_ok() && promote {
            states.insert(id);
        }
    }
    let mut entries = Vec::with_capacity(states.len());
    for id in states.into_iter().rev() {
        if library.find(id).is_none() {
            continue;
        }
        let file = read_ogs(library.vfs_mut(), &ogs_path(id))?.unwrap_or(OgsFile::Damaged);
        entries.push(OgsEntry { id, file });
    }
    Ok(entries)
}

/// What [`reconcile`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reconciled {
    /// Open copies written for memos that had none.
    pub results_written: usize,
    /// State files removed because their memo had committed.
    pub states_removed: usize,
}

/// After [`load`]: a committed memo whose recording exists but has no `.ORG` gets it
/// written, a `.OGS` of a committed memo is removed, a leftover `.OTM` is removed. One walk of
/// `NOTA` and one of `NOTA/ORG`. The first error ends it; what is done stays done and the rest
/// is found again by the next call.
pub fn reconcile<V: Vfs>(library: &mut Library<V>, agenda: &Agenda) -> io::Result<Reconciled> {
    reconcile_ticking(library, agenda, &mut || {})
}

/// [`reconcile`] with `tick` called after every file it writes or removes (a card that lost its
/// open copies has one write per memo to catch up on).
pub fn reconcile_ticking<V: Vfs>(
    library: &mut Library<V>,
    agenda: &Agenda,
    tick: &mut dyn FnMut(),
) -> io::Result<Reconciled> {
    let mut done = Reconciled::default();
    let mut has_result = BTreeSet::new();
    let mut leftovers = Vec::new();
    let walked = library.vfs_mut().visit_dir(RECORDINGS_DIR, &mut |entry| {
        if entry.is_dir {
            return;
        }
        if let Some(id) = RecordingId::parse_with_extension(entry.name, "ORG") {
            has_result.insert(id);
        } else if let Some(id) = RecordingId::parse_with_extension(entry.name, "OTM") {
            leftovers.push(id);
        }
    });
    match walked {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(done),
        Err(e) => return Err(e),
    }
    for id in leftovers {
        ignore_missing(library.vfs_mut().remove(&result_temp_path(id)))?;
        tick();
    }
    for memo in agenda.memos() {
        if library.find(memo.memo).is_some() && !has_result.contains(&memo.memo) {
            write_result(library.vfs_mut(), agenda, memo.memo)?;
            done.results_written += 1;
            tick();
        }
    }
    let (states, temps) = list_org_dir(library.vfs_mut())?;
    for id in states.union(&temps) {
        if agenda.memo(*id).is_some() {
            remove_org_state(library.vfs_mut(), *id)?;
            done.states_removed += 1;
            tick();
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests;

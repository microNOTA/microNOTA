// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The outlet's outbox on the card: `NOTA/OUT/OUTBOX.JSL`, one sealed line per event
//! or audio entry, and `NOTA/OUT/STATE.JSN`, the counters that say which lines are done.
//!
//! The rules are `nota_core::outlet`'s ([`line`] is a line, [`OutletState`] the counters,
//! [`Index`] the pending lines); this file keeps the bytes safe:
//!
//! * **`STATE.JSN` is the commit point.** [`Outbox::append`] writes the lines (one `write_all`
//!   and one `sync`) and then the state that counts them (`n`, `jseq`, `rec`); lines past the
//!   state's `n` were never counted, so a load cuts them off and the load derives their records
//!   again. A delivery is recorded by the state (`sent`) before the file is tidied, a
//!   withdrawal by the state's `gone` before the file is rewritten.
//! * The state is temp, `sync`, remove, `rename` (FAT's rename never replaces); the
//!   file is rewritten the same way and a whole `OUTBOX.TMP` without its `OUTBOX.JSL` is
//!   promoted by the load.
//! * The file is read in pieces and only the index (24 bytes a line) stays in memory;
//!   a body is built from one line at a time ([`Outbox::read_entry`]).
//!
//! Nothing here runs in the audio path; the `store` thread calls it between card jobs. No error
//! carries text from the data: an event is the user's.
//!
//! `Outbox` is `NOTA/OUT/OUTBOX.JSL` plus `STATE.JSN`: `load` (repairs, rebuilds a lost state), `append` (one
//! sync; the state is the commit point), `delivered`, `withdraw`, `drop_audio`, `clear`, `update_state`,
//! `tidy`, `read_entry`; the cap `P_OUT_MAX` skips the oldest into the gap.

use std::io::{self, Read, Seek, SeekFrom, Write};

use nota_core::outlet::answer::Class;
use nota_core::outlet::index::{Index, Item};
use nota_core::outlet::line::{self, Entry, Head, Kind, LINE_MAX};
use nota_core::outlet::state::{Epoch, OutletState};
use nota_core::{RecordingId, UnixSecs};

use crate::agenda::{ensure_dir, exists, read_file};
use crate::transcript::{ignore_missing, replace_file, write_synced};
use crate::vfs::{FileOps, Vfs};

mod body;
mod store;
pub mod undo;

pub use body::{Built, Delivery};
pub use store::{open, run, Opened};

pub const OUT_DIR: &str = nota_core::card_path!("OUT");
pub const OUTBOX_PATH: &str = nota_core::card_path!("OUT/OUTBOX.JSL");
pub const OUTBOX_TEMP_PATH: &str = nota_core::card_path!("OUT/OUTBOX.TMP");
pub const STATE_PATH: &str = nota_core::card_path!("OUT/STATE.JSN");
pub const STATE_TEMP_PATH: &str = nota_core::card_path!("OUT/STATE.TMP");

/// A state file is a few hundred bytes; a larger one is not ours.
const STATE_READ_MAX: u64 = 64 * 1024;
/// The cap is 4 MiB of pending lines; delivered lines still in the file make up at most as much
/// again before a rewrite, so a longer file is not ours and ends the outbox there.
const OUTBOX_READ_MAX: u64 = 16 << 20;
const READ_PIECE: usize = 8 * 1024;
const WRITE_CHUNK: usize = 4096;

fn bad_data() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}

/// An audio entry appended right behind its memo's `memo.recorded` line is tied to it: its JSON
/// becomes that line's number. The event's id is made from the number when the
/// request is built, because the epoch it needs may not be drawn yet. Any other entry, and an
/// audio entry that names a number already, is as it was.
fn tied(entry: &Entry, recorded: Option<(u32, u32)>) -> Option<Entry> {
    match (entry.kind, recorded) {
        (Kind::Audio, Some((memo, n))) if entry.memo == Some(memo) && entry.json == "null" => {
            Some(Entry {
                json: n.to_string(),
                ..entry.clone()
            })
        }
        _ => None,
    }
}

fn refused() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidInput)
}

/// What the load needs to know of the world.
#[derive(Debug, Clone, Copy)]
pub struct LoadCtx {
    /// The journal's current `seq`: a new or rebuilt outbox starts there.
    pub journal_seq: u64,
    /// The highest recording on the card, for the same reason.
    pub rec: u32,
    pub now: UnixSecs,
    /// A random epoch, or zero when the radio has not run yet.
    pub epoch: Epoch,
}

/// What the load found and repaired; counts and flags only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Notes {
    /// `STATE.JSN` was missing beside lines, or did not read: rebuilt, a gap says so.
    pub state_lost: bool,
    /// A line that should have been there did not check; the gap says how many (or unknown).
    pub damaged: bool,
    /// Lines past the state's count (an append cut before its state) were cut off.
    pub uncounted_cut: bool,
    /// Lines skipped at once because the outbox was over `P_OUT_MAX`.
    pub dropped: u32,
}

pub struct Loaded {
    pub outbox: Outbox,
    pub notes: Notes,
}

/// What an append moves besides the lines: the derivation marks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Marks {
    /// The journal records up to this `seq` were derived (raised, never lowered).
    pub jseq: Option<u64>,
    /// The highest recording derived (set: it is lowered when the highest is deleted).
    pub rec: Option<u32>,
}

/// The outbox: the state, the pending lines and the file's committed length.
#[derive(Debug)]
pub struct Outbox {
    state: OutletState,
    index: Index,
    /// The bytes of the file up to the last counted line; the next line goes there, over whatever
    /// a failed append left.
    file_len: u64,
    /// The file or the state holds leftovers a rewrite would remove: [`Outbox::tidy`] tries
    /// again.
    tidy: bool,
    /// `STATE.JSN` is on the card. A new outbox writes it before its first line, so a cut
    /// between the two is a card with an empty outbox and not a lost state.
    persisted: bool,
    /// The request built last and not yet answered: what its answer marks delivered.
    /// RAM only; a restart builds the request again from the file.
    flight: Option<body::Flight>,
}

// --- reading --------------------------------------------------------------------------------

/// How far a scan got.
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// Every line checked and the file ended on a line end.
    Clean,
    /// A line did not check, or the file ended inside one.
    Damaged,
    /// A line numbered past the limit: it was never counted by the state.
    Uncounted,
}

struct Scan {
    /// The lines numbered above `sent`.
    items: Vec<Item>,
    /// The number of the last good line, delivered ones included.
    last_n: u32,
    /// A number was skipped between pending lines.
    holes: bool,
    /// The bytes up to the end of the last good line.
    good_end: u64,
    size: u64,
    end: End,
}

/// Reads `path` in pieces, line by line, up to the first that does not check. Numbers must rise.
/// `limit` is the state's `n`: a line past it ends the scan as [`End::Uncounted`]. Calls `tick`
/// after each piece.
fn scan<V: Vfs>(
    vfs: &mut V,
    path: &str,
    sent: u32,
    limit: Option<u32>,
    tick: &mut dyn FnMut(),
) -> io::Result<Scan> {
    let size = match vfs.stat(path) {
        Ok(stat) => stat.size,
        Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
        Err(e) => return Err(e),
    };
    let mut scan = Scan {
        items: Vec::new(),
        last_n: 0,
        holes: false,
        good_end: 0,
        size,
        end: End::Clean,
    };
    if size == 0 {
        return Ok(scan);
    }
    let mut file = vfs.open_read(path)?;
    let mut carry: Vec<u8> = Vec::new();
    let mut piece = vec![0u8; READ_PIECE];
    let mut at = 0u64;
    let mut eof = false;
    while !eof {
        let got = file.read(&mut piece)?;
        eof = got == 0;
        carry.extend_from_slice(&piece[..got]);
        tick();
        let mut start = 0;
        while let Some(rel) = carry[start..].iter().position(|&b| b == b'\n') {
            let end = start + rel + 1;
            let line = &carry[start..end];
            let step = accept(&mut scan, line, at, sent, limit);
            if let Some(end_of_scan) = step {
                scan.end = end_of_scan;
                return Ok(scan);
            }
            at += line.len() as u64;
            start = end;
            if at > OUTBOX_READ_MAX {
                scan.end = End::Damaged;
                return Ok(scan);
            }
        }
        carry.drain(..start);
        if carry.len() > LINE_MAX {
            scan.end = End::Damaged;
            return Ok(scan);
        }
    }
    if !carry.is_empty() {
        scan.end = End::Damaged;
    }
    Ok(scan)
}

/// Takes one line into the scan; `Some` ends the scan.
fn accept(scan: &mut Scan, line: &[u8], at: u64, sent: u32, limit: Option<u32>) -> Option<End> {
    let head = std::str::from_utf8(line)
        .ok()
        .and_then(|text| line::decode_head(text).ok())
        .filter(|head| head.n > scan.last_n);
    let Some(head) = head else {
        return Some(End::Damaged);
    };
    if limit.is_some_and(|limit| head.n > limit) {
        return Some(End::Uncounted);
    }
    if head.n > sent {
        let Some(item) = Item::new(&head, at, line.len() as u64) else {
            return Some(End::Damaged);
        };
        if scan.last_n > sent && head.n != scan.last_n + 1 {
            scan.holes = true;
        }
        scan.items.push(item);
    }
    scan.last_n = head.n;
    scan.good_end = at + line.len() as u64;
    None
}

fn index_of(items: Vec<Item>) -> Index {
    let mut index = Index::new();
    for item in items {
        index.push(item);
    }
    index
}

enum StateFile {
    Missing,
    Unreadable,
    Read(OutletState),
}

fn read_state<V: Vfs>(vfs: &mut V) -> io::Result<StateFile> {
    match read_file(vfs, STATE_PATH, STATE_READ_MAX, &mut || {}) {
        Ok(None) => Ok(StateFile::Missing),
        Ok(Some(bytes)) => {
            Ok(OutletState::decode(&bytes).map_or(StateFile::Unreadable, StateFile::Read))
        }
        Err(e) if e.kind() == io::ErrorKind::InvalidData => Ok(StateFile::Unreadable),
        Err(e) => Err(e),
    }
}

/// What a power cut between the steps of a state or file replacement left: a whole temp without
/// its target is the new file, anything else is removed.
fn tidy_temps<V: Vfs>(vfs: &mut V, tick: &mut dyn FnMut()) -> io::Result<()> {
    if exists(vfs, STATE_TEMP_PATH)? {
        let promote = if exists(vfs, STATE_PATH)? {
            false
        } else {
            match read_file(vfs, STATE_TEMP_PATH, STATE_READ_MAX, tick) {
                Ok(Some(bytes)) => OutletState::decode(&bytes).is_ok(),
                Ok(None) => false,
                Err(e) if e.kind() == io::ErrorKind::InvalidData => false,
                Err(e) => return Err(e),
            }
        };
        if promote {
            vfs.rename(STATE_TEMP_PATH, STATE_PATH)?;
        } else {
            ignore_missing(vfs.remove(STATE_TEMP_PATH))?;
        }
    }
    if exists(vfs, OUTBOX_TEMP_PATH)? {
        let whole = !exists(vfs, OUTBOX_PATH)? && {
            let found = scan(vfs, OUTBOX_TEMP_PATH, 0, None, tick)?;
            found.end == End::Clean && found.size > 0
        };
        if whole {
            vfs.rename(OUTBOX_TEMP_PATH, OUTBOX_PATH)?;
        } else {
            ignore_missing(vfs.remove(OUTBOX_TEMP_PATH))?;
        }
    }
    Ok(())
}

fn ensure_out_dir<V: Vfs>(vfs: &mut V) -> io::Result<()> {
    ensure_dir(vfs, nota_core::card_root!())?;
    ensure_dir(vfs, OUT_DIR)
}

fn write_state<V: Vfs>(vfs: &mut V, state: &OutletState) -> io::Result<()> {
    ensure_out_dir(vfs)?;
    replace_file(vfs, STATE_TEMP_PATH, STATE_PATH, &state.encode())
}

impl Outbox {
    /// Reads the state and the file after finishing or undoing what a power cut left, and
    /// repairs them:
    ///
    /// * a line that does not check ends the outbox there; the loss is counted in the gap
    ///   (`unknown` when numbers were skipped) and the good lines are rewritten;
    /// * lines past the state's `n` and the trailing bytes of a failed append are cut off;
    /// * a `gone` left by a cut withdrawal takes its lines out and is cleared;
    /// * a state that is missing beside lines, or does not read, is rebuilt: `sent` 0, `jseq`
    ///   and `rec` from `ctx`, and a gap "state lost";
    /// * a card with neither file is a new outbox, and nothing is written.
    pub fn load<V: Vfs>(vfs: &mut V, ctx: &LoadCtx, tick: &mut dyn FnMut()) -> io::Result<Loaded> {
        tidy_temps(vfs, tick)?;
        let file_exists = exists(vfs, OUTBOX_PATH)?;
        match read_state(vfs)? {
            StateFile::Read(state) => Outbox::load_counted(vfs, ctx, state, tick),
            StateFile::Missing if !file_exists => Ok(Loaded {
                outbox: Outbox {
                    state: OutletState::new(ctx.epoch, ctx.journal_seq, ctx.rec),
                    index: Index::new(),
                    file_len: 0,
                    tidy: false,
                    persisted: false,
                    flight: None,
                },
                notes: Notes::default(),
            }),
            StateFile::Missing | StateFile::Unreadable => Outbox::rebuild(vfs, ctx, tick),
        }
    }

    fn rebuild<V: Vfs>(vfs: &mut V, ctx: &LoadCtx, tick: &mut dyn FnMut()) -> io::Result<Loaded> {
        let found = scan(vfs, OUTBOX_PATH, 0, None, tick)?;
        let state =
            OutletState::rebuilt(ctx.epoch, found.last_n, ctx.journal_seq, ctx.rec, ctx.now);
        write_state(vfs, &state)?;
        let mut outbox = Outbox {
            state,
            index: index_of(found.items),
            file_len: found.good_end,
            tidy: false,
            persisted: true,
            flight: None,
        };
        let mut notes = Notes {
            state_lost: true,
            ..Notes::default()
        };
        notes.dropped = outbox.cap(vfs)?;
        if found.size > found.good_end || outbox.index.is_empty() || notes.dropped > 0 {
            outbox.rewrite_pending(vfs)?;
        }
        Ok(Loaded { outbox, notes })
    }

    fn load_counted<V: Vfs>(
        vfs: &mut V,
        ctx: &LoadCtx,
        mut state: OutletState,
        tick: &mut dyn FnMut(),
    ) -> io::Result<Loaded> {
        let found = scan(vfs, OUTBOX_PATH, state.sent, Some(state.n), tick)?;
        let mut notes = Notes {
            uncounted_cut: found.end == End::Uncounted,
            ..Notes::default()
        };
        let before = state.clone();
        state.draw_epoch(ctx.epoch);
        let expected = state
            .n
            .saturating_sub(state.sent.max(found.last_n).max(state.absent));
        if expected > 0 {
            notes.damaged = true;
            state.absent = state.n;
            let last_at = found.items.last().map_or(ctx.now, Item::at);
            if found.holes {
                state.add_gap_unknown(last_at, ctx.now);
            } else {
                state.add_gap(expected, last_at, ctx.now);
            }
        }
        let withdrawn = state.gone.clone();
        let mut index = index_of(found.items);
        let removed = index.remove(|i| {
            i.kind() != Kind::MemoDeleted && i.memo().is_some_and(|m| withdrawn.contains(&m))
        });
        let mut outbox = Outbox {
            state,
            index,
            file_len: found.good_end,
            tidy: false,
            persisted: true,
            flight: None,
        };
        notes.dropped = outbox.cap_state();
        if removed.count > 0 || notes.dropped > 0 {
            let mark = outbox.index.done_mark(outbox.state.n);
            outbox.state.advance_sent(mark);
        }
        if outbox.state != before {
            write_state(vfs, &outbox.state)?;
        }
        let junk = found.size > found.good_end;
        let stale = outbox.stale_over_half();
        if junk || removed.count > 0 || notes.dropped > 0 || stale || outbox.index.is_empty() {
            outbox.rewrite_pending(vfs)?;
        }
        outbox.forget_gone(vfs)?;
        Ok(Loaded { outbox, notes })
    }

    // --- looking -----------------------------------------------------------------------

    pub fn state(&self) -> &OutletState {
        &self.state
    }

    pub fn index(&self) -> &Index {
        &self.index
    }

    /// `STATE.JSN` is on the card: the outbox was ever written (only then does the load
    /// of the agenda stop at `jseq`).
    pub fn exists(&self) -> bool {
        self.persisted
    }

    /// Lines and audio entries that wait: what the status shows.
    pub fn waiting(&self) -> u32 {
        u32::try_from(self.index.len()).unwrap_or(u32::MAX)
    }

    /// A list reload (a recording kept while a request is out) opens the outbox again: the new one
    /// takes over the request in flight, or its answer would mark nothing delivered.
    pub fn inherit_flight(&mut self, previous: &mut Outbox) {
        self.flight = previous.flight.take();
    }

    /// The file holds leftovers [`Outbox::tidy`] would remove.
    pub fn needs_tidy(&self) -> bool {
        self.tidy
    }

    /// The pending line the index item stands for (for the body builder). `InvalidData` when the
    /// card does not hold what the index says.
    pub fn read_entry<V: Vfs>(&self, vfs: &mut V, item: &Item) -> io::Result<(u32, Entry)> {
        let len = usize::try_from(item.len()).map_err(|_| bad_data())?;
        if len > LINE_MAX {
            return Err(bad_data());
        }
        let mut file = vfs.open_read(OUTBOX_PATH)?;
        file.seek(SeekFrom::Start(item.offset()))?;
        let mut bytes = vec![0u8; len];
        file.read_exact(&mut bytes)?;
        let text = std::str::from_utf8(&bytes).map_err(|_| bad_data())?;
        let (n, entry) = line::decode(text).map_err(|_| bad_data())?;
        (n == item.n()).then_some((n, entry)).ok_or_else(bad_data)
    }

    // --- writing -----------------------------------------------------------------------

    /// Adds `entries` as the next lines (numbers from the state's `n`) and moves `marks`. The
    /// lines are written whole and `sync`ed in one piece, then the state that counts them. A
    /// zero epoch is replaced by `epoch` while nothing was sent. Over `P_OUT_MAX` the oldest lines
    /// are skipped into the gap. Returns the numbers given. On an error nothing
    /// is counted.
    pub fn append<V: Vfs>(
        &mut self,
        vfs: &mut V,
        entries: &[Entry],
        marks: Marks,
        epoch: Epoch,
    ) -> io::Result<Vec<u32>> {
        self.tidy(vfs)?;
        let mut state = self.state.clone();
        state.draw_epoch(epoch);
        let (numbers, items, bytes) = self.number(&mut state, entries)?;
        if let Some(jseq) = marks.jseq {
            state.set_jseq(jseq);
        }
        if let Some(rec) = marks.rec {
            state.set_rec(rec);
        }
        if !bytes.is_empty() {
            if !self.persisted {
                write_state(vfs, &self.state)?;
                self.persisted = true;
            }
            self.write_lines(vfs, &bytes)?;
        }
        let kept = self.index.len();
        for item in items {
            self.index.push(item);
        }
        let skip = self.index.over_cap();
        if skip > 0 {
            if let Some((from, to)) = self.index.span(skip) {
                state.add_gap(u32::try_from(skip).unwrap_or(u32::MAX), from, to);
            }
        }
        let done = self.index.items().get(skip).map_or(state.n, |i| i.n() - 1);
        if skip > 0 {
            state.advance_sent(done);
        }
        if let Err(e) = write_state(vfs, &state) {
            self.index.truncate(kept);
            return Err(e);
        }
        self.state = state;
        self.persisted = true;
        self.file_len += bytes.len() as u64;
        self.index.drop_oldest(skip);
        if skip > 0 && self.stale_over_half() {
            self.try_tidy(vfs);
        }
        Ok(numbers)
    }

    /// Numbers the entries and encodes them: the numbers, their index items and the bytes of
    /// all their lines, none written yet. A refused entry refuses the whole call.
    fn number(
        &self,
        state: &mut OutletState,
        entries: &[Entry],
    ) -> io::Result<(Vec<u32>, Vec<Item>, Vec<u8>)> {
        let (mut numbers, mut items, mut bytes) = (Vec::new(), Vec::new(), Vec::new());
        let mut recorded: Option<(u32, u32)> = None;
        for entry in entries {
            let n = state.take_n();
            let tied = tied(entry, recorded);
            let entry = tied.as_ref().unwrap_or(entry);
            if entry.kind == Kind::MemoRecorded {
                recorded = entry.memo.map(|memo| (memo, n));
            }
            let text = line::encode(n, entry).map_err(|_| refused())?;
            let head = Head {
                n,
                src: entry.src,
                kind: entry.kind,
                at: entry.at,
                memo: entry.memo,
                size: entry.size,
            };
            let offset = self.file_len + bytes.len() as u64;
            items.push(Item::new(&head, offset, text.len() as u64).ok_or_else(refused)?);
            numbers.push(n);
            bytes.extend_from_slice(text.as_bytes());
        }
        Ok((numbers, items, bytes))
    }

    /// The lines at the committed end of the file, in one write, then `sync`.
    fn write_lines<V: Vfs>(&self, vfs: &mut V, bytes: &[u8]) -> io::Result<()> {
        ensure_out_dir(vfs)?;
        match vfs.open_rw(OUTBOX_PATH) {
            Ok(mut file) => {
                file.seek(SeekFrom::Start(self.file_len))?;
                file.write_all(bytes)?;
                file.sync()
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => write_synced(vfs, OUTBOX_PATH, bytes),
            Err(e) => Err(e),
        }
    }

    /// The lines with these numbers were delivered (`at`, the time of the answer): they leave
    /// the index, `sent` moves up to the first line still waiting, the last delivery is
    /// recorded and, if `gap_carried`, the gap is cleared. The file is removed when nothing waits
    /// and rewritten when delivered lines are more than half of it, or are not its head (a
    /// priority line sent ahead of older ones). Returns how many left the index.
    pub fn delivered<V: Vfs>(
        &mut self,
        vfs: &mut V,
        ns: &[u32],
        at: UnixSecs,
        gap_carried: bool,
    ) -> io::Result<usize> {
        self.tidy(vfs)?;
        self.remove(
            vfs,
            |item| ns.contains(&item.n()),
            |state| {
                state.delivery_result(at, Class::Delivered, None);
                if gap_carried {
                    state.gap_delivered();
                }
            },
            false,
        )
    }

    /// The memo was deleted: its waiting lines and audio entry are never sent, its
    /// `memo.deleted` stays. Nothing waiting is no change. Returns how many lines
    /// were taken out.
    pub fn withdraw<V: Vfs>(&mut self, vfs: &mut V, memo: u32) -> io::Result<usize> {
        self.tidy(vfs)?;
        RecordingId::new(memo).ok_or_else(refused)?;
        let of_memo = |item: &Item| item.memo() == Some(memo) && item.kind() != Kind::MemoDeleted;
        if !self.index.iter().any(of_memo) {
            return Ok(0);
        }
        self.remove(vfs, of_memo, |state| state.withdraw(memo), true)
    }

    /// Takes the waiting lines `which` is true of out of the outbox without delivering them: a line
    /// whose change did not happen (a transcript or a deletion that a power cut stopped after the
    /// line). Returns how many left.
    pub fn discard<V: Vfs>(
        &mut self,
        vfs: &mut V,
        which: impl FnMut(&Item) -> bool,
    ) -> io::Result<usize> {
        self.tidy(vfs)?;
        self.remove(vfs, which, |_| {}, false)
    }

    /// **Send audio** was turned off: every waiting audio entry goes.
    pub fn drop_audio<V: Vfs>(&mut self, vfs: &mut V) -> io::Result<usize> {
        self.tidy(vfs)?;
        self.remove(vfs, |item| item.kind() == Kind::Audio, |_| {}, false)
    }

    /// The user cleared the outbox: nothing waits and no gap is reported. The counters, the
    /// problem and the last results stay.
    pub fn clear<V: Vfs>(&mut self, vfs: &mut V) -> io::Result<()> {
        self.tidy(vfs)?;
        let mut state = self.state.clone();
        state.sent = state.n;
        state.gap = None;
        state.gone.clear();
        if state != self.state {
            write_state(vfs, &state)?;
        }
        self.state = state;
        self.index.clear();
        self.try_tidy(vfs);
        Ok(())
    }

    /// Any other change of the state (a result, a problem, the pull, the command mark, the
    /// epoch, the marks), written whole.
    pub fn update_state<V: Vfs>(
        &mut self,
        vfs: &mut V,
        edit: impl FnOnce(&mut OutletState),
    ) -> io::Result<()> {
        self.tidy(vfs)?;
        let mut state = self.state.clone();
        edit(&mut state);
        if state != self.state {
            write_state(vfs, &state)?;
            self.state = state;
            self.persisted = true;
        }
        Ok(())
    }

    /// Replaces a zero epoch before anything was sent; `true` when it did.
    pub fn draw_epoch<V: Vfs>(&mut self, vfs: &mut V, epoch: Epoch) -> io::Result<bool> {
        let mut state = self.state.clone();
        let drawn = state.draw_epoch(epoch);
        if drawn {
            self.update_state(vfs, |s| {
                s.draw_epoch(epoch);
            })?;
        }
        Ok(drawn)
    }

    /// Removes the items `gone` is true of: the state first (the commit point: `edit`, then
    /// `sent` up to the first line left, `gone` kept for a withdrawal), then the file. A failed
    /// file step is not an error of the removal; [`Outbox::needs_tidy`] says so.
    fn remove<V: Vfs>(
        &mut self,
        vfs: &mut V,
        mut gone: impl FnMut(&Item) -> bool,
        edit: impl FnOnce(&mut OutletState),
        rewrite: bool,
    ) -> io::Result<usize> {
        let mut index = self.index.clone();
        let mut top = 0;
        let removed = index.remove(|item| {
            let out = gone(item);
            if out {
                top = top.max(item.n());
            }
            out
        });
        let mut state = self.state.clone();
        edit(&mut state);
        state.absent = state.absent.max(top);
        state.advance_sent(index.done_mark(state.n));
        if state != self.state {
            write_state(vfs, &state)?;
        }
        self.state = state;
        self.index = index;
        if rewrite || !removed.prefix || self.index.is_empty() || self.stale_over_half() {
            self.try_tidy(vfs);
        }
        Ok(removed.count)
    }

    /// Finishes what a removal left: the file rewritten from the index (or removed), then a
    /// withdrawal's `gone` forgotten. Done before any other change; call it at a session's
    /// end to see the error.
    pub fn tidy<V: Vfs>(&mut self, vfs: &mut V) -> io::Result<()> {
        if !self.tidy {
            return Ok(());
        }
        self.rewrite_pending(vfs)?;
        self.forget_gone(vfs)?;
        self.tidy = false;
        Ok(())
    }

    /// The state is committed and the file needs a rewrite: tries it now. A card error leaves
    /// `tidy` set instead of failing a change that already happened; the next change retries
    /// first, and a session's end can call [`Outbox::tidy`] to see the error.
    fn try_tidy<V: Vfs>(&mut self, vfs: &mut V) {
        self.tidy = true;
        // `tidy` clears the flag only when it finished.
        let _ = self.tidy(vfs);
    }

    fn forget_gone<V: Vfs>(&mut self, vfs: &mut V) -> io::Result<()> {
        if self.state.gone.is_empty() {
            return Ok(());
        }
        let mut state = self.state.clone();
        state.gone.clear();
        write_state(vfs, &state)?;
        self.state = state;
        Ok(())
    }

    // --- the file ----------------------------------------------------------------------

    fn stale_over_half(&self) -> bool {
        let stale = self.file_len.saturating_sub(self.index.bytes());
        stale * 2 > self.file_len
    }

    /// Skips the oldest lines while the outbox is over `P_OUT_MAX` and writes the state; the
    /// count skipped.
    fn cap<V: Vfs>(&mut self, vfs: &mut V) -> io::Result<u32> {
        let skipped = self.cap_state();
        if skipped > 0 {
            self.state.advance_sent(self.index.done_mark(self.state.n));
            write_state(vfs, &self.state)?;
        }
        Ok(skipped)
    }

    /// The same without the write: the gap and the index move.
    fn cap_state(&mut self) -> u32 {
        let skip = self.index.over_cap();
        if skip == 0 {
            return 0;
        }
        let count = u32::try_from(skip).unwrap_or(u32::MAX);
        if let Some((from, to)) = self.index.span(skip) {
            self.state.add_gap(count, from, to);
        }
        self.index.drop_oldest(skip);
        count
    }

    /// Writes the pending lines to a new file and swaps it in (a cut after the old file is
    /// removed leaves a whole `OUTBOX.TMP`, which the load promotes); removes the file when
    /// nothing waits. The offsets in the index follow.
    fn rewrite_pending<V: Vfs>(&mut self, vfs: &mut V) -> io::Result<()> {
        ignore_missing(vfs.remove(OUTBOX_TEMP_PATH))?;
        if self.index.is_empty() {
            ignore_missing(vfs.remove(OUTBOX_PATH))?;
            self.file_len = 0;
            return Ok(());
        }
        let offsets = match self.copy_pending(vfs) {
            Ok(offsets) => offsets,
            Err(e) => {
                // A leftover is removed by the next rewrite or load; the copy's error is the
                // one to report.
                let _ = vfs.remove(OUTBOX_TEMP_PATH);
                return Err(e);
            }
        };
        ignore_missing(vfs.remove(OUTBOX_PATH))?;
        vfs.rename(OUTBOX_TEMP_PATH, OUTBOX_PATH)?;
        let mut index = Index::new();
        for (item, offset) in self.index.iter().zip(&offsets) {
            let mut moved = *item;
            moved.moved(*offset);
            index.push(moved);
        }
        self.file_len = offsets.last().map_or(0, |last| {
            last + self.index.items().last().map_or(0, Item::len)
        });
        self.index = index;
        Ok(())
    }

    /// The pending lines into `OUTBOX.TMP`, in pieces; where each now starts.
    fn copy_pending<V: Vfs>(&self, vfs: &mut V) -> io::Result<Vec<u64>> {
        let mut from = vfs.open_read(OUTBOX_PATH)?;
        let mut to = vfs.create_new(OUTBOX_TEMP_PATH)?;
        let mut offsets = Vec::with_capacity(self.index.len());
        let mut chunk: Vec<u8> = Vec::with_capacity(WRITE_CHUNK + LINE_MAX.min(8 * 1024));
        let mut at = 0u64;
        for item in self.index.iter() {
            let len = usize::try_from(item.len()).map_err(|_| bad_data())?;
            let start = chunk.len();
            chunk.resize(start + len, 0);
            from.seek(SeekFrom::Start(item.offset()))?;
            from.read_exact(&mut chunk[start..])?;
            offsets.push(at);
            at += item.len();
            if chunk.len() >= WRITE_CHUNK {
                to.write_all(&chunk)?;
                chunk.clear();
            }
        }
        to.write_all(&chunk)?;
        to.sync()?;
        Ok(offsets)
    }
}

#[cfg(test)]
mod tests;

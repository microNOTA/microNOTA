// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `NOTA/CONN/` on the card: a connection's state
//! (`C1.JSN`, `C2.JSN`, core's `ConnState`) and the listing of an unfinished read (`C1.PND`, `C2.PND`).
//!
//! * **The state** is written temp (`C1.TMP`), `sync`, remove, rename (FAT's rename never replaces): a cut
//!   between the remove and the rename leaves a whole temp and no state, which the next `load` promotes; any other temp
//!   is removed. A file that is missing, does not read, or is another connection's (other epoch or provider) is
//!   [`Fresh`]: the read starts as a first sync, links match so nothing doubles, and the caller logs the reason (this
//!   crate has no logger). A `Fresh` load also drops the slot's listing, which belonged to the state it replaces.
//! * **The listing** is append-only text, `<href> <etag>\n` per line (`%` and control characters escaped; a space in the
//!   href too), at most `K_CONN_SEEN_MAX` lines and [`SEEN_MAX_BYTES`]: one `write_all` and `sync` per batch, which is the
//!   commit point. A line without its `\n` is a torn tail and is not read; the next append starts on a new line, so a
//!   torn line can never join a good one. The caller advances the read's cursor only after a batch is kept, so a cut
//!   loses a batch that is read again (a line twice is harmless). A batch that would pass either limit is **not** written
//!   and answered [`Kept::Full`]: the listing is then too long to track and the read must not conclude a delete from it.
//! * A card wipe or the reset of everything removes the folder with the rest (`wipe_tree`); a Disconnect calls [`remove`].
//!
//! Nothing here holds a secret: a cursor or an href is the other side's name for an item, not a credential.
//!
//! `run(&mut Vfs, &ConnStore) -> ConnEvent` is the `store` thread's whole part (sim and firmware call it).

use std::io::{self, Seek, SeekFrom, Write};

use nota_core::connect::{
    ConnEvent, ConnOp, ConnSettings, ConnState, ConnStore, Fresh, Seen, Slot, STATE_MAX,
};
use nota_core::params::K_CONN_SEEN_MAX;

use crate::agenda::{ensure_dir, exists, read_file};
use crate::transcript::{ignore_missing, replace_file, write_synced};
use crate::vfs::{FileOps, Vfs};

pub const DIR: &str = nota_core::card_path!("CONN");

/// The most the listing holds, in bytes (the listing is read whole).
pub const SEEN_MAX_BYTES: u64 = 256 * 1024;

/// One line of the listing, escapes included; a longer one is refused.
pub const SEEN_LINE_MAX: usize = 1_536;

/// The state file of the slot.
pub const fn state_path(slot: Slot) -> &'static str {
    match slot {
        Slot::Cal => nota_core::card_path!("CONN/C1.JSN"),
        Slot::Task => nota_core::card_path!("CONN/C2.JSN"),
    }
}

/// The temp the state is written to.
pub const fn temp_path(slot: Slot) -> &'static str {
    match slot {
        Slot::Cal => nota_core::card_path!("CONN/C1.TMP"),
        Slot::Task => nota_core::card_path!("CONN/C2.TMP"),
    }
}

/// The listing of the slot's unfinished read.
pub const fn seen_path(slot: Slot) -> &'static str {
    match slot {
        Slot::Cal => nota_core::card_path!("CONN/C1.PND"),
        Slot::Task => nota_core::card_path!("CONN/C2.PND"),
    }
}

/// What a batch of the listing met.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// On the card; the number of lines the listing holds now.
    Lines(usize),
    /// Over `K_CONN_SEEN_MAX` lines or [`SEEN_MAX_BYTES`]: nothing was written.
    Full,
}

fn invalid() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidInput)
}

fn ensure_conn_dir<V: Vfs>(vfs: &mut V) -> io::Result<()> {
    ensure_dir(vfs, nota_core::card_root!())?;
    ensure_dir(vfs, DIR)
}

// --- the state ----------------------------------------------------------------------------------

/// A whole temp without its state is the new state; any other temp is removed.
fn tidy_temp<V: Vfs>(vfs: &mut V, slot: Slot) -> io::Result<()> {
    let temp = temp_path(slot);
    if !exists(vfs, temp)? {
        return Ok(());
    }
    let promote = !exists(vfs, state_path(slot))?
        && matches!(
            read_file(vfs, temp, STATE_MAX as u64, &mut || {}),
            Ok(Some(bytes)) if ConnState::decode(&bytes).is_ok()
        );
    if promote {
        vfs.rename(temp, state_path(slot))
    } else {
        ignore_missing(vfs.remove(temp))
    }
}

/// The slot's state, or why the read starts as a first sync. A card error is an error, never a first sync.
pub fn load<V: Vfs>(
    vfs: &mut V,
    slot: Slot,
    settings: &ConnSettings,
) -> io::Result<Result<ConnState, Fresh>> {
    tidy_temp(vfs, slot)?;
    let fresh = match read_file(vfs, state_path(slot), STATE_MAX as u64, &mut || {}) {
        Ok(None) => Fresh::Missing,
        Err(e) if e.kind() == io::ErrorKind::InvalidData => Fresh::Unreadable,
        Err(e) => return Err(e),
        Ok(Some(bytes)) => match ConnState::decode(&bytes) {
            Err(_) => Fresh::Unreadable,
            Ok(state) if state.belongs_to(settings) => return Ok(Ok(state)),
            Ok(_) => Fresh::Foreign,
        },
    };
    clear_seen(vfs, slot)?;
    Ok(Err(fresh))
}

/// Replaces the slot's state (temp, `sync`, remove, rename). A state `ConnState::decode` would refuse is not written.
pub fn save<V: Vfs>(vfs: &mut V, slot: Slot, state: &ConnState) -> io::Result<()> {
    let bytes = state.encode().map_err(|_| invalid())?;
    ensure_conn_dir(vfs)?;
    replace_file(vfs, temp_path(slot), state_path(slot), &bytes)
}

/// Disconnect: the state and the listing go; nothing else is touched.
pub fn remove<V: Vfs>(vfs: &mut V, slot: Slot) -> io::Result<()> {
    for path in [state_path(slot), temp_path(slot), seen_path(slot)] {
        ignore_missing(vfs.remove(path))?;
    }
    Ok(())
}

// --- the listing of an unfinished read ----------------------------------------------------------

fn escape(text: &str, space: bool, out: &mut String) {
    for c in text.chars() {
        if c == '%' || c.is_control() || (space && c == ' ') {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        } else {
            out.push(c);
        }
    }
}

fn unescape(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes().iter();
    while let Some(&b) = rest.next() {
        if b == b'%' {
            let hi = char::from(*rest.next()?).to_digit(16)?;
            let lo = char::from(*rest.next()?).to_digit(16)?;
            bytes.push((hi * 16 + lo) as u8);
        } else {
            bytes.push(b);
        }
    }
    String::from_utf8(bytes).ok()
}

fn encode_line(seen: &Seen) -> io::Result<String> {
    if seen.href.is_empty() {
        return Err(invalid());
    }
    let mut line = String::new();
    escape(&seen.href, true, &mut line);
    line.push(' ');
    escape(&seen.etag, false, &mut line);
    line.push('\n');
    (line.len() <= SEEN_LINE_MAX)
        .then_some(line)
        .ok_or_else(invalid)
}

fn decode_line(line: &str) -> Option<Seen> {
    let (href, etag) = line.split_once(' ')?;
    (!href.is_empty()).then_some(())?;
    Some(Seen {
        href: unescape(href)?,
        etag: unescape(etag)?,
    })
}

/// The whole lines of the listing, in order; the torn tail and a line that does not read are left out.
fn parse(bytes: &[u8]) -> Vec<Seen> {
    let end = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    bytes[..end]
        .split(|&b| b == b'\n')
        .filter_map(|line| decode_line(std::str::from_utf8(line).ok()?))
        .collect()
}

fn read_seen_bytes<V: Vfs>(vfs: &mut V, slot: Slot) -> io::Result<Vec<u8>> {
    Ok(read_file(vfs, seen_path(slot), SEEN_MAX_BYTES, &mut || {})?.unwrap_or_default())
}

/// The listing so far; none is an empty list.
pub fn read_seen<V: Vfs>(vfs: &mut V, slot: Slot) -> io::Result<Vec<Seen>> {
    Ok(parse(&read_seen_bytes(vfs, slot)?))
}

/// Adds the batch to the listing (one `write_all`, one `sync`). `InvalidInput` for a line that cannot be written (no
/// href, or over [`SEEN_LINE_MAX`]); the batch is then not written either, and the caller must not trust the listing.
pub fn append_seen<V: Vfs>(vfs: &mut V, slot: Slot, batch: &[Seen]) -> io::Result<Kept> {
    let mut text = String::new();
    for seen in batch {
        text.push_str(&encode_line(seen)?);
    }
    let held = read_seen_bytes(vfs, slot)?;
    let lines = parse(&held).len();
    let torn = held.last().is_some_and(|&b| b != b'\n');
    if lines + batch.len() > K_CONN_SEEN_MAX
        || (held.len() + text.len() + usize::from(torn)) as u64 > SEEN_MAX_BYTES
    {
        return Ok(Kept::Full);
    }
    if batch.is_empty() {
        return Ok(Kept::Lines(lines));
    }
    if torn {
        text.insert(0, '\n');
    }
    ensure_conn_dir(vfs)?;
    match vfs.open_rw(seen_path(slot)) {
        Ok(mut file) => {
            file.seek(SeekFrom::End(0))?;
            file.write_all(text.as_bytes())?;
            file.sync()?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            write_synced(vfs, seen_path(slot), text.as_bytes())?;
        }
        Err(e) => return Err(e),
    }
    Ok(Kept::Lines(lines + batch.len()))
}

/// The listing ended (or never held): forget it.
pub fn clear_seen<V: Vfs>(vfs: &mut V, slot: Slot) -> io::Result<()> {
    ignore_missing(vfs.remove(seen_path(slot)))
}

// --- the store thread ---------------------------------------------------------------------------

/// The slot and operation of a command.
fn target(cmd: &ConnStore) -> (Slot, ConnOp) {
    match cmd {
        ConnStore::Load { slot, .. } => (*slot, ConnOp::Load),
        ConnStore::Save { slot, .. } => (*slot, ConnOp::Save),
        ConnStore::Seen { slot, .. } => (*slot, ConnOp::Seen),
        ConnStore::ReadSeen(slot) => (*slot, ConnOp::ReadSeen),
        ConnStore::ClearSeen(slot) | ConnStore::Remove(slot) => (*slot, ConnOp::Clear),
    }
}

/// The answer to a command the card cannot take (no card, a dead one).
pub fn failed(cmd: &ConnStore) -> ConnEvent {
    let (slot, op) = target(cmd);
    ConnEvent::Failed { slot, op }
}

/// Does one command and gives its answer; a card error is [`ConnEvent::Failed`], and the error is returned beside it
/// for the caller's log line.
pub fn run<V: Vfs>(vfs: &mut V, cmd: &ConnStore) -> (ConnEvent, Option<io::Error>) {
    let answer = match cmd {
        ConnStore::Load { slot, settings } => {
            load(vfs, *slot, settings).map(|state| ConnEvent::Loaded {
                slot: *slot,
                state: state.map(Box::new),
            })
        }
        ConnStore::Save { slot, state } => {
            save(vfs, *slot, state).map(|()| ConnEvent::Saved(*slot))
        }
        ConnStore::Seen { slot, lines } => {
            append_seen(vfs, *slot, lines).map(|kept| ConnEvent::Kept {
                slot: *slot,
                full: kept == Kept::Full,
            })
        }
        ConnStore::ReadSeen(slot) => {
            read_seen(vfs, *slot).map(|lines| ConnEvent::SeenRead { slot: *slot, lines })
        }
        ConnStore::ClearSeen(slot) => clear_seen(vfs, *slot).map(|()| ConnEvent::Cleared(*slot)),
        ConnStore::Remove(slot) => remove(vfs, *slot).map(|()| ConnEvent::Cleared(*slot)),
    };
    match answer {
        Ok(event) => (event, None),
        Err(e) => (failed(cmd), Some(e)),
    }
}

#[cfg(test)]
mod tests;

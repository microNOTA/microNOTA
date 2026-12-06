// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `NOTA/OUT/UNDO.JSL`: the before-rows of the command changes the page can undo. One sealed line per change, oldest first, at most `K_OUT_UNDO` lines
//! and [`FILE_MAX`] bytes: the oldest go when a new line would pass either.
//!
//! The file is a convenience and is never needed for anything else, so every failure here is the
//! caller's to ignore. It is written the way the outbox's files are:
//!
//! * a line is appended at the end of the valid part (one `write_all` and `sync`); a torn tail
//!   left by a cut is overwritten by the next append and is not listed;
//! * a rewrite (a dropped oldest line, a line marked undone) is temp, `sync`, remove, `rename`; a
//!   whole `UNDO.TMP` without its `UNDO.JSL` is promoted by the next read, anything else removed.
//!
//! It holds items' rows (a title is the user's word) and no secret; the secrecy sweep lists it
//! among the files that may hold content.
//!
//! `UNDO.JSL` is `NOTA/OUT/UNDO.JSL`: `heads`, `add` (append; rewrite past `K_OUT_UNDO` lines or 256 KiB),
//! `read`, `mark`; a convenience, every error is ignored by the store (`undo_step`).

use std::io::{self, Seek, SeekFrom, Write};

use nota_core::outlet::undo::{Head, Line};
use nota_core::params::K_OUT_UNDO;

use super::ensure_out_dir;
use crate::agenda::{exists, read_file};
use crate::transcript::{ignore_missing, replace_file, write_synced};
use crate::vfs::{FileOps, Vfs};

pub const UNDO_PATH: &str = nota_core::card_path!("OUT/UNDO.JSL");
pub const UNDO_TEMP_PATH: &str = nota_core::card_path!("OUT/UNDO.TMP");

/// The most the file holds; the oldest lines go before it is passed. A larger file is not ours.
pub const FILE_MAX: u64 = 256 * 1024;

/// A line of the valid part: its number and its text.
struct Kept {
    n: u32,
    text: String,
}

/// The valid part of the file: the lines up to the first that does not check, and its length.
struct Valid {
    lines: Vec<Kept>,
    bytes: u64,
    /// The file is longer than the valid part (a torn tail).
    torn: bool,
}

fn read_valid<V: Vfs>(vfs: &mut V) -> io::Result<Valid> {
    recover(vfs)?;
    let mut valid = Valid {
        lines: Vec::new(),
        bytes: 0,
        torn: false,
    };
    let bytes = match read_file(vfs, UNDO_PATH, FILE_MAX, &mut || {}) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(valid),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            valid.torn = true;
            return Ok(valid);
        }
        Err(e) => return Err(e),
    };
    let mut rest = &bytes[..];
    while let Some(end) = rest.iter().position(|&b| b == b'\n') {
        let (line, tail) = rest.split_at(end + 1);
        let head = std::str::from_utf8(line)
            .ok()
            .and_then(|text| Line::decode_head(text).ok().map(|head| (text, head)));
        let Some((text, head)) = head else {
            break;
        };
        valid.lines.push(Kept {
            n: head.n,
            text: text.to_owned(),
        });
        valid.bytes += line.len() as u64;
        rest = tail;
    }
    valid.torn = valid.bytes != bytes.len() as u64;
    Ok(valid)
}

/// A whole `UNDO.TMP` without its `UNDO.JSL` is the new file (a cut after the old one was
/// removed); any other temp is removed.
fn recover<V: Vfs>(vfs: &mut V) -> io::Result<()> {
    if !exists(vfs, UNDO_TEMP_PATH)? {
        return Ok(());
    }
    let whole = !exists(vfs, UNDO_PATH)?
        && match read_file(vfs, UNDO_TEMP_PATH, FILE_MAX, &mut || {}) {
            Ok(Some(bytes)) => std::str::from_utf8(&bytes).is_ok_and(|text| {
                !text.is_empty()
                    && text.lines().all(|l| Line::decode_head(l).is_ok())
                    && text.ends_with('\n')
            }),
            _ => false,
        };
    if whole {
        vfs.rename(UNDO_TEMP_PATH, UNDO_PATH)
    } else {
        ignore_missing(vfs.remove(UNDO_TEMP_PATH))
    }
}

fn write_all<V: Vfs>(vfs: &mut V, lines: &[Kept]) -> io::Result<()> {
    ensure_out_dir(vfs)?;
    if lines.is_empty() {
        return ignore_missing(vfs.remove(UNDO_PATH));
    }
    let text: String = lines.iter().map(|kept| kept.text.as_str()).collect();
    replace_file(vfs, UNDO_TEMP_PATH, UNDO_PATH, text.as_bytes())
}

/// The heads of the file, oldest first; a missing or unreadable file lists none.
pub fn heads<V: Vfs>(vfs: &mut V) -> Vec<Head> {
    let Ok(valid) = read_valid(vfs) else {
        return Vec::new();
    };
    valid
        .lines
        .iter()
        .filter_map(|kept| Line::decode_head(&kept.text).ok())
        .collect()
}

/// Adds the line. The oldest lines go while there would be more than `K_OUT_UNDO` or more than
/// [`FILE_MAX`] bytes; the common case appends.
pub fn add<V: Vfs>(vfs: &mut V, line: &Line) -> io::Result<()> {
    let text = line
        .encode()
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut valid = read_valid(vfs)?;
    let size = |lines: &[Kept]| lines.iter().map(|k| k.text.len() as u64).sum::<u64>();
    let mut dropped = false;
    while !valid.lines.is_empty()
        && (valid.lines.len() >= K_OUT_UNDO || size(&valid.lines) + text.len() as u64 > FILE_MAX)
    {
        valid.lines.remove(0);
        dropped = true;
    }
    if dropped || valid.torn {
        valid.lines.push(Kept { n: line.n, text });
        return write_all(vfs, &valid.lines);
    }
    ensure_out_dir(vfs)?;
    match vfs.open_rw(UNDO_PATH) {
        Ok(mut file) => {
            file.seek(SeekFrom::Start(valid.bytes))?;
            file.write_all(text.as_bytes())?;
            file.sync()
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            write_synced(vfs, UNDO_PATH, text.as_bytes())
        }
        Err(e) => Err(e),
    }
}

/// The line `n` with its row, or `None` when the file has no such line.
pub fn read<V: Vfs>(vfs: &mut V, n: u32) -> io::Result<Option<Line>> {
    let valid = read_valid(vfs)?;
    let Some(kept) = valid.lines.iter().find(|kept| kept.n == n) else {
        return Ok(None);
    };
    Line::decode(&kept.text)
        .map(Some)
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))
}

/// Marks the line `n` undone (no line, or one already marked, changes nothing).
pub fn mark<V: Vfs>(vfs: &mut V, n: u32) -> io::Result<()> {
    let mut valid = read_valid(vfs)?;
    let Some(kept) = valid.lines.iter_mut().find(|kept| kept.n == n) else {
        return Ok(());
    };
    let mut line =
        Line::decode(&kept.text).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    if line.undone {
        return Ok(());
    }
    line.undone = true;
    kept.text = line
        .encode()
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    write_all(vfs, &valid.lines)
}

#[cfg(test)]
mod tests;

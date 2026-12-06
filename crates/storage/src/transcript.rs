// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Transcript and memo state files.
//!
//! `NOTA/R0000123.TXT` is the transcript, `NOTA/TX/R0000123.TXS` the state line of the memo
//! (`nota_core::transcribe::state::Stored`), `.TMP` a file being written. Every write is
//! temp file, `sync`, `rename`, so a power loss leaves the old file or the new one, never half
//! of it. FAT's rename does not replace: a state file is replaced by `remove` then
//! `rename`, and the scan promotes a complete `.TMP` whose state file is missing.
//!
//! Nothing here runs in the audio path; the `store` thread calls it between card jobs.

use std::collections::BTreeSet;
use std::io::{self, Read, Write};

use nota_core::paging::{TranscriptError, TranscriptText};
use nota_core::transcribe::preview::ELLIPSIS;
use nota_core::transcribe::queue::Entry;
use nota_core::transcribe::state::{StateFile, Stored};
use nota_core::RecordingId;

use crate::library::{Library, RECORDINGS_DIR};
use crate::vfs::{FileOps, Vfs};

/// The folder of the state files, below the recordings folder.
pub const STATE_DIR: &str = nota_core::card_path!("TX");

/// A transcript is read whole for the page; a larger file is refused (about 40 hours of speech).
pub const TRANSCRIPT_READ_MAX: u64 = 4 << 20;

/// More than any state line is long (a few dozen bytes); a longer file is damaged.
const STATE_READ_MAX: u64 = 512;

pub fn transcript_path(id: RecordingId) -> String {
    format!("{RECORDINGS_DIR}/{}.TXT", id.base_name())
}

pub fn temp_path(id: RecordingId) -> String {
    format!("{RECORDINGS_DIR}/{}.TMP", id.base_name())
}

pub fn state_path(id: RecordingId) -> String {
    format!("{STATE_DIR}/{}.TXS", id.base_name())
}

fn state_temp_path(id: RecordingId) -> String {
    format!("{STATE_DIR}/{}.TMP", id.base_name())
}

pub(crate) fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

pub(crate) fn write_synced<V: Vfs>(vfs: &mut V, path: &str, bytes: &[u8]) -> io::Result<()> {
    let mut file = vfs.create_new(path)?;
    file.write_all(bytes)?;
    file.sync()
}

/// Writes `bytes` to `temp`, makes them durable and moves the file to `target`, which is
/// replaced if it exists. The file is closed before the rename (FatFs corrupts an open file
/// that is renamed). A temp file that could not be written completely is removed again; one
/// that is complete stays when the replace fails after the old file was removed, because the
/// scan promotes it (state lines) or removes it (transcripts).
pub(crate) fn replace_file<V: Vfs>(
    vfs: &mut V,
    temp: &str,
    target: &str,
    bytes: &[u8],
) -> io::Result<()> {
    ignore_missing(vfs.remove(temp))?;
    if let Err(e) = write_synced(vfs, temp, bytes) {
        // A leftover is removed by the next write or scan; the write's error is the one to report.
        let _ = vfs.remove(temp);
        return Err(e);
    }
    ignore_missing(vfs.remove(target))?;
    vfs.rename(temp, target)
}

/// Stores a transcript: LF line ends, UTF-8, nothing else. Empty text is refused:
/// an answer without speech writes no file.
pub fn write_transcript<V: Vfs>(vfs: &mut V, id: RecordingId, text: &str) -> io::Result<()> {
    if text.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "an empty transcript is not written",
        ));
    }
    let text = text.replace("\r\n", "\n");
    replace_file(vfs, &temp_path(id), &transcript_path(id), text.as_bytes())
}

/// Stores the state line of a memo, creating `NOTA/TX` when needed.
pub fn write_state<V: Vfs>(vfs: &mut V, id: RecordingId, stored: &Stored) -> io::Result<()> {
    match vfs.create_dir(STATE_DIR) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let line = format!("{}\n", stored.print());
    replace_file(vfs, &state_temp_path(id), &state_path(id), line.as_bytes())
}

/// Deletes everything the transcription keeps for a memo: state line, leftovers and transcript.
/// The recording is the library's job. Every file is tried; the first error is reported.
pub fn remove_all<V: Vfs>(vfs: &mut V, id: RecordingId) -> io::Result<()> {
    let paths = [
        state_path(id),
        state_temp_path(id),
        temp_path(id),
        transcript_path(id),
    ];
    let mut first = Ok(());
    for path in paths {
        let result = ignore_missing(vfs.remove(&path));
        if first.is_ok() {
            first = result;
        }
    }
    first
}

/// The start of a transcript for the device's preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Excerpt {
    pub text: String,
    /// The file goes on after `text`.
    pub cut: bool,
}

/// Up to `max` bytes of the transcript, shortened to whole characters.
pub fn read_preview<V: Vfs>(vfs: &mut V, id: RecordingId, max: u64) -> io::Result<Excerpt> {
    let mut bytes = Vec::new();
    vfs.open_read(&transcript_path(id))?
        .take(max.saturating_add(1))
        .read_to_end(&mut bytes)?;
    let cut = u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max;
    bytes.truncate(usize::try_from(max).unwrap_or(usize::MAX));
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) => {
            let valid = e.utf8_error().valid_up_to();
            let truncated_char = e.utf8_error().error_len().is_none();
            let bytes = e.into_bytes();
            if truncated_char {
                String::from_utf8_lossy(&bytes[..valid]).into_owned()
            } else {
                String::from_utf8_lossy(&bytes).into_owned()
            }
        }
    };
    Ok(Excerpt { text, cut })
}

/// The whole transcript for the page and its download. Invalid UTF-8, which only
/// another program can have written, shows as U+FFFD; a file above [`TRANSCRIPT_READ_MAX`]
/// is `InvalidData`.
pub fn read_transcript<V: Vfs>(vfs: &mut V, id: RecordingId) -> io::Result<String> {
    let path = transcript_path(id);
    if vfs.stat(&path)?.size > TRANSCRIPT_READ_MAX {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "transcript too large",
        ));
    }
    let mut bytes = Vec::new();
    vfs.open_read(&path)?.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The transcript for the transcript view: up to `max` bytes in whole characters, closed by `…`
/// when the file went on. A missing file is `Missing` (the view
/// shows the memo's state), any other read error `Card`.
pub fn read_view<V: Vfs>(
    vfs: &mut V,
    id: RecordingId,
    max: u64,
) -> Result<TranscriptText, TranscriptError> {
    let excerpt = read_preview(vfs, id, max).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => TranscriptError::Missing,
        _ => TranscriptError::Card,
    })?;
    let mut text = excerpt.text;
    if excerpt.cut {
        text.truncate(text.trim_end().len());
        text.push(ELLIPSIS);
    }
    Ok(TranscriptText::new(&text))
}

/// The state line of a memo as it was stored (its time and model, for the page's "Transcribed
/// <date> · <model>"); `None` when there is none or it is damaged.
pub fn read_stored<V: Vfs>(vfs: &mut V, id: RecordingId) -> io::Result<Option<Stored>> {
    Ok(match read_state(vfs, &state_path(id))? {
        Some(StateFile::Present(stored)) => Some(stored),
        _ => None,
    })
}

fn read_state<V: Vfs>(vfs: &mut V, path: &str) -> io::Result<Option<StateFile>> {
    let mut bytes = Vec::new();
    match vfs.open_read(path) {
        Ok(file) => file.take(STATE_READ_MAX + 1).read_to_end(&mut bytes)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok(Some(
        if u64::try_from(bytes.len()).map_or(true, |n| n > STATE_READ_MAX) {
            StateFile::Damaged
        } else {
            StateFile::read(&bytes)
        },
    ))
}

/// What the card holds for the memos of the last library scan, for
/// `Queue::rebuild`: a memo with a transcript or a state line, in the library's order. The
/// state line of a memo that has a transcript is not read (the transcript wins).
///
/// Also tidies up: a `.TMP` of an interrupted transcript is removed; of an interrupted state
/// line it is promoted when the state line is missing and the temp file is complete (the
/// replace was cut between its `remove` and `rename`), else removed. A failed tidy-up is left
/// for the next scan; it does not fail this one.
pub fn scan<V: Vfs>(library: &mut Library<V>) -> io::Result<Vec<Entry>> {
    let marked = tidy_state_dir(library.vfs_mut())?;
    let temps: Vec<RecordingId> = library.temp_ids().to_vec();
    for id in temps {
        let _ = library.vfs_mut().remove(&temp_path(id));
    }
    let mut wanted: Vec<RecordingId> = marked
        .into_iter()
        .chain(library.transcript_ids().iter().copied())
        .filter(|&id| library.find(id).is_some())
        .collect();
    wanted.sort_unstable();
    wanted.dedup();
    let mut entries = Vec::with_capacity(wanted.len());
    for id in wanted.into_iter().rev() {
        let has_transcript = library.has_transcript(id);
        let state_file = if has_transcript {
            StateFile::Absent
        } else {
            read_state(library.vfs_mut(), &state_path(id))?.unwrap_or(StateFile::Absent)
        };
        entries.push(Entry {
            id,
            state_file,
            has_transcript,
        });
    }
    Ok(entries)
}

/// Lists `NOTA/TX`, tidies its temp files and returns the ids that have a state file.
fn tidy_state_dir<V: Vfs>(vfs: &mut V) -> io::Result<Vec<RecordingId>> {
    let mut states = BTreeSet::new();
    let mut temps = BTreeSet::new();
    let walked = vfs.visit_dir(STATE_DIR, &mut |entry| {
        if entry.is_dir {
            return;
        }
        if let Some(id) = RecordingId::parse_with_extension(entry.name, "TXS") {
            states.insert(id);
        } else if let Some(id) = RecordingId::parse_with_extension(entry.name, "TMP") {
            temps.insert(id);
        }
    });
    match walked {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    }
    for id in temps {
        let temp = state_temp_path(id);
        let promote = !states.contains(&id)
            && matches!(read_state(vfs, &temp), Ok(Some(StateFile::Present(_))));
        let tidied = if promote {
            vfs.rename(&temp, &state_path(id))
        } else {
            vfs.remove(&temp)
        };
        if tidied.is_ok() && promote {
            states.insert(id);
        }
    }
    Ok(states.into_iter().collect())
}

#[cfg(test)]
mod tests;

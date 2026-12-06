// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `NOTA/STATS.JSN` on the card:
//! the usage months, the times of the last clock sync and the last transcription session, and the optional `orgsince` and `last`.
//!
//! The rules and the text are `nota_core::stats`'s; this file keeps the bytes safe:
//!
//! * A write is temp, `sync`, remove, `rename` (FAT's rename never replaces), one small
//!   file per command. A cut between the remove and the rename leaves a whole `STATS.TMP`
//!   and no `STATS.JSN`: the next read promotes it.
//! * A file that does not read (a bad month, not JSON, another version, too large) starts empty:
//!   [`Read::damaged`] tells the caller, which logs one line (no text of the file). The next
//!   write replaces it. A card error is an error, never an empty file.
//!
//! Nothing here runs in the audio path; the `store` thread calls it between card jobs.
//!
//! `run(&StatsStore) -> io::Result<bool>` (true if the file was damaged) and `last_times(vfs, Option<&Last>)
//! -> LastTimes`; shared by the sim's store and the `store` thread.

use std::io;

use nota_core::app::StatsStore;
use nota_core::outlet::state::Last;
use nota_core::stats::{LastTimes, Stats, STATS_READ_MAX};

use crate::agenda::{ensure_dir, exists, read_file};
use crate::transcript::{ignore_missing, replace_file};
use crate::vfs::Vfs;

pub const STATS_PATH: &str = nota_core::card_path!("STATS.JSN");
pub const STATS_TEMP_PATH: &str = nota_core::card_path!("STATS.TMP");

/// What a read found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub stats: Stats,
    /// The file was there and did not read: `stats` is empty.
    pub damaged: bool,
}

/// What a whole temp file left by a power cut means: the new file when the old one is gone,
/// otherwise nothing (removed).
fn tidy_temp<V: Vfs>(vfs: &mut V) -> io::Result<()> {
    if !exists(vfs, STATS_TEMP_PATH)? {
        return Ok(());
    }
    let promote = !exists(vfs, STATS_PATH)?
        && matches!(
            read_file(vfs, STATS_TEMP_PATH, STATS_READ_MAX, &mut || {}),
            Ok(Some(bytes)) if Stats::decode(&bytes).is_ok()
        );
    if promote {
        vfs.rename(STATS_TEMP_PATH, STATS_PATH)
    } else {
        ignore_missing(vfs.remove(STATS_TEMP_PATH))
    }
}

/// The file, or an empty `Stats` when there is none or it does not read.
pub fn read<V: Vfs>(vfs: &mut V) -> io::Result<Read> {
    tidy_temp(vfs)?;
    let bytes = match read_file(vfs, STATS_PATH, STATS_READ_MAX, &mut || {}) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            return Ok(Read {
                stats: Stats::new(),
                damaged: false,
            })
        }
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            return Ok(Read {
                stats: Stats::new(),
                damaged: true,
            })
        }
        Err(e) => return Err(e),
    };
    Ok(match Stats::decode(&bytes) {
        Ok(stats) => Read {
            stats,
            damaged: false,
        },
        Err(_) => Read {
            stats: Stats::new(),
            damaged: true,
        },
    })
}

/// Replaces the file with `stats`, creating `NOTA` when the card has none yet.
pub fn write<V: Vfs>(vfs: &mut V, stats: &Stats) -> io::Result<()> {
    ensure_dir(vfs, nota_core::card_root!())?;
    replace_file(vfs, STATS_TEMP_PATH, STATS_PATH, &stats.encode())
}

/// One order: reads the file, applies it and writes it back. Returns whether the file was
/// damaged and has been started again. `Read` changes nothing and writes nothing (the caller
/// answers it with [`read`], which any reader of the file, the page's statistics too, shares).
pub fn run<V: Vfs>(vfs: &mut V, cmd: &StatsStore) -> io::Result<bool> {
    let Read { mut stats, damaged } = read(vfs)?;
    match cmd {
        StatsStore::Add(counted) => stats.add(counted.month, &counted.usage),
        StatsStore::Stamp(kind, at) => stats.stamp(*kind, *at),
        StatsStore::OrgSince(at) => stats.set_org_since(*at),
        StatsStore::Last(status) => stats.set_last_status(status),
        StatsStore::Read => return Ok(damaged),
    }
    write(vfs, &stats)?;
    Ok(damaged)
}

/// The four last times of the status page: this file's two and, when the outlet
/// has an outbox, the two of its state (`STATE.last`). A card that does not answer gives
/// *never*, for a page must show something.
pub fn last_times<V: Vfs>(vfs: &mut V, outlet: Option<&Last>) -> LastTimes {
    let stats = read(vfs).map(|read| read.stats).unwrap_or_default();
    LastTimes::of(&stats, outlet)
}

#[cfg(test)]
mod tests;

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `NOTA/STATS.JSN` as data: the usage months and the last-sync times.
//!
//! Pure: [`Stats`] is the file's content with the rules of a valid file and its text; the
//! `store` thread reads and writes it (`nota_storage::stats`). A file that does not read is no
//! `Stats`: the caller starts empty and says so. [`LastTimes`] is what the page's status and the
//! API list: the two times of this file and the two of the outlet's `STATE.JSN`.
//!
//! `Stats` is `STATS.JSN` as data (`v`, the `Months` flattened, `sync`, `last`, `orgsince`) with `SyncKind` and
//! `LastTimes::of` (see [`last`]).

use serde::{Deserialize, Serialize};

use crate::time::UnixSecs;
use crate::usage::{Month, Months, Usage};

pub mod last;
pub use last::{LastRecord, LastStatus};

/// The file's `v`.
pub const STATS_VERSION: u32 = 1;

/// A file larger than this is not ours (24 months of six counts are about 3 KiB).
pub const STATS_READ_MAX: u64 = 64 * 1024;

/// Which time a session stamps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncKind {
    /// A clock sync against the time server succeeded.
    Clock,
    /// The transcription service answered in a session (the first answer of the session).
    Tx,
}

/// `{"clock":…,"tx":…}`: seconds since 1970; a missing time reads as never.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncTimes {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx: Option<i64>,
}

/// Why a file is not a `Stats`; no text of the file is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatsError {
    /// Not JSON of the file's shape (a bad month text, a count that is not a number, …).
    Syntax,
    /// `v` is missing or not [`STATS_VERSION`].
    Version,
}

impl std::fmt::Display for StatsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            StatsError::Syntax => "STATS.JSN does not read",
            StatsError::Version => "STATS.JSN has another version",
        })
    }
}

impl std::error::Error for StatsError {}

/// The content of `STATS.JSN`: `{"v":1,"months":[…],"older":{…},"sync":{…}}`. Cleared by the
/// card wipe of a full reset only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stats {
    #[serde(default)]
    v: u32,
    #[serde(flatten)]
    pub months: Months,
    #[serde(default)]
    pub sync: SyncTimes,
    /// The status view's last transcription and failures: absent until a session
    /// sets one, and on a card of an older firmware, which ignores the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<LastRecord>,
    /// When `ORGANISE` went on (seconds since 1970): a transcript made from then on
    /// that no organise state mentions is queued again at the next boot. Absent on a card of an older
    /// firmware, which ignores the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orgsince: Option<i64>,
}

impl Default for Stats {
    fn default() -> Stats {
        Stats::new()
    }
}

impl Stats {
    /// No usage and no times: what a missing or damaged file starts as.
    pub fn new() -> Stats {
        Stats {
            v: STATS_VERSION,
            months: Months::new(),
            sync: SyncTimes::default(),
            last: None,
            orgsince: None,
        }
    }

    /// Counts `usage` in `month` (zero usage changes nothing).
    pub fn add(&mut self, month: Month, usage: &Usage) {
        self.months.add_to(month, usage);
    }

    /// Records the time of a sync, replacing the last one.
    pub fn stamp(&mut self, kind: SyncKind, at: UnixSecs) {
        match kind {
            SyncKind::Clock => self.sync.clock = Some(at.get()),
            SyncKind::Tx => self.sync.tx = Some(at.get()),
        }
    }

    /// Records the moment `ORGANISE` went on (or, on a card without one, the first boot's guess).
    pub fn set_org_since(&mut self, at: UnixSecs) {
        self.orgsince = Some(at.get());
    }

    pub fn org_since(&self) -> Option<UnixSecs> {
        self.orgsince.map(UnixSecs::new)
    }

    /// What the file says of the last transcription and failures.
    pub fn last_status(&self) -> LastStatus {
        self.last
            .as_ref()
            .map(LastRecord::status)
            .unwrap_or_default()
    }

    /// Sets what `status` says; a part it lacks keeps the file's. An empty status changes nothing.
    pub fn set_last_status(&mut self, status: &LastStatus) {
        if !status.is_empty() {
            self.last = Some(self.last.clone().unwrap_or_default().merged(status));
        }
    }

    pub fn clock(&self) -> Option<UnixSecs> {
        self.sync.clock.map(UnixSecs::new)
    }

    pub fn tx(&self) -> Option<UnixSecs> {
        self.sync.tx.map(UnixSecs::new)
    }

    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_else(|_| unreachable!("plain numbers and strings"))
    }

    /// Reads a file's bytes, applying the rules of a valid file (the months are normalised).
    pub fn decode(bytes: &[u8]) -> Result<Stats, StatsError> {
        let stats: Stats = serde_json::from_slice(bytes).map_err(|_| StatsError::Syntax)?;
        if stats.v == STATS_VERSION {
            Ok(stats)
        } else {
            Err(StatsError::Version)
        }
    }
}

/// The four last times the status shows; `None` is *never*.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LastTimes {
    /// The last clock sync (`STATS.JSN`).
    pub clock: Option<UnixSecs>,
    /// The last transcription session that reached the service (`STATS.JSN`).
    pub tx: Option<UnixSecs>,
    /// The last delivery to the outlet (`STATE.last.delivery`).
    pub delivery: Option<UnixSecs>,
    /// The last pull (`STATE.last.pull`).
    pub pull: Option<UnixSecs>,
}

impl LastTimes {
    /// The two times of the stats file and the two of the outlet's state (`None` without an
    /// outbox: an outlet that was never on has no times).
    pub fn of(stats: &Stats, outlet: Option<&crate::outlet::state::Last>) -> LastTimes {
        LastTimes {
            clock: stats.clock(),
            tx: stats.tx(),
            delivery: outlet
                .and_then(|last| last.delivery)
                .map(|d| UnixSecs::new(d.at)),
            pull: outlet
                .and_then(|last| last.pull)
                .map(|p| UnixSecs::new(p.at)),
        }
    }
}

#[cfg(test)]
mod tests;

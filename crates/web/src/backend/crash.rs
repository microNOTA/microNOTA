// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the Crash records page and its download show: the records of the device's `crash.rec` blob
//! (`nota_core::crash`) and whether an open device keeps a core dump. The device gives the blob's
//! bytes (`WebBackend::crash_blob`) and the page decodes them here, so a blob that is missing,
//! damaged or newer than this code reads is **no records**, never a page error.
//!
//! A [`CrashLog`] holds records only: the type has no field for a message or memory, and the dump
//! itself is never read by the page, only its presence is (it can hold the keys).

use nota_core::crash::{Record, Records};

use super::WebBackend;

/// The records the page lists, and whether an open device also keeps a core dump.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CrashLog {
    records: Records,
    core_dump: bool,
}

impl CrashLog {
    /// What the device holds now. Never fails: no blob, or one that does not read back, is no records.
    pub fn read(backend: &dyn WebBackend) -> CrashLog {
        let records = backend
            .crash_blob()
            .and_then(|bytes| Records::decode(&bytes).ok())
            .unwrap_or_default();
        CrashLog {
            records,
            core_dump: backend.core_dump_kept(),
        }
    }

    /// The records, the newest first.
    pub fn newest_first(&self) -> impl Iterator<Item = &Record> {
        self.records.newest_first()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// An open device that holds a valid core dump.
    pub const fn core_dump(&self) -> bool {
        self.core_dump
    }
}

#[cfg(test)]
mod tests;

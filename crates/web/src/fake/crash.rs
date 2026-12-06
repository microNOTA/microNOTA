// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fake device's crash records: the `crash.rec` blob and the core dump flag a test sets.
//!
//! `FakeBackend::set_crash_blob`, `set_core_dump`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use super::FakeBackend;

#[derive(Debug, Default)]
pub(super) struct CrashFake {
    pub(super) blob: Mutex<Option<Vec<u8>>>,
    pub(super) core_dump: AtomicBool,
}

impl FakeBackend {
    /// The bytes of `crash.rec`; `None` takes the key away.
    pub fn set_crash_blob(&self, blob: Option<Vec<u8>>) {
        *self.crash.blob.lock().unwrap_or_else(|e| e.into_inner()) = blob;
    }

    /// An open device with a core dump.
    pub fn set_core_dump(&self, kept: bool) {
        self.crash.core_dump.store(kept, Ordering::Relaxed);
    }

    pub(super) fn crash_blob_bytes(&self) -> Option<Vec<u8>> {
        self.crash
            .blob
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(super) fn core_dump_flag(&self) -> bool {
        self.crash.core_dump.load(Ordering::Relaxed)
    }
}

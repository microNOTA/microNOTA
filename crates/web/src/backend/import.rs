// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The import's preview as the page keeps it: the plan the device made of a checked data file, held
//! for `K_IMP_HOLD` with the agenda's `seq` it was made at (the plan carries it). One plan at a
//! time: a new file replaces the one held. The words of the file are in the plan (the skipped
//! titles): nothing here logs them.
//!
//! `WebBackend::import_preview(Checked) -> Result<Kept, PreviewError>` and `import_apply(number,
//! settings) -> WebReply`; `ImportHold` is one plan with a number, `K_IMP_HOLD`, shared by firmware
//! and `FakeBackend`; the fake's `advance_import_clock`, `bump_import_seq`, `imports_applied`,
//! `set_import_reply`.

use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use nota_core::data::import::{MergeError, MergePlan};
use nota_core::params::K_IMP_HOLD;
use nota_core::time::Millis;

/// A plan the page can show and apply: `number` is what the apply's form names, so that a
/// preview shown in another tab, and replaced since, is not applied by mistake.
#[derive(Clone)]
pub struct Kept {
    pub number: u32,
    pub plan: Arc<MergePlan>,
}

impl fmt::Debug for Kept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Kept({})", self.number)
    }
}

/// Why a checked file got no preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewError {
    /// The device would hold more than it can: the message is the plan's (`Display`).
    Refused(MergeError),
    /// The agenda is not in memory yet, or the device did not answer in time: try again.
    Busy,
}

struct Entry {
    number: u32,
    plan: Arc<MergePlan>,
    at: Millis,
}

/// The one plan kept, and its age.
pub struct ImportHold {
    slot: Mutex<Option<Entry>>,
    count: AtomicU32,
    clock: Box<dyn Fn() -> Millis + Send + Sync>,
}

impl ImportHold {
    /// Time from the monotonic clock, counted from now.
    pub fn new() -> ImportHold {
        let start = Instant::now();
        ImportHold::with_clock(move || {
            Millis::new(u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX))
        })
    }

    /// Time from `clock`, monotonic milliseconds (a test moves it by hand).
    pub fn with_clock(clock: impl Fn() -> Millis + Send + Sync + 'static) -> ImportHold {
        ImportHold {
            slot: Mutex::new(None),
            count: AtomicU32::new(0),
            clock: Box::new(clock),
        }
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Option<Entry>> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Keeps `plan` from now on, in place of the one held.
    pub fn keep(&self, plan: Arc<MergePlan>) -> Kept {
        let number = self.count.fetch_add(1, Ordering::Relaxed) + 1;
        let at = (self.clock)();
        *self.slot() = Some(Entry {
            number,
            plan: plan.clone(),
            at,
        });
        Kept { number, plan }
    }

    /// The plan held, while it is younger than `K_IMP_HOLD` (an older one is dropped).
    pub fn current(&self) -> Option<Kept> {
        let now = (self.clock)();
        let mut slot = self.slot();
        let held = slot.as_ref()?;
        if now.get().saturating_sub(held.at.get()) > K_IMP_HOLD.get() {
            *slot = None;
            return None;
        }
        Some(Kept {
            number: held.number,
            plan: held.plan.clone(),
        })
    }

    /// The plan the apply names, if it is the one held and not too old.
    pub fn named(&self, number: u32) -> Option<Kept> {
        self.current().filter(|kept| kept.number == number)
    }

    /// The plan is used up (applied, or known to be stale).
    pub fn release(&self, number: u32) {
        let mut slot = self.slot();
        if slot.as_ref().is_some_and(|held| held.number == number) {
            *slot = None;
        }
    }
}

impl Default for ImportHold {
    fn default() -> ImportHold {
        ImportHold::new()
    }
}

impl fmt::Debug for ImportHold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ImportHold")
    }
}

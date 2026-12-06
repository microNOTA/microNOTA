// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fake device's import: the checked file is planned by the same
//! `plan_merge` as the firmware's, against the agenda a test put in (`set_api_agenda`), and the
//! plan is kept by the same [`ImportHold`], whose clock a test moves. The fake's agenda does not
//! change when a plan is applied: it records the plan and the box, and moves its `seq` as the
//! device does, so that a second apply of the same plan is stale.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use nota_core::data::import::{plan_merge, Checked, MergeEnv, MergePlan};
use nota_core::time::{Millis, UnixSecs};
use nota_core::web::WebReply;

use super::FakeBackend;
use crate::backend::{ImportHold, Kept, PreviewError};

/// What the fake keeps of the import.
#[derive(Debug)]
pub(super) struct ImportFake {
    hold: ImportHold,
    now: Arc<AtomicU64>,
    seq: AtomicU64,
    applied: Mutex<Vec<(Arc<MergePlan>, bool)>>,
    reply: Mutex<Option<WebReply>>,
    /// The power-save modes the upload probe asked for, in order.
    #[cfg(any(test, feature = "probe"))]
    probes: Mutex<Vec<String>>,
}

impl Default for ImportFake {
    fn default() -> ImportFake {
        let now = Arc::new(AtomicU64::new(0));
        let clock = now.clone();
        ImportFake {
            hold: ImportHold::with_clock(move || Millis::new(clock.load(Ordering::Relaxed))),
            now,
            seq: AtomicU64::new(1),
            applied: Mutex::new(Vec::new()),
            reply: Mutex::new(None),
            #[cfg(any(test, feature = "probe"))]
            probes: Mutex::new(Vec::new()),
        }
    }
}

impl FakeBackend {
    /// Moves the time the kept plan ages by.
    pub fn advance_import_clock(&self, by: Millis) {
        self.import.now.fetch_add(by.get(), Ordering::Relaxed);
    }

    /// The agenda moved on (an edit, another import): a plan made before is stale.
    pub fn bump_import_seq(&self) {
        self.import.seq.fetch_add(1, Ordering::Relaxed);
    }

    /// Forces the answer of the next applies (`None`: as the fake decides).
    pub fn set_import_reply(&self, reply: Option<WebReply>) {
        *self.import.reply.lock().unwrap_or_else(|e| e.into_inner()) = reply;
    }

    /// The modes the upload probe set and put back, in order (the fake's mode is always `min`).
    #[cfg(any(test, feature = "probe"))]
    pub fn probe_modes(&self) -> Vec<String> {
        self.import
            .probes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[cfg(any(test, feature = "probe"))]
    pub(super) fn probe_mode(&self, mode: &str) -> Option<String> {
        self.import
            .probes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(mode.to_owned());
        Some("min".to_owned())
    }

    /// The plans applied so far, with the box of the file's settings.
    pub fn imports_applied(&self) -> Vec<(Arc<MergePlan>, bool)> {
        self.import
            .applied
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(super) fn plan_import(&self, file: Checked) -> Result<Kept, PreviewError> {
        let device = self.state().host.clone().unwrap_or_default();
        let seq = self.import.seq.load(Ordering::Relaxed);
        let planned = self
            .api
            .read_agenda(|agenda, now| {
                let on_card = |_| false;
                let env = MergeEnv {
                    device: &device,
                    now: now.unwrap_or(UnixSecs::new(0)),
                    seq,
                    on_card: &on_card,
                };
                plan_merge(agenda, &file, &env)
            })
            .ok_or(PreviewError::Busy)?;
        let plan = planned.map_err(PreviewError::Refused)?;
        Ok(self.import.hold.keep(Arc::new(plan)))
    }

    pub(super) fn kept_import(&self) -> Option<Kept> {
        self.import.hold.current()
    }

    pub(super) fn apply_import(&self, number: u32, settings: bool) -> WebReply {
        let Some(kept) = self.import.hold.named(number) else {
            return WebReply::ChangedSince;
        };
        if kept.plan.seq() != self.import.seq.load(Ordering::Relaxed) {
            self.import.hold.release(number);
            return WebReply::ChangedSince;
        }
        let forced = *self.import.reply.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(reply) = forced {
            if reply != WebReply::Failed {
                self.import.hold.release(number);
            }
            return reply;
        }
        self.import
            .applied
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((kept.plan, settings));
        self.import.seq.fetch_add(1, Ordering::Relaxed);
        self.import.hold.release(number);
        WebReply::Saved
    }
}

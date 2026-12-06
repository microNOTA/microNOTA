// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the To Do conversations share: the answer being received ([`Inbox`]: head, the 2xx body held whole under the probe's
//! bound) and the steps a page of items is staged into ([`Staged`]: batches cut at `K_CONN_BATCH`, refusals in order).

use crate::connect::conv::{
    Batcher, Class, Ctx, Flow, Head, Hook, Probe, Refusal, RemoteItem, Step,
};
use crate::connect::Reason;
use crate::pause;

/// One answer on its way in. A body is kept only for a `2xx` (an error's body is the probe's, bounded).
pub(super) struct Inbox {
    probe: Probe,
    head: Option<Head>,
    body: Vec<u8>,
}

impl Inbox {
    pub fn new() -> Inbox {
        Inbox {
            probe: Probe::new(),
            head: None,
            body: Vec::new(),
        }
    }

    /// A new request goes out.
    pub fn reset(&mut self) {
        self.probe = Probe::new();
        self.head = None;
        self.body.clear();
    }

    pub fn head(&mut self, head: &Head) -> Flow {
        self.head = Some(head.clone());
        self.probe.head(head)
    }

    pub fn piece(&mut self, bytes: &[u8]) -> Flow {
        pause::point();
        let flow = self.probe.piece(bytes);
        if flow == Flow::Read && self.head.as_ref().is_some_and(|h| ok(h.status)) {
            self.body.extend_from_slice(bytes);
        }
        flow
    }

    pub fn status(&self) -> Option<u16> {
        self.head.as_ref().map(|h| h.status)
    }

    /// The body went over the bound.
    pub fn exceeded(&self) -> bool {
        self.probe.exceeded()
    }

    pub fn class(&self, ctx: Ctx, hook: &dyn Hook) -> Class {
        self.probe.class(ctx, hook)
    }

    /// The body held, once.
    pub fn take(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.body)
    }
}

fn ok(status: u16) -> bool {
    (200..300).contains(&status)
}

/// What the answer being dealt with hands on, staged until the answer is whole.
#[derive(Default)]
pub(super) struct Staged {
    pub steps: Vec<Step>,
    batcher: Batcher,
}

impl Staged {
    pub fn item(&mut self, item: &RemoteItem) {
        match self.batcher.push(item) {
            Ok(Some(batch)) => self.steps.push(Step::Items(batch)),
            Ok(None) => {}
            Err(_) => self.refuse(
                super::super::wire::fit(&item.link.id, crate::connect::ID_MAX),
                Reason::TooLong,
            ),
        }
    }

    pub fn refuse(&mut self, id: Option<String>, reason: Reason) {
        let Some(id) = id else { return };
        self.flush();
        self.steps.push(Step::Refused(Refusal { id, reason }));
    }

    /// The items waiting become a step.
    pub fn flush(&mut self) {
        if let Some(batch) = std::mem::take(&mut self.batcher).finish() {
            self.steps.push(Step::Items(batch));
        }
    }
}

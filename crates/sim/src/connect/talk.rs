// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What [`super::FakeRemote::serve`] hands the device: a `Conversation` that never asks for a request, because the
//! fake answers at the level of items. The steps are the ones a real conversation yields after its scanner: `Items` in batches of
//! at most `K_CONN_BATCH`, `Pushed`, `Refused`, `Failed(class)` (the end of a try) and `Done`.
//!
//! The other side has already acted when the `Talk` is made (a put is applied whether or not the device ever hears of it),
//! so a `Talk` that fails with the answer lost is the case a cut after the other side applied it makes. `after` is the time the
//! call takes on the virtual clock; `cursor` the token a whole read ends with (none after a failure); `full` whether the
//! read listed everything (the listing a delete may be concluded from).

use std::collections::VecDeque;

use nota_core::connect::conv::{
    Answer, Batcher, Class, Conversation, Failure, Flow, Head, Pushed, Refusal, RemoteItem, Step,
};
use nota_core::connect::{Reason, RemoteList};
use nota_core::Millis;

#[derive(Default)]
pub struct Talk {
    steps: VecDeque<Step>,
    batcher: Batcher,
    pub(super) after: Millis,
    pub(super) cursor: Option<String>,
    pub(super) full: bool,
    pub(super) lists: Vec<RemoteList>,
}

impl Talk {
    /// The time the call takes.
    pub fn after(&self) -> Millis {
        self.after
    }

    /// The token a read that ended whole gives.
    pub fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }

    /// Whether the read listed every live item.
    pub fn full(&self) -> bool {
        self.full
    }

    /// The lists a lists request listed (a read that failed lists none).
    pub fn lists(&self) -> &[RemoteList] {
        &self.lists
    }

    pub(super) fn item(&mut self, item: &RemoteItem) {
        if let Ok(Some(batch)) = self.batcher.push(item) {
            self.steps.push_back(Step::Items(batch));
        }
    }

    pub(super) fn refuse(&mut self, id: &str, reason: Reason) {
        self.refused(Refusal {
            id: id.to_owned(),
            reason,
        });
    }

    pub(super) fn refused(&mut self, refusal: Refusal) {
        self.flush();
        self.steps.push_back(Step::Refused(refusal));
    }

    pub(super) fn pushed(&mut self, pushed: Pushed) {
        self.steps.push_back(Step::Pushed(pushed));
    }

    fn flush(&mut self) {
        if let Some(batch) = std::mem::take(&mut self.batcher).finish() {
            self.steps.push_back(Step::Items(batch));
        }
    }

    pub(super) fn finish(&mut self) {
        self.flush();
        self.steps.push_back(Step::Done);
    }

    pub(super) fn fail(&mut self, class: Class) {
        self.flush();
        self.steps.push_back(Step::Failed(class));
    }

    /// Runs the conversation to its end and sorts what it yielded (for a test that asks what was said, not how).
    pub fn settle(mut self) -> Settled {
        let mut settled = Settled {
            after: self.after,
            cursor: self.cursor.clone(),
            full: self.full,
            lists: self.lists.clone(),
            ..Settled::default()
        };
        loop {
            match self.step() {
                Step::Items(batch) => {
                    settled.batches.push(batch.len());
                    settled.items.extend(batch.iter().filter_map(Result::ok));
                }
                Step::Pushed(pushed) => settled.pushed.push(pushed),
                Step::Refused(refusal) => settled.refused.push(refusal),
                Step::Failed(class) => settled.failed = Some(class),
                Step::Done => return settled,
                Step::Send(_) => unreachable!("a FakeRemote never asks for a request"),
            }
            if settled.failed.is_some() {
                return settled;
            }
        }
    }
}

/// A [`Talk`] run to its end.
#[derive(Debug, Default)]
pub struct Settled {
    pub items: Vec<RemoteItem>,
    /// The size of each batch handed over, in order.
    pub batches: Vec<usize>,
    pub pushed: Vec<Pushed>,
    pub refused: Vec<Refusal>,
    /// How the try ended, if it failed (`Done` otherwise).
    pub failed: Option<Class>,
    pub cursor: Option<String>,
    pub full: bool,
    pub lists: Vec<RemoteList>,
    pub after: Millis,
}

impl Answer for Talk {
    fn head(&mut self, _head: &Head) -> Flow {
        Flow::Stop
    }

    fn piece(&mut self, _bytes: &[u8]) -> Flow {
        Flow::Stop
    }
}

impl Conversation for Talk {
    fn step(&mut self) -> Step {
        self.steps.pop_front().unwrap_or(Step::Done)
    }

    fn end(&mut self) {}

    fn failed(&mut self, _failure: Failure) {}
}

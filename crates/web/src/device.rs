// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The device's side of the page's reads: every contract type of
//! `backend/<area>.rs` built from the agenda in memory, as pure
//! functions of a [`Read`]. The firmware runs them on the `app` thread, where the agenda lives,
//! and hands the owned result to the worker that asked; the host tests run them over an agenda
//! made with the journal's own `apply`, so what they check is what the device builds.
//!
//! All text is the user's or the model's own; nothing here logs it.

use nota_core::agenda::model::{Agenda, ProjectId, TagId};
use nota_core::connect::Remind;
use nota_core::date::{local_date, CivilDate};
use nota_core::normalise;
use nota_core::organise::queue::OrgQueue;
use nota_core::recording::RecordingId;
use nota_core::time::UnixSecs;
use nota_core::tz::TzRule;

pub mod api;
pub mod export;
pub mod memos;
pub mod projects;
pub mod questions;
pub mod stats;
pub mod tasks;

#[cfg(test)]
mod days_tests;
#[cfg(test)]
pub(crate) mod tests;

/// What a read of the page needs of the application.
#[derive(Clone, Copy)]
pub struct Read<'a> {
    pub agenda: &'a Agenda,
    pub org: &'a OrgQueue,
    /// The zone rule of the device, in which the page's days are read.
    pub rule: &'a TzRule,
    /// The UTC time, `None` while the clock is not set.
    pub now: Option<UnixSecs>,
    /// The recordings that are answers to questions, in recording order: not memos.
    pub answers: &'a [RecordingId],
    /// Whose reminders from the other side ring: the next reminder the page names counts the ones
    /// that do.
    pub remind: Remind,
}

impl Read<'_> {
    /// Today in the device's zone; `None` without a clock.
    pub fn today(&self) -> Option<CivilDate> {
        self.now.and_then(|now| local_date(now, self.rule))
    }

    pub fn is_answer(&self, id: RecordingId) -> bool {
        self.answers.binary_search(&id).is_ok()
    }

    pub(crate) fn project_title(&self, id: ProjectId) -> String {
        self.agenda
            .project(id)
            .map(|p| self.agenda.text(p.title).to_string())
            .unwrap_or_default()
    }

    pub(crate) fn tag_title(&self, id: TagId) -> String {
        self.agenda
            .tag(id)
            .map(|t| self.agenda.text(t.name).to_string())
            .unwrap_or_default()
    }
}

/// Whether `name` is the project or tag title `title` by `normalise::key`.
pub(crate) fn same_name(name: &str, title: &str) -> bool {
    normalise::key(name) == normalise::key(title)
}

/// A time as the page shows it: `None` where the clock was not set when it was stored.
pub(crate) fn stamp(at: UnixSecs) -> Option<UnixSecs> {
    (at.get() > 0).then_some(at)
}

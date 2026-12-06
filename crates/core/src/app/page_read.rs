// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the page reads of the application the zone, the answer recordings, the count *organise all* would queue and whether
//! organising can run. The executor hands these to the page's workers through a read it runs on
//! this thread (`WebEvent::Read`); the application does not look at the page's reads itself.
//!
//! The reads are `App::{tz_rule, zone_name, answer_recordings, organising_possible,
//! organise_waiting}`.

use super::App;
use crate::organise::queue::{OrgKind, OrgState};
use crate::recording::RecordingId;
use crate::tz::TzRule;

impl App {
    /// The rule of the device's zone, in which the page's days are read.
    pub fn tz_rule(&self) -> &TzRule {
        &self.tz
    }

    /// The device's zone name, the zone a form's dates are meant in.
    pub fn zone_name(&self) -> &str {
        self.zone_name
    }

    /// The recordings that are answers to questions, in recording order: they are not memos and
    /// are not listed, whether or not the agenda is in memory.
    pub fn answer_recordings(&self) -> Vec<RecordingId> {
        let mut hidden = self.hidden_answers();
        hidden.sort_unstable();
        hidden.dedup();
        hidden
    }

    /// `ORGANISE` and `TRANSCRIBE` are on and a key is saved: a memo can be queued now.
    pub fn organising_possible(&self) -> bool {
        self.organise_allowed()
    }

    /// The memos *organise all* would queue: not organised, on the card, with a transcript, not
    /// the answer to a question; the number the confirmation names.
    pub fn organise_waiting(&self) -> u32 {
        let waiting = self
            .agenda_books
            .entries
            .iter()
            .filter(|entry| {
                entry.has_transcript
                    && self.list.contains(entry.id)
                    && self.org.kind(entry.id) == OrgKind::Memo
                    && self.org.state(entry.id) == OrgState::NotOrganised
            })
            .count();
        u32::try_from(waiting).unwrap_or(u32::MAX)
    }
}

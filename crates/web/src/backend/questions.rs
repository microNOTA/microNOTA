// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The waiting questions as the page sees them: the question with its memo, its pending change, its
//! candidates and the recording of its answer.
//!
//! Everything here is owned text and plain ids: the device builds it from the agenda in memory
//! and hands it over the `K_WEB_REPLY` bridge. The question's text is the model's and the titles
//! are the user's; the page shows them escaped and `Debug` of these types prints
//! ids and counts, never the words.
//!
//! Types: `WaitingQuestion`, `PendingChange`, `Candidate`, `AnswerRecording`; the questions heading
//! of `WebBackend`: `questions`, `question`, `drop_question`, `yes_question`, `pick_question`.

use std::fmt;

use nota_core::agenda::model::{ChangeKind, DayWord, ItemRef, QuestionId};
use nota_core::date::{CivilDate, Clock};
use nota_core::recording::RecordingId;
use nota_core::time::UnixSecs;

/// What the question would do once it is settled.
#[derive(Clone, PartialEq, Eq)]
pub enum PendingChange {
    /// A change with several possible items: done, open again or a new day and time. `phrase` is
    /// the speaker's words for the item.
    Change {
        kind: ChangeKind,
        new_date: Option<CivilDate>,
        new_clock: Option<Clock>,
        phrase: String,
    },
    /// A repeating task not yet made.
    Series { title: String },
    /// A reminder the item still lacks.
    Reminder { title: String },
    /// Which of two days a word of the small hours meant: its candidates were
    /// placed on `began`, `other` is the day after.
    Day {
        word: DayWord,
        began: CivilDate,
        other: CivilDate,
    },
}

impl fmt::Debug for PendingChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PendingChange::Change { .. } => "PendingChange::Change",
            PendingChange::Series { .. } => "PendingChange::Series",
            PendingChange::Reminder { .. } => "PendingChange::Reminder",
            PendingChange::Day { .. } => "PendingChange::Day",
        })
    }
}

/// An item the question offers; the page links it to its own page.
#[derive(Clone, PartialEq, Eq)]
pub struct Candidate {
    pub item: ItemRef,
    pub title: String,
    /// The local day and time of day the item has, as the speaker would know it.
    pub date: Option<CivilDate>,
    pub clock: Option<Clock>,
}

impl fmt::Debug for Candidate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Candidate").field(&self.item).finish()
    }
}

/// The recording of the user's answer: deleted with the question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnswerRecording {
    pub id: RecordingId,
    pub length_secs: u64,
}

/// One waiting question.
#[derive(Clone, PartialEq, Eq)]
pub struct WaitingQuestion {
    pub id: QuestionId,
    pub memo: RecordingId,
    /// The memo's generated title; empty shows `Memo 048`.
    pub memo_title: String,
    /// Empty where the model gave none: the page words it.
    pub text: String,
    pub pending: PendingChange,
    pub candidates: Vec<Candidate>,
    /// When it was raised; `None` where the clock was not set.
    pub asked: Option<UnixSecs>,
    pub answer: Option<AnswerRecording>,
    /// `YES` is offered: a change with exactly one candidate.
    pub yes_offered: bool,
}

impl fmt::Debug for WaitingQuestion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WaitingQuestion")
            .field("id", &self.id)
            .field("memo", &self.memo)
            .field("pending", &self.pending)
            .field("candidates", &self.candidates.len())
            .field("answer", &self.answer.is_some())
            .field("yes_offered", &self.yes_offered)
            .finish_non_exhaustive()
    }
}

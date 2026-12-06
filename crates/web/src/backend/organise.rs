// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The organising as the page sees it: a memo's result with the changes it applied, the organise
//! state of a list row, the filter of the list and the organise numbers of the status.
//!
//! Everything here is owned text and plain ids: the device builds it from the agenda in memory
//! and hands it over the `K_WEB_REPLY` bridge, so no type holds a reference into the arena. All
//! text is the model's or the user's own words; the page shows it escaped and
//! `Debug` of the result types prints counts, never the words.
//!
//! Types: `MemoResult`, `ChangeLine`, `OrgStatus`, `MemoFilter`, `RowOrg`. The page's organising
//! routes are `routes/agenda/organise.rs`; the detail's blocks `pages/organise.rs`.

use std::fmt;

use nota_core::agenda::model::{ChangeId, ChangeKind, EventId, QuestionId, TaskId};
use nota_core::date::{CivilDate, Clock};
use nota_core::normalise;
pub use nota_core::organise::answer::{OrgFailure, OrgFailureClass};
use nota_core::organise::queue::{OrgState, PerState};
use nota_core::time::UnixSecs;
use nota_core::transcribe::answer::Class;

/// The list narrowed by a tag and by a project. The names are the ones typed or
/// linked; the device matches them by `normalise::key`, so spelling, case and accents do not
/// make a name another one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoFilter {
    pub tag: Option<String>,
    pub project: Option<String>,
    /// The device API's `q`: a text found in a memo's generated title, a line of
    /// its summary or one of its tags, matched by `normalise::key`. The page never sets it.
    pub text: Option<String>,
}

impl MemoFilter {
    pub fn is_empty(&self) -> bool {
        self.tag.is_none() && self.project.is_none() && self.text.is_none()
    }

    /// Whether `text` (if the filter has one) is found in one of `fields`.
    pub fn has_text<'a>(&self, fields: impl IntoIterator<Item = &'a str>) -> bool {
        let Some(wanted) = self.text.as_deref() else {
            return true;
        };
        let wanted = normalise::key(wanted);
        fields
            .into_iter()
            .any(|field| normalise::key(field).contains(&wanted))
    }
}

/// What one list row shows beside the date: the generated title, and where the organising stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowOrg {
    /// The generated title; `None` shows `Memo 048`.
    pub title: Option<String>,
    pub state: OrgState,
}

impl RowOrg {
    pub fn not_organised() -> RowOrg {
        RowOrg {
            title: None,
            state: OrgState::NotOrganised,
        }
    }
}

/// A memo's organising: its state and, for an *organised* memo, the result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoOrg {
    pub state: OrgState,
    /// Present exactly when the state is *organised* and the result could be read.
    pub result: Option<MemoResult>,
    /// Why a *queued* memo will be tried again: the class of its last failed try, none for a memo
    /// not tried yet or one the network failed.
    pub retry: Option<Class>,
}

impl MemoOrg {
    pub fn not_organised() -> MemoOrg {
        MemoOrg {
            state: OrgState::NotOrganised,
            result: None,
            retry: None,
        }
    }
}

/// A task or an event the memo made; the page links it to its section.
#[derive(Clone, PartialEq, Eq)]
pub struct Linked<Id> {
    pub id: Id,
    pub title: String,
}

impl<Id: fmt::Debug> fmt::Debug for Linked<Id> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Linked").field(&self.id).finish()
    }
}

/// A value a change set or replaced, in the form the page words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeValue {
    Done(bool),
    /// A local date with its time of day, as the speaker meant them.
    Date {
        date: CivilDate,
        clock: Option<Clock>,
    },
    NoDate,
    /// An item a delete took out: the line has nothing to show but the word.
    Gone,
}

/// A change the memo applied: what, to which item, from what to what, and whether it was undone.
#[derive(Clone, PartialEq, Eq)]
pub struct ChangeLine {
    pub id: ChangeId,
    pub kind: ChangeKind,
    /// The item's title when it was changed.
    pub title: String,
    /// The speaker's words for the item.
    pub phrase: String,
    pub before: ChangeValue,
    pub after: ChangeValue,
    pub at: UnixSecs,
    pub undone: bool,
    /// The further items the change took in: the line says `(+n)`.
    pub more: u32,
}

impl fmt::Debug for ChangeLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChangeLine")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("undone", &self.undone)
            .finish_non_exhaustive()
    }
}

/// A question the memo raised and that waits; the page links it to its own page.
#[derive(Clone, PartialEq, Eq)]
pub struct QuestionLine {
    pub id: QuestionId,
    /// Empty where the model gave none: the page words it.
    pub text: String,
    /// The small hours' question: the two days (`began`, `other`) the page offers as buttons.
    pub day: Option<(CivilDate, CivilDate)>,
}

impl fmt::Debug for QuestionLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("QuestionLine").field(&self.id).finish()
    }
}

/// A memo's result as the detail shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct MemoResult {
    pub title: String,
    pub summary: Vec<String>,
    pub tags: Vec<String>,
    pub people: Vec<String>,
    pub projects: Vec<String>,
    pub tasks: Vec<Linked<TaskId>>,
    pub events: Vec<Linked<EventId>>,
    pub changes: Vec<ChangeLine>,
    pub questions: Vec<QuestionLine>,
    /// What was cut, dropped or not found, one line each.
    pub notes: Vec<String>,
    /// The model id; empty where it is not known.
    pub model: String,
    /// `None` when the clock was not set at the commit.
    pub at: Option<UnixSecs>,
}

impl MemoResult {
    /// A result with a title and nothing else.
    pub fn titled(title: &str) -> MemoResult {
        MemoResult {
            title: title.to_string(),
            summary: Vec::new(),
            tags: Vec::new(),
            people: Vec::new(),
            projects: Vec::new(),
            tasks: Vec::new(),
            events: Vec::new(),
            changes: Vec::new(),
            questions: Vec::new(),
            notes: Vec::new(),
            model: String::new(),
            at: None,
        }
    }
}

impl fmt::Debug for MemoResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoResult")
            .field("summary", &self.summary.len())
            .field("tasks", &self.tasks.len())
            .field("events", &self.events.len())
            .field("changes", &self.changes.len())
            .field("questions", &self.questions.len())
            .finish_non_exhaustive()
    }
}

/// The newest organising that was committed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrgDone {
    pub at: Option<UnixSecs>,
    pub model: String,
}

/// The next reminder, or why there is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextReminder {
    /// No reminder is waiting.
    None,
    At(UnixSecs),
    /// Reminders are waiting but no alarm can be set while the clock is not set.
    NoClock,
}

/// The organising for the settings group, the list's offer and the status. It holds states, counts
/// and the model id, never a transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrgStatus {
    /// `ORGANISE`; organising also needs `TRANSCRIBE` and a key.
    pub on: bool,
    /// The memos *organise all* would queue: not organised, with a transcript, no answer
    /// recording of a question.
    pub not_organised: u32,
    pub counts: PerState,
    pub last_done: Option<OrgDone>,
    pub last_failure: Option<OrgFailure>,
    /// Questions waiting for an answer.
    pub questions: u32,
    pub reminder: NextReminder,
}

impl OrgStatus {
    /// A device without organising: off, nothing known.
    pub fn off() -> OrgStatus {
        OrgStatus {
            on: false,
            not_organised: 0,
            counts: PerState::default(),
            last_done: None,
            last_failure: None,
            questions: 0,
            reminder: NextReminder::None,
        }
    }
}

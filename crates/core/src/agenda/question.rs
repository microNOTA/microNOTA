// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Questions: the caps, a drop, `YES`, expiry and a candidate that is gone.
//!
//! The [`Question`] record is `agenda::model`'s: its text, memo, pending change or series,
//! candidates, answer recording and the moment it is about. These are the rules over it. Every
//! function that ends a question writes one line on its memo's record (the same line the journal's
//! `question.drop` carries, [`note`]) and hands back the answer recording, if any, for the caller
//! to delete from the card: the core does no I/O. A question is never kept because its
//! note did not fit; [`Dropped::noted`] says whether the line was written.
//!
//! Asking questions the model raised in a round is the organiser's (it checks the caps with
//! [`room`] before it builds a commit); [`ask`] is the same rule for one question made on its own.
//!
//! `yes(.., zone, now)` takes the caller's zone (a question holds none) and acts only on a
//! `Pending::Change` with exactly one candidate; a change that no longer applies closes the
//! question with a note. `expired`/`expire(now)` is strictly `moment < now`: with no clock nothing
//! expires. Like `change::apply` these functions mutate the agenda directly; the journal record for
//! a `yes` is `question.yes` with the `ChangeRow` of its `ChangeRecord`.

use std::fmt;

use super::change::{apply, Change, Refused};
use super::model::{
    Agenda, ChangeId, ChangeRecord, Error, ItemRef, Pending, Question, QuestionId, Sym,
};
use crate::params::{P_QST_MAX, P_QST_PER_MEMO};
use crate::recording::RecordingId;
use crate::time::UnixSecs;

/// Longest subject a note quotes, as in the notes of `organise::answer::check`.
const SUBJECT_MAX: usize = 40;

/// Which cap a question ran into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cap {
    /// `P_QST_PER_MEMO` questions of this memo are waiting.
    PerMemo,
    /// `P_QST_MAX` questions are waiting in all.
    Waiting,
}

/// Why a question ended or was not asked: the line the memo's result shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The user dropped it.
    Dropped,
    /// The moment it was about has passed.
    Expired,
    /// Its item or all its candidates were deleted.
    ItemDeleted,
    /// `YES` found the item already as the change would leave it.
    AlreadyAsked,
    /// `YES` found a change that cannot be placed or does not fit the item.
    CannotApply,
    /// Never asked: a cap is reached.
    TooMany(Cap),
}

/// A question that ended. The caller deletes `answer`'s recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dropped {
    pub id: QuestionId,
    pub memo: RecordingId,
    pub answer: Option<RecordingId>,
    /// The line is on the memo's record. `false` where the memo has none (yet) or it did not fit.
    pub noted: bool,
}

/// A question to raise on its own. Texts inside `pending` are in the agenda's arena already.
#[derive(Debug, Clone, Copy)]
pub struct Ask<'a> {
    pub memo: RecordingId,
    /// In the memo's language.
    pub text: &'a str,
    pub pending: Pending,
    pub candidates: &'a [ItemRef],
    /// The moment the question is about, if any.
    pub moment: Option<UnixSecs>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskError {
    /// Not asked; `noted` tells whether the memo's record says so.
    Cap {
        cap: Cap,
        noted: bool,
    },
    Agenda(Error),
}

impl From<Error> for AskError {
    fn from(error: Error) -> AskError {
        AskError::Agenda(error)
    }
}

impl fmt::Display for AskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AskError::Cap { .. } => f.write_str("too many questions"),
            AskError::Agenda(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for AskError {}

/// What `YES` made of a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Yes {
    pub dropped: Dropped,
    /// The change as recorded, or why the question closed without one (its note says so).
    pub result: Result<ChangeRecord, Why>,
}

/// Nothing was changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YesError {
    Missing,
    /// `YES` is for a change question with exactly one candidate.
    NotOffered,
    Agenda(Error),
}

impl fmt::Display for YesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            YesError::Missing => f.write_str("no such question"),
            YesError::NotOffered => f.write_str("YES is not offered for this question"),
            YesError::Agenda(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for YesError {}

// --- the caps -------------------------------------------------------------------------------

/// Questions waiting in all.
pub fn waiting(agenda: &Agenda) -> usize {
    agenda.questions().len()
}

/// Questions of `memo` that are waiting.
pub fn waiting_for(agenda: &Agenda, memo: RecordingId) -> usize {
    agenda.questions().filter(|q| q.memo == memo).count()
}

/// How many more questions `memo` may raise: what `P_QST_PER_MEMO` and `P_QST_MAX` both leave.
/// An answer's follow-up takes the place of the question it answers, so it always fits (the
/// answered question goes in the same record).
pub fn room(agenda: &Agenda, memo: RecordingId) -> usize {
    P_QST_PER_MEMO
        .saturating_sub(waiting_for(agenda, memo))
        .min(P_QST_MAX.saturating_sub(waiting(agenda)))
}

fn cap_reached(agenda: &Agenda, memo: RecordingId) -> Option<Cap> {
    if waiting_for(agenda, memo) >= P_QST_PER_MEMO {
        Some(Cap::PerMemo)
    } else if waiting(agenda) >= P_QST_MAX {
        Some(Cap::Waiting)
    } else {
        None
    }
}

/// Raises a question, unless a cap is reached: then nothing is asked and the memo's record says so
/// `now` is `None` where the clock is not set.
pub fn ask(
    agenda: &mut Agenda,
    new: &Ask<'_>,
    now: Option<UnixSecs>,
) -> Result<QuestionId, AskError> {
    if let Some(cap) = cap_reached(agenda, new.memo) {
        let line = line(agenda, &new.pending, Why::TooMany(cap));
        let noted = add_note(agenda, new.memo, None, Some(&line)).unwrap_or(false);
        return Err(AskError::Cap { cap, noted });
    }
    let text = agenda.add_text(new.text)?;
    let candidates = agenda.add_items(new.candidates)?;
    let asked = now.unwrap_or(UnixSecs::new(0));
    let id = agenda.add_question(|id| Question {
        id,
        memo: new.memo,
        text,
        pending: new.pending,
        candidates,
        answer: None,
        asked,
        moment: new.moment,
    })?;
    Ok(id)
}

// --- ending a question ----------------------------------------------------------------------

/// The line a question's end leaves on its memo's record, also what `question.drop` carries in the
/// journal. English, short, quoting at most [`SUBJECT_MAX`] characters of the speaker's words.
pub fn note(agenda: &Agenda, question: &Question, why: Why) -> String {
    line(agenda, &question.pending, why)
}

fn line(agenda: &Agenda, pending: &Pending, why: Why) -> String {
    let head = match why {
        Why::Dropped => "Question dropped",
        Why::Expired => "Question expired",
        Why::ItemDeleted => "Question dropped, item deleted",
        Why::AlreadyAsked => "Question closed, nothing to change",
        Why::CannotApply => "Question closed, change not applied",
        Why::TooMany(Cap::PerMemo) => "Question not asked, too many for this memo",
        Why::TooMany(Cap::Waiting) => "Question not asked, too many waiting",
    };
    let subject = subject(agenda, pending);
    if subject.is_empty() {
        head.to_owned()
    } else {
        format!("{head}: \"{subject}\"")
    }
}

/// The speaker's words the question is about, on one line.
fn subject(agenda: &Agenda, pending: &Pending) -> String {
    let words = match pending {
        Pending::Change { phrase, .. } | Pending::Reminder { phrase, .. } => agenda.text(*phrase),
        Pending::Series { task, .. } => agenda.text(task.title),
        Pending::Day { .. } => "",
    };
    let flat: String = words
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(SUBJECT_MAX)
        .collect();
    flat.trim().to_owned()
}

/// What a memo's record becomes: a new notes list and a new list of changes, built before
/// anything is stored so a failure leaves the record as it was.
fn add_note(
    agenda: &mut Agenda,
    memo: RecordingId,
    change: Option<ChangeId>,
    line: Option<&str>,
) -> Result<bool, Error> {
    let Some(record) = agenda.memo(memo).copied() else {
        return Ok(false);
    };
    let mut notes: Vec<String> = agenda.texts(record.notes).map(str::to_owned).collect();
    notes.extend(line.map(str::to_owned));
    let refs: Vec<&str> = notes.iter().map(String::as_str).collect();
    let notes = agenda.add_texts(&refs)?;
    let mut changes: Vec<ChangeId> = agenda.ids(record.changes).collect();
    changes.extend(change);
    let changes = agenda.add_ids(&changes)?;
    if let Some(record) = agenda.memo_mut(memo) {
        (record.notes, record.changes) = (notes, changes);
    }
    Ok(true)
}

/// Ends `question` for `why`: its note, then the question and its pending change go. Never fails
/// for a note that does not fit.
fn end(agenda: &mut Agenda, question: &Question, why: Why) -> Dropped {
    let line = note(agenda, question, why);
    let noted = add_note(agenda, question.memo, None, Some(&line)).unwrap_or(false);
    agenda.remove_question(question.id);
    Dropped {
        id: question.id,
        memo: question.memo,
        answer: question.answer,
        noted,
    }
}

/// The user drops a question (the dialog's answer): its pending change is
/// discarded, never applied, and the memo's record notes it. `None` when there is no such question.
pub fn drop_question(agenda: &mut Agenda, id: QuestionId, why: Why) -> Option<Dropped> {
    let question = *agenda.question(id)?;
    Some(end(agenda, &question, why))
}

/// `YES` is offered for a change question with exactly one candidate.
pub fn yes_offered(agenda: &Agenda, id: QuestionId) -> bool {
    agenda.question(id).is_some_and(|q| offered(agenda, q))
}

fn offered(agenda: &Agenda, question: &Question) -> bool {
    matches!(question.pending, Pending::Change { .. })
        && agenda.items(question.candidates).len() == 1
}

/// `YES`: applies the pending change to the single candidate without an answer recording
/// against the item as it is now. `zone` is the zone the new moment is
/// meant in (a question holds none); `now` is `None` where the clock is not set.
///
/// A change that no longer applies (the item is gone, already as asked, cannot be placed) closes
/// the question with a note and changes nothing else: `Yes::result` says why. Only a full agenda
/// leaves everything as it was.
pub fn yes(
    agenda: &mut Agenda,
    id: QuestionId,
    zone: Sym,
    now: Option<UnixSecs>,
) -> Result<Yes, YesError> {
    let question = *agenda.question(id).ok_or(YesError::Missing)?;
    let (
        Pending::Change {
            kind,
            phrase,
            new_date,
            new_clock,
            ..
        },
        [item],
    ) = (question.pending, agenda.items(question.candidates))
    else {
        return Err(YesError::NotOffered);
    };
    let change = Change {
        kind,
        item: *item,
        memo: question.memo,
        phrase,
        new_date,
        new_clock,
        zone,
    };
    match apply(agenda, &change, now) {
        Ok(record) => {
            let noted =
                add_note(agenda, question.memo, Some(record.id), None).map_err(YesError::Agenda)?;
            agenda.remove_question(id);
            let dropped = Dropped {
                id,
                memo: question.memo,
                answer: question.answer,
                noted,
            };
            Ok(Yes {
                dropped,
                result: Ok(record),
            })
        }
        Err(Refused::Agenda(error)) => Err(YesError::Agenda(error)),
        Err(refused) => {
            let why = match refused {
                Refused::NotFound => Why::ItemDeleted,
                Refused::NoChange => Why::AlreadyAsked,
                _ => Why::CannotApply,
            };
            Ok(Yes {
                dropped: end(agenda, &question, why),
                result: Err(why),
            })
        }
    }
}

// --- expiry and deleted candidates ----------------------------------------------------------

/// The questions about a moment that has passed. Strictly passed: a question about
/// this very second still waits. Nothing is judged while the clock is not set.
pub fn expired(agenda: &Agenda, now: Option<UnixSecs>) -> Vec<QuestionId> {
    let Some(now) = now else {
        return Vec::new();
    };
    agenda
        .questions()
        .filter(|q| q.moment.is_some_and(|moment| moment < now))
        .map(|q| q.id)
        .collect()
}

/// Drops [`expired`] questions, each with a note on its memo; nothing else expires (there is no
/// time limit on a question).
pub fn expire(agenda: &mut Agenda, now: Option<UnixSecs>) -> Vec<Dropped> {
    expired(agenda, now)
        .into_iter()
        .filter_map(|id| drop_question(agenda, id, Why::Expired))
        .collect()
}

/// `item` was deleted: it leaves every question's candidates; a question left with
/// none, and a reminder question about it, is dropped with a note. A question left with one
/// candidate offers `YES`.
pub fn item_deleted(agenda: &mut Agenda, item: ItemRef) -> Vec<Dropped> {
    let all: Vec<Question> = agenda.questions().copied().collect();
    let mut dropped = Vec::new();
    for question in all {
        let about_it = matches!(question.pending, Pending::Reminder { item: i, .. } if i == item);
        let listed = agenda.items(question.candidates);
        let kept: Vec<ItemRef> = listed.iter().copied().filter(|c| *c != item).collect();
        let had = kept.len() != listed.len();
        if about_it || (had && kept.is_empty()) {
            dropped.push(end(agenda, &question, Why::ItemDeleted));
        } else if had {
            // A full pool leaves the stale candidate: `yes` meets it as `NotFound` and closes.
            if let Ok(list) = agenda.add_items(&kept) {
                if let Some(q) = agenda.question_mut(question.id) {
                    q.candidates = list;
                }
            }
        }
    }
    dropped
}

#[cfg(test)]
mod tests;

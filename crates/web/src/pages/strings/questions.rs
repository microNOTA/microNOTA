// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the questions page: the list,
//! the question with its memo, pending change, candidates and answer recording, the drop
//! confirmation and the messages after a redirect. Part of [`super`] (re-exported there): the
//! literal test of `pages/mod.rs` reads the files of `pages/` and leaves this directory to the
//! string table.
//!
//! The `qst_*` helpers and `QST_*` texts.

use nota_core::agenda::model::{ChangeKind, DayWord, ItemRef};
use nota_core::date::{CivilDate, Clock};

use super::{date_word, SEP, VALUE_NO_DATE};
use crate::backend::{Candidate, PendingChange};

/// The rail's seventh section: `clarify`.
pub const NAV_QUESTIONS: &str = "clarify";

/// The list.
pub const QST_ORDER: &str = "oldest first";
pub const QST_NONE: &str = "No question is waiting.";
pub const QST_OPEN_LABEL: &str = "Open the question: ";
pub const QST_EYEBROW: &str = "QUESTION";

/// The small hours' question: the word that was used and the "or" between the days.
pub const QST_WORD_TOMORROW: &str = "Tomorrow";
pub const QST_WORD_DAY_AFTER: &str = "The day after tomorrow";
pub const QST_OR: &str = "or";

/// The blocks of one question.
pub const QST_BLOCK_MEMO: &str = "MEMO";
pub const QST_BLOCK_PENDING: &str = "PENDING CHANGE";
pub const QST_BLOCK_CANDIDATES: &str = "CANDIDATES";
pub const QST_BLOCK_ANSWER: &str = "ANSWER";
pub const QST_WORDS: &str = "Your words: ";
pub const QST_NO_CANDIDATES: &str = "The question offers no item to choose from.";
pub const QST_NO_ANSWER: &str =
    "No answer has been recorded. Answer on the device, or drop the question.";
pub const QST_ANSWER_LABEL: &str = "Play the answer to: ";
pub const QST_ANSWER_WAITING: &str = "The answer has no transcript yet.";
pub const QST_ANSWER_KEPT: &str = "Dropping the question deletes this recording.";
pub const QST_TASK: &str = "task";
pub const QST_EVENT: &str = "event";
pub const QST_YES: &str = "Yes";
pub const QST_YES_NOTE: &str = "Yes applies the change to the one item named above.";
pub const QST_DROP: &str = "Drop";
pub const QST_ANSWERED_MARK: &str = "ANSWERED";
pub const QST_PICK_NOTE: &str = "Pick the day you meant. The items move to it.";
pub const QST_PICK_LABEL: &str = "The day I meant: ";

/// The drop confirmation.
pub const QST_DROP_TITLE: &str = "Drop question";
pub const QST_DROP_QUESTION: &str =
    "Drop this question? Its pending change is discarded and nothing is applied. An answer recording of it is deleted. This cannot be undone.";
pub const QST_NOT_FOUND: &str = "This question is not waiting any more.";

/// The messages after a redirect.
pub const MSG_QST_DROPPED: &str = "question-dropped";
pub const MSG_QST_YES: &str = "question-yes";
pub const MSG_QST_PICKED: &str = "question-picked";
pub const MSG_QST_GONE: &str = "question-gone";
pub const MSG_QST_NOT_TAKEN: &str = "question-not-taken";
pub const NOTICE_QST_DROPPED: &str = "The question was dropped.";
pub const NOTICE_QST_YES: &str = "The change was applied and the question closed.";
pub const NOTICE_QST_PICKED: &str = "The day was noted and the question closed.";
pub const NOTICE_QST_GONE: &str = "That question is not waiting any more.";
pub const NOTICE_QST_NOT_TAKEN: &str =
    "The device could not take that. Nothing changed; try again.";

/// The button of one of the two days: `Wed 04 Nov`.
pub fn qst_pick_day(day: CivilDate) -> String {
    date_word(day, None)
}

/// `3 waiting`.
pub fn qst_waiting(count: usize) -> String {
    format!("{count} waiting")
}

/// `2 candidates`, `1 candidate`.
pub fn qst_candidates_count(count: usize) -> String {
    if count == 1 {
        "1 candidate".to_string()
    } else {
        format!("{count} candidates")
    }
}

/// `Asked Wed 21 Oct 14:03`.
pub fn qst_asked(when: &str) -> String {
    format!("Asked {when}")
}

/// `Memo: Dentist call`.
pub fn qst_memo(title: &str) -> String {
    format!("Memo: {title}")
}

/// What the change would do once the question is settled.
pub fn qst_pending(pending: &PendingChange) -> String {
    match pending {
        PendingChange::Change {
            kind,
            new_date,
            new_clock,
            ..
        } => match kind {
            ChangeKind::Done => "Mark it done".to_string(),
            ChangeKind::Reopen => "Mark it open again".to_string(),
            ChangeKind::RescheduleTask => {
                format!("Move the task to {}", moment(*new_date, *new_clock))
            }
            ChangeKind::RescheduleEvent => {
                format!("Move the event to {}", moment(*new_date, *new_clock))
            }
            ChangeKind::Delete => "Delete it".to_string(),
        },
        PendingChange::Series { title } => format!("Make the repeating task: {title}"),
        PendingChange::Reminder { title } => format!("Add a reminder to: {title}"),
        PendingChange::Day { word, began, other } => {
            let word = match word {
                DayWord::Tomorrow => QST_WORD_TOMORROW,
                DayWord::DayAfter => QST_WORD_DAY_AFTER,
            };
            let (began, other) = (date_word(*began, None), date_word(*other, None));
            format!("\"{word}\": {began} {QST_OR} {other}?")
        }
    }
}

fn moment(date: Option<CivilDate>, clock: Option<Clock>) -> String {
    date.map_or_else(|| VALUE_NO_DATE.to_string(), |date| date_word(date, clock))
}

/// The kind word of a candidate.
pub const fn qst_kind(item: ItemRef) -> &'static str {
    match item {
        ItemRef::Task(_) => QST_TASK,
        ItemRef::Event(_) => QST_EVENT,
    }
}

/// `Call the dentist · Thu 22 Oct 14:30`; the day is left out where the item has none.
pub fn qst_candidate(candidate: &Candidate) -> String {
    match candidate.date {
        Some(date) => format!(
            "{}{SEP}{}",
            candidate.title,
            date_word(date, candidate.clock)
        ),
        None => candidate.title.clone(),
    }
}

/// `Call the dentist, Buy milk`: the candidates in one line for the list.
pub fn qst_candidate_titles(candidates: &[Candidate]) -> String {
    candidates
        .iter()
        .map(|candidate| candidate.title.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// A transcript's paragraphs: the text is split at its blank lines.
pub fn qst_paragraphs(text: &str) -> impl Iterator<Item = &str> {
    text.split("\n\n")
}

/// The link of an item's own page.
pub fn qst_item_link(item: ItemRef) -> String {
    match item {
        ItemRef::Task(id) => format!("/t/{}", id.get()),
        ItemRef::Event(id) => format!("/e/{}", id.get()),
    }
}

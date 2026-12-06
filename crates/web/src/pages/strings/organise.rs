// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the organising on the page: the memo detail's result blocks, the list's marks and
//! filter, the organise confirmations, the settings row and the status rows. Part of [`super`]
//! (re-exported there): the literal test of `pages/mod.rs` reads the files of `pages/` and leaves
//! this directory to the string table.

use nota_core::agenda::model::ChangeKind;
use nota_core::date::{CivilDate, Clock};
use nota_core::format::{fmt_counted, fmt_weekday_day};
use nota_core::organise::answer::OrgReason;
use nota_core::organise::queue::PerState;
use nota_core::organise::resolve::DEVICE_QUESTION;
use nota_core::params::P_SET_ASIDE;
use nota_core::time::LocalTime;

use super::{
    class_words, FAILURE_SERVICE, FAILURE_TRANSIENT, SEP, SET_ASIDE, SET_ASIDE_AFTER,
    SET_ASIDE_HINT, WORD_SET_ASIDE,
};
use crate::backend::{ChangeValue, MemoFilter, OrgFailureClass};
use crate::http::percent_encode;

/// The detail's blocks.
pub const BLOCK_ORGANISING: &str = "ORGANISING";
pub const BLOCK_CHANGES: &str = "CHANGES";
pub const BLOCK_QUESTIONS: &str = "QUESTIONS";
pub const BLOCK_NOTES: &str = "NOTES";
pub const WORD_PEOPLE: &str = "PEOPLE";
pub const WORD_PROJECTS: &str = "PROJECTS";
pub const NO_SUMMARY: &str = "The summary is empty.";
pub const NO_ITEMS: &str = "Nothing was made from this memo.";
/// The memo's `.ORG` file is a record of the moment of organising; the lists above are live.
pub const ORG_RECORD_NOTE: &str = "The items above are as they are now. The .ORG file on the card keeps the memo as it was when it was organised and is not updated.";
pub const RESULT_UNREADABLE: &str = "The result could not be read.";
pub const ORGANISED: &str = "Organised";
pub const ORG_NOT_ORGANISED: &str = "Not organised.";
pub const ORG_QUEUED: &str = "Queued for organising.";
pub const ORG_WORKING: &str = "Being organised now.";
pub const ORG_FAILED: &str = "Failed: ";
/// The note of a memo whose result the agenda could not take: the transcript stays.
pub const ORG_AGENDA_FULL: &str = "Agenda full. Nothing was created. Delete something you no longer need, then organise this memo again.";
pub const ORG_NEEDS_TRANSCRIPT: &str = "Organising needs the transcript first.";
pub const ORG_UNAVAILABLE: &str =
    "Organising runs while ORGANISE and TRANSCRIBE are on and a key is saved.";
/// The device's own question, stored without text: the sentence of the device screens.
pub const QUESTION_NO_TEXT: &str = DEVICE_QUESTION;
pub const FILTER_TAG: &str = "TAG";
pub const FILTER_PROJECT: &str = "PROJECT";
pub const FILTER_CLEAR: &str = "Show all memos";
pub const FILTER_EMPTY: &str = "No memo matches.";
pub const FILTER_BY_TAG: &str = "Memos with the tag ";
pub const FILTER_BY_PROJECT: &str = "Memos of the project ";

/// The undo of a change.
pub const UNDO: &str = "Undo";
pub const UNDONE: &str = "Undone";
pub const UNDO_TITLE: &str = "Changed since";
pub const UNDO_CHANGED_SINCE: &str = "The item was edited after this change. Undo it anyway?";
pub const UNDO_ANYWAY: &str = "Undo anyway";
pub const ARROW: &str = " → ";
pub const VALUE_DONE: &str = "done";
pub const VALUE_OPEN: &str = "open";
pub const VALUE_NO_DATE: &str = "no date";

/// The organise all confirmation and the settings row.
pub const ORG_ALL_TITLE: &str = "Organise all";
pub const ORG_ALL_COST: &str =
    "Each memo is sent to the language model, which can charge for it. Tasks, events and tags are made from what it answers.";
pub const ORG_ALL_STALE: &str =
    "The number of memos changed since you looked. Nothing was queued; check the number and confirm again.";
pub const ROW_ORGANISE: &str = "ORGANISE";
pub const ORG_NOTE: &str = "An organised memo gets a title, a summary, tasks, events and tags. A memo is organised while ORGANISE and TRANSCRIBE are on and a key is saved.";

/// The status rows.
pub const ORG_ORGANISE_TERM: &str = "Organise";
pub const ORG_MEMOS_TERM: &str = "Memos by organise state";
pub const ORG_LAST_DONE_TERM: &str = "Last organising";
pub const ORG_LAST_FAILURE_TERM: &str = "Last organise failure";
pub const ORG_QUESTIONS_TERM: &str = "Waiting questions";
pub const ORG_REMINDER_TERM: &str = "Next reminder";
pub const ORG_NEVER: &str = "Never";
pub const ORG_NONE: &str = "None";
pub const REMINDER_NONE: &str = "None waiting";
pub const REMINDER_NO_CLOCK: &str = "None can be set: the clock is not set";
pub const WORD_NOT_ORGANISED: &str = "not organised";
pub const WORD_ORG_QUEUED: &str = "queued";
pub const WORD_ORG_WORKING: &str = "working";
pub const WORD_ORGANISED: &str = "organised";
pub const WORD_ORG_FAILED: &str = "failed";
pub const FAILURE_ORG_MEMO: &str = "Memo refused";

/// The messages after a redirect.
pub const MSG_ORG_QUEUED: &str = "org-queued";
pub const MSG_ORG_QUEUED_N: &str = "org-queued-n";
pub const MSG_ORG_OFF: &str = "org-off";
pub const MSG_ORG_NOT_QUEUED: &str = "org-not-queued";
pub const MSG_ALREADY_ORGANISED: &str = "already-organised";
pub const MSG_UNDONE: &str = "undone";
pub const MSG_UNDO_GONE: &str = "undo-gone";
pub const NOTICE_ORG_QUEUED: &str = "The memo is queued for organising.";
pub const NOTICE_ORG_QUEUED_N: &str = "The memos are queued for organising.";
pub const NOTICE_ORG_OFF: &str = "ORGANISE is off. Turn it on in the settings first.";
pub const NOTICE_ORG_NOT_QUEUED: &str =
    "Nothing was queued. A memo needs its transcript, and the device may be busy; try again.";
pub const NOTICE_ALREADY_ORGANISED: &str = "That memo is organised already.";
pub const NOTICE_UNDONE: &str = "The change was undone.";
pub const NOTICE_UNDO_GONE: &str = "That change or its item is gone.";

/// `1 memo`, `3 memos`.
fn memos_counted(count: u32) -> String {
    if count == 1 {
        "1 memo".to_string()
    } else {
        format!("{count} memos")
    }
}

/// The list's offer: `Organise all not yet organised (3)`.
pub fn org_all_link(count: u32) -> String {
    format!("Organise all not yet organised ({count})")
}

/// The confirmation's question, which names the count: `Organise 3 memos not yet organised?`.
pub fn org_all_question(count: u32) -> String {
    format!("Organise {} not yet organised?", memos_counted(count))
}

pub fn org_all_button(count: u32) -> String {
    format!("Organise {}", memos_counted(count))
}

/// The detail's state line of a set-aside organising: why, and that it waits for
/// the user.
pub fn org_set_aside(reason: OrgReason) -> String {
    match reason {
        OrgReason::Transient(class) => format!(
            "{SET_ASIDE_AFTER}{P_SET_ASIDE} failed sessions: {}. {SET_ASIDE_HINT}",
            class_words(class)
        ),
        other => format!("{SET_ASIDE}: {other}. {SET_ASIDE_HINT}"),
    }
}

/// The detail's state line of a failed organising: `Failed: Refused`. A full agenda says so and
/// what to do.
pub fn org_failed(reason: OrgReason) -> String {
    match reason {
        OrgReason::AgendaFull => ORG_AGENDA_FULL.to_string(),
        _ => format!("{ORG_FAILED}{reason}"),
    }
}

/// `Organised Wed 21 Oct 14:03 · gpt-5-mini`; what is not known is left out.
pub fn organised_line(when: Option<&str>, model: &str) -> String {
    let mut line = ORGANISED.to_string();
    if let Some(when) = when {
        line.push(' ');
        line.push_str(when);
    }
    if !model.is_empty() {
        line.push_str(SEP);
        line.push_str(model);
    }
    line
}

/// What a change did, in a word.
pub const fn change_word(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Done => "Done",
        ChangeKind::Reopen => "Reopened",
        ChangeKind::RescheduleTask => "Rescheduled task",
        ChangeKind::RescheduleEvent => "Rescheduled event",
        ChangeKind::Delete => "Deleted",
    }
}

/// `Done: Buy milk`, `Deleted: Climbing (+1)` for a change that took in one more item.
pub fn change_title(kind: ChangeKind, title: &str, more: u32) -> String {
    let word = change_word(kind);
    if more == 0 {
        format!("{word}: {title}")
    } else {
        format!("{word}: {title} (+{more})")
    }
}

/// `Thu 22 Oct 14:30`, or `Thu 22 Oct` for a whole day.
pub fn date_word(date: CivilDate, clock: Option<Clock>) -> String {
    let (hour, minute) = clock.map_or((0, 0), |c| (c.hour(), c.minute()));
    let Some(local) = LocalTime::new(date.year(), date.month(), date.day(), hour, minute, 0) else {
        return VALUE_NO_DATE.to_string();
    };
    let day = fmt_weekday_day(&local);
    match clock {
        Some(clock) => format!("{day} {:02}:{:02}", clock.hour(), clock.minute()),
        None => day,
    }
}

fn value_word(value: ChangeValue) -> String {
    match value {
        ChangeValue::Done(true) => VALUE_DONE.to_string(),
        ChangeValue::Done(false) => VALUE_OPEN.to_string(),
        ChangeValue::Date { date, clock } => date_word(date, clock),
        ChangeValue::NoDate => VALUE_NO_DATE.to_string(),
        ChangeValue::Gone => String::new(),
    }
}

/// `open → done`, `Thu 22 Oct 14:30 → Fri 23 Oct`: what a change replaced; empty for a delete,
/// whose word says it all.
pub fn change_values(before: ChangeValue, after: ChangeValue) -> String {
    if before == ChangeValue::Gone || after == ChangeValue::Gone {
        return String::new();
    }
    format!("{}{ARROW}{}", value_word(before), value_word(after))
}

/// `0 not organised · 1 queued · 0 working · 5 organised · 0 failed`.
pub fn org_counts(not_organised: u32, counts: &PerState) -> String {
    [
        (not_organised, WORD_NOT_ORGANISED),
        (counts.queued, WORD_ORG_QUEUED),
        (counts.working, WORD_ORG_WORKING),
        (counts.organised, WORD_ORGANISED),
        (counts.failed, WORD_ORG_FAILED),
        (counts.set_aside, WORD_SET_ASIDE),
    ]
    .map(|(count, word)| format!("{count} {word}"))
    .join(SEP)
}

/// `Memo refused: Too long`, `Key or credit`, `Network or service (tried again later)`.
pub fn org_failure_word(class: OrgFailureClass) -> String {
    match class {
        OrgFailureClass::Transient | OrgFailureClass::Retry(_) => FAILURE_TRANSIENT.to_string(),
        OrgFailureClass::Memo(OrgReason::Transient(class)) => {
            format!("{FAILURE_ORG_MEMO}: {}", class_words(class))
        }
        OrgFailureClass::Memo(reason) => format!("{FAILURE_ORG_MEMO}: {reason}"),
        OrgFailureClass::Service(_) => FAILURE_SERVICE.to_string(),
    }
}

/// `Memo refused: Too long · Wed 21 Oct 14:02`; the time is left out when the clock was not set.
pub fn org_failure_line(class: OrgFailureClass, when: Option<&str>) -> String {
    match when {
        Some(when) => format!("{}{SEP}{when}", org_failure_word(class)),
        None => org_failure_word(class),
    }
}

/// `Wed 21 Oct 14:02 · gpt-5-mini`; the model is left out when it is not known.
pub fn org_last_done(when: Option<&str>, model: &str) -> String {
    match (when, model.is_empty()) {
        (Some(when), false) => format!("{when}{SEP}{model}"),
        (Some(when), true) => when.to_string(),
        (None, false) => model.to_string(),
        (None, true) => ORG_NONE.to_string(),
    }
}

/// `2 TASKS`, `1 EVENTS`: the counted word of the people and the items blocks.
pub fn counted(count: usize, word: &str) -> String {
    fmt_counted(u32::try_from(count).unwrap_or(u32::MAX), word)
}

/// `/?page=2`, with the filter kept: `/?page=2&tag=home`.
pub fn list_link(page: usize, filter: &MemoFilter) -> String {
    let mut link = format!("/?page={page}");
    if let Some(tag) = &filter.tag {
        link.push_str("&tag=");
        link.push_str(&percent_encode(tag));
    }
    if let Some(project) = &filter.project {
        link.push_str("&project=");
        link.push_str(&percent_encode(project));
    }
    link
}

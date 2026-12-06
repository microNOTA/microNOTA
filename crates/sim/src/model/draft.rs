// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Builders of the model's answers for `FakeModel` scripts: a plain value of each
//! type of `organise::schema`, to be changed with struct update syntax
//! (`TaskDraft { due_date: Some("2026-10-30".into()), ..draft::task("Call") }`).

use nota_core::organise::schema::{
    AnswerRound, ChangeDraft, ChangeKind, ChangeMatch, DateOrigin, DayName, DayPartName,
    EventDraft, FollowUp, ReminderDraft, RepeatDraft, RepeatUnit, Resolution, Round1, TaskDraft,
};

/// A memo with a title and nothing in it.
pub fn round1(title: &str) -> Round1 {
    Round1 {
        language: "en".to_owned(),
        title: title.to_owned(),
        summary: Vec::new(),
        tags: Vec::new(),
        people: Vec::new(),
        projects: Vec::new(),
        events: Vec::new(),
        tasks: Vec::new(),
        changes: Vec::new(),
    }
}

/// A task with no date, no project, no reminder.
pub fn task(title: &str) -> TaskDraft {
    TaskDraft {
        title: title.to_owned(),
        description: None,
        project: None,
        tags: Vec::new(),
        priority: 0,
        due_date: None,
        due_time: None,
        day_part: None,
        weekend: false,
        date_phrase: None,
        date_origin: DateOrigin::Unknown,
        reminders: Vec::new(),
        repeat: None,
    }
}

/// A task due on `date` (`YYYY-MM-DD`), optionally at `time` (`HH:MM`), the date as the speaker named
/// it.
pub fn task_on(title: &str, date: &str, time: Option<&str>, origin: DateOrigin) -> TaskDraft {
    TaskDraft {
        due_date: Some(date.to_owned()),
        due_time: time.map(str::to_owned),
        date_phrase: Some("the date said".to_owned()),
        date_origin: origin,
        ..task(title)
    }
}

/// An event with no date.
pub fn event(title: &str) -> EventDraft {
    EventDraft {
        title: title.to_owned(),
        start_date: None,
        start_time: None,
        day_part: None,
        weekend: false,
        end_date: None,
        end_time: None,
        length_minutes: None,
        place: None,
        people: Vec::new(),
        notes: None,
        date_phrase: None,
        date_origin: DateOrigin::Unknown,
        reminders: Vec::new(),
    }
}

/// An event starting on `date` at `time`.
pub fn event_on(title: &str, date: &str, time: &str, origin: DateOrigin) -> EventDraft {
    EventDraft {
        start_date: Some(date.to_owned()),
        start_time: Some(time.to_owned()),
        date_phrase: Some("the date said".to_owned()),
        date_origin: origin,
        ..event(title)
    }
}

/// A reminder at a local date and time.
pub fn reminder_at(date: &str, time: &str) -> ReminderDraft {
    ReminderDraft {
        at_date: Some(date.to_owned()),
        at_time: Some(time.to_owned()),
        day_part: None,
        weekend: false,
        before_minutes: None,
        phrase: Some("the time said".to_owned()),
        question: None,
    }
}

/// A reminder this many minutes before the item.
pub fn reminder_before(minutes: i64) -> ReminderDraft {
    ReminderDraft {
        at_date: None,
        at_time: None,
        day_part: None,
        weekend: false,
        before_minutes: Some(minutes),
        phrase: Some("the time said".to_owned()),
        question: None,
    }
}

/// A weekly repeat on these days, to `until` (`None`: the speaker named no end, the model's question
/// is asked).
pub fn weekly(days: &[DayName], until: Option<&str>) -> RepeatDraft {
    RepeatDraft {
        every: RepeatUnit::Week,
        interval: 1,
        weekdays: days.to_vec(),
        month_day: None,
        until_date: until.map(str::to_owned),
        phrase: Some("every week".to_owned()),
        until_question: "Until when should it repeat?".to_owned(),
        rule_question: None,
    }
}

/// A request to change an existing item, by the words that name it.
pub fn change(kind: ChangeKind, phrase: &str) -> ChangeDraft {
    ChangeDraft {
        kind,
        phrase: phrase.to_owned(),
        all: false,
        new_date: None,
        new_time: None,
        day_part: None,
        weekend: false,
        date_origin: DateOrigin::Unknown,
    }
}

/// A request to delete an item, by the words that name it (schema version 3).
pub fn delete(phrase: &str) -> ChangeDraft {
    change(ChangeKind::Delete, phrase)
}

/// A change for every item that fits the words ("both", "all of them").
pub fn all_of(kind: ChangeKind, phrase: &str) -> ChangeDraft {
    ChangeDraft {
        all: true,
        ..change(kind, phrase)
    }
}

/// A task for a part of the day, the time left null (schema version 3).
pub fn task_in(title: &str, part: DayPartName) -> TaskDraft {
    TaskDraft {
        day_part: Some(part),
        date_phrase: Some("the part said".to_owned()),
        ..task(title)
    }
}

/// A task for the weekend, the date left null.
pub fn task_on_weekend(title: &str) -> TaskDraft {
    TaskDraft {
        weekend: true,
        date_phrase: Some("the weekend".to_owned()),
        ..task(title)
    }
}

/// An event for the weekend, the date left null.
pub fn event_on_weekend(title: &str) -> EventDraft {
    EventDraft {
        weekend: true,
        date_phrase: Some("the weekend".to_owned()),
        ..event(title)
    }
}

/// A change that moves something to `date` (and `time`).
pub fn reschedule(
    kind: ChangeKind,
    phrase: &str,
    date: &str,
    time: Option<&str>,
    origin: DateOrigin,
) -> ChangeDraft {
    ChangeDraft {
        new_date: Some(date.to_owned()),
        new_time: time.map(str::to_owned),
        date_origin: origin,
        ..change(kind, phrase)
    }
}

/// The follow-up's verdict: change `change` is candidate `number`, and clearly so.
pub fn clear(change: i64, number: i64) -> ChangeMatch {
    ChangeMatch {
        change,
        matches: vec![number],
        clear: true,
        possible: vec![number],
        question: None,
    }
}

/// The follow-up's verdict: change `change` means all of these candidates ("both").
pub fn clear_all(change: i64, numbers: &[i64]) -> ChangeMatch {
    ChangeMatch {
        change,
        matches: numbers.to_vec(),
        clear: true,
        possible: numbers.to_vec(),
        question: None,
    }
}

/// The follow-up's verdict: change `change` could be any of these candidates; `question` asks which.
pub fn unsure(change: i64, possible: &[i64], question: &str) -> ChangeMatch {
    ChangeMatch {
        change,
        matches: Vec::new(),
        clear: false,
        possible: possible.to_vec(),
        question: Some(question.to_owned()),
    }
}

/// The follow-up's verdict: nothing fits change `change`.
pub fn not_found(change: i64) -> ChangeMatch {
    ChangeMatch {
        change,
        matches: Vec::new(),
        clear: false,
        possible: Vec::new(),
        question: None,
    }
}

pub fn follow_up(verdicts: impl IntoIterator<Item = ChangeMatch>) -> FollowUp {
    FollowUp {
        changes: verdicts.into_iter().collect(),
    }
}

/// The answer to a question: it was candidate `number` (of the numbered list shown).
pub fn resolve(number: i64) -> AnswerRound {
    AnswerRound {
        resolution: Resolution::Resolve,
        matches: vec![number],
        new_date: None,
        new_time: None,
        question: None,
    }
}

/// The answer to a question: it was all of these candidates ("both"; schema version 3).
pub fn resolve_all(numbers: &[i64]) -> AnswerRound {
    AnswerRound {
        matches: numbers.to_vec(),
        ..resolve(0)
    }
}

/// The answer to a question about a date or a time (a series' end, a reminder's time).
pub fn resolve_when(date: Option<&str>, time: Option<&str>) -> AnswerRound {
    AnswerRound {
        resolution: Resolution::Resolve,
        matches: Vec::new(),
        new_date: date.map(str::to_owned),
        new_time: time.map(str::to_owned),
        question: None,
    }
}

/// "Never mind."
pub fn never_mind() -> AnswerRound {
    AnswerRound {
        resolution: Resolution::Drop,
        matches: Vec::new(),
        new_date: None,
        new_time: None,
        question: None,
    }
}

/// An answer that does not settle it: this question comes next.
pub fn still_unclear(question: &str) -> AnswerRound {
    AnswerRound {
        resolution: Resolution::Unclear,
        matches: Vec::new(),
        new_date: None,
        new_time: None,
        question: Some(question.to_owned()),
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `K_ORG_OUTPUT_MAX` against the fullest answer the schema allows.
//!
//! The service cuts an answer at `max_output_tokens`. The limit is not a guess: it is the most the
//! service writes within `P_ORG_TIMEOUT` ('s timings), and it holds a task list as long as the
//! field days' longest at the worst characters-per-token ratio the stored answers show. The fullest
//! answer the schema asks for is far longer: that memo is cut and says so. All text is synthetic.

use crate::organise::schema::{
    ChangeDraft, ChangeKind, DateOrigin, DayName, DayPartName, EventDraft, ReminderDraft,
    RepeatDraft, RepeatUnit, Round1, TaskDraft,
};
use crate::params::{
    K_ORG_OUTPUT_MAX, P_ITEMS_LONG, P_ITEMS_MAX, P_ORG_TIMEOUT, P_SUMMARY_LONG, P_SUMMARY_MAX,
};

/// The fewest characters per output token of the 86 stored round-1 answers (2.91;
/// the mean is 3.48): the JSON text of an answer divided by its `output_tokens`.
const CHARS_PER_TOKEN_WORST: f64 = 2.9;
/// The names of a tag, person or project list in the fullest answer (the schema sets no limit,
/// `check` keeps 20; a memo names a handful).
const NAMES: usize = 5;
/// The people of one event in the fullest answer.
const PEOPLE: usize = 4;
/// The reminders one item carries in the fullest answer (`check` keeps 5; a memo asks for one or two).
const REMINDERS_PER_ITEM: usize = 2;
/// The service's time to write an answer: a fit of the 86 requests of the evaluation set.
const SECONDS_BASE: f64 = 1.05;
const SECONDS_PER_TOKEN: f64 = 0.0065;
/// The longest answer of the field days that was cut: 25 tasks.
const FIELD_TASKS: usize = 25;

fn words(n: usize, what: &str) -> String {
    format!("{what} number {n} with some more words to fill a realistic phrase")
}

fn name(n: usize) -> String {
    format!("Name {n:02} of forty chars, padded out to 40")
}

fn reminder(n: usize) -> ReminderDraft {
    ReminderDraft {
        at_date: Some("2026-10-23".into()),
        at_time: Some("09:00".into()),
        day_part: Some(DayPartName::Morning),
        weekend: false,
        before_minutes: Some(60),
        phrase: Some(words(n, "remind")),
        question: Some(words(n, "At what time shall I remind you about this")),
    }
}

fn full_task(n: usize) -> TaskDraft {
    TaskDraft {
        title: words(n, "task"),
        description: Some(words(n, "details of a task that run on a little")),
        project: Some(name(n)),
        tags: vec![name(1), name(2), name(3)],
        priority: 3,
        due_date: Some("2026-10-23".into()),
        due_time: Some("15:00".into()),
        day_part: Some(DayPartName::Afternoon),
        weekend: true,
        date_phrase: Some(words(n, "date")),
        date_origin: DateOrigin::DayAfterTomorrow,
        reminders: (0..REMINDERS_PER_ITEM).map(reminder).collect(),
        repeat: Some(RepeatDraft {
            every: RepeatUnit::Week,
            interval: 2,
            weekdays: vec![DayName::Mon, DayName::Tue, DayName::Wed],
            month_day: Some(15),
            until_date: Some("2027-03-01".into()),
            phrase: Some(words(n, "repeat")),
            until_question: words(n, "Until when does this repeat"),
            rule_question: Some(words(n, "From which day does this repeat")),
        }),
    }
}

fn full_event(n: usize) -> EventDraft {
    EventDraft {
        title: words(n, "event"),
        start_date: Some("2026-10-23".into()),
        start_time: Some("10:00".into()),
        day_part: Some(DayPartName::Morning),
        weekend: true,
        end_date: Some("2026-10-24".into()),
        end_time: Some("11:00".into()),
        length_minutes: Some(60),
        place: Some(words(n, "place")),
        people: (0..PEOPLE).map(name).collect(),
        notes: Some(words(n, "notes of an event that run on a little")),
        date_phrase: Some(words(n, "date")),
        date_origin: DateOrigin::Explicit,
        reminders: (0..REMINDERS_PER_ITEM).map(reminder).collect(),
    }
}

fn full_change(n: usize) -> ChangeDraft {
    ChangeDraft {
        kind: ChangeKind::RescheduleEvent,
        phrase: words(n, "the item"),
        all: true,
        new_date: Some("2026-10-24".into()),
        new_time: Some("12:00".into()),
        day_part: Some(DayPartName::Midday),
        weekend: true,
        date_origin: DateOrigin::Relative,
    }
}

/// Every list as long as the schema's descriptions allow (10 events, 10 tasks, 10 changes, 3 summary
/// bullets) and every field filled.
fn fullest() -> Round1 {
    Round1 {
        language: "en".into(),
        title: "A title of forty characters, no more".into(),
        summary: (0..P_SUMMARY_MAX)
            .map(|n| words(n, "summary bullet that runs on for a sentence"))
            .collect(),
        tags: (0..NAMES).map(name).collect(),
        people: (0..NAMES).map(name).collect(),
        projects: (0..NAMES).map(name).collect(),
        events: (0..P_ITEMS_MAX).map(full_event).collect(),
        tasks: (0..P_ITEMS_MAX).map(full_task).collect(),
        changes: (0..P_ITEMS_MAX).map(full_change).collect(),
    }
}

/// A task list of the field days' shape: many tasks, most fields empty (what the model really writes).
fn long_list(tasks: usize) -> Round1 {
    long_memo(tasks, 1)
}

/// The same with `bullets` summary bullets and the lists of names a long memo has.
fn long_memo(tasks: usize, bullets: usize) -> Round1 {
    let bare = |n| TaskDraft {
        title: words(n, "task"),
        description: None,
        project: None,
        tags: vec![],
        priority: 0,
        due_date: None,
        due_time: None,
        day_part: None,
        weekend: false,
        date_phrase: None,
        date_origin: DateOrigin::Unknown,
        reminders: vec![],
        repeat: None,
    };
    Round1 {
        tasks: (0..tasks).map(bare).collect(),
        ..Round1 {
            language: "en".into(),
            title: "A long list".into(),
            summary: (0..bullets).map(|n| words(n, "summary")).collect(),
            tags: (0..bullets.saturating_sub(1).min(NAMES))
                .map(name)
                .collect(),
            people: (0..bullets.saturating_sub(1).min(NAMES))
                .map(name)
                .collect(),
            projects: (0..bullets.saturating_sub(1).min(NAMES))
                .map(name)
                .collect(),
            events: vec![],
            tasks: vec![],
            changes: vec![],
        }
    }
}

fn tokens_at_worst(answer: &Round1) -> usize {
    let json = serde_json::to_string(answer).expect("an answer serialises");
    (json.len() as f64 / CHARS_PER_TOKEN_WORST).ceil() as usize
}

#[test]
fn the_output_limit_holds_a_task_list_longer_than_any_the_field_cut() {
    // 39 of 77 rounds of the field days were cut at 500 tokens: lists of 10 to 25 tasks
    let need = tokens_at_worst(&long_list(FIELD_TASKS));
    assert!(need > 500, "the old limit cut this: {need} tokens");
    assert!(
        K_ORG_OUTPUT_MAX as usize * 5 >= need * 6,
        "{FIELD_TASKS} tasks need {need} tokens at worst, with a fifth of room"
    );
}

#[test]
fn the_output_limit_holds_a_full_answer_at_the_long_limits() {
    // the most a long memo may get is 8 bullets and 25 tasks; written the way the model
    // writes (bare tasks, a handful of names) at the worst ratio (2 730 tokens of 3 000), it fits
    // with 5 % to spare; tasks that all carry dates and reminders can still be cut and say so
    let need = tokens_at_worst(&long_memo(P_ITEMS_LONG, P_SUMMARY_LONG));
    assert!(
        K_ORG_OUTPUT_MAX as usize * 100 >= need * 105,
        "{P_ITEMS_LONG} tasks and {P_SUMMARY_LONG} bullets need {need} tokens at worst"
    );
}

#[test]
fn the_output_limit_is_what_the_service_writes_within_the_timeout() {
    // The measured timings of 86 requests: 1.05 s plus 6.5 ms an output token (a fit, 154 tokens a second);
    // a larger limit only moves the failure from "cut" to "timed out", which is worse
    let seconds = SECONDS_BASE + SECONDS_PER_TOKEN * f64::from(K_ORG_OUTPUT_MAX);
    let allowed = P_ORG_TIMEOUT.get() as f64 / 1000.0;
    assert!(
        seconds <= allowed * 0.75,
        "{seconds:.1} s to write {K_ORG_OUTPUT_MAX} tokens against {allowed} s"
    );
}

#[test]
fn a_memo_with_everything_filled_in_can_still_be_cut_and_says_so() {
    // the fullest answer (10 events, 10 tasks, 10 changes, every field) is about 11 000 tokens at
    // worst, and at the long limits (25 of each) more than twice that: no limit that finishes in
    // time holds it, so "answer too long" stays a real outcome
    let need = tokens_at_worst(&fullest());
    assert!(need > K_ORG_OUTPUT_MAX as usize, "{need} tokens");
}

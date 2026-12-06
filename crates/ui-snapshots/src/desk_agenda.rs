// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sample agenda of the desktop runner's `sample` fixture: the journal
//! records that give Home the picture of `golden/home.png` on Thursday 22 October 2026, 14:32 UTC
//! (4 tasks due today or overdue, 3 events today, none timed), the Menu of `golden/menu.png` (the
//! same 4 and 3, 3 projects, 2 waiting questions) and a reminder whose alert is the picture of
//! `golden/ag_reminder.png` (`REMINDER 14:00`, `Call the dentist`, `DUE THU 14:00`).
//! The reminder is set for 14:00 on the next day, an alert shows only the minute, so it is still to
//! come when the device boots and the clock chip's alarm is the one that wakes it.

use nota_core::agenda::journal::{
    BodyRow, ChangeKindRow, EndRow, EventRow, ItemRow, MemoRow, Op, OriginRow, Outcome, PendingRow,
    ProjectRow, QuestionRow, Record, ReminderRow, ReminderSpecRow, ReminderStateRow, SourceRow,
    TaskRow, WhenRow,
};

/// The title the reminder's alert shows.
pub const REMINDED: &str = "Call the dentist";

/// When the records were made (UTC seconds, before the sample clock).
const MADE: i64 = 1_792_600_000;

fn body(title: &str, due: Option<(&str, Option<&str>)>, reminders: Vec<ReminderRow>) -> BodyRow {
    BodyRow {
        title: title.to_owned(),
        description: String::new(),
        project_id: 1,
        labels: Vec::new(),
        priority: 0,
        due_date: due.map(|(date, _)| date.to_owned()),
        due_time: due.and_then(|(_, time)| time).map(str::to_owned),
        zone: due.map(|_| "UTC".to_owned()),
        date_phrase: String::new(),
        date_origin: OriginRow::Unknown,
        reminders,
    }
}

fn task(id: u32, title: &str, due: Option<(&str, Option<&str>)>) -> Op {
    task_reminded(id, title, due, Vec::new())
}

fn task_reminded(
    id: u32,
    title: &str,
    due: Option<(&str, Option<&str>)>,
    reminders: Vec<ReminderRow>,
) -> Op {
    Op::TaskSet {
        task: TaskRow {
            id,
            body: body(title, due, reminders),
            done: false,
            done_at: None,
            series: None,
            source: SourceRow::Page,
            created: MADE,
            changed: MADE,
            remote_id: String::new(),
            link: None,
        },
    }
}

/// An all-day event: no start time, so Home's timeline band stays empty as in the golden.
fn all_day(id: u32, title: &str, day: &str) -> Op {
    Op::EventSet {
        event: EventRow {
            id,
            title: title.to_owned(),
            start_date: Some(day.to_owned()),
            start_time: None,
            zone: Some("UTC".to_owned()),
            end: EndRow::Point,
            place: String::new(),
            people: Vec::new(),
            notes: String::new(),
            reminders: Vec::new(),
            date_phrase: String::new(),
            date_origin: OriginRow::Unknown,
            source: SourceRow::Page,
            created: MADE,
            changed: MADE,
            remote_id: String::new(),
            link: None,
        },
    }
}

fn dentist() -> Op {
    let reminder = ReminderRow {
        spec: ReminderSpecRow::At(WhenRow {
            date: "2026-10-23".to_owned(),
            time: Some("14:00".to_owned()),
            zone: "UTC".to_owned(),
        }),
        state: ReminderStateRow::Pending,
        o: false,
    };
    task_reminded(
        1,
        REMINDED,
        Some(("2026-10-22", Some("14:00"))),
        vec![reminder],
    )
}

fn project(id: u32, title: &str) -> Op {
    Op::ProjectSet {
        project: ProjectRow {
            id,
            title: title.to_owned(),
            description: String::new(),
            aliases: Vec::new(),
            parent: None,
            archived: false,
            order: id,
            changed: MADE,
            link: None,
        },
    }
}

/// Memo 47 (the newest recording of the sample card) asks which of two tasks was meant, twice.
fn questions(memo: u32) -> Op {
    let question = |id, text: &str, phrase: &str| QuestionRow {
        id,
        memo,
        text: text.to_owned(),
        pending: PendingRow::Change {
            kind: ChangeKindRow::Done,
            phrase: phrase.to_owned(),
            new_date: None,
            new_clock: None,
            origin: OriginRow::Unknown,
        },
        candidates: vec![ItemRow::Task(2), ItemRow::Task(3)],
        answer: None,
        asked: MADE,
        moment: None,
    };
    Op::Commit {
        memo: MemoRow {
            memo,
            title: "Errands".to_owned(),
            summary: Vec::new(),
            labels: Vec::new(),
            people: Vec::new(),
            projects: Vec::new(),
            tasks: Vec::new(),
            events: Vec::new(),
            changes: Vec::new(),
            notes: Vec::new(),
            model: "sample".to_owned(),
            schema: 2,
            at: MADE,
            usage: None,
        },
        outcome: Outcome {
            questions: vec![
                question(1, "Which one is done?", "the invoice"),
                question(2, "Which one did you mean?", "the milk"),
            ],
            ..Outcome::default()
        },
    }
}

/// Four open tasks, all due today or overdue (one of them the reminded one), three all-day events
/// today, two more projects than Inbox and two waiting questions.
pub fn records(memo: u32) -> Vec<Record> {
    let ops = [
        dentist(),
        task(2, "Send the invoice", Some(("2026-10-22", None))),
        task(3, "Buy oat milk", Some(("2026-10-21", None))),
        task(4, "Book the train", Some(("2026-10-22", Some("17:30")))),
        all_day(1, "Team offsite", "2026-10-22"),
        all_day(2, "Sam's birthday", "2026-10-22"),
        all_day(3, "Library books due", "2026-10-22"),
        project(2, "Household"),
        project(3, "Work"),
        questions(memo),
    ];
    (1..)
        .zip(ops)
        .map(|(seq, op)| Record {
            src: None,
            cmd: None,
            seq,
            at: MADE,
            op,
        })
        .collect()
}

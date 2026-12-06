// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A small agenda that has every field a record shows: a task with all of them, a plain one, a
//! task done by a memo's change, a dated, an all-day and an undated event, and one memo's result
//! with a question.

use crate::agenda::journal::LinkRow;
use crate::agenda::journal::{
    apply, BodyRow, ChangeKindRow, ChangeRow, EndRow, EstRow, EventRow, FieldsRow, ItemRow,
    MemoRow, Op, OriginRow, Outcome, PendingRow, ProjectRow, QuestionRow, Record, ReminderRow,
    ReminderSpecRow, ReminderStateRow, RuleRow, SeriesRow, SourceRow, TagRow, TaskRow, UsageRow,
    WhenRow,
};
use crate::agenda::model::{Agenda, EventId, TaskId};
use crate::connect::Epoch;

pub fn berlin(date: &str, time: Option<&str>) -> WhenRow {
    WhenRow {
        date: date.to_owned(),
        time: time.map(str::to_owned),
        zone: "Europe/Berlin".to_owned(),
    }
}

fn body(title: &str, project: u32) -> BodyRow {
    BodyRow {
        title: title.to_owned(),
        description: String::new(),
        project_id: project,
        labels: Vec::new(),
        priority: 0,
        due_date: None,
        due_time: None,
        zone: None,
        date_phrase: String::new(),
        date_origin: OriginRow::Unknown,
        reminders: Vec::new(),
    }
}

pub fn plain_task(id: u32, title: &str, project: u32) -> TaskRow {
    TaskRow {
        id,
        body: body(title, project),
        done: false,
        done_at: None,
        series: None,
        source: SourceRow::Page,
        created: 1_792_000_000,
        changed: 1_792_000_000,
        remote_id: String::new(),
        link: None,
    }
}

/// Task 1: every field.
pub fn full_task() -> TaskRow {
    let mut t = plain_task(1, "Send the invoice", 2);
    t.body.description = "with the PDF attached".to_owned();
    t.body.labels = vec![1, 2];
    t.body.priority = 4;
    t.body.due_date = Some("2026-10-23".to_owned());
    t.body.due_time = Some("15:00".to_owned());
    t.body.zone = Some("Europe/Berlin".to_owned());
    t.body.date_phrase = "next Friday at three".to_owned();
    t.body.date_origin = OriginRow::Relative;
    t.body.reminders = vec![
        ReminderRow {
            spec: ReminderSpecRow::Before(30),
            state: ReminderStateRow::Pending,
            o: false,
        },
        ReminderRow {
            spec: ReminderSpecRow::At(berlin("2026-10-23", Some("08:00"))),
            state: ReminderStateRow::Pending,
            o: false,
        },
    ];
    t.series = Some(SeriesRow {
        id: 3,
        rule: RuleRow::Weeks {
            n: 1,
            weekdays: vec![0, 4],
        },
    });
    t.created = 1_792_000_100;
    t.changed = 1_792_000_150;
    t.remote_id = "vk:42".to_owned();
    t
}

pub fn plain_event(id: u32, title: &str) -> EventRow {
    EventRow {
        id,
        title: title.to_owned(),
        start_date: None,
        start_time: None,
        zone: None,
        end: EndRow::Point,
        place: String::new(),
        people: Vec::new(),
        notes: String::new(),
        reminders: Vec::new(),
        date_phrase: String::new(),
        date_origin: OriginRow::Unknown,
        source: SourceRow::Page,
        created: 1_792_000_000,
        changed: 1_792_000_000,
        remote_id: String::new(),
        link: None,
    }
}

/// Event 1: dated, with an end, a place, people, a reference and a link on the Calendar connection.
pub fn dentist() -> EventRow {
    let mut e = plain_event(1, "Dentist");
    e.start_date = Some("2026-10-27".to_owned());
    e.start_time = Some("09:30".to_owned());
    e.zone = Some("Europe/Berlin".to_owned());
    e.end = EndRow::Until {
        date: "2026-10-27".to_owned(),
        time: Some("10:15".to_owned()),
    };
    e.place = "Main Street 4".to_owned();
    e.people = vec!["Dr. Kim".to_owned()];
    e.notes = "bring the card".to_owned();
    e.reminders = vec![ReminderRow {
        spec: ReminderSpecRow::Before(60),
        state: ReminderStateRow::Pending,
        o: false,
    }];
    e.date_origin = OriginRow::Explicit;
    e.remote_id = "uid-9".to_owned();
    e.link = Some(LinkRow {
        c: 1,
        e: Epoch::new(0x3f9a_1c22).expect("an epoch"),
        id: "dentist-9".to_owned(),
        v: "\"etag-4\"".to_owned(),
        ds: 1_792_000_000,
        h: "/dav/nota/dentist-9.ics".to_owned(),
        o: String::new(),
    });
    e
}

/// Event 3: all day, made by memo 7, 90 minutes long on paper.
fn plumber() -> EventRow {
    let mut e = plain_event(3, "Plumber visit");
    e.start_date = Some("2026-10-28".to_owned());
    e.zone = Some("Europe/Berlin".to_owned());
    e.end = EndRow::Length(90);
    e.source = SourceRow::Memo(7);
    e
}

/// Memo 7's result: its task 3, event 3, the change that made task 2 done and a question.
fn memo_seven() -> Op {
    let mut made = plain_task(3, "Call the plumber", 3);
    made.source = SourceRow::Memo(7);
    let memo = MemoRow {
        memo: 7,
        title: "Plumber and invoice".to_owned(),
        summary: vec!["Call the plumber".to_owned(), "Invoice is out".to_owned()],
        labels: vec![3],
        people: vec!["Ana".to_owned()],
        projects: vec![3],
        tasks: vec![3],
        events: vec![3],
        changes: vec![1],
        notes: vec!["Cut one task: too many".to_owned()],
        model: "test-model".to_owned(),
        schema: 3,
        at: 1_792_000_300,
        usage: Some(UsageRow {
            tx_s: Some(95),
            tokens_in: 1200,
            tokens_out: 340,
            est: vec![EstRow::Out],
        }),
    };
    let change = ChangeRow {
        id: 1,
        memo: 7,
        kind: ChangeKindRow::Done,
        item: ItemRow::Task(2),
        title: "Water the plants".to_owned(),
        phrase: "the plants".to_owned(),
        before: FieldsRow::Done {
            done: false,
            done_at: None,
        },
        after: FieldsRow::Done {
            done: true,
            done_at: Some(1_792_000_300),
        },
        at: 1_792_000_300,
        stamp: 1_792_000_300,
        undone: false,
        more: Vec::new(),
    };
    let question = QuestionRow {
        id: 1,
        memo: 7,
        text: "Which dentist?".to_owned(),
        pending: PendingRow::Change {
            kind: ChangeKindRow::Done,
            phrase: "the dentist".to_owned(),
            new_date: None,
            new_clock: None,
            origin: OriginRow::Unknown,
        },
        candidates: vec![ItemRow::Task(1), ItemRow::Event(1)],
        answer: None,
        asked: 1_792_000_300,
        moment: Some(1_793_000_000),
    };
    Op::Commit {
        memo,
        outcome: Outcome {
            projects: vec![ProjectRow {
                id: 3,
                title: "Home & Garden".to_owned(),
                description: String::new(),
                aliases: Vec::new(),
                parent: Some(2),
                archived: false,
                order: 2,
                changed: 1_792_000_300,
                link: None,
            }],
            tags: vec![TagRow {
                id: 3,
                title: "calls".to_owned(),
                changed: 1_792_000_300,
            }],
            tasks: vec![made],
            events: vec![plumber()],
            changes: vec![change],
            questions: vec![question],
            reminders: Vec::new(),
            notes: Vec::new(),
        },
    }
}

/// The agenda: projects Inbox, Work (2, also "Office"), Home & Garden (3, a sub-project of Work); tags urgent (1), Home (2), calls (3);
/// tasks 1 (full), 2 (done by memo 7's change), 3 (memo 7's); events 1, 2 (undated), 3 (memo 7's);
/// task 1's first reminder snoozed.
pub fn agenda() -> Agenda {
    let ops = vec![
        Op::ProjectSet {
            project: ProjectRow {
                id: 2,
                title: "Work".to_owned(),
                description: String::new(),
                aliases: vec!["Office".to_owned()],
                parent: None,
                archived: false,
                order: 1,
                changed: 1_792_000_000,
                link: None,
            },
        },
        Op::TagSet {
            tag: TagRow {
                id: 1,
                title: "urgent".to_owned(),
                changed: 1_792_000_000,
            },
        },
        Op::TagSet {
            tag: TagRow {
                id: 2,
                title: "Home".to_owned(),
                changed: 1_792_000_000,
            },
        },
        Op::TaskSet { task: full_task() },
        Op::TaskSet {
            task: plain_task(2, "Water the plants", 1),
        },
        Op::EventSet { event: dentist() },
        Op::EventSet {
            event: plain_event(2, "Pick a date for the party"),
        },
        memo_seven(),
        Op::Reminder {
            item: ItemRow::Task(1),
            index: 0,
            state: ReminderStateRow::Snoozed(1_792_000_900),
        },
    ];
    let mut a = Agenda::new();
    for (i, op) in ops.into_iter().enumerate() {
        let at = 1_792_000_000 + 10 * i as i64;
        apply(
            &mut a,
            &Record {
                seq: i as u64 + 1,
                at,
                src: None,
                cmd: None,
                op,
            },
        )
        .expect("the fixture applies");
    }
    a
}

pub fn task(a: &Agenda, id: u32) -> crate::agenda::model::Task {
    *a.task(TaskId::new(id).expect("an id")).expect("the task")
}

pub fn event(a: &Agenda, id: u32) -> crate::agenda::model::Event {
    *a.event(EventId::new(id).expect("an id"))
        .expect("the event")
}

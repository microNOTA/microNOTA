// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Row builders and a canonical text of an agenda for the journal's tests.

use crate::agenda::arena::Id;
use crate::agenda::journal::{
    apply, snapshot_lines, BodyRow, ChangeKindRow, ChangeRow, EndRow, EstRow, EventRow, FieldsRow,
    ItemRow, LinkRow, MemoRow, Op, OriginRow, Outcome, PendingRow, ProjectRow, QuestionRow, Record,
    ReminderRow, ReminderSpecRow, ReminderStateRow, SourceRow, TagRow, TaskRow, UsageRow, WhenRow,
};
use crate::agenda::model::{Agenda, ProjectId};
use crate::connect::Epoch;

/// The snapshot of an agenda as one text: two agendas that hold the same things have the same text,
/// whatever their arenas look like.
pub fn canon(a: &Agenda, seq: u64) -> String {
    snapshot_lines(a, seq)
        .collect::<Result<Vec<_>, _>>()
        .expect("a snapshot is written")
        .concat()
}

pub fn rec(seq: u64, at: i64, op: Op) -> Record {
    Record {
        src: None,
        cmd: None,
        seq,
        at,
        op,
    }
}

/// Applies a record the way the app does: validate, then apply.
pub fn put(a: &mut Agenda, seq: u64, at: i64, op: Op) {
    apply(a, &rec(seq, at, op)).expect("the record applies");
}

pub fn when(date: &str, time: Option<&str>) -> WhenRow {
    WhenRow {
        date: date.to_owned(),
        time: time.map(str::to_owned),
        zone: "Europe/Berlin".to_owned(),
    }
}

pub fn body(title: &str, project: u32) -> BodyRow {
    BodyRow {
        title: title.to_owned(),
        description: String::new(),
        project_id: project,
        labels: vec![],
        priority: 0,
        due_date: None,
        due_time: None,
        zone: None,
        date_phrase: String::new(),
        date_origin: OriginRow::Unknown,
        reminders: vec![],
    }
}

pub fn task(id: u32, title: &str, project: u32) -> TaskRow {
    TaskRow {
        id,
        body: body(title, project),
        done: false,
        done_at: None,
        series: None,
        source: SourceRow::Page,
        created: 100,
        changed: 100,
        remote_id: String::new(),
        link: None,
    }
}

pub fn event(id: u32, title: &str) -> EventRow {
    EventRow {
        id,
        title: title.to_owned(),
        start_date: Some("2026-10-27".to_owned()),
        start_time: Some("09:30".to_owned()),
        zone: Some("Europe/Berlin".to_owned()),
        end: EndRow::Length(45),
        place: String::new(),
        people: vec![],
        notes: String::new(),
        reminders: vec![],
        date_phrase: String::new(),
        date_origin: OriginRow::Unknown,
        source: SourceRow::Page,
        created: 100,
        changed: 100,
        remote_id: String::new(),
        link: None,
    }
}

pub fn project(id: u32, title: &str, order: u32) -> ProjectRow {
    ProjectRow {
        id,
        title: title.to_owned(),
        description: String::new(),
        aliases: Vec::new(),
        parent: None,
        archived: false,
        order,
        changed: 100,
        link: None,
    }
}

pub fn tag(id: u32, title: &str) -> TagRow {
    TagRow {
        id,
        title: title.to_owned(),
        changed: 100,
    }
}

pub fn memo(n: u32) -> MemoRow {
    MemoRow {
        memo: n,
        title: format!("Memo {n}"),
        summary: vec!["First point".to_owned(), "Second point".to_owned()],
        labels: vec![],
        people: vec!["Ana".to_owned()],
        projects: vec![],
        tasks: vec![],
        events: vec![],
        changes: vec![],
        notes: vec![],
        model: "test-model".to_owned(),
        schema: 2,
        at: 200,
        // half of the memos carry a usage, so every round trip of the suite meets both
        usage: (n % 2 == 0).then(|| UsageRow {
            tx_s: (n % 4 == 0).then_some(61),
            tokens_in: 1_200 + n,
            tokens_out: 340,
            est: if n % 3 == 0 {
                vec![EstRow::In]
            } else {
                Vec::new()
            },
        }),
    }
}

/// A connection's epoch for tests: `n` is not zero.
pub fn epoch(n: u32) -> Epoch {
    Epoch::new(n).expect("a test epoch is not zero")
}

/// A link of connection `c` (1 Calendar, 2 Tasks) and epoch `e`.
pub fn link(c: u8, e: u32, id: &str, ds: i64) -> LinkRow {
    LinkRow {
        c,
        e: epoch(e),
        id: id.to_owned(),
        v: format!("v-{id}"),
        ds,
        h: String::new(),
        o: String::new(),
    }
}

pub fn reminder_before(minutes: u32) -> ReminderRow {
    ReminderRow {
        spec: ReminderSpecRow::Before(minutes),
        state: ReminderStateRow::Pending,
        o: false,
    }
}

pub fn reminder_at(date: &str, time: &str) -> ReminderRow {
    ReminderRow {
        spec: ReminderSpecRow::At(when(date, Some(time))),
        state: ReminderStateRow::Pending,
        o: false,
    }
}

/// A change that marks task `item` done.
pub fn done_change(id: u32, memo: u32, item: u32) -> ChangeRow {
    ChangeRow {
        id,
        memo,
        kind: ChangeKindRow::Done,
        item: ItemRow::Task(item),
        title: "the task".to_owned(),
        phrase: "that one".to_owned(),
        before: FieldsRow::Done {
            done: false,
            done_at: None,
        },
        after: FieldsRow::Done {
            done: true,
            done_at: Some(300),
        },
        at: 300,
        stamp: 300,
        undone: false,
        more: Vec::new(),
    }
}

pub fn question(id: u32, memo: u32) -> QuestionRow {
    QuestionRow {
        id,
        memo,
        text: "Which one?".to_owned(),
        pending: PendingRow::Change {
            kind: ChangeKindRow::Done,
            phrase: "the call".to_owned(),
            new_date: None,
            new_clock: None,
            origin: OriginRow::Unknown,
        },
        candidates: vec![ItemRow::Task(1), ItemRow::Task(2)],
        answer: None,
        asked: 250,
        moment: Some(900),
    }
}

pub fn commit(memo: MemoRow, outcome: Outcome) -> Op {
    Op::Commit { memo, outcome }
}

/// Every kind of row and the operations that make most of them: a project, tags, a task with every
/// field, undated and dated events, and one memo's whole result.
pub fn rich_records() -> Vec<Record> {
    use crate::agenda::journal::{RuleRow, SeriesRow};
    let mut full = task(1, "Send the invoice", 2);
    full.body.description = "with the PDF attached".to_owned();
    full.body.labels = vec![1, 2];
    full.body.priority = 4;
    full.body.due_date = Some("2026-10-23".to_owned());
    full.body.due_time = Some("15:00".to_owned());
    full.body.zone = Some("Europe/Berlin".to_owned());
    full.body.date_phrase = "next Friday at three".to_owned();
    full.body.date_origin = OriginRow::Relative;
    full.body.reminders = vec![reminder_before(30), reminder_at("2026-10-23", "08:00")];
    full.series = Some(SeriesRow {
        id: 3,
        rule: RuleRow::Weeks {
            n: 1,
            weekdays: vec![0, 4],
        },
    });
    full.remote_id = "remote-1".to_owned();
    let mut dated = event(1, "Dentist");
    dated.place = "Main Street 4".to_owned();
    dated.people = vec!["Dr. Kim".to_owned(), "Ana".to_owned()];
    dated.notes = "bring the card".to_owned();
    dated.end = EndRow::Until {
        date: "2026-10-27".to_owned(),
        time: Some("10:15".to_owned()),
    };
    dated.reminders = vec![reminder_before(60)];
    dated.date_origin = OriginRow::Explicit;
    let mut undated = event(2, "Pick a date for the party");
    undated.start_date = None;
    undated.start_time = None;
    undated.zone = None;
    undated.end = EndRow::Point;
    let mut made_task = task(3, "Call the plumber", 3);
    made_task.source = SourceRow::Memo(7);
    let mut made_event = event(3, "Plumber visit");
    made_event.source = SourceRow::Memo(7);
    made_event.start_time = None;
    made_event.end = EndRow::Point;
    let mut result = memo(7);
    result.labels = vec![3];
    result.projects = vec![3];
    result.tasks = vec![3];
    result.events = vec![3];
    result.changes = vec![1];
    result.notes = vec!["Cut one task: too many".to_owned()];
    let outcome = Outcome {
        projects: vec![project(3, "Home & Garden", 2)],
        tags: vec![tag(3, "calls")],
        tasks: vec![made_task],
        events: vec![made_event],
        changes: vec![done_change(1, 7, 2)],
        questions: vec![question(1, 7)],
        reminders: vec![],
        notes: vec![],
    };
    let ops = vec![
        Op::ProjectSet {
            project: project(2, "Work", 1),
        },
        Op::TagSet {
            tag: tag(1, "urgent"),
        },
        Op::TagSet {
            tag: tag(2, "Home"),
        },
        Op::TaskSet { task: full },
        Op::TaskSet {
            task: task(2, "Water the plants", 1),
        },
        Op::EventSet { event: dated },
        Op::EventSet { event: undated },
        commit(result, outcome),
        Op::TaskDone {
            id: 1,
            done: true,
            done_at: Some(400),
        },
        Op::Reminder {
            item: ItemRow::Task(1),
            index: 0,
            state: ReminderStateRow::Snoozed(500),
        },
    ];
    ops.into_iter()
        .enumerate()
        .map(|(i, op)| rec(i as u64 + 1, 100 + 10 * i as i64, op))
        .collect()
}

/// The rich agenda with two aliases on `Work`; the old fixtures stay as
/// they are, so a card of today's firmware is read unchanged beside it.
pub fn rich_with_aliases() -> (Agenda, u64) {
    let (mut a, seq) = rich();
    let work = ProjectId::from_raw(2);
    a.set_aliases(work, &["Job", "Büro Arbeit"])
        .expect("two free aliases");
    (a, seq)
}

/// The agenda those records make, and the `seq` of the last.
pub fn rich() -> (Agenda, u64) {
    let mut a = Agenda::new();
    let records = rich_records();
    let last = records.last().map_or(0, |r| r.seq);
    for r in &records {
        apply(&mut a, r).expect("the fixture applies");
    }
    (a, last)
}

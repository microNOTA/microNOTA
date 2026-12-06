// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The journal's records pinned byte for byte: what every operation writes, what it reads back,
//! and what an older or foreign line does when it is read.
//!
//! `golden/ops.jsonl` holds one line per case, `<name> <the record's JSON>`, as the code wrote it
//! when the files were made; `golden/reads.jsonl` holds `<name>\t<input>\t<result>` where the result
//! is the JSON the record writes again, or `error`. A change that moves one of these bytes is a
//! change of the card's format.

use serde_json::Value;

use super::fixture::{
    body, commit, done_change, epoch, event, link, memo, project, question, rec, reminder_at,
    reminder_before, tag, task,
};
use crate::agenda::journal::{
    decode_record, encode_record, seal, BodyRow, ChangeKindRow, ChangeRow, ConfirmRow, DayWordRow,
    EndRow, EventRow, FieldsRow, ItemRow, LinkSetRow, MoreRow, Op, OriginRow, Outcome, PendingRow,
    QuestionRow, Record, ReminderAddRow, ReminderRow, ReminderSpecRow, ReminderStateRow, RenewRow,
    RereadRow, RuleRow, SeriesRow, SourceRow, Src, SubjectRow, TaskRow, WhenRow, WholeRow,
    ZonesRow,
};
use crate::packed::Packed;

const WRITTEN: &str = include_str!("golden/ops.jsonl");
const READ: &str = include_str!("golden/reads.jsonl");

/// Every operation the journal knows, by the name it is written with.
const ALL: [&str; 29] = [
    "commit",
    "task.set",
    "task.done",
    "task.delete",
    "series.set",
    "event.set",
    "event.delete",
    "project.set",
    "project.merge",
    "project.delete",
    "tag.set",
    "tag.merge",
    "tag.delete",
    "question.drop",
    "question.tie",
    "question.answer",
    "question.yes",
    "question.pick",
    "change.undo",
    "reminder",
    "memo.delete",
    "zone.reread",
    "zone.undo",
    "link.set",
    "link.drop",
    "link.gone",
    "conn.pending",
    "conn.trim",
    "import",
];

const WORDS: &str = "quote \" backslash \\ line\nbreak\ttab é Büro 😀 \u{1} </script>";

fn at(seq: u64, op: Op) -> Record {
    rec(seq, 1_000 + seq as i64, op)
}

fn when_row(date: &str, time: Option<&str>, zone: &str) -> WhenRow {
    WhenRow {
        date: date.to_owned(),
        time: time.map(str::to_owned),
        zone: zone.to_owned(),
    }
}

fn full_body() -> BodyRow {
    let mut b = body("Send the invoice", 2);
    b.description = WORDS.to_owned();
    b.labels = vec![1, 2];
    b.priority = 4;
    b.due_date = Some("2026-10-23".to_owned());
    b.due_time = Some("15:00".to_owned());
    b.zone = Some("Europe/Berlin".to_owned());
    b.date_phrase = "next Friday at three".to_owned();
    b.date_origin = OriginRow::Relative;
    b.reminders = vec![
        reminder_before(30),
        reminder_at("2026-10-23", "08:00"),
        ReminderRow {
            spec: ReminderSpecRow::Before(5),
            state: ReminderStateRow::Snoozed(-90),
            o: true,
        },
    ];
    b
}

fn full_task(rule: RuleRow) -> TaskRow {
    let mut t = task(1, "Send the invoice", 2);
    t.body = full_body();
    t.done = true;
    t.done_at = Some(1_700_000_000);
    t.series = Some(SeriesRow { id: 3, rule });
    t.source = SourceRow::Memo(7);
    t.remote_id = "remote-1".to_owned();
    t.link = Some(link(2, 0xabcd, "r1", 55));
    t
}

fn full_event() -> EventRow {
    let mut e = event(4, "Dentist");
    e.place = "Main Street 4".to_owned();
    e.people = vec!["Dr. Kim".to_owned(), "Ana".to_owned()];
    e.notes = WORDS.to_owned();
    e.end = EndRow::Until {
        date: "2026-10-27".to_owned(),
        time: Some("10:15".to_owned()),
    };
    e.reminders = vec![reminder_before(60)];
    e.date_phrase = "the 27th".to_owned();
    e.date_origin = OriginRow::Explicit;
    e.source = SourceRow::Deleted;
    e.remote_id = "remote-4".to_owned();
    e.link = Some(link(1, 1, "e4", 9));
    e
}

fn dated_change() -> ChangeRow {
    ChangeRow {
        id: 2,
        memo: 7,
        kind: ChangeKindRow::RescheduleTask,
        item: ItemRow::Task(1),
        title: "the task".to_owned(),
        phrase: "next week".to_owned(),
        before: FieldsRow::Due(Some(when_row("2026-10-23", Some("15:00"), "Europe/Berlin"))),
        after: FieldsRow::Due(None),
        at: 300,
        stamp: 301,
        undone: true,
        more: vec![MoreRow {
            item: ItemRow::Event(2),
            before: FieldsRow::Span {
                start: Some(when_row("2026-10-24", None, "UTC")),
                end: EndRow::Length(30),
            },
            after: FieldsRow::Span {
                start: None,
                end: EndRow::Point,
            },
            stamp: 302,
        }],
    }
}

fn delete_change() -> ChangeRow {
    ChangeRow {
        id: 3,
        memo: 7,
        kind: ChangeKindRow::Delete,
        item: ItemRow::Event(4),
        title: String::new(),
        phrase: String::new(),
        before: FieldsRow::Whole(Box::new(WholeRow::Event(full_event()))),
        after: FieldsRow::Gone(true),
        at: 310,
        stamp: 311,
        undone: false,
        more: vec![MoreRow {
            item: ItemRow::Task(1),
            before: FieldsRow::Whole(Box::new(WholeRow::Task(full_task(RuleRow::Days(2))))),
            after: FieldsRow::Gone(true),
            stamp: 312,
        }],
    }
}

fn questions() -> Vec<QuestionRow> {
    let mut asked = question(1, 7);
    asked.answer = Some(12);
    let mut series = question(2, 7);
    series.text = String::new();
    series.pending = PendingRow::Series {
        task: full_body(),
        rule: Some(RuleRow::MonthDay(31)),
    };
    series.candidates = vec![];
    series.moment = None;
    let mut bare_series = question(3, 7);
    bare_series.pending = PendingRow::Series {
        task: body("Weekly", 1),
        rule: None,
    };
    let mut reminder = question(4, 7);
    reminder.pending = PendingRow::Reminder {
        item: ItemRow::Event(2),
        phrase: "an hour before".to_owned(),
    };
    let mut reminder_plain = question(5, 7);
    reminder_plain.pending = PendingRow::Reminder {
        item: ItemRow::Task(2),
        phrase: String::new(),
    };
    let mut day = question(6, 7);
    day.pending = PendingRow::Day {
        word: DayWordRow::DayAfter,
        began: "2026-10-24".to_owned(),
        other: "2026-10-25".to_owned(),
    };
    let mut moved = question(7, 7);
    moved.pending = PendingRow::Change {
        kind: ChangeKindRow::RescheduleEvent,
        phrase: "to Monday".to_owned(),
        new_date: Some("2026-10-26".to_owned()),
        new_clock: Some("09:00".to_owned()),
        origin: OriginRow::Explicit,
    };
    vec![
        asked,
        series,
        bare_series,
        reminder,
        reminder_plain,
        day,
        moved,
    ]
}

fn full_outcome() -> Outcome {
    let mut made_project = project(3, "Home & Garden", 2);
    made_project.description = "the house".to_owned();
    made_project.aliases = vec!["House".to_owned(), "Büro".to_owned()];
    made_project.archived = true;
    made_project.parent = Some(2);
    made_project.link = Some(link(2, 7, "list-1", 3));
    Outcome {
        projects: vec![made_project],
        tags: vec![tag(3, "calls")],
        tasks: vec![full_task(RuleRow::Weeks {
            n: 2,
            weekdays: vec![0, 4],
        })],
        events: vec![full_event()],
        changes: vec![done_change(1, 7, 2), dated_change(), delete_change()],
        questions: questions(),
        reminders: vec![ReminderAddRow {
            item: ItemRow::Task(1),
            reminder: reminder_before(15),
            stamp: 400,
        }],
        notes: vec!["Cut one task: too many".to_owned(), WORDS.to_owned()],
    }
}

fn some_outcome() -> Outcome {
    Outcome {
        tasks: vec![task(9, "Call", 1)],
        notes: vec!["one".to_owned()],
        ..Outcome::default()
    }
}

fn zones(when: Option<&str>, reminders: &[(u16, &str)]) -> ZonesRow {
    ZonesRow {
        when: when.map(str::to_owned),
        reminders: reminders
            .iter()
            .map(|(n, z)| (*n, (*z).to_owned()))
            .collect(),
    }
}

fn rereads() -> Vec<RereadRow> {
    vec![
        RereadRow {
            item: ItemRow::Task(1),
            before: zones(Some("UTC"), &[(0, "UTC"), (2, "UTC")]),
            after: zones(
                Some("Europe/Berlin"),
                &[(0, "Europe/Berlin"), (2, "Europe/Berlin")],
            ),
        },
        RereadRow {
            item: ItemRow::Event(2),
            before: ZonesRow::default(),
            after: ZonesRow::default(),
        },
    ]
}

fn link_rows() -> Vec<LinkSetRow> {
    vec![
        LinkSetRow {
            subject: SubjectRow::Task(5),
            id: "t5".to_owned(),
            v: "etag-1".to_owned(),
            ds: 12,
            h: "hash".to_owned(),
            o: "20261023".to_owned(),
        },
        LinkSetRow {
            subject: SubjectRow::Event(6),
            id: "e6".to_owned(),
            v: String::new(),
            ds: -3,
            h: String::new(),
            o: String::new(),
        },
        LinkSetRow {
            subject: SubjectRow::Project(7),
            id: "p7".to_owned(),
            v: String::new(),
            ds: 0,
            h: String::new(),
            o: String::new(),
        },
    ]
}

fn packed<T: serde::Serialize + serde::de::DeserializeOwned>(rows: &[T]) -> Packed<T> {
    Packed::from_slice(rows).expect("rows pack")
}

/// One record per case; the first group is the record's own fields, the rest every operation with
/// its optional fields absent and present.
fn cases() -> Vec<(&'static str, Record)> {
    let gone = || Op::TaskDelete { id: 7 };
    let mut v: Vec<(&'static str, Record)> = Vec::new();
    let mut envelope = |name, src: Option<Src>, cmd: Option<&str>| {
        let mut r = at(1, gone());
        r.src = src;
        r.cmd = cmd.map(str::to_owned);
        v.push((name, r));
    };
    envelope("env_plain", None, None);
    envelope("env_voice", Some(Src::Voice), None);
    envelope("env_device", Some(Src::Device), None);
    envelope("env_page", Some(Src::Page), None);
    envelope("env_outlet_cmd", Some(Src::Outlet), Some("batch-1/2"));
    envelope("env_connector", Some(Src::Connector), None);
    envelope("env_cmd_only", None, Some("a\"b/0"));
    v.push((
        "env_extremes",
        Record {
            seq: u64::MAX,
            at: i64::MIN,
            src: None,
            cmd: None,
            op: gone(),
        },
    ));
    v.push((
        "env_extremes_high",
        Record {
            seq: 0,
            at: i64::MAX,
            src: Some(Src::Page),
            cmd: None,
            op: Op::TaskDelete { id: u32::MAX },
        },
    ));

    let mut result = memo(7);
    result.labels = vec![3];
    result.projects = vec![3];
    result.tasks = vec![3, 4];
    result.events = vec![3];
    result.changes = vec![1, 2, 3];
    result.notes = vec!["Cut one task".to_owned()];
    result.summary.push(WORDS.to_owned());
    let mut plain = memo(1);
    plain.summary.clear();
    plain.people.clear();

    let ops: Vec<(&'static str, Op)> = vec![
        ("commit_bare", commit(plain, Outcome::default())),
        ("commit_usage", commit(memo(4), Outcome::default())),
        ("commit_some", commit(memo(5), some_outcome())),
        ("commit_full", commit(result, full_outcome())),
        (
            "task_set_min",
            Op::TaskSet {
                task: task(2, "Water", 1),
            },
        ),
        (
            "task_set_days",
            Op::TaskSet {
                task: full_task(RuleRow::Days(3)),
            },
        ),
        (
            "task_set_weeks",
            Op::TaskSet {
                task: full_task(RuleRow::Weeks {
                    n: 1,
                    weekdays: vec![6],
                }),
            },
        ),
        (
            "task_set_month_day",
            Op::TaskSet {
                task: full_task(RuleRow::MonthDay(28)),
            },
        ),
        (
            "task_done_open",
            Op::TaskDone {
                id: 1,
                done: false,
                done_at: None,
            },
        ),
        (
            "task_done_at",
            Op::TaskDone {
                id: 1,
                done: true,
                done_at: Some(400),
            },
        ),
        ("task_delete", Op::TaskDelete { id: 9 }),
        (
            "series_set_keep",
            Op::SeriesSet {
                tasks: vec![full_task(RuleRow::Days(1)), task(5, "Plain", 1)],
                delete: vec![],
            },
        ),
        (
            "series_set_delete",
            Op::SeriesSet {
                tasks: vec![],
                delete: vec![4, 5, 6],
            },
        ),
        (
            "event_set_min",
            Op::EventSet {
                event: event(2, "Lunch"),
            },
        ),
        (
            "event_set_full",
            Op::EventSet {
                event: full_event(),
            },
        ),
        ("event_delete", Op::EventDelete { id: 3 }),
        (
            "project_set_min",
            Op::ProjectSet {
                project: project(2, "Work", 1),
            },
        ),
        (
            "project_set_full",
            Op::ProjectSet {
                project: {
                    let mut p = project(5, "Büro", 4);
                    p.description = WORDS.to_owned();
                    p.aliases = vec!["Job".to_owned()];
                    p.archived = true;
                    p.parent = Some(2);
                    p.link = Some(link(1, 3, "cal", 8));
                    p
                },
            },
        ),
        (
            "project_merge",
            Op::ProjectMerge {
                from: 3,
                into: 2,
                alias: false,
            },
        ),
        (
            "project_merge_alias",
            Op::ProjectMerge {
                from: 3,
                into: 2,
                alias: true,
            },
        ),
        ("project_delete", Op::ProjectDelete { id: 3 }),
        (
            "tag_set",
            Op::TagSet {
                tag: tag(2, "Home"),
            },
        ),
        ("tag_merge", Op::TagMerge { from: 4, into: 1 }),
        ("tag_delete", Op::TagDelete { id: 4 }),
        (
            "question_drop_bare",
            Op::QuestionDrop {
                id: 1,
                note: String::new(),
            },
        ),
        (
            "question_drop_note",
            Op::QuestionDrop {
                id: 1,
                note: WORDS.to_owned(),
            },
        ),
        ("question_tie", Op::QuestionTie { id: 2, answer: 31 }),
        (
            "question_answer_bare",
            Op::QuestionAnswer {
                id: 2,
                outcome: Outcome::default(),
            },
        ),
        (
            "question_answer_full",
            Op::QuestionAnswer {
                id: 2,
                outcome: full_outcome(),
            },
        ),
        (
            "question_yes_bare",
            Op::QuestionYes {
                id: 3,
                outcome: Outcome::default(),
            },
        ),
        (
            "question_yes_some",
            Op::QuestionYes {
                id: 3,
                outcome: some_outcome(),
            },
        ),
        (
            "question_pick_bare",
            Op::QuestionPick {
                id: 4,
                n: 1,
                outcome: Outcome::default(),
            },
        ),
        (
            "question_pick_changes",
            Op::QuestionPick {
                id: 4,
                n: 2,
                outcome: Outcome {
                    changes: vec![dated_change()],
                    ..Outcome::default()
                },
            },
        ),
        ("change_undo", Op::ChangeUndo { id: 5 }),
        (
            "reminder_pending",
            Op::Reminder {
                item: ItemRow::Task(1),
                index: 0,
                state: ReminderStateRow::Pending,
            },
        ),
        (
            "reminder_snoozed",
            Op::Reminder {
                item: ItemRow::Event(2),
                index: 65_535,
                state: ReminderStateRow::Snoozed(500),
            },
        ),
        (
            "reminder_dismissed",
            Op::Reminder {
                item: ItemRow::Task(1),
                index: 1,
                state: ReminderStateRow::Dismissed,
            },
        ),
        (
            "reminder_alerted",
            Op::Reminder {
                item: ItemRow::Task(1),
                index: 1,
                state: ReminderStateRow::Alerted,
            },
        ),
        (
            "reminder_missed",
            Op::Reminder {
                item: ItemRow::Task(1),
                index: 1,
                state: ReminderStateRow::Missed,
            },
        ),
        (
            "memo_delete_all",
            Op::MemoDelete {
                memo: 7,
                keep_items: false,
            },
        ),
        (
            "memo_delete_keep",
            Op::MemoDelete {
                memo: 7,
                keep_items: true,
            },
        ),
        (
            "zone_reread",
            Op::ZoneReread {
                id: 1_000,
                zone: "Europe/Berlin".to_owned(),
                items: rereads(),
            },
        ),
        (
            "zone_reread_none",
            Op::ZoneReread {
                id: 1,
                zone: "UTC".to_owned(),
                items: vec![],
            },
        ),
        (
            "zone_undo",
            Op::ZoneUndo {
                id: 1_000,
                items: rereads(),
            },
        ),
        (
            "link_set",
            Op::LinkSet {
                c: 2,
                e: epoch(0xdead_beef),
                rows: link_rows(),
            },
        ),
        (
            "link_set_empty",
            Op::LinkSet {
                c: 1,
                e: epoch(1),
                rows: vec![],
            },
        ),
        (
            "link_drop_all",
            Op::LinkDrop {
                c: 1,
                e: epoch(2),
                list: None,
            },
        ),
        (
            "link_drop_list",
            Op::LinkDrop {
                c: 2,
                e: epoch(2),
                list: Some("list \"A\"".to_owned()),
            },
        ),
        (
            "link_gone_ids",
            Op::LinkGone {
                c: 1,
                ids: vec!["a".to_owned(), "b".to_owned()],
                occ: vec![],
                renew: vec![],
            },
        ),
        (
            "link_gone_full",
            Op::LinkGone {
                c: 2,
                ids: vec![],
                occ: vec![ConfirmRow {
                    id: "s1".to_owned(),
                    o: "20261024".to_owned(),
                }],
                renew: vec![
                    RenewRow {
                        id: "r1".to_owned(),
                        v: "v2".to_owned(),
                        o: String::new(),
                    },
                    RenewRow {
                        id: "r2".to_owned(),
                        v: "v3".to_owned(),
                        o: "20261025".to_owned(),
                    },
                ],
            },
        ),
        (
            "conn_pending",
            Op::ConnPending {
                c: 2,
                e: epoch(3),
                task: 12,
            },
        ),
        (
            "conn_trim",
            Op::ConnTrim {
                c: 1,
                events: vec![1, 5, 9],
            },
        ),
        (
            "conn_trim_none",
            Op::ConnTrim {
                c: 1,
                events: vec![],
            },
        ),
        (
            "import_empty",
            Op::Import {
                from: "Nota".to_owned(),
                same: true,
                projects: Packed::new(),
                tags: Packed::new(),
                tasks: Packed::new(),
                events: Packed::new(),
                questions: Packed::new(),
            },
        ),
        (
            "import_full",
            Op::Import {
                from: WORDS.to_owned(),
                same: false,
                projects: packed(&[project(3, "Home", 2)]),
                tags: packed(&[tag(3, "calls"), tag(4, "x")]),
                tasks: packed(&[full_task(RuleRow::Days(1)), task(6, "Plain", 3)]),
                events: packed(&[full_event(), event(8, "Lunch")]),
                questions: packed(&questions()),
            },
        ),
        (
            "import_tasks_only",
            Op::Import {
                from: String::new(),
                same: false,
                projects: Packed::new(),
                tags: Packed::new(),
                tasks: packed(&[task(6, "Plain", 3)]),
                events: Packed::new(),
                questions: Packed::new(),
            },
        ),
    ];
    for (n, (name, op)) in ops.into_iter().enumerate() {
        let src = [None, Some(Src::Page), Some(Src::Voice)][n % 3];
        let mut r = at(10 + n as u64, op);
        r.src = src;
        v.push((name, r));
    }
    v
}

fn golden(text: &'static str) -> Vec<(&'static str, &'static str)> {
    text.lines()
        .map(|l| l.split_once(' ').expect("name and json"))
        .collect()
}

#[test]
fn every_operation_has_a_case_and_every_case_a_golden_line() {
    let cases = cases();
    for name in ALL {
        assert!(
            cases.iter().any(|(_, r)| r.op.name() == name),
            "no case for {name}"
        );
    }
    for (_, r) in &cases {
        assert!(ALL.contains(&r.op.name()), "{} is not in ALL", r.op.name());
    }
    let names: Vec<&str> = cases.iter().map(|(n, _)| *n).collect();
    let lines: Vec<&str> = golden(WRITTEN).iter().map(|(n, _)| *n).collect();
    assert_eq!(names, lines);
}

#[test]
fn every_record_is_written_as_its_golden_bytes() {
    let lines = golden(WRITTEN);
    for ((name, record), (_, json)) in cases().iter().zip(lines) {
        assert_eq!(serde_json::to_string(record).unwrap(), json, "{name}");
    }
}

#[test]
fn every_golden_line_reads_back_to_its_record() {
    let lines = golden(WRITTEN);
    for ((name, record), (_, json)) in cases().into_iter().zip(lines) {
        let read: Record = serde_json::from_str(json).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(read, record, "{name}");
    }
}

#[test]
fn a_golden_line_is_a_card_line_with_its_checksum() {
    for ((name, record), (_, json)) in cases().into_iter().zip(golden(WRITTEN)) {
        let line = encode_record(&record).unwrap();
        assert_eq!(line, seal(json), "{name}");
        assert_eq!(decode_record(&line).unwrap(), record, "{name}");
    }
}

/// Keys of a golden line in the order `order` puts them (the values stay as they are written).
type Pairs = Vec<(String, Value)>;
type Order = fn(&mut Pairs);

fn reordered(json: &str, order: impl Fn(&mut Pairs)) -> String {
    let Value::Object(map) = serde_json::from_str::<Value>(json).unwrap() else {
        panic!("a record is an object");
    };
    let mut pairs: Pairs = map.into_iter().collect();
    order(&mut pairs);
    let fields: Vec<String> = pairs
        .iter()
        .map(|(k, v)| format!("{}:{}", Value::String(k.clone()), v))
        .collect();
    format!("{{{}}}", fields.join(","))
}

#[test]
fn a_record_reads_with_its_keys_in_any_order() {
    let orders: [(&str, Order); 3] = [
        ("sorted", |p| p.sort_by(|a, b| a.0.cmp(&b.0))),
        ("reversed", |p| p.sort_by(|a, b| b.0.cmp(&a.0))),
        ("tag last", |p| {
            p.sort_by_key(|(k, _)| k == "op");
        }),
    ];
    for ((name, record), (_, json)) in cases().into_iter().zip(golden(WRITTEN)) {
        for (how, order) in &orders {
            let text = reordered(json, order);
            let read: Record =
                serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name} {how}: {e}"));
            assert_eq!(read, record, "{name} {how}");
        }
    }
}

#[test]
fn a_record_reads_past_fields_it_does_not_know() {
    for ((name, record), (_, json)) in cases().into_iter().zip(golden(WRITTEN)) {
        let rest = json.strip_prefix('{').unwrap();
        let extra = r#""future":{"a":[1,2,{"b":null}],"c":"x\"y"},"#;
        for text in [
            format!("{{{extra}{rest}"),
            format!(
                "{{{}",
                rest.replacen(r#""op":"#, &format!("{extra}\"op\":"), 1)
            ),
            format!(
                "{},\"later\":[true,1.5e3]}}",
                json.strip_suffix('}').unwrap()
            ),
        ] {
            let read: Record =
                serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}: {text}"));
            assert_eq!(read, record, "{name}");
        }
    }
}

#[test]
fn a_record_reads_with_spaces_between_its_tokens() {
    for ((name, record), (_, json)) in cases().into_iter().zip(golden(WRITTEN)) {
        let Value::Object(_) = serde_json::from_str::<Value>(json).unwrap() else {
            panic!();
        };
        let spaced =
            serde_json::to_string_pretty(&serde_json::from_str::<Value>(json).unwrap()).unwrap();
        // a pretty text sorts the keys: the read is order-free
        let read: Record = serde_json::from_str(&spaced).unwrap();
        assert_eq!(read, record, "{name}");
    }
}

#[test]
fn lines_that_are_not_what_we_write_read_as_they_always_did() {
    let mut seen = 0;
    for line in READ.lines() {
        let mut parts = line.split('\t');
        let (name, input, result) = (
            parts.next().unwrap(),
            parts.next().unwrap(),
            parts.next().unwrap(),
        );
        assert!(parts.next().is_none(), "{name}");
        let got = match serde_json::from_str::<Record>(input) {
            Ok(record) => serde_json::to_string(&record).unwrap(),
            Err(_) => "error".to_owned(),
        };
        assert_eq!(got, result, "{name}");
        seen += 1;
    }
    assert!(seen > 100, "{seen} read cases");
}

#[test]
fn a_task_row_reads_the_same_with_every_optional_field_given_as_null() {
    let text = r#"{"seq":1,"at":2,"op":"task.set","task":{"id":1,"title":"t","description":"","project_id":1,"labels":[],"priority":0,"due_date":null,"due_time":null,"zone":null,"date_phrase":"","date_origin":"unknown","reminders":[],"done":false,"done_at":null,"series":null,"source":"page","created":1,"changed":1,"remote_id":"","link":null}}"#;
    let read: Record = serde_json::from_str(text).unwrap();
    let mut row = task(1, "t", 1);
    row.created = 1;
    row.changed = 1;
    assert_eq!(read, rec(1, 2, Op::TaskSet { task: row }));
}

#[test]
fn an_unknown_field_may_nest_a_hundred_levels() {
    let nested = |depth: usize| {
        format!(
            r#"{{"seq":1,"at":2,"op":"task.delete","id":3,"future":{}{}}}"#,
            "[".repeat(depth),
            "]".repeat(depth)
        )
    };
    assert!(serde_json::from_str::<Record>(&nested(100)).is_ok());
}

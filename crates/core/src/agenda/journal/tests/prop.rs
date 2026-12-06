// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Random operation sequences: the fold of the records is the live agenda, from a snapshot taken
//! anywhere, and every record and snapshot round-trips.

use proptest::prelude::*;

use super::fixture::{
    canon, commit, done_change, epoch, event, link, memo, project, question, reminder_at,
    reminder_before, tag, task,
};
use crate::agenda::journal::{
    apply, decode_record, encode_record, fold, read_snapshot, validate, ChangeKindRow, ChangeRow,
    ConfirmRow, EndRow, FieldsRow, ItemRow, MoreRow, Op, Outcome, Record, ReminderAddRow,
    ReminderStateRow, RenewRow, RereadRow, RuleRow, SeriesRow, SourceRow, TaskRow, WholeRow,
    ZonesRow,
};
use crate::agenda::model::{Agenda, Fields, ReminderSpec, TaskId};
use crate::connect::Slot;

#[derive(Debug, Clone, Copy)]
pub(super) struct Step {
    kind: u8,
    a: u32,
    b: u32,
    c: u32,
}

pub(super) fn steps() -> impl Strategy<Value = Vec<Step>> {
    prop::collection::vec(
        (0u8..38, any::<u32>(), any::<u32>(), any::<u32>()).prop_map(|(kind, a, b, c)| Step {
            kind,
            a,
            b,
            c,
        }),
        1..70,
    )
}

/// The raw id at position `n` (wrapping) of a table, or one that is not there.
fn pick(ids: impl Iterator<Item = u32>, n: u32) -> u32 {
    let ids: Vec<u32> = ids.collect();
    match ids.len() {
        0 => 999,
        len => ids[n as usize % len],
    }
}

fn date(a: u32, b: u32) -> String {
    format!("2026-{:02}-{:02}", 1 + b % 12, 1 + a % 28)
}

fn rich_task(a: &Agenda, s: Step) -> crate::agenda::journal::TaskRow {
    let project = pick(a.projects().map(|p| p.id.get()), s.a);
    let mut t = task(a.next_ids().task, &format!("task {}", s.a % 100), project);
    t.body.labels = [s.b, s.c]
        .iter()
        .map(|n| pick(a.tags().map(|t| t.id.get()), *n))
        .filter(|id| *id != 999)
        .fold(Vec::new(), |mut all, id| {
            if !all.contains(&id) {
                all.push(id);
            }
            all
        });
    t.body.priority = (s.b % 6) as u8;
    if s.c % 3 != 0 {
        t.body.due_date = Some(date(s.a, s.b));
        t.body.due_time = (s.c % 2 == 0).then(|| "09:30".to_owned());
        t.body.zone = Some(if s.a % 2 == 0 { "Europe/Berlin" } else { "UTC" }.to_owned());
    }
    if s.c % 4 == 0 {
        t.body.reminders = vec![
            reminder_before(s.b % 120),
            reminder_at(&date(s.b, s.c), "07:45"),
        ];
    }
    if s.c % 5 == 0 {
        t.series = Some(SeriesRow {
            id: 1 + s.a % 9,
            rule: RuleRow::Weeks {
                n: 1,
                weekdays: vec![(s.b % 7) as u8],
            },
        });
    }
    if s.b % 7 == 0 {
        t.source = SourceRow::Memo(1 + s.a % 5);
    }
    t
}

/// The operation a step stands for, from the agenda as it is; some are meant to be refused.
fn op_of(a: &Agenda, s: Step) -> Op {
    let task_id = pick(a.tasks().map(|t| t.id.get()), s.a);
    let memo_no = 1 + s.a % 5;
    match s.kind {
        0..=3 => Op::TaskSet {
            task: rich_task(a, s),
        },
        4 => {
            let mut t = rich_task(a, s);
            t.id = task_id;
            Op::TaskSet { task: t }
        }
        5 | 6 => Op::TaskDone {
            id: task_id,
            done: s.b % 2 == 0,
            done_at: (s.c % 3 != 0).then_some(1000 + i64::from(s.c % 500)),
        },
        7 => Op::TaskDelete { id: task_id },
        8 | 9 => {
            let mut e = event(a.next_ids().event, &format!("event {}", s.a % 100));
            e.end = match s.b % 3 {
                0 => EndRow::Point,
                1 => EndRow::Length(15 + s.c % 200),
                _ => EndRow::Until {
                    date: date(s.b, s.a),
                    time: None,
                },
            };
            if s.c % 4 == 0 {
                (e.start_date, e.start_time, e.zone) = (None, None, None);
                e.end = EndRow::Point;
            }
            e.people = vec!["Ana".to_owned(); (s.b % 3) as usize];
            Op::EventSet { event: e }
        }
        10 => Op::EventDelete {
            id: pick(a.events().map(|e| e.id.get()), s.a),
        },
        11 | 12 => {
            let existing = s.c % 2 == 0;
            let id = if existing {
                pick(a.projects().map(|p| p.id.get()), s.b)
            } else {
                a.next_ids().project
            };
            Op::ProjectSet {
                project: project(id, &format!("Project {}", s.a % 6), s.b % 50),
            }
        }
        13 => Op::ProjectMerge {
            from: pick(a.projects().map(|p| p.id.get()), s.a),
            into: pick(a.projects().map(|p| p.id.get()), s.b),
            alias: s.c % 2 == 0,
        },
        14 => Op::ProjectDelete {
            id: pick(a.projects().map(|p| p.id.get()), s.a),
        },
        15 => Op::TagSet {
            tag: tag(
                if s.c % 3 == 0 {
                    pick(a.tags().map(|t| t.id.get()), s.b)
                } else {
                    a.next_ids().tag
                },
                &format!("tag {}", s.a % 6),
            ),
        },
        16 => Op::TagMerge {
            from: pick(a.tags().map(|t| t.id.get()), s.a),
            into: pick(a.tags().map(|t| t.id.get()), s.b),
        },
        17 => Op::TagDelete {
            id: pick(a.tags().map(|t| t.id.get()), s.a),
        },
        18 | 19 => commit_of(a, s, memo_no),
        20 => Op::QuestionDrop {
            id: pick(a.questions().map(|q| q.id.get()), s.a),
            note: if s.b % 2 == 0 {
                "dropped".to_owned()
            } else {
                String::new()
            },
        },
        21 => {
            let outcome = Outcome {
                tasks: vec![{
                    let mut t = task(a.next_ids().task, "from an answer", 1);
                    t.source = SourceRow::Memo(memo_no);
                    t
                }],
                notes: vec!["answered".to_owned()],
                ..Outcome::default()
            };
            let id = pick(a.questions().map(|q| q.id.get()), s.a);
            if s.b % 2 == 0 {
                let mut outcome = outcome;
                if s.c % 3 == 0 {
                    outcome.reminders = vec![ReminderAddRow {
                        item: ItemRow::Task(task_id),
                        reminder: reminder_at(&date(s.b, s.c), "08:15"),
                        stamp: i64::from(s.a % 9000),
                    }];
                }
                Op::QuestionAnswer { id, outcome }
            } else {
                Op::QuestionYes { id, outcome }
            }
        }
        22 => {
            if s.b % 2 == 0 {
                Op::ChangeUndo {
                    id: pick(a.changes().map(|c| c.id.get()), s.a),
                }
            } else {
                Op::Reminder {
                    item: ItemRow::Task(task_id),
                    index: (s.c % 3) as u16,
                    state: match s.c % 4 {
                        0 => ReminderStateRow::Alerted,
                        1 => ReminderStateRow::Snoozed(i64::from(s.a % 5000)),
                        2 => ReminderStateRow::Dismissed,
                        _ => ReminderStateRow::Missed,
                    },
                }
            }
        }
        24 => Op::QuestionTie {
            id: pick(a.questions().map(|q| q.id.get()), s.a),
            answer: 1 + s.b % 40,
        },
        25 | 26 => new_series_of(a, s),
        27 => change_series_of(a, s),
        28 | 29 => reread_of(a, task_id, s.b % 2 == 0),
        30 | 31 => {
            let mut t = rich_task(a, s);
            if s.b % 3 != 0 {
                t.id = task_id;
            }
            t.link = Some(link(
                2,
                1 + s.c % 2,
                &format!("t-{}", s.a % 20),
                i64::from(s.b % 900),
            ));
            Op::TaskSet { task: t }
        }
        32 => {
            let mut e = event(pick(a.events().map(|e| e.id.get()), s.a), "linked");
            if s.b % 4 == 0 {
                e.id = a.next_ids().event;
            }
            let mut l = link(
                1,
                1 + s.c % 2,
                &format!("e-{}", s.a % 20),
                i64::from(s.b % 900),
            );
            l.h = format!("/cal/e-{}.ics", s.a % 20);
            l.o = if s.c % 5 == 0 {
                "20261027T090000Z".to_owned()
            } else {
                String::new()
            };
            e.link = Some(l);
            Op::EventSet { event: e }
        }
        33 => {
            let mut p = project(
                pick(a.projects().map(|p| p.id.get()), s.a),
                "Synced",
                s.b % 50,
            );
            if s.c % 3 == 0 {
                p.id = a.next_ids().project;
            }
            p.link = Some(link(2, 1 + s.c % 2, &format!("list-{}", s.b % 4), 0));
            Op::ProjectSet { project: p }
        }
        34 => link_set_of(a, s),
        35 => Op::LinkDrop {
            c: 1 + (s.b % 2) as u8,
            e: epoch(1 + s.c % 2),
            list: (s.a % 3 == 0).then(|| format!("list-{}", s.b % 4)),
        },
        36 => match s.b % 3 {
            0 => Op::ConnPending {
                c: 2,
                e: epoch(1 + s.c % 2),
                task: task_id,
            },
            1 => Op::LinkGone {
                c: 1 + (s.c % 2) as u8,
                ids: vec![format!("t-{}", s.a % 20)],
                occ: (s.a % 4 == 0)
                    .then(|| ConfirmRow {
                        id: format!("t-{}", s.a % 20),
                        o: "occ-1".to_owned(),
                    })
                    .into_iter()
                    .collect(),
                renew: (s.a % 3 == 0)
                    .then(|| RenewRow {
                        id: format!("t-{}", s.a % 20),
                        v: "v-renewed".to_owned(),
                        o: String::new(),
                    })
                    .into_iter()
                    .collect(),
            },
            _ => Op::ConnTrim {
                c: 1,
                events: vec![pick(a.events().map(|e| e.id.get()), s.a)],
            },
        },
        37 => Op::TaskDelete { id: task_id },
        _ => Op::MemoDelete {
            memo: pick(a.memos().map(|m| m.memo.number()), s.a),
            keep_items: s.b % 2 == 0,
        },
    }
}

/// A `link.set` for a task, an event or a project, with the slot that fits it (now and then a row
/// that does not, which both `validate` and `apply` must refuse alike).
fn link_set_of(a: &Agenda, s: Step) -> Op {
    use crate::agenda::journal::{LinkSetRow, SubjectRow};
    let (subject, slot) = match s.b % 3 {
        0 => (
            SubjectRow::Task(pick(a.tasks().map(|t| t.id.get()), s.a)),
            Slot::Task,
        ),
        1 => (
            SubjectRow::Event(pick(a.events().map(|e| e.id.get()), s.a)),
            Slot::Cal,
        ),
        _ => (
            SubjectRow::Project(pick(a.projects().map(|p| p.id.get()), s.a)),
            Slot::Task,
        ),
    };
    let c = if s.c % 11 == 0 { slot.other() } else { slot };
    Op::LinkSet {
        c: c.number(),
        e: epoch(1 + s.c % 2),
        rows: vec![LinkSetRow {
            subject,
            id: format!("x-{}", s.a % 20),
            v: format!("v{}", s.c % 7),
            ds: i64::from(s.a % 800),
            h: String::new(),
            o: String::new(),
        }],
    }
}

/// The zone names of task `target` moved to Tokyo (`back` false) or from Tokyo to Berlin: the
/// places that hold the name the row says. A task that is not there gives a record to refuse.
fn reread_of(a: &Agenda, target: u32, back: bool) -> Op {
    let (from, to) = if back {
        ("Asia/Tokyo", "Europe/Berlin")
    } else {
        ("Europe/Berlin", "Asia/Tokyo")
    };
    let mut row = RereadRow {
        item: ItemRow::Task(target),
        before: ZonesRow::default(),
        after: ZonesRow::default(),
    };
    if let Some(t) = TaskId::new(target).and_then(|id| a.task(id)) {
        if t.body.due.is_some_and(|d| a.zone(d.zone) == from) {
            row.before.when = Some(from.to_owned());
            row.after.when = Some(to.to_owned());
        }
        for (i, r) in a.reminders(t.body.reminders).iter().enumerate() {
            if matches!(r.spec, ReminderSpec::At { zone, .. } if a.zone(zone) == from) {
                row.before.reminders.push((i as u16, from.to_owned()));
                row.after.reminders.push((i as u16, to.to_owned()));
            }
        }
    }
    if back {
        Op::ZoneUndo {
            id: 7,
            items: vec![row],
        }
    } else {
        Op::ZoneReread {
            id: 7,
            zone: to.to_owned(),
            items: vec![row],
        }
    }
}

/// A series of one to four instances; one in five is broken (a row of another series).
fn new_series_of(a: &Agenda, s: Step) -> Op {
    let next = a.next_ids();
    let series = SeriesRow {
        id: next.series,
        rule: RuleRow::Days(1 + (s.a % 9) as u16),
    };
    let mut tasks: Vec<TaskRow> = (0..1 + s.b % 4)
        .map(|k| {
            let mut t = rich_task(a, s);
            t.id = next.task + k;
            t.series = Some(series.clone());
            t.body.due_date = Some(date(s.a + k, s.b));
            t.body.zone = Some("UTC".to_owned());
            t
        })
        .collect();
    if s.c % 5 == 0 {
        if let Some(last) = tasks.last_mut() {
            last.series = Some(SeriesRow {
                id: series.id + 1,
                ..series
            });
        }
    }
    Op::SeriesSet {
        tasks,
        delete: Vec::new(),
    }
}

/// A member of some series renamed, and sometimes up to two others of its series ended.
fn change_series_of(a: &Agenda, s: Step) -> Op {
    let members: Vec<_> = a.tasks().filter(|t| t.series.is_some()).collect();
    let Some(first) = members.get(s.a as usize % members.len().max(1)) else {
        return Op::SeriesSet {
            tasks: Vec::new(),
            delete: Vec::new(),
        };
    };
    let id = first.series.map(|x| x.id);
    let mut row = TaskRow::of(a, first);
    row.body.title = format!("changed {}", s.b % 50);
    let delete = members
        .iter()
        .filter(|t| t.series.map(|x| x.id) == id && t.id != first.id && s.c % 2 == 0)
        .take(2)
        .map(|t| t.id.get())
        .collect();
    Op::SeriesSet {
        tasks: if s.b % 3 == 0 { Vec::new() } else { vec![row] },
        delete,
    }
}

/// A voice delete of task `target`, with the whole task as it is now (none where it is not there).
fn delete_change(a: &Agenda, id: u32, memo_no: u32, target: u32) -> Option<ChangeRow> {
    let held = a.task(TaskId::new(target)?)?;
    Some(ChangeRow {
        id,
        memo: memo_no,
        kind: ChangeKindRow::Delete,
        item: ItemRow::Task(target),
        title: "deleted".to_owned(),
        phrase: "that one".to_owned(),
        before: FieldsRow::Whole(Box::new(WholeRow::Task(TaskRow::of(a, held)))),
        after: FieldsRow::Gone(true),
        at: 300,
        stamp: 300,
        undone: false,
        more: Vec::new(),
    })
}

/// A change over a second task as well ("both"): a delete of the two or a `done` of the two, the
/// second one chosen by `s.b` (it can be the first again: that record is refused).
fn several_change(a: &Agenda, id: u32, memo_no: u32, first: u32, s: Step) -> Option<ChangeRow> {
    let second = pick(a.tasks().map(|t| t.id.get()), s.b);
    let mut row = if s.c % 4 == 0 {
        delete_change(a, id, memo_no, first)?
    } else {
        done_change(id, memo_no, first)
    };
    let (before, after) = if s.c % 4 == 0 {
        let held = a.task(TaskId::new(second)?)?;
        (
            FieldsRow::Whole(Box::new(WholeRow::Task(TaskRow::of(a, held)))),
            FieldsRow::Gone(true),
        )
    } else {
        (
            FieldsRow::Done {
                done: false,
                done_at: None,
            },
            FieldsRow::Done {
                done: true,
                done_at: Some(300),
            },
        )
    };
    row.more = vec![MoreRow {
        item: ItemRow::Task(second),
        before,
        after,
        stamp: 300,
    }];
    Some(row)
}

fn commit_of(a: &Agenda, s: Step, memo_no: u32) -> Op {
    let next = a.next_ids();
    let mut made = task(next.task, "memo task", 1);
    made.source = SourceRow::Memo(memo_no);
    let mut outcome = Outcome {
        tasks: vec![made],
        ..Outcome::default()
    };
    let mut result = memo(memo_no);
    result.tasks = vec![next.task];
    if s.b % 2 == 0 {
        let mut e = event(next.event, "memo event");
        e.source = SourceRow::Memo(memo_no);
        outcome.events = vec![e];
        result.events = vec![next.event];
    }
    if s.c % 2 == 0 {
        let target = pick(a.tasks().map(|t| t.id.get()), s.a);
        let several = (s.a % 3 == 0)
            .then(|| several_change(a, next.change, memo_no, target, s))
            .flatten();
        outcome.changes = vec![match several {
            Some(row) => row,
            None => match delete_change(a, next.change, memo_no, target) {
                Some(delete) if s.c % 4 == 0 => delete,
                _ => done_change(next.change, memo_no, target),
            },
        }];
        result.changes = vec![next.change];
    }
    if s.c % 3 == 0 {
        outcome.questions = vec![question(next.question, memo_no)];
    }
    if s.a % 4 == 0 {
        outcome.projects = vec![project(next.project, &format!("From memo {}", s.b % 4), 9)];
        outcome.tags = vec![tag(next.tag, &format!("memo tag {}", s.b % 4))];
        result.projects = vec![next.project];
        result.labels = vec![next.tag];
    }
    commit(result, outcome)
}

/// Everything a sequence leaves: the records that applied and the agenda's text after each.
pub(super) struct Run {
    pub(super) live: Agenda,
    pub(super) records: Vec<Record>,
    /// `texts[k]` is the agenda after the first `k` records.
    pub(super) texts: Vec<String>,
}

pub(super) fn run(steps: &[Step]) -> Run {
    let mut live = Agenda::new();
    let mut records = Vec::new();
    let mut texts = vec![canon(&live, 0)];
    for (i, s) in steps.iter().enumerate() {
        let record = Record {
            src: None,
            cmd: None,
            seq: records.len() as u64 + 1,
            at: 1000 + i as i64,
            op: op_of(&live, *s),
        };
        let before = canon(&live, 0);
        let checked = validate(&live, &record);
        let applied = apply(&mut live, &record);
        assert_eq!(checked, applied, "validate and apply agree on {record:?}");
        if applied.is_ok() {
            records.push(record);
            texts.push(canon(&live, records.len() as u64));
        } else {
            assert_eq!(
                canon(&live, 0),
                before,
                "a refused record changed the agenda"
            );
        }
        assert_whole(&live);
    }
    Run {
        live,
        records,
        texts,
    }
}

/// What the operations promise to keep true after every record.
fn assert_whole(a: &Agenda) {
    let next = a.next_ids();
    for t in a.tasks() {
        assert!(
            a.project(t.body.project).is_some(),
            "a task's project is there"
        );
        assert!(
            a.ids(t.body.tags).all(|g| a.tag(g).is_some()),
            "a task's tags are there"
        );
        assert!(t.id.get() < next.task);
        assert!(
            t.series.is_none_or(|s| s.id.get() < next.series),
            "series ids stay used"
        );
    }
    assert!(a.events().all(|e| e.id.get() < next.event));
    assert!(a.projects().all(|p| p.id.get() < next.project));
    assert!(a.tags().all(|t| t.id.get() < next.tag));
    assert!(a.questions().all(|q| q.id.get() < next.question));
    assert!(a.changes().all(|c| c.id.get() < next.change));
    assert!(
        a.changes()
            .all(|c| (c.before == Fields::Whole) == a.kept(c.id).is_some()),
        "a delete's record and what it kept go together"
    );
    for c in a.changes() {
        for p in a.parts(c.id) {
            assert_eq!(
                p.before == Fields::Whole,
                a.kept_leg(c.id, p.index).is_some(),
                "a delete's further items and what they kept go together"
            );
            assert_eq!(p.before == Fields::Whole, c.before == Fields::Whole);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(160))]

    #[test]
    fn the_fold_of_the_records_is_the_live_agenda_from_any_snapshot(steps in steps(), split in any::<u32>()) {
        let run = run(&steps);
        let n = run.records.len();
        let k = split as usize % (n + 1);
        let lines: Vec<Record> = run
            .records
            .iter()
            .map(|r| decode_record(&encode_record(r).unwrap()).unwrap())
            .collect();
        prop_assert_eq!(&lines, &run.records);
        let snapshot = read_snapshot(&run.texts[k]).unwrap();
        prop_assert_eq!(snapshot.seq, k as u64);
        let folded = fold(snapshot, lines);
        prop_assert_eq!((folded.stale, folded.applied, folded.rejected), (k, n - k, 0));
        prop_assert_eq!(canon(&folded.agenda, n as u64), run.texts[n].clone());
        prop_assert_eq!(canon(&run.live, n as u64), run.texts[n].clone());
    }

    #[test]
    fn a_snapshot_of_the_result_round_trips_and_survives_compaction(steps in steps()) {
        let mut run = run(&steps);
        let n = run.records.len() as u64;
        let text = canon(&run.live, n);
        let read = read_snapshot(&text).unwrap();
        prop_assert_eq!(canon(&read.agenda, n), text.clone());
        prop_assert_eq!(read.agenda.next_ids(), run.live.next_ids());
        run.live.compact();
        prop_assert_eq!(canon(&run.live, n), text);
    }
}

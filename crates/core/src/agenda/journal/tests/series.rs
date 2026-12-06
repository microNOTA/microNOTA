// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `series.set` operation: what it
//! validates, that it is all of it or none, that it survives its line, the snapshot and the fold,
//! and that a card written before it loads unchanged.

use super::fixture::{canon, put, rec, rich, rich_records, task};
use crate::agenda::journal::{
    apply, decode_record, encode_record, fold, read_snapshot, validate, Error, Op, Record, RuleRow,
    SeriesRow, Snapshot, TaskRow,
};
use crate::agenda::model::{Agenda, Error as Model, Kind, TaskId};
use crate::params::P_CAPACITY;

const OLD_JOURNAL: &str = include_str!("before_series_op/LOG.JSL");
const OLD_SNAPSHOT: &str = include_str!("before_series_op/BASE.JSL");
const OLD_RESULT: &str = include_str!("before_series_op/AFTER.SNAP");

fn series(id: u32) -> SeriesRow {
    SeriesRow {
        id,
        rule: RuleRow::Days(7),
    }
}

fn instance(id: u32, of: u32, date: &str) -> TaskRow {
    let mut row = task(id, "Water the plants", 1);
    row.series = Some(series(of));
    row.body.due_date = Some(date.to_owned());
    row.body.zone = Some("UTC".to_owned());
    row
}

fn weekly(a: &mut Agenda, seq: u64) {
    let tasks = vec![
        instance(1, 1, "2026-11-02"),
        instance(2, 1, "2026-11-09"),
        instance(3, 1, "2026-11-16"),
    ];
    put(
        a,
        seq,
        500,
        Op::SeriesSet {
            tasks,
            delete: Vec::new(),
        },
    );
}

fn refused(a: &mut Agenda, op: Op) -> Error {
    let before = canon(a, 0);
    let record = rec(9, 600, op);
    let err = apply(a, &record).expect_err("the record is refused");
    assert_eq!(validate(a, &record), Err(err));
    assert_eq!(
        canon(a, 0),
        before,
        "a refused record leaves nothing behind"
    );
    err
}

fn id(n: u32) -> TaskId {
    TaskId::new(n).unwrap()
}

#[test]
fn a_series_record_makes_all_its_instances_and_keeps_the_series_id_used() {
    let mut a = Agenda::new();
    weekly(&mut a, 1);
    assert_eq!(a.tasks().count(), 3);
    assert_eq!(a.next_ids().task, 4);
    assert_eq!(a.next_ids().series, 2, "a series id is never used twice");
    let line = encode_record(&rec(
        1,
        500,
        Op::SeriesSet {
            tasks: vec![instance(1, 1, "2026-11-02")],
            delete: vec![],
        },
    ))
    .unwrap();
    assert!(line.starts_with(r#"{"seq":1,"at":500,"op":"series.set","tasks":[{"id":1,"#));
    assert!(!line.contains("delete"), "an empty list is not written");
}

#[test]
fn a_series_record_replaces_its_instances_and_removes_the_ones_it_names() {
    let mut a = Agenda::new();
    weekly(&mut a, 1);
    let mut renamed = instance(2, 1, "2026-11-09");
    renamed.body.title = "Water the herbs".to_owned();
    renamed.changed = 700;
    let fourth = instance(4, 1, "2026-11-23");
    put(
        &mut a,
        2,
        700,
        Op::SeriesSet {
            tasks: vec![renamed, fourth],
            delete: vec![3],
        },
    );
    let titles: Vec<(u32, String)> = a
        .tasks()
        .map(|t| (t.id.get(), a.text(t.body.title).to_owned()))
        .collect();
    assert_eq!(
        titles,
        [
            (1, "Water the plants".to_owned()),
            (2, "Water the herbs".to_owned()),
            (4, "Water the plants".to_owned())
        ]
    );
    assert_eq!(a.task(id(2)).map(|t| t.changed.get()), Some(700));
}

#[test]
fn a_series_ended_by_deleting_only_is_a_record_without_rows() {
    let mut a = Agenda::new();
    weekly(&mut a, 1);
    put(
        &mut a,
        2,
        700,
        Op::SeriesSet {
            tasks: Vec::new(),
            delete: vec![2, 3],
        },
    );
    assert_eq!(a.tasks().map(|t| t.id.get()).collect::<Vec<_>>(), [1]);
    let line = encode_record(&rec(
        2,
        700,
        Op::SeriesSet {
            tasks: Vec::new(),
            delete: vec![2, 3],
        },
    ))
    .unwrap();
    assert!(line.contains(r#""tasks":[],"delete":[2,3]"#));
}

#[test]
fn a_series_record_that_does_not_hold_together_is_refused_whole() {
    let mut a = Agenda::new();
    weekly(&mut a, 1);
    put(
        &mut a,
        2,
        510,
        Op::TaskSet {
            task: task(4, "A single task", 1),
        },
    );
    let other = |row: TaskRow| Op::SeriesSet {
        tasks: vec![row],
        delete: Vec::new(),
    };

    let empty = Op::SeriesSet {
        tasks: Vec::new(),
        delete: Vec::new(),
    };
    assert_eq!(refused(&mut a, empty), Error::Bad, "nothing at all");

    let mut mixed = instance(5, 1, "2026-11-30");
    mixed.series = Some(series(2));
    let both = Op::SeriesSet {
        tasks: vec![instance(1, 1, "2026-11-02"), mixed],
        delete: vec![],
    };
    assert_eq!(
        refused(&mut a, both),
        Error::Bad,
        "two series in one record"
    );

    let mut other_rule = instance(5, 1, "2026-11-30");
    other_rule.series = Some(SeriesRow {
        id: 1,
        rule: RuleRow::Days(3),
    });
    let rules = Op::SeriesSet {
        tasks: vec![instance(1, 1, "2026-11-02"), other_rule],
        delete: vec![],
    };
    assert_eq!(refused(&mut a, rules), Error::Bad, "one rule for all of it");

    let single = instance(4, 1, "2026-12-01");
    assert_eq!(
        refused(&mut a, other(single)),
        Error::Bad,
        "a single task is not turned into an instance"
    );

    let foreign = instance(5, 2, "2026-12-01");
    let taken = Op::SeriesSet {
        tasks: vec![foreign, instance(1, 1, "2026-11-02")],
        delete: vec![],
    };
    assert_eq!(refused(&mut a, taken), Error::Bad);

    let mut unseries = instance(5, 1, "2026-12-01");
    unseries.series = None;
    assert_eq!(
        refused(&mut a, other(unseries)),
        Error::Bad,
        "a row without a series"
    );

    let twice = Op::SeriesSet {
        tasks: vec![instance(5, 1, "2026-12-01"), instance(5, 1, "2026-12-02")],
        delete: vec![],
    };
    assert_eq!(refused(&mut a, twice), Error::Bad, "an id twice");

    let removed_and_set = Op::SeriesSet {
        tasks: vec![instance(2, 1, "2026-11-09")],
        delete: vec![2],
    };
    assert_eq!(refused(&mut a, removed_and_set), Error::Bad);

    let not_member = Op::SeriesSet {
        tasks: vec![instance(5, 1, "2026-12-01")],
        delete: vec![4],
    };
    assert_eq!(
        refused(&mut a, not_member),
        Error::Bad,
        "a task of no series is not ended by a series record"
    );

    let not_there = Op::SeriesSet {
        tasks: vec![instance(5, 1, "2026-12-01")],
        delete: vec![77],
    };
    assert_eq!(refused(&mut a, not_there), Error::Agenda(Model::Missing));

    let mut nowhere = instance(5, 1, "2026-12-01");
    nowhere.body.project_id = 9;
    assert_eq!(
        refused(&mut a, other(nowhere)),
        Error::Agenda(Model::Missing),
        "its project is there"
    );

    let mut tagged = instance(5, 1, "2026-12-01");
    tagged.body.labels = vec![9];
    assert_eq!(
        refused(&mut a, other(tagged)),
        Error::Agenda(Model::Missing)
    );

    let mut bad_date = instance(5, 1, "2026-12-01");
    bad_date.body.due_date = Some("2026-13-01".to_owned());
    assert_eq!(refused(&mut a, other(bad_date)), Error::Bad);

    let mut bad_rule = instance(5, 2, "2026-12-01");
    bad_rule.series = Some(SeriesRow {
        id: 2,
        rule: RuleRow::Weeks {
            n: 1,
            weekdays: vec![9],
        },
    });
    assert_eq!(refused(&mut a, other(bad_rule)), Error::Bad);
}

#[test]
fn a_series_record_fits_the_list_once_its_deletes_are_gone() {
    let mut a = Agenda::new();
    let all = P_CAPACITY.tasks;
    for n in 1..=all - 2 {
        put(
            &mut a,
            u64::from(n),
            100,
            Op::TaskSet {
                task: task(n, "T", 1),
            },
        );
    }
    let last = all - 2;
    let three = Op::SeriesSet {
        tasks: (1..=3)
            .map(|k| instance(last + k, 1, "2026-11-02"))
            .collect(),
        delete: vec![],
    };
    assert_eq!(
        refused(&mut a, three),
        Error::Agenda(Model::Full(Kind::Task)),
        "three do not fit two places; none is made"
    );
    put(
        &mut a,
        9_000,
        100,
        Op::SeriesSet {
            tasks: vec![
                instance(last + 1, 1, "2026-11-02"),
                instance(last + 2, 1, "2026-11-09"),
            ],
            delete: vec![],
        },
    );
    assert_eq!(a.slots().tasks, 0);
}

#[test]
fn the_fold_and_the_snapshot_keep_a_series() {
    let mut renamed = instance(2, 1, "2026-11-09");
    renamed.body.title = "Water the herbs".to_owned();
    let records: Vec<Record> = [
        Op::SeriesSet {
            tasks: vec![
                instance(1, 1, "2026-11-02"),
                instance(2, 1, "2026-11-09"),
                instance(3, 1, "2026-11-16"),
            ],
            delete: vec![],
        },
        Op::SeriesSet {
            tasks: vec![renamed, instance(4, 1, "2026-11-23")],
            delete: vec![3],
        },
        Op::SeriesSet {
            tasks: vec![],
            delete: vec![4],
        },
    ]
    .into_iter()
    .enumerate()
    .map(|(i, op)| rec(i as u64 + 1, 500 + i as i64, op))
    .collect();
    let mut direct = Agenda::new();
    for r in &records {
        apply(&mut direct, r).unwrap();
    }
    let folded = fold(Snapshot::empty(), records.clone());
    assert_eq!((folded.applied, folded.rejected, folded.stale), (3, 0, 0));
    assert_eq!(canon(&folded.agenda, 3), canon(&direct, 3));
    for r in &records {
        let line = encode_record(r).unwrap();
        assert_eq!(
            decode_record(&line).as_ref(),
            Ok(r),
            "a record survives its line"
        );
    }

    let text = canon(&direct, 3);
    let read = read_snapshot(&text).unwrap();
    assert_eq!(canon(&read.agenda, 3), text, "compaction keeps the series");
    assert_eq!(read.agenda.next_ids().series, 2);
    let members: Vec<_> = read
        .agenda
        .tasks()
        .map(|t| (t.id.get(), t.series.map(|s| s.id.get())))
        .collect();
    assert_eq!(members, [(1, Some(1)), (2, Some(1))]);

    let tail = fold(
        read,
        [rec(
            4,
            900,
            Op::SeriesSet {
                tasks: vec![instance(5, 1, "2026-12-01")],
                delete: vec![],
            },
        )],
    );
    assert_eq!(tail.agenda.tasks().count(), 3);
}

#[test]
fn a_card_written_before_the_series_record_loads_unchanged() {
    let records: Vec<Record> = OLD_JOURNAL
        .lines()
        .map(|line| decode_record(line).expect("the old line still decodes"))
        .collect();
    assert_eq!(records.len(), rich_records().len());
    for (old, now) in records.iter().zip(rich_records()) {
        assert_eq!(*old, now, "the old line is the record the code writes now");
        assert_eq!(
            encode_record(old).unwrap(),
            format!(
                "{}\n",
                OLD_JOURNAL.lines().nth((old.seq - 1) as usize).unwrap()
            ),
            "and it is written byte for byte as before"
        );
    }
    let snapshot = read_snapshot(OLD_SNAPSHOT).expect("the old snapshot still reads");
    assert_eq!(snapshot.seq, 5);
    assert_eq!(
        canon(&snapshot.agenda, 5),
        OLD_SNAPSHOT,
        "and it is written byte for byte as before"
    );
    let folded = fold(snapshot, records);
    assert_eq!((folded.applied, folded.stale, folded.rejected), (5, 5, 0));
    assert_eq!(canon(&folded.agenda, folded.seq), OLD_RESULT);
    let (rich_agenda, seq) = rich();
    assert_eq!(canon(&rich_agenda, seq), OLD_RESULT);
}

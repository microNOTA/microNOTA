// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `zone.reread` and `zone.undo`: they move zone names and
//! nothing else, they are all of a record or none, they survive their line, the snapshot and the
//! fold, and a journal without them folds as it did.

use super::fixture::{canon, event, put, rec, rich, rich_records, task};
use crate::agenda::journal::{
    apply, decode_record, encode_record, fold, read_snapshot, snapshot_lines, validate, Error,
    ItemRow, Op, Record, ReminderRow, ReminderSpecRow, ReminderStateRow, RereadRow, Snapshot,
    WhenRow, ZonesRow,
};
use crate::agenda::model::{Agenda, Error as Model, ReminderSpec, TaskId};

fn utc_reminder(date: &str, time: &str) -> ReminderRow {
    ReminderRow {
        spec: ReminderSpecRow::At(WhenRow {
            date: date.to_owned(),
            time: Some(time.to_owned()),
            zone: "UTC".to_owned(),
        }),
        state: ReminderStateRow::Pending,
        o: false,
    }
}

/// Task 1 (a timed due date and two reminders) and event 1, all placed under `UTC`.
fn unzoned() -> Agenda {
    let mut a = Agenda::new();
    let mut t = task(1, "Send the invoice", 1);
    t.body.due_date = Some("2026-11-02".to_owned());
    t.body.due_time = Some("17:00".to_owned());
    t.body.zone = Some("UTC".to_owned());
    t.body.reminders = vec![
        super::fixture::reminder_before(30),
        utc_reminder("2026-11-02", "16:00"),
    ];
    put(&mut a, 1, 100, Op::TaskSet { task: t });
    let mut e = event(1, "Dentist");
    e.zone = Some("UTC".to_owned());
    put(&mut a, 2, 110, Op::EventSet { event: e });
    a
}

fn rows(to: &str, from: &str) -> Vec<RereadRow> {
    vec![
        RereadRow {
            item: ItemRow::Task(1),
            before: ZonesRow {
                when: Some(from.to_owned()),
                reminders: vec![(1, from.to_owned())],
            },
            after: ZonesRow {
                when: Some(to.to_owned()),
                reminders: vec![(1, to.to_owned())],
            },
        },
        RereadRow {
            item: ItemRow::Event(1),
            before: ZonesRow {
                when: Some(from.to_owned()),
                reminders: vec![],
            },
            after: ZonesRow {
                when: Some(to.to_owned()),
                reminders: vec![],
            },
        },
    ]
}

fn reread(items: Vec<RereadRow>) -> Op {
    Op::ZoneReread {
        id: 700,
        zone: "Europe/Berlin".to_owned(),
        items,
    }
}

fn refused(a: &mut Agenda, op: Op) -> Error {
    let before = canon(a, 0);
    let record = rec(9, 700, op);
    let err = apply(a, &record).expect_err("the record is refused");
    assert_eq!(validate(a, &record), Err(err));
    assert_eq!(
        canon(a, 0),
        before,
        "a refused record leaves nothing behind"
    );
    err
}

fn zone_of_task(a: &Agenda) -> &str {
    let due = a.task(TaskId::new(1).unwrap()).unwrap().body.due.unwrap();
    a.zone(due.zone)
}

#[test]
fn a_reread_moves_the_zone_names_and_keeps_every_date_time_and_stamp() {
    let mut a = unzoned();
    let before = canon(&a, 0);
    put(&mut a, 3, 700, reread(rows("Europe/Berlin", "UTC")));
    assert_eq!(zone_of_task(&a), "Europe/Berlin");
    let t = a.task(TaskId::new(1).unwrap()).unwrap();
    assert_eq!(t.changed.get(), 100, "the stamp stays: it is no edit");
    let list = a.reminders(t.body.reminders);
    assert!(matches!(list[0].spec, ReminderSpec::Before(30)));
    match list[1].spec {
        ReminderSpec::At { zone, .. } => assert_eq!(a.zone(zone), "Europe/Berlin"),
        other => panic!("{other:?}"),
    }
    let lines = |text: String| -> Vec<String> {
        let mut all: Vec<String> = text.lines().map(str::to_owned).collect();
        all.pop(); // the end line holds the checksum
        all
    };
    assert_eq!(
        lines(canon(&a, 0)),
        lines(before.replace("\"zone\":\"UTC\"", "\"zone\":\"Europe/Berlin\"")),
        "only the zone names differ"
    );
}

#[test]
fn an_undo_puts_the_names_back_and_the_text_is_the_one_before() {
    let mut a = unzoned();
    let before = canon(&a, 0);
    put(&mut a, 3, 700, reread(rows("Europe/Berlin", "UTC")));
    put(
        &mut a,
        4,
        800,
        Op::ZoneUndo {
            id: 700,
            items: rows("UTC", "Europe/Berlin"),
        },
    );
    assert_eq!(canon(&a, 0), before);
}

#[test]
fn both_records_round_trip_their_line() {
    for op in [
        reread(rows("Europe/Berlin", "UTC")),
        Op::ZoneUndo {
            id: 700,
            items: rows("UTC", "Europe/Berlin"),
        },
    ] {
        let record = rec(5, 700, op);
        let line = encode_record(&record).unwrap();
        assert_eq!(decode_record(&line).unwrap(), record);
        assert!(line.contains(r#""op":"zone."#), "{line}");
    }
    let line = encode_record(&rec(5, 700, reread(rows("Europe/Berlin", "UTC")))).unwrap();
    assert!(line.starts_with(
        r#"{"seq":5,"at":700,"op":"zone.reread","id":700,"zone":"Europe/Berlin","items":[{"item":{"task":1},"before":{"when":"UTC","reminders":[[1,"UTC"]]},"#
    ));
}

#[test]
fn the_fold_of_the_records_is_the_live_agenda_and_so_is_a_snapshot_taken_between() {
    let mut live = unzoned();
    let records = vec![
        rec(3, 700, reread(rows("Europe/Berlin", "UTC"))),
        rec(
            4,
            800,
            Op::ZoneUndo {
                id: 700,
                items: rows("UTC", "Europe/Berlin"),
            },
        ),
        rec(5, 900, reread(rows("Europe/Berlin", "UTC"))),
    ];
    let snapshot = |a: &Agenda, seq: u64| {
        let text = snapshot_lines(a, seq)
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
            .concat();
        Snapshot {
            seq,
            agenda: read_snapshot(&text).unwrap().agenda,
        }
    };
    let start = snapshot(&live, 2);
    let mut halfway = None;
    for r in &records {
        apply(&mut live, r).unwrap();
        if r.seq == 3 {
            halfway = Some(snapshot(&live, 3));
        }
    }
    let folded = fold(start, records.clone());
    assert_eq!((folded.applied, folded.rejected), (3, 0));
    assert_eq!(canon(&folded.agenda, 5), canon(&live, 5));
    let from_half = fold(halfway.unwrap(), records);
    assert_eq!((from_half.applied, from_half.stale), (2, 1));
    assert_eq!(canon(&from_half.agenda, 5), canon(&live, 5));
    assert_eq!(zone_of_task(&live), "Europe/Berlin");
}

#[test]
fn a_journal_without_the_ops_folds_as_before() {
    let (live, seq) = rich();
    let folded = fold(Snapshot::empty(), rich_records());
    assert_eq!(folded.applied, rich_records().len());
    assert_eq!(canon(&folded.agenda, seq), canon(&live, seq));
    let old = [
        r#"{"seq":1,"at":1,"op":"task.delete","id":9}"#,
        r#"{"seq":2,"at":2,"op":"reminder","item":{"task":1},"index":0,"state":"dismissed"}"#,
    ];
    for line in old {
        assert!(serde_json::from_str::<Record>(line).is_ok(), "{line}");
    }
}

#[test]
fn a_reread_is_refused_whole_or_not_at_all() {
    let mut a = unzoned();
    // the second row names a place that is not there
    let mut items = rows("Europe/Berlin", "UTC");
    items[1].item = ItemRow::Event(9);
    assert_eq!(
        refused(&mut a, reread(items)),
        Error::Agenda(Model::Missing)
    );
    // a place that does not hold the name the row says
    assert_eq!(
        refused(&mut a, reread(rows("Europe/Berlin", "Asia/Tokyo"))),
        Error::Bad
    );
    // no names to move
    assert_eq!(refused(&mut a, reread(vec![])), Error::Bad);
    let mut empty = rows("Europe/Berlin", "UTC");
    empty[1].before.when = None;
    empty[1].after.when = None;
    assert_eq!(refused(&mut a, reread(empty)), Error::Bad);
    // one item twice
    let mut twice = rows("Europe/Berlin", "UTC");
    twice[1] = twice[0].clone();
    assert_eq!(refused(&mut a, reread(twice)), Error::Bad);
    // a reminder place that is not an `At`, or not there
    let mut before_kind = rows("Europe/Berlin", "UTC");
    before_kind[0].before.reminders = vec![(0, "UTC".to_owned())];
    before_kind[0].after.reminders = vec![(0, "Europe/Berlin".to_owned())];
    assert_eq!(refused(&mut a, reread(before_kind)), Error::Bad);
    let mut beyond = rows("Europe/Berlin", "UTC");
    beyond[0].before.reminders = vec![(5, "UTC".to_owned())];
    beyond[0].after.reminders = vec![(5, "Europe/Berlin".to_owned())];
    assert_eq!(refused(&mut a, reread(beyond)), Error::Bad);
    // before and after disagree in shape, or the id is 0, or the record's zone is not the rows'
    let mut shape = rows("Europe/Berlin", "UTC");
    shape[0].after.reminders.clear();
    assert_eq!(refused(&mut a, reread(shape)), Error::Bad);
    let zero = Op::ZoneReread {
        id: 0,
        zone: "Europe/Berlin".to_owned(),
        items: rows("Europe/Berlin", "UTC"),
    };
    assert_eq!(refused(&mut a, zero), Error::Bad);
    let elsewhere = Op::ZoneReread {
        id: 700,
        zone: "Asia/Tokyo".to_owned(),
        items: rows("Europe/Berlin", "UTC"),
    };
    assert_eq!(refused(&mut a, elsewhere), Error::Bad);
    // an undo of places that already went back
    let undo = Op::ZoneUndo {
        id: 700,
        items: rows("UTC", "Europe/Berlin"),
    };
    assert_eq!(refused(&mut a, undo), Error::Bad);
}

#[test]
fn a_reminder_list_is_edited_for_its_own_item_only() {
    let mut a = unzoned();
    let mut other = task(2, "Same reminders", 1);
    other.body.reminders = vec![utc_reminder("2026-11-02", "16:00")];
    put(&mut a, 3, 120, Op::TaskSet { task: other });
    put(&mut a, 4, 700, reread(rows("Europe/Berlin", "UTC")));
    let second = a.task(TaskId::new(2).unwrap()).unwrap();
    match a.reminders(second.body.reminders)[0].spec {
        ReminderSpec::At { zone, .. } => {
            assert_eq!(a.zone(zone), "UTC", "task 2 is not in the record")
        }
        other => panic!("{other:?}"),
    }
}

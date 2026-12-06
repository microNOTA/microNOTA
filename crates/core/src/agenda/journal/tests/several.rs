// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One change over several items in the journal: the record with `more`, its undo, the snapshot and
//! the fold.

use super::fixture::{
    canon, commit, done_change, event, memo, put, reminder_at, reminder_before, task,
};
use crate::agenda::change::{records_for, undo, undo_check, Change, UndoCheck};
use crate::agenda::edit::{plan_undo, Env, Rejected};
use crate::agenda::journal::{
    apply, decode_record, encode_record, fold, read_snapshot, validate, ChangeKindRow, ChangeRow,
    Error, FieldsRow, ItemRow, Op, Outcome, Record, ReminderStateRow, Snapshot, TaskRow,
};
use crate::agenda::model::{
    Agenda, ChangeId, ChangeKind, EventId, ItemRef, Kind, TaskId, LEGS_MAX,
};
use crate::recording::RecordingId;
use crate::time::UnixSecs;

const AT: i64 = 5_000;

fn tid(n: u32) -> TaskId {
    TaskId::new(n).unwrap()
}

fn eid(n: u32) -> EventId {
    EventId::new(n).unwrap()
}

fn cid(n: u32) -> ChangeId {
    ChangeId::new(n).unwrap()
}

/// Two "Buy milk" (1, 2), one with a due date and a reminder (3), and two "Climbing" events (1, 2)
/// with reminders.
fn agenda() -> Agenda {
    let mut a = Agenda::new();
    put(
        &mut a,
        1,
        100,
        Op::TaskSet {
            task: task(1, "Buy milk", 1),
        },
    );
    put(
        &mut a,
        2,
        100,
        Op::TaskSet {
            task: task(2, "Buy milk", 1),
        },
    );
    let mut dentist = task(3, "Call the dentist", 1);
    dentist.body.due_date = Some("2026-10-25".to_owned());
    dentist.body.zone = Some("Europe/Berlin".to_owned());
    dentist.body.reminders = vec![reminder_before(30), reminder_at("2026-10-25", "08:00")];
    put(&mut a, 3, 100, Op::TaskSet { task: dentist });
    for id in [1, 2] {
        let mut e = event(id, "Climbing");
        e.reminders = vec![reminder_before(60)];
        e.changed = 200;
        put(&mut a, 3 + u64::from(id), 100, Op::EventSet { event: e });
    }
    a
}

fn change(a: &mut Agenda, kind: ChangeKind, memo_no: u32) -> Change {
    Change {
        kind,
        item: ItemRef::Task(tid(1)),
        memo: RecordingId::new(memo_no).unwrap(),
        phrase: a.add_text("both").unwrap(),
        new_date: None,
        new_clock: None,
        zone: a.intern_zone("Europe/Berlin").unwrap(),
    }
}

/// The commit a memo's one change over `items` makes, as the organiser builds it.
fn several_op(a: &mut Agenda, kind: ChangeKind, items: &[ItemRef], memo_no: u32) -> Op {
    let template = change(a, kind, memo_no);
    let id = ChangeId::new(a.next_ids().change).unwrap();
    let records = records_for(a, &template, items, id, Some(UnixSecs::new(AT))).expect("plans");
    let mut row = ChangeRow::of_records(a, &records);
    row.phrase = "both".to_owned();
    let mut result = memo(memo_no);
    result.changes = vec![row.id];
    commit(
        result,
        Outcome {
            changes: vec![row],
            ..Outcome::default()
        },
    )
}

fn make(a: &mut Agenda, kind: ChangeKind, items: &[ItemRef], seq: u64) -> ChangeId {
    let op = several_op(a, kind, items, 9);
    let id = ChangeId::new(a.next_ids().change).unwrap();
    put(a, seq, AT, op);
    id
}

fn milks() -> [ItemRef; 2] {
    [ItemRef::Task(tid(1)), ItemRef::Task(tid(2))]
}

fn climbs() -> [ItemRef; 2] {
    [ItemRef::Event(eid(1)), ItemRef::Event(eid(2))]
}

fn task_row(a: &Agenda, id: u32) -> TaskRow {
    TaskRow::of(a, a.task(tid(id)).expect("the task is there"))
}

#[test]
fn both_tasks_done_is_one_record_with_the_second_item_in_more() {
    let mut a = agenda();
    let id = make(&mut a, ChangeKind::Done, &milks(), 100);
    assert!(a.task(tid(1)).unwrap().done && a.task(tid(2)).unwrap().done);
    assert!(!a.task(tid(3)).unwrap().done, "no other item is touched");
    assert_eq!(a.changes().count(), 1, "one record, one id");
    let record = *a.change(id).unwrap();
    assert_eq!(record.item, ItemRef::Task(tid(1)));
    assert_eq!(a.parts(id).len(), 1);
    assert_eq!(a.parts(id)[0].item, ItemRef::Task(tid(2)));
    assert_eq!(a.parts(id)[0].index, 1);
    assert_eq!(a.legs(&record).count(), 2);
    let row = ChangeRow::of(&a, &record);
    assert!(matches!(row.kind, ChangeKindRow::Done));
    assert_eq!(row.more.len(), 1);
    assert_eq!(row.more[0].item, ItemRow::Task(2));
    assert_eq!(
        a.memo(RecordingId::new(9).unwrap()).unwrap().changes.len(),
        1,
        "the memo lists one change"
    );
}

#[test]
fn one_undo_undoes_every_item_and_only_once() {
    let mut a = agenda();
    let id = make(&mut a, ChangeKind::Done, &milks(), 100);
    put(&mut a, 101, AT + 10, Op::ChangeUndo { id: id.get() });
    for n in [1, 2] {
        let t = a.task(tid(n)).unwrap();
        assert!(!t.done && t.done_at.is_none(), "task {n} is open again");
    }
    assert!(a.change(id).unwrap().undone);
    let again = Record {
        src: None,
        cmd: None,
        seq: 102,
        at: AT,
        op: Op::ChangeUndo { id: id.get() },
    };
    assert_eq!(validate(&a, &again), Err(Error::Bad));
}

#[test]
fn a_reschedule_restores_what_each_item_had() {
    let mut a = agenda();
    let mut later = task(4, "Call the dentist", 1);
    later.body.due_date = Some("2026-10-30".to_owned());
    later.body.due_time = Some("09:00".to_owned());
    later.body.zone = Some("Europe/Berlin".to_owned());
    put(&mut a, 10, 100, Op::TaskSet { task: later });
    let before = (task_row(&a, 3), task_row(&a, 4));
    let mut template = change(&mut a, ChangeKind::RescheduleTask, 9);
    template.new_date = crate::date::CivilDate::new(2026, 11, 2);
    let next = ChangeId::new(a.next_ids().change).unwrap();
    let items = [ItemRef::Task(tid(3)), ItemRef::Task(tid(4))];
    let records = records_for(&a, &template, &items, next, Some(UnixSecs::new(AT))).unwrap();
    let mut row = ChangeRow::of_records(&a, &records);
    row.phrase = "both".to_owned();
    let mut result = memo(9);
    result.changes = vec![row.id];
    let op = commit(
        result,
        Outcome {
            changes: vec![row],
            ..Outcome::default()
        },
    );
    put(&mut a, 11, AT, op);
    for n in [3, 4] {
        let due = task_row(&a, n).body.due_date;
        assert_eq!(due.as_deref(), Some("2026-11-02"), "task {n} moved");
    }
    put(&mut a, 12, AT + 10, Op::ChangeUndo { id: next.get() });
    assert_eq!(
        (task_row(&a, 3).body, task_row(&a, 4).body),
        (before.0.body, before.1.body),
        "each task has its own date back"
    );
}

#[test]
fn the_undo_check_looks_at_every_item() {
    let mut a = agenda();
    let id = make(&mut a, ChangeKind::Done, &milks(), 100);
    let record = *a.change(id).unwrap();
    assert_eq!(undo_check(&a, &record), UndoCheck::Clean);
    // the second item is edited afterwards
    let mut edited = task(2, "Buy milk", 1);
    edited.done = true;
    edited.done_at = Some(AT);
    edited.body.title = "Buy oat milk".to_owned();
    edited.changed = AT + 500;
    put(&mut a, 101, AT + 500, Op::TaskSet { task: edited });
    assert_eq!(undo_check(&a, &record), UndoCheck::ChangedSince);
    let env = Env {
        now: Some(UnixSecs::new(AT + 600)),
        zone: "Europe/Berlin",
    };
    assert_eq!(
        plan_undo(&a, id, false, &env).map(|_| ()),
        Err(Rejected::ChangedSince)
    );
    assert!(plan_undo(&a, id, true, &env).is_ok());
}

#[test]
fn an_item_that_is_gone_is_skipped_by_the_undo_and_all_gone_is_refused() {
    let mut a = agenda();
    let id = make(&mut a, ChangeKind::Done, &milks(), 100);
    put(&mut a, 101, AT, Op::TaskDelete { id: 2 });
    let record = *a.change(id).unwrap();
    assert_eq!(undo_check(&a, &record), UndoCheck::Clean);
    undo(&mut a, id, Some(UnixSecs::new(AT + 5)), false).expect("the other one is undone");
    assert!(!a.task(tid(1)).unwrap().done);
    assert!(a.change(id).unwrap().undone);

    let mut b = agenda();
    let id = make(&mut b, ChangeKind::Done, &milks(), 100);
    put(&mut b, 101, AT, Op::TaskDelete { id: 1 });
    put(&mut b, 102, AT, Op::TaskDelete { id: 2 });
    let record = *b.change(id).unwrap();
    assert_eq!(undo_check(&b, &record), UndoCheck::Gone);
}

#[test]
fn both_events_deleted_come_back_together_each_with_its_own_reminders() {
    let mut a = agenda();
    let one = EventRowOf::new(&a, 1);
    let two = EventRowOf::new(&a, 2);
    let id = make(&mut a, ChangeKind::Delete, &climbs(), 100);
    assert!(a.event(eid(1)).is_none() && a.event(eid(2)).is_none());
    assert!(a.kept_leg(id, 0).is_some() && a.kept_leg(id, 1).is_some());
    put(&mut a, 101, AT + 10, Op::ChangeUndo { id: id.get() });
    assert_eq!(EventRowOf::new(&a, 1), one);
    assert_eq!(EventRowOf::new(&a, 2), two);
    // an alert answered afterwards reaches the restored event only, not what the delete kept
    let kept_before = ChangeRow::of(&a, a.change(id).unwrap());
    put(
        &mut a,
        102,
        AT + 20,
        Op::Reminder {
            item: ItemRow::Event(2),
            index: 0,
            state: ReminderStateRow::Alerted,
        },
    );
    assert_eq!(
        ChangeRow::of(&a, a.change(id).unwrap()),
        kept_before,
        "the second item owns its reminder list too"
    );
}

#[derive(Debug, PartialEq)]
struct EventRowOf(crate::agenda::journal::EventRow);

impl EventRowOf {
    fn new(a: &Agenda, id: u32) -> EventRowOf {
        EventRowOf(crate::agenda::journal::EventRow::of(
            a,
            a.event(eid(id)).expect("the event is there"),
        ))
    }
}

#[test]
fn the_record_round_trips_through_the_card_and_the_fold_makes_the_same_agenda() {
    let mut live = agenda();
    let mut records: Vec<Record> = Vec::new();
    let mut seq = 100;
    let mut push = |live: &mut Agenda, op: Op| {
        seq += 1;
        let record = Record {
            src: None,
            cmd: None,
            seq,
            at: AT,
            op,
        };
        validate(live, &record).expect("validates");
        apply(live, &record).expect("applies");
        let line = encode_record(&record).expect("encodes");
        let back = decode_record(line.trim_end()).expect("decodes");
        assert_eq!(back, record, "the line reads back as written");
        records.push(back);
    };
    let op = several_op(&mut live, ChangeKind::Done, &milks(), 9);
    push(&mut live, op);
    let op = several_op(&mut live, ChangeKind::Delete, &climbs(), 10);
    push(&mut live, op);
    push(&mut live, Op::ChangeUndo { id: 1 });

    // from the very beginning
    let mut start = agenda();
    let base = canon(&start, 100);
    let folded = fold(
        Snapshot {
            seq: 100,
            agenda: read_snapshot(&base).unwrap().agenda,
        },
        records.clone(),
    );
    assert_eq!((folded.applied, folded.rejected), (records.len(), 0));
    assert_eq!(canon(&folded.agenda, seq), canon(&live, seq));
    start.compact();

    // the snapshot of the result holds the record and its parts, and is written the same again
    let text = canon(&live, seq);
    let mut reloaded = read_snapshot(&text).expect("reads").agenda;
    assert_eq!(canon(&reloaded, seq), text);
    assert_eq!(reloaded.parts(cid(1)).len(), 1);
    assert_eq!(reloaded.parts(cid(2)).len(), 1);
    assert!(reloaded.kept_leg(cid(2), 1).is_some());
    put(&mut reloaded, seq + 1, AT, Op::ChangeUndo { id: 2 });
    assert!(reloaded.event(eid(1)).is_some() && reloaded.event(eid(2)).is_some());
}

#[test]
fn a_record_for_one_item_has_no_more_on_the_wire() {
    let mut a = agenda();
    let op = several_op(&mut a, ChangeKind::Done, &milks()[..1], 9);
    let Op::Commit { outcome, .. } = op else {
        panic!("a commit");
    };
    assert!(outcome.changes[0].more.is_empty());
    let line = encode_record(&Record {
        src: None,
        cmd: None,
        seq: 1,
        at: AT,
        op: Op::Commit {
            memo: memo(9),
            outcome,
        },
    })
    .unwrap();
    assert!(!line.contains("\"more\""), "{line}");
    let line = encode_record(&Record {
        src: None,
        cmd: None,
        seq: 2,
        at: AT,
        op: several_op(&mut agenda(), ChangeKind::Done, &milks(), 9),
    })
    .unwrap();
    assert!(line.contains("\"more\":[{\"item\":"), "{line}");
}

#[test]
fn a_row_without_more_reads_as_one_item() {
    let row = done_change(7, 9, 3);
    let text = serde_json::to_string(&row).unwrap();
    assert!(!text.contains("more"));
    let back: ChangeRow = serde_json::from_str(&text).unwrap();
    assert!(back.more.is_empty());
}

fn commit_with(edit: impl FnOnce(&mut ChangeRow)) -> Record {
    let mut scratch = agenda();
    let Op::Commit { memo, mut outcome } = several_op(&mut scratch, ChangeKind::Done, &milks(), 9)
    else {
        panic!("a commit");
    };
    edit(&mut outcome.changes[0]);
    Record {
        src: None,
        cmd: None,
        seq: 50,
        at: AT,
        op: Op::Commit { memo, outcome },
    }
}

#[test]
fn rows_that_disagree_are_refused_before_anything_changes() {
    let a = agenda();
    let before = canon(&a, 1);
    let duplicate = commit_with(|c| c.more[0].item = c.item);
    assert_eq!(validate(&a, &duplicate), Err(Error::Bad));
    let wrong_kind = commit_with(|c| c.more[0].before = FieldsRow::Due(None));
    assert_eq!(validate(&a, &wrong_kind), Err(Error::Bad));
    let event_for_task = commit_with(|c| c.more[0].item = ItemRow::Event(1));
    assert!(validate(&a, &event_for_task).is_err());
    let missing = commit_with(|c| c.more[0].item = ItemRow::Task(77));
    assert!(validate(&a, &missing).is_err());
    let too_many = commit_with(|c| {
        let one = c.more[0].clone();
        c.more = vec![one; LEGS_MAX];
    });
    assert!(validate(&a, &too_many).is_err());
    let mut a = a;
    assert!(apply(&mut a, &duplicate).is_err());
    assert_eq!(canon(&a, 1), before, "a refused record changed the agenda");
}

#[test]
fn a_more_row_of_a_delete_must_carry_the_whole_item() {
    let mut a = agenda();
    let op = several_op(&mut a, ChangeKind::Delete, &climbs(), 9);
    let Op::Commit { memo, mut outcome } = op else {
        panic!("a commit");
    };
    outcome.changes[0].more[0].before = FieldsRow::Gone(true);
    let record = Record {
        src: None,
        cmd: None,
        seq: 50,
        at: AT,
        op: Op::Commit { memo, outcome },
    };
    assert_eq!(validate(&a, &record), Err(Error::Bad));
}

#[test]
fn an_undo_needs_room_for_every_item_it_brings_back() {
    let mut a = agenda();
    let id = make(&mut a, ChangeKind::Delete, &milks(), 100);
    let free = a.slots().tasks;
    for n in 0..free - 1 {
        let mut filler = task(1_000 + n as u32, "filler", 1);
        filler.created = 1;
        put(&mut a, 200 + n as u64, AT, Op::TaskSet { task: filler });
    }
    let record = Record {
        src: None,
        cmd: None,
        seq: 9_999,
        at: AT,
        op: Op::ChangeUndo { id: id.get() },
    };
    assert_eq!(
        validate(&a, &record),
        Err(Error::Agenda(crate::agenda::model::Error::Full(Kind::Task))),
        "room for one of the two is not enough"
    );
}

#[test]
fn compaction_and_a_memo_delete_keep_and_drop_every_item() {
    let mut a = agenda();
    let id = make(&mut a, ChangeKind::Delete, &climbs(), 100);
    assert!(a.compact() > 0);
    assert!(a.kept_leg(id, 1).is_some());
    let kept = ChangeRow::of(&a, a.change(id).unwrap());
    assert!(matches!(kept.more[0].before, FieldsRow::Whole(_)));
    put(
        &mut a,
        101,
        AT,
        Op::MemoDelete {
            memo: 9,
            keep_items: true,
        },
    );
    assert!(a.change(id).is_none());
    assert!(a.parts(id).is_empty() && a.kept_leg(id, 0).is_none() && a.kept_leg(id, 1).is_none());
}

#[test]
fn the_planned_record_for_a_list_names_each_item_once_and_says_why_one_was_left_out() {
    let mut a = agenda();
    put(&mut a, 20, AT, Op::TaskDelete { id: 2 });
    let template = change(&mut a, ChangeKind::Done, 9);
    let id = ChangeId::new(a.next_ids().change).unwrap();
    let items = [
        ItemRef::Task(tid(1)),
        ItemRef::Task(tid(1)),
        ItemRef::Task(tid(2)),
    ];
    let records = records_for(&a, &template, &items, id, None).expect("one is enough");
    assert!(records.more.is_empty());
    assert_eq!(records.refused.len(), 1);
    assert_eq!(records.refused[0].0, ItemRef::Task(tid(2)));
    let none = records_for(&a, &template, &items[2..], id, None);
    assert!(none.is_err());
    assert!(records.parts().next().is_none());
}

/// A task due Thu 2026-11-05 with a reminder Thu 08:30
/// moves to Wed by voice; the reminder goes with it.
fn thursday_task(a: &mut Agenda) -> TaskRow {
    let mut thursday = task(4, "Call Lambert", 1);
    thursday.body.due_date = Some("2026-11-05".to_owned());
    thursday.body.zone = Some("Europe/Berlin".to_owned());
    thursday.body.reminders = vec![
        reminder_at("2026-11-05", "08:30"),
        reminder_at("2026-11-03", "18:00"),
        reminder_before(30),
    ];
    put(
        a,
        10,
        100,
        Op::TaskSet {
            task: thursday.clone(),
        },
    );
    thursday
}

fn reminder_dates(a: &Agenda, id: u32) -> Vec<String> {
    let row = task_row(a, id);
    row.body
        .reminders
        .iter()
        .map(|r| match &r.spec {
            crate::agenda::journal::ReminderSpecRow::At(w) => {
                format!("{} {}", w.date, w.time.as_deref().unwrap_or("-"))
            }
            crate::agenda::journal::ReminderSpecRow::Before(m) => format!("-{m}"),
        })
        .collect()
}

#[test]
fn a_voice_reschedule_takes_the_fixed_reminder_of_the_old_due_day_along_and_undo_returns_it() {
    let mut a = agenda();
    thursday_task(&mut a);
    let mut template = change(&mut a, ChangeKind::RescheduleTask, 9);
    template.item = ItemRef::Task(tid(4));
    template.new_date = crate::date::CivilDate::new(2026, 11, 4);
    let next = ChangeId::new(a.next_ids().change).unwrap();
    let records = records_for(
        &a,
        &template,
        &[ItemRef::Task(tid(4))],
        next,
        Some(UnixSecs::new(AT)),
    )
    .unwrap();
    let mut row = ChangeRow::of_records(&a, &records);
    row.phrase = "Lambert".to_owned();
    let mut result = memo(9);
    result.changes = vec![row.id];
    let op = commit(
        result,
        Outcome {
            changes: vec![row],
            ..Outcome::default()
        },
    );
    put(&mut a, 11, AT, op);
    assert_eq!(
        reminder_dates(&a, 4),
        ["2026-11-04 08:30", "2026-11-03 18:00", "-30"],
        "the Thursday reminder is Wednesday's; the one of another day stays"
    );
    put(&mut a, 12, AT + 10, Op::ChangeUndo { id: next.get() });
    assert_eq!(
        reminder_dates(&a, 4),
        ["2026-11-05 08:30", "2026-11-03 18:00", "-30"],
        "undo returns the reminder"
    );
}

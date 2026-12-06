// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A voice delete in the journal: the record, its undo, the snapshot and the fold.

use super::fixture::{
    canon, commit, event, memo, project, put, reminder_at, reminder_before, rich, rich_records,
    tag, task,
};
use crate::agenda::change::{record_for, Change};
use crate::agenda::edit::{orphans, plan_undo, Env, Rejected};
use crate::agenda::journal::{
    apply, decode_record, encode_record, fold, read_snapshot, validate, ChangeKindRow, ChangeRow,
    Error, EventRow, FieldsRow, ItemRow, Op, Outcome, Record, ReminderStateRow, SeriesRow,
    Snapshot, SourceRow, TaskRow, WholeRow,
};
use crate::agenda::model::{
    Agenda, ChangeId, ChangeKind, Error as Model, EventId, ItemRef, Kind, Source, TaskId,
};
use crate::agenda::reminder::next_alarm;
use crate::connect::Remind;
use crate::recording::RecordingId;
use crate::time::UnixSecs;
use crate::tz;

const AT: i64 = 5_000;

pub(super) fn tid(n: u32) -> TaskId {
    TaskId::new(n).unwrap()
}

pub(super) fn eid(n: u32) -> EventId {
    EventId::new(n).unwrap()
}

fn cid(n: u32) -> ChangeId {
    ChangeId::new(n).unwrap()
}

/// A task with every field set and a series, and an event with every field set.
fn full_task() -> TaskRow {
    let mut t = task(4, "Send the invoice", 2);
    t.body.description = "with the PDF attached".to_owned();
    t.body.labels = vec![1, 2];
    t.body.priority = 4;
    t.body.due_date = Some("2026-10-23".to_owned());
    t.body.due_time = Some("15:00".to_owned());
    t.body.zone = Some("Europe/Berlin".to_owned());
    t.body.date_phrase = "next Friday at three".to_owned();
    t.body.reminders = vec![reminder_before(30), reminder_at("2026-10-23", "08:00")];
    t.body.reminders[0].state = ReminderStateRow::Dismissed;
    t.body.reminders[1].state = ReminderStateRow::Snoozed(777);
    t.series = Some(SeriesRow {
        id: 3,
        rule: crate::agenda::journal::RuleRow::Days(7),
    });
    t.source = SourceRow::Memo(5);
    t.created = 111;
    t.changed = 222;
    t.remote_id = "remote-1".to_owned();
    t
}

fn full_event() -> EventRow {
    let mut e = event(2, "Climbing");
    e.place = "The hall".to_owned();
    e.people = vec!["Ana".to_owned(), "Ben".to_owned()];
    e.notes = "bring the rope".to_owned();
    e.reminders = vec![reminder_before(60), reminder_at("2026-10-27", "07:00")];
    e.reminders[0].state = ReminderStateRow::Alerted;
    e.source = SourceRow::Memo(5);
    e.created = 150;
    e.changed = 250;
    e.remote_id = "remote-2".to_owned();
    e
}

/// Project 2 and tags 1 and 2, the full task (4), a plain task (5), two more instances of its
/// series (6, 7), the full event (2) and memo 5's result.
pub(super) fn agenda() -> Agenda {
    let mut a = Agenda::new();
    let mut seq = 0;
    let mut add = |a: &mut Agenda, op: Op| {
        seq += 1;
        put(a, seq, 100, op);
    };
    add(
        &mut a,
        Op::ProjectSet {
            project: project(2, "Work", 1),
        },
    );
    add(
        &mut a,
        Op::TagSet {
            tag: tag(1, "urgent"),
        },
    );
    add(
        &mut a,
        Op::TagSet {
            tag: tag(2, "Home"),
        },
    );
    add(&mut a, Op::TaskSet { task: full_task() });
    add(
        &mut a,
        Op::TaskSet {
            task: task(5, "Water the plants", 1),
        },
    );
    for (id, date) in [(6, "2026-10-30"), (7, "2026-11-06")] {
        let mut next = full_task();
        next.id = id;
        next.body.due_date = Some(date.to_owned());
        next.body.reminders.clear();
        add(&mut a, Op::TaskSet { task: next });
    }
    add(
        &mut a,
        Op::EventSet {
            event: full_event(),
        },
    );
    let mut m = memo(5);
    m.tasks = vec![4];
    m.events = vec![2];
    add(&mut a, commit(m, Outcome::default()));
    a
}

fn change_for(a: &mut Agenda, item: ItemRef, memo: u32) -> Change {
    Change {
        kind: ChangeKind::Delete,
        item,
        memo: RecordingId::new(memo).unwrap(),
        phrase: a.add_text("the thing").unwrap(),
        new_date: None,
        new_clock: None,
        zone: a.intern_zone("Europe/Berlin").unwrap(),
    }
}

/// The commit record a memo's voice delete of `item` makes, as the organiser builds it.
fn delete_op(a: &mut Agenda, item: ItemRef, memo_number: u32) -> Op {
    let change = change_for(a, item, memo_number);
    let id = ChangeId::new(a.next_ids().change).unwrap();
    let record = record_for(a, &change, id, Some(UnixSecs::new(AT))).expect("a delete plans");
    let mut row = ChangeRow::of(a, &record);
    row.phrase = "the thing".to_owned();
    let mut result = memo(memo_number);
    result.changes = vec![row.id];
    commit(
        result,
        Outcome {
            changes: vec![row],
            ..Outcome::default()
        },
    )
}

pub(super) fn delete(a: &mut Agenda, item: ItemRef, seq: u64) -> ChangeId {
    let op = delete_op(a, item, 9);
    let id = ChangeId::new(a.next_ids().change).unwrap();
    put(a, seq, AT, op);
    id
}

pub(super) fn undo(a: &mut Agenda, id: ChangeId, seq: u64) {
    put(a, seq, AT + 10, Op::ChangeUndo { id: id.get() });
}

pub(super) fn task_row(a: &Agenda, id: u32) -> TaskRow {
    TaskRow::of(a, a.task(tid(id)).expect("the task is there"))
}

fn event_row(a: &Agenda, id: u32) -> EventRow {
    EventRow::of(a, a.event(eid(id)).expect("the event is there"))
}

fn rule() -> tz::TzRule {
    tz::parse(crate::tzdb::rule_text("Europe/Berlin").unwrap()).unwrap()
}

#[test]
fn a_delete_takes_the_item_out_and_the_record_keeps_all_of_it() {
    let mut a = agenda();
    let before = task_row(&a, 4);
    let id = delete(&mut a, ItemRef::Task(tid(4)), 100);
    assert!(a.task(tid(4)).is_none());
    assert!(a.task(tid(5)).is_some(), "no other item is touched");
    let record = *a.change(id).expect("the record");
    assert_eq!(record.kind, ChangeKind::Delete);
    assert_eq!(record.item, ItemRef::Task(tid(4)));
    assert_eq!(a.text(record.title), "Send the invoice");
    assert!(!record.undone);
    let row = ChangeRow::of(&a, &record);
    assert!(matches!(row.kind, ChangeKindRow::Delete));
    assert_eq!(row.after, FieldsRow::Gone(true));
    match row.before {
        FieldsRow::Whole(whole) => assert_eq!(*whole, WholeRow::Task(before)),
        other => panic!("a whole item, not {other:?}"),
    }
    assert_eq!(
        a.memo(RecordingId::new(9).unwrap()).unwrap().changes.len(),
        1
    );
}

#[test]
fn the_undo_puts_a_task_back_field_by_field_with_its_reminders_and_their_states() {
    let mut a = agenda();
    let before = task_row(&a, 4);
    let id = delete(&mut a, ItemRef::Task(tid(4)), 100);
    undo(&mut a, id, 101);
    let after = task_row(&a, 4);
    assert_eq!(after, before);
    assert_eq!(after.body.title, "Send the invoice");
    assert_eq!(after.body.description, "with the PDF attached");
    assert_eq!(after.body.project_id, 2);
    assert_eq!(after.body.labels, vec![1, 2]);
    assert_eq!(after.body.priority, 4);
    assert_eq!(after.body.due_time.as_deref(), Some("15:00"));
    assert_eq!(after.body.reminders.len(), 2);
    assert!(matches!(
        after.body.reminders[0].state,
        ReminderStateRow::Dismissed
    ));
    assert!(matches!(
        after.body.reminders[1].state,
        ReminderStateRow::Snoozed(777)
    ));
    assert_eq!((after.created, after.changed), (111, 222));
    assert!(a.change(id).unwrap().undone);
    assert!(
        a.tasks().map(|t| t.id.get()).eq([4, 5, 6, 7]),
        "back in id order"
    );
}

#[test]
fn the_undo_puts_an_event_back_field_by_field() {
    let mut a = agenda();
    let before = event_row(&a, 2);
    let id = delete(&mut a, ItemRef::Event(eid(2)), 100);
    assert!(a.event(eid(2)).is_none());
    undo(&mut a, id, 101);
    let after = event_row(&a, 2);
    assert_eq!(after, before);
    assert_eq!(after.people, vec!["Ana", "Ben"]);
    assert_eq!(after.place, "The hall");
    assert_eq!(after.reminders.len(), 2);
    assert!(matches!(
        after.reminders[0].state,
        ReminderStateRow::Alerted
    ));
}

#[test]
fn a_series_instance_loses_only_itself_and_comes_back_in_its_series() {
    let mut a = agenda();
    let rows: Vec<TaskRow> = [4, 6, 7].map(|n| task_row(&a, n)).into();
    let id = delete(&mut a, ItemRef::Task(tid(6)), 100);
    assert!(a.task(tid(6)).is_none());
    for n in [4, 7] {
        assert_eq!(task_row(&a, n).series, rows[0].series, "instance {n} stays");
    }
    assert_eq!(a.tasks().count(), 3, "three tasks are left: 4, 5, 7");
    undo(&mut a, id, 101);
    assert_eq!(task_row(&a, 6), rows[1]);
    assert_eq!(task_row(&a, 6).series, rows[0].series);
}

#[test]
fn a_delete_changes_the_next_alarm_and_its_undo_brings_the_reminders_back() {
    let mut a = agenda();
    let rule = rule();
    // The task's reminder at 2026-10-23 08:00 is the only armed one: Dismissed and Snoozed are not,
    // so use the event's, which is `Before` its start.
    let now = UnixSecs::new(1_760_000_000);
    let armed = next_alarm(&a, now, &rule, Remind::OFF);
    assert!(armed.is_some(), "the event's reminder is armed");
    let id = delete(&mut a, ItemRef::Event(eid(2)), 100);
    let gone = next_alarm(&a, now, &rule, Remind::OFF);
    undo(&mut a, id, 101);
    let back = next_alarm(&a, now, &rule, Remind::OFF);
    assert_eq!(back, armed);
    assert_ne!(gone, armed, "the deleted event's reminder does not ring");
}

#[test]
fn the_record_round_trips_through_the_card_and_the_fold_makes_the_same_agenda() {
    let mut live = Agenda::new();
    let mut records: Vec<Record> = Vec::new();
    let mut seq = 0;
    let mut push = |live: &mut Agenda, op: Op| {
        seq += 1;
        let record = Record {
            src: None,
            cmd: None,
            seq,
            at: AT,
            op,
        };
        apply(live, &record).expect("applies");
        let line = encode_record(&record).expect("encodes");
        records.push(decode_record(line.trim_end()).expect("decodes"));
        assert_eq!(
            records.last(),
            Some(&record),
            "the line reads back as written"
        );
    };
    push(
        &mut live,
        Op::ProjectSet {
            project: project(2, "Work", 1),
        },
    );
    push(
        &mut live,
        Op::TagSet {
            tag: tag(1, "urgent"),
        },
    );
    push(
        &mut live,
        Op::TagSet {
            tag: tag(2, "Home"),
        },
    );
    push(&mut live, Op::TaskSet { task: full_task() });
    push(
        &mut live,
        Op::EventSet {
            event: full_event(),
        },
    );
    let op = delete_op(&mut live, ItemRef::Task(tid(4)), 9);
    push(&mut live, op);
    // a second delete, of another memo, has its own change id, planned on the agenda as it is now
    let op = delete_op(&mut live, ItemRef::Event(eid(2)), 10);
    let record = Record {
        src: None,
        cmd: None,
        seq: 100,
        at: AT,
        op,
    };
    validate(&live, &record).expect("validates");
    assert!(decode_record(encode_record(&record).unwrap().trim_end()).is_ok());
    apply(&mut live, &record).expect("applies");
    records.push(record);

    let folded = fold(
        Snapshot {
            seq: 0,
            agenda: Agenda::new(),
        },
        records.clone(),
    );
    assert_eq!((folded.applied, folded.rejected), (records.len(), 0));
    assert_eq!(canon(&folded.agenda, 100), canon(&live, 100));
    assert!(folded.agenda.kept(cid(1)).is_some());

    let text = canon(&live, 100);
    let reloaded = read_snapshot(&text).expect("the snapshot reads").agenda;
    assert_eq!(canon(&reloaded, 100), text, "and is written the same");
    assert!(reloaded.kept(cid(1)).is_some() && reloaded.kept(cid(2)).is_some());
    let mut reloaded = reloaded;
    undo(&mut reloaded, cid(1), 101);
    assert_eq!(
        task_row(&reloaded, 4),
        full_task(),
        "the undo works after a reload"
    );
}

#[test]
fn the_snapshot_of_an_undone_delete_still_holds_the_item_the_record_was_made_from() {
    let mut a = agenda();
    let id = delete(&mut a, ItemRef::Task(tid(4)), 100);
    undo(&mut a, id, 101);
    let text = canon(&a, 101);
    let back = read_snapshot(&text).expect("reads").agenda;
    assert_eq!(canon(&back, 101), text);
    assert!(back.kept(id).is_some());
    assert!(back.change(id).unwrap().undone);
}

#[test]
fn a_journal_written_before_deletes_existed_folds_to_the_same_agenda() {
    let records = rich_records();
    let last = records.last().unwrap().seq;
    let folded = fold(
        Snapshot {
            seq: 0,
            agenda: Agenda::new(),
        },
        records,
    );
    let (rich, seq) = rich();
    assert_eq!((folded.rejected, folded.seq), (0, last));
    assert_eq!(canon(&folded.agenda, folded.seq), canon(&rich, seq));
    assert!(
        folded.agenda.kept(cid(1)).is_none(),
        "no older change keeps an item"
    );
    assert!(!canon(&rich, seq).contains("\"whole\""));
}

#[test]
fn a_delete_record_after_older_records_removes_exactly_that_item() {
    let (mut a, seq) = rich();
    let others = a.tasks().count();
    let before = task_row(&a, 2);
    let id = ChangeId::new(a.next_ids().change).unwrap();
    let op = delete_op(&mut a, ItemRef::Task(tid(2)), 9);
    put(&mut a, seq + 1, AT, op);
    assert!(a.task(tid(2)).is_none());
    assert_eq!(a.tasks().count(), others - 1);
    undo(&mut a, id, seq + 2);
    assert_eq!(task_row(&a, 2), before);
    assert_eq!(a.tasks().count(), others);
}

#[test]
fn the_snapshot_text_of_a_delete_is_the_wire_the_plan_names() {
    let mut a = agenda();
    delete(&mut a, ItemRef::Task(tid(5)), 100);
    let text = canon(&a, 100);
    let line = text
        .lines()
        .find(|l| l.contains("\"kind\":\"delete\""))
        .expect("a change line");
    assert!(line.contains("\"before\":{\"whole\":{\"task\":{"), "{line}");
    assert!(line.contains("\"after\":{\"gone\":true}"), "{line}");
}

fn refused_row(a: &Agenda, edit: impl FnOnce(&mut ChangeRow)) -> Error {
    let mut scratch = agenda();
    let op = delete_op(&mut scratch, ItemRef::Task(tid(5)), 9);
    let Op::Commit { memo, mut outcome } = op else {
        panic!("a commit");
    };
    edit(&mut outcome.changes[0]);
    let record = Record {
        src: None,
        cmd: None,
        seq: 50,
        at: AT,
        op: Op::Commit { memo, outcome },
    };
    validate(a, &record).expect_err("the record is refused")
}

#[test]
fn a_delete_whose_rows_disagree_is_refused_before_anything_changes() {
    let a = agenda();
    let before = canon(&a, 0);
    let other = task(6, "Not the one", 1);
    assert_eq!(
        refused_row(&a, |c| c.before =
            FieldsRow::Whole(Box::new(WholeRow::Task(other)))),
        Error::Bad,
        "the item in `before` is not the one named"
    );
    assert_eq!(
        refused_row(&a, |c| c.after = FieldsRow::Gone(false)),
        Error::Bad
    );
    assert_eq!(
        refused_row(&a, |c| {
            c.before = FieldsRow::Whole(Box::new(WholeRow::Event(event(5, "An event"))));
        }),
        Error::Bad,
        "a task named, an event kept"
    );
    assert_eq!(
        refused_row(&a, |c| c.item = ItemRow::Task(99)),
        Error::Agenda(Model::Missing),
        "an item that is not there"
    );
    assert_eq!(
        refused_row(&a, |c| c.after = FieldsRow::Done {
            done: true,
            done_at: None
        }),
        Error::Bad
    );
    assert_eq!(canon(&a, 0), before);
}

#[test]
fn a_delete_of_an_item_made_by_the_same_record_is_refused() {
    let mut a = agenda();
    let mut m = memo(9);
    m.tasks = vec![40];
    let made = task(40, "Made now", 1);
    let mut row = match delete_op(&mut a, ItemRef::Task(tid(5)), 9) {
        Op::Commit { mut outcome, .. } => outcome.changes.remove(0),
        _ => unreachable!(),
    };
    row.item = ItemRow::Task(40);
    row.before = FieldsRow::Whole(Box::new(WholeRow::Task(made.clone())));
    let op = commit(
        m,
        Outcome {
            tasks: vec![made],
            changes: vec![row],
            ..Outcome::default()
        },
    );
    let record = Record {
        src: None,
        cmd: None,
        seq: 60,
        at: AT,
        op,
    };
    assert_eq!(validate(&a, &record), Err(Error::Agenda(Model::Missing)));
}

#[test]
fn an_undo_is_refused_once_for_a_change_already_undone_and_never_without_what_it_kept() {
    let mut a = agenda();
    let id = delete(&mut a, ItemRef::Task(tid(5)), 100);
    undo(&mut a, id, 101);
    let again = Record {
        src: None,
        cmd: None,
        seq: 102,
        at: AT,
        op: Op::ChangeUndo { id: id.get() },
    };
    assert_eq!(validate(&a, &again), Err(Error::Bad));
    let nothing = Record {
        src: None,
        cmd: None,
        seq: 103,
        at: AT,
        op: Op::ChangeUndo { id: 99 },
    };
    assert_eq!(validate(&a, &nothing), Err(Error::Agenda(Model::Missing)));
}

#[test]
fn an_id_that_is_taken_comes_back_under_a_new_one_with_a_note_on_the_memo() {
    let mut a = agenda();
    let id = delete(&mut a, ItemRef::Task(tid(5)), 100);
    // ids are never reused, so only damage can do this: put another task under the old id
    let same = task(5, "An impostor", 1);
    put(&mut a, 101, AT, Op::TaskSet { task: same });
    let next = a.next_ids().task;
    undo(&mut a, id, 102);
    assert_eq!(a.text(a.task(tid(5)).unwrap().body.title), "An impostor");
    let restored = a.task(tid(next)).expect("under the next free id");
    assert_eq!(a.text(restored.body.title), "Water the plants");
    let notes: Vec<&str> = a
        .texts(a.memo(RecordingId::new(9).unwrap()).unwrap().notes)
        .collect();
    assert_eq!(notes, ["Restored under a new id: \"Water the plants\""]);
}

#[test]
fn a_project_and_a_tag_deleted_since_are_not_brought_back_with_the_task() {
    let mut a = agenda();
    let id = delete(&mut a, ItemRef::Task(tid(4)), 100);
    put(&mut a, 101, AT, Op::ProjectDelete { id: 2 });
    put(&mut a, 102, AT, Op::TagDelete { id: 2 });
    undo(&mut a, id, 103);
    let back = task_row(&a, 4);
    assert_eq!(back.body.project_id, 1, "Inbox");
    assert_eq!(back.body.labels, vec![1], "the tag that is left");
    assert_eq!(back.body.title, "Send the invoice");
}

#[test]
fn compaction_keeps_what_a_delete_kept() {
    let mut a = agenda();
    let before = task_row(&a, 4);
    let id = delete(&mut a, ItemRef::Task(tid(4)), 100);
    let freed = a.compact();
    assert!(freed > 0);
    undo(&mut a, id, 101);
    assert_eq!(task_row(&a, 4), before);
}

#[test]
fn a_memo_delete_takes_its_change_records_and_what_they_kept() {
    let mut a = agenda();
    let id = delete(&mut a, ItemRef::Task(tid(5)), 100);
    put(
        &mut a,
        101,
        AT,
        Op::MemoDelete {
            memo: 9,
            keep_items: true,
        },
    );
    assert!(a.change(id).is_none() && a.kept(id).is_none());
}

#[test]
fn an_item_deleted_by_another_memo_comes_back_as_source_deleted_once_its_own_memo_is_gone() {
    let mut a = agenda();
    let id = delete(&mut a, ItemRef::Task(tid(4)), 100);
    put(
        &mut a,
        101,
        AT,
        Op::MemoDelete {
            memo: 5,
            keep_items: false,
        },
    );
    undo(&mut a, id, 102);
    assert_eq!(a.task(tid(4)).unwrap().source, Source::Deleted);
}

#[test]
fn the_undo_of_a_delete_is_planned_and_applied_like_any_other() {
    let mut a = agenda();
    let id = delete(&mut a, ItemRef::Task(tid(4)), 100);
    let env = Env {
        now: Some(UnixSecs::new(AT + 50)),
        zone: "Europe/Berlin",
    };
    let planned = plan_undo(&a, id, false, &env).expect("a delete is undoable");
    assert!(matches!(planned.op, Op::ChangeUndo { id: raw } if raw == id.get()));
    let record = Record {
        src: None,
        cmd: None,
        seq: 101,
        at: planned.at.get(),
        op: planned.op,
    };
    validate(&a, &record).expect("validates");
    apply(&mut a, &record).expect("applies");
    assert!(a.task(tid(4)).is_some());
    assert_eq!(plan_undo(&a, id, false, &env), Err(Rejected::Unchanged));
}

#[test]
fn a_question_whose_only_candidate_was_deleted_is_an_orphan() {
    let mut a = agenda();
    let mut m = memo(9);
    let mut asked = super::fixture::question(1, 9);
    asked.candidates = vec![ItemRow::Task(5)];
    m.tasks = vec![];
    put(
        &mut a,
        90,
        AT,
        commit(
            m,
            Outcome {
                questions: vec![asked],
                ..Outcome::default()
            },
        ),
    );
    assert!(orphans(&a).is_empty());
    delete(&mut a, ItemRef::Task(tid(5)), 91);
    assert_eq!(orphans(&a).len(), 1);
}

#[test]
fn an_undo_without_room_is_refused_for_the_kind_that_is_full() {
    let mut a = agenda();
    let id = delete(&mut a, ItemRef::Task(tid(5)), 100);
    let free = a.slots().tasks;
    for n in 0..free {
        let mut filler = task(1_000 + n as u32, "filler", 1);
        filler.created = 1;
        let record = Record {
            src: None,
            cmd: None,
            seq: 200 + n as u64,
            at: AT,
            op: Op::TaskSet { task: filler },
        };
        apply(&mut a, &record).expect("fills");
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
        Err(Error::Agenda(Model::Full(Kind::Task)))
    );
}

/// The restored task owns its reminder list: a state set on it afterwards (a `reminder` record
/// edits the list in place) must not reach the copy the delete kept, or the live agenda and the
/// fold of the same records from a snapshot taken after the undo would differ (found by the
/// property test).
#[test]
fn a_reminder_answered_after_the_undo_does_not_change_what_the_delete_kept() {
    let mut a = agenda();
    let id = delete(&mut a, ItemRef::Task(tid(4)), 100);
    undo(&mut a, id, 101);
    let snapshot = canon(&a, 101);
    let kept_before = ChangeRow::of(&a, a.change(id).unwrap());
    let answer = Op::Reminder {
        item: ItemRow::Task(4),
        index: 0,
        state: ReminderStateRow::Alerted,
    };
    put(&mut a, 102, AT + 20, answer.clone());
    assert!(matches!(
        task_row(&a, 4).body.reminders[0].state,
        ReminderStateRow::Alerted
    ));
    assert_eq!(
        ChangeRow::of(&a, a.change(id).unwrap()),
        kept_before,
        "the record keeps the item as it was deleted"
    );
    let mut from_snapshot = read_snapshot(&snapshot).expect("reads").agenda;
    put(&mut from_snapshot, 102, AT + 20, answer);
    assert_eq!(canon(&from_snapshot, 102), canon(&a, 102));
}

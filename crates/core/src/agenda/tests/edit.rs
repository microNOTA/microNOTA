// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Page edits, undo, drop, `YES` and a memo's delete as records: each plan is applied with the
//! journal's own `apply`, so what the tests see is what the fold would make.

use super::model::{date, ts};
use crate::agenda::change::{apply as change_apply, Change};
use crate::agenda::edit::{
    memo_items, orphans, plan_delete_memo, plan_drop, plan_edit, plan_pick, plan_undo, plan_yes,
    Edit, Env, EventForm, Planned, Rejected, TaskForm,
};
use crate::agenda::journal::{
    apply, validate, EndRow, Op, Record, ReminderRow, ReminderSpecRow, ReminderStateRow,
};
use crate::agenda::model::{
    Agenda, ChangeKind, DayWord, EventId, ItemRef, MemoRecord, Origin, Pending, ProjectId,
    QuestionId, Reminder, ReminderSpec, ReminderState, Source, Task, TaskBody, TaskId,
};
use crate::agenda::question::{ask, Ask, Why};
use crate::date::CivilDate;
use crate::recording::RecordingId;
use crate::settings::Invalid;
use crate::time::UnixSecs;

const ZONE: &str = "Europe/Berlin";

fn rec(n: u32) -> RecordingId {
    RecordingId::new(n).unwrap()
}

fn env(now: i64) -> Env<'static> {
    Env {
        now: Some(ts(now)),
        zone: ZONE,
    }
}

fn form() -> TaskForm {
    TaskForm {
        title: "  Call the dentist ".into(),
        description: String::new(),
        project: ProjectId::INBOX.get(),
        tags: Vec::new(),
        priority: 2,
        due_date: Some("2026-11-03".into()),
        due_time: Some("09:30".into()),
        reminders: Vec::new(),
        done: false,
    }
}

fn event_form() -> EventForm {
    EventForm {
        title: "Dinner".into(),
        start_date: Some("2026-11-04".into()),
        start_time: Some("19:00".into()),
        end: EndRow::Length(90),
        place: "Home".into(),
        people: vec!["Sam".into()],
        notes: String::new(),
        reminders: Vec::new(),
    }
}

/// Applies a plan like the app does once the card has the record.
fn store(a: &mut Agenda, planned: &Planned) {
    let record = Record {
        src: None,
        cmd: None,
        seq: 1,
        at: planned.at.get(),
        op: planned.op.clone(),
    };
    validate(a, &record).expect("the plan validates");
    apply(a, &record).expect("and applies");
}

fn add_task(a: &mut Agenda, edit_form: TaskForm, now: i64) -> TaskId {
    let planned = plan_edit(a, &Edit::NewTask(edit_form), &env(now)).unwrap();
    let id = a.next_ids().task;
    store(a, &planned);
    TaskId::new(id).unwrap()
}

fn add_event(a: &mut Agenda, now: i64) -> EventId {
    let planned = plan_edit(a, &Edit::NewEvent(event_form()), &env(now)).unwrap();
    let id = a.next_ids().event;
    store(a, &planned);
    EventId::new(id).unwrap()
}

fn memo(a: &mut Agenda, n: u32) -> RecordingId {
    let model = a.intern_model("gpt-test").unwrap();
    let record = MemoRecord {
        memo: rec(n),
        title: a.add_text("A memo").unwrap(),
        summary: Default::default(),
        tags: Default::default(),
        people: Default::default(),
        projects: Default::default(),
        tasks: Default::default(),
        events: Default::default(),
        changes: Default::default(),
        notes: Default::default(),
        model,
        schema: 2,
        at: ts(1_000),
        usage: None,
    };
    a.add_memo(record).unwrap();
    rec(n)
}

fn notes(a: &Agenda, memo: RecordingId) -> Vec<String> {
    let record = a.memo(memo).unwrap();
    a.texts(record.notes).map(str::to_owned).collect()
}

fn question(a: &mut Agenda, memo: RecordingId, candidates: &[ItemRef]) -> QuestionId {
    let phrase = a.add_text("the dentist task").unwrap();
    let pending = Pending::Change {
        kind: ChangeKind::Done,
        phrase,
        new_date: None,
        new_clock: None,
        origin: Origin::Unknown,
    };
    let new = Ask {
        memo,
        text: "Which one?",
        pending,
        candidates,
        moment: None,
    };
    ask(a, &new, Some(ts(2_000))).unwrap()
}

// --- a task -------------------------------------------------------------------------------------

#[test]
fn a_new_task_is_stored_trimmed_in_the_device_zone_and_from_the_page() {
    let mut a = Agenda::new();
    let id = add_task(&mut a, form(), 5_000);
    let task = a.task(id).unwrap();
    assert_eq!(a.text(task.body.title), "Call the dentist");
    assert_eq!(
        (task.source, task.created, task.changed),
        (Source::Page, ts(5_000), ts(5_000))
    );
    let due = task.body.due.unwrap();
    assert_eq!((due.date, a.zone(due.zone)), (date(2026, 11, 3), ZONE));
    assert_eq!(task.body.priority, 2);
}

#[test]
fn the_fields_are_validated_with_the_reason_named() {
    let a = Agenda::new();
    let bad = |change: fn(&mut TaskForm)| {
        let mut f = form();
        change(&mut f);
        plan_edit(&a, &Edit::NewTask(f), &env(1)).unwrap_err()
    };
    assert_eq!(
        bad(|f| f.title = "   ".into()),
        Rejected::Invalid(Invalid::TitleEmpty)
    );
    assert!(matches!(
        bad(|f| f.title = "x".repeat(2_001)),
        Rejected::Invalid(Invalid::TextLong {
            chars: 2_001,
            max: 2_000
        })
    ));
    assert_eq!(
        bad(|f| f.priority = 6),
        Rejected::Invalid(Invalid::PriorityRange)
    );
    assert_eq!(
        bad(|f| f.due_date = Some("2026-02-30".into())),
        Rejected::Invalid(Invalid::DateInvalid)
    );
    assert_eq!(
        bad(|f| f.due_time = Some("24:00".into())),
        Rejected::Invalid(Invalid::TimeInvalid)
    );
    assert_eq!(
        bad(|f| (f.due_date, f.due_time) = (None, Some("09:00".into()))),
        Rejected::Invalid(Invalid::TimeWithoutDate)
    );
    assert_eq!(
        bad(|f| f.project = 9),
        Rejected::Invalid(Invalid::UnknownProject)
    );
    assert_eq!(
        bad(|f| f.tags = vec![4]),
        Rejected::Invalid(Invalid::UnknownTag)
    );
    assert_eq!(
        bad(|f| f.reminders = vec![ReminderRow {
            spec: ReminderSpecRow::At(crate::agenda::journal::WhenRow {
                date: "2026-11-03".into(),
                time: None,
                zone: ZONE.into(),
            }),
            state: ReminderStateRow::Pending,
            o: false,
        }]),
        Rejected::Invalid(Invalid::TimeInvalid),
        "an absolute reminder needs its time"
    );
}

#[test]
fn an_event_end_needs_a_start_and_comes_after_it() {
    let a = Agenda::new();
    let bad = |change: fn(&mut EventForm)| {
        let mut f = event_form();
        change(&mut f);
        plan_edit(&a, &Edit::NewEvent(f), &env(1)).unwrap_err()
    };
    let end = Rejected::Invalid(Invalid::EndInvalid);
    assert_eq!(bad(|f| (f.start_date, f.start_time) = (None, None)), end);
    assert_eq!(
        bad(|f| f.end = EndRow::Until {
            date: "2026-11-04".into(),
            time: Some("18:00".into())
        }),
        end
    );
    assert_eq!(bad(|f| f.end = EndRow::Length(0)), end);
    let undated = EventForm {
        start_date: None,
        start_time: None,
        end: EndRow::Point,
        ..event_form()
    };
    assert!(
        plan_edit(&a, &Edit::NewEvent(undated), &env(1)).is_ok(),
        "an undated event is accepted"
    );
}

#[test]
fn an_edit_with_another_stamp_is_refused_and_one_with_the_stamp_replaces_the_task() {
    let mut a = Agenda::new();
    let id = add_task(&mut a, form(), 5_000);
    let edit = |seen: i64, title: &str| Edit::Task {
        id,
        seen: ts(seen),
        form: TaskForm {
            title: title.into(),
            ..form()
        },
    };
    assert_eq!(
        plan_edit(&a, &edit(4_999, "Other"), &env(6_000)).unwrap_err(),
        Rejected::ChangedSince,
        "a stale stamp is refused"
    );
    let planned = plan_edit(&a, &edit(5_000, "Other"), &env(6_000)).unwrap();
    store(&mut a, &planned);
    let task = a.task(id).unwrap();
    assert_eq!(a.text(task.body.title), "Other");
    assert_eq!((task.created, task.changed), (ts(5_000), ts(6_000)));
    assert_eq!(
        plan_edit(&a, &edit(5_000, "Third"), &env(7_000)).unwrap_err(),
        Rejected::ChangedSince,
        "the second tab saw the old stamp"
    );
}

#[test]
fn a_stamp_rises_strictly_even_within_a_second() {
    let mut a = Agenda::new();
    let id = add_task(&mut a, form(), 5_000);
    let planned = plan_edit(
        &a,
        &Edit::TaskDone {
            id,
            seen: ts(5_000),
            done: true,
        },
        &env(5_000),
    )
    .unwrap();
    assert_eq!(planned.at, ts(5_001), "the stamp rises strictly");
    store(&mut a, &planned);
    assert_eq!(a.task(id).unwrap().changed, ts(5_001));
}

#[test]
fn done_and_reopened_keep_the_task_and_clear_the_done_time_on_reopen() {
    let mut a = Agenda::new();
    let id = add_task(&mut a, form(), 5_000);
    let planned = plan_edit(
        &a,
        &Edit::TaskDone {
            id,
            seen: ts(5_000),
            done: true,
        },
        &env(6_000),
    )
    .unwrap();
    store(&mut a, &planned);
    let task = a.task(id).unwrap();
    assert_eq!((task.done, task.done_at), (true, Some(ts(6_000))));
    let again = plan_edit(
        &a,
        &Edit::TaskDone {
            id,
            seen: ts(6_000),
            done: true,
        },
        &env(7_000),
    );
    assert_eq!(again.unwrap_err(), Rejected::Unchanged);
    let planned = plan_edit(
        &a,
        &Edit::TaskDone {
            id,
            seen: ts(6_000),
            done: false,
        },
        &env(7_000),
    )
    .unwrap();
    store(&mut a, &planned);
    let task = a.task(id).unwrap();
    assert_eq!(
        (task.done, task.done_at),
        (false, None),
        "reopening clears the done time"
    );
    assert_eq!(a.text(task.body.title), "Call the dentist");
}

#[test]
fn moving_the_due_moment_makes_relative_reminders_pending_and_leaves_absolute_ones() {
    let mut a = Agenda::new();
    let reminders = vec![
        ReminderRow {
            spec: ReminderSpecRow::Before(30),
            state: ReminderStateRow::Pending,
            o: false,
        },
        ReminderRow {
            spec: ReminderSpecRow::At(crate::agenda::journal::WhenRow {
                date: "2026-11-02".into(),
                time: Some("08:00".into()),
                zone: ZONE.into(),
            }),
            state: ReminderStateRow::Pending,
            o: false,
        },
    ];
    let id = add_task(
        &mut a,
        TaskForm {
            reminders: reminders.clone(),
            ..form()
        },
        5_000,
    );
    let list = a.task(id).unwrap().body.reminders;
    for r in a.reminders_mut(list) {
        r.state = ReminderState::Alerted;
    }
    let states = |a: &Agenda| -> Vec<ReminderState> {
        a.reminders(a.task(id).unwrap().body.reminders)
            .iter()
            .map(|r: &Reminder| r.state)
            .collect()
    };
    assert_eq!(states(&a), [ReminderState::Alerted, ReminderState::Alerted]);
    let same = Edit::Task {
        id,
        seen: ts(5_000),
        form: TaskForm {
            reminders: reminders.clone(),
            priority: 3,
            ..form()
        },
    };
    let planned = plan_edit(&a, &same, &env(6_000)).unwrap();
    store(&mut a, &planned);
    assert_eq!(
        states(&a),
        [ReminderState::Alerted, ReminderState::Alerted],
        "the due moment did not move"
    );
    let moved = Edit::Task {
        id,
        seen: ts(6_000),
        form: TaskForm {
            reminders,
            due_date: Some("2026-11-10".into()),
            ..form()
        },
    };
    let planned = plan_edit(&a, &moved, &env(7_000)).unwrap();
    store(&mut a, &planned);
    assert_eq!(
        states(&a),
        [ReminderState::Pending, ReminderState::Alerted],
        "only the relative one follows the item"
    );
    assert!(matches!(
        a.reminders(a.task(id).unwrap().body.reminders)[0].spec,
        ReminderSpec::Before(30)
    ));
}

fn at_row(date: &str, time: &str) -> ReminderRow {
    ReminderRow {
        spec: ReminderSpecRow::At(crate::agenda::journal::WhenRow {
            date: date.into(),
            time: Some(time.into()),
            zone: ZONE.into(),
        }),
        state: ReminderStateRow::Pending,
        o: false,
    }
}

fn at_dates(
    a: &Agenda,
    list: crate::agenda::arena::List<Reminder>,
) -> Vec<(String, ReminderState)> {
    a.reminders(list)
        .iter()
        .map(|r| match r.spec {
            ReminderSpec::At { date, clock, .. } => (format!("{date} {clock}"), r.state),
            ReminderSpec::Before(m) => (format!("-{m}"), r.state),
        })
        .collect()
}

#[test]
fn the_pages_edit_and_drag_take_the_fixed_reminder_of_the_old_due_day_along() {
    // the page's form (a drag sends the same form with the date changed).
    let mut a = Agenda::new();
    let reminders = vec![
        at_row("2026-11-05", "08:30"),
        at_row("2026-11-03", "18:00"),
        ReminderRow {
            spec: ReminderSpecRow::Before(30),
            state: ReminderStateRow::Pending,
            o: false,
        },
    ];
    let id = add_task(
        &mut a,
        TaskForm {
            due_date: Some("2026-11-05".into()),
            reminders: reminders.clone(),
            ..form()
        },
        5_000,
    );
    let list = a.task(id).unwrap().body.reminders;
    for r in a.reminders_mut(list) {
        r.state = ReminderState::Alerted;
    }
    let moved = Edit::Task {
        id,
        seen: ts(5_000),
        form: TaskForm {
            due_date: Some("2026-11-04".into()),
            reminders,
            ..form()
        },
    };
    let planned = plan_edit(&a, &moved, &env(6_000)).unwrap();
    store(&mut a, &planned);
    let list = a.task(id).unwrap().body.reminders;
    assert_eq!(
        at_dates(&a, list),
        [
            ("2026-11-04 08:30".to_owned(), ReminderState::Pending),
            ("2026-11-03 18:00".to_owned(), ReminderState::Alerted),
            ("-30".to_owned(), ReminderState::Pending),
        ]
    );
}

#[test]
fn a_deleted_task_is_gone_and_a_second_delete_says_so() {
    let mut a = Agenda::new();
    let id = add_task(&mut a, form(), 5_000);
    let delete = Edit::TaskDelete {
        id,
        seen: ts(5_000),
    };
    assert_eq!(
        plan_edit(&a, &Edit::TaskDelete { id, seen: ts(1) }, &env(6_000)).unwrap_err(),
        Rejected::ChangedSince
    );
    let planned = plan_edit(&a, &delete, &env(6_000)).unwrap();
    store(&mut a, &planned);
    assert!(a.task(id).is_none());
    assert_eq!(
        plan_edit(&a, &delete, &env(7_000)).unwrap_err(),
        Rejected::Gone
    );
}

#[test]
fn a_task_edit_keeps_its_memo_link_and_names_the_memo_for_its_open_copy() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let title = a.add_text("from a memo").unwrap();
    let id = a
        .add_task(|id| {
            Task::new(
                id,
                TaskBody::new(title, ProjectId::INBOX),
                Source::Memo(m),
                ts(1_000),
            )
        })
        .unwrap();
    let edit = Edit::Task {
        id,
        seen: ts(1_000),
        form: form(),
    };
    let planned = plan_edit(&a, &edit, &env(2_000)).unwrap();
    assert_eq!(planned.memos, [m], "the open copy follows");
    store(&mut a, &planned);
    assert_eq!(a.task(id).unwrap().source, Source::Memo(m));
}

// --- events ---------------------------------------------------------------------------------

#[test]
fn an_event_is_created_edited_and_deleted_with_the_stamp_rule() {
    let mut a = Agenda::new();
    let id = add_event(&mut a, 5_000);
    let event = a.event(id).unwrap();
    assert_eq!(
        (a.text(event.title), a.text(event.place)),
        ("Dinner", "Home")
    );
    assert_eq!(event.source, Source::Page);
    let edit = |seen: i64| Edit::Event {
        id,
        seen: ts(seen),
        form: EventForm {
            title: "Late dinner".into(),
            ..event_form()
        },
    };
    assert_eq!(
        plan_edit(&a, &edit(1), &env(6_000)).unwrap_err(),
        Rejected::ChangedSince
    );
    let planned = plan_edit(&a, &edit(5_000), &env(6_000)).unwrap();
    store(&mut a, &planned);
    let event = a.event(id).unwrap();
    assert_eq!(
        (a.text(event.title), event.changed, event.created),
        ("Late dinner", ts(6_000), ts(5_000))
    );
    let planned = plan_edit(
        &a,
        &Edit::EventDelete {
            id,
            seen: ts(6_000),
        },
        &env(7_000),
    )
    .unwrap();
    store(&mut a, &planned);
    assert!(a.event(id).is_none());
}

// --- undo -----------------------------------------------------------------------------------

fn changed_task(a: &mut Agenda) -> (TaskId, crate::agenda::model::ChangeId, RecordingId) {
    let m = memo(a, 7);
    let id = add_task(a, form(), 5_000);
    let zone = a.intern_zone(ZONE).unwrap();
    let phrase = a.add_text("the dentist").unwrap();
    let change = Change {
        kind: ChangeKind::Done,
        item: ItemRef::Task(id),
        memo: m,
        phrase,
        new_date: None,
        new_clock: None,
        zone,
    };
    let record = change_apply(a, &change, Some(ts(6_000))).unwrap();
    (id, record.id, m)
}

#[test]
fn an_undo_of_a_clean_item_restores_it_and_marks_the_change_undone() {
    let mut a = Agenda::new();
    let (id, change, m) = changed_task(&mut a);
    assert!(a.task(id).unwrap().done);
    let planned = plan_undo(&a, change, false, &env(7_000)).unwrap();
    assert_eq!(planned.memos, [m]);
    store(&mut a, &planned);
    assert!(!a.task(id).unwrap().done);
    assert!(a.change(change).unwrap().undone);
    assert_eq!(
        plan_undo(&a, change, true, &env(8_000)).unwrap_err(),
        Rejected::Unchanged
    );
}

#[test]
fn an_undo_of_an_item_edited_since_asks_first_and_goes_through_with_anyway() {
    let mut a = Agenda::new();
    let (id, change, _) = changed_task(&mut a);
    let seen = a.task(id).unwrap().changed;
    let edit = Edit::Task {
        id,
        seen,
        form: TaskForm {
            title: "Edited".into(),
            done: true,
            ..form()
        },
    };
    let planned = plan_edit(&a, &edit, &env(7_000)).unwrap();
    store(&mut a, &planned);
    assert_eq!(
        plan_undo(&a, change, false, &env(8_000)).unwrap_err(),
        Rejected::ChangedSince,
        "Changed since. Undo anyway?"
    );
    let planned = plan_undo(&a, change, true, &env(8_000)).unwrap();
    store(&mut a, &planned);
    let task = a.task(id).unwrap();
    assert_eq!(
        (task.done, a.text(task.body.title)),
        (false, "Edited"),
        "only the fields it set"
    );
    assert_eq!(task.changed, ts(8_000));
}

#[test]
fn an_undo_of_a_deleted_item_is_not_offered() {
    let mut a = Agenda::new();
    let (id, change, _) = changed_task(&mut a);
    let seen = a.task(id).unwrap().changed;
    let planned = plan_edit(&a, &Edit::TaskDelete { id, seen }, &env(7_000)).unwrap();
    store(&mut a, &planned);
    assert_eq!(
        plan_undo(&a, change, true, &env(8_000)).unwrap_err(),
        Rejected::Gone
    );
}

// --- questions ------------------------------------------------------------------------------

#[test]
fn a_drop_discards_the_question_notes_it_and_hands_back_the_answer_recording() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let t = add_task(&mut a, form(), 5_000);
    let q = question(&mut a, m, &[ItemRef::Task(t)]);
    a.question_mut(q).unwrap().answer = Some(rec(9));
    let planned = plan_drop(&a, q, Why::Dropped, &env(6_000)).unwrap();
    assert_eq!(planned.answers, [rec(9)], "the answer recording goes");
    store(&mut a, &planned);
    assert!(a.question(q).is_none());
    assert_eq!(notes(&a, m).len(), 1);
    assert!(
        !a.task(t).unwrap().done,
        "the pending change was never applied"
    );
    assert_eq!(
        plan_drop(&a, q, Why::Dropped, &env(7_000)).unwrap_err(),
        Rejected::Gone
    );
}

#[test]
fn yes_applies_the_single_candidates_change_without_an_answer() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let t = add_task(&mut a, form(), 5_000);
    let q = question(&mut a, m, &[ItemRef::Task(t)]);
    let planned = plan_yes(&a, q, &env(6_000)).unwrap();
    assert_eq!(planned.memos, [m]);
    store(&mut a, &planned);
    assert!(a.task(t).unwrap().done);
    assert!(a.question(q).is_none());
    let changes: Vec<_> = a.changes().collect();
    assert_eq!(changes.len(), 1);
    assert_eq!(
        (changes[0].memo, changes[0].item, changes[0].stamp),
        (m, ItemRef::Task(t), ts(6_000))
    );
    assert_eq!(
        a.ids(a.memo(m).unwrap().changes).count(),
        1,
        "listed on the memo"
    );
}

#[test]
fn yes_is_offered_for_exactly_one_candidate_of_a_change() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let (t1, t2) = (
        add_task(&mut a, form(), 5_000),
        add_task(&mut a, form(), 5_000),
    );
    let two = question(&mut a, m, &[ItemRef::Task(t1), ItemRef::Task(t2)]);
    assert_eq!(
        plan_yes(&a, two, &env(6_000)).unwrap_err(),
        Rejected::NotOffered
    );
    assert_eq!(
        plan_yes(&a, QuestionId::new(99).unwrap(), &env(6_000)).unwrap_err(),
        Rejected::Gone
    );
}

#[test]
fn yes_on_an_item_that_changed_to_what_was_asked_closes_the_question_with_a_note() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let t = add_task(&mut a, form(), 5_000);
    let q = question(&mut a, m, &[ItemRef::Task(t)]);
    let planned = plan_edit(
        &a,
        &Edit::TaskDone {
            id: t,
            seen: ts(5_000),
            done: true,
        },
        &env(5_500),
    )
    .unwrap();
    store(&mut a, &planned);
    let planned = plan_yes(&a, q, &env(6_000)).unwrap();
    store(&mut a, &planned);
    assert!(a.question(q).is_none());
    assert_eq!(a.changes().count(), 0);
    assert_eq!(notes(&a, m).len(), 1, "as question::yes does");
}

#[test]
fn a_question_whose_candidates_are_all_gone_is_an_orphan_and_one_with_a_survivor_is_not() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let (t1, t2) = (
        add_task(&mut a, form(), 5_000),
        add_task(&mut a, form(), 5_000),
    );
    let both = question(&mut a, m, &[ItemRef::Task(t1), ItemRef::Task(t2)]);
    let planned = plan_edit(
        &a,
        &Edit::TaskDelete {
            id: t1,
            seen: ts(5_000),
        },
        &env(6_000),
    )
    .unwrap();
    store(&mut a, &planned);
    assert!(orphans(&a).is_empty());
    let planned = plan_edit(
        &a,
        &Edit::TaskDelete {
            id: t2,
            seen: ts(5_000),
        },
        &env(7_000),
    )
    .unwrap();
    store(&mut a, &planned);
    assert_eq!(
        orphans(&a),
        [both],
        "the question of a gone item is an orphan"
    );
    let planned = plan_drop(&a, both, Why::ItemDeleted, &env(8_000)).unwrap();
    store(&mut a, &planned);
    assert!(orphans(&a).is_empty());
}

// --- a memo's delete --------------------------------------------------------------------------

fn memo_with_items(a: &mut Agenda) -> (RecordingId, TaskId, EventId) {
    let m = memo(a, 7);
    let title = a.add_text("made").unwrap();
    let t = a
        .add_task(|id| {
            Task::new(
                id,
                TaskBody::new(title, ProjectId::INBOX),
                Source::Memo(m),
                ts(1_000),
            )
        })
        .unwrap();
    let e_title = a.add_text("meeting").unwrap();
    let e = a
        .add_event(|id| crate::agenda::model::Event::new(id, e_title, Source::Memo(m), ts(1_000)))
        .unwrap();
    (m, t, e)
}

#[test]
fn the_items_a_memo_made_are_counted_for_the_second_question() {
    let mut a = Agenda::new();
    let (m, _, _) = memo_with_items(&mut a);
    let other = memo(&mut a, 8);
    assert_eq!(memo_items(&a, m).tasks, 1);
    assert_eq!(memo_items(&a, m).events, 1);
    assert!(memo_items(&a, other).is_empty());
}

#[test]
fn yes_deletes_the_memo_its_items_its_questions_and_hands_back_their_answers() {
    let mut a = Agenda::new();
    let (m, t, e) = memo_with_items(&mut a);
    let q = question(&mut a, m, &[ItemRef::Task(t)]);
    a.question_mut(q).unwrap().answer = Some(rec(9));
    let planned = plan_delete_memo(&a, m, false, &env(6_000)).unwrap();
    assert_eq!(planned.answers, [rec(9)]);
    store(&mut a, &planned);
    assert!(a.memo(m).is_none() && a.task(t).is_none() && a.event(e).is_none());
    assert!(a.question(q).is_none());
}

#[test]
fn no_keeps_the_items_as_source_deleted_with_a_rising_stamp() {
    let mut a = Agenda::new();
    let (m, t, e) = memo_with_items(&mut a);
    let planned = plan_delete_memo(&a, m, true, &env(1_000)).unwrap();
    assert_eq!(planned.at, ts(1_001), "the kept items' stamps rise");
    store(&mut a, &planned);
    assert!(a.memo(m).is_none());
    assert_eq!(a.task(t).unwrap().source, Source::Deleted);
    assert_eq!(a.event(e).unwrap().source, Source::Deleted);
    assert_eq!(a.task(t).unwrap().changed, ts(1_001));
}

#[test]
fn a_delete_of_a_memo_with_no_result_is_gone() {
    let a = Agenda::new();
    assert_eq!(
        plan_delete_memo(&a, rec(3), false, &env(1)).unwrap_err(),
        Rejected::Gone
    );
}

#[test]
fn debug_prints_ids_and_never_words() {
    let edit = Edit::NewTask(form());
    assert_eq!(format!("{edit:?}"), "NewTask");
    let edit = Edit::Task {
        id: TaskId::new(4).unwrap(),
        seen: UnixSecs::new(1),
        form: form(),
    };
    let printed = format!("{edit:?} {:?} {:?}", form(), event_form());
    assert!(
        !printed.contains("dentist") && !printed.contains("Dinner"),
        "text stays out of Debug"
    );
}

#[test]
fn a_reschedule_applied_by_the_fold_makes_relative_reminders_pending_like_the_live_rule() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let id = add_task(
        &mut a,
        TaskForm {
            reminders: vec![ReminderRow {
                spec: ReminderSpecRow::Before(30),
                state: ReminderStateRow::Pending,
                o: false,
            }],
            ..form()
        },
        5_000,
    );
    let list = a.task(id).unwrap().body.reminders;
    a.reminders_mut(list)[0].state = ReminderState::Alerted;
    let phrase = a.add_text("move it").unwrap();
    let pending = Pending::Change {
        kind: ChangeKind::RescheduleTask,
        phrase,
        new_date: Some(date(2026, 11, 20)),
        new_clock: None,
        origin: Origin::Explicit,
    };
    let candidates = [ItemRef::Task(id)];
    let new = Ask {
        memo: m,
        text: "Which?",
        pending,
        candidates: &candidates,
        moment: None,
    };
    let q = ask(&mut a, &new, Some(ts(2_000))).unwrap();
    let planned = plan_yes(&a, q, &env(6_000)).unwrap();
    store(&mut a, &planned);
    let state = a.reminders(a.task(id).unwrap().body.reminders)[0].state;
    assert_eq!(state, ReminderState::Pending, "the same holds for the fold");
}

// --- the small hours' question -------------------------------------------

/// A task and an event on Wed 2026-11-04, each with a fixed reminder on that day, and the day
/// question over both: "tomorrow", Wed 4 Nov or Thu 5 Nov.
fn day_question(a: &mut Agenda) -> (RecordingId, QuestionId, TaskId, EventId) {
    let m = memo(a, 7);
    let t = add_task(
        a,
        TaskForm {
            due_date: Some("2026-11-04".into()),
            due_time: None,
            reminders: vec![at_row("2026-11-04", "08:30")],
            ..form()
        },
        5_000,
    );
    let e = add_event_with(a, vec![at_row("2026-11-04", "18:00")], 5_100);
    let new = Ask {
        memo: m,
        text: "",
        pending: Pending::Day {
            word: DayWord::Tomorrow,
            began: date(2026, 11, 4),
            other: date(2026, 11, 5),
        },
        candidates: &[ItemRef::Task(t), ItemRef::Event(e)],
        moment: None,
    };
    (m, ask(a, &new, Some(ts(5_200))).unwrap(), t, e)
}

fn add_event_with(a: &mut Agenda, reminders: Vec<ReminderRow>, now: i64) -> EventId {
    let planned = plan_edit(
        a,
        &Edit::NewEvent(EventForm {
            reminders,
            ..event_form()
        }),
        &env(now),
    )
    .unwrap();
    let id = a.next_ids().event;
    store(a, &planned);
    EventId::new(id).unwrap()
}

fn day_of_task(a: &Agenda, t: TaskId) -> CivilDate {
    a.task(t).unwrap().body.due.unwrap().date
}

fn day_of_event(a: &Agenda, e: EventId) -> CivilDate {
    a.event(e).unwrap().start.unwrap().date
}

#[test]
fn pick_two_moves_every_candidate_and_its_fixed_reminders_as_one_record_and_one_undo_takes_it_back()
{
    let mut a = Agenda::new();
    let (m, q, t, e) = day_question(&mut a);
    let planned = plan_pick(&a, q, 2, &env(6_000)).unwrap();
    assert_eq!(planned.memos, [m]);
    assert!(
        matches!(planned.op, Op::QuestionPick { n: 2, .. }),
        "{:?}",
        planned.op
    );
    store(&mut a, &planned);

    assert!(a.question(q).is_none());
    assert_eq!(day_of_task(&a, t), date(2026, 11, 5));
    assert_eq!(day_of_event(&a, e), date(2026, 11, 5));
    let task_reminders = a.task(t).unwrap().body.reminders;
    assert_eq!(
        at_dates(&a, task_reminders),
        [("2026-11-05 08:30".to_owned(), ReminderState::Pending)]
    );
    let event_reminders = a.event(e).unwrap().reminders;
    assert_eq!(
        at_dates(&a, event_reminders),
        [("2026-11-05 18:00".to_owned(), ReminderState::Pending)]
    );
    let changes: Vec<_> = a.changes().copied().collect();
    assert_eq!(changes.len(), 1, "one record for both");
    assert_eq!(a.parts(changes[0].id).len(), 1, "two legs");
    assert_eq!(a.ids(a.memo(m).unwrap().changes).count(), 1);

    let undo = plan_undo(&a, changes[0].id, false, &env(7_000)).unwrap();
    store(&mut a, &undo);
    assert_eq!(day_of_task(&a, t), date(2026, 11, 4));
    assert_eq!(day_of_event(&a, e), date(2026, 11, 4));
    let task_reminders = a.task(t).unwrap().body.reminders;
    assert_eq!(
        at_dates(&a, task_reminders),
        [("2026-11-04 08:30".to_owned(), ReminderState::Pending)]
    );
    let event_reminders = a.event(e).unwrap().reminders;
    assert_eq!(
        at_dates(&a, event_reminders),
        [("2026-11-04 18:00".to_owned(), ReminderState::Pending)]
    );
}

#[test]
fn pick_one_only_ends_the_question() {
    let mut a = Agenda::new();
    let (_, q, t, e) = day_question(&mut a);
    let planned = plan_pick(&a, q, 1, &env(6_000)).unwrap();
    store(&mut a, &planned);
    assert!(a.question(q).is_none());
    assert_eq!(a.changes().count(), 0);
    assert_eq!(day_of_task(&a, t), date(2026, 11, 4));
    assert_eq!(day_of_event(&a, e), date(2026, 11, 4));
}

#[test]
fn a_candidate_edited_since_stays_where_it_is_and_the_memo_says_so() {
    let mut a = Agenda::new();
    let (m, q, t, e) = day_question(&mut a);
    let seen = a.task(t).unwrap().changed;
    let edit = Edit::Task {
        id: t,
        seen,
        form: TaskForm {
            due_date: Some("2026-11-09".into()),
            due_time: None,
            ..form()
        },
    };
    let planned = plan_edit(&a, &edit, &env(5_500)).unwrap();
    store(&mut a, &planned);

    let planned = plan_pick(&a, q, 2, &env(6_000)).unwrap();
    store(&mut a, &planned);
    assert_eq!(day_of_task(&a, t), date(2026, 11, 9), "left alone");
    assert_eq!(
        day_of_event(&a, e),
        date(2026, 11, 5),
        "the other one moved"
    );
    assert_eq!(a.changes().count(), 1);
    assert_eq!(notes(&a, m), ["Left on its day, changed since"]);
}

#[test]
fn pick_two_with_nothing_left_to_move_ends_the_question_with_a_note() {
    let mut a = Agenda::new();
    let (m, q, t, e) = day_question(&mut a);
    let seen = a.task(t).unwrap().changed;
    let edit = Edit::Task {
        id: t,
        seen,
        form: TaskForm {
            due_date: Some("2026-11-09".into()),
            ..form()
        },
    };
    let planned = plan_edit(&a, &edit, &env(5_500)).unwrap();
    store(&mut a, &planned);
    let seen = a.event(e).unwrap().changed;
    let edit = Edit::Event {
        id: e,
        seen,
        form: EventForm {
            start_date: Some("2026-11-09".into()),
            ..event_form()
        },
    };
    let planned = plan_edit(&a, &edit, &env(5_600)).unwrap();
    store(&mut a, &planned);
    let planned = plan_pick(&a, q, 2, &env(6_000)).unwrap();
    store(&mut a, &planned);
    assert!(a.question(q).is_none());
    assert_eq!(a.changes().count(), 0);
    assert_eq!(notes(&a, m).len(), 1);
}

#[test]
fn a_pick_is_for_the_day_question_and_for_one_or_two_only() {
    let mut a = Agenda::new();
    let (m, q, t, _) = day_question(&mut a);
    assert_eq!(
        plan_pick(&a, q, 0, &env(6_000)).unwrap_err(),
        Rejected::NotOffered
    );
    assert_eq!(
        plan_pick(&a, q, 3, &env(6_000)).unwrap_err(),
        Rejected::NotOffered
    );
    let other = question(&mut a, m, &[ItemRef::Task(t)]);
    assert_eq!(
        plan_pick(&a, other, 1, &env(6_000)).unwrap_err(),
        Rejected::NotOffered
    );
    assert_eq!(
        plan_pick(&a, QuestionId::new(99).unwrap(), 1, &env(6_000)).unwrap_err(),
        Rejected::Gone
    );
}

#[test]
fn a_question_pick_record_that_does_not_fit_its_question_is_refused() {
    let mut a = Agenda::new();
    let (m, q, t, _) = day_question(&mut a);
    let record = |op| Record {
        src: None,
        cmd: None,
        seq: 1,
        at: 6_000,
        op,
    };
    let planned = plan_pick(&a, q, 2, &env(6_000)).unwrap();
    let Op::QuestionPick { outcome, .. } = planned.op else {
        panic!("a pick");
    };
    let with = |id, n, outcome| Op::QuestionPick { id, n, outcome };
    assert!(
        validate(&a, &record(with(q.get(), 1, outcome.clone()))).is_err(),
        "1 moves nothing"
    );
    assert!(validate(&a, &record(with(q.get(), 3, outcome.clone()))).is_err());
    assert!(validate(&a, &record(with(99, 2, outcome.clone()))).is_err());
    let other = question(&mut a, m, &[ItemRef::Task(t)]);
    assert!(validate(&a, &record(with(other.get(), 2, outcome.clone()))).is_err());
    assert!(validate(&a, &record(with(q.get(), 2, outcome))).is_ok());
}

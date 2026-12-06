// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Candidates, apply and undo of the four voice changes.

use super::model::{date, ts};
use crate::agenda::change::{
    apply, candidates, undo, undo_check, Change, Recorded, Refused, UndoCheck, UndoError,
};
use crate::agenda::model::{
    Agenda, ChangeKind, End, Event, EventId, Fields, ItemRef, ProjectId, Reminder, ReminderSpec,
    Source, Sym, Task, TaskBody, TaskId, When,
};
use crate::date::{CivilDate, Clock};
use crate::params::{P_EDIT_CANDIDATES, P_TASKS_DONE_DAYS};
use crate::recording::RecordingId;
use crate::time::UnixSecs;

const DAY: i64 = 86_400;

fn memo() -> RecordingId {
    RecordingId::new(7).unwrap()
}

fn clock(h: u8, m: u8) -> Option<Clock> {
    Clock::new(h, m)
}

/// A task due on `due` (and `at`), optionally done at `done_at`.
fn task(a: &mut Agenda, title: &str, due: Option<(CivilDate, Option<Clock>)>) -> TaskId {
    let zone = a.intern_zone("Europe/Berlin").unwrap();
    let title = a.add_text(title).unwrap();
    let body = TaskBody {
        due: due.map(|(date, clock)| When { date, clock, zone }),
        ..TaskBody::new(title, ProjectId::INBOX)
    };
    a.add_task(|id| Task::new(id, body, Source::Page, ts(1_000)))
        .unwrap()
}

fn done_task(a: &mut Agenda, title: &str, done_at: Option<UnixSecs>) -> TaskId {
    let id = task(a, title, None);
    let t = a.task_mut(id).unwrap();
    (t.done, t.done_at) = (true, done_at);
    id
}

fn event(
    a: &mut Agenda,
    title: &str,
    start: Option<(CivilDate, Option<Clock>)>,
    end: End,
) -> EventId {
    let zone = a.intern_zone("Europe/Berlin").unwrap();
    let title = a.add_text(title).unwrap();
    a.add_event(|id| Event {
        start: start.map(|(date, clock)| When { date, clock, zone }),
        end,
        ..Event::new(id, title, Source::Page, ts(1_000))
    })
    .unwrap()
}

fn berlin(a: &mut Agenda) -> Sym {
    a.intern_zone("Europe/Berlin").unwrap()
}

fn change(a: &mut Agenda, kind: ChangeKind, item: ItemRef) -> Change {
    Change {
        kind,
        item,
        memo: memo(),
        phrase: a.add_text("the dentist task").unwrap(),
        new_date: None,
        new_clock: None,
        zone: berlin(a),
    }
}

fn recorded(day: CivilDate, at: i64) -> Option<Recorded> {
    Some(Recorded { day, at: ts(at) })
}

fn titles(a: &Agenda, list: &[crate::agenda::change::Candidate]) -> Vec<String> {
    list.iter().map(|c| a.text(c.title).to_string()).collect()
}

// --- candidates ---------------------------------------------------------------------------------

#[test]
fn open_tasks_are_the_candidates_of_done_and_of_a_task_reschedule() {
    let mut a = Agenda::new();
    task(&mut a, "open", None);
    done_task(&mut a, "finished", None);
    for kind in [ChangeKind::Done, ChangeKind::RescheduleTask] {
        let list = candidates(kind, &a, None);
        assert_eq!(titles(&a, &list), ["open"]);
        assert_eq!(list[0].project, Some(ProjectId::INBOX));
    }
}

#[test]
fn nearest_date_first_undated_last_ties_in_id_order() {
    let mut a = Agenda::new();
    task(&mut a, "undated", None);
    task(&mut a, "far", Some((date(2026, 12, 1), None)));
    task(&mut a, "day after", Some((date(2026, 10, 27), clock(9, 0))));
    task(&mut a, "day before", Some((date(2026, 10, 25), None)));
    task(&mut a, "same day", Some((date(2026, 10, 26), None)));
    let list = candidates(
        ChangeKind::Done,
        &a,
        recorded(date(2026, 10, 26), 5_000_000),
    );
    assert_eq!(
        titles(&a, &list),
        ["same day", "day after", "day before", "far", "undated"]
    );
    assert_eq!(list[1].date, Some(date(2026, 10, 27)));
    assert_eq!(list[1].clock, clock(9, 0));
}

#[test]
fn without_a_clock_nothing_is_filtered_by_time_and_dated_items_keep_id_order() {
    let mut a = Agenda::new();
    task(&mut a, "later", Some((date(2026, 12, 1), None)));
    task(&mut a, "earlier", Some((date(2020, 1, 1), None)));
    done_task(&mut a, "ancient", Some(ts(5)));
    let list = candidates(ChangeKind::Done, &a, None);
    assert_eq!(titles(&a, &list), ["later", "earlier"]);
    let reopen = candidates(ChangeKind::Reopen, &a, None);
    assert_eq!(titles(&a, &reopen), ["ancient"]);
}

#[test]
fn reopen_offers_tasks_done_in_the_last_p_tasks_done_days() {
    let mut a = Agenda::new();
    let now = 100 * DAY;
    let window = i64::from(P_TASKS_DONE_DAYS) * DAY;
    done_task(&mut a, "just inside", Some(ts(now - window)));
    done_task(&mut a, "just outside", Some(ts(now - window - 1)));
    done_task(&mut a, "no clock then", None);
    task(&mut a, "still open", None);
    let list = candidates(ChangeKind::Reopen, &a, recorded(date(2026, 10, 26), now));
    assert_eq!(titles(&a, &list), ["just inside", "no clock then"]);
}

#[test]
fn an_event_reschedule_offers_events_from_the_recording_day_on_and_the_undated() {
    let mut a = Agenda::new();
    event(
        &mut a,
        "yesterday",
        Some((date(2026, 10, 25), clock(12, 0))),
        End::Point,
    );
    event(
        &mut a,
        "today",
        Some((date(2026, 10, 26), None)),
        End::Point,
    );
    event(&mut a, "undated", None, End::Point);
    event(
        &mut a,
        "friday",
        Some((date(2026, 10, 30), clock(12, 0))),
        End::Length(60),
    );
    let list = candidates(
        ChangeKind::RescheduleEvent,
        &a,
        recorded(date(2026, 10, 26), 5_000_000),
    );
    assert_eq!(titles(&a, &list), ["today", "friday", "undated"]);
    assert!(list.iter().all(|c| c.project.is_none()));
    assert!(matches!(list[0].item, ItemRef::Event(_)));
}

#[test]
fn at_most_p_edit_candidates_are_offered_the_nearest_ones() {
    let mut a = Agenda::new();
    let first = date(2026, 1, 1);
    for n in 0..i64::try_from(P_EDIT_CANDIDATES + 50).unwrap() {
        let d = CivilDate::from_days(first.days() + n).unwrap();
        task(&mut a, &format!("t{n}"), Some((d, None)));
    }
    let list = candidates(ChangeKind::Done, &a, recorded(first, 5_000_000));
    assert_eq!(list.len(), P_EDIT_CANDIDATES);
    assert_eq!(a.text(list[0].title), "t0");
    assert_eq!(a.text(list[P_EDIT_CANDIDATES - 1].title), "t199");
}

// --- apply: done and reopen ---------------------------------------------------------------------

#[test]
fn done_marks_the_task_and_records_before_and_after() {
    let mut a = Agenda::new();
    let id = task(&mut a, "Call the dentist", None);
    let c = change(&mut a, ChangeKind::Done, ItemRef::Task(id));
    let record = apply(&mut a, &c, Some(ts(5_000))).unwrap();

    let t = a.task(id).unwrap();
    assert!(t.done);
    assert_eq!((t.done_at, t.changed), (Some(ts(5_000)), ts(5_000)));
    assert_eq!(
        record.before,
        Fields::Done {
            done: false,
            done_at: None
        }
    );
    assert_eq!(
        record.after,
        Fields::Done {
            done: true,
            done_at: Some(ts(5_000))
        }
    );
    assert_eq!(
        (record.memo, record.kind, record.item),
        (memo(), ChangeKind::Done, ItemRef::Task(id))
    );
    assert_eq!(a.text(record.title), "Call the dentist");
    assert_eq!(a.text(record.phrase), "the dentist task");
    assert_eq!(
        (record.at, record.stamp, record.undone),
        (ts(5_000), ts(5_000), false)
    );
    assert_eq!(a.change(record.id), Some(&record));
}

#[test]
fn done_with_no_clock_leaves_done_at_empty() {
    let mut a = Agenda::new();
    let id = task(&mut a, "x", None);
    let c = change(&mut a, ChangeKind::Done, ItemRef::Task(id));
    let record = apply(&mut a, &c, None).unwrap();
    let t = a.task(id).unwrap();
    assert!(t.done && t.done_at.is_none());
    assert_eq!(record.stamp, t.changed);
    assert_eq!(t.changed, ts(1_001));
}

#[test]
fn reopen_clears_done_at_and_keeps_the_task() {
    let mut a = Agenda::new();
    let id = done_task(&mut a, "x", Some(ts(2_000)));
    let c = change(&mut a, ChangeKind::Reopen, ItemRef::Task(id));
    let record = apply(&mut a, &c, Some(ts(9_000))).unwrap();
    let t = a.task(id).unwrap();
    assert!(!t.done && t.done_at.is_none());
    assert_eq!(
        record.before,
        Fields::Done {
            done: true,
            done_at: Some(ts(2_000))
        }
    );
    assert_eq!(
        record.after,
        Fields::Done {
            done: false,
            done_at: None
        }
    );
}

#[test]
fn a_change_the_item_already_has_changes_nothing_and_records_nothing() {
    let mut a = Agenda::new();
    let open = task(&mut a, "open", None);
    let done = done_task(&mut a, "done", None);
    let c = change(&mut a, ChangeKind::Done, ItemRef::Task(done));
    assert_eq!(apply(&mut a, &c, Some(ts(5))), Err(Refused::NoChange));
    let c = change(&mut a, ChangeKind::Reopen, ItemRef::Task(open));
    assert_eq!(apply(&mut a, &c, Some(ts(5))), Err(Refused::NoChange));
    assert_eq!(a.changes().len(), 0);
    assert_eq!(a.task(open).unwrap().changed, ts(1_000));
}

#[test]
fn an_item_deleted_since_the_follow_up_is_not_found_and_nothing_is_recorded() {
    let mut a = Agenda::new();
    let id = task(&mut a, "gone", None);
    let c = change(&mut a, ChangeKind::Done, ItemRef::Task(id));
    a.remove_task(id);
    assert_eq!(apply(&mut a, &c, Some(ts(5))), Err(Refused::NotFound));
    let ev = event(&mut a, "gone too", None, End::Point);
    let mut c = change(&mut a, ChangeKind::RescheduleEvent, ItemRef::Event(ev));
    c.new_date = Some(date(2026, 11, 2));
    a.remove_event(ev);
    assert_eq!(apply(&mut a, &c, Some(ts(5))), Err(Refused::NotFound));
    assert_eq!(a.changes().len(), 0);
}

#[test]
fn a_kind_that_does_not_fit_the_item_is_refused() {
    let mut a = Agenda::new();
    let ev = event(&mut a, "lunch", None, End::Point);
    let c = change(&mut a, ChangeKind::Done, ItemRef::Event(ev));
    assert_eq!(apply(&mut a, &c, Some(ts(5))), Err(Refused::WrongKind));
    let id = task(&mut a, "t", None);
    let mut c = change(&mut a, ChangeKind::RescheduleEvent, ItemRef::Task(id));
    c.new_date = Some(date(2026, 11, 2));
    assert_eq!(apply(&mut a, &c, Some(ts(5))), Err(Refused::WrongKind));
}

// --- apply: reschedule a task -------------------------------------------------------------------

#[test]
fn a_task_reschedule_with_a_date_keeps_the_time_of_day() {
    let mut a = Agenda::new();
    let id = task(&mut a, "x", Some((date(2026, 10, 30), clock(15, 0))));
    let mut c = change(&mut a, ChangeKind::RescheduleTask, ItemRef::Task(id));
    c.new_date = Some(date(2026, 11, 2));
    let record = apply(&mut a, &c, Some(ts(5_000))).unwrap();
    let due = a.task(id).unwrap().body.due.unwrap();
    assert_eq!((due.date, due.clock), (date(2026, 11, 2), clock(15, 0)));
    assert!(matches!(record.before, Fields::Due(Some(w)) if w.date == date(2026, 10, 30)));
    assert_eq!(record.after, Fields::Due(Some(due)));
}

#[test]
fn a_reschedule_takes_the_fixed_reminders_of_the_old_due_day_along_and_undo_returns_them() {
    // due Thu 08:30 reminder, moved to Wed.
    let mut a = Agenda::new();
    let id = task(&mut a, "x", Some((date(2026, 11, 5), None)));
    let zone = berlin(&mut a);
    let at = |d: CivilDate, h, m| ReminderSpec::At {
        date: d,
        clock: Clock::new(h, m).unwrap(),
        zone,
    };
    let specs = [
        at(date(2026, 11, 5), 8, 30),
        at(date(2026, 11, 3), 18, 0),
        ReminderSpec::Before(30),
    ];
    let list = a
        .add_reminders(&specs.map(Reminder::new))
        .expect("the list fits");
    a.task_mut(id).unwrap().body.reminders = list;
    let mut c = change(&mut a, ChangeKind::RescheduleTask, ItemRef::Task(id));
    c.new_date = Some(date(2026, 11, 4));
    let record = apply(&mut a, &c, Some(ts(5_000))).unwrap();
    let specs_of = |a: &Agenda| -> Vec<ReminderSpec> {
        let list = a.task(id).unwrap().body.reminders;
        a.reminders(list).iter().map(|r| r.spec).collect()
    };
    assert_eq!(
        specs_of(&a),
        [
            at(date(2026, 11, 4), 8, 30),
            at(date(2026, 11, 3), 18, 0),
            ReminderSpec::Before(30)
        ]
    );
    undo(&mut a, record.id, Some(ts(6_000)), false).unwrap();
    assert_eq!(specs_of(&a), specs);
}

#[test]
fn a_time_alone_moves_the_time_of_day_and_keeps_the_date() {
    let mut a = Agenda::new();
    let id = task(&mut a, "x", Some((date(2026, 10, 30), clock(15, 0))));
    let mut c = change(&mut a, ChangeKind::RescheduleTask, ItemRef::Task(id));
    c.new_clock = clock(9, 30);
    apply(&mut a, &c, Some(ts(5_000))).unwrap();
    let due = a.task(id).unwrap().body.due.unwrap();
    assert_eq!((due.date, due.clock), (date(2026, 10, 30), clock(9, 30)));
}

#[test]
fn a_date_and_a_time_give_an_undated_task_its_due_and_a_time_alone_cannot() {
    let mut a = Agenda::new();
    let id = task(&mut a, "x", None);
    let mut c = change(&mut a, ChangeKind::RescheduleTask, ItemRef::Task(id));
    c.new_clock = clock(9, 0);
    assert_eq!(apply(&mut a, &c, Some(ts(5))), Err(Refused::Unplaceable));
    assert!(a.task(id).unwrap().body.due.is_none());
    c.new_date = Some(date(2026, 11, 2));
    let record = apply(&mut a, &c, Some(ts(5))).unwrap();
    assert_eq!(record.before, Fields::Due(None));
    let due = a.task(id).unwrap().body.due.unwrap();
    assert_eq!((due.date, due.clock), (date(2026, 11, 2), clock(9, 0)));
}

#[test]
fn a_reschedule_to_the_same_moment_or_to_nothing_is_no_change() {
    let mut a = Agenda::new();
    let id = task(&mut a, "x", Some((date(2026, 10, 30), clock(15, 0))));
    let mut c = change(&mut a, ChangeKind::RescheduleTask, ItemRef::Task(id));
    c.new_date = Some(date(2026, 10, 30));
    assert_eq!(apply(&mut a, &c, Some(ts(5))), Err(Refused::NoChange));
    c.new_date = None;
    assert_eq!(apply(&mut a, &c, Some(ts(5))), Err(Refused::NoChange));
}

#[test]
fn a_clear_match_in_a_series_changes_that_instance_only() {
    let mut a = Agenda::new();
    let first = task(&mut a, "water plants", Some((date(2026, 10, 26), None)));
    let second = task(&mut a, "water plants", Some((date(2026, 11, 2), None)));
    let mut c = change(&mut a, ChangeKind::RescheduleTask, ItemRef::Task(first));
    c.new_date = Some(date(2026, 10, 27));
    apply(&mut a, &c, Some(ts(5))).unwrap();
    assert_eq!(
        a.task(first).unwrap().body.due.unwrap().date,
        date(2026, 10, 27)
    );
    assert_eq!(
        a.task(second).unwrap().body.due.unwrap().date,
        date(2026, 11, 2)
    );
    assert_eq!(a.task(second).unwrap().changed, ts(1_000));
}

// --- apply: reschedule an event -----------------------------------------------------------------

#[test]
fn a_moved_event_keeps_its_length() {
    let mut a = Agenda::new();
    let lunch = event(
        &mut a,
        "Lunch with Anna",
        Some((date(2026, 10, 30), clock(12, 0))),
        End::Length(60),
    );
    let mut c = change(&mut a, ChangeKind::RescheduleEvent, ItemRef::Event(lunch));
    c.new_date = Some(date(2026, 11, 2));
    let record = apply(&mut a, &c, Some(ts(5_000))).unwrap();
    let e = a.event(lunch).unwrap();
    let start = e.start.unwrap();
    assert_eq!((start.date, start.clock), (date(2026, 11, 2), clock(12, 0)));
    assert_eq!(e.end, End::Length(60));
    assert!(matches!(
        record.before,
        Fields::Span {
            end: End::Length(60),
            ..
        }
    ));
    assert_eq!(e.changed, record.stamp);
}

#[test]
fn an_end_given_as_a_moment_moves_with_the_start() {
    let mut a = Agenda::new();
    let id = event(
        &mut a,
        "Workshop",
        Some((date(2026, 10, 30), clock(23, 0))),
        End::Until {
            date: date(2026, 10, 31),
            clock: clock(1, 0),
        },
    );
    let mut c = change(&mut a, ChangeKind::RescheduleEvent, ItemRef::Event(id));
    c.new_date = Some(date(2026, 11, 2));
    c.new_clock = clock(22, 0);
    apply(&mut a, &c, Some(ts(5))).unwrap();
    let e = a.event(id).unwrap();
    assert_eq!(e.start.unwrap().date, date(2026, 11, 2));
    // One hour earlier and three days later: still two hours long.
    assert_eq!(
        e.end,
        End::Until {
            date: date(2026, 11, 3),
            clock: clock(0, 0)
        }
    );
}

#[test]
fn an_all_day_end_moves_by_days_and_a_point_stays_a_point() {
    let mut a = Agenda::new();
    let trip = event(
        &mut a,
        "Trip",
        Some((date(2026, 10, 30), None)),
        End::Until {
            date: date(2026, 11, 1),
            clock: None,
        },
    );
    let mut c = change(&mut a, ChangeKind::RescheduleEvent, ItemRef::Event(trip));
    c.new_date = Some(date(2026, 11, 6));
    apply(&mut a, &c, Some(ts(5))).unwrap();
    assert_eq!(
        a.event(trip).unwrap().end,
        End::Until {
            date: date(2026, 11, 8),
            clock: None
        }
    );

    let point = event(
        &mut a,
        "Call",
        Some((date(2026, 10, 30), clock(10, 0))),
        End::Point,
    );
    let mut c = change(&mut a, ChangeKind::RescheduleEvent, ItemRef::Event(point));
    c.new_clock = clock(11, 0);
    apply(&mut a, &c, Some(ts(5))).unwrap();
    assert_eq!(a.event(point).unwrap().end, End::Point);
}

#[test]
fn an_undated_event_gets_its_date_but_a_time_alone_cannot_place_it() {
    let mut a = Agenda::new();
    let id = event(&mut a, "Dinner", None, End::Length(90));
    let mut c = change(&mut a, ChangeKind::RescheduleEvent, ItemRef::Event(id));
    c.new_clock = clock(19, 0);
    assert_eq!(apply(&mut a, &c, Some(ts(5))), Err(Refused::Unplaceable));
    c.new_date = Some(date(2026, 11, 6));
    let record = apply(&mut a, &c, Some(ts(5))).unwrap();
    let e = a.event(id).unwrap();
    let start = e.start.unwrap();
    assert_eq!((start.date, start.clock), (date(2026, 11, 6), clock(19, 0)));
    assert_eq!(e.end, End::Length(90));
    assert!(matches!(record.before, Fields::Span { start: None, .. }));
}

// --- stamps and undo ----------------------------------------------------------------------------

#[test]
fn every_change_steps_the_changed_stamp_up_even_in_the_same_second() {
    let mut a = Agenda::new();
    let id = task(&mut a, "x", Some((date(2026, 10, 30), None)));
    let mut stamps = vec![a.task(id).unwrap().changed];
    let done = change(&mut a, ChangeKind::Done, ItemRef::Task(id));
    apply(&mut a, &done, Some(ts(5_000))).unwrap();
    stamps.push(a.task(id).unwrap().changed);
    let mut moved = change(&mut a, ChangeKind::RescheduleTask, ItemRef::Task(id));
    moved.new_date = Some(date(2026, 11, 2));
    apply(&mut a, &moved, Some(ts(5_000))).unwrap();
    stamps.push(a.task(id).unwrap().changed);
    assert!(stamps.windows(2).all(|w| w[0] < w[1]), "{stamps:?}");
}

#[test]
fn undo_restores_the_fields_a_change_set_and_marks_it_undone() {
    let mut a = Agenda::new();
    let id = done_task(&mut a, "x", Some(ts(2_000)));
    let c = change(&mut a, ChangeKind::Reopen, ItemRef::Task(id));
    let record = apply(&mut a, &c, Some(ts(9_000))).unwrap();
    assert_eq!(undo_check(&a, &record), UndoCheck::Clean);

    undo(&mut a, record.id, Some(ts(9_500)), false).unwrap();
    let t = a.task(id).unwrap();
    assert!(t.done);
    assert_eq!(t.done_at, Some(ts(2_000)));
    assert_eq!(t.changed, ts(9_500));
    assert!(a.change(record.id).unwrap().undone);
    assert_eq!(
        undo(&mut a, record.id, Some(ts(9_600)), true),
        Err(UndoError::AlreadyUndone)
    );
}

#[test]
fn undo_of_a_reschedule_puts_back_the_task_due_and_the_events_span() {
    let mut a = Agenda::new();
    let t = task(&mut a, "x", Some((date(2026, 10, 30), clock(15, 0))));
    let before_task = a.task(t).unwrap().body.due;
    let mut c = change(&mut a, ChangeKind::RescheduleTask, ItemRef::Task(t));
    c.new_date = Some(date(2026, 11, 2));
    let r = apply(&mut a, &c, Some(ts(5_000))).unwrap();
    undo(&mut a, r.id, Some(ts(6_000)), false).unwrap();
    assert_eq!(a.task(t).unwrap().body.due, before_task);

    let e = event(
        &mut a,
        "Workshop",
        Some((date(2026, 10, 30), clock(23, 0))),
        End::Until {
            date: date(2026, 10, 31),
            clock: clock(1, 0),
        },
    );
    let before_event = *a.event(e).unwrap();
    let mut c = change(&mut a, ChangeKind::RescheduleEvent, ItemRef::Event(e));
    c.new_date = Some(date(2026, 11, 2));
    let r = apply(&mut a, &c, Some(ts(5_000))).unwrap();
    undo(&mut a, r.id, Some(ts(6_000)), false).unwrap();
    let after = a.event(e).unwrap();
    assert_eq!(
        (after.start, after.end),
        (before_event.start, before_event.end)
    );
}

#[test]
fn an_item_edited_since_asks_first_and_is_restored_only_when_confirmed() {
    let mut a = Agenda::new();
    let id = task(&mut a, "x", Some((date(2026, 10, 30), None)));
    let mut c = change(&mut a, ChangeKind::RescheduleTask, ItemRef::Task(id));
    c.new_date = Some(date(2026, 11, 2));
    let r = apply(&mut a, &c, Some(ts(5_000))).unwrap();

    // The page edits the title later.
    a.task_mut(id).unwrap().changed = ts(7_000);
    assert_eq!(undo_check(&a, &r), UndoCheck::ChangedSince);
    assert_eq!(
        undo(&mut a, r.id, Some(ts(8_000)), false),
        Err(UndoError::ChangedSince)
    );
    assert!(!a.change(r.id).unwrap().undone);
    assert_eq!(
        a.task(id).unwrap().body.due.unwrap().date,
        date(2026, 11, 2)
    );

    undo(&mut a, r.id, Some(ts(8_000)), true).unwrap();
    assert_eq!(
        a.task(id).unwrap().body.due.unwrap().date,
        date(2026, 10, 30)
    );
}

#[test]
fn two_changes_in_one_second_make_the_earlier_ones_undo_ask() {
    let mut a = Agenda::new();
    let id = task(&mut a, "x", Some((date(2026, 10, 30), None)));
    let done = change(&mut a, ChangeKind::Done, ItemRef::Task(id));
    let first = apply(&mut a, &done, Some(ts(5_000))).unwrap();
    let mut moved = change(&mut a, ChangeKind::RescheduleTask, ItemRef::Task(id));
    moved.new_date = Some(date(2026, 11, 2));
    let second = apply(&mut a, &moved, Some(ts(5_000))).unwrap();
    assert_eq!(undo_check(&a, &first), UndoCheck::ChangedSince);
    assert_eq!(undo_check(&a, &second), UndoCheck::Clean);
}

#[test]
fn a_deleted_item_has_no_undo() {
    let mut a = Agenda::new();
    let id = task(&mut a, "x", None);
    let c = change(&mut a, ChangeKind::Done, ItemRef::Task(id));
    let r = apply(&mut a, &c, Some(ts(5_000))).unwrap();
    a.remove_task(id);
    assert_eq!(undo_check(&a, &r), UndoCheck::Gone);
    assert_eq!(
        undo(&mut a, r.id, Some(ts(6_000)), true),
        Err(UndoError::Gone)
    );
    assert!(!a.change(r.id).unwrap().undone);
    assert_eq!(
        undo(
            &mut a,
            crate::agenda::model::ChangeId::new(99).unwrap(),
            None,
            true
        ),
        Err(UndoError::NoRecord)
    );
}

#[test]
fn the_records_print_offsets_never_words() {
    let mut a = Agenda::new();
    let id = task(&mut a, "secret dentist", None);
    let c = change(&mut a, ChangeKind::Done, ItemRef::Task(id));
    let r = apply(&mut a, &c, Some(ts(5_000))).unwrap();
    let list = candidates(ChangeKind::Done, &a, None);
    for text in [format!("{c:?}"), format!("{r:?}"), format!("{list:?}")] {
        assert!(!text.contains("dentist"), "{text}");
    }
}

// --- delete -----------------------------------------------

#[test]
fn a_delete_looks_in_open_tasks_and_in_events_from_the_recording_day_on() {
    let mut a = Agenda::new();
    task(&mut a, "open far", Some((date(2026, 12, 1), None)));
    done_task(&mut a, "finished", None);
    event(&mut a, "past", Some((date(2026, 10, 1), None)), End::Point);
    event(
        &mut a,
        "today",
        Some((date(2026, 10, 26), clock(18, 0))),
        End::Point,
    );
    event(&mut a, "undated", None, End::Point);
    let list = candidates(
        ChangeKind::Delete,
        &a,
        recorded(date(2026, 10, 26), 5_000_000),
    );
    assert_eq!(titles(&a, &list), ["today", "open far", "undated"]);
    assert!(matches!(list[0].item, ItemRef::Event(_)));
    assert!(matches!(list[1].item, ItemRef::Task(_)));
}

#[test]
fn a_delete_removes_the_item_and_the_undo_restores_it_as_it_was() {
    let mut a = Agenda::new();
    let id = event(
        &mut a,
        "Climbing",
        Some((date(2026, 10, 26), clock(18, 0))),
        End::Length(90),
    );
    let before = *a.event(id).unwrap();
    let c = change(&mut a, ChangeKind::Delete, ItemRef::Event(id));
    let r = apply(&mut a, &c, Some(ts(5_000))).unwrap();
    assert_eq!((r.before, r.after), (Fields::Whole, Fields::Gone));
    assert_eq!(a.text(r.title), "Climbing");
    assert!(a.event(id).is_none());
    assert_eq!(
        undo_check(&a, &r),
        UndoCheck::Clean,
        "the item is gone by design"
    );

    undo(&mut a, r.id, Some(ts(6_000)), false).unwrap();
    assert_eq!(
        *a.event(id).unwrap(),
        before,
        "every field, the stamp included"
    );
    assert!(a.change(r.id).unwrap().undone);
    assert_eq!(
        undo(&mut a, r.id, Some(ts(7_000)), true),
        Err(UndoError::AlreadyUndone)
    );
}

#[test]
fn a_delete_of_an_item_that_is_gone_changes_nothing() {
    let mut a = Agenda::new();
    let id = task(&mut a, "x", None);
    let c = change(&mut a, ChangeKind::Delete, ItemRef::Task(id));
    a.remove_task(id);
    assert_eq!(apply(&mut a, &c, Some(ts(5_000))), Err(Refused::NotFound));
    assert_eq!(a.changes().count(), 0);
}

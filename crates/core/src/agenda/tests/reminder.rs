// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The reminder rules: due, missed, the next alarm, the states and a moved item.

use crate::agenda::model::{
    Agenda, Event, EventId, ItemRef, ProjectId, Reminder, ReminderSpec, ReminderState, Source, Sym,
    Task, TaskBody, TaskId, When,
};
use crate::agenda::reminder::{self, Due, Gone};
use crate::connect::Remind;
use crate::date::{CivilDate, Clock};
use crate::time::UnixSecs;
use crate::tz::{self, TzRule};
use crate::tzdb;

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

fn berlin() -> TzRule {
    tzdb::lookup("Europe/Berlin").unwrap()
}

fn new_york() -> TzRule {
    tzdb::lookup("America/New_York").unwrap()
}

fn date(y: u16, m: u8, d: u8) -> CivilDate {
    CivilDate::new(y, m, d).unwrap()
}

fn clock(h: u8, m: u8) -> Clock {
    Clock::new(h, m).unwrap()
}

/// The UTC instant of a civil moment given as UTC.
fn utc(y: u16, m: u8, d: u8, h: u8, min: u8) -> UnixSecs {
    tz::unix_from_civil(&crate::time::LocalTime::new(y, m, d, h, min, 0).unwrap())
}

fn at(date: CivilDate, h: u8, m: u8, zone: Sym) -> ReminderSpec {
    ReminderSpec::At {
        date,
        clock: clock(h, m),
        zone,
    }
}

fn when(date: CivilDate, clock: Option<Clock>, zone: Sym) -> When {
    When { date, clock, zone }
}

struct Fixture {
    agenda: Agenda,
    zone: Sym,
}

impl Fixture {
    fn new() -> Fixture {
        let mut agenda = Agenda::new();
        let zone = agenda.intern_zone("Europe/Berlin").unwrap();
        Fixture { agenda, zone }
    }

    fn task(&mut self, due: Option<When>, specs: &[ReminderSpec]) -> TaskId {
        let reminders: Vec<Reminder> = specs.iter().copied().map(Reminder::new).collect();
        let list = self.agenda.add_reminders(&reminders).unwrap();
        let title = self.agenda.add_text("Pay the rent").unwrap();
        let mut body = TaskBody::new(title, ProjectId::INBOX);
        body.due = due;
        body.reminders = list;
        self.agenda
            .add_task(|id| Task::new(id, body, Source::Page, UnixSecs::new(100)))
            .unwrap()
    }

    fn event(&mut self, start: Option<When>, specs: &[ReminderSpec]) -> EventId {
        let reminders: Vec<Reminder> = specs.iter().copied().map(Reminder::new).collect();
        let list = self.agenda.add_reminders(&reminders).unwrap();
        let title = self.agenda.add_text("Dentist").unwrap();
        self.agenda
            .add_event(|id| {
                let mut e = Event::new(id, title, Source::Page, UnixSecs::new(100));
                e.start = start;
                e.reminders = list;
                e
            })
            .unwrap()
    }

    fn state_of(&self, item: ItemRef, index: usize) -> ReminderState {
        let list = match item {
            ItemRef::Task(id) => self.agenda.task(id).unwrap().body.reminders,
            ItemRef::Event(id) => self.agenda.event(id).unwrap().reminders,
        };
        self.agenda.reminders(list)[index].state
    }
}

#[test]
fn one_look_finds_what_missed_and_due_find() {
    let mut f = Fixture::new();
    for hour in [6, 8, 9, 20] {
        f.task(None, &[at(date(2026, 10, 27), hour, 0, f.zone)]);
    }
    f.task(None, &[at(date(2026, 10, 25), 9, 0, f.zone)]);
    let rule = berlin();
    let start = utc(2026, 10, 24, 0, 0).get();
    for step in 0..(5 * 24 * 4) {
        let now = UnixSecs::new(start + step * 900 + 7);
        let (late, ripe) = reminder::look(&f.agenda, now, &rule, Remind::OFF);
        assert_eq!(
            late,
            reminder::missed(&f.agenda, now, &rule, Remind::OFF),
            "missed at {now:?}"
        );
        assert_eq!(
            ripe,
            reminder::due(&f.agenda, now, &rule, Remind::OFF),
            "due at {now:?}"
        );
    }
}

// 2026-10-27 is after the end of daylight saving in Berlin (CET, UTC+1).
const NOON_UTC: UnixSecs = UnixSecs::new(1_793_102_400);

#[test]
fn an_at_reminder_alerts_from_its_moment_for_the_late_window() {
    let mut f = Fixture::new();
    let id = f.task(None, &[at(date(2026, 10, 27), 9, 0, f.zone)]);
    let item = ItemRef::Task(id);
    let moment = utc(2026, 10, 27, 8, 0);
    assert_eq!(moment.get() + 4 * HOUR, NOON_UTC.get());

    let rule = berlin();
    let before = UnixSecs::new(moment.get() - 1);
    assert!(reminder::due(&f.agenda, before, &rule, Remind::OFF).is_empty());
    let expect = Due {
        item,
        index: 0,
        at: moment,
    };
    assert_eq!(
        reminder::due(&f.agenda, moment, &rule, Remind::OFF),
        [expect]
    );
    let late = UnixSecs::new(moment.get() + DAY - 1);
    assert_eq!(reminder::due(&f.agenda, late, &rule, Remind::OFF), [expect]);
    assert!(reminder::missed(&f.agenda, late, &rule, Remind::OFF).is_empty());

    let gone = UnixSecs::new(moment.get() + DAY);
    assert!(reminder::due(&f.agenda, gone, &rule, Remind::OFF).is_empty());
    assert_eq!(
        reminder::missed(&f.agenda, gone, &rule, Remind::OFF),
        [expect]
    );
    assert!(reminder::missed(&f.agenda, moment, &rule, Remind::OFF).is_empty());
}

#[test]
fn a_before_reminder_follows_the_item_s_time() {
    let mut f = Fixture::new();
    let due = when(date(2026, 10, 27), Some(clock(15, 0)), f.zone);
    let task = f.task(Some(due), &[ReminderSpec::Before(60)]);
    let start = when(date(2026, 10, 28), Some(clock(10, 30)), f.zone);
    let event = f.event(Some(start), &[ReminderSpec::Before(15)]);
    let rule = berlin();
    let now = utc(2026, 10, 27, 0, 0);

    assert_eq!(
        reminder::next_alarm(&f.agenda, now, &rule, Remind::OFF),
        Some(utc(2026, 10, 27, 13, 0))
    );
    let both = reminder::due(&f.agenda, utc(2026, 10, 28, 10, 0), &rule, Remind::OFF);
    assert_eq!(
        both,
        [
            Due {
                item: ItemRef::Task(task),
                index: 0,
                at: utc(2026, 10, 27, 13, 0)
            },
            Due {
                item: ItemRef::Event(event),
                index: 0,
                at: utc(2026, 10, 28, 9, 15)
            },
        ]
    );
}

#[test]
fn a_relative_reminder_without_a_time_to_follow_never_alerts() {
    let mut f = Fixture::new();
    let rel = [ReminderSpec::Before(30)];
    f.task(None, &rel);
    f.task(Some(when(date(2026, 10, 27), None, f.zone)), &rel);
    f.event(None, &rel);
    f.event(Some(when(date(2026, 10, 27), None, f.zone)), &rel);
    let rule = berlin();
    let late = utc(2026, 10, 27, 12, 0);
    assert!(reminder::due(&f.agenda, late, &rule, Remind::OFF).is_empty());
    assert!(reminder::missed(&f.agenda, utc(2027, 1, 1, 0, 0), &rule, Remind::OFF).is_empty());
    assert_eq!(
        reminder::next_alarm(&f.agenda, late, &rule, Remind::OFF),
        None
    );
}

#[test]
fn an_at_reminder_on_an_undated_event_still_alerts() {
    let mut f = Fixture::new();
    f.event(None, &[at(date(2026, 10, 27), 9, 0, f.zone)]);
    let rule = berlin();
    assert_eq!(
        reminder::next_alarm(&f.agenda, utc(2026, 10, 26, 0, 0), &rule, Remind::OFF),
        Some(utc(2026, 10, 27, 8, 0))
    );
}

#[test]
fn a_done_task_and_a_deleted_item_never_alert() {
    let mut f = Fixture::new();
    let spec = at(date(2026, 10, 27), 9, 0, f.zone);
    let done = f.task(None, &[spec]);
    let deleted = f.task(None, &[spec]);
    let event = f.event(None, &[spec]);
    let deleted_event = f.event(None, &[spec]);
    let rule = berlin();
    let now = utc(2026, 10, 27, 9, 0);
    assert_eq!(reminder::due(&f.agenda, now, &rule, Remind::OFF).len(), 4);

    f.agenda.task_mut(done).unwrap().done = true;
    f.agenda.remove_task(deleted).unwrap();
    f.agenda.remove_event(deleted_event).unwrap();
    let list = reminder::due(&f.agenda, now, &rule, Remind::OFF);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].item, ItemRef::Event(event));
    // A done task is not marked missed later either, and has no alarm.
    let later = utc(2026, 12, 1, 0, 0);
    assert_eq!(
        reminder::missed(&f.agenda, later, &rule, Remind::OFF).len(),
        1
    );
    assert_eq!(
        reminder::next_alarm(&f.agenda, utc(2026, 10, 26, 0, 0), &rule, Remind::OFF),
        Some(utc(2026, 10, 27, 8, 0))
    );

    // Reopened: its pending reminder counts again.
    f.agenda.task_mut(done).unwrap().done = false;
    assert_eq!(reminder::due(&f.agenda, now, &rule, Remind::OFF).len(), 2);
}

#[test]
fn only_pending_and_snoozed_reminders_are_armed() {
    let mut f = Fixture::new();
    let spec = at(date(2026, 10, 27), 9, 0, f.zone);
    let id = f.task(None, &[spec, spec, spec, spec, spec]);
    let item = ItemRef::Task(id);
    let states = [
        ReminderState::Pending,
        ReminderState::Dismissed,
        ReminderState::Alerted,
        ReminderState::Missed,
    ];
    for (i, state) in states.into_iter().enumerate() {
        reminder::set_state(&mut f.agenda, item, i, state).unwrap();
    }
    let rule = berlin();
    let now = utc(2026, 10, 27, 9, 0);
    reminder::set_state(
        &mut f.agenda,
        item,
        4,
        ReminderState::Snoozed(utc(2026, 10, 27, 9, 10)),
    )
    .unwrap();

    assert_eq!(
        reminder::due(&f.agenda, now, &rule, Remind::OFF)
            .iter()
            .map(|d| d.index)
            .collect::<Vec<_>>(),
        [0]
    );
    assert_eq!(
        reminder::next_alarm(&f.agenda, now, &rule, Remind::OFF),
        Some(utc(2026, 10, 27, 9, 10))
    );
    assert!(reminder::missed(&f.agenda, utc(2030, 1, 1, 0, 0), &rule, Remind::OFF).len() == 2);
}

#[test]
fn a_snooze_is_an_alarm_of_its_own_and_runs_late_from_its_end() {
    let mut f = Fixture::new();
    let id = f.task(None, &[at(date(2026, 10, 27), 9, 0, f.zone)]);
    let item = ItemRef::Task(id);
    let rule = berlin();
    let first = utc(2026, 10, 27, 8, 0);

    let state = reminder::snoozed(first);
    assert_eq!(
        state,
        ReminderState::Snoozed(UnixSecs::new(first.get() + 600))
    );
    reminder::set_state(&mut f.agenda, item, 0, state).unwrap();
    let again = UnixSecs::new(first.get() + 600);
    assert!(reminder::due(&f.agenda, first, &rule, Remind::OFF).is_empty());
    assert_eq!(
        reminder::next_alarm(&f.agenda, first, &rule, Remind::OFF),
        Some(again)
    );
    let list = reminder::due(&f.agenda, again, &rule, Remind::OFF);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].at, again);

    // The snooze that nobody heard is missed 24 h after its own end, not after the first moment.
    let edge = UnixSecs::new(again.get() + DAY);
    assert_eq!(
        reminder::due(&f.agenda, UnixSecs::new(edge.get() - 1), &rule, Remind::OFF).len(),
        1
    );
    assert!(reminder::due(&f.agenda, edge, &rule, Remind::OFF).is_empty());
    assert_eq!(
        reminder::missed(&f.agenda, edge, &rule, Remind::OFF).len(),
        1
    );
}

#[test]
fn the_next_alarm_is_the_earliest_moment_after_now() {
    let mut f = Fixture::new();
    let zone = f.zone;
    f.task(None, &[at(date(2026, 11, 3), 7, 0, zone)]);
    f.event(None, &[at(date(2026, 10, 30), 18, 0, zone)]);
    f.task(
        Some(when(date(2026, 10, 29), Some(clock(8, 0)), zone)),
        &[ReminderSpec::Before(120), at(date(2026, 12, 1), 8, 0, zone)],
    );
    let rule = berlin();
    let next = |now| reminder::next_alarm(&f.agenda, now, &rule, Remind::OFF);

    assert_eq!(next(utc(2026, 10, 26, 0, 0)), Some(utc(2026, 10, 29, 5, 0)));
    // A moment that has come is not an alarm: `due` handles it.
    assert_eq!(
        next(utc(2026, 10, 29, 5, 0)),
        Some(utc(2026, 10, 30, 17, 0))
    );
    assert_eq!(next(utc(2026, 10, 30, 17, 0)), Some(utc(2026, 11, 3, 6, 0)));
    assert_eq!(next(utc(2026, 11, 3, 6, 0)), Some(utc(2026, 12, 1, 7, 0)));
    assert_eq!(next(utc(2026, 12, 1, 7, 0)), None);
}

#[test]
fn an_empty_agenda_has_nothing_due_and_no_alarm() {
    let agenda = Agenda::new();
    let rule = berlin();
    let now = utc(2026, 10, 27, 9, 0);
    assert!(reminder::due(&agenda, now, &rule, Remind::OFF).is_empty());
    assert!(reminder::missed(&agenda, now, &rule, Remind::OFF).is_empty());
    assert_eq!(reminder::next_alarm(&agenda, now, &rule, Remind::OFF), None);
}

#[test]
fn the_alarm_uses_the_rule_of_the_target_day() {
    let mut f = Fixture::new();
    // Berlin's clocks go forward on 2027-03-28: 09:00 on the 29th is 07:00 UTC, not 08:00.
    f.task(None, &[at(date(2027, 3, 29), 9, 0, f.zone)]);
    let now = utc(2027, 3, 27, 12, 0);
    assert_eq!(
        reminder::next_alarm(&f.agenda, now, &berlin(), Remind::OFF),
        Some(utc(2027, 3, 29, 7, 0))
    );
    // And the other way: the clocks go back on 2026-10-25.
    let mut g = Fixture::new();
    g.task(None, &[at(date(2026, 10, 26), 9, 0, g.zone)]);
    assert_eq!(
        reminder::next_alarm(&g.agenda, utc(2026, 10, 24, 0, 0), &berlin(), Remind::OFF),
        Some(utc(2026, 10, 26, 8, 0))
    );
}

#[test]
fn a_zone_change_moves_the_instants_and_leaves_the_local_values() {
    let mut f = Fixture::new();
    let zone = f.zone;
    let due = when(date(2026, 10, 28), Some(clock(15, 0)), zone);
    let task = f.task(
        Some(due),
        &[ReminderSpec::Before(30), at(date(2026, 10, 29), 9, 0, zone)],
    );
    let stored = |f: &Fixture| {
        let t = f.agenda.task(task).unwrap();
        (t.body.due, f.agenda.reminders(t.body.reminders).to_vec())
    };
    let before = stored(&f);
    let now = utc(2026, 10, 26, 0, 0);

    let at_home = reminder::next_alarm(&f.agenda, now, &berlin(), Remind::OFF);
    let away = reminder::next_alarm(&f.agenda, now, &new_york(), Remind::OFF);
    assert_eq!(at_home, Some(utc(2026, 10, 28, 13, 30)));
    // New York is on daylight saving until 2026-11-01: UTC-4.
    assert_eq!(away, Some(utc(2026, 10, 28, 18, 30)));
    let due_new_york = reminder::due(
        &f.agenda,
        utc(2026, 10, 29, 13, 0),
        &new_york(),
        Remind::OFF,
    );
    assert_eq!(due_new_york.len(), 2);
    assert_eq!(due_new_york[1].at, utc(2026, 10, 29, 13, 0));

    assert_eq!(stored(&f), before);
}

#[test]
fn a_snoozed_instant_does_not_move_with_the_zone() {
    let mut f = Fixture::new();
    let id = f.task(None, &[at(date(2026, 10, 27), 9, 0, f.zone)]);
    let until = utc(2026, 10, 27, 8, 10);
    reminder::set_state(
        &mut f.agenda,
        ItemRef::Task(id),
        0,
        ReminderState::Snoozed(until),
    )
    .unwrap();
    let now = utc(2026, 10, 27, 8, 0);
    assert_eq!(
        reminder::next_alarm(&f.agenda, now, &berlin(), Remind::OFF),
        Some(until)
    );
    assert_eq!(
        reminder::next_alarm(&f.agenda, now, &new_york(), Remind::OFF),
        Some(until)
    );
}

#[test]
fn several_reminders_come_earliest_first_and_ties_keep_the_item_order() {
    let mut f = Fixture::new();
    let zone = f.zone;
    let e = f.event(None, &[at(date(2026, 10, 27), 9, 0, zone)]);
    let t2 = f.task(None, &[at(date(2026, 10, 27), 9, 0, zone)]);
    let t1 = f.task(None, &[at(date(2026, 10, 27), 8, 0, zone)]);
    let list = reminder::due(&f.agenda, utc(2026, 10, 27, 9, 0), &berlin(), Remind::OFF);
    let items: Vec<ItemRef> = list.iter().map(|d| d.item).collect();
    assert_eq!(
        items,
        [ItemRef::Task(t1), ItemRef::Task(t2), ItemRef::Event(e)]
    );
}

#[test]
fn set_state_edits_one_reminder_and_reports_a_missing_one() {
    let mut f = Fixture::new();
    let spec = at(date(2026, 10, 27), 9, 0, f.zone);
    let id = f.task(None, &[spec, spec]);
    let item = ItemRef::Task(id);
    reminder::set_state(&mut f.agenda, item, 1, ReminderState::Alerted).unwrap();
    assert_eq!(f.state_of(item, 0), ReminderState::Pending);
    assert_eq!(f.state_of(item, 1), ReminderState::Alerted);

    assert_eq!(
        reminder::set_state(&mut f.agenda, item, 2, ReminderState::Alerted),
        Err(Gone)
    );
    let missing = ItemRef::Task(TaskId::new(99).unwrap());
    assert_eq!(
        reminder::set_state(&mut f.agenda, missing, 0, ReminderState::Alerted),
        Err(Gone)
    );
    let missing = ItemRef::Event(EventId::new(99).unwrap());
    assert_eq!(
        reminder::set_state(&mut f.agenda, missing, 0, ReminderState::Alerted),
        Err(Gone)
    );
    f.agenda.remove_task(id).unwrap();
    assert_eq!(
        reminder::set_state(&mut f.agenda, item, 0, ReminderState::Alerted),
        Err(Gone)
    );
}

#[test]
fn a_moved_item_makes_its_relative_reminders_pending_again() {
    let mut f = Fixture::new();
    let zone = f.zone;
    let due = when(date(2026, 10, 27), Some(clock(15, 0)), zone);
    let own = at(date(2026, 10, 26), 9, 0, zone);
    let id = f.task(
        Some(due),
        &[ReminderSpec::Before(60), ReminderSpec::Before(10), own],
    );
    let item = ItemRef::Task(id);
    reminder::set_state(&mut f.agenda, item, 0, ReminderState::Alerted).unwrap();
    reminder::set_state(&mut f.agenda, item, 1, ReminderState::Missed).unwrap();
    reminder::set_state(&mut f.agenda, item, 2, ReminderState::Dismissed).unwrap();
    let rule = berlin();
    let now = utc(2026, 10, 27, 15, 0);
    assert!(reminder::due(&f.agenda, now, &rule, Remind::OFF).is_empty());

    // The task moves a day later: the relative reminders alert for the new time.
    f.agenda.task_mut(id).unwrap().body.due =
        Some(when(date(2026, 10, 28), Some(clock(15, 0)), zone));
    assert_eq!(
        reminder::item_moved(&mut f.agenda, item, Some(due), Some(now)),
        2
    );
    assert_eq!(f.state_of(item, 0), ReminderState::Pending);
    assert_eq!(f.state_of(item, 1), ReminderState::Pending);
    assert_eq!(f.state_of(item, 2), ReminderState::Dismissed);
    assert_eq!(
        reminder::next_alarm(&f.agenda, now, &rule, Remind::OFF),
        Some(utc(2026, 10, 28, 13, 0))
    );
    // Nothing left to reset: a second call changes nothing.
    assert_eq!(
        reminder::item_moved(&mut f.agenda, item, Some(due), Some(now)),
        0
    );
}

#[test]
fn a_moved_event_resets_too_and_a_gone_item_is_a_no_op() {
    let mut f = Fixture::new();
    let zone = f.zone;
    let start = when(date(2026, 10, 27), Some(clock(15, 0)), zone);
    let id = f.event(Some(start), &[ReminderSpec::Before(30)]);
    let item = ItemRef::Event(id);
    reminder::set_state(&mut f.agenda, item, 0, ReminderState::Alerted).unwrap();
    assert_eq!(
        reminder::item_moved(&mut f.agenda, item, Some(start), None),
        1
    );
    assert_eq!(f.state_of(item, 0), ReminderState::Pending);
    f.agenda.remove_event(id).unwrap();
    assert_eq!(
        reminder::item_moved(&mut f.agenda, item, Some(start), None),
        0
    );
}

/// A task due `from` with the reminders `specs`, every one `Alerted`, moved to `to` (time kept).
fn moved_task(
    f: &mut Fixture,
    from: CivilDate,
    to: CivilDate,
    specs: &[ReminderSpec],
    now: UnixSecs,
) -> ItemRef {
    let zone = f.zone;
    let old = when(from, None, zone);
    let item = ItemRef::Task(f.task(Some(old), specs));
    for i in 0..specs.len() {
        reminder::set_state(&mut f.agenda, item, i, ReminderState::Alerted).unwrap();
    }
    let ItemRef::Task(id) = item else {
        unreachable!()
    };
    f.agenda.task_mut(id).unwrap().body.due = Some(when(to, None, zone));
    reminder::item_moved(&mut f.agenda, item, Some(old), Some(now));
    item
}

fn spec_of(f: &Fixture, item: ItemRef, index: usize) -> ReminderSpec {
    let ItemRef::Task(id) = item else {
        unreachable!()
    };
    f.agenda
        .reminders(f.agenda.task(id).unwrap().body.reminders)[index]
        .spec
}

#[test]
fn a_reminder_on_the_old_due_day_moves_with_the_task_and_the_clock_stays() {
    // due Thu 5 Nov -> Wed 4 Nov, reminder Thu 08:30 -> Wed 08:30.
    let mut f = Fixture::new();
    let zone = f.zone;
    let item = moved_task(
        &mut f,
        date(2026, 11, 5),
        date(2026, 11, 4),
        &[
            at(date(2026, 11, 5), 8, 30, zone),
            at(date(2026, 11, 3), 18, 0, zone),
            ReminderSpec::Before(30),
        ],
        utc(2026, 11, 3, 12, 0),
    );
    assert_eq!(spec_of(&f, item, 0), at(date(2026, 11, 4), 8, 30, zone));
    assert_eq!(
        f.state_of(item, 0),
        ReminderState::Pending,
        "ahead: pending again"
    );
    assert_eq!(spec_of(&f, item, 1), at(date(2026, 11, 3), 18, 0, zone));
    assert_eq!(
        f.state_of(item, 1),
        ReminderState::Alerted,
        "another day: untouched"
    );
    assert_eq!(
        f.state_of(item, 2),
        ReminderState::Pending,
        "relative: the old rule"
    );
}

#[test]
fn a_moved_reminder_whose_new_moment_has_passed_keeps_its_state() {
    let mut f = Fixture::new();
    let zone = f.zone;
    // Wed 4 Nov 08:30 Berlin is 07:30 UTC; it is Wed 10:00 UTC.
    let item = moved_task(
        &mut f,
        date(2026, 11, 5),
        date(2026, 11, 4),
        &[at(date(2026, 11, 5), 8, 30, zone)],
        utc(2026, 11, 4, 10, 0),
    );
    assert_eq!(spec_of(&f, item, 0), at(date(2026, 11, 4), 8, 30, zone));
    assert_eq!(f.state_of(item, 0), ReminderState::Alerted);
}

#[test]
fn a_move_to_a_later_day_and_across_a_month_carries_the_reminder_the_same_days() {
    let mut f = Fixture::new();
    let zone = f.zone;
    let item = moved_task(
        &mut f,
        date(2026, 10, 30),
        date(2026, 11, 2),
        &[at(date(2026, 10, 30), 23, 15, zone)],
        utc(2026, 10, 1, 0, 0),
    );
    assert_eq!(spec_of(&f, item, 0), at(date(2026, 11, 2), 23, 15, zone));
}

#[test]
fn a_change_of_time_alone_or_an_undated_item_moves_no_fixed_reminder() {
    let mut f = Fixture::new();
    let zone = f.zone;
    let spec = at(date(2026, 11, 5), 8, 30, zone);
    let old = when(date(2026, 11, 5), Some(clock(9, 0)), zone);
    let id = f.task(Some(old), &[spec]);
    let item = ItemRef::Task(id);
    f.agenda.task_mut(id).unwrap().body.due =
        Some(when(date(2026, 11, 5), Some(clock(11, 0)), zone));
    assert_eq!(
        reminder::item_moved(&mut f.agenda, item, Some(old), None),
        0
    );
    f.agenda.task_mut(id).unwrap().body.due = None;
    assert_eq!(
        reminder::item_moved(&mut f.agenda, item, Some(old), None),
        0
    );
    assert_eq!(spec_of(&f, item, 0), spec);
    let undated = f.task(None, &[spec]);
    let item = ItemRef::Task(undated);
    f.agenda.task_mut(undated).unwrap().body.due = Some(old);
    assert_eq!(reminder::item_moved(&mut f.agenda, item, None, None), 0);
}

#[test]
fn an_event_start_carries_its_fixed_reminder_and_the_move_back_returns_it() {
    let mut f = Fixture::new();
    let zone = f.zone;
    let start = when(date(2026, 11, 9), Some(clock(19, 0)), zone);
    let id = f.event(Some(start), &[at(date(2026, 11, 9), 17, 0, zone)]);
    let item = ItemRef::Event(id);
    let later = when(date(2026, 11, 11), Some(clock(19, 0)), zone);
    f.agenda.event_mut(id).unwrap().start = Some(later);
    assert_eq!(
        reminder::item_moved(&mut f.agenda, item, Some(start), None),
        1
    );
    let list = f.agenda.event(id).unwrap().reminders;
    assert_eq!(
        f.agenda.reminders(list)[0].spec,
        at(date(2026, 11, 11), 17, 0, zone)
    );
    f.agenda.event_mut(id).unwrap().start = Some(start);
    assert_eq!(
        reminder::item_moved(&mut f.agenda, item, Some(later), None),
        1
    );
    assert_eq!(
        f.agenda.reminders(list)[0].spec,
        at(date(2026, 11, 9), 17, 0, zone)
    );
}

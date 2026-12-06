// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The alarm rule and reminders of the other side: an
//! `other` reminder is armed, due, missed and an alarm only while its item's connection has the switch on.

use crate::agenda::model::{
    Agenda, Event, EventId, ItemRef, ProjectId, Reminder, ReminderSpec, Source, Task, TaskBody,
    TaskId, When,
};
use crate::agenda::reminder;
use crate::connect::{Epoch, Link, Remind, Slot};
use crate::date::{CivilDate, Clock};
use crate::time::UnixSecs;
use crate::tz::{self, UTC};

fn start() -> UnixSecs {
    tz::unix_from_civil(&crate::time::LocalTime::new(2026, 11, 2, 10, 0, 0).unwrap())
}

fn secs(n: i64) -> UnixSecs {
    UnixSecs::new(start().get() + n)
}

struct Fixture {
    agenda: Agenda,
}

impl Fixture {
    fn new() -> Fixture {
        Fixture {
            agenda: Agenda::new(),
        }
    }

    fn link(&mut self, slot: Slot) -> Link {
        let text = self.agenda.add_text("x").unwrap();
        Link {
            slot,
            epoch: Epoch::new(1).unwrap(),
            id: text,
            version: text,
            ds: UnixSecs::new(0),
            href: text,
            occ: text,
        }
    }

    fn reminders(&mut self, list: &[(u32, bool)]) -> crate::agenda::arena::List<Reminder> {
        let rows: Vec<Reminder> = list
            .iter()
            .map(|&(minutes, other)| Reminder {
                other,
                ..Reminder::new(ReminderSpec::Before(minutes))
            })
            .collect();
        self.agenda.add_reminders(&rows).unwrap()
    }

    /// An event at 10:00 UTC on 2026-11-02 with `Before` reminders `(minutes, other)`.
    fn event(&mut self, slot: Option<Slot>, list: &[(u32, bool)]) -> EventId {
        let reminders = self.reminders(list);
        let link = slot.map(|s| self.link(s));
        let title = self.agenda.add_text("Dentist").unwrap();
        let zone = self.agenda.intern_zone("UTC").unwrap();
        self.agenda
            .add_event(|id| {
                let mut e = Event::new(id, title, Source::Page, UnixSecs::new(100));
                e.start = Some(When {
                    date: CivilDate::new(2026, 11, 2).unwrap(),
                    clock: Some(Clock::new(10, 0).unwrap()),
                    zone,
                });
                e.reminders = reminders;
                e.link = link;
                e
            })
            .unwrap()
    }

    fn task(&mut self, slot: Option<Slot>, list: &[(u32, bool)]) -> TaskId {
        let reminders = self.reminders(list);
        let link = slot.map(|s| self.link(s));
        let title = self.agenda.add_text("Buy milk").unwrap();
        let zone = self.agenda.intern_zone("UTC").unwrap();
        let mut body = TaskBody::new(title, ProjectId::INBOX);
        body.due = Some(When {
            date: CivilDate::new(2026, 11, 2).unwrap(),
            clock: Some(Clock::new(10, 0).unwrap()),
            zone,
        });
        body.reminders = reminders;
        self.agenda
            .add_task(|id| {
                let mut t = Task::new(id, body, Source::Page, UnixSecs::new(100));
                t.link = link;
                t
            })
            .unwrap()
    }

    fn next(&self, remind: Remind) -> Option<UnixSecs> {
        reminder::next_alarm(&self.agenda, secs(-7200), &UTC, remind)
    }
}

#[test]
fn an_other_reminder_is_not_an_alarm_while_its_switch_is_off() {
    let mut f = Fixture::new();
    f.event(Some(Slot::Cal), &[(15, true)]);
    assert_eq!(f.next(Remind::OFF), None);
    assert_eq!(
        f.next(Remind::new(false, true)),
        None,
        "the tasks switch is not its"
    );
    assert_eq!(f.next(Remind::new(true, false)), Some(secs(-15 * 60)));
}

#[test]
fn a_switch_takes_effect_at_the_next_computation_without_a_read() {
    // off, no alarm; on, the next alarm is that reminder; off again, none.
    let mut f = Fixture::new();
    f.event(Some(Slot::Cal), &[(15, true)]);
    assert_eq!(f.next(Remind::OFF), None);
    assert_eq!(f.next(Remind::ALL), Some(secs(-15 * 60)));
    assert_eq!(f.next(Remind::OFF), None);
}

#[test]
fn the_switch_of_the_items_own_connection_decides() {
    let mut f = Fixture::new();
    let task = f.task(Some(Slot::Task), &[(30, true)]);
    let event = f.event(Some(Slot::Cal), &[(15, true)]);
    assert_eq!(f.next(Remind::new(false, true)), Some(secs(-30 * 60)));
    assert_eq!(f.next(Remind::new(true, false)), Some(secs(-15 * 60)));
    let due = |remind| {
        reminder::due(&f.agenda, secs(-20 * 60), &UTC, remind)
            .iter()
            .map(|d| d.item)
            .collect::<Vec<_>>()
    };
    assert_eq!(due(Remind::new(false, true)), [ItemRef::Task(task)]);
    assert!(due(Remind::new(true, false)).is_empty());
    assert_eq!(due(Remind::ALL), [ItemRef::Task(task)]);
    let at_event = reminder::due(&f.agenda, secs(-15 * 60), &UTC, Remind::new(true, false));
    assert_eq!(at_event.len(), 1);
    assert_eq!(at_event[0].item, ItemRef::Event(event));
}

#[test]
fn a_device_reminder_on_a_linked_item_ignores_the_switches() {
    let mut f = Fixture::new();
    f.event(Some(Slot::Cal), &[(10, false), (15, true)]);
    assert_eq!(f.next(Remind::OFF), Some(secs(-10 * 60)));
    assert_eq!(f.next(Remind::ALL), Some(secs(-15 * 60)));
}

#[test]
fn an_other_reminder_that_is_off_is_neither_due_nor_missed_nor_looked_at() {
    let mut f = Fixture::new();
    f.event(Some(Slot::Cal), &[(15, true)]);
    let moment = secs(-15 * 60);
    let late = secs(-15 * 60 + 25 * 3600);
    for remind in [Remind::OFF, Remind::new(false, true)] {
        assert!(reminder::due(&f.agenda, moment, &UTC, remind).is_empty());
        assert!(reminder::missed(&f.agenda, late, &UTC, remind).is_empty());
        let (missed, due) = reminder::look(&f.agenda, moment, &UTC, remind);
        assert!(missed.is_empty() && due.is_empty());
    }
    assert_eq!(reminder::due(&f.agenda, moment, &UTC, Remind::ALL).len(), 1);
    assert_eq!(
        reminder::missed(&f.agenda, late, &UTC, Remind::ALL).len(),
        1
    );
    let (missed, due) = reminder::look(&f.agenda, moment, &UTC, Remind::ALL);
    assert_eq!((missed.len(), due.len()), (0, 1));
}

#[test]
fn an_unlinked_item_with_an_other_reminder_never_rings() {
    let mut f = Fixture::new();
    f.event(None, &[(15, true)]);
    f.task(None, &[(15, true)]);
    assert_eq!(f.next(Remind::ALL), None);
    assert!(reminder::due(&f.agenda, secs(-15 * 60), &UTC, Remind::ALL).is_empty());
}

#[test]
fn the_earliest_of_the_switched_on_wins_not_of_all() {
    let mut f = Fixture::new();
    f.event(Some(Slot::Cal), &[(60, true), (5, false)]);
    f.task(Some(Slot::Task), &[(30, true)]);
    assert_eq!(f.next(Remind::OFF), Some(secs(-5 * 60)));
    assert_eq!(f.next(Remind::new(false, true)), Some(secs(-30 * 60)));
    assert_eq!(f.next(Remind::new(true, true)), Some(secs(-60 * 60)));
}

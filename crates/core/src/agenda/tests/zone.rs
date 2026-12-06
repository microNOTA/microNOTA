// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The first zone saved re-reads what is still ahead, and its undo:
//! which places are picked, in which zone their moment is judged, and what the undo puts back.

use crate::agenda::edit::{plan_reread, plan_reread_undo, reread_count};
use crate::agenda::journal::{apply, ItemRow, Op, Record, RereadRow};
use crate::agenda::model::{
    Agenda, Event, EventId, ProjectId, Reminder, ReminderSpec, ReminderState, Source, Sym, Task,
    TaskBody, TaskId, When,
};
use crate::date::{CivilDate, Clock};
use crate::recording::RecordingId;
use crate::time::UnixSecs;
use crate::tz::{self, TzRule};
use crate::tzdb;

fn date(y: u16, m: u8, d: u8) -> CivilDate {
    CivilDate::new(y, m, d).unwrap()
}

fn clock(h: u8, m: u8) -> Clock {
    Clock::new(h, m).unwrap()
}

fn utc(y: u16, m: u8, d: u8, h: u8, min: u8) -> UnixSecs {
    tz::unix_from_civil(&crate::time::LocalTime::new(y, m, d, h, min, 0).unwrap())
}

fn rule(name: &str) -> TzRule {
    tzdb::lookup(name).unwrap()
}

/// 2026-11-02 10:00 UTC, which is 11:00 in Berlin (UTC+1) and 05:00 in New York (UTC-5).
fn now() -> UnixSecs {
    utc(2026, 11, 2, 10, 0)
}

struct World {
    agenda: Agenda,
    utc: Sym,
    berlin: Sym,
}

impl World {
    fn new() -> World {
        let mut agenda = Agenda::new();
        let utc = agenda.intern_zone("UTC").unwrap();
        let berlin = agenda.intern_zone("Europe/Berlin").unwrap();
        World {
            agenda,
            utc,
            berlin,
        }
    }

    fn at(&self, d: CivilDate, h: u8, m: u8, zone: Sym) -> ReminderSpec {
        ReminderSpec::At {
            date: d,
            clock: clock(h, m),
            zone,
        }
    }

    fn when(&self, d: CivilDate, time: Option<(u8, u8)>) -> When {
        When {
            date: d,
            clock: time.map(|(h, m)| clock(h, m)),
            zone: self.utc,
        }
    }

    fn task(
        &mut self,
        due: Option<When>,
        specs: &[ReminderSpec],
        done: bool,
        source: Source,
    ) -> TaskId {
        let reminders: Vec<Reminder> = specs.iter().copied().map(Reminder::new).collect();
        let list = self.agenda.add_reminders(&reminders).unwrap();
        let title = self.agenda.add_text("Pay the rent").unwrap();
        let mut body = TaskBody::new(title, ProjectId::INBOX);
        body.due = due;
        body.reminders = list;
        let id = self
            .agenda
            .add_task(|id| Task::new(id, body, source, UnixSecs::new(100)))
            .unwrap();
        self.agenda.task_mut(id).unwrap().done = done;
        id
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

    fn apply(&mut self, op: Op, seq: u64) {
        let record = Record {
            src: None,
            cmd: None,
            seq,
            at: now().get(),
            op,
        };
        apply(&mut self.agenda, &record).expect("the record applies");
    }

    fn zone_of_due(&self, id: TaskId) -> &str {
        self.agenda
            .zone(self.agenda.task(id).unwrap().body.due.unwrap().zone)
    }

    fn zone_of_reminder(&self, id: TaskId, index: usize) -> &str {
        let list = self.agenda.task(id).unwrap().body.reminders;
        match self.agenda.reminders(list)[index].spec {
            ReminderSpec::At { zone, .. } => self.agenda.zone(zone),
            ReminderSpec::Before(_) => "before",
        }
    }
}

fn rows(op: &Op) -> &[RereadRow] {
    match op {
        Op::ZoneReread { items, .. } | Op::ZoneUndo { items, .. } => items,
        other => panic!("{other:?}"),
    }
}

fn items_of(op: &Op) -> Vec<ItemRow> {
    rows(op).iter().map(|r| r.item).collect()
}

#[test]
fn only_what_is_open_timed_ahead_and_unzoned_is_picked() {
    let mut w = World::new();
    let tomorrow = date(2026, 11, 3);
    // picked: an open task with a due time, its pending reminder (the Before one has no zone)
    let t1 = w.task(
        Some(w.when(tomorrow, Some((17, 0)))),
        &[
            ReminderSpec::Before(30),
            w.at(tomorrow, 16, 0, w.utc),
            w.at(tomorrow, 9, 0, w.berlin),
        ],
        false,
        Source::Page,
    );
    // not picked: done, date only, past, already under a zone, no date
    let done = w.task(
        Some(w.when(tomorrow, Some((9, 0)))),
        &[],
        true,
        Source::Page,
    );
    let date_only = w.task(Some(w.when(tomorrow, None)), &[], false, Source::Page);
    let past = w.task(
        Some(w.when(date(2026, 11, 1), Some((9, 0)))),
        &[],
        false,
        Source::Page,
    );
    let mut zoned = w.when(tomorrow, Some((9, 0)));
    zoned.zone = w.berlin;
    let _under_berlin = w.task(Some(zoned), &[], false, Source::Page);
    // a reminder alone moves although its task has no date
    let undated = w.task(None, &[w.at(tomorrow, 8, 0, w.utc)], false, Source::Page);
    // events: a timed one ahead, an all-day one, an undated one, a past one
    let e1 = w.event(Some(w.when(tomorrow, Some((10, 0)))), &[]);
    let _all_day = w.event(Some(w.when(tomorrow, None)), &[]);
    let _no_date = w.event(None, &[]);
    let _old = w.event(Some(w.when(date(2026, 10, 1), Some((10, 0)))), &[]);
    // a reminder that has gone off or was dismissed is not pending
    let spent = w.event(None, &[w.at(tomorrow, 8, 0, w.utc)]);
    w.agenda
        .reminders_mut(w.agenda.event(spent).unwrap().reminders)[0]
        .state = ReminderState::Alerted;

    let planned = plan_reread(&w.agenda, "Europe/Berlin", &rule("Europe/Berlin"), now()).unwrap();
    assert_eq!(planned.at, now());
    assert_eq!(
        items_of(&planned.op),
        [
            ItemRow::Task(t1.get()),
            ItemRow::Task(undated.get()),
            ItemRow::Event(e1.get())
        ]
    );
    let first = &rows(&planned.op)[0];
    assert_eq!(first.before.when.as_deref(), Some("UTC"));
    assert_eq!(first.after.when.as_deref(), Some("Europe/Berlin"));
    assert_eq!(first.before.reminders, [(1, "UTC".to_owned())]);
    assert_eq!(first.after.reminders, [(1, "Europe/Berlin".to_owned())]);
    let second = &rows(&planned.op)[1];
    assert_eq!(second.before.when, None);
    assert_eq!(second.after.reminders, [(0, "Europe/Berlin".to_owned())]);

    w.apply(planned.op, 1);
    assert_eq!(w.zone_of_due(t1), "Europe/Berlin");
    assert_eq!(w.zone_of_reminder(t1, 1), "Europe/Berlin");
    assert_eq!(w.zone_of_reminder(t1, 0), "before");
    for untouched in [done, date_only, past] {
        assert_eq!(w.zone_of_due(untouched), "UTC");
    }
    assert_eq!(w.zone_of_reminder(undated, 0), "Europe/Berlin");
}

#[test]
fn the_moment_is_judged_in_the_new_zone() {
    let mut w = World::new();
    let today = date(2026, 11, 2);
    // 10:30 and 11:30 meant in Berlin (now is 11:00 there): the first is past
    let past = w.task(
        Some(w.when(today, Some((10, 30)))),
        &[],
        false,
        Source::Page,
    );
    let ahead = w.task(
        Some(w.when(today, Some((11, 30)))),
        &[],
        false,
        Source::Page,
    );
    let planned = plan_reread(&w.agenda, "Europe/Berlin", &rule("Europe/Berlin"), now()).unwrap();
    assert_eq!(items_of(&planned.op), [ItemRow::Task(ahead.get())]);
    // in New York (05:00) 08:00 is ahead although 08:00 UTC has passed
    let ny = plan_reread(
        &w.agenda,
        "America/New_York",
        &rule("America/New_York"),
        now(),
    )
    .unwrap();
    assert_eq!(
        items_of(&ny.op),
        [ItemRow::Task(past.get()), ItemRow::Task(ahead.get())]
    );
    let early = w.task(Some(w.when(today, Some((8, 0)))), &[], false, Source::Page);
    let ny = plan_reread(
        &w.agenda,
        "America/New_York",
        &rule("America/New_York"),
        now(),
    )
    .unwrap();
    assert!(items_of(&ny.op).contains(&ItemRow::Task(early.get())));
}

#[test]
fn nothing_to_move_is_no_record() {
    let mut w = World::new();
    let berlin = rule("Europe/Berlin");
    assert!(plan_reread(&w.agenda, "Europe/Berlin", &berlin, now()).is_none());
    w.task(
        Some(w.when(date(2026, 11, 3), Some((9, 0)))),
        &[],
        false,
        Source::Page,
    );
    assert!(
        plan_reread(&w.agenda, "UTC", &rule("UTC"), now()).is_none(),
        "UTC changes no name"
    );
    assert!(plan_reread(&w.agenda, "Europe/Berlin", &berlin, UnixSecs::new(0)).is_none());
    assert!(plan_reread(&w.agenda, "Europe/Berlin", &berlin, now()).is_some());
}

#[test]
fn the_memos_of_the_moved_items_are_named() {
    let mut w = World::new();
    let memo = RecordingId::new(7).unwrap();
    w.task(
        Some(w.when(date(2026, 11, 3), Some((9, 0)))),
        &[],
        false,
        Source::Memo(memo),
    );
    w.task(
        Some(w.when(date(2026, 11, 3), Some((9, 0)))),
        &[],
        false,
        Source::Memo(memo),
    );
    w.task(
        Some(w.when(date(2026, 11, 3), Some((9, 0)))),
        &[],
        false,
        Source::Page,
    );
    let planned = plan_reread(&w.agenda, "Europe/Berlin", &rule("Europe/Berlin"), now()).unwrap();
    assert_eq!(planned.memos, [memo]);
}

#[test]
fn the_undo_puts_back_the_moved_places_and_leaves_an_item_edited_since() {
    let mut w = World::new();
    let tomorrow = date(2026, 11, 3);
    let kept = w.task(
        Some(w.when(tomorrow, Some((17, 0)))),
        &[w.at(tomorrow, 16, 0, w.utc)],
        false,
        Source::Page,
    );
    let edited = w.task(
        Some(w.when(tomorrow, Some((18, 0)))),
        &[],
        false,
        Source::Page,
    );
    let event = w.event(Some(w.when(tomorrow, Some((10, 0)))), &[]);
    let planned = plan_reread(&w.agenda, "Europe/Berlin", &rule("Europe/Berlin"), now()).unwrap();
    let Op::ZoneReread { id, .. } = planned.op else {
        panic!("a re-read");
    };
    assert_eq!(UnixSecs::new(i64::from(id)), now(), "its id is its time");
    w.apply(planned.op.clone(), 1);
    assert_eq!(reread_count(&w.agenda, "Europe/Berlin", id), 3);

    // a page edit after the re-read stamps the item and writes the new zone itself
    w.agenda.task_mut(edited).unwrap().changed = UnixSecs::new(now().get() + 60);
    assert_eq!(reread_count(&w.agenda, "Europe/Berlin", id), 2);
    let undo = plan_reread_undo(
        &w.agenda,
        "Europe/Berlin",
        id,
        UnixSecs::new(now().get() + 120),
    )
    .unwrap();
    assert_eq!(
        items_of(&undo.op),
        [ItemRow::Task(kept.get()), ItemRow::Event(event.get())]
    );
    let Op::ZoneUndo { id: undone, .. } = &undo.op else {
        panic!("an undo");
    };
    assert_eq!(*undone, id);
    w.apply(undo.op, 2);
    assert_eq!(w.zone_of_due(kept), "UTC");
    assert_eq!(w.zone_of_reminder(kept, 0), "UTC");
    assert_eq!(w.zone_of_due(edited), "Europe/Berlin", "the edit stays");
    assert_eq!(
        w.agenda
            .zone(w.agenda.event(event).unwrap().start.unwrap().zone),
        "UTC"
    );
    assert_eq!(reread_count(&w.agenda, "Europe/Berlin", id), 0);
    assert!(plan_reread_undo(&w.agenda, "Europe/Berlin", id, now()).is_none());
}

#[test]
fn an_item_made_after_the_zone_was_saved_is_never_taken_for_a_moved_one() {
    let mut w = World::new();
    let tomorrow = date(2026, 11, 3);
    w.task(
        Some(w.when(tomorrow, Some((17, 0)))),
        &[],
        false,
        Source::Page,
    );
    let planned = plan_reread(&w.agenda, "Europe/Berlin", &rule("Europe/Berlin"), now()).unwrap();
    let Op::ZoneReread { id, .. } = planned.op else {
        panic!("a re-read");
    };
    w.apply(planned.op, 1);
    // made under Berlin later: its stamp is after the re-read
    let mut mine = w.when(tomorrow, Some((12, 0)));
    mine.zone = w.berlin;
    let later = w.task(Some(mine), &[], false, Source::Page);
    w.agenda.task_mut(later).unwrap().changed = UnixSecs::new(now().get() + 5);
    assert_eq!(reread_count(&w.agenda, "Europe/Berlin", id), 1);
}

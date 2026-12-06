// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The index of the loaded agenda is built once and kept:
//! a draw builds nothing, a record builds it once, and the kept one answers as a fresh build would.

use super::*;
use crate::agenda::index::{builds_made, Index};
use crate::agenda::journal::{Op, Src};
use crate::agenda::model::{
    Agenda, Event as AgendaEvent, ProjectId, Reminder, ReminderSpec, Source, Task, TaskBody, When,
};
use crate::agenda::screens::orders_made;
use crate::date::{CivilDate, Clock};
use crate::view::TasksFilter;

/// 2026-10-27 12:00:00 UTC.
const NOON: i64 = 1_793_102_400;
const DAY: i64 = 86_400;

fn date(day: u8) -> CivilDate {
    CivilDate::new(2026, 10, day).expect("a date")
}

fn clock(hour: u8, minute: u8) -> Clock {
    Clock::new(hour, minute).expect("a time")
}

/// Tasks due today and tomorrow with reminders `minutes` before and at fixed times, and an event
/// today at 14:00: more reminders than the index holds, so it runs out of them during the day.
fn agenda() -> Agenda {
    agenda_with(8)
}

fn agenda_with(tasks: u8) -> Agenda {
    let mut agenda = Agenda::new();
    let zone = agenda.intern_zone("UTC").expect("room");
    for n in 0..tasks {
        let spec = if n % 2 == 0 {
            ReminderSpec::Before(15 + u32::from(n))
        } else {
            ReminderSpec::At {
                date: date(27 + n / 4),
                clock: clock(13 + n, 0),
                zone,
            }
        };
        let list = agenda.add_reminders(&[Reminder::new(spec)]).expect("room");
        let title = agenda.add_text(&format!("Task {n}")).expect("room");
        let mut body = TaskBody::new(title, ProjectId::INBOX);
        body.due = Some(When {
            date: date(27 + n % 2),
            clock: Some(clock(15 + n, 30)),
            zone,
        });
        body.reminders = list;
        agenda
            .add_task(|id| Task::new(id, body, Source::Page, UnixSecs::new(100)))
            .expect("room");
    }
    let title = agenda.add_text("Dentist").expect("room");
    agenda
        .add_event(|id| {
            let mut event = AgendaEvent::new(id, title, Source::Page, UnixSecs::new(100));
            event.start = Some(When {
                date: date(27),
                clock: Some(clock(14, 0)),
                zone,
            });
            event
        })
        .expect("room");
    agenda
}

fn loaded(agenda: Agenda) -> StoreEvent {
    StoreEvent::AgendaLoaded {
        agenda: LoadedAgenda::new(agenda),
        seq: 0,
        journal_len: 0,
    }
}

fn write_indexes(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| {
            matches!(
                e,
                Effect::Store(StoreCmd::Agenda(AgendaStore::WriteIndex(_)))
            )
        })
        .count()
}

/// A device at rest on Home, the time 12:00 told at 1 000 ms, the agenda loaded at 1 100 ms.
fn at_rest() -> Rig {
    rest_with(agenda())
}

fn rest_with(agenda: Agenda) -> Rig {
    let mut rig = Rig::with_list(3, 1_000);
    rig.app.set_utc(Some(UnixSecs::new(NOON)));
    rig.store(1_100, loaded(agenda));
    rig
}

/// Tells the time `secs` after noon and lets an event pass.
fn at_time(rig: &mut Rig, secs: i64) -> Vec<Effect> {
    rig.app.set_utc(Some(UnixSecs::new(NOON + secs)));
    let t = rig.now.get() + 1;
    rig.send(t, Event::Tick)
}

#[test]
fn the_load_builds_the_index_once_and_a_draw_builds_none() {
    let before = builds_made();
    let mut rig = at_rest();
    assert_eq!(builds_made() - before, 1, "the load's own");
    let after_load = builds_made();
    for _ in 0..5 {
        assert!(rig.app.home_day().is_some());
        assert!(rig.app.menu_counts().is_some());
        assert!(rig.app.standby_day().0.is_some());
        rig.view();
    }
    rig.short(Button::B, 2_000);
    rig.view();
    rig.short(Button::A, 3_000);
    rig.view();
    assert_eq!(builds_made(), after_load, "the draws and the presses");
}

#[test]
fn a_record_builds_the_index_once_for_the_file_and_the_screens() {
    let mut rig = at_rest();
    let mut fx = Vec::new();
    let title = rig.app.agenda().map(|a| a.tasks().len());
    assert_eq!(title, Some(8));
    let op = Op::TaskDone {
        id: 1,
        done: true,
        done_at: Some(NOON),
    };
    rig.app
        .agenda_commit(UnixSecs::new(NOON), Src::Device, op, &mut fx)
        .expect("accepted");
    let before = builds_made();
    let fx = rig.store(
        1_300,
        StoreEvent::Appended {
            seq: 1,
            journal_len: 100,
        },
    );
    assert_eq!(write_indexes(&fx), 1);
    for _ in 0..3 {
        rig.app.home_day();
        rig.app.menu_counts();
        rig.app.standby_day();
        rig.view();
    }
    assert_eq!(builds_made() - before, 1);
    let kept = rig.app.day_summary().expect("a summary");
    let fresh = Index::build(rig.app.agenda().expect("loaded"), UnixSecs::new(NOON), &UTC);
    assert_eq!(Some(kept.into_owned()), fresh, "the task is done in both");
}

#[test]
fn the_kept_index_answers_as_a_fresh_build_does_through_a_day_and_into_the_next() {
    let mut rig = at_rest();
    let mut made = 0;
    let mut secs = 0;
    while secs <= DAY + 6 * 3_600 {
        let before = builds_made();
        at_time(&mut rig, secs);
        made += builds_made() - before;
        let now = UnixSecs::new(NOON + secs);
        let moment = crate::agenda::index::Moment::at(now, &UTC).expect("a moment");
        let fresh = Index::build(rig.app.agenda().expect("loaded"), now, &UTC).expect("a build");
        let kept = rig.app.day_summary().expect("a summary");
        assert_eq!(kept.home(&moment), fresh.home(&moment), "home at {secs}");
        assert_eq!(kept.menu(&moment), fresh.menu(&moment), "menu at {secs}");
        assert_eq!(
            kept.standby(&moment, crate::connect::Remind::OFF),
            fresh.standby(&moment, crate::connect::Remind::OFF),
            "standby at {secs}"
        );
        secs += 421;
    }
    let fresh_builds = (DAY + 6 * 3_600) / 421 + 1;
    assert!(
        made < (fresh_builds / 5) as usize,
        "{made} builds for {fresh_builds} looks: only a new day and an used-up list build again"
    );
}

#[test]
fn a_new_day_builds_and_writes_the_index_once() {
    let mut rig = rest_with(agenda_with(3));
    let before = builds_made();
    let fx = at_time(&mut rig, 3_600);
    assert_eq!((builds_made() - before, write_indexes(&fx)), (0, 0));
    let fx = at_time(&mut rig, DAY);
    assert_eq!(
        (builds_made() - before, write_indexes(&fx)),
        (1, 1),
        "{fx:?}"
    );
    let fx = at_time(&mut rig, DAY + 60);
    assert_eq!((builds_made() - before, write_indexes(&fx)), (1, 0));
}

#[test]
fn a_clock_set_after_the_load_gets_its_index_at_the_next_event() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.store(1_100, loaded(agenda()));
    assert!(rig.app.day_summary().is_none(), "no clock, no summary");
    let before = builds_made();
    let fx = at_time(&mut rig, 0);
    assert_eq!(
        (builds_made() - before, write_indexes(&fx)),
        (1, 1),
        "{fx:?}"
    );
    assert!(rig.app.day_summary().is_some());
}

#[test]
fn a_load_that_finds_a_different_index_builds_once_and_writes_it() {
    let utc = UnixSecs::new(NOON);
    let current = Index::build(&agenda(), utc, &UTC).expect("a date");
    let other = Index::build(&Agenda::new(), utc, &UTC).expect("a date");
    for (held, writes) in [(Some(current), 0), (Some(other), 1), (None, 1)] {
        let mut rig = Rig::new(boot());
        rig.app.set_utc(Some(utc));
        rig.start(0);
        rig.store(300, StoreEvent::Index(held));
        rig.store(400, StoreEvent::ListLoaded { ids: Vec::new() });
        rig.frame_done(450);
        let before = builds_made();
        let fx = rig.store(500, loaded(agenda()));
        assert_eq!(builds_made() - before, 1);
        assert_eq!(write_indexes(&fx), writes);
    }
}

#[test]
fn a_new_view_of_tasks_makes_its_own_order_once() {
    let mut rig = at_rest();
    let mut fx = Vec::new();
    rig.app.enter(at(1_200), Screen::Tasks, &mut fx);
    rig.app.view();
    let before = orders_made();
    rig.chord_short(2_000);
    rig.app.view();
    rig.app.view();
    assert_eq!(orders_made() - before, 1, "WEEK: one order for its looks");
    assert_eq!(rig.app.nav.tasks_filter, TasksFilter::Week);
}

#[test]
fn the_tasks_order_is_made_once_for_every_press_until_the_agenda_or_the_day_changes() {
    let mut rig = at_rest();
    let mut fx = Vec::new();
    rig.app.enter(at(1_200), Screen::Tasks, &mut fx);
    rig.app.nav.tasks_filter = TasksFilter::All;
    let before = orders_made();
    for n in 0..4_u64 {
        rig.app.view();
        rig.short(Button::B, 2_000 + n * 1_000);
        rig.app.view();
    }
    rig.short(Button::A, 7_000);
    assert_eq!(
        orders_made() - before,
        1,
        "one for the first look, none for the presses"
    );

    let op = Op::TaskDone {
        id: 1,
        done: true,
        done_at: Some(NOON),
    };
    rig.app
        .agenda_commit(UnixSecs::new(NOON), Src::Device, op, &mut Vec::new())
        .expect("accepted");
    let before = orders_made();
    rig.store(
        8_000,
        StoreEvent::Appended {
            seq: 1,
            journal_len: 100,
        },
    );
    rig.short(Button::B, 9_000);
    rig.app.view();
    assert_eq!(
        orders_made() - before,
        1,
        "a record makes a new order, once"
    );
    let listed = rig.app.tasks_screen(None, 0).expect("a view");
    assert_eq!(listed.window.total, 8);
    assert_eq!(listed.open, 7, "the task done is not open any more");
    assert_eq!(orders_made() - before, 1);

    at_time(&mut rig, DAY);
    rig.app.view();
    rig.short(Button::B, 12_000);
    assert_eq!(orders_made() - before, 2, "a new day makes another");
}

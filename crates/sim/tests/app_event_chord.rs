// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The event detail's short chord end to end in virtual time: from an event detail reached from a
//! memo or from the Calendar the chord opens the Calendar's day at the event's date, further chords
//! go week → month → day at that date, BACK returns to the event detail, an undated event has no
//! such chord, and the Menu still opens the Calendar on today. Both builds.

mod common;

use common::org::{event_op, memo_op, org_device, seed, MONDAY};
use common::{chord_long, chord_short, long, recording_bytes, short};
use nota_core::agenda::journal::Op;
use nota_core::app::Screen;
use nota_core::date::CivilDate;
use nota_core::nav::Label;
use nota_core::view::{
    Bench, CalendarView, EventView, MenuEntry, MonthView, Pill, ViewModel, WeekView,
};
use nota_core::Button;
use nota_sim::{card_with, ms, World};
use nota_storage::MemVfs;

fn day(d: u8) -> CivilDate {
    CivilDate::new(2025, 10, d).unwrap()
}

/// Memo 2 made the event "Visit" on Tuesday the 14th, a week and a day after the clock's Monday.
fn memo_with_a_dated_event() -> Op {
    let Op::Commit { memo, mut outcome } = memo_op(2, &[], &[(4, "Visit")]) else {
        unreachable!("memo_op makes a commit")
    };
    outcome.events[0].start_date = Some("2025-10-14".to_owned());
    Op::Commit { memo, outcome }
}

/// An event of the page that has no start: the model dropped its date.
fn undated_op(n: u32, title: &str) -> Op {
    let Op::EventSet { mut event } = event_op(n, title, "2025-10-06", "09:00", 30) else {
        unreachable!("event_op makes an event")
    };
    event.start_date = None;
    event.start_time = None;
    event.zone = None;
    Op::EventSet { event }
}

/// Monday the 6th 09:00 (today): lunch today, the dentist on Wednesday, the trip on Monday the 13th.
fn ops() -> Vec<Op> {
    vec![
        event_op(1, "Lunch", "2025-10-06", "12:00", 30),
        event_op(2, "Dentist", "2025-10-08", "10:00", 30),
        event_op(3, "Trip", "2025-10-13", "09:00", 30),
        memo_with_a_dated_event(),
        undated_op(7, "Some party"),
    ]
}

fn device() -> World {
    let mut card: MemVfs = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(&mut card, ops());
    org_device(card, MONDAY, true, false)
}

fn view_of(world: &World) -> ViewModel {
    match world.app.view() {
        ViewModel::Toast { under, .. } => *under,
        other => other,
    }
}

fn screens(world: &World) -> Vec<Screen> {
    world
        .app
        .path()
        .places()
        .iter()
        .map(|p| p.screen.clone())
        .collect()
}

fn open_from_menu(world: &mut World, entry: MenuEntry) {
    long(world, Button::B);
    for _ in 0..8 {
        let ViewModel::Menu(menu) = view_of(world) else {
            panic!("the Menu is on show");
        };
        if menu.rows[menu.cursor].entry == entry {
            break;
        }
        short(world, Button::B);
    }
    long(world, Button::B);
    world.run_for(ms(1_000));
}

fn day_view(world: &World) -> CalendarView {
    match view_of(world) {
        ViewModel::CalendarDay(view) => view,
        other => panic!("the Calendar's day: {other:?}"),
    }
}

fn week_view(world: &World) -> WeekView {
    match view_of(world) {
        ViewModel::CalendarWeek(view) => view,
        other => panic!("the Calendar's week: {other:?}"),
    }
}

fn month_view(world: &World) -> MonthView {
    match view_of(world) {
        ViewModel::CalendarMonth(view) => view,
        other => panic!("the Calendar's month: {other:?}"),
    }
}

fn event_view(world: &World) -> EventView {
    match view_of(world) {
        ViewModel::Event(view) => view,
        other => panic!("the event detail: {other:?}"),
    }
}

/// Memo 2's event detail, reached through the memo list and the workbench's `EVENTS` stop.
fn open_the_memos_event(world: &mut World) {
    open_from_menu(world, MenuEntry::Memos);
    short(world, Button::B); // the list is newest first: 3, 2, 1
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    common::walk_to(world, Bench::List(Pill::Events, 0));
    long(world, Button::B);
    assert!(matches!(world.app.screen(), Screen::Event(_)));
}

/// The event `title` opened from the Calendar: Menu → Calendar, stepped to it, opened.
fn open_the_calendars_event(world: &mut World, title: &str) {
    open_from_menu(world, MenuEntry::Calendar);
    for _ in 0..4 {
        let view = day_view(world);
        if view.cursor.is_some_and(|c| view.events[c].title == title) {
            break;
        }
        short(world, Button::B);
    }
    long(world, Button::B);
    assert!(matches!(world.app.screen(), Screen::Event(_)));
    assert_eq!(event_view(world).title, title);
}

/// The event detail of next Tuesday, reached from a memo: the chord shows the day of that Tuesday,
/// again the week, again the month with that date, again the day.
#[test]
fn from_a_memo_the_chord_opens_the_day_of_the_event_then_week_month_and_day_at_that_date() {
    let mut world = device();
    open_the_memos_event(&mut world);
    assert_eq!(event_view(&world).date(), Some(day(14)));
    assert_eq!(world.app.labels().chord, Some(Label::Day));
    assert_eq!(event_view(&world).label_state().chord, Some(Label::Day));
    let depth = screens(&world).len();

    chord_short(&mut world);
    assert_eq!(world.app.screen(), Screen::Calendar);
    assert_eq!(screens(&world).len(), depth + 1, "pushed on the event");
    let view = day_view(&world);
    assert_eq!((view.day, view.is_today), (Some(day(14)), false));
    assert_eq!(view.events.len(), 1);
    assert_eq!(view.events[0].title, "Visit");
    assert_eq!(view.cursor, Some(0));
    assert_eq!(world.app.labels().chord, Some(Label::Week));

    chord_short(&mut world);
    let week = week_view(&world);
    assert_eq!((week.monday(), week.cursor), (day(13), 1));
    assert_eq!(world.app.labels().chord, Some(Label::Month));

    chord_short(&mut world);
    let month = month_view(&world);
    assert_eq!(month.cursor_date(), day(14), "the month with that date");
    assert_eq!(
        world.app.labels().chord,
        Some(Label::Day),
        "back to that day"
    );
    assert_eq!(
        month.label_state().chord,
        Some(Label::Day),
        "the drawn word is the gesture's"
    );

    chord_short(&mut world);
    let view = day_view(&world);
    assert_eq!((view.day, view.is_today), (Some(day(14)), false));
    assert_eq!(view.events[0].title, "Visit");
    assert_eq!(view.cursor, Some(0));

    // BACK returns to the event detail, then to the workbench below it
    long(&mut world, Button::A);
    assert!(matches!(world.app.screen(), Screen::Event(_)));
    assert_eq!(screens(&world).len(), depth);
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
}

/// From the Calendar's own event: the cursor lands on that event, the cycle stays on its date
/// (not on today), and BACK twice reaches the Calendar again.
#[test]
fn from_the_calendar_the_chord_lands_on_the_event_and_the_cycle_keeps_its_date() {
    let mut world = device();
    open_the_calendars_event(&mut world, "Trip");

    chord_short(&mut world);
    let view = day_view(&world);
    assert_eq!((view.day, view.is_today), (Some(day(13)), false));
    assert_eq!(view.events[view.cursor.unwrap()].title, "Trip");

    chord_short(&mut world);
    assert_eq!(week_view(&world).monday(), day(13));
    assert_eq!(week_view(&world).cursor, 0);
    chord_short(&mut world);
    assert_eq!(month_view(&world).cursor_date(), day(13));
    chord_short(&mut world);
    assert_eq!(day_view(&world).day, Some(day(13)));

    long(&mut world, Button::A);
    assert!(matches!(world.app.screen(), Screen::Event(_)));
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Calendar);
}

/// The anchor is for the chord from an event only: the Menu opens the Calendar on today again, and
/// its chord cycle lands on today.
#[test]
fn from_the_menu_the_calendar_still_opens_on_today_after_an_anchored_visit() {
    let mut world = device();
    open_the_memos_event(&mut world);
    chord_short(&mut world);
    assert_eq!(day_view(&world).day, Some(day(14)));
    chord_long(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);

    open_from_menu(&mut world, MenuEntry::Calendar);
    let view = day_view(&world);
    assert_eq!((view.day, view.is_today), (Some(day(6)), true));
    // stepped to the 13th, the chord still lands on the week of today, not of the 13th
    short(&mut world, Button::B);
    short(&mut world, Button::B);
    assert_eq!(day_view(&world).day, Some(day(13)));
    chord_short(&mut world);
    assert_eq!(week_view(&world).monday(), day(6));
    chord_short(&mut world);
    chord_short(&mut world);
    let view = day_view(&world);
    assert_eq!((view.day, view.is_today), (Some(day(6)), true));
}

/// An event without a date has no day to open: the chord is not labelled, does nothing and is
/// not HOME either.
#[test]
fn an_undated_event_has_no_chord() {
    let mut world = device();
    open_from_menu(&mut world, MenuEntry::Calendar);
    // past the last day with an event: the undated list
    for _ in 0..4 {
        if matches!(view_of(&world), ViewModel::Undated(_)) {
            break;
        }
        short(&mut world, Button::B);
    }
    long(&mut world, Button::B);
    assert!(matches!(world.app.screen(), Screen::Event(_)));
    assert_eq!(event_view(&world).date(), None);
    assert_eq!(world.app.labels().chord, None);
    let (before, depth) = (world.app.screen(), screens(&world).len());
    chord_short(&mut world);
    assert_eq!(world.app.screen(), before, "not HOME, not the Calendar");
    assert_eq!(screens(&world).len(), depth);
}

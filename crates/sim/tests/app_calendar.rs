// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The Calendar's day, the event detail and the list of undated events end to end in virtual time:
//! the views the screen shows at each position, the labels of the picture against the labels of the
//! gesture, and the walk past the last day into the undated list and back, in both builds.

mod common;

use common::org::{event_op, org_device, seed, MONDAY};
use common::{long, recording_bytes, short};
use nota_core::agenda::journal::Op;
use nota_core::agenda::model::EventId;
use nota_core::app::Screen;
use nota_core::date::CivilDate;
use nota_core::nav::Label;
use nota_core::time::ClockState;
use nota_core::view::{CalendarView, EventSpan, EventView, MenuEntry, UndatedView, ViewModel};
use nota_core::Button;
use nota_sim::{card_with, ms, World};
use nota_storage::MemVfs;

fn day(d: u8) -> CivilDate {
    CivilDate::new(2025, 10, d).unwrap()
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

/// Monday the 6th 09:00: the lunch today, a dentist on Wednesday and a trip on Monday the 13th.
fn dated() -> Vec<Op> {
    vec![
        event_op(1, "Lunch", "2025-10-06", "12:00", 30),
        event_op(2, "Dentist", "2025-10-08", "10:00", 30),
        event_op(3, "Trip", "2025-10-13", "09:00", 30),
    ]
}

fn device(ops: Vec<Op>) -> World {
    let mut card: MemVfs = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(&mut card, ops);
    org_device(card, MONDAY, true, false)
}

fn view_of(world: &World) -> ViewModel {
    match world.app.view() {
        ViewModel::Toast { under, .. } => *under,
        other => other,
    }
}

fn cursor(world: &World) -> usize {
    world.app.path().current().cursor
}

fn open_calendar(world: &mut World) {
    long(world, Button::B);
    for _ in 0..8 {
        let ViewModel::Menu(menu) = view_of(world) else {
            panic!("the Menu is on show");
        };
        if menu.rows[menu.cursor].entry == MenuEntry::Calendar {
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

fn undated_view(world: &World) -> UndatedView {
    match view_of(world) {
        ViewModel::Undated(view) => view,
        other => panic!("the undated list: {other:?}"),
    }
}

fn event_view(world: &World) -> EventView {
    match view_of(world) {
        ViewModel::Event(view) => view,
        other => panic!("the event detail: {other:?}"),
    }
}

/// What the drawers do with a view's fields, said in labels: the picture's labels are the
/// gesture's (`App::labels`), whatever the position.
fn assert_picture_and_gesture_agree(world: &World) {
    let labels = world.app.labels();
    let (shorts, b_long) = match view_of(world) {
        ViewModel::CalendarDay(view) => (
            !view.still && !view.alone,
            view.cursor.is_some().then_some(Label::Open),
        ),
        ViewModel::Undated(view) => (!view.alone, Some(Label::Open)),
        ViewModel::Event(view) => (false, view.has_memo_item().then_some(Label::Open)),
        other => panic!("not a screen of this task: {other:?}"),
    };
    assert_eq!(labels.a[0].is_some(), shorts, "UP: {labels:?}");
    assert_eq!(labels.b[0].is_some(), shorts, "DOWN: {labels:?}");
    assert_eq!(labels.b[1], b_long, "B long: {labels:?}");
    assert_eq!(labels.a[1], Some(Label::Back));
}

#[test]
fn the_calendar_shows_the_real_day_and_the_picture_says_what_the_gestures_do() {
    let mut world = device(dated());
    open_calendar(&mut world);
    assert_eq!(world.app.screen(), Screen::Calendar);
    let view = day_view(&world);
    assert_eq!((view.day, view.is_today), (Some(day(6)), true));
    assert_eq!(view.events.len(), 1);
    assert_eq!(view.events[0].title, "Lunch");
    assert_eq!(view.cursor, Some(cursor(&world)));
    assert_eq!(view.now_min, Some(9 * 60), "the now-line on today");
    assert_picture_and_gesture_agree(&world);

    for expected in [day(8), day(13)] {
        short(&mut world, Button::B);
        let view = day_view(&world);
        assert_eq!(
            (view.day, view.is_today, view.now_min),
            (Some(expected), false, None)
        );
        assert_eq!(view.cursor, Some(0));
        assert_picture_and_gesture_agree(&world);
    }
    short(&mut world, Button::A);
    assert_eq!(day_view(&world).day, Some(day(8)));
    assert_picture_and_gesture_agree(&world);
}

#[test]
fn a_lone_event_with_no_other_day_is_alone_and_an_empty_agenda_has_only_back() {
    let mut world = device(vec![event_op(1, "Lunch", "2025-10-06", "12:00", 30)]);
    open_calendar(&mut world);
    let view = day_view(&world);
    assert_eq!((view.still, view.alone), (false, true));
    assert_picture_and_gesture_agree(&world);

    let mut empty = device(vec![]);
    open_calendar(&mut empty);
    let view = day_view(&empty);
    assert!(view.events.is_empty() && view.cursor.is_none());
    assert_eq!((view.still, view.alone), (true, false));
    assert_picture_and_gesture_agree(&empty);
}

#[test]
fn past_the_last_day_the_undated_list_follows_and_a_short_goes_back_to_that_day() {
    let mut ops = dated();
    ops.push(undated_op(7, "Maybe the dentist"));
    ops.push(undated_op(8, "Some party"));
    let mut world = device(ops);
    open_calendar(&mut world);
    for expected in [day(8), day(13)] {
        short(&mut world, Button::B);
        assert_eq!(day_view(&world).day, Some(expected));
    }
    // the trip is the last event of the last day: B short goes on to the list
    short(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Calendar);
    let list = undated_view(&world);
    let titles: Vec<_> = list.rows.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(titles, ["Maybe the dentist", "Some party"]);
    assert_eq!((list.window.total, list.window.cursor), (2, Some(0)));
    assert!(!list.alone);
    assert_picture_and_gesture_agree(&world);

    short(&mut world, Button::B);
    assert_eq!(undated_view(&world).window.cursor, Some(1));
    short(&mut world, Button::B);
    assert_eq!(undated_view(&world).window.cursor, Some(1), "no wrapping");
    assert_eq!(cursor(&world), 1, "the path's cursor stays on the last row");
    short(&mut world, Button::A);
    assert_eq!(undated_view(&world).window.cursor, Some(0));
    assert_picture_and_gesture_agree(&world);

    // A short on the first row: the last day with an event, the cursor on its last event
    short(&mut world, Button::A);
    let back = day_view(&world);
    assert_eq!((back.day, back.cursor), (Some(day(13)), Some(0)));
    assert_picture_and_gesture_agree(&world);
    short(&mut world, Button::B);
    assert_eq!(
        undated_view(&world).window.cursor,
        Some(0),
        "the list again"
    );
}

#[test]
fn an_undated_event_opens_with_no_day_and_back_returns_to_its_row() {
    let mut ops = dated();
    ops.push(undated_op(7, "Maybe the dentist"));
    ops.push(undated_op(8, "Some party"));
    let mut world = device(ops);
    open_calendar(&mut world);
    for _ in 0..3 {
        short(&mut world, Button::B);
    }
    short(&mut world, Button::B);
    assert_eq!(undated_view(&world).window.cursor, Some(1));

    long(&mut world, Button::B);
    let Screen::Event(id) = world.app.screen() else {
        panic!("the event detail: {:?}", world.app.screen());
    };
    assert_eq!(id, EventId::new(8).unwrap());
    let view = event_view(&world);
    assert_eq!(
        (view.title.as_str(), view.span),
        ("Some party", EventSpan::Undated)
    );
    assert_picture_and_gesture_agree(&world);

    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Calendar);
    let list = undated_view(&world);
    assert_eq!(
        list.window.cursor,
        Some(1),
        "back on the row that was opened"
    );
}

#[test]
fn with_only_undated_events_today_is_empty_and_the_list_is_one_step_on() {
    let mut world = device(vec![undated_op(7, "Maybe the dentist")]);
    open_calendar(&mut world);
    let today = day_view(&world);
    assert!(today.events.is_empty());
    assert_eq!(
        (today.still, today.alone),
        (false, false),
        "the list is somewhere to go"
    );
    assert_picture_and_gesture_agree(&world);

    short(&mut world, Button::B);
    let list = undated_view(&world);
    assert_eq!(list.rows.len(), 1);
    assert!(list.alone, "one row and no day to go back to");
    assert_picture_and_gesture_agree(&world);
    // A short has nowhere to go and is not labelled, so it is dropped
    short(&mut world, Button::A);
    assert_eq!(undated_view(&world).window.cursor, Some(0));
}

#[test]
fn leaving_the_calendar_from_the_undated_list_opens_it_on_today_the_next_time() {
    let mut world = device(vec![undated_op(7, "Maybe the dentist")]);
    open_calendar(&mut world);
    short(&mut world, Button::B);
    assert!(matches!(view_of(&world), ViewModel::Undated(_)));
    long(&mut world, Button::A);
    assert_eq!(
        world.app.screen(),
        Screen::Menu,
        "the Menu is under the Calendar"
    );
    long(&mut world, Button::B);
    world.run_for(ms(500));
    let view = day_view(&world);
    assert_eq!((view.day, view.is_today), (Some(day(6)), true));
}

/// A device whose clock is not set, with `ops` on the card.
fn no_clock_device(ops: Vec<Op>) -> World {
    let mut card: MemVfs = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(&mut card, ops);
    let mut info = common::boot(true, true);
    info.clock = ClockState::NotSet;
    let mut world = World::new(info, Some(card));
    world.store_latency = ms(100);
    world.start();
    world.run_for(ms(1_500));
    world
}

/// With no clock and no day stepped to the Calendar is an empty day with no name (the header says
/// `NO CLOCK`), and the undated list is one step on.
#[test]
fn without_a_clock_the_calendar_is_an_empty_day_and_the_undated_list_is_one_step_on() {
    let mut ops = dated();
    ops.push(undated_op(7, "Maybe the dentist"));
    let mut world = no_clock_device(ops);
    open_calendar(&mut world);
    assert_eq!(world.app.screen(), Screen::Calendar);
    let view = day_view(&world);
    assert_eq!(view.day, None);
    assert!(view.events.is_empty() && view.cursor.is_none() && !view.is_today);
    assert_eq!(view.now_min, None);
    assert!(!view.still, "the undated list is somewhere to go");
    assert_picture_and_gesture_agree(&world);

    short(&mut world, Button::B);
    let list = undated_view(&world);
    assert_eq!(list.rows.len(), 1);
    assert_eq!(list.rows[0].title, "Maybe the dentist");
    assert_picture_and_gesture_agree(&world);
    long(&mut world, Button::B);
    assert!(matches!(world.app.screen(), Screen::Event(_)));
    assert_eq!(event_view(&world).span, EventSpan::Undated);
}

/// Nothing at all to walk to without a clock: only BACK is labelled, and no press moves the screen.
#[test]
fn without_a_clock_and_without_undated_events_only_back_is_labelled() {
    let mut world = no_clock_device(dated());
    open_calendar(&mut world);
    let view = day_view(&world);
    assert_eq!(view.day, None);
    assert!(view.still);
    assert_picture_and_gesture_agree(&world);
    let frames = world.frames.len();
    short(&mut world, Button::B);
    assert_eq!(world.frames.len(), frames, "B short has nothing to do");
    assert_eq!(day_view(&world).day, None);
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The Calendar's week and month views end to end in virtual time: the short chord switches day →
//! week → month → day and lands on the current one, the shorts walk the dates and cross the borders
//! of the week and the month, B long opens a date's day and BACK returns to the view or leaves, and
//! the chord's word in the labels is what the dispatch does with the chord. Both builds.

mod common;

use common::org::{event_op, org_device, seed, MONDAY};
use common::{chord_long, chord_short, long, recording_bytes, short};
use nota_core::agenda::journal::Op;
use nota_core::app::Screen;
use nota_core::date::CivilDate;
use nota_core::nav::{Label, Labels};
use nota_core::time::ClockState;
use nota_core::view::{CalendarView, MenuEntry, MonthView, ViewModel, WeekView};
use nota_core::Button;
use nota_sim::{card_with, ms, World};
use nota_storage::MemVfs;

fn day(y: u16, m: u8, d: u8) -> CivilDate {
    CivilDate::new(y, m, d).unwrap()
}

/// Monday the 6th 09:00: the lunch today, a dentist on Wednesday and a trip on Monday the 13th.
fn dated() -> Vec<Op> {
    vec![
        event_op(1, "Lunch", "2025-10-06", "12:00", 30),
        event_op(2, "Dentist", "2025-10-08", "10:00", 30),
        event_op(3, "Trip", "2025-10-13", "09:00", 30),
    ]
}

fn card(ops: Vec<Op>) -> MemVfs {
    let mut card: MemVfs = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(&mut card, ops);
    card
}

fn device(ops: Vec<Op>) -> World {
    org_device(card(ops), MONDAY, true, false)
}

/// The same with the clock reading 09:00 of `today`.
fn device_on(today: CivilDate, ops: Vec<Op>) -> World {
    org_device(card(ops), today.days() * 86_400 + 9 * 3_600, true, false)
}

fn no_clock_device(ops: Vec<Op>) -> World {
    let mut info = common::boot(true, true);
    info.clock = ClockState::NotSet;
    let mut world = World::new(info, Some(card(ops)));
    world.store_latency = ms(100);
    world.start();
    world.run_for(ms(1_500));
    world
}

fn view_of(world: &World) -> ViewModel {
    match world.app.view() {
        ViewModel::Toast { under, .. } => *under,
        other => other,
    }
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

fn labels(world: &World) -> Labels {
    world.app.labels()
}

/// What the picture says of the chord is what the gesture does: the word the view carries is the
/// word of the labels, and a chord without a word changes nothing (it is not HOME either), one with
/// a word changes the view.
fn assert_chord_agrees(world: &mut World) {
    let word = labels(world).chord;
    let carried = match view_of(world) {
        ViewModel::CalendarDay(view) => view.chord,
        ViewModel::CalendarWeek(view) => view.label_state().chord,
        ViewModel::CalendarMonth(view) => view.label_state().chord,
        ViewModel::Undated(view) => view.chord,
        other => panic!("not a Calendar view: {other:?}"),
    };
    assert_eq!(carried, word, "the picture and the labels name the chord");
    // the rail collapses by itself while the test waits: it is not what the chord did
    let shape = |view: ViewModel| {
        format!("{view:?}")
            .replace("rail: Expanded", "")
            .replace("rail: Slim", "")
    };
    let before = shape(view_of(world));
    chord_short(world);
    assert_eq!(world.app.screen(), Screen::Calendar, "never HOME");
    assert_eq!(
        shape(view_of(world)) != before,
        word.is_some(),
        "the chord acts when it has a word: {word:?}"
    );
}

fn assert_walk_labels(world: &World) {
    let labels = labels(world);
    assert_eq!(labels.a, [Some(Label::Up), Some(Label::Back)]);
    assert_eq!(labels.b, [Some(Label::Down), Some(Label::Open)]);
}

// --- the chord ---------------------------------------------------------------------------------------

#[test]
fn the_chord_cycles_day_week_month_day_and_names_the_next_view() {
    let mut world = device(dated());
    open_calendar(&mut world);
    assert_eq!(labels(&world).chord, Some(Label::Week));
    assert_eq!(day_view(&world).chord, Some(Label::Week));

    chord_short(&mut world);
    assert_eq!(
        world.app.screen(),
        Screen::Calendar,
        "the chord is not HOME"
    );
    let week = week_view(&world);
    assert_eq!(week.monday(), day(2025, 10, 6));
    assert_eq!((week.cursor, week.today), (0, Some(0)));
    let counts: Vec<u32> = week.days.iter().map(|d| d.count).collect();
    assert_eq!(
        counts,
        [1, 0, 1, 0, 0, 0, 0],
        "lunch on Monday, the dentist on Wednesday"
    );
    assert_eq!(labels(&world).chord, Some(Label::Month));
    assert_walk_labels(&world);

    chord_short(&mut world);
    let month = month_view(&world);
    assert_eq!(month.first, day(2025, 10, 1));
    assert_eq!(month.cursor_date(), day(2025, 10, 6));
    assert_eq!(month.today, Some(month.cursor));
    assert_eq!(labels(&world).chord, Some(Label::Today));
    assert_eq!(month.label_state().chord, Some(Label::Today));
    assert_walk_labels(&world);

    chord_short(&mut world);
    let today = day_view(&world);
    assert_eq!((today.day, today.is_today), (Some(day(2025, 10, 6)), true));
    assert_eq!(today.events.len(), 1);
    assert_eq!(labels(&world).chord, Some(Label::Week));
}

/// The chord lands on the current day, week or month with the cursor on today; the date reached by
/// the shorts is not kept.
#[test]
fn the_chord_lands_on_the_current_view_and_not_on_the_date_reached() {
    let mut world = device(dated());
    open_calendar(&mut world);
    for expected in [day(2025, 10, 8), day(2025, 10, 13)] {
        short(&mut world, Button::B);
        assert_eq!(day_view(&world).day, Some(expected));
    }
    chord_short(&mut world);
    let week = week_view(&world);
    assert_eq!(
        week.monday(),
        day(2025, 10, 6),
        "the week of today, not of the 13th"
    );
    assert_eq!(week.cursor_date(), day(2025, 10, 6));

    for _ in 0..3 {
        short(&mut world, Button::B);
    }
    assert_eq!(week_view(&world).cursor_date(), day(2025, 10, 9));
    chord_short(&mut world);
    let month = month_view(&world);
    assert_eq!(
        month.cursor_date(),
        day(2025, 10, 6),
        "today again, not the 9th"
    );

    short(&mut world, Button::B);
    assert_eq!(month_view(&world).cursor_date(), day(2025, 10, 7));
    chord_short(&mut world);
    let today = day_view(&world);
    assert_eq!(today.day, Some(day(2025, 10, 6)));
    assert!(today.is_today);
    assert_eq!(
        today.cursor,
        Some(0),
        "the cursor on the next event of today"
    );
}

/// The long chord is HOME in every view of the Calendar, the short one is the view.
#[test]
fn the_long_chord_is_home_in_every_view_of_the_calendar() {
    for presses in 0..3 {
        let mut world = device(dated());
        open_calendar(&mut world);
        for _ in 0..presses {
            chord_short(&mut world);
        }
        assert_eq!(world.app.screen(), Screen::Calendar);
        chord_long(&mut world);
        assert_eq!(
            world.app.screen(),
            Screen::Home,
            "after {presses} short chords"
        );
        assert_eq!(world.app.path().depth(), 1);
    }
}

#[test]
fn the_chord_never_goes_home_and_agrees_with_its_label_in_every_view() {
    let mut world = device(dated());
    open_calendar(&mut world);
    for _ in 0..7 {
        assert_chord_agrees(&mut world);
    }
    short(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Calendar);
}

// --- the dates ---------------------------------------------------------------------------------------

#[test]
fn the_shorts_walk_the_dates_and_move_to_the_next_or_previous_week_at_the_border() {
    let mut world = device(dated());
    open_calendar(&mut world);
    chord_short(&mut world);
    // Monday the 6th: A short before the first date goes to Sunday of the previous week
    short(&mut world, Button::A);
    let previous = week_view(&world);
    assert_eq!(previous.monday(), day(2025, 9, 29));
    assert_eq!(
        (previous.cursor, previous.cursor_date()),
        (6, day(2025, 10, 5))
    );
    assert_eq!(previous.today, None, "today is in another week");
    assert_walk_labels(&world);

    short(&mut world, Button::B);
    let again = week_view(&world);
    assert_eq!(
        (again.monday(), again.cursor, again.today),
        (day(2025, 10, 6), 0, Some(0))
    );

    // empty dates are not skipped: the 7th is the next date though it has no event
    short(&mut world, Button::B);
    let tuesday = week_view(&world);
    assert_eq!((tuesday.cursor, tuesday.days[1].count), (1, 0));
    for _ in 0..5 {
        short(&mut world, Button::B);
    }
    assert_eq!(week_view(&world).cursor_date(), day(2025, 10, 12));
    short(&mut world, Button::B);
    let next = week_view(&world);
    assert_eq!(
        (next.monday(), next.cursor, next.days[0].count),
        (day(2025, 10, 13), 0, 1),
        "past Sunday the view moves on, the trip is on Monday"
    );
}

#[test]
fn the_month_moves_on_past_its_first_and_last_date_and_through_a_leap_february() {
    let mut world = device_on(day(2025, 10, 31), dated());
    open_calendar(&mut world);
    chord_short(&mut world);
    chord_short(&mut world);
    assert_eq!(month_view(&world).cursor_date(), day(2025, 10, 31));
    short(&mut world, Button::B);
    let november = month_view(&world);
    assert_eq!(
        (november.first, november.cursor_date()),
        (day(2025, 11, 1), day(2025, 11, 1))
    );
    short(&mut world, Button::A);
    let october = month_view(&world);
    assert_eq!(
        (october.first, october.cursor_date()),
        (day(2025, 10, 1), day(2025, 10, 31))
    );
    for _ in 0..30 {
        short(&mut world, Button::A);
    }
    assert_eq!(month_view(&world).cursor_date(), day(2025, 10, 1));
    short(&mut world, Button::A);
    let september = month_view(&world);
    assert_eq!(
        (september.first, september.cursor_date()),
        (day(2025, 9, 1), day(2025, 9, 30))
    );

    let mut leap = device_on(day(2028, 2, 28), vec![]);
    open_calendar(&mut leap);
    chord_short(&mut leap);
    chord_short(&mut leap);
    short(&mut leap, Button::B);
    let feb = month_view(&leap);
    assert_eq!(
        (feb.first, feb.cursor_date()),
        (day(2028, 2, 1), day(2028, 2, 29))
    );
    assert_eq!(feb.weeks(), 5);
    short(&mut leap, Button::B);
    let march = month_view(&leap);
    assert_eq!(
        (march.first, march.cursor_date()),
        (day(2028, 3, 1), day(2028, 3, 1))
    );
    short(&mut leap, Button::A);
    assert_eq!(month_view(&leap).cursor_date(), day(2028, 2, 29));

    let mut common_year = device_on(day(2027, 2, 28), vec![]);
    open_calendar(&mut common_year);
    chord_short(&mut common_year);
    chord_short(&mut common_year);
    short(&mut common_year, Button::B);
    assert_eq!(
        month_view(&common_year).cursor_date(),
        day(2027, 3, 1),
        "no 29th in 2027"
    );
}

#[test]
fn the_year_ends_in_the_week_and_the_next_one_begins() {
    let mut world = device_on(day(2026, 12, 31), vec![]);
    open_calendar(&mut world);
    chord_short(&mut world);
    let week = week_view(&world);
    assert_eq!(
        (week.monday(), week.cursor_date()),
        (day(2026, 12, 28), day(2026, 12, 31))
    );
    short(&mut world, Button::B);
    let new_year = week_view(&world);
    assert_eq!(
        (new_year.monday(), new_year.cursor_date(), new_year.cursor),
        (day(2026, 12, 28), day(2027, 1, 1), 4),
        "the week of the 28th runs on into January"
    );
    for _ in 0..3 {
        short(&mut world, Button::B);
    }
    let next = week_view(&world);
    assert_eq!(
        (next.monday(), next.cursor_date(), next.cursor),
        (day(2027, 1, 4), day(2027, 1, 4), 0)
    );
    for _ in 0..4 {
        short(&mut world, Button::A);
    }
    assert_eq!(week_view(&world).cursor_date(), day(2026, 12, 31));
}

// --- opening a date, BACK ----------------------------------------------------------------------------

#[test]
fn b_long_opens_the_dates_day_and_back_returns_to_the_week_with_the_cursor_on_it() {
    let mut world = device(dated());
    open_calendar(&mut world);
    chord_short(&mut world);
    short(&mut world, Button::B);
    short(&mut world, Button::B);
    assert_eq!(week_view(&world).cursor_date(), day(2025, 10, 8));

    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Calendar);
    let dentist = day_view(&world);
    assert_eq!(
        (dentist.day, dentist.is_today),
        (Some(day(2025, 10, 8)), false)
    );
    assert_eq!(dentist.events[0].title, "Dentist");
    assert_eq!(dentist.cursor, Some(0));
    assert_eq!(
        labels(&world).chord,
        Some(Label::Week),
        "the chord leads to the current week"
    );

    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Calendar);
    assert_eq!(
        week_view(&world).cursor_date(),
        day(2025, 10, 8),
        "back in the week"
    );
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Menu, "one more BACK leaves");
}

#[test]
fn a_date_without_events_opens_as_no_events_and_back_goes_to_the_day_it_ended_on() {
    let mut world = device(dated());
    open_calendar(&mut world);
    chord_short(&mut world);
    short(&mut world, Button::B);
    assert_eq!(week_view(&world).cursor_date(), day(2025, 10, 7));
    long(&mut world, Button::B);
    let tuesday = day_view(&world);
    assert_eq!(tuesday.day, Some(day(2025, 10, 7)));
    assert!(tuesday.events.is_empty() && tuesday.cursor.is_none());
    assert!(!tuesday.still, "the days with events are a step away");

    // the shorts step to the next day with an event; BACK returns to the week on it
    short(&mut world, Button::B);
    assert_eq!(day_view(&world).day, Some(day(2025, 10, 8)));
    long(&mut world, Button::A);
    assert_eq!(week_view(&world).cursor_date(), day(2025, 10, 8));
}

#[test]
fn the_month_opens_a_date_and_an_event_opened_from_it_returns_step_by_step() {
    let mut world = device(dated());
    open_calendar(&mut world);
    chord_short(&mut world);
    chord_short(&mut world);
    for _ in 0..7 {
        short(&mut world, Button::B);
    }
    assert_eq!(month_view(&world).cursor_date(), day(2025, 10, 13));
    long(&mut world, Button::B);
    assert_eq!(day_view(&world).events[0].title, "Trip");

    long(&mut world, Button::B);
    assert!(matches!(world.app.screen(), Screen::Event(_)));
    long(&mut world, Button::A);
    assert_eq!(
        day_view(&world).day,
        Some(day(2025, 10, 13)),
        "the day, opened from the month"
    );
    long(&mut world, Button::A);
    assert_eq!(month_view(&world).cursor_date(), day(2025, 10, 13));
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Menu);
}

/// BACK from a view the chord reached leaves the Calendar in one press, however deep the views went.
#[test]
fn back_leaves_the_calendar_in_one_press_from_a_view_the_chord_reached() {
    for presses in 0..3 {
        let mut world = device(dated());
        open_calendar(&mut world);
        for _ in 0..presses {
            chord_short(&mut world);
        }
        long(&mut world, Button::A);
        assert_eq!(world.app.screen(), Screen::Menu, "after {presses} chords");
    }

    // a day opened from the week, then the chord: the day is no longer a way back to the week
    let mut world = device(dated());
    open_calendar(&mut world);
    chord_short(&mut world);
    long(&mut world, Button::B);
    chord_short(&mut world);
    assert!(matches!(view_of(&world), ViewModel::CalendarWeek(_)));
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Menu);

    // from Home's shortcut the Calendar was opened over Home: BACK returns there
    let mut home = device(dated());
    short(&mut home, Button::B);
    home.run_for(ms(1_000));
    assert_eq!(home.app.screen(), Screen::Calendar);
    chord_short(&mut home);
    chord_short(&mut home);
    long(&mut home, Button::A);
    assert_eq!(home.app.screen(), Screen::Home);
}

#[test]
fn the_calendar_opens_on_the_day_view_again_after_it_was_left() {
    let mut world = device(dated());
    open_calendar(&mut world);
    chord_short(&mut world);
    short(&mut world, Button::B);
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Menu);
    long(&mut world, Button::B);
    world.run_for(ms(500));
    let view = day_view(&world);
    assert_eq!((view.day, view.is_today), (Some(day(2025, 10, 6)), true));
}

#[test]
fn from_the_undated_list_the_chord_shows_the_current_week_and_back_leaves() {
    let mut ops = dated();
    let Op::EventSet { mut event } = event_op(7, "Maybe the dentist", "2025-10-06", "09:00", 30)
    else {
        unreachable!("event_op makes an event")
    };
    event.start_date = None;
    event.start_time = None;
    event.zone = None;
    ops.push(Op::EventSet { event });
    let mut world = device(ops);
    open_calendar(&mut world);
    for _ in 0..3 {
        short(&mut world, Button::B);
    }
    assert!(matches!(view_of(&world), ViewModel::Undated(_)));
    assert_chord_agrees(&mut world);
    assert_eq!(week_view(&world).cursor_date(), day(2025, 10, 6));
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Menu);
}

// --- without a clock ---------------------------------------------------------------------------------

/// No clock: the chord shows the week and the month of the first dated event, then the day of the
/// date the cursor was on, and no date is marked as today.
#[test]
fn without_a_clock_the_chord_shows_the_first_dated_events_week_and_marks_no_today() {
    let mut world = no_clock_device(dated());
    open_calendar(&mut world);
    assert_eq!(day_view(&world).day, None);
    assert_eq!(labels(&world).chord, Some(Label::Week));

    chord_short(&mut world);
    let week = week_view(&world);
    assert_eq!(
        (week.monday(), week.cursor_date(), week.today),
        (day(2025, 10, 6), day(2025, 10, 6), None)
    );
    short(&mut world, Button::B);
    short(&mut world, Button::B);
    assert_eq!(week_view(&world).cursor_date(), day(2025, 10, 8));

    chord_short(&mut world);
    let month = month_view(&world);
    assert_eq!(
        month.cursor_date(),
        day(2025, 10, 8),
        "the date the cursor was on"
    );
    assert_eq!(month.today, None);

    chord_short(&mut world);
    let shown = day_view(&world);
    assert_eq!(
        (shown.day, shown.is_today, shown.now_min),
        (Some(day(2025, 10, 8)), false, None)
    );
    assert_eq!(shown.events[0].title, "Dentist");
    assert_eq!(labels(&world).chord, Some(Label::Week));
    chord_short(&mut world);
    assert_eq!(
        week_view(&world).cursor_date(),
        day(2025, 10, 8),
        "the stepped day's week"
    );
}

/// Nothing dated and no clock: the chord has no word and does nothing, and it is not HOME.
#[test]
fn without_a_clock_and_without_a_dated_event_the_chord_has_no_word_and_does_nothing() {
    let mut empty = no_clock_device(vec![]);
    open_calendar(&mut empty);
    assert_eq!(labels(&empty).chord, None);
    assert_chord_agrees(&mut empty);
    assert_eq!(empty.app.screen(), Screen::Calendar);

    let mut undated_only = {
        let Op::EventSet { mut event } = event_op(7, "Maybe", "2025-10-06", "09:00", 30) else {
            unreachable!("event_op makes an event")
        };
        event.start_date = None;
        event.start_time = None;
        event.zone = None;
        no_clock_device(vec![Op::EventSet { event }])
    };
    open_calendar(&mut undated_only);
    assert_eq!(labels(&undated_only).chord, None);
    assert_chord_agrees(&mut undated_only);
    short(&mut undated_only, Button::B);
    assert!(matches!(view_of(&undated_only), ViewModel::Undated(_)));
    assert_eq!(
        labels(&undated_only).chord,
        None,
        "the list has no date to show either"
    );
    assert_chord_agrees(&mut undated_only);
}

/// With a clock the chord works on an empty agenda too: today's week and month, no events.
#[test]
fn with_a_clock_an_empty_agenda_still_has_a_week_and_a_month() {
    let mut world = device(vec![]);
    open_calendar(&mut world);
    assert_eq!(
        labels(&world).chord,
        Some(Label::Week),
        "{:?}",
        labels(&world)
    );
    chord_short(&mut world);
    let week = week_view(&world);
    assert!(week
        .days
        .iter()
        .all(|d| d.count == 0 && d.blocks.is_empty()));
    assert_walk_labels(&world);
    chord_short(&mut world);
    assert!(month_view(&world).cells.iter().all(|c| c.count == 0));
    long(&mut world, Button::B);
    let opened = day_view(&world);
    assert_eq!(opened.day, Some(day(2025, 10, 6)));
    assert!(opened.events.is_empty());
}

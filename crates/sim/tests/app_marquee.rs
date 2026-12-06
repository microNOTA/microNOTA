// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The sideways scroll of the cursor's cut row end to end in virtual time: the real `App` with the
//! sim's stand-in for the UI's measure (`nota_sim::ruler`: 6 px a character against 120 px). The
//! tests read the frames the device draws with their times: the step count and timing of a pass,
//! the reset on a cursor move, a toast and the rail's collapse, no step on an uncut row, no
//! deadline after the passes, and the sleep at the same time with and without a scroll.

mod common;

use common::org::{project_op, seed, task_op, MONDAY};
use common::{boot, long, recording_bytes, short, tasks_to_all};
use nota_core::app::Screen;
use nota_core::marquee::{Cut, Plan};
use nota_core::nav::{Rail, RailMode};
use nota_core::params::{
    P_MARQUEE_DELAY, P_MARQUEE_HOLD, P_MARQUEE_PASSES, P_MARQUEE_STEPS, P_MARQUEE_TICK,
    P_SLEEP_LIST, P_TOAST,
};
use nota_core::time::UnixSecs;
use nota_core::view::{MenuEntry, ViewModel};
use nota_core::{Button, Millis};
use nota_sim::ruler::{cursor_title, AREA, PITCH};
use nota_sim::{card_with, ms, World};
use nota_storage::MemVfs;

/// 38 characters: 228 px against 120, a pass of eight steps of 15 px (a title is cut at
/// `K_NAME_MAX` 40 characters, so eight is the most a pass has here).
const LONG: &str = "Take the old television set to the tip";
/// 12 characters: fits.
const SHORT: &str = "Water plants";
/// 26 characters: 156 px, a pass of three steps of 15 px.
const MIDDLE: &str = "Return the library's books";

fn plan_of(title: &str) -> Plan {
    let text = title.chars().count() as i32 * PITCH;
    Plan::of(Cut { area: AREA, text }).expect("the title is cut")
}

fn card(ops: impl IntoIterator<Item = nota_core::agenda::journal::Op>) -> MemVfs {
    let mut card = card_with(&[(1, recording_bytes(30))]);
    seed(&mut card, ops);
    card
}

/// Tasks due today (the first row) and later, on a device whose rail is `rail`; not yet opened.
fn device(rail: RailMode, titles: [&str; 2]) -> World {
    let ops = [
        task_op(1, titles[0], Some(("2025-10-06", None))),
        task_op(2, titles[1], Some(("2025-10-20", None))),
        project_op(2, LONG),
    ];
    let mut info = boot(true, true);
    info.ui_settings.rail = rail;
    let mut world = World::new(info, Some(card(ops)));
    world.utc_at_boot = Some(UnixSecs::new(MONDAY));
    world.store_latency = ms(100);
    world.start();
    world.run_for(ms(1_500));
    world
}

fn open_from_menu(world: &mut World, entry: MenuEntry) {
    long(world, Button::B);
    for _ in 0..8 {
        let ViewModel::Menu(menu) = world.app.view() else {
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

fn tasks(rail: RailMode, titles: [&str; 2]) -> World {
    let mut world = device(rail, titles);
    open_from_menu(&mut world, MenuEntry::Tasks);
    assert_eq!(world.app.screen(), Screen::Tasks);
    tasks_to_all(&mut world);
    world
}

/// The frame without the toast over it and without the scroll: (view, offset).
fn plain(view: ViewModel) -> (ViewModel, i32) {
    match view {
        ViewModel::Toast { under, .. } => plain(*under),
        ViewModel::Scrolled { under, offset } => (*under, offset),
        other => (other, 0),
    }
}

fn row_of(world: &World) -> String {
    cursor_title(&plain(world.app.view()).0)
        .expect("a cursor row")
        .to_owned()
}

/// The frames drawn since the `from`th, as (time, offset).
fn drawn_since(world: &World, from: usize) -> Vec<(Millis, i32)> {
    world.frames.entries_snapshot()[from..]
        .iter()
        .map(|logged| (logged.at, plain(logged.item.clone()).1))
        .collect()
}

/// A short press of `button`; returns when the cursor arrived (the time of the frame it drew) and
/// how many frames there were before it.
fn step_cursor(world: &mut World, button: Button) -> (Millis, usize) {
    let before = world.frames.len();
    short(world, button);
    let drawn = world.frames.entries_snapshot();
    (drawn[before].at, before)
}

/// The passes of `plan` from `arrival` as (time, offset): the frame that moved the cursor, then
/// the steps, the hold and the jump back, once per pass.
fn expected(arrival: Millis, plan: Plan) -> Vec<(Millis, i32)> {
    let mut frames = vec![(arrival, 0)];
    let mut base = arrival;
    for _ in 0..P_MARQUEE_PASSES {
        let mut at = base.saturating_add(P_MARQUEE_DELAY);
        for k in 1..=plan.steps() {
            frames.push((at, plan.offset(k)));
            let wait = if k == plan.steps() {
                P_MARQUEE_HOLD
            } else {
                P_MARQUEE_TICK
            };
            at = at.saturating_add(wait);
        }
        frames.push((at, 0));
        base = at;
    }
    frames
}

/// Moves the cursor off the first row and back, so that it arrives on it with a known time.
fn arrive_on_the_first_row(world: &mut World) -> (Millis, usize) {
    short(world, Button::B);
    step_cursor(world, Button::A)
}

#[test]
fn the_cut_row_scrolls_in_the_steps_and_times_of_the_parameters_then_nothing_is_left() {
    let mut world = tasks(RailMode::Slim, [LONG, SHORT]);
    let (arrival, before) = arrive_on_the_first_row(&mut world);
    assert_eq!(row_of(&world), LONG);
    let plan = plan_of(LONG);
    assert_eq!(plan.steps(), 8);

    world.run_until(
        arrival
            .saturating_add(P_SLEEP_LIST)
            .saturating_since(ms(100)),
    );
    let frames = drawn_since(&world, before);
    let expected = expected(arrival, plan);
    assert_eq!(frames, expected, "the steps, the holds and the jumps back");
    let partials = frames.len() - 1;
    let bound = usize::from(P_MARQUEE_PASSES) * (usize::from(P_MARQUEE_STEPS) + 1);
    assert_eq!(
        partials,
        usize::from(P_MARQUEE_PASSES) * 9,
        "two passes of 8 + 1"
    );
    assert!(partials <= bound, "within the bound of {bound}");

    assert_eq!(
        world.app.next_deadline(),
        Some(arrival.saturating_add(P_SLEEP_LIST)),
        "after the last pass only the idle sleep is left"
    );
}

#[test]
fn a_shorter_pass_has_fewer_steps() {
    let mut world = tasks(RailMode::Slim, [MIDDLE, SHORT]);
    let (arrival, before) = arrive_on_the_first_row(&mut world);
    let plan = plan_of(MIDDLE);
    assert_eq!(plan.steps(), 3);
    world.run_for(ms(15_000));
    let frames = drawn_since(&world, before);
    assert_eq!(frames, expected(arrival, plan));
    assert_eq!(frames.len(), 1 + 2 * (3 + 1));
}

#[test]
fn a_cursor_move_resets_the_scroll_and_the_next_cut_row_starts_its_own_delay() {
    let mut world = tasks(RailMode::Slim, [LONG, SHORT]);
    let (arrival, before) = arrive_on_the_first_row(&mut world);
    world.run_until(
        arrival
            .saturating_add(P_MARQUEE_DELAY)
            .saturating_add(P_MARQUEE_TICK)
            .saturating_add(ms(100)),
    );
    let moved = drawn_since(&world, before);
    assert_eq!(moved.last().map(|f| f.1), Some(plan_of(LONG).offset(2)));

    let (_, before) = step_cursor(&mut world, Button::B);
    assert_eq!(row_of(&world), SHORT);
    assert_eq!(drawn_since(&world, before)[0].1, 0, "back at the start");
    let frames = world.frames.len();
    world.run_for(ms(15_000));
    assert_eq!(world.frames.len(), frames, "the uncut row never scrolls");

    let (arrival, before) = step_cursor(&mut world, Button::A);
    assert_eq!(row_of(&world), LONG);
    world.run_until(arrival.saturating_add(P_MARQUEE_DELAY));
    assert_eq!(
        drawn_since(&world, before),
        [
            (arrival, 0),
            (
                arrival.saturating_add(P_MARQUEE_DELAY),
                plan_of(LONG).offset(1)
            )
        ],
        "the first step comes a full delay after the cursor arrived"
    );
}

#[test]
fn an_uncut_row_draws_nothing_by_itself() {
    let mut world = tasks(RailMode::Slim, [SHORT, "Pay the rent"]);
    let frames = world.frames.len();
    let deadline = world.app.next_deadline().expect("the idle sleep");
    assert!(
        deadline.saturating_since(world.now()) > P_MARQUEE_DELAY,
        "no scroll deadline"
    );
    world.run_for(ms(15_000));
    assert_eq!(world.frames.len(), frames);
}

#[test]
fn a_toast_resets_the_scroll_and_the_row_starts_again_when_it_goes() {
    let mut world = tasks(RailMode::Slim, [LONG, SHORT]);
    let (arrival, before) = arrive_on_the_first_row(&mut world);
    world.run_until(
        arrival
            .saturating_add(P_MARQUEE_DELAY)
            .saturating_add(ms(100)),
    );
    assert!(drawn_since(&world, before).last().is_some_and(|f| f.1 > 0));

    let before = world.frames.len();
    long(&mut world, Button::B);
    let drawn = world.frames.entries_snapshot();
    assert!(
        matches!(&drawn[before].item, ViewModel::Toast { under, .. } if matches!(**under, ViewModel::TaskList(_))),
        "the toast is over the bare list: the scroll is back at the start"
    );
    world.run_for(P_TOAST.saturating_add(ms(500)));
    let drawn = world.frames.entries_snapshot();
    let gone = drawn
        .iter()
        .skip(before)
        .find(|f| matches!(f.item, ViewModel::TaskList(_)))
        .expect("the list without the toast")
        .at;
    world.run_for(ms(3_000));
    assert!(
        world
            .frames
            .items()
            .iter()
            .skip(before)
            .all(|frame| match frame {
                ViewModel::Toast { under, .. } => matches!(**under, ViewModel::TaskList(_)),
                _ => true,
            }),
        "no step is drawn under the toast"
    );
    let scrolled = world
        .frames
        .entries_snapshot()
        .into_iter()
        .skip(before)
        .find(|f| matches!(f.item, ViewModel::Scrolled { .. }))
        .expect("it scrolls again")
        .at;
    assert_eq!(scrolled, gone.saturating_add(P_MARQUEE_DELAY));
}

#[test]
fn with_the_rail_still_to_collapse_the_scroll_waits_for_it() {
    let mut world = device(RailMode::Auto, [LONG, SHORT]);
    let from = world.frames.len();
    open_from_menu(&mut world, MenuEntry::Tasks);
    world.run_for(ms(10_000));
    let frames = world.frames.entries_snapshot();
    let collapsed = frames
        .iter()
        .skip(from)
        .find(|f| matches!(&plain(f.item.clone()).0, ViewModel::TaskList(v) if v.chrome.rail == Rail::Slim))
        .expect("the rail collapses")
        .at;
    let first = frames
        .iter()
        .skip(from)
        .find(|f| matches!(f.item, ViewModel::Scrolled { .. }))
        .expect("it scrolls")
        .at;
    assert_eq!(
        first,
        collapsed.saturating_add(P_MARQUEE_DELAY),
        "no step before the collapse, a full delay after it"
    );
}

#[test]
fn the_device_sleeps_at_the_same_time_with_and_without_a_scroll() {
    let run = |scrolling: bool| {
        let mut world = tasks(RailMode::Slim, [LONG, SHORT]);
        if !scrolling {
            world.app.set_ruler(|_| None);
        }
        let (arrival, before) = arrive_on_the_first_row(&mut world);
        world.run_for(P_SLEEP_LIST.saturating_add(ms(5_000)));
        assert_eq!(world.sleeps.len(), 1, "one sleep");
        let scrolled = drawn_since(&world, before)
            .iter()
            .filter(|f| f.1 > 0)
            .count();
        (world.sleeps[0].0.saturating_since(arrival), scrolled)
    };
    let (with, steps) = run(true);
    let (without, none) = run(false);
    assert_eq!(with, without, "the steps do not touch the idle timer");
    assert_eq!(with, P_SLEEP_LIST);
    assert!(steps > 0 && none == 0, "the first run scrolled");
}

#[test]
fn a_sleep_in_the_middle_of_a_pass_leaves_no_deadline_behind() {
    let mut world = tasks(RailMode::Slim, [LONG, SHORT]);
    let (arrival, _) = arrive_on_the_first_row(&mut world);
    world.run_until(arrival.saturating_add(ms(500)));
    // a press the scroll does not see as new: the idle clock starts again, the scroll with it
    short(&mut world, Button::B);
    short(&mut world, Button::A);
    world.run_for(P_SLEEP_LIST.saturating_add(ms(5_000)));
    assert_eq!(world.app.screen(), Screen::Standby);
    assert_eq!(world.app.next_deadline(), None, "Standby holds no deadline");
}

#[test]
fn projects_scroll_too() {
    let mut world = device(RailMode::Slim, [SHORT, SHORT]);
    open_from_menu(&mut world, MenuEntry::Projects);
    assert_eq!(world.app.screen(), Screen::Projects);
    let before = world.frames.len();
    short(&mut world, Button::B);
    assert_eq!(row_of(&world), LONG);
    let arrival = world.frames.entries_snapshot()[before].at;
    world.run_until(arrival.saturating_add(ms(17_000)));
    assert_eq!(
        drawn_since(&world, before),
        expected(arrival, plan_of(LONG))
    );
}

#[test]
fn a_press_the_screen_ignores_still_sets_a_moved_scroll_back() {
    let ops = [task_op(1, LONG, Some(("2025-10-06", None)))];
    let mut info = boot(true, true);
    info.ui_settings.rail = RailMode::Slim;
    let mut world = World::new(info, Some(card(ops)));
    world.utc_at_boot = Some(UnixSecs::new(MONDAY));
    world.start();
    world.run_for(ms(1_500));
    open_from_menu(&mut world, MenuEntry::Tasks);
    tasks_to_all(&mut world);
    assert!(
        world.app.labels().b[0].is_none(),
        "one row: the short B has no label"
    );
    world.run_for(ms(1_500));
    let before = world.frames.len();
    world.press(Button::B, ms(120));
    world.run_for(ms(200));
    let frames = drawn_since(&world, before);
    assert_eq!(frames.len(), 1, "one partial, back at the start");
    assert_eq!(frames[0].1, 0);
    let at = frames[0].0;
    world.run_for(ms(5_000));
    let next = drawn_since(&world, before)[1];
    assert_eq!(
        next,
        (at.saturating_add(P_MARQUEE_DELAY), plan_of(LONG).offset(1))
    );
}

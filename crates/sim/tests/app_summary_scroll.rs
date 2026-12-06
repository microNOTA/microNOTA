// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The workbench summary's scroll end to end in virtual time: the real `App` with the sim's
//! stand-in for the UI's measure (`nota_sim::pager`: 20 characters a line, 5 rows under the pills,
//! 6 without). The tests read the frames the device draws with their times: the step times, the
//! rests, no step while a memo plays or the cursor is off the summary, a press cancelling the
//! pending step, every step a partial refresh, and the sleep at the same time with and without a
//! scroll.

mod common;

use common::org::{memo_op, org_device, seed, MONDAY};
use common::{bench_at, long, recording_bytes, short};
use nota_core::agenda::journal::Op;
use nota_core::app::Screen;
use nota_core::nav::Rail;
use nota_core::params::{P_RAIL_COLLAPSE, P_SLEEP_LIST, P_SUMMARY_PAUSE, P_SUMMARY_SCROLL};
use nota_core::refresh::Change;
use nota_core::view::{Bench, MenuEntry, PlayState, Stop, ViewModel};
use nota_core::{Button, Millis};
use nota_sim::pager::{BENCH_ROWS, BENCH_ROWS_NO_PILLS};
use nota_sim::{card_with, ms, World};
use nota_storage::MemVfs;

/// Three bullets of 41 to 60 characters: three lines each at 20 characters, nine in all.
const LONG: [&str; 3] = [
    "Demo build on the board by noon, Ana takes",
    "Dentist moved to next Thursday at 15:00 pm",
    "Book the early train to Hamburg on Monday",
];
const SHORT: [&str; 2] = ["Demo build by noon", "Ana takes the slides"];

fn summary_op(memo: u32, tasks: &[(u32, &str)], summary: &[&str]) -> Op {
    let Op::Commit { mut memo, outcome } = memo_op(memo, tasks, &[]) else {
        unreachable!("memo_op makes a commit")
    };
    memo.summary = summary.iter().map(|s| (*s).to_owned()).collect();
    Op::Commit { memo, outcome }
}

/// Memo 2 made a task (so it has a pill) and memo 3 made nothing (no pills); both have `summary`.
fn device(summary: &[&str]) -> World {
    let mut card: MemVfs = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(
        &mut card,
        [
            summary_op(2, &[(5, "Call the dentist")], summary),
            summary_op(3, &[], summary),
        ],
    );
    org_device(card, MONDAY, true, false)
}

/// The detail of memo `n` (the list is newest first: 3, 2, 1), stopped, the cursor on `PLAY`.
fn open_memo(world: &mut World, n: u32) {
    long(world, Button::B);
    for _ in 0..8 {
        let ViewModel::Menu(menu) = world.app.view() else {
            panic!("the Menu is on show");
        };
        if menu.rows[menu.cursor].entry == MenuEntry::Memos {
            break;
        }
        short(world, Button::B);
    }
    long(world, Button::B);
    world.run_for(ms(1_000));
    for _ in 0..(3 - n) {
        short(world, Button::B);
    }
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
}

/// Past the rail's collapse (it redraws the lines wider, so the scroll waits for it): the summary
/// is on its first line and the rest begins with the collapse's frame.
fn settle(world: &mut World) {
    world.run_for(ms(P_RAIL_COLLAPSE.get() + 100));
    assert_eq!(world.app.rail(), Rail::Slim);
}

/// The workbench frames since the `from`th as (time, first summary line shown).
fn scrolls_since(world: &World, from: usize) -> Vec<(Millis, usize)> {
    world.frames.entries_snapshot()[from..]
        .iter()
        .filter_map(|logged| match &logged.item {
            ViewModel::Workbench(view) => Some((logged.at, view.scroll)),
            _ => None,
        })
        .collect()
}

fn play_of(world: &World) -> PlayState {
    match world.app.view() {
        ViewModel::Workbench(view) => view.play,
        other => panic!("not the workbench: {other:?}"),
    }
}

/// When the workbench was last drawn at its top: the arrival the first rest counts from.
fn at_top(world: &World) -> Millis {
    let frames = world.frames.entries_snapshot();
    let last = frames.last().expect("a frame");
    let ViewModel::Workbench(view) = &last.item else {
        panic!("the workbench is the last frame");
    };
    assert_eq!(view.scroll, 0);
    last.at
}

fn after(at: Millis, by: Millis) -> Millis {
    at.saturating_add(by)
}

/// The lines the sim's measure makes of `bullets` and the rows of the middle under the pills.
fn overflow(bullets: &[&str], rows: usize) -> usize {
    let lines: usize = bullets
        .iter()
        .map(|b| b.chars().count().div_ceil(20).max(1))
        .sum();
    lines - rows
}

/// One line per `P_SUMMARY_SCROLL`, `P_SUMMARY_PAUSE` on the first and on the last line, then the
/// top again; nine lines in five rows are four steps.
#[test]
fn the_summary_moves_up_a_line_at_a_time_with_a_rest_on_the_first_and_the_last_line() {
    let mut world = device(&LONG);
    open_memo(&mut world, 2);
    let last = overflow(&LONG, BENCH_ROWS);
    assert_eq!(last, 4);
    let opened = world.frames.len();
    settle(&mut world);
    assert!(
        scrolls_since(&world, opened).iter().all(|s| s.1 == 0),
        "nothing moves before the rail's collapse"
    );
    let arrival = at_top(&world);
    let from = world.frames.len();
    world.run_for(ms(P_SUMMARY_PAUSE.get() * 2 + P_SUMMARY_SCROLL.get() * 8));
    let steps = scrolls_since(&world, from);
    let mut expected = Vec::new();
    let mut at = after(arrival, P_SUMMARY_PAUSE);
    for first in 1..=last {
        expected.push((at, first));
        let rest = if first == last {
            P_SUMMARY_PAUSE
        } else {
            P_SUMMARY_SCROLL
        };
        at = after(at, rest);
    }
    expected.push((at, 0));
    at = after(at, P_SUMMARY_PAUSE);
    expected.push((at, 1));
    assert_eq!(steps[..expected.len()], expected[..]);
}

/// Every step is a partial refresh of the panel, asking for no full one, so the planner counts it
/// towards `P_FULL_REFRESH_EVERY`.
#[test]
fn every_step_is_one_frame_that_asks_for_no_full_refresh() {
    use nota_core::ports::RefreshMode;
    use nota_core::refresh::{plan, RefreshState, Tone};

    let mut world = device(&LONG);
    open_memo(&mut world, 2);
    settle(&mut world);
    let (frames, changes) = (world.frames.len(), world.changes.len());
    world.run_for(ms(12_000));
    let drawn = world.frames.len() - frames;
    assert_eq!(
        drawn, 6,
        "steps at 3, 4, 5, 6, 9 and 12 s from the settled top"
    );
    let asked = &world.changes.items()[changes..];
    assert_eq!(asked.len(), drawn);
    let mut shown = RefreshState::new();
    shown.shown(RefreshMode::Full, Tone::Light);
    for change in asked {
        assert_eq!(*change, Change::NONE);
        assert_eq!(plan(&shown, Tone::Light, *change, 80), RefreshMode::Partial);
    }
}

/// Without pills the middle starts higher and has a row more: nine lines in six rows are three
/// steps.
#[test]
fn a_memo_without_pills_has_a_row_more_and_one_step_less() {
    let mut world = device(&LONG);
    open_memo(&mut world, 3);
    settle(&mut world);
    assert_eq!(overflow(&LONG, BENCH_ROWS_NO_PILLS), 3);
    let from = world.frames.len();
    world.run_for(ms(P_SUMMARY_PAUSE.get() + P_SUMMARY_SCROLL.get() * 4));
    let lines: Vec<usize> = scrolls_since(&world, from).iter().map(|s| s.1).collect();
    assert_eq!(lines[..3], [1, 2, 3]);
    assert_eq!(world.app.bench_places().len(), 2, "PLAY and DELETE only");
}

/// A summary that fits has no step, no refresh and no timer of its own.
#[test]
fn a_summary_that_fits_does_not_scroll() {
    let mut world = device(&SHORT);
    open_memo(&mut world, 2);
    let from = world.frames.len();
    world.run_for(ms(12_000));
    assert!(
        scrolls_since(&world, from).iter().all(|s| s.1 == 0),
        "no line moves"
    );
    assert_eq!(
        world.frames.len() - from,
        1,
        "the rail's collapse is the one frame without a press"
    );
}

/// The scroll runs on `PLAY` and on `DELETE` and nowhere else: the pill shows its list.
#[test]
fn the_scroll_runs_on_play_and_delete_only() {
    let mut world = device(&LONG);
    open_memo(&mut world, 2);
    for (stop, runs) in [
        (Bench::Main(Stop::Pill(nota_core::view::Pill::Tasks)), false),
        (Bench::Main(Stop::Delete), true),
        (Bench::Main(Stop::Play), true),
    ] {
        common::walk_to(&mut world, stop);
        let from = world.frames.len();
        world.run_for(ms(6_000));
        let moved = scrolls_since(&world, from).iter().any(|s| s.1 > 0);
        assert_eq!(moved, runs, "{stop:?}");
    }
}

/// A press cancels the pending step and the rest starts again from the first line: after the cursor
/// has been away and back the summary is on its first line and the first step is a rest later.
#[test]
fn a_press_puts_the_summary_back_on_its_first_line_and_the_rest_starts_again() {
    let mut world = device(&LONG);
    open_memo(&mut world, 2);
    settle(&mut world);
    world.run_for(ms(P_SUMMARY_PAUSE.get() + P_SUMMARY_SCROLL.get() * 2));
    let ViewModel::Workbench(view) = world.app.view() else {
        panic!("the workbench");
    };
    assert!(view.scroll >= 2, "the summary has moved on");
    // the press that leaves `PLAY` draws the pill's list; back on `PLAY` the top is drawn
    short(&mut world, Button::B);
    assert_eq!(
        bench_at(&world),
        Bench::Main(Stop::Pill(nota_core::view::Pill::Tasks))
    );
    short(&mut world, Button::A);
    assert_eq!(bench_at(&world), Bench::Main(Stop::Play));
    let ViewModel::Workbench(view) = world.app.view() else {
        panic!("the workbench");
    };
    assert_eq!(view.scroll, 0);
    let arrival = at_top(&world);
    let from = world.frames.len();
    world.run_for(ms(P_SUMMARY_PAUSE.get() + 500));
    assert_eq!(
        scrolls_since(&world, from)[0],
        (after(arrival, P_SUMMARY_PAUSE), 1)
    );
}

/// A press while the summary is scrolled, with no change of the screen, draws the top at once: the
/// rail's `PAUSE`-less B short on a memo without pills wraps from `PLAY` to `DELETE`.
#[test]
fn a_press_that_changes_nothing_else_draws_the_summary_back_at_the_top() {
    let mut world = device(&LONG);
    open_memo(&mut world, 3);
    settle(&mut world);
    world.run_for(ms(P_SUMMARY_PAUSE.get() + P_SUMMARY_SCROLL.get() * 2));
    let from = world.frames.len();
    short(&mut world, Button::B);
    let drawn = scrolls_since(&world, from);
    assert_eq!(bench_at(&world), Bench::Main(Stop::Delete));
    assert_eq!(drawn.last().map(|d| d.1), Some(0));
}

/// While a memo plays the scroll does not run and the summary stays on its first line; when it
/// pauses the scroll starts again from the top.
#[test]
fn no_step_while_a_memo_plays_and_the_scroll_returns_when_it_pauses() {
    let mut world = device(&LONG);
    open_memo(&mut world, 2);
    long(&mut world, Button::B);
    assert_eq!(play_of(&world), PlayState::Playing);
    let from = world.frames.len();
    world.run_for(ms(15_000));
    assert!(
        scrolls_since(&world, from)
            .iter()
            .all(|&(_, first)| first == 0),
        "no line moves during the playback"
    );
    long(&mut world, Button::B);
    assert_eq!(play_of(&world), PlayState::Paused);
    let arrival = at_top(&world);
    let from = world.frames.len();
    world.run_for(ms(P_SUMMARY_PAUSE.get() + P_SUMMARY_SCROLL.get() + 500));
    let steps = scrolls_since(&world, from);
    assert_eq!(
        steps[..2],
        [
            (after(arrival, P_SUMMARY_PAUSE), 1),
            (after(after(arrival, P_SUMMARY_PAUSE), P_SUMMARY_SCROLL), 2)
        ]
    );
}

/// A step is not a press, so the device sleeps after the same idle time with a scroll running and
/// without one, and the scroll has stopped by then (the last frame is Standby); the steps before it
/// are bounded by that time.
#[test]
fn the_idle_timeout_to_deep_sleep_is_equal_with_and_without_the_scroll() {
    let sleep_after_the_last_press = |summary: &[&str]| {
        let mut world = device(summary);
        open_memo(&mut world, 2);
        let pressed = world.now();
        let from = world.frames.len();
        world.run_for(ms(P_SLEEP_LIST.get() + 20_000));
        assert_eq!(world.sleeps.len(), 1, "the device slept");
        assert!(
            matches!(world.frames.items().last(), Some(ViewModel::Standby(_))),
            "and Standby is the last frame: the scroll ended with the idle time"
        );
        let steps = scrolls_since(&world, from)
            .iter()
            .filter(|s| s.1 > 0)
            .count();
        (world.sleeps[0].0.saturating_since(pressed), steps)
    };
    let (with, steps) = sleep_after_the_last_press(&LONG);
    let (without, none) = sleep_after_the_last_press(&SHORT);
    assert_eq!(none, 0);
    assert!(steps > 0, "the scroll ran");
    assert_eq!(with, without, "a step does not touch the idle time");
    // the bound: at most one step a `P_SUMMARY_SCROLL` while the idle time runs
    assert!(steps as u64 <= P_SLEEP_LIST.get() / P_SUMMARY_SCROLL.get() + 1);
}

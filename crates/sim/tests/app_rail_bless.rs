// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used)] // helpers of a test file, outside `#[test]` functions

//! The slim rail on a screen without a B gesture: the real `App` on the in-memory card, walked
//! breadth first over the screens it reaches by the gestures, in a device with nothing in it (every
//! list is empty, so most of them have no B gesture) and in one with an agenda. The B-less screens
//! are found from the label table, not from a list: at every state `Labels::has_b` says whether the
//! rail has to be slim from the first frame, and the device then draws nothing by itself until the
//! sleep (no collapse timer), while a screen with a B gesture collapses its rail once.

mod common;

use std::collections::{BTreeSet, HashSet, VecDeque};

use common::org::{event_op, org_device, project_op, seed, task_op, MONDAY};
use common::{boot, chord_long, chord_short, long, short};
use nota_core::app::Screen;
use nota_core::nav::Rail;
use nota_core::params::P_RAIL_COLLAPSE;
use nota_core::view::ViewModel;
use nota_core::Button;
use nota_sim::{card_with, ms, World};

#[derive(Debug, Clone, Copy)]
enum G {
    AShort,
    ALong,
    BShort,
    BLong,
    ChordShort,
    ChordLong,
}

const GESTURES: [G; 6] = [
    G::AShort,
    G::ALong,
    G::BShort,
    G::BLong,
    G::ChordShort,
    G::ChordLong,
];

/// Search depth and size: the Menu's rows and the shortcuts reach every list in five gestures.
const MAX_PREFIX: usize = 6;
const MAX_STATES: usize = 500;

fn press(world: &mut World, gesture: G) {
    match gesture {
        G::AShort => short(world, Button::A),
        G::ALong => long(world, Button::A),
        G::BShort => short(world, Button::B),
        G::BLong => long(world, Button::B),
        G::ChordShort => chord_short(world),
        G::ChordLong => chord_long(world),
    }
}

fn empty_device() -> World {
    let mut world = World::new(boot(false, false), Some(card_with(&[])));
    world.start();
    world.run_for(ms(1_000));
    world
}

fn full_device() -> World {
    let mut card = card_with(&[(1, 960_000)]);
    seed(
        &mut card,
        [
            project_op(1, "House"),
            task_op(1, "Today", Some(("2025-10-06", None))),
            task_op(2, "Later", Some(("2025-10-20", None))),
            event_op(3, "Lunch", "2025-10-06", "12:00", 60),
        ],
    );
    org_device(card, MONDAY, false, false)
}

fn replay(make: fn() -> World, gestures: &[G]) -> World {
    let mut world = make();
    for g in gestures {
        press(&mut world, *g);
    }
    world
}

/// The screens the walk goes on from: the ones a list or a detail is reached through.
fn expands(screen: &Screen) -> bool {
    matches!(
        screen,
        Screen::Home
            | Screen::Menu
            | Screen::Memos
            | Screen::MemoDetail
            | Screen::Tasks
            | Screen::Calendar
            | Screen::Projects
            | Screen::Questions
            | Screen::Question(_)
            | Screen::Event(_)
            | Screen::ProjectTasks(_)
    )
}

/// What one walk saw: the screens that had no B gesture and the ones that had.
#[derive(Default)]
struct Seen {
    without_b: BTreeSet<String>,
    with_b: BTreeSet<String>,
}

fn name(screen: &Screen) -> String {
    let full = format!("{screen:?}");
    full.split(['(', ' ', '{'])
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// A screen that has a rail and whose labels decide it (not a dialog, which keeps the rail of the
/// screen under it, not the transitions and the clock sync).
fn judged(world: &World) -> bool {
    world.app.rail() != Rail::None
        && !matches!(
            world.app.screen(),
            Screen::Dialog { .. }
                | Screen::TimeSync
                | Screen::PlayStarting
                | Screen::Deleting
                | Screen::Boot
        )
}

fn toast_up(world: &World) -> bool {
    matches!(world.frames.items().pop(), Some(ViewModel::Toast { .. }))
}

/// The state on show obeys the rail's rule; the check runs a second state forward in virtual time.
fn check(make: fn() -> World, gestures: &[G], seen: &mut Seen) {
    let mut world = replay(make, gestures);
    if !judged(&world) {
        return;
    }
    let screen = world.app.screen();
    let rail = world.app.rail();
    let labels = world.app.labels();
    let tag = format!("{screen:?} after {gestures:?}");
    if labels.has_b() {
        seen.with_b.insert(name(&screen));
        return;
    }
    seen.without_b.insert(name(&screen));
    assert_eq!(rail, Rail::Slim, "{tag}: slim from the first frame");
    // the join's own result replaces the joining screen with the ready screen
    if toast_up(&world) || screen == Screen::Joining {
        return;
    }
    // the collapse would fall 3 s after the entry, about 2 s from now; the card poll is 5 s
    let wait = world
        .app
        .next_deadline()
        .map(|at| at.saturating_since(world.now()).get());
    assert!(
        wait.is_none_or(|wait| wait > P_RAIL_COLLAPSE.get() - 500),
        "{tag}: a timer falls due in {wait:?} ms"
    );
    let frames = world.frames.len();
    world.run_for(ms(P_RAIL_COLLAPSE.get() + 1_000));
    assert_eq!(world.app.rail(), Rail::Slim, "{tag}");
    assert_eq!(world.frames.len(), frames, "{tag}: no collapse draws");
}

fn walk(make: fn() -> World) -> Seen {
    let mut seen = Seen::default();
    let mut visited = HashSet::new();
    let mut queue = VecDeque::from([Vec::new()]);
    while let Some(prefix) = queue.pop_front() {
        if visited.len() > MAX_STATES {
            break;
        }
        check(make, &prefix, &mut seen);
        let world = replay(make, &prefix);
        let place = world.app.path().current().clone();
        let key = format!("{:?}|{:?}", world.app.screen(), place);
        if !visited.insert(key) || prefix.len() >= MAX_PREFIX || !expands(&world.app.screen()) {
            continue;
        }
        for g in GESTURES {
            let mut next = prefix.clone();
            next.push(g);
            queue.push_back(next);
        }
    }
    seen
}

#[test]
fn every_screen_without_a_b_gesture_is_slim_from_its_first_frame_and_draws_nothing_by_itself() {
    let seen = walk(empty_device);
    for wanted in ["Memos", "Tasks", "Calendar", "Questions", "ProjectTasks"] {
        assert!(
            seen.without_b.contains(wanted),
            "{wanted} has no B gesture on an empty device: {:?}",
            seen.without_b
        );
    }
}

#[test]
fn the_same_walk_over_an_agenda_finds_the_screens_with_a_b_gesture_and_the_rest_still_obey() {
    let seen = walk(full_device);
    assert!(
        seen.without_b.contains("Event"),
        "an event without a memo has nothing to open: {:?}",
        seen.without_b
    );
    for wanted in ["Tasks", "Calendar", "Projects"] {
        assert!(
            seen.with_b.contains(wanted),
            "{wanted} has B gestures with an agenda: {:?}",
            seen.with_b
        );
    }
}

#[test]
fn a_screen_with_a_b_gesture_still_collapses_once_after_its_first_frame() {
    let mut world = full_device();
    short(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Tasks);
    assert!(world.app.labels().has_b());
    assert_eq!(world.app.rail(), Rail::Expanded);
    let frames = world.frames.len();
    world.run_for(ms(P_RAIL_COLLAPSE.get() + 500));
    assert_eq!(world.app.rail(), Rail::Slim);
    assert_eq!(world.frames.len(), frames + 1, "the one collapse");
}

#[test]
fn a_list_that_fills_while_shown_stays_slim_like_a_collapsed_rail() {
    let mut world = World::new(boot(false, false), None);
    world.start();
    world.run_for(ms(1_000));
    long(&mut world, Button::B);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Memos);
    assert!(!world.app.labels().has_b(), "no card, nothing to open");
    assert_eq!(world.app.rail(), Rail::Slim);
    world.insert_card(card_with(&[(1, 960_000), (2, 960_000)]));
    world.run_for(ms(6_000));
    assert!(world.app.labels().has_b(), "the card is read");
    assert_eq!(
        world.app.rail(),
        Rail::Slim,
        "it does not go back and forth"
    );
}

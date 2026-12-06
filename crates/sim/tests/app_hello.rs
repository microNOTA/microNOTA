// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The hello screen for a new owner, end to end in virtual time: a new board draws it once and
//! sleeps with nothing else asked; the short chord from sleep (`World::wake_from_hello`) starts the
//! tutorial and then setup mode; a board that has organised memos never sees it. The wake gate's
//! own rule is tested in `nota_core::boot`.

mod common;

use common::*;
use nota_core::app::{BootInfo, Effect, Screen};
use nota_core::settings::Networks;
use nota_core::sleep::SleepReason;
use nota_core::view::ViewModel;
use nota_core::web::{HotspotReason, NetCmd};
use nota_core::Button;
use nota_sim::{card_with, ms, Script, World};
use nota_storage::Persistence;

fn new_board() -> BootInfo {
    let mut info = boot(false, true);
    info.networks = Networks::new();
    info.ui_settings.tutorial_seen = false;
    info
}

fn started(info: BootInfo) -> World {
    let mut world = World::new(info, Some(card_with(&[(1, recording_bytes(30))])));
    world.start();
    world.run_for(ms(1_000));
    world
}

#[test]
fn a_new_board_draws_the_hello_screen_once_and_sleeps_with_nothing_else_asked() {
    let mut world = started(new_board());
    assert_eq!(world.app.screen(), Screen::Hello);
    assert_eq!(world.frames.items(), [ViewModel::Hello]);
    assert_eq!(world.sleeps.len(), 1);
    assert_eq!(world.sleeps[0].1, SleepReason::Hello);
    assert!(
        world
            .asked()
            .iter()
            .all(|e| !matches!(e, Effect::Store(_) | Effect::Net(_) | Effect::Audio(_))),
        "no card, no radio, no setup mode: {:?}",
        world.asked()
    );
    // asleep: nothing is drawn or woken for an hour
    world.run_for(ms(3_600_000));
    assert_eq!(world.frames.len(), 1);
    assert_eq!(world.app.next_deadline(), None);
}

#[test]
fn a_board_that_has_organised_memos_never_sees_it() {
    // the controls of the rule: the flag set, or a network saved, or either
    for (set_up, seen) in [(true, true), (true, false), (false, true)] {
        let mut info = boot(set_up, true);
        info.ui_settings.tutorial_seen = seen;
        let world = started(info);
        assert_ne!(world.app.screen(), Screen::Hello, "{set_up} {seen}");
        assert!(world.sleeps.is_empty());
    }
}

#[test]
fn the_chord_from_sleep_starts_the_tutorial_and_then_setup_mode_without_recording() {
    let asleep = started(new_board());
    let mut world = asleep.wake_from_hello(Persistence::Written);
    world.start();
    world.run_for(ms(1_000));
    assert_eq!(world.app.screen(), Screen::Tutorial);
    assert!(
        world.asked().iter().any(|e| matches!(
            e,
            Effect::Net(NetCmd::StartHotspot {
                reason: HotspotReason::Setup
            })
        )),
        "setup mode starts under the tutorial: {:?}",
        world.asked()
    );
    // the buttons that woke the board are let go: nothing changes
    world.play(&Script::new().up(Button::A).up(Button::B));
    world.run_for(ms(500));
    assert_eq!(world.app.screen(), Screen::Tutorial);
    long(&mut world, Button::A);
    assert!(
        matches!(world.app.screen(), Screen::Setup { .. }),
        "{:?}",
        world.app.screen()
    );
    assert!(
        world
            .asked()
            .iter()
            .all(|e| !matches!(e, Effect::Store(nota_core::app::StoreCmd::BeginCapture))),
        "no recording started"
    );
}

#[test]
fn presses_while_the_screen_is_up_start_nothing_but_the_chord() {
    let mut world = started(new_board());
    for button in [Button::A, Button::B] {
        short(&mut world, button);
        long(&mut world, button);
    }
    chord_long(&mut world);
    assert_eq!(world.app.screen(), Screen::Hello);
    assert!(world
        .asked()
        .iter()
        .all(|e| !matches!(e, Effect::Store(_) | Effect::Net(_) | Effect::Audio(_))));
    chord_short(&mut world);
    assert_eq!(world.app.screen(), Screen::Tutorial);
    assert!(world.sleeps_cancelled > 0 || world.asked().contains(&Effect::CancelSleep));
}

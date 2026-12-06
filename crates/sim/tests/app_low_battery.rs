// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used)]

//! The low-battery warning end to end in virtual time: the level falls through 20 % and 10 % with
//! `BAT SAVER ON`, the saver mark shows from 20 %, one warning tone plays at 10 % and Home shows
//! the low level.

mod common;

use common::{last_frame, record, tx_world};
use nota_core::app::Screen;
use nota_core::view::{HomeView, ViewModel};
use nota_core::{Button, ToneKind};
use nota_sim::{card_with, ms, World};

/// The pin readings (the board's divider halves the cell): 3 830 mV is 62 %, shown 60; 3 690 mV
/// is 22 %, shown 20; 3 636 mV is 12 %, shown 10; 3 450 mV is 0 %, shown 0; 3 730 mV is 38 %,
/// shown 40.
const HIGH_PIN: u16 = 1_915;
const SAVER_PIN: u16 = 1_845;
const LOW_PIN: u16 = 1_818;
const EMPTY_PIN: u16 = 1_725;
const BACK_PIN: u16 = 1_865;

fn world() -> World {
    let card = card_with(&[(1, common::recording_bytes(5))]);
    let mut world = tx_world(card, false);
    world.battery.set_pin_mv(HIGH_PIN);
    world.run_for(ms(3_000));
    world
}

fn home(world: &World) -> HomeView {
    match last_frame(world) {
        ViewModel::Home(view) => view,
        other => panic!("expected Home, got {other:?}"),
    }
}

/// Off Home and back after a quiet moment: the draws measure at rest and the step follows.
fn nudge(world: &mut World) {
    world.run_for(ms(3_000));
    common::short(world, Button::B);
    common::long(world, Button::A);
    assert_eq!(world.app.screen(), Screen::Home);
    world.run_for(ms(3_000));
}

fn warnings(world: &World) -> usize {
    world
        .tones
        .iter()
        .filter(|(_, kind)| *kind == ToneKind::LowBattery)
        .count()
}

#[test]
fn one_warning_tone_plays_when_the_level_reaches_10_percent() {
    let mut world = world();
    nudge(&mut world);
    assert_eq!(home(&world).battery.shown_percent(), Some(60));
    assert_eq!(warnings(&world), 0, "60 %");

    world.battery.set_pin_mv(SAVER_PIN);
    nudge(&mut world);
    assert!(home(&world).saver, "the saver mark shows from 20 %");
    assert_eq!(warnings(&world), 0, "20 % is above P_BAT_WARN");

    world.battery.set_pin_mv(LOW_PIN);
    let tones_before = world.tones.len();
    nudge(&mut world);
    assert_eq!(home(&world).battery.shown_percent(), Some(10));
    assert_eq!(warnings(&world), 1, "the fall to 10 % warns once");
    assert_eq!(world.tones.len(), tones_before + 1);

    nudge(&mut world);
    nudge(&mut world);
    world.battery.set_pin_mv(EMPTY_PIN);
    nudge(&mut world);
    assert_eq!(home(&world).battery.shown_percent(), Some(0));
    assert_eq!(warnings(&world), 1, "no second tone at the same crossing");
}

#[test]
fn a_new_crossing_after_a_rise_warns_again() {
    let mut world = world();
    world.battery.set_pin_mv(LOW_PIN);
    nudge(&mut world);
    assert_eq!(warnings(&world), 1);
    world.battery.set_pin_mv(BACK_PIN);
    for _ in 0..3 {
        nudge(&mut world);
    }
    assert_eq!(home(&world).battery.shown_percent(), Some(40));
    world.battery.set_pin_mv(LOW_PIN);
    nudge(&mut world);
    assert_eq!(warnings(&world), 2);
}

#[test]
fn a_recording_is_not_interrupted_and_the_tone_follows_it() {
    let mut world = world();
    nudge(&mut world);
    world.battery.set_pin_mv(LOW_PIN);
    record(&mut world, 10);
    assert_eq!(
        warnings(&world),
        0,
        "nothing during or at the end of a capture"
    );
    let saved = world
        .tones
        .iter()
        .filter(|(_, kind)| *kind == ToneKind::Saved)
        .count();
    assert_eq!(saved, 1, "the recording's own tone played");
    // the recording's sync session (no network in range) ends before the radio is quiet again
    world.run_for(ms(120_000));
    nudge(&mut world);
    assert_eq!(warnings(&world), 1, "the next measurement at rest warns");
}

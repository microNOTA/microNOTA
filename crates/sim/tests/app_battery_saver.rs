// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used)]

//! Battery saver end to end in virtual time: the level falls through 20 %, Home shows the saver, a
//! recording stays queued and says why, web mode still sends, `BAT SAVER OFF` sends and reminders
//! are untouched.

mod common;

use common::{
    combo, glyph, last_frame, open_new_memo, recording_bytes, start_recording, starts, state_of,
    stop_recording, tx_world,
};
use nota_core::app::{Effect, Screen};
use nota_core::transcribe::session::{GlyphState, SkipReason};
use nota_core::transcribe::state::MemoState;
use nota_core::view::{HomeView, Preview, ViewModel};
use nota_core::web::WebState;
use nota_core::Button;
use nota_sim::{card_with, ms, World};

/// The pin readings (the board's divider halves the cell): 3 850 mV is 62 %, shown 60; 3 680 mV
/// is 22 %, shown 20, the saver's level; 3 600 mV is 12 %.
const HIGH_PIN: u16 = 1_925;
const SAVER_PIN: u16 = 1_840;

fn world() -> World {
    let card = card_with(&[(1, recording_bytes(5)), (2, recording_bytes(5))]);
    let mut world = tx_world(card, true);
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

fn sent(world: &World) -> usize {
    world
        .asked()
        .iter()
        .filter(|e| matches!(e, Effect::Tx(_)))
        .count()
}

#[test]
fn above_the_saver_level_a_recording_is_sent() {
    let mut world = world();
    nudge(&mut world);
    assert!(!home(&world).saver);
    start_recording(&mut world);
    world.run_for(ms(10_000));
    stop_recording(&mut world);
    assert_eq!(glyph(&world), GlyphState::Working, "the session runs");
    world.run_for(ms(60_000));
    assert_eq!(state_of(&world, 3), MemoState::Done);
}

#[test]
fn the_saver_shows_from_20_percent_a_recording_stays_queued_and_web_mode_still_sends() {
    let mut world = world();
    nudge(&mut world);
    assert!(!home(&world).saver, "60 %: no saver");

    world.battery.set_pin_mv(SAVER_PIN);
    nudge(&mut world);
    assert!(home(&world).saver, "20 %: the saver mark");

    start_recording(&mut world);
    world.run_for(ms(10_000));
    let before = starts(&world);
    stop_recording(&mut world);
    world.run_for(ms(10_000));
    assert_eq!(starts(&world), before, "no radio by itself");
    assert_eq!(sent(&world), 0, "nothing was sent");
    assert_eq!(
        state_of(&world, 3),
        MemoState::Queued,
        "the recording waits"
    );
    assert_eq!(world.app.tx().last_skip(), Some(SkipReason::BatterySaver));
    assert_eq!(glyph(&world), GlyphState::Waiting);

    open_new_memo(&mut world);
    let shown = world
        .frames
        .items()
        .into_iter()
        .rev()
        .find_map(|frame| match frame {
            ViewModel::MemoDetail(view) => Some(view.preview),
            _ => None,
        })
        .expect("the detail was drawn");
    assert_eq!(shown, Preview::BatterySaver, "Waiting: battery saver");

    combo(&mut world);
    world.run_for(ms(60_000));
    assert_eq!(world.app.web().state(), WebState::Home);
    assert_eq!(state_of(&world, 3), MemoState::Done, "web mode still sends");
}

#[test]
fn bat_saver_off_sends_at_the_saver_level() {
    let mut world = world();
    world.battery.set_pin_mv(SAVER_PIN);
    nudge(&mut world);
    assert!(home(&world).saver);
    // BAT SAVER OFF from Settings
    common::open_settings(&mut world);
    world.run_for(ms(4_000));
    for _ in 0..10 {
        common::short(&mut world, Button::B);
    }
    common::long(&mut world, Button::B);
    assert!(!world.app.ui_settings().battery_saver);
    common::chord_short(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    nudge(&mut world);
    assert!(!home(&world).saver, "BAT SAVER OFF at 20 %");

    start_recording(&mut world);
    world.run_for(ms(10_000));
    stop_recording(&mut world);
    assert_eq!(glyph(&world), GlyphState::Working);
    world.run_for(ms(60_000));
    assert_eq!(state_of(&world, 3), MemoState::Done);
}

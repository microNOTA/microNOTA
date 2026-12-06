// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used)]

//! After a recording there is no Processing screen: Home, with the glyph carrying what follows, in
//! both builds.

mod common;

use common::{
    boot, glyph, last_frame, open_new_memo, recording_bytes, start_recording, state_of,
    stop_recording, tx_world,
};
use nota_core::app::{Effect, Screen};
use nota_core::transcribe::session::GlyphState;
use nota_core::transcribe::state::{MemoState, Reason};
use nota_core::view::{Preview, ViewModel};
use nota_core::web::NetCmd;
use nota_sim::{card_with, ms, Reply, World};

fn world(transcribe_on: bool) -> World {
    let card = card_with(&[(1, recording_bytes(5)), (2, recording_bytes(5))]);
    let mut world = if transcribe_on {
        tx_world(card, true)
    } else {
        let mut world = World::new(boot(true, true), Some(card));
        world.start();
        world
    };
    world.run_for(ms(1_000));
    world
}

fn id_of(n: u32) -> nota_core::RecordingId {
    nota_core::RecordingId::new(n).expect("an id")
}

#[test]
fn a_kept_recording_returns_to_home_and_the_glyph_carries_the_transcription() {
    let mut world = world(true);
    start_recording(&mut world);
    world.run_for(ms(20_000));
    stop_recording(&mut world);
    assert_eq!(world.app.screen(), Screen::Home, "both builds");
    assert!(matches!(last_frame(&world), ViewModel::Home(_)));
    assert_eq!(world.selected(), Some(3), "the new memo is selected");
    assert_eq!(glyph(&world), GlyphState::Working, "the session runs");

    world.run_for(ms(60_000));
    assert_eq!(state_of(&world, 3), MemoState::Done);
    assert_eq!(glyph(&world), GlyphState::Absent);
}

#[test]
fn the_session_starts_after_homes_first_frame() {
    let mut world = world(true);
    start_recording(&mut world);
    world.run_for(ms(5_000));
    let before = world.asked().len();
    stop_recording(&mut world);
    let asked = &world.asked()[before..];
    let stop = asked
        .iter()
        .position(|e| matches!(e, Effect::Audio(_)))
        .expect("the capture ended");
    let join = asked
        .iter()
        .position(|e| matches!(e, Effect::Net(NetCmd::StartSync { .. })))
        .expect("the session joins");
    let frame = asked[stop..]
        .iter()
        .position(|e| *e == Effect::Render)
        .map(|at| at + stop)
        .expect("Home is drawn");
    assert!(frame < join, "the picture goes first");
}

#[test]
fn with_transcribe_off_a_kept_recording_also_returns_to_home_and_starts_no_session() {
    let mut world = world(false);
    start_recording(&mut world);
    world.run_for(ms(10_000));
    stop_recording(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(world.selected(), Some(3));
    assert_eq!(glyph(&world), GlyphState::Absent);
    world.run_for(ms(30_000));
    assert_eq!(common::starts(&world), 0, "no radio");
    assert_eq!(state_of(&world, 3), MemoState::NotQueued);
}

#[test]
fn a_refused_memo_shows_its_reason_in_the_detail() {
    let mut world = world(true);
    world
        .service
        .script(id_of(3), [Reply::Rejected(Reason::RejectedAudio)]);
    start_recording(&mut world);
    world.run_for(ms(10_000));
    stop_recording(&mut world);
    open_new_memo(&mut world);
    world.run_for(ms(60_000));
    assert_eq!(
        state_of(&world, 3),
        MemoState::Failed(Reason::RejectedAudio)
    );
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
    assert_eq!(
        shown,
        Preview::State(MemoState::Failed(Reason::RejectedAudio)),
        "the state line says why"
    );
}

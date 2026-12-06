// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used)]

//! The header glyph in virtual time: it appears with its state and count, each change draws once,
//! and a frame is never drawn twice for nothing.

mod common;

use common::{glyph, record, recording_bytes, tx_world};
use nota_core::transcribe::session::{Glyph, GlyphState};
use nota_core::view::ViewModel;
use nota_sim::{card_with, ms};

fn shown(frames: &[ViewModel]) -> Vec<Option<Glyph>> {
    frames.iter().map(ViewModel::glyph).collect()
}

#[test]
fn each_change_of_the_glyph_is_one_frame_and_an_unchanged_one_is_never_drawn_again() {
    let mut world = tx_world(
        card_with(&[(1, recording_bytes(5)), (2, recording_bytes(5))]),
        true,
    );
    world.run_for(ms(1_000));
    let idle = world.frames.items().len();
    record(&mut world, 20);
    world.run_for(ms(48_000));
    assert_eq!(glyph(&world), GlyphState::Absent, "the session is over");

    let frames = world.frames.items();
    let glyphs = shown(&frames[idle..]);
    let mut states: Vec<GlyphState> = glyphs.iter().flatten().map(|g| g.state).collect();
    states.dedup();
    assert_eq!(
        states,
        [GlyphState::Absent, GlyphState::Working, GlyphState::Absent],
        "the glyph lights once for the session and goes out once"
    );
    let pairs: Vec<_> = frames[idle..].windows(2).collect();
    let twice = pairs.iter().filter(|w| w[0] == w[1]).count();
    assert_eq!(twice, 0, "no frame is drawn twice in a row");
}

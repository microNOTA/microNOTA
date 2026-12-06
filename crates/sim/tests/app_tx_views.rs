// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used)]

//! What the screens read from the card about transcription: the list marks come from the card's
//! state lines and transcripts, the memo detail reads the start of the transcript through the
//! store, and the header glyph follows the queue.

mod common;

use common::*;
use nota_core::params::K_TX_PREVIEW_BYTES;
use nota_core::transcribe::session::GlyphState;
use nota_core::transcribe::state::{Reason, Stored, StoredState};
use nota_core::view::{Mark, Preview, ViewModel};
use nota_core::RecordingId;
use nota_sim::{card_with, ms, World};
use nota_storage::{transcript, MemVfs};

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("valid id")
}

fn card() -> MemVfs {
    card_with(&[
        (1, recording_bytes(30)),
        (2, recording_bytes(30)),
        (3, recording_bytes(30)),
    ])
}

/// `TRANSCRIBE` is off here, so the card's states are shown and nothing is sent.
fn device(card: MemVfs) -> World {
    let mut world = World::new(boot(true, false), Some(card));
    world.start();
    world.run_for(ms(2_000));
    world
}

#[test]
fn the_list_marks_come_from_the_state_lines_and_transcripts_on_the_card() {
    let mut card = card();
    let line = |state| Stored::new(state, None, "");
    transcript::write_state(&mut card, id(1), &line(StoredState::Queued)).expect("a state line");
    transcript::write_state(
        &mut card,
        id(2),
        &line(StoredState::Failed(Reason::RejectedAudio)),
    )
    .expect("a state line");
    transcript::write_transcript(&mut card, id(3), "Done and dusted.").expect("a transcript");
    let mut world = device(card);
    open_memos(&mut world);
    world.run_for(ms(1_000));
    let ViewModel::Memos(view) = last_frame(&world) else {
        panic!("the memo list is expected");
    };
    let marks: Vec<_> = view.rows.iter().map(|r| (r.id.number(), r.mark)).collect();
    assert_eq!(
        marks,
        [(3, Mark::None), (2, Mark::Failed), (1, Mark::Pending)]
    );
}

#[test]
fn the_detail_reads_only_the_start_of_a_long_transcript() {
    let mut card = card();
    let long: String = "word ".repeat(1_000);
    transcript::write_transcript(&mut card, id(3), &long).expect("a transcript");
    let mut world = device(card);
    open_detail(&mut world);
    world.run_for(ms(1_000));
    let ViewModel::MemoDetail(view) = last_frame(&world) else {
        panic!("the memo detail is expected");
    };
    let Preview::Text(text) = view.preview else {
        panic!("the transcript's start is expected, got {:?}", view.preview);
    };
    assert_eq!(text.as_str().len(), K_TX_PREVIEW_BYTES.get() as usize);
    assert!(long.starts_with(text.as_str()));
}

#[test]
fn a_memo_without_a_transcript_says_so_in_words() {
    let mut world = device(card());
    open_detail(&mut world);
    world.run_for(ms(1_000));
    let ViewModel::MemoDetail(view) = last_frame(&world) else {
        panic!("the memo detail is expected");
    };
    assert!(
        matches!(view.preview, Preview::State(_)),
        "{:?}",
        view.preview
    );
}

#[test]
fn the_glyph_stays_absent_while_transcription_is_off() {
    let mut card = card();
    let line = Stored::new(StoredState::Queued, None, "");
    transcript::write_state(&mut card, id(2), &line).expect("a state line");
    let world = device(card);
    let glyph = last_frame(&world).glyph().expect("Home has a header");
    assert_eq!(glyph.state, GlyphState::Absent);
}

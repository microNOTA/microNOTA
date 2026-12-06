// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used)] // helpers of a test file

//! A memo that failed never keeps the board awake, and deleting the last waiting memo ends the session
//! at once: the real `App`, store and card, the service and the model scripted; the user's SLEEP is
//! the default 20 s.

mod common;

use common::org::{said, MONDAY};
use common::{ask_delete, glyph, id, open_detail, record, short};
use nota_core::app::SleepReason;
use nota_core::organise::queue::OrgState;
use nota_core::params::{P_SET_ASIDE, P_SLEEP_LIST};
use nota_core::transcribe::session::GlyphState;
use nota_core::Button;
use nota_sim::{ms, Radio, Reply, Said, World};
use nota_storage::{MemVfs, Persistence};

use common::org::org_device;

/// Memo 1 recorded and transcribed; the organising answer is cut (`Said::Incomplete`); the world runs
/// until the cut answer was handled.
fn after_the_cut_answer() -> World {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    said(&mut world, 1, "Send the invoice");
    world.model.script(id(1), 1, [Said::Incomplete]);
    record(&mut world, 5);
    while world.model.requests().is_empty() && world.now() < ms(600_000) {
        world.run_for(ms(250));
    }
    assert_eq!(world.model.requests().len(), 1, "the first request went");
    world.run_for(world.model.think_time.saturating_add(ms(1_000)));
    world
}

#[test]
fn a_cut_answer_leaves_the_board_in_standby_within_sleep_and_the_radio_off() {
    let mut world = after_the_cut_answer();
    let cut_at = world.now();
    assert_eq!(world.app.org().fails(id(1)), 1, "the session counted once");
    world.run_for(ms(P_SLEEP_LIST.get() + 10_000));
    let (slept, reason) = *world.sleeps.first().expect("the board went to Standby");
    assert_eq!(reason, SleepReason::Idle);
    assert!(
        slept.get() <= cut_at.get() + P_SLEEP_LIST.get() + 5_000,
        "asleep at {slept:?}, the answer was cut at {cut_at:?}"
    );
    assert_eq!(world.net.radio(), Radio::Off);
    assert_eq!(glyph(&world), GlyphState::Absent);
    assert_eq!(
        world.model.requests().len(),
        1,
        "no second try in the session"
    );
    assert_eq!(world.app.org().state(id(1)), OrgState::Queued);
}

#[test]
fn the_memo_is_tried_again_at_the_next_wake_and_counts_toward_set_aside() {
    let mut world = after_the_cut_answer();
    for session in 2..=P_SET_ASIDE {
        world.run_for(ms(P_SLEEP_LIST.get() + 10_000));
        assert_eq!(world.sleeps.len(), 1, "session {}: asleep", session - 1);
        world = world.wake(Persistence::Synced);
        world.net.in_range = vec![nota_sim::home()];
        world.utc_at_boot = Some(nota_core::UnixSecs::new(
            MONDAY + 3_600 * i64::from(session),
        ));
        world.model.script(id(1), 1, [Said::Incomplete]);
        world.start();
        world.run_for(ms(60_000));
        assert_eq!(world.model.requests().len(), 1, "tried again at the wake");
        assert!(!world.sleeps.is_empty(), "and asleep again");
    }
    assert!(matches!(
        world.app.org().state(id(1)),
        OrgState::SetAside(_)
    ));
}

#[test]
fn a_memo_whose_transcript_failed_does_not_hold_the_board_either() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    world.service.script(
        id(1),
        (0..3).map(|_| Reply::Transient {
            status: 503,
            retry_after: None,
        }),
    );
    record(&mut world, 5);
    world.run_for(ms(60_000));
    assert!(
        world
            .sleeps
            .first()
            .is_some_and(|(at, _)| at.get() < 60_000),
        "a transcription that failed is not waited for: {:?}",
        world.sleeps
    );
    assert_eq!(world.net.radio(), Radio::Off);
}

#[test]
fn deleting_the_memo_that_keeps_the_session_open_stops_the_radio_and_the_glyph_at_once() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    said(&mut world, 1, "Send the invoice");
    world.model.script(id(1), 1, [Said::Hang]);
    record(&mut world, 5);
    while world.model.requests().is_empty() && world.now() < ms(600_000) {
        world.run_for(ms(250));
    }
    world.run_for(ms(5_000));
    assert_eq!(
        world.net.radio(),
        Radio::Station,
        "organising holds the session"
    );
    assert_eq!(glyph(&world), GlyphState::Working);

    open_detail(&mut world);
    ask_delete(&mut world);
    short(&mut world, Button::A);
    world.run_for(ms(1_000));
    assert_eq!(
        world.net.radio(),
        Radio::Off,
        "the radio stopped in the same turn"
    );
    assert_eq!(glyph(&world), GlyphState::Absent);
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used)]

//! The idle audit of transcription: with nothing to send, or nothing to send it over, a device arms
//! nothing and sends nothing that a device without the feature does not, and a session that cannot
//! join leaves the sleep rules as they are once it has ended.

mod common;

use common::*;
use nota_core::app::{Effect, SleepReason};
use nota_core::params::{P_SLEEP_LIST, P_TX_JOIN_COOLDOWN};
use nota_core::transcribe::state::{Stored, StoredState};
use nota_core::web::NetCmd;
use nota_core::{Millis, RecordingId};
use nota_sim::{card_with, home, ms, World};
use nota_storage::{transcript, MemVfs, Persistence};

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("valid id")
}

/// A device with three recordings, the memos `queued` marked for transcription, `TRANSCRIBE` and
/// a key as given, booted by a reset (a wake that is not a power-on).
fn tx_device(queued: &[u32], set_up: bool, in_range: bool, on: bool) -> World {
    let mut card: MemVfs = card_with(&[
        (1, recording_bytes(30)),
        (2, recording_bytes(30)),
        (3, recording_bytes(30)),
    ]);
    for &n in queued {
        let line = Stored::new(StoredState::Queued, None, "");
        transcript::write_state(&mut card, id(n), &line).expect("a state line");
    }
    let mut world = World::new(boot(set_up, false), Some(card));
    if in_range {
        world.net.in_range = vec![home()];
    }
    world
        .settings
        .clone()
        .with_transcribe(on)
        .with_api_key("sk-test-key")
        .with_organise(false);
    world.start();
    world
}

fn nets(world: &World) -> Vec<NetCmd> {
    net_commands(world)
}

/// Everything the application asked for until the device slept, and when it slept.
fn until_sleep(world: &mut World) -> (Vec<Effect>, Option<Millis>) {
    world.run_for(ms(2 * P_SLEEP_LIST.get()));
    let slept = world.sleeps.first().map(|(at, _)| *at);
    (world.asked(), slept)
}

#[test]
fn an_empty_queue_changes_nothing_a_device_without_the_feature_does() {
    let mut plain = tx_device(&[], true, true, false);
    let mut with = tx_device(&[], true, true, true);
    let (plain_fx, plain_sleep) = until_sleep(&mut plain);
    let (with_fx, with_sleep) = until_sleep(&mut with);
    assert_eq!(with_fx, plain_fx, "not one effect more");
    assert_eq!(with_sleep, plain_sleep);
    assert!(nets(&with).is_empty(), "the radio is not touched");
    assert_eq!(with.sleeps.len(), 1);
    assert_eq!(with.sleeps[0].1, SleepReason::Idle);
}

#[test]
fn a_queued_memo_and_no_saved_network_is_one_skipped_trigger_and_nothing_after() {
    let mut plain = tx_device(&[2], false, false, false);
    let mut with = tx_device(&[2], false, false, true);
    let (plain_fx, plain_sleep) = until_sleep(&mut plain);
    let (with_fx, with_sleep) = until_sleep(&mut with);
    assert_eq!(with_fx, plain_fx);
    assert_eq!(with_sleep, plain_sleep, "the sleep rules are untouched");
    assert_eq!(
        with.app.tx().last_skip(),
        Some(nota_core::transcribe::session::SkipReason::NoNetwork)
    );
    assert!(with.app.next_deadline().is_none() || with.sleeps.len() == 1);
}

#[test]
fn a_queued_memo_with_transcribe_off_waits_without_a_trace() {
    let mut plain = tx_device(&[2], true, true, false);
    let mut off = tx_device(&[2], true, true, false);
    let (a, _) = until_sleep(&mut plain);
    let (b, _) = until_sleep(&mut off);
    assert_eq!(a, b);
    assert!(nets(&off).is_empty());
}

#[test]
fn a_wake_that_cannot_join_costs_one_attempt_then_the_cooldown_keeps_the_radio_off() {
    let mut world = tx_device(&[2], true, false, true);
    world.run_for(ms(2 * P_SLEEP_LIST.get()));
    assert_eq!(
        nets(&world)
            .iter()
            .filter(|c| matches!(c, NetCmd::StartSync { .. }))
            .count(),
        1,
        "one join attempt at the wake"
    );
    assert!(
        world.tx_cooldown.is_some(),
        "the stamp for the RTC memory is handed out"
    );
    assert!(nets(&world).contains(&NetCmd::Stop), "the radio went down");
    assert_eq!(
        world.sleeps.len(),
        1,
        "and the device slept by the usual rules"
    );
    let slept = world.sleeps[0].0;
    assert!(
        slept.get() >= P_SLEEP_LIST.get(),
        "the idle period restarts when the session ends"
    );

    let mut next = world.wake(Persistence::Written);
    next.net.in_range = vec![home()];
    next.start();
    next.run_for(ms(P_SLEEP_LIST.get() / 2));
    assert!(
        nets(&next).is_empty(),
        "inside the cooldown a wake leaves the radio alone"
    );
    assert!(P_TX_JOIN_COOLDOWN.get() > 2 * P_SLEEP_LIST.get());
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! `STATS.JSN` end to end in virtual time: the real `App`, the store's file on an in-memory card,
//! the scripted service and time server. The sim stands in for the `store` thread with the same
//! `nota_storage::stats` code. A clock sync, a reboot, and the status the page asks for.

mod common;

use common::{boot, glyph, queue_on, record, recording_bytes, tx_world};
use nota_core::app::BootInfo;
use nota_core::transcribe::session::GlyphState;
use nota_core::{ClockState, TimeSyncError, UnixSecs};
use nota_sim::{card_with, ms, World};
use nota_storage::{stats, MemVfs, Persistence};

const SYNCED: i64 = 1_760_000_000;

fn unset_clock(sync_allowed: bool) -> BootInfo {
    BootInfo {
        clock: ClockState::NotSet,
        sync_allowed,
        ..boot(true, true)
    }
}

fn three() -> MemVfs {
    card_with(&[
        (1, recording_bytes(5)),
        (2, recording_bytes(5)),
        (3, recording_bytes(5)),
    ])
}

/// A device whose clock is not set: the boot sync sets it at 5 s of virtual time.
fn synced_at_boot() -> World {
    let mut world = World::new(unset_clock(true), Some(three()));
    world.sync.set_result(Ok(UnixSecs::new(SYNCED)));
    world.start();
    world.run_for(ms(10_000));
    world
}

/// A clock sync in a session, then the device reboots (and the page's status reads the card again):
/// the last sync is that sync's time, not *never*.
#[test]
fn the_time_of_a_clock_sync_is_on_the_card_after_a_reboot() {
    let world = synced_at_boot();
    assert_eq!(world.rtc.writes(), [UnixSecs::new(SYNCED)]);
    assert_eq!(world.stats().clock(), Some(UnixSecs::new(SYNCED)));

    // the next boot has no memory of it but the card
    for keep in [Persistence::Synced, Persistence::Written] {
        let mut next = world.reboot(keep);
        assert!(
            next.stats().clock().is_some(),
            "before the new boot has done anything"
        );
        next.start();
        next.run_for(ms(1_000));
        let last = next.last_times();
        assert_eq!(last.clock, Some(UnixSecs::new(SYNCED)), "{keep:?}");
        assert_eq!((last.tx, last.delivery, last.pull), (None, None, None));
    }
}

#[test]
fn a_failed_boot_sync_stamps_nothing_and_writes_no_file() {
    let mut world = World::new(unset_clock(true), Some(three()));
    world.sync.set_result(Err(TimeSyncError::Wifi));
    world.start();
    world.run_for(ms(70_000));
    assert_eq!(world.stats().clock(), None);
    assert!(world.card().contents(stats::STATS_PATH).is_none());
    assert!(world.last_times().clock.is_none());
}

#[test]
fn a_session_stamps_its_clock_sync_and_its_first_answer_and_counts_the_month() {
    let mut world = tx_world(three(), true);
    world.sync.set_result(Ok(UnixSecs::new(SYNCED)));
    world.run_for(ms(1_000));
    record(&mut world, 20);
    assert_eq!(glyph(&world), GlyphState::Working);
    world.run_for(ms(48_000));
    assert_eq!(glyph(&world), GlyphState::Absent, "the session is over");

    let stats = world.stats();
    assert_eq!(
        stats.clock(),
        Some(UnixSecs::new(SYNCED)),
        "the session synced the clock"
    );
    let tx = stats.tx().expect("the service answered");
    assert!(tx > UnixSecs::new(SYNCED), "after the sync: {tx:?}");
    let counted: u64 = world.counted.iter().map(|c| c.usage.tx_s).sum();
    assert!(counted > 0, "the service reported seconds");
    assert_eq!(
        stats.months.total().tx_s,
        counted,
        "what was counted is on the card"
    );
    assert_eq!(world.last_times().tx, Some(tx));
}

#[test]
fn the_months_on_the_card_are_kept_over_a_reboot() {
    let mut card = three();
    queue_on(&mut card, &[1]);
    let mut world = tx_world(card, true);
    world.run_for(ms(60_000));
    let first = world.stats();
    assert!(!first.months.is_empty());
    for keep in [Persistence::Synced, Persistence::Written] {
        assert_eq!(world.reboot(keep).stats(), first, "{keep:?}");
    }
}

#[test]
fn a_damaged_file_is_started_again_by_the_next_stamp() {
    let mut world = World::new(unset_clock(true), Some(three()));
    world.card().put(stats::STATS_PATH, b"{ not a stats file");
    world.sync.set_result(Ok(UnixSecs::new(SYNCED)));
    world.start();
    world.run_for(ms(10_000));
    assert_eq!(world.stats().clock(), Some(UnixSecs::new(SYNCED)));
    assert!(!stats::read(&mut world.card().clone()).unwrap().damaged);
}

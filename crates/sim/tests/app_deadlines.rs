// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! No turn leaves a deadline in the past: the executor asks `recv_timeout` for the time to the
//! application's next deadline, and a deadline that a `Tick` leaves behind means a wait of zero
//! again and again, which never lets the idle task run (the task watchdog restart seen in the
//! field). `World` stops at the first such turn and keeps it in `deadlines_left_behind`.

mod common;

use common::org::{
    org_device, reminded, reminder_utc, seed, task_op, unstarted_org_device, MONDAY,
};
use common::{record, recording_bytes, start_recording, stop_recording};
use nota_core::{Button, WakeReason};
use nota_sim::{card_with, ms, World};
use nota_storage::MemVfs;

/// The long memo of the field days: 5.8 minutes, stopped by the user.
const LONG_MEMO_SECS: u64 = 350;

fn assert_none_left_behind(world: &World, what: &str) {
    assert_eq!(
        world.deadlines_left_behind(),
        [],
        "{what}: (now, deadline) of the turns that left one behind"
    );
}

#[test]
fn a_stopped_long_capture_and_its_tone_leave_no_deadline_behind() {
    let mut world = World::new(common::boot(true, true), Some(MemVfs::new()));
    world.start();
    world.run_for(ms(1_500));
    record(&mut world, LONG_MEMO_SECS);
    world.run_for(ms(120_000));
    assert_none_left_behind(&world, "offline, nothing queued");
}

#[test]
fn a_stopped_long_capture_with_the_sync_and_both_queues_leaves_no_deadline_behind() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    record(&mut world, LONG_MEMO_SECS);
    world.run_for(ms(900_000));
    assert_none_left_behind(&world, "tx and org on, the network in reach");
}

#[test]
fn a_long_capture_stopped_in_the_field_build_leaves_no_deadline_behind() {
    let mut world = unstarted_org_device(MemVfs::new(), MONDAY, true, true).with_field_log(
        1,
        WakeReason::Reset,
        common::field::start("reset", MONDAY, None, 0),
    );
    world.start();
    world.run_for(ms(1_500));
    record(&mut world, LONG_MEMO_SECS);
    world.run_for(ms(900_000));
    assert_none_left_behind(&world, "field log on");
}

#[test]
fn a_capture_stopped_while_a_button_is_still_down_leaves_no_deadline_behind() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    start_recording(&mut world);
    world.run_for(ms(LONG_MEMO_SECS * 1_000));
    world.press(Button::A, ms(8_000));
    world.run_for(ms(60_000));
    stop_recording(&mut world);
    world.run_for(ms(300_000));
    assert_none_left_behind(&world, "a long hold at the stop");
}

#[test]
fn a_reminder_that_falls_due_during_a_long_capture_leaves_no_deadline_behind() {
    // the alarm's moment passes while the capture runs (09:03 of a capture from 09:00 to 09:06)
    let mut card = card_with(&[(1, recording_bytes(30))]);
    let task = reminded(
        task_op(1, "Water the plants", None),
        vec![reminder_utc("2025-10-06", "09:03")],
    );
    seed(&mut card, [task]);
    let mut world = org_device(card, MONDAY, true, true);
    start_recording(&mut world);
    world.run_for(ms(LONG_MEMO_SECS * 1_000));
    stop_recording(&mut world);
    world.run_for(ms(900_000));
    assert_none_left_behind(&world, "a reminder due during the capture");
}

#[test]
fn a_memo_stopped_after_its_sessions_awake_limit_leaves_no_deadline_behind() {
    // a recording longer than P_TX_AWAKE_MAX with the sync running beside it
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    record(&mut world, 60);
    start_recording(&mut world);
    world.run_for(ms(1_000_000));
    stop_recording(&mut world);
    world.run_for(ms(900_000));
    assert_none_left_behind(&world, "a second, long memo while the first is in the sync");
}

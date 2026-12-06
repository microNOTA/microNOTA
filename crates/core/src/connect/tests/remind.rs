// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The reminders switches and the merge of the other side's reminders.

use super::caldav;
use crate::agenda::model::{Reminder, ReminderSpec, ReminderState};
use crate::connect::{merge_other, own, ConnSettings, Epoch, Kind, Remind, Slot};
use crate::time::UnixSecs;

fn before(minutes: u32) -> ReminderSpec {
    ReminderSpec::Before(minutes)
}

fn mine(minutes: u32) -> Reminder {
    Reminder::new(before(minutes))
}

fn theirs(minutes: u32) -> Reminder {
    Reminder {
        other: true,
        ..mine(minutes)
    }
}

#[test]
fn the_switches_follow_the_connected_rows_and_default_off() {
    assert_eq!(Remind::default(), Remind::OFF);
    let on = caldav();
    let off = ConnSettings::new(Kind::CalDav, Epoch::new(1).unwrap());
    assert!(on.remind && !off.remind);
    let r = Remind::of(Some(&on), Some(&off));
    assert!(r.on(Slot::Cal) && !r.on(Slot::Task));
    assert_eq!(Remind::of(None, None), Remind::OFF, "not connected: off");
    assert!(Remind::ALL.on(Slot::Cal) && Remind::ALL.on(Slot::Task));
}

#[test]
fn a_device_reminder_always_rings_and_an_other_one_needs_its_switch() {
    let cal_only = Remind::new(true, false);
    assert!(Remind::OFF.rings(&mine(5), None));
    assert!(Remind::OFF.rings(&mine(5), Some(Slot::Cal)));
    assert!(!Remind::OFF.rings(&theirs(5), Some(Slot::Cal)));
    assert!(cal_only.rings(&theirs(5), Some(Slot::Cal)));
    assert!(!cal_only.rings(&theirs(5), Some(Slot::Task)));
    assert!(
        !Remind::ALL.rings(&theirs(5), None),
        "no link, no connection"
    );
}

#[test]
fn a_push_writes_back_only_the_device_s_own() {
    let list = [mine(5), theirs(15), mine(30), theirs(60)];
    assert_eq!(own(&list).collect::<Vec<_>>(), [before(5), before(30)]);
}

#[test]
fn a_read_replaces_the_other_side_s_reminders_and_leaves_the_device_s() {
    let list = [mine(5), theirs(15), theirs(60)];
    let after = merge_other(&list, &[before(15), before(120)]);
    assert_eq!(after, [mine(5), theirs(15), theirs(120)]);
}

#[test]
fn a_read_that_cannot_hold_reminders_never_clears_the_device_s() {
    // Google holds none: its answer has none; the device's own stay, the other side's go.
    let list = [mine(5), mine(30), theirs(15)];
    assert_eq!(merge_other(&list, &[]), [mine(5), mine(30)]);
}

#[test]
fn a_kept_reminder_keeps_its_state() {
    let mut seen = theirs(15);
    seen.state = ReminderState::Snoozed(UnixSecs::new(99));
    let list = [seen, theirs(60)];
    let after = merge_other(&list, &[before(60), before(15)]);
    assert_eq!(
        after, list,
        "the same reminders in the same order: unchanged, state kept"
    );
}

#[test]
fn a_read_is_idempotent() {
    let list = [mine(5), theirs(15)];
    let once = merge_other(&list, &[before(15), before(45)]);
    assert_eq!(merge_other(&once, &[before(15), before(45)]), once);
    assert_eq!(merge_other(&list, &[before(15)]), list);
}

#[test]
fn what_the_push_wrote_is_not_imported_back() {
    // Microsoft holds the first reminder: the device's own 5 minutes come back from the other side.
    let list = [mine(5)];
    assert_eq!(merge_other(&list, &[before(5)]), list);
    let list = [theirs(5), mine(5)];
    assert_eq!(merge_other(&list, &[before(5)]), [mine(5)]);
}

#[test]
fn doubles_on_the_other_side_come_in_once() {
    assert_eq!(merge_other(&[], &[before(5), before(5)]), [theirs(5)]);
}

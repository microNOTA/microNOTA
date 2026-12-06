// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The boot flow around the clock sync: the
//! `SettingClock` toast over Home, the failure record, and the gestures dropped meanwhile.

use super::*;
use crate::params::P_TIMESYNC_TIMEOUT;

pub(super) fn unset(sync_allowed: bool) -> BootInfo {
    BootInfo {
        clock: ClockState::NotSet,
        sync_allowed,
        ..boot()
    }
}

fn load_list() -> Effect {
    Effect::Store(StoreCmd::LoadList {
        select: Select::First,
    })
}

fn home_view(rig: &Rig) -> crate::view::HomeView {
    match rig.view() {
        ViewModel::Home(view) => view,
        other => panic!("expected Home, got {other:?}"),
    }
}

#[test]
fn a_set_clock_never_starts_a_time_sync() {
    let mut rig = Rig::new(boot());
    let fx = rig.start(0);
    assert!(!has(&fx, &Effect::Net(NetCmd::SyncClock)));
    rig.load(300, 3);
    rig.short(Button::B, 1_000);
    rig.advance_to(10 * 3_600_000);
    assert!(!rig.effects.contains(&Effect::Net(NetCmd::SyncClock)));
    assert!(!rig.effects.contains(&Effect::RecordSyncFailure));
}

#[test]
fn an_unset_clock_with_an_open_gate_syncs_exactly_once_behind_the_clock_toast() {
    let mut rig = Rig::new(unset(true));
    let fx = rig.start(0);
    assert_eq!(fx, [Effect::Render, Effect::Net(NetCmd::SyncClock)]);
    assert_eq!(rig.app.screen(), Screen::TimeSync);
    assert_eq!(rig.app.toast(), Some(&ToastKind::SettingClock));
    let ViewModel::Toast { under, toast } = rig.view() else {
        panic!("no toast: {:?}", rig.view());
    };
    assert_eq!(toast.kind, ToastKind::SettingClock);
    assert_eq!(toast.countdown, None, "the one toast without a countdown");
    assert!(matches!(*under, ViewModel::Home(_)), "over Home");
    let fx = rig.send(6_000, Event::Net(NetEvent::Sync(Ok(()))));
    assert_eq!(
        fx,
        [load_list()],
        "no time to stamp: the clock was not told"
    );
    assert_eq!(rig.app.clock(), ClockState::Set);
    assert_eq!(
        rig.app.screen(),
        Screen::TimeSync,
        "until the list is there"
    );
    rig.load(6_300, 2);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.app.toast(), None, "entering Home removes the toast");
    rig.app.set_utc(Some(UnixSecs::new(1_760_000_000)));
    assert!(home_view(&rig).now.is_some(), "Home shows the date");
    rig.advance_to(3_600_000);
    assert_eq!(
        rig.effects
            .iter()
            .filter(|e| **e == Effect::Net(NetCmd::SyncClock))
            .count(),
        1
    );
}

#[test]
fn a_failed_sync_records_its_time_and_goes_on_with_the_clock_not_set() {
    for error in [
        TimeSyncError::Wifi,
        TimeSyncError::Ntp,
        TimeSyncError::Timeout,
    ] {
        let mut rig = Rig::new(unset(true));
        rig.start(0);
        let fx = rig.send(19_000, Event::Net(NetEvent::Sync(Err(error))));
        assert_eq!(fx[0], Effect::RecordSyncFailure, "{error:?}");
        assert!(has(&fx, &load_list()));
        rig.load(19_400, 1);
        assert_eq!(rig.app.clock(), ClockState::NotSet);
        assert_eq!(rig.app.screen(), Screen::Home);
        rig.app.set_utc(Some(UnixSecs::new(1_760_000_000)));
        assert_eq!(home_view(&rig).now, None, "no date without a clock");
    }
}

#[test]
fn a_chip_write_failure_stores_no_failure_time() {
    let mut rig = Rig::new(unset(true));
    rig.start(0);
    let fx = rig.send(7_000, Event::Net(NetEvent::Sync(Err(TimeSyncError::Rtc))));
    assert!(!has(&fx, &Effect::RecordSyncFailure));
    rig.load(7_300, 1);
    assert_eq!(rig.app.clock(), ClockState::NotSet);
}

#[test]
fn with_a_closed_gate_there_is_no_sync() {
    let mut rig = Rig::new(unset(false));
    let fx = rig.start(0);
    assert_eq!(fx, [load_list()]);
    rig.load(300, 2);
    assert_eq!(rig.app.clock(), ClockState::NotSet);
    rig.advance_to(3_600_000);
    assert!(!rig.effects.contains(&Effect::Net(NetCmd::SyncClock)));
}

#[test]
fn without_a_saved_network_the_boot_sync_is_skipped() {
    // the gate is open, but there is no network to sync over (a reset, so that
    // the device does not start setup mode either)
    let mut rig = Rig::new(BootInfo {
        networks: Networks::new(),
        wake: Wake::Reset,
        ..unset(true)
    });
    let fx = rig.start(0);
    assert_eq!(fx, [load_list()]);
    rig.load(300, 2);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.app.clock(), ClockState::NotSet);
    rig.advance_to(3_600_000);
    assert!(!rig.effects.contains(&Effect::Net(NetCmd::SyncClock)));
}

#[test]
fn gestures_during_the_time_sync_are_dropped_not_replayed() {
    let mut rig = Rig::new(unset(true));
    rig.start(0);
    rig.long(Button::B, 1_000);
    rig.send(5_000, Event::Net(NetEvent::Sync(Ok(()))));
    rig.load(5_300, 3);
    assert_eq!(rig.app.screen(), Screen::Home, "no Menu from the long B");
    assert_eq!(rig.app.path().depth(), 1);
}

#[test]
fn a_gesture_during_the_time_sync_does_not_dismiss_the_clock_toast() {
    let mut rig = Rig::new(unset(true));
    rig.start(0);
    rig.short(Button::A, 1_000);
    rig.short(Button::B, 2_000);
    assert_eq!(rig.app.toast(), Some(&ToastKind::SettingClock));
    assert_eq!(rig.app.screen(), Screen::TimeSync);
}

#[test]
fn a_sync_that_never_answers_ends_by_the_safety_net_as_a_timeout() {
    let mut rig = Rig::new(unset(true));
    rig.start(0);
    let net = P_TIMESYNC_TIMEOUT.get() + 2_000;
    rig.advance_to(net - 1);
    assert!(!rig.effects.contains(&Effect::RecordSyncFailure));
    rig.advance_to(net);
    assert!(rig.effects.contains(&Effect::RecordSyncFailure));
    assert!(rig.effects.contains(&load_list()));
    rig.send(30_000, Event::Net(NetEvent::Sync(Ok(()))));
    assert_eq!(
        rig.app.clock(),
        ClockState::NotSet,
        "a late answer is ignored"
    );
}

#[test]
fn the_time_sync_does_not_sleep() {
    let mut rig = Rig::new(unset(true));
    rig.start(0);
    rig.advance_to(10_000);
    assert!(
        !rig.effects
            .iter()
            .any(|e| matches!(e, Effect::EnterDeepSleep(_))),
        "the device never sleeps during the sync"
    );
    assert_eq!(rig.app.screen(), Screen::TimeSync);
}

#[test]
fn the_boot_sync_stamps_its_time_after_the_list_load_that_mounts_the_card() {
    use crate::stats::SyncKind;
    let mut rig = Rig::new(unset(true));
    rig.start(0);
    // the executor gives the application the time the sync set before the result reaches it
    rig.app.set_utc(Some(UnixSecs::new(1_790_000_000)));
    let fx = rig.send(0, Event::Net(NetEvent::Sync(Ok(()))));
    assert_eq!(
        fx,
        [
            load_list(),
            Effect::Store(StoreCmd::Stats(StatsStore::Stamp(
                SyncKind::Clock,
                UnixSecs::new(1_790_000_000)
            )))
        ]
    );
}

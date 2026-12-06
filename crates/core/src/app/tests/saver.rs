// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Battery saver in the application:
//! what a recording, a wake, web mode and the boot's clock sync do at or below `P_BAT_SAVER`,
//! the marks of Home and Standby, the memo's waiting word and the row.

use super::timesync::unset;
use super::tx::{joined, on, queued_entry};
use super::*;
use crate::battery::shown::ShownLevel;
use crate::params::P_BAT_SAVER;
use crate::settings::UiSettings;
use crate::transcribe::session::{SkipReason, TxCmd};
use crate::transcribe::state::MemoState;
use crate::view::Preview;
use crate::web::{NetCmd, NetEvent, WebState};

const UTC: i64 = 1_790_000_000;

/// The level `percent` (a step: 0, 10, …) as a rest reading left it.
fn level(percent: u8) -> ShownLevel {
    let mut level = ShownLevel::new();
    level.rest(percent);
    level
}

fn saver_off() -> BootInfo {
    BootInfo {
        ui_settings: UiSettings {
            battery_saver: false,
            ..boot().ui_settings
        },
        ..boot()
    }
}

/// A wake with `memo 2` queued on the card and `percent` kept in the RTC memory; the effects of
/// the list that arrived are returned too.
fn woken(info: BootInfo, percent: u8) -> (Rig, Vec<Effect>) {
    let mut rig = Rig::new(info);
    rig.app.set_organise(false);
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC)));
    rig.app.set_shown_level(level(percent));
    rig.start(0);
    rig.store(400, StoreEvent::TxStates(vec![queued_entry(2)]));
    let fx = rig.store(
        500,
        StoreEvent::ListLoaded {
            ids: vec![id(2), id(1)],
        },
    );
    rig.deliver_meta(510);
    (rig, fx)
}

fn net_cmds(fx: &[Effect]) -> Vec<NetCmd> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Net(cmd) => Some(cmd.clone()),
            _ => None,
        })
        .collect()
}

fn home_of(rig: &Rig) -> crate::view::HomeView {
    match rig.view() {
        ViewModel::Home(view) => view,
        other => panic!("expected Home, got {other:?}"),
    }
}

// --- the triggers --------------------------------------------------------------------------

#[test]
fn a_wake_with_a_queued_memo_starts_no_session_at_or_below_the_saver_level() {
    for percent in [P_BAT_SAVER, 10, 0] {
        let (rig, fx) = woken(boot(), percent);
        assert!(net_cmds(&fx).is_empty(), "{percent} %: {fx:?}");
        assert_eq!(rig.app.tx().last_skip(), Some(SkipReason::BatterySaver));
        assert_eq!(rig.app.tx().queue().state(id(2)), MemoState::Queued);
    }
    let (rig, fx) = woken(boot(), P_BAT_SAVER + 10);
    assert_eq!(net_cmds(&fx).len(), 1, "30 % is above it: the join");
    assert_eq!(rig.app.tx().last_skip(), None);
}

#[test]
fn a_wake_at_the_saver_level_starts_a_session_with_bat_saver_off() {
    let (rig, fx) = woken(saver_off(), 10);
    assert_eq!(net_cmds(&fx).len(), 1, "BAT SAVER OFF turns the state off");
    assert_eq!(rig.app.tx().last_skip(), None);
}

#[test]
fn a_kept_recording_starts_no_session_at_the_saver_level_and_the_memo_waits() {
    for (percent, joins) in [(20, false), (10, false), (30, true)] {
        let mut rig = Rig::with_list(3, 1_000);
        rig.app.set_transcription(on());
        rig.app.set_utc(Some(UnixSecs::new(UTC)));
        rig.app.set_shown_level(level(percent));
        let mut fx = Vec::new();
        assert!(rig.app.tx_recording_kept(at(2_000), id(4), &mut fx));
        rig.app.tx_recording_trigger(at(2_000), &mut fx);
        assert_eq!(!net_cmds(&fx).is_empty(), joins, "{percent} %: {fx:?}");
        let skip = rig.app.tx().last_skip();
        assert_eq!(skip.is_some(), !joins, "{percent} %");
        if !joins {
            assert_eq!(skip, Some(SkipReason::BatterySaver));
            assert_eq!(rig.app.tx().queue().state(id(4)), MemoState::Queued);
        }
    }
}

#[test]
fn web_mode_still_sends_in_battery_saver() {
    let (mut rig, fx) = woken(boot(), 10);
    assert!(net_cmds(&fx).is_empty(), "the wake did not");
    let fx = rig.chord_short(2_000);
    assert_eq!(net_cmds(&fx).len(), 1, "web mode starts the station");
    rig.send(5_000, Event::Net(joined()));
    assert_eq!(rig.app.web().state(), WebState::Home);
    let fx = rig.send(6_000, Event::Net(NetEvent::Sync(Ok(()))));
    let cmds: Vec<_> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::Tx(cmd) => Some(cmd.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        cmds,
        [
            TxCmd::Begin,
            super::product_hints(),
            TxCmd::Upload { id: id(2), part: 0 }
        ],
        "the user started it"
    );
}

// --- the boot's clock sync -----------------------------------------------------------------

#[test]
fn the_boots_clock_sync_is_skipped_at_the_saver_level_and_runs_above_it() {
    for (percent, syncs) in [(20, false), (10, false), (30, true)] {
        let mut rig = Rig::new(unset(true));
        rig.app.set_shown_level(level(percent));
        let fx = rig.start(0);
        assert_eq!(
            has(&fx, &Effect::Net(NetCmd::SyncClock)),
            syncs,
            "{percent} %"
        );
        let screen = rig.app.screen();
        assert_eq!(screen == Screen::TimeSync, syncs, "{percent} %: {screen:?}");
    }
}

#[test]
fn the_boots_clock_sync_runs_with_bat_saver_off_at_any_level() {
    let mut info = unset(true);
    info.ui_settings.battery_saver = false;
    let mut rig = Rig::new(info);
    rig.app.set_shown_level(level(10));
    let fx = rig.start(0);
    assert!(has(&fx, &Effect::Net(NetCmd::SyncClock)));
}

#[test]
fn the_clock_sync_of_a_power_on_with_no_reading_yet_runs() {
    let mut rig = Rig::new(unset(true));
    let fx = rig.start(0);
    assert!(
        has(&fx, &Effect::Net(NetCmd::SyncClock)),
        "no level, no saving"
    );
}

// --- the marks -----------------------------------------------------------------------------

#[test]
fn home_and_standby_carry_the_saver_while_it_holds() {
    for (percent, saving) in [(30, false), (20, true), (10, true)] {
        let mut rig = Rig::with_list(3, 1_000);
        rig.app.set_shown_level(level(percent));
        assert_eq!(home_of(&rig).saver, saving, "Home at {percent} %");
        rig.advance_to(1_000 + crate::params::P_SLEEP_LIST.get());
        match rig.view() {
            ViewModel::Standby(view) => assert_eq!(view.saver, saving, "Standby at {percent} %"),
            other => panic!("Standby expected, got {other:?}"),
        }
    }
}

#[test]
fn bat_saver_off_shows_no_saver_at_a_low_level() {
    let mut rig = Rig::new(saver_off());
    rig.app.set_shown_level(level(10));
    rig.start(0);
    rig.load(1_000, 3);
    assert!(!home_of(&rig).saver);
}

#[test]
fn the_saver_follows_the_shown_step_through_the_level() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.app.set_shown_level(level(30));
    assert!(!home_of(&rig).saver);
    // a rest reading of 3 673 mV is 18 %, 20 on the scale: the step falls at once
    let cell = |mv: u16| Event::BatterySamples(vec![mv / 2; 21]);
    rig.send(5_000, cell(3_673));
    assert_eq!(rig.app.shown_level().step(), Some(20));
    assert!(home_of(&rig).saver);
}

// --- the memo's word -----------------------------------------------------------------------

#[test]
fn a_queued_memo_says_why_it_waits_while_the_saver_holds() {
    let (rig, _) = woken(boot(), 20);
    assert_eq!(rig.app.tx_preview_of(id(2)), Preview::BatterySaver);
    let (rig, _) = woken(saver_off(), 20);
    assert_eq!(
        rig.app.tx_preview_of(id(2)),
        Preview::State(MemoState::Queued),
        "BAT SAVER OFF: the session joins, the word is the old one"
    );
    let (rig, _) = woken(boot(), 30);
    assert_eq!(
        rig.app.tx_preview_of(id(2)),
        Preview::State(MemoState::Queued)
    );
}

#[test]
fn only_a_queued_memo_gets_the_saver_word() {
    let (mut rig, _) = woken(boot(), 10);
    rig.app.set_shown_level(level(10));
    assert_eq!(rig.app.tx_preview_of(id(2)), Preview::BatterySaver);
    assert_eq!(
        rig.app.tx_preview_of(id(1)),
        Preview::State(MemoState::NotQueued),
        "a memo that is not queued says nothing of the saver"
    );
}

#[test]
fn a_session_that_web_mode_started_keeps_the_waiting_word_off_its_memos() {
    let (mut rig, _) = woken(boot(), 10);
    rig.chord_short(2_000);
    rig.send(5_000, Event::Net(joined()));
    rig.send(6_000, Event::Net(NetEvent::Sync(Ok(()))));
    assert!(rig.app.tx().is_running());
    assert!(matches!(
        rig.app.tx_preview_of(id(2)),
        Preview::State(MemoState::Working)
    ));
}

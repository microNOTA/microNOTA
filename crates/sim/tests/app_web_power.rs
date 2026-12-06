// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Power rules of web mode in virtual time: no sleep while it runs, the idle close and its
//! visitors, the battery floor of the web tick, the rejoin window, a radio failure next to a
//! capture, and the idle audit.

mod common;

use common::*;
use nota_core::app::{AudioCmd, Effect, Screen, SleepReason, StoreCmd};
use nota_core::params::{
    K_CARD_POLL, K_WEB_TICK, P_JOIN_TIMEOUT, P_SLEEP_LIST, P_SLEEP_PAUSED, P_TOAST, P_WEB_IDLE,
};
use nota_core::view::{PlayState, ToastKind, ViewModel};
use nota_core::web::{NetCmd, NetEvent, WebState};
use nota_core::{Button, Millis};
use nota_sim::{card_with, ms, Radio, World};

const MINUTE: u64 = 60_000;

/// One millisecond before a moment.
trait Before {
    fn before(self) -> Millis;
}

impl Before for Millis {
    fn before(self) -> Millis {
        ms(self.get() - 1)
    }
}

/// A device on its home network, back on Home with the icon.
fn on_home() -> World {
    let mut world = ready();
    chord_short(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    world
}

/// On Home with web mode, then the playback of the selected memo, paused.
fn paused() -> World {
    let mut world = on_home();
    open_detail(&mut world);
    long(&mut world, Button::B);
    long(&mut world, Button::B);
    assert!(matches!(
        last_frame(&world),
        ViewModel::MemoDetail(view) if view.play == PlayState::Paused
    ));
    world
}

/// Net commands asked for from `from` on.
fn commands_since(world: &World, from: usize) -> Vec<NetCmd> {
    world.asked()[from..]
        .iter()
        .filter_map(|e| match e {
            Effect::Net(cmd) => Some(cmd.clone()),
            _ => None,
        })
        .collect()
}

fn count(world: &World, from: usize, wanted: impl Fn(&Effect) -> bool) -> usize {
    world.asked()[from..].iter().filter(|e| wanted(e)).count()
}

fn ended_at(world: &World) -> Millis {
    world
        .effects
        .entries_snapshot()
        .into_iter()
        .rev()
        .find(|e| e.item == Effect::Net(NetCmd::Stop))
        .map(|e| e.at)
        .expect("web mode was stopped")
}

#[test]
fn the_device_does_not_sleep_while_web_mode_runs() {
    let mut world = on_home();
    world.visit();
    world.run_for(ms(4 * MINUTE));
    assert!(world.sleeps.is_empty(), "no sleep on Home");
    assert!(!world
        .asked()
        .iter()
        .any(|e| matches!(e, Effect::EnterDeepSleep(_))));
    // a paused playback stays paused
    open_detail(&mut world);
    long(&mut world, Button::B);
    long(&mut world, Button::B);
    assert!(matches!(
        last_frame(&world),
        ViewModel::MemoDetail(view) if view.play == PlayState::Paused
    ));
    world.visit();
    world.run_for(ms(P_SLEEP_PAUSED.get() + 2 * MINUTE));
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert!(matches!(
        last_frame(&world),
        ViewModel::MemoDetail(view) if view.play == PlayState::Paused
    ));
    assert!(world.sleeps.is_empty(), "no sleep while paused");
}

#[test]
fn after_the_stop_the_sleep_rules_count_from_stopped() {
    let mut world = on_home();
    world.run_for(ms(MINUTE));
    stop_web(&mut world);
    let stop = ended_at(&world);
    world.run_for(ms(P_SLEEP_LIST.get() + 2_000));
    assert_eq!(world.sleeps.len(), 1);
    // Stopped comes `stop_latency` after the command; the idle time of Settings counts from there
    let expected = stop.get() + world.net.stop_latency.get() + P_SLEEP_LIST.get();
    assert_eq!(world.sleeps[0], (ms(expected), SleepReason::Idle));
}

#[test]
fn a_paused_playback_sleeps_p_sleep_paused_after_web_mode_ended() {
    let mut world = paused();
    // the radio fails: web mode ends while the playback is paused
    world.net_event(NetEvent::Stopped);
    world.run_for(ms(10));
    let ended = world.now();
    world.run_for(ms(P_SLEEP_PAUSED.get() + 1_000));
    assert_eq!(world.sleeps.len(), 1);
    assert_eq!(world.sleeps[0].1, SleepReason::Idle);
    assert!(world.sleeps[0].0.get() >= ended.get() + P_SLEEP_PAUSED.get() - 10);
    let asked = world.asked();
    let stop = asked
        .iter()
        .position(|e| *e == Effect::Audio(AudioCmd::Stop));
    let sleep = asked
        .iter()
        .position(|e| matches!(e, Effect::EnterDeepSleep(_)));
    assert!(stop < sleep, "the open playback is closed before the sleep");
    assert_eq!(world.app.screen(), Screen::Standby);
}

#[test]
fn without_a_visitor_web_mode_closes_after_p_web_idle_without_a_toast() {
    let mut world = on_home();
    let started = web_started_at(&world);
    let before = world.asked().len();
    world.run_until(started.saturating_add(P_WEB_IDLE).before());
    assert_eq!(world.app.web().state(), WebState::Home);
    world.run_for(ms(1_000));
    assert!(world.asked()[before..].contains(&Effect::QueryActivity));
    assert_eq!(ended_at(&world), started.saturating_add(P_WEB_IDLE));
    assert_eq!(world.app.web().state(), WebState::Off);
    assert_eq!(world.net.radio(), Radio::Off);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(list_icon(&world), None, "the icon goes");
    assert!(!world
        .frames
        .items()
        .iter()
        .any(|f| matches!(f, ViewModel::Toast { .. })));
    // and the device sleeps P_SLEEP_LIST later
    world.run_for(ms(P_SLEEP_LIST.get() + 1_000));
    assert_eq!(world.sleeps.len(), 1);
    assert_eq!(world.sleeps[0].1, SleepReason::Idle);
    assert_eq!(world.app.screen(), Screen::Standby);
}

#[test]
fn a_request_one_minute_before_re_arms_the_idle_close_for_the_rest() {
    let mut world = on_home();
    let started = web_started_at(&world);
    world.run_until(started.saturating_add(ms(4 * MINUTE)));
    world.visit();
    world.run_until(started.saturating_add(ms(9 * MINUTE)).before());
    assert_eq!(
        world.app.web().state(),
        WebState::Home,
        "re-armed for 4 min"
    );
    world.run_for(ms(1_000));
    assert_eq!(ended_at(&world), started.saturating_add(ms(9 * MINUTE)));
}

#[test]
fn an_open_transfer_counts_as_a_visitor_until_it_ends() {
    let mut world = on_home();
    let started = web_started_at(&world);
    world.server.transfers = 1;
    world.run_until(started.saturating_add(ms(12 * MINUTE)));
    assert_eq!(world.app.web().state(), WebState::Home, "a long download");
    world.server.transfers = 0;
    world.run_until(started.saturating_add(ms(15 * MINUTE)).before());
    assert_eq!(world.app.web().state(), WebState::Home);
    // the transfer counted at the queries of minutes 5 and 10 (a full period each); at 15 it is
    // over and the last request is long ago
    world.run_until(started.saturating_add(ms(15 * MINUTE + 1_000)));
    assert_eq!(world.app.web().state(), WebState::Off);
    assert_eq!(ended_at(&world), started.saturating_add(ms(15 * MINUTE)));
}

#[test]
fn a_device_joined_to_the_hotspot_keeps_setup_mode_open() {
    // Setup mode follows the same idle rule
    let mut world = World::new(boot(false, true), Some(card_with(&[(1, 64)])));
    world.start();
    world.run_for(ms(2_000));
    assert!(matches!(world.app.screen(), Screen::Setup { .. }));
    let started = web_started_at(&world);
    world.net_event(NetEvent::ApStations(1));
    world.run_until(started.saturating_add(ms(11 * MINUTE)));
    assert!(world.app.web().is_on(), "the phone is joined");
    assert!(world.sleeps.is_empty(), "no sleep while setup mode runs");
    world.net_event(NetEvent::ApStations(0));
    world.run_until(started.saturating_add(ms(15 * MINUTE + 1_000)));
    assert_eq!(
        world.app.web().state(),
        WebState::Off,
        "closed at minute 15"
    );
    assert_eq!(ended_at(&world), started.saturating_add(ms(15 * MINUTE)));
    assert_eq!(
        world.app.screen(),
        Screen::Home,
        "the setup screen gave way"
    );
}

#[test]
fn setup_mode_without_a_visitor_closes_and_the_device_then_sleeps() {
    let mut world = World::new(boot(false, true), Some(card_with(&[(1, 64)])));
    world.start();
    world.run_for(ms(2_000));
    let started = web_started_at(&world);
    world.run_until(started.saturating_add(P_WEB_IDLE).saturating_add(ms(1_000)));
    assert_eq!(world.app.web().state(), WebState::Off);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(world.net.radio(), Radio::Off);
    world.run_for(ms(P_SLEEP_LIST.get()));
    assert_eq!(world.sleeps.len(), 1);
}

#[test]
fn the_web_tick_measures_the_battery_and_ends_web_mode_below_the_floor() {
    let mut world = on_home();
    let started = web_started_at(&world);
    world.visit();
    world.run_until(started.saturating_add(ms(2 * MINUTE)).before());
    let ticks = world
        .effects
        .entries_snapshot()
        .into_iter()
        .filter(|e| e.item == Effect::MeasureBattery)
        .map(|e| e.at.get() - started.get())
        .collect::<Vec<_>>();
    assert_eq!(ticks, [30_000, 60_000, 90_000], "every K_WEB_TICK");
    // the cell sinks to 3.4 V: the smoothed level falls below 15 % within a few ticks
    world.battery.set_pin_mv(1_700);
    world.visit();
    let low = world.now();
    while world.app.web().state() == WebState::Home {
        world.run_for(ms(1_000));
        assert!(
            world.now().get() - low.get() < 5 * MINUTE,
            "the floor was never reached"
        );
    }
    let ticks = (world.now().get() - low.get()) / K_WEB_TICK.get();
    assert!(ticks > 1, "smoothing: one low reading is not enough");
    assert!(commands_since(&world, 0).contains(&NetCmd::Stop));
    assert_eq!(last_toast(&world), Some(ToastKind::WebClosedBatteryLow));
    world.run_for(ms(4_000));
    assert_eq!(world.app.web().state(), WebState::Off);
    assert_eq!(world.app.screen(), Screen::Home);
    world.run_for(P_TOAST);
    assert_eq!(last_toast(&world), None, "the toast goes after P_TOAST");
    assert_eq!(world.app.screen(), Screen::Home);
}

#[test]
fn the_floor_during_a_capture_ends_web_mode_with_the_icon_only() {
    let mut world = on_home();
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Recording);
    world.battery.set_pin_mv(1_760); // 3.52 V: 6 %, above the recording cut-off
    world.run_for(ms(5 * MINUTE));
    assert_eq!(world.app.web().state(), WebState::Off);
    assert_eq!(world.app.screen(), Screen::Recording, "the capture goes on");
    long(&mut world, Button::A);
    world.run_for(ms(1_000));
    open_new_memo(&mut world);
    assert_eq!(world.app.screen(), Screen::MemoDetail, "the new memo");
    assert_eq!(list_icon(&world), None);
}

#[test]
fn a_lost_connection_rejoins_within_the_window_or_ends_web_mode_without_a_hotspot() {
    let mut world = on_home();
    world.visit();
    world.net_event(NetEvent::Lost);
    world.run_for(ms(P_JOIN_TIMEOUT.get() - 1_000));
    world.net_event(NetEvent::Rejoined);
    world.run_for(ms(P_JOIN_TIMEOUT.get()));
    assert_eq!(world.app.web().state(), WebState::Home, "rejoined in time");
    let before = world.asked().len();
    let lost = world.now();
    world.net_event(NetEvent::Lost);
    world.run_for(ms(P_JOIN_TIMEOUT.get() + 1_000));
    assert_eq!(world.app.web().state(), WebState::Off);
    assert_eq!(commands_since(&world, before), [NetCmd::Stop], "no hotspot");
    assert_eq!(ended_at(&world).get(), lost.get() + P_JOIN_TIMEOUT.get());
    assert_eq!(list_icon(&world), None);
}

#[test]
fn a_radio_failure_ends_web_mode_while_the_capture_goes_on_and_keeps_its_file() {
    // A radio failure never stops a capture
    let mut world = on_home();
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Recording);
    world.run_for(ms(2_000));
    world.net_event(NetEvent::Stopped);
    world.run_for(ms(3_000));
    assert_eq!(world.app.web().state(), WebState::Off);
    assert_eq!(world.app.screen(), Screen::Recording);
    long(&mut world, Button::A);
    world.run_for(ms(1_000));
    open_new_memo(&mut world);
    assert_eq!(world.app.screen(), Screen::MemoDetail, "the new memo");
    assert_eq!(world.selected(), Some(4));
    let report = world.last_capture.expect("a capture ran");
    assert_eq!(report.overruns, 0);
    assert!(
        world
            .card()
            .contents(nota_core::card_path!("R0000004.WAV"))
            .is_some(),
        "kept"
    );
    assert_eq!(list_icon(&world), None);
}

#[test]
fn the_idle_audit_on_home_with_web_mode_has_only_the_idle_close_and_the_tick() {
    let mut world = on_home();
    world.server.transfers = 1; // a visitor all the time
    let frames = world.frames.len();
    let before = world.asked().len();
    world.run_for(ms(10 * MINUTE));
    let asked = &world.asked()[before..];
    let probes = count(&world, before, |e| *e == Effect::Store(StoreCmd::Probe));
    let ticks = count(&world, before, |e| *e == Effect::MeasureBattery);
    let queries = count(&world, before, |e| *e == Effect::QueryActivity);
    assert_eq!(
        probes + ticks + queries,
        asked.len(),
        "nothing else: {asked:?}"
    );
    assert_eq!(
        probes as u64,
        10 * MINUTE / K_CARD_POLL.get(),
        "the card poll"
    );
    assert_eq!(ticks as u64, 10 * MINUTE / K_WEB_TICK.get(), "the web tick");
    assert_eq!(
        queries as u64,
        10 * MINUTE / P_WEB_IDLE.get(),
        "one query per period"
    );
    assert_eq!(world.frames.len(), frames, "no redraw");
    assert!(world.sleeps.is_empty());
}

#[test]
fn the_idle_audit_on_home_without_web_mode_is_feature_001s() {
    let mut world = device(true, true);
    let before = world.asked().len();
    // Home came at 5 ms: up to its idle time only the card is probed
    world.run_until(P_SLEEP_LIST);
    let probes = count(&world, before, |e| *e == Effect::Store(StoreCmd::Probe));
    assert_eq!(probes, 3);
    assert_eq!(probes, world.asked().len() - before, "only the card probes");
    assert!(world.app.next_deadline().is_some());
    world.run_for(ms(1_000));
    assert_eq!(world.sleeps.len(), 1);
}

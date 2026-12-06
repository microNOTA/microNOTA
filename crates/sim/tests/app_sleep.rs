// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used)] // helpers of a test file, outside `#[test]` functions

//! Idle, sleep and the idle-work audit in virtual time: the real `App` on an in-memory card, the
//! fake ports, and the effect log that says what the device did while nobody touched it.

use nota_core::app::{AudioCmd, BootInfo, Effect, Screen, SleepReason, StoreCmd};
use nota_core::nav::Rail;
use nota_core::params::{K_CARD_POLL, P_LIST_TIME, P_SLEEP_LIST, P_SLEEP_PAUSED};
use nota_core::tz::UTC;
use nota_core::view::{PlayState, ViewModel};
use nota_core::{Button, ClockState, VolumeLevel};
use nota_sim::{card_with, home_network, ms, World};
use nota_storage::Persistence;

mod common;
use common::{chord_long, last_frame, long, short};

/// The bytes of a recording of `secs` seconds (16 kHz, mono, 16 bit).
fn recording_bytes(secs: u64) -> u64 {
    secs * 16_000 * 2
}

fn boot() -> BootInfo {
    BootInfo {
        clock: ClockState::Set,
        sync_allowed: false,
        networks: home_network(),
        wake: nota_core::app::Wake::PowerOn,
        tz: UTC,
        volume: VolumeLevel::DEFAULT,
        // the tutorial of the first boot has its own scenario (app_map)
        ui_settings: nota_core::settings::UiSettings {
            tutorial_seen: true,
            ..nota_core::settings::UiSettings::DEFAULT
        },
        wake_press: Vec::new(),
        supported: true,
    }
}

/// A device that shows Home with three recordings of half a minute each.
fn ready() -> World {
    let card = card_with(&[
        (1, recording_bytes(30)),
        (2, recording_bytes(30)),
        (3, recording_bytes(30)),
    ]);
    let mut world = World::new(boot(), Some(card));
    world.start();
    world.run_for(ms(1_000));
    assert_eq!(world.app.screen(), Screen::Home);
    world
}

/// The Memos screen through the Menu: B long on Home, then B long on the `Memos` row.
fn open_memos(world: &mut World) {
    long(world, Button::B);
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::Memos);
}

/// The detail of the selected memo (stopped), opened from the list.
fn open_detail(world: &mut World) {
    open_memos(world);
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert_eq!(play_state(world), PlayState::Stopped);
}

fn play_state(world: &World) -> PlayState {
    match last_frame(world) {
        ViewModel::MemoDetail(view) => view.play,
        other => panic!("not the memo detail: {other:?}"),
    }
}

#[test]
fn an_idle_home_only_probes_the_card_and_sleeps() {
    let mut world = ready();
    let frames = world.frames.len();
    let effects = world.asked().len();
    let samples = world.battery.samples_taken();

    // 18 s of nothing: the card is probed every K_CARD_POLL and nothing else happens (Home has
    // no rail to collapse)
    world.run_for(ms(18_000));
    assert_eq!(
        world.asked()[effects..],
        [
            Effect::Store(StoreCmd::Probe),
            Effect::Store(StoreCmd::Probe),
            Effect::Store(StoreCmd::Probe),
        ],
        "only the permitted card probes"
    );
    assert_eq!(world.frames.len(), frames, "the display is not refreshed");
    assert_eq!(
        world.battery.samples_taken(),
        samples,
        "the battery is measured only when a screen is drawn"
    );
    assert_eq!(world.sleeps.len(), 0, "the device is still awake");

    // the idle time runs out: the Standby frame is drawn and the device sleeps
    world.run_for(ms(4_000));
    assert_eq!(
        world.asked()[effects..][3..],
        [
            Effect::SetAlarm(None),
            Effect::Render,
            Effect::EnterDeepSleep(SleepReason::Idle)
        ],
        "the alarm (none: no reminder), the Standby frame, then the sleep"
    );
    assert_eq!(world.frames.len(), frames + 1, "only the Standby frame");
    assert!(
        matches!(world.frames.items().last(), Some(ViewModel::Standby(_))),
        "the frame that stays says the device sleeps"
    );
    assert_eq!(world.sleeps.len(), 1, "exactly one sleep");
    assert_eq!(world.sleeps[0].1, SleepReason::Idle);
    assert_eq!(world.app.screen(), Screen::Standby);
}

#[test]
fn an_idle_memo_list_probes_the_card_collapses_its_rail_once_and_sleeps() {
    let mut world = ready();
    open_memos(&mut world);
    assert_eq!(world.app.rail(), Rail::Expanded);
    let effects = world.asked().len();
    let frames = world.frames.len();

    world.run_for(ms(25_000));
    assert_eq!(
        world.asked()[effects..],
        [
            Effect::Render,
            Effect::Store(StoreCmd::Probe),
            Effect::Store(StoreCmd::Probe),
            Effect::Store(StoreCmd::Probe),
            Effect::SetAlarm(None),
            Effect::Render,
            Effect::EnterDeepSleep(SleepReason::Idle),
        ],
        "the rail collapses once, the card is probed, then the alarm (none), the Standby frame and the sleep"
    );
    assert_eq!(world.frames.len(), frames + 2);
    let frames = world.frames.items();
    assert!(
        matches!(&frames[frames.len() - 2], ViewModel::Memos(v) if v.rail == Rail::Slim),
        "the collapse was drawn on the list"
    );
    assert!(matches!(frames.last(), Some(ViewModel::Standby(_))));
    assert_eq!(world.sleeps.len(), 1, "exactly one sleep");
    assert_eq!(world.sleeps[0].1, SleepReason::Idle);
    assert_eq!(world.app.screen(), Screen::Standby);
}

#[test]
fn an_idle_settings_screen_collapses_its_rail_once_never_probes_and_sleeps() {
    let mut world = ready();
    chord_long(&mut world);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    assert_eq!(world.app.rail(), Rail::Expanded);
    let effects = world.asked().len();
    let frames = world.frames.len();

    world.run_for(ms(25_000));
    assert_eq!(
        world.asked()[effects..],
        [
            Effect::Render,
            Effect::SetAlarm(None),
            Effect::Render,
            Effect::EnterDeepSleep(SleepReason::Idle),
        ],
        "the rail collapses once, no card probe, then the Standby frame and the sleep"
    );
    assert_eq!(world.frames.len(), frames + 2);
    let frames = world.frames.items();
    assert!(
        matches!(&frames[frames.len() - 2], ViewModel::Settings(v) if v.rail == Rail::Slim),
        "the collapse was drawn on Settings"
    );
    assert!(matches!(frames.last(), Some(ViewModel::Standby(_))));
    assert_eq!(world.sleeps.len(), 1, "exactly one sleep");
    assert_eq!(world.app.screen(), Screen::Standby);
}

/// The navigation screens the idle audit walks, each with the way there from Home.
/// How a scenario gets from Home to a screen.
type Way = fn(&mut World);

fn navigation_screens() -> Vec<(Screen, Way)> {
    let mut screens: Vec<(Screen, Way)> = vec![
        (Screen::Home, |_| {}),
        (Screen::Menu, |world| long(world, Button::B)),
        (Screen::Memos, open_memos),
        (Screen::MemoDetail, open_detail),
        (Screen::SETTINGS, chord_long),
    ];
    // the default shortcuts, and the Menu's fourth row
    screens.extend::<[(Screen, Way); 3]>([
        (Screen::Tasks, |world| short(world, Button::A)),
        (Screen::Calendar, |world| short(world, Button::B)),
        (Screen::Projects, |world| {
            long(world, Button::B);
            for _ in 0..3 {
                short(world, Button::B);
            }
            long(world, Button::B);
        }),
    ]);
    screens
}

/// On every navigation screen an untouched device does the same little: one rail collapse (not on
/// Home), the card probes only on Home and Memos, the Standby frame and one sleep, and nothing
/// else.
#[test]
fn every_navigation_screen_idles_with_one_collapse_the_permitted_probes_and_one_sleep() {
    for (screen, reach) in navigation_screens() {
        let mut world = ready();
        reach(&mut world);
        assert_eq!(world.app.screen(), screen, "the way to {screen:?}");
        // a screen without a B gesture starts slim and never collapses
        let bless = !world.app.labels().has_b();
        let want = if bless { Rail::Slim } else { Rail::Expanded };
        assert_eq!(world.app.rail(), want, "{screen:?}");
        let rail = screen != Screen::Home && !bless; // every other rail collapses
        let effects = world.asked().len();
        let frames = world.frames.len();

        world.run_for(ms(P_SLEEP_LIST.get() + 5_000));
        let asked = world.asked().split_off(effects);
        let renders = asked.iter().filter(|e| **e == Effect::Render).count();
        let probes = asked
            .iter()
            .filter(|e| **e == Effect::Store(StoreCmd::Probe))
            .count();
        let probing = matches!(screen, Screen::Home | Screen::Memos);
        assert_eq!(
            renders,
            usize::from(rail) + 1,
            "{screen:?}: collapse and Standby: {asked:?}"
        );
        assert_eq!(
            probes,
            if probing { 3 } else { 0 },
            "{screen:?}: card probes: {asked:?}"
        );
        let alarms = asked
            .iter()
            .filter(|e| **e == Effect::SetAlarm(None))
            .count();
        assert_eq!(
            alarms, 1,
            "{screen:?}: the one hand-over, no reminder: {asked:?}"
        );
        assert_eq!(
            asked.len(),
            renders + probes + alarms + 1,
            "{screen:?}: nothing but those and the sleep: {asked:?}"
        );
        assert_eq!(
            asked.last(),
            Some(&Effect::EnterDeepSleep(SleepReason::Idle)),
            "{screen:?}"
        );
        assert_eq!(world.frames.len(), frames + renders, "{screen:?}: frames");
        assert_eq!(world.sleeps.len(), 1, "{screen:?}: exactly one sleep");
        assert_eq!(world.app.screen(), Screen::Standby);
    }
}

#[test]
fn the_card_probes_keep_their_spacing() {
    let mut world = ready();
    world.run_for(ms(18_000));
    let probes: Vec<u64> = world
        .effects
        .entries_snapshot()
        .iter()
        .filter(|e| matches!(e.item, Effect::Store(StoreCmd::Probe)))
        .map(|e| e.at.get())
        .collect();
    assert_eq!(probes.len(), 3, "{probes:?}");
    let gaps: Vec<u64> = probes.windows(2).map(|w| w[1] - w[0]).collect();
    assert!(
        gaps.iter().all(|&g| g == K_CARD_POLL.get()),
        "the probes are K_CARD_POLL apart: {probes:?}"
    );
}

#[test]
fn the_device_sleeps_on_standby_and_wakes_to_home() {
    let mut world = ready();
    world.run_for(ms(P_SLEEP_LIST.get() + 1_000));
    assert_eq!(world.sleeps.len(), 1, "the device slept");
    assert_eq!(world.app.screen(), Screen::Standby);

    // button A wakes the device: a full boot that shows Home quickly
    let mut woken = world.wake(Persistence::Synced);
    woken.start();
    woken.run_for(ms(1_000));
    assert_eq!(woken.app.screen(), Screen::Home);
    let first = woken.frames.entries_snapshot().remove(0);
    assert!(matches!(first.item, ViewModel::Home(_)));
    assert!(
        first.at.get() <= P_LIST_TIME.get(),
        "Home is visible within P_LIST_TIME ({} ms)",
        first.at.get()
    );

    // the press that woke the device does nothing else: a long A would start a recording
    let frames = woken.frames.len();
    long(&mut woken, Button::A);
    assert_eq!(
        woken.app.screen(),
        Screen::Home,
        "the wake press did not act"
    );
    assert_eq!(woken.frames.len(), frames, "nothing was drawn");
    assert_eq!(woken.sleeps.len(), 0, "the device is awake");

    // the next press acts as usual
    long(&mut woken, Button::A);
    assert_eq!(woken.app.screen(), Screen::Recording);
}

#[test]
fn a_paused_playback_sleeps_after_p_sleep_paused() {
    let mut world = ready();
    // play the selected recording and pause it
    open_detail(&mut world);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert_eq!(play_state(&world), PlayState::Playing);
    long(&mut world, Button::B);
    assert_eq!(play_state(&world), PlayState::Paused);
    let stops = world.speaker_state().stops;

    // the paused playback sleeps after P_SLEEP_PAUSED, the audio is closed first
    world.run_for(ms(P_SLEEP_PAUSED.get() + 1_000));
    assert_eq!(world.sleeps.len(), 1, "the device slept");
    assert_eq!(world.sleeps[0].1, SleepReason::Idle);
    // the pause closed the output; the stop before the sleep closes nothing again
    assert!(!world.speaker_state().open, "the output is closed");
    assert_eq!(world.speaker_state().stops, stops);
    let asked = world.asked();
    let stop = asked
        .iter()
        .position(|e| *e == Effect::Audio(AudioCmd::Stop))
        .expect("the audio is stopped");
    let sleep = asked
        .iter()
        .position(|e| matches!(e, Effect::EnterDeepSleep(_)))
        .expect("the device sleeps");
    assert!(stop < sleep, "the audio is stopped before the sleep");
    assert_eq!(world.app.screen(), Screen::Standby);
}

#[test]
fn a_stopped_detail_sleeps_after_the_list_time_without_touching_the_audio() {
    let mut world = ready();
    open_detail(&mut world);
    world.run_for(ms(P_SLEEP_LIST.get() + 1_000));
    assert_eq!(world.sleeps.len(), 1, "the device slept");
    assert_eq!(world.app.screen(), Screen::Standby);
    assert!(
        !world.asked().contains(&Effect::Audio(AudioCmd::Stop)),
        "the audio was never open"
    );
}

#[test]
fn a_capture_never_sleeps() {
    let mut world = ready();
    // a long A starts a recording
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Recording);
    world.run_for(ms(60_000));
    assert_eq!(world.app.screen(), Screen::Recording);
    assert_eq!(
        world.sleeps.len(),
        0,
        "the device never sleeps while it records"
    );
}

#[test]
fn a_playback_never_sleeps() {
    let mut world = ready();
    open_detail(&mut world);
    long(&mut world, Button::B);
    assert_eq!(play_state(&world), PlayState::Playing);
    // the file is longer than this
    world.run_for(ms(10_000));
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert_eq!(play_state(&world), PlayState::Playing);
    assert_eq!(
        world.sleeps.len(),
        0,
        "the device never sleeps while it plays"
    );
}

#[test]
fn a_sleep_that_was_refused_is_tried_again() {
    let mut world = ready();
    // the wake button is held: the device stays awake
    world.power.set_a_held(true);
    world.run_for(ms(P_SLEEP_LIST.get() + 1_000));
    assert_eq!(world.power.refusals(), 1, "the sleep was refused");
    assert_eq!(world.sleeps.len(), 0, "the device did not sleep");
    assert_eq!(world.app.screen(), Screen::Home);

    // the button is released: the device sleeps at the next try
    world.power.set_a_held(false);
    world.run_for(ms(3_000));
    assert_eq!(world.sleeps.len(), 1, "the device slept at the next try");
    assert_eq!(world.sleeps[0].1, SleepReason::Idle);
}

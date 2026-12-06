// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sleep sequence and policy: Standby is the last frame, a press cancels it, a refused sleep is retried.

use super::navigation::{collect, delete_from_detail, open_detail, recording};
use super::*;
use crate::nav::Rail;
use crate::params::{K_SLEEP_RETRY, P_SLEEP_LIST, P_SLEEP_PAUSED};
use crate::refresh::Change;
use crate::settings::UiSettings;

fn sleeps(rig: &Rig) -> usize {
    rig.effects
        .iter()
        .filter(|e| matches!(e, Effect::EnterDeepSleep(_)))
        .count()
}

fn position(fx: &[Effect], wanted: impl Fn(&Effect) -> bool) -> Option<usize> {
    fx.iter().position(wanted)
}

/// The effects without the card probes the idle time of Home and Memos passes.
fn without_probes(fx: Vec<Effect>) -> Vec<Effect> {
    fx.into_iter()
        .filter(|e| *e != Effect::Store(StoreCmd::Probe))
        .collect()
}

fn idle_deadline(rig: &Rig) -> Option<Millis> {
    rig.app.timers.get(Timer::Idle)
}

/// Memos, the detail of memo 3 open and stopped (B long at 3 000 ms asks the store at 3 500,
/// the answer comes at 4 000 ms).
fn detail() -> Rig {
    let mut rig = Rig::on_memos(3, 1_000);
    rig.hold(Button::B, 3_000);
    rig.store(
        4_000,
        StoreEvent::PlaybackReady {
            id: id(3),
            duration_secs: 20,
        },
    );
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    rig
}

/// As [`detail`], playing since the audio answered at 5 600 ms.
fn playing() -> Rig {
    let mut rig = detail();
    let fx = rig.hold(Button::B, 5_000);
    assert!(fx
        .iter()
        .any(|e| matches!(e, Effect::Audio(AudioCmd::StartPlayback { .. }))));
    rig.audio(5_600, AudioEvent::PlaybackStarted);
    rig
}

// --- Standby ---------------------------------------------------------------------------------

#[test]
fn home_sleeps_after_the_idle_time_with_the_standby_frame() {
    let mut rig = Rig::with_list(3, 1_000);
    let fx = collect(&mut rig, 1_000 + P_SLEEP_LIST.get());
    assert_eq!(
        without_probes(fx),
        [Effect::Render, Effect::EnterDeepSleep(SleepReason::Idle)],
        "the frame and the sleep in one step"
    );
    assert_eq!(rig.app.screen(), Screen::Standby);
    assert!(matches!(rig.view(), ViewModel::Standby(_)));
    assert_eq!(rig.app.next_deadline(), None, "Standby arms nothing");
}

#[test]
fn the_standby_frame_is_drawn_before_the_device_sleeps() {
    let mut rig = Rig::with_list(3, 1_000);
    let fx = collect(&mut rig, 1_000 + P_SLEEP_LIST.get());
    let frame = position(&fx, |e| *e == Effect::Render).expect("the frame is drawn");
    let sleep =
        position(&fx, |e| matches!(e, Effect::EnterDeepSleep(_))).expect("the device sleeps");
    assert!(frame < sleep, "the frame comes first");
}

#[test]
fn the_standby_frame_needs_a_full_refresh_and_a_new_screen_or_a_tick_redraw_does_not() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.app.take_change();
    rig.long(Button::B, 1_500);
    assert_eq!(rig.app.screen(), Screen::Menu);
    assert_eq!(
        rig.app.take_change(),
        Change::NONE,
        "Menu is a new screen but a partial refresh"
    );
    let end = rig.app.entered.get() + 3_000;
    collect(&mut rig, end);
    assert_eq!(
        rig.app.take_change(),
        Change::NONE,
        "the rail collapse is a partial refresh"
    );
    let idle = idle_deadline(&rig).expect("armed");
    collect(&mut rig, idle.get());
    assert_eq!(rig.app.screen(), Screen::Standby);
    assert_eq!(rig.app.take_change(), Change { full: true });
}

#[test]
fn arriving_at_home_every_time_asks_for_a_full_refresh_and_leaving_it_does_not() {
    let mut rig = Rig::with_list(3, 1_000);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(
        rig.app.take_change(),
        Change { full: true },
        "Home is entered"
    );
    assert_eq!(
        rig.app.take_change(),
        Change::NONE,
        "asking twice changes nothing"
    );
    rig.long(Button::B, 1_500);
    assert_eq!(rig.app.screen(), Screen::Menu);
    assert_eq!(
        rig.app.take_change(),
        Change::NONE,
        "leaving Home is a partial"
    );
    rig.chord_short(2_500);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(
        rig.app.take_change(),
        Change { full: true },
        "and back again"
    );
}

#[test]
fn every_press_moves_the_sleep_back() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.long(Button::B, 15_000);
    rig.long(Button::A, 16_000);
    rig.advance_to(1_000 + P_SLEEP_LIST.get() + 1);
    assert_eq!(
        rig.app.screen(),
        Screen::Home,
        "not yet: the press at 15 s moved it"
    );
    rig.advance_to(16_000 + P_SLEEP_LIST.get() + 700);
    assert_eq!(rig.app.screen(), Screen::Standby);
}

#[test]
fn a_press_on_standby_cancels_the_sleep_and_goes_home() {
    let mut rig = Rig::on_memos(3, 1_000);
    let idle = idle_deadline(&rig).expect("armed");
    collect(&mut rig, idle.get());
    assert_eq!(rig.app.screen(), Screen::Standby);
    assert_eq!(sleeps(&rig), 1);
    let before = rig.effects.len();
    rig.short(Button::B, idle.get() + 200);
    let fx = &rig.effects[before..];
    assert!(fx.contains(&Effect::CancelSleep));
    // the path is forgotten: Home, where the press then acts as a shortcut (Calendar by default)
    assert_eq!(rig.app.path().places()[0].screen, Screen::Home);
    assert!(!rig
        .app
        .path()
        .places()
        .iter()
        .any(|p| p.screen == Screen::Memos));
    assert_eq!(rig.app.rail(), Rail::Expanded);
}

#[test]
fn the_press_that_cancels_the_sleep_still_acts() {
    let mut rig = Rig::with_list(3, 1_000);
    collect(&mut rig, 1_000 + P_SLEEP_LIST.get());
    assert_eq!(rig.app.screen(), Screen::Standby);
    let before = rig.effects.len();
    rig.long(Button::B, 21_200);
    assert!(rig.effects[before..].contains(&Effect::CancelSleep));
    assert_eq!(
        rig.app.screen(),
        Screen::Menu,
        "the long B acted on the Home it woke"
    );
}

#[test]
fn a_refused_sleep_returns_home_and_tries_again_later() {
    let mut rig = Rig::with_list(3, 1_000);
    let slept = 1_000 + P_SLEEP_LIST.get();
    rig.advance_to(slept);
    assert_eq!(rig.app.screen(), Screen::Standby);
    let fx = rig.send(slept + 10, Event::SleepRefused);
    assert_eq!(fx, [Effect::Render]);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(
        idle_deadline(&rig),
        Some(at(slept + 10).saturating_add(K_SLEEP_RETRY))
    );
    let fx = collect(&mut rig, slept + 10 + K_SLEEP_RETRY.get());
    assert!(fx.contains(&Effect::EnterDeepSleep(SleepReason::Idle)));
    assert_eq!(rig.app.screen(), Screen::Standby);
}

// --- unsupported hardware -----------------------------------------------------------------------

fn unsupported() -> Rig {
    Rig::new(BootInfo {
        supported: false,
        ..boot()
    })
}

#[test]
fn unsupported_hardware_renders_once_and_sleeps_with_no_timeout() {
    let mut rig = unsupported();
    let fx = rig.start(0);
    assert_eq!(
        fx,
        [
            Effect::Render,
            Effect::EnterDeepSleep(SleepReason::Unsupported)
        ]
    );
    assert_eq!(rig.view(), ViewModel::Unsupported);
    assert_eq!(rig.app.next_deadline(), None);
    rig.press(Button::A, 1_000, 1_100);
    rig.press(Button::B, 2_000, 3_000);
    rig.chord_short(4_000);
    rig.chord_long(5_000);
    rig.advance_to(3_600_000);
    assert_eq!(rig.view(), ViewModel::Unsupported);
    assert_eq!(Rig::renders(&rig.effects), 1);
    assert_eq!(sleeps(&rig), 1);
}

#[test]
fn unsupported_hardware_tries_the_sleep_again_when_the_wake_button_was_held() {
    let mut rig = unsupported();
    rig.start(0);
    let fx = rig.send(10, Event::SleepRefused);
    assert!(fx.is_empty(), "the screen stays as it is: {fx:?}");
    assert_eq!(rig.view(), ViewModel::Unsupported);
    let fx = collect(&mut rig, 10 + K_SLEEP_RETRY.get());
    assert_eq!(fx, [Effect::EnterDeepSleep(SleepReason::Unsupported)]);
    assert_eq!(Rig::renders(&rig.effects), 1, "the screen is drawn once");
    assert_eq!(rig.app.next_deadline(), None, "nothing else is armed");
}

// --- the policy: where the device sleeps ----------------------------------------------------------

#[test]
fn home_menu_memos_and_settings_sleep_after_the_stored_time() {
    let mut home = Rig::with_list(3, 1_000);
    let mut menu = Rig::with_list(3, 1_000);
    menu.long(Button::B, 1_500);
    let mut memos = Rig::on_memos(3, 1_000);
    let mut settings = Rig::with_list(3, 1_000);
    settings.chord_long(1_500);
    for (name, rig) in [
        ("Home", &mut home),
        ("Menu", &mut menu),
        ("Memos", &mut memos),
        ("Settings", &mut settings),
    ] {
        let idle = rig.app.entered.saturating_add(P_SLEEP_LIST);
        assert_eq!(idle_deadline(rig), Some(idle), "{name}");
        rig.advance_to(idle.get() - 1);
        assert_ne!(rig.app.screen(), Screen::Standby, "{name}");
        rig.advance_to(idle.get());
        assert_eq!(rig.app.screen(), Screen::Standby, "{name}");
    }
}

#[test]
fn the_sleep_setting_sets_the_idle_time() {
    let mut rig = Rig::new(BootInfo {
        ui_settings: UiSettings {
            sleep: Millis::from_secs(10),
            ..boot().ui_settings
        },
        ..boot()
    });
    rig.start(0);
    rig.load(1_000, 3);
    rig.advance_to(10_999);
    assert_eq!(rig.app.screen(), Screen::Home);
    rig.advance_to(11_000);
    assert_eq!(rig.app.screen(), Screen::Standby);
}

#[test]
fn a_stopped_detail_sleeps_after_the_list_time_without_stopping_audio() {
    let mut rig = detail();
    let idle = rig.app.entered.saturating_add(P_SLEEP_LIST);
    assert_eq!(idle_deadline(&rig), Some(idle));
    let fx = collect(&mut rig, idle.get());
    assert!(fx.contains(&Effect::EnterDeepSleep(SleepReason::Idle)));
    assert!(!fx.contains(&Effect::Audio(AudioCmd::Stop)), "none is open");
}

#[test]
fn a_paused_playback_waits_p_sleep_paused_and_closes_the_audio_first() {
    let mut rig = playing();
    assert_eq!(idle_deadline(&rig), None, "playing never sleeps");
    rig.long(Button::B, 7_000);
    let deadline = idle_deadline(&rig).expect("the idle deadline");
    assert!(
        deadline.get() >= 7_000 + P_SLEEP_PAUSED.get(),
        "a paused playback sleeps after P_SLEEP_PAUSED, not the list time"
    );
    let fx = collect(&mut rig, deadline.get());
    let stop = position(&fx, |e| *e == Effect::Audio(AudioCmd::Stop)).expect("the audio stops");
    let sleep =
        position(&fx, |e| matches!(e, Effect::EnterDeepSleep(_))).expect("the device sleeps");
    assert!(stop < sleep, "the audio is closed first");
}

#[test]
fn a_playing_recording_never_sleeps() {
    let mut rig = playing();
    rig.advance_to(200_000);
    assert_eq!(sleeps(&rig), 0, "the device never sleeps while it plays");
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
}

#[test]
fn a_capture_never_sleeps() {
    let mut rig = recording();
    rig.advance_to(200_000);
    assert_eq!(sleeps(&rig), 0, "the device never sleeps while it records");
    assert_eq!(rig.app.screen(), Screen::Recording);
}

#[test]
fn the_delete_dialog_does_not_sleep_and_the_idle_time_restarts_when_it_times_out() {
    let mut rig = Rig::on_memos(3, 1_000);
    open_detail(&mut rig, 3_000);
    let at = rig.now.get() + 500;
    delete_from_detail(&mut rig, at);
    assert_eq!(idle_deadline(&rig), None);
    let opened = rig.app.entered.get();
    rig.advance_to(opened + 9_999);
    assert!(matches!(rig.app.screen(), Screen::Dialog { .. }));
    assert_eq!(sleeps(&rig), 0);
    rig.advance_to(opened + 10_000);
    assert_eq!(rig.app.screen(), Screen::MemoDetail, "no answer is a NO");
    assert_eq!(sleeps(&rig), 0);
    rig.advance_to(opened + 10_000 + P_SLEEP_LIST.get());
    assert_eq!(rig.app.screen(), Screen::Standby);
}

#[test]
fn nothing_sleeps_while_web_mode_runs_and_the_idle_time_restarts_when_it_ends() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.chord_short(2_000);
    assert!(rig.app.web().is_on());
    rig.advance_to(120_000);
    assert_eq!(sleeps(&rig), 0, "web mode keeps the device awake");
    // the WEB UI row of Settings stops it (the joining screen has no STOP)
    rig.chord_long(120_000);
    assert_eq!(
        rig.app.screen(),
        Screen::Home,
        "the long chord leaves it running"
    );
    rig.chord_long(121_500);
    rig.short(Button::B, 122_500);
    rig.short(Button::B, 122_800);
    rig.long(Button::B, 123_300);
    assert!(rig.effects.contains(&Effect::Net(NetCmd::Stop)));
    rig.send(124_500, Event::Net(NetEvent::Stopped));
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
    rig.advance_to(124_500 + P_SLEEP_LIST.get());
    assert_eq!(rig.app.screen(), Screen::Standby);
}

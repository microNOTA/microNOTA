// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The recording flow: a long A starts a capture, a long A stops it, and the device returns to
//! the screen the capture was started from.

use super::*;
use crate::params::{
    max_rec_samples, ToneKind, K_BAND_BARS, P_HOLD, P_MAX_REC, P_REC_TICK, P_TOAST,
};
use crate::recording::CaptureEnd;
use crate::view::{MemoCount, RecordingView, ToastKind, BAR_MAX};
use crate::web::{NetCmd, NetEvent};

const STARTED_AT: i64 = 1_760_000_123;

/// When the audio reports the capture started in [`recording`].
const BEGAN: u64 = 2_950;

fn capture_ready() -> StoreEvent {
    StoreEvent::CaptureReady {
        id: id(4),
        started_at: Some(UnixSecs::new(STARTED_AT)),
        free_bytes: 1 << 30,
    }
}

fn finished(end: CaptureEnd, kept: bool, samples: u64) -> Event {
    Event::Audio(AudioEvent::CaptureFinished {
        id: id(4),
        samples,
        end,
        kept,
    })
}

fn recording_view(rig: &Rig) -> RecordingView {
    match rig.app.view() {
        ViewModel::Recording(v) => v,
        other => panic!("expected the recording screen, got {other:?}"),
    }
}

fn effects_after(rig: &mut Rig, f: impl FnOnce(&mut Rig)) -> Vec<Effect> {
    let before = rig.effects.len();
    f(rig);
    rig.effects[before..].to_vec()
}

fn settle_list(rig: &mut Rig, t: u64, newest: u32) {
    let ids: Vec<_> = (1..=newest).rev().map(id).collect();
    rig.store(t, StoreEvent::ListLoaded { ids });
    rig.deliver_meta(t + 5);
}

/// The list of a kept recording comes back: Home is drawn with the new memo selected, nothing opens
/// by itself.
fn settle_new_memo(rig: &mut Rig, t: u64, newest: u32) {
    settle_list(rig, t, newest);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.selected(), Some(newest));
    assert!(!rig
        .effects
        .iter()
        .any(|e| matches!(e, Effect::Store(StoreCmd::OpenPlayback(_)))));
}

fn sleeps(rig: &Rig) -> usize {
    rig.effects
        .iter()
        .filter(|e| matches!(e, Effect::EnterDeepSleep(_)))
        .count()
}

/// A long A at `t` on the screen the rig shows: the store is ready 150 ms after the hold fired
/// and the audio has started 100 ms later. Returns the time `Recording` was entered.
fn start_at(rig: &mut Rig, t: u64) -> u64 {
    rig.long(Button::A, t);
    rig.store(t + 850, capture_ready());
    rig.audio(t + 950, AudioEvent::CaptureStarted);
    t + 950
}

/// The list of three recordings on Home, a capture started there by a long A at 2 000 ms.
fn recording() -> Rig {
    let mut rig = Rig::with_list(3, 1_000);
    assert_eq!(start_at(&mut rig, 2_000), BEGAN);
    rig
}

// --- starting -------------------------------------------------------------------------------

#[test]
fn a_long_a_on_home_asks_the_store_to_begin_a_capture() {
    let mut rig = Rig::with_list(3, 1_000);
    let fx = effects_after(&mut rig, |rig| {
        rig.send(2_000, Event::Level(Button::A, Level::Pressed));
        rig.advance_to(2_000 + P_HOLD.get());
    });
    assert_eq!(fx, [Effect::Store(StoreCmd::BeginCapture)]);
    assert_eq!(rig.app.screen(), Screen::RecStarting);
    assert!(rig.app.timers.armed.is_empty(), "RecStarting arms nothing");
    assert_eq!(
        rig.app.path().depth(),
        1,
        "an overlay leaves the path alone"
    );
}

#[test]
fn an_empty_list_can_record_too() {
    let mut rig = Rig::with_list(0, 1_000);
    let fx = rig.long(Button::A, 2_000);
    assert!(has(&fx, &Effect::Store(StoreCmd::BeginCapture)));
}

#[test]
fn the_battery_reading_follows_the_samples() {
    let mut rig = Rig::with_list(3, 1_000);
    assert!(rig.app.battery().is_none());
    // the samples are the ADC pin's, the cell is twice that
    rig.send(1_500, Event::BatterySamples(vec![2_000; 21]));
    assert_eq!(rig.app.battery().millivolts(), Some(4_000));
}

#[test]
fn below_the_cutoff_a_capture_is_refused_with_the_battery_toast() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.send(1_500, Event::BatterySamples(vec![1_700; 21]));
    let fx = rig.long(Button::A, 2_000);
    assert!(!has(&fx, &Effect::Store(StoreCmd::BeginCapture)));
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.app.toast(), Some(&ToastKind::BatteryLow));
    assert_eq!(Rig::renders(&fx), 1);
    assert_eq!(
        sleeps(&rig),
        0,
        "this toast does not put the device to sleep"
    );

    // a battery above the cutoff records
    let mut rig = Rig::with_list(3, 1_000);
    rig.send(1_500, Event::BatterySamples(vec![1_800; 21]));
    let fx = rig.long(Button::A, 2_000);
    assert!(has(&fx, &Effect::Store(StoreCmd::BeginCapture)));
}

#[test]
fn without_a_card_a_long_a_shows_the_toast_and_does_not_begin_a_capture() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.store(1_500, StoreEvent::CardLost);
    let fx = rig.long(Button::A, 2_000);
    assert!(!has(&fx, &Effect::Store(StoreCmd::BeginCapture)));
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.app.toast(), Some(&ToastKind::NoCard));
}

#[test]
fn a_ready_file_starts_the_audio_and_draws_the_recording_screen_at_zero() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.send(2_000, Event::Level(Button::A, Level::Pressed));
    rig.advance_to(2_000 + P_HOLD.get());
    let fx = rig.store(2_600, capture_ready());
    assert_eq!(
        fx,
        [
            Effect::Audio(AudioCmd::StartCapture { id: id(4) }),
            Effect::Render
        ]
    );
    assert_eq!(rig.app.screen(), Screen::RecStarting);
    let view = recording_view(&rig);
    assert_eq!(view.elapsed_secs, 0);
    assert_eq!(view.id, id(4));
    assert_eq!(
        rig.app.rec.and_then(|rec| rec.started_at),
        Some(UnixSecs::new(STARTED_AT))
    );
}

#[test]
fn the_screen_becomes_recording_when_samples_are_kept_and_only_the_tick_is_armed() {
    let rig = recording();
    assert_eq!(rig.app.screen(), Screen::Recording);
    let armed: Vec<_> = rig.app.timers.armed.iter().map(|&(t, _)| t).collect();
    assert_eq!(
        armed,
        [Timer::RecTick],
        "no sleep, no card poll while recording"
    );
    assert_eq!(
        rig.app.next_deadline().map(Millis::get),
        Some(BEGAN + P_REC_TICK.get())
    );
}

#[test]
fn the_timer_never_runs_past_the_limit_while_the_end_of_the_capture_is_on_its_way() {
    let mut rig = recording();
    rig.advance_to(BEGAN + P_MAX_REC.get() - P_REC_TICK.get());
    assert_eq!(recording_view(&rig).elapsed_secs, 3_598);
    rig.advance_to(BEGAN + P_MAX_REC.get() + 700);
    assert_eq!(recording_view(&rig).elapsed_secs, 3_599);
    rig.advance_to(BEGAN + P_MAX_REC.get() + 5 * P_REC_TICK.get());
    assert_eq!(recording_view(&rig).elapsed_secs, 3_599, "59:59 at most");
}

#[test]
fn the_tick_redraws_every_rec_tick_without_drifting() {
    let mut rig = recording();
    let tick_secs = P_REC_TICK.get() / 1000;
    for k in 1..=3u64 {
        let fx = effects_after(&mut rig, |rig| rig.advance_to(BEGAN + k * P_REC_TICK.get()));
        assert_eq!(fx, [Effect::Render], "tick {k}");
        assert_eq!(recording_view(&rig).elapsed_secs, k * tick_secs);
    }
    let late = effects_after(&mut rig, |rig| {
        rig.send(BEGAN + 4 * P_REC_TICK.get() + 700, Event::Tick);
    });
    assert_eq!(Rig::renders(&late), 1);
    assert_eq!(
        rig.app.next_deadline().map(Millis::get),
        Some(BEGAN + 5 * P_REC_TICK.get()),
        "a late tick does not shift the next one"
    );
}

// --- the presses of the recording screen ------------------------------------------------------

#[test]
fn a_short_a_on_the_recording_screen_never_stops_it_and_draws_nothing_by_itself() {
    let mut rig = recording();
    let mut fx = rig.press(Button::A, 3_100, 3_200);
    fx.extend(rig.press(Button::A, 3_400, 3_500));
    fx.extend(rig.press(Button::A, 3_600, 3_700));
    assert!(fx.is_empty(), "nothing is drawn or marked: {fx:?}");
    assert_eq!(rig.app.screen(), Screen::Recording);
}

#[test]
fn b_and_the_chords_do_nothing_while_recording() {
    let mut rig = recording();
    // every gesture ends before the next tick (3 950, 4 950, ...), so only what a press causes shows
    let mut fx = rig.press(Button::B, 3_100, 3_200);
    fx.extend(rig.press(Button::B, 4_000, 4_700));
    fx.extend(rig.press(Button::B, 5_000, 5_050));
    fx.extend(rig.press(Button::B, 5_150, 5_200));
    fx.extend(rig.chord_short(6_000));
    fx.extend(rig.chord_long(7_000));
    // the ticks did redraw in between; what the presses caused is nothing
    let presses = fx.iter().filter(|e| **e != Effect::Render).count();
    assert_eq!(presses, 0, "{fx:?}");
    assert_eq!(rig.app.screen(), Screen::Recording);
    assert_eq!(rig.app.path().depth(), 1);
}

#[test]
fn a_long_a_stops_and_keeps_the_capture() {
    let mut rig = recording();
    rig.advance_to(BEGAN + P_REC_TICK.get() + 10);
    let fx = rig.long(Button::A, 4_000);
    assert_eq!(fx, [Effect::Audio(AudioCmd::StopCapture(CaptureEnd::User))]);
    assert_eq!(rig.app.screen(), Screen::Stopping);
    assert_eq!(rig.app.next_deadline(), None);
}

#[test]
fn a_sustained_low_battery_stops_the_capture_and_one_dip_does_not() {
    let mut rig = recording();
    rig.send(5_000, Event::BatterySamples(vec![2_000; 21]));
    rig.send(6_000, Event::BatterySamples(vec![1_700; 21]));
    assert_eq!(
        rig.app.screen(),
        Screen::Recording,
        "a single dip is smoothed away"
    );
    let mut t = 7_000;
    let mut stopped = Vec::new();
    while rig.app.screen() == Screen::Recording {
        stopped = rig.send(t, Event::BatterySamples(vec![1_700; 21]));
        t += 1_000;
        assert!(t < 30_000, "never stopped");
    }
    assert_eq!(
        stopped,
        [Effect::Audio(AudioCmd::StopCapture(CaptureEnd::LowBattery))]
    );
    assert_eq!(rig.app.screen(), Screen::Stopping);
}

#[test]
fn the_device_never_sleeps_and_starts_no_playback_while_a_capture_runs() {
    let mut rig = recording();
    rig.advance_to(BEGAN + 10 * 60_000);
    assert_eq!(rig.app.screen(), Screen::Recording);
    rig.advance_to(700_000);
    assert_eq!(sleeps(&rig), 0, "the device never sleeps while it records");
    rig.press(Button::B, 700_000, 700_100);
    rig.press(Button::A, 701_000, 701_100);
    let opened = rig
        .effects
        .iter()
        .filter(|e| matches!(e, Effect::Store(StoreCmd::OpenPlayback(_))))
        .count();
    assert_eq!(opened, 0);
}

// --- returning to where the capture was started ----------------------------------------------

#[test]
fn a_kept_recording_stopped_by_the_user_returns_to_home_with_the_new_memo_selected() {
    let mut rig = recording();
    rig.long(Button::A, 20_000);
    let fx = rig.send(20_500, finished(CaptureEnd::User, true, 17 * 16_000));
    assert_eq!(
        fx,
        [
            Effect::Store(StoreCmd::LoadList {
                select: Select::Id(id(4))
            }),
            Effect::Audio(AudioCmd::Tone(ToneKind::Saved)),
        ]
    );
    assert_eq!(
        Rig::renders(&fx),
        0,
        "the recording screen stays until the list is here"
    );
    assert_eq!(rig.app.screen(), Screen::Home);
    let fx = rig.store(
        20_510,
        StoreEvent::ListLoaded {
            ids: (1..=4).rev().map(id).collect(),
        },
    );
    assert!(has(&fx, &Effect::Render), "Home is drawn: {fx:?}");
    assert_eq!(rig.app.path().depth(), 1);
    assert_eq!(rig.selected(), Some(4));
    assert!(matches!(rig.app.view(), ViewModel::Home(_)));
}

#[test]
fn a_lost_card_after_a_kept_recording_still_shows_home() {
    let mut rig = recording();
    rig.long(Button::A, 20_000);
    rig.send(20_500, finished(CaptureEnd::User, true, 17 * 16_000));
    rig.store(20_510, StoreEvent::NoCard);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert!(!rig
        .effects
        .iter()
        .any(|e| matches!(e, Effect::Store(StoreCmd::OpenPlayback(_)))));
}

#[test]
fn a_capture_shorter_than_the_minimum_says_so_and_the_list_is_unchanged() {
    let mut rig = recording();
    rig.long(Button::A, 3_100);
    let fx = rig.send(4_000, finished(CaptureEnd::User, false, 4_000));
    assert_eq!(fx, [Effect::Render]);
    assert_eq!(rig.app.screen(), Screen::Home);
    match rig.app.view() {
        ViewModel::Toast { toast, .. } => assert_eq!(toast.kind, ToastKind::TooShort),
        other => panic!("expected the toast, got {other:?}"),
    }
    rig.advance_to(4_000 + P_TOAST.get());
    assert_eq!(rig.app.toast(), None);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.selected(), Some(3));
}

#[test]
fn a_full_card_keeps_the_recording_and_says_so_before_the_list() {
    let mut rig = recording();
    let fx = rig.send(40_000, finished(CaptureEnd::LowSpace, true, 600_000));
    assert!(has(
        &fx,
        &Effect::Store(StoreCmd::LoadList {
            select: Select::Id(id(4))
        })
    ));
    assert_eq!(rig.app.toast(), Some(&ToastKind::CardFull { kept: true }));
    settle_list(&mut rig, 40_010, 4);
    assert!(rig.app.toast().is_some(), "the toast stays its time");
    rig.advance_to(40_000 + P_TOAST.get());
    assert_eq!(rig.app.toast(), None);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.selected(), Some(4));
}

#[test]
fn the_recording_limit_keeps_the_recording_and_says_so_on_home_without_starting_another() {
    let mut rig = recording();
    let samples = max_rec_samples();
    let fx = rig.send(3_600_000, finished(CaptureEnd::MaxLength, true, samples));
    assert!(has(
        &fx,
        &Effect::Store(StoreCmd::LoadList {
            select: Select::Id(id(4))
        })
    ));
    assert!(!has(&fx, &Effect::Store(StoreCmd::BeginCapture)));
    assert_eq!(rig.app.toast(), Some(&ToastKind::RecordingLimit));
    settle_list(&mut rig, 3_600_010, 4);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.selected(), Some(4));
    rig.advance_to(3_600_000 + P_TOAST.get());
    assert_eq!(rig.app.toast(), None);
    assert_eq!(rig.app.screen(), Screen::Home);
}

#[test]
fn a_full_card_with_nothing_kept_has_its_own_toast() {
    let mut rig = recording();
    let fx = rig.send(3_000, finished(CaptureEnd::LowSpace, false, 100));
    assert_eq!(rig.app.toast(), Some(&ToastKind::CardFull { kept: false }));
    assert!(!fx
        .iter()
        .any(|e| matches!(e, Effect::Store(StoreCmd::LoadList { .. }))));
}

#[test]
fn a_write_error_or_an_overrun_keeps_what_there_is_or_says_it_could_not_be_saved() {
    for end in [CaptureEnd::IoError, CaptureEnd::Overrun] {
        let mut rig = recording();
        let fx = rig.send(20_000, finished(end, true, 300_000));
        assert!(has(
            &fx,
            &Effect::Store(StoreCmd::LoadList {
                select: Select::Id(id(4))
            })
        ));
        settle_list(&mut rig, 20_010, 4);
        assert_eq!(
            (rig.app.screen(), rig.selected()),
            (Screen::Home, Some(4)),
            "{end:?}"
        );

        let mut rig = recording();
        rig.send(20_000, finished(end, false, 0));
        assert_eq!(rig.app.toast(), Some(&ToastKind::SaveFailed), "{end:?}");
    }
}

#[test]
fn every_kept_recording_gets_the_saved_tone_whatever_ended_the_capture() {
    let saved = Effect::Audio(AudioCmd::Tone(ToneKind::Saved));
    for end in [
        CaptureEnd::User,
        CaptureEnd::LowSpace,
        CaptureEnd::MaxLength,
        CaptureEnd::LowBattery,
        CaptureEnd::IoError,
        CaptureEnd::Overrun,
    ] {
        let mut rig = recording();
        if end == CaptureEnd::User {
            rig.long(Button::A, 20_000);
        }
        let fx = rig.send(21_000, finished(end, true, 300_000));
        let tones = fx.iter().filter(|e| **e == saved).count();
        assert_eq!(tones, 1, "{end:?} kept: one saved tone");
    }
}

#[test]
fn a_capture_that_leaves_no_file_plays_no_tone() {
    for end in [
        CaptureEnd::User,
        CaptureEnd::LowSpace,
        CaptureEnd::MaxLength,
        CaptureEnd::LowBattery,
        CaptureEnd::IoError,
        CaptureEnd::Overrun,
    ] {
        let mut rig = recording();
        if end == CaptureEnd::User {
            rig.long(Button::A, 3_100);
        }
        let fx = rig.send(3_900, finished(end, false, 100));
        assert!(
            !fx.iter()
                .any(|e| matches!(e, Effect::Audio(AudioCmd::Tone(_)))),
            "{end:?} not kept: no tone, got {fx:?}"
        );
    }
}

// --- a low battery ends the recording and then the awake time --------------------------------

/// A recording that ended because the battery is low at 30 000 ms; the list is loaded again.
fn low_battery_stop() -> Rig {
    let mut rig = recording();
    let fx = rig.send(30_000, finished(CaptureEnd::LowBattery, true, 400_000));
    assert!(has(
        &fx,
        &Effect::Store(StoreCmd::LoadList {
            select: Select::Id(id(4))
        })
    ));
    assert!(has(&fx, &Effect::Audio(AudioCmd::Tone(ToneKind::Saved))));
    settle_list(&mut rig, 30_010, 4);
    rig
}

#[test]
fn a_low_battery_stop_keeps_the_recording_and_says_so_before_the_device_sleeps() {
    let mut rig = low_battery_stop();
    assert_eq!(rig.app.toast(), Some(&ToastKind::BatteryLow));
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.selected(), Some(4));
    rig.advance_to(30_000 + P_TOAST.get() - 1);
    assert_eq!(sleeps(&rig), 0, "the toast is read first");
    assert_eq!(rig.app.screen(), Screen::Home);
}

#[test]
fn the_low_battery_toast_timing_out_puts_the_device_to_sleep() {
    let mut rig = low_battery_stop();
    let fx = effects_after(&mut rig, |rig| rig.advance_to(30_000 + P_TOAST.get()));
    let mark = fx.iter().position(|e| *e == Effect::Render);
    let sleep = fx
        .iter()
        .position(|e| *e == Effect::EnterDeepSleep(SleepReason::BatteryLow));
    assert!(
        mark.zip(sleep).is_some_and(|(m, s)| m < s),
        "the Standby frame comes first: {fx:?}"
    );
    assert_eq!(rig.app.screen(), Screen::Standby);
}

#[test]
fn dismissing_the_low_battery_toast_with_a_or_b_puts_the_device_to_sleep() {
    for button in [Button::A, Button::B] {
        let mut rig = low_battery_stop();
        let fx = rig.short(button, 30_500);
        assert_eq!(
            fx,
            [
                Effect::Render,
                Effect::MeasureBattery,
                Effect::EnterDeepSleep(SleepReason::BatteryLow)
            ],
            "{button:?}: the saved tone was sent with the stop, not at the sleep"
        );
        assert_eq!(rig.app.screen(), Screen::Standby);
    }
}

// --- refused starts -------------------------------------------------------------------------

#[test]
fn a_refused_start_puts_the_matching_toast_on_home_and_nothing_else_happens() {
    for (why, kind) in [
        (CaptureRefusal::NoCard, ToastKind::NoCard),
        (CaptureRefusal::Full, ToastKind::CardFull { kept: false }),
        (CaptureRefusal::Io, ToastKind::SaveFailed),
    ] {
        let mut rig = Rig::with_list(3, 1_000);
        rig.send(2_000, Event::Level(Button::A, Level::Pressed));
        rig.advance_to(2_000 + P_HOLD.get());
        let refused_at = 2_600;
        rig.store(refused_at, StoreEvent::CaptureRefused(why));
        let ViewModel::Toast { under, toast } = rig.app.view() else {
            panic!("expected a toast for {why:?}");
        };
        assert_eq!(toast.kind, kind, "{why:?}");
        let ViewModel::Home(home) = *under else {
            panic!("the toast is over Home");
        };
        assert_eq!(
            home.memos,
            if why == CaptureRefusal::NoCard {
                MemoCount::NoCard
            } else {
                MemoCount::Count(3)
            },
            "{why:?}"
        );
        assert_eq!(rig.app.screen(), Screen::Home);
        assert!(
            rig.effects.iter().all(|e| !matches!(e, Effect::Audio(_))),
            "no audio is started"
        );
        rig.advance_to(refused_at + P_TOAST.get());
        assert_eq!(rig.app.toast(), None);
        assert_eq!(rig.app.screen(), Screen::Home);
    }
}

// --- presses around the start and the stop -----------------------------------------------------

#[test]
fn a_press_during_stopping_waits_and_acts_on_the_screen_after_the_recording() {
    let mut rig = Rig::with_list(3, 1_000);
    let began = start_at(&mut rig, 4_000);
    assert_eq!(began, 4_950);
    rig.long(Button::A, 6_000);
    assert_eq!(rig.app.screen(), Screen::Stopping);
    rig.press(Button::B, 6_900, 7_000);
    rig.send(7_200, finished(CaptureEnd::User, true, 17 * 16_000));
    settle_list(&mut rig, 7_210, 4);
    assert_eq!(
        rig.app.screen(),
        Screen::Calendar,
        "the B short that waited acts on Home, the screen after the recording"
    );
}

#[test]
fn the_long_press_that_stopped_the_capture_does_not_act_on_the_screen_after_it() {
    let mut rig = recording();
    rig.send(20_000, Event::Level(Button::A, Level::Pressed));
    rig.advance_to(20_500);
    assert_eq!(rig.app.screen(), Screen::Stopping);
    rig.send(20_600, finished(CaptureEnd::User, true, 17 * 16_000));
    settle_new_memo(&mut rig, 20_610, 4);
    let shown = Screen::Home;
    assert_eq!(rig.app.screen(), shown);
    // the button is still down: it must neither start a new capture nor do anything else
    let fx = effects_after(&mut rig, |rig| {
        rig.advance_to(25_000);
        rig.send(25_000, Event::Level(Button::A, Level::Released));
        rig.advance_to(25_500);
    });
    assert!(!has(&fx, &Effect::Store(StoreCmd::BeginCapture)), "{fx:?}");
    // only the rail's collapse (one partial) happened in the meantime
    assert!(fx.iter().all(|e| *e == Effect::Render), "{fx:?}");
    assert_eq!(rig.app.screen(), shown);
    assert_eq!(rig.selected(), Some(4));
}

#[test]
fn the_press_that_started_the_capture_does_not_stop_it_when_it_is_held_on() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.send(2_000, Event::Level(Button::A, Level::Pressed));
    rig.advance_to(2_500);
    rig.store(2_600, capture_ready());
    rig.audio(2_700, AudioEvent::CaptureStarted);
    assert_eq!(rig.app.screen(), Screen::Recording);
    rig.advance_to(4_000);
    rig.send(4_000, Event::Level(Button::A, Level::Released));
    rig.advance_to(4_500);
    assert_eq!(rig.app.screen(), Screen::Recording);
    assert!(!rig
        .effects
        .iter()
        .any(|e| matches!(e, Effect::Audio(AudioCmd::StopCapture(_)))));
}

#[test]
fn a_long_a_during_rec_starting_is_queued_and_stops_the_capture_once_it_runs() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.long(Button::A, 2_000);
    assert_eq!(rig.app.screen(), Screen::RecStarting);
    rig.send(2_900, Event::Level(Button::A, Level::Pressed));
    rig.advance_to(3_400);
    assert_eq!(rig.app.screen(), Screen::RecStarting, "still starting");
    assert!(!rig
        .effects
        .iter()
        .any(|e| matches!(e, Effect::Audio(AudioCmd::StopCapture(_)))));
    rig.store(3_450, capture_ready());
    let fx = rig.audio(3_500, AudioEvent::CaptureStarted);
    assert_eq!(fx, [Effect::Audio(AudioCmd::StopCapture(CaptureEnd::User))]);
    assert_eq!(rig.app.screen(), Screen::Stopping);
}

#[test]
fn a_long_a_queued_for_more_than_k_defer_max_age_is_dropped() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.long(Button::A, 2_000);
    rig.send(2_900, Event::Level(Button::A, Level::Pressed));
    rig.advance_to(3_400);
    rig.store(4_450, capture_ready());
    let fx = rig.audio(4_500, AudioEvent::CaptureStarted);
    assert!(fx.is_empty(), "{fx:?}");
    assert_eq!(rig.app.screen(), Screen::Recording);
}

// --- the level band ----------------------------------------

/// The next tick after `rig.now`, with the peak the executor read for it delivered first.
fn tick_with_peak(rig: &mut Rig, k: u64, peak: u16) -> Vec<Effect> {
    let due = BEGAN + k * P_REC_TICK.get();
    rig.advance_to(due - 1);
    let fx = rig.send(due - 1, Event::Meter(peak));
    assert!(fx.is_empty(), "the peak alone draws nothing: {fx:?}");
    assert!(
        rig.app.meter_due(Millis::new(due)),
        "the executor reads the meter at the tick"
    );
    effects_after(rig, |rig| rig.advance_to(due))
}

#[test]
fn the_meter_is_asked_for_only_while_the_recording_tick_is_due() {
    let mut rig = recording();
    assert!(!rig.app.meter_due(at(BEGAN)));
    assert!(!rig.app.meter_due(at(BEGAN + P_REC_TICK.get() - 1)));
    assert!(rig.app.meter_due(at(BEGAN + P_REC_TICK.get())));
    rig.advance_to(BEGAN + P_REC_TICK.get());
    assert!(
        !rig.app.meter_due(rig.now),
        "the tick re-armed the next one"
    );

    let rig = Rig::with_list(3, 1_000);
    assert!(
        !rig.app.meter_due(at(10_000_000)),
        "never off the recording screen"
    );
}

#[test]
fn every_tick_adds_one_bar_from_the_peak_a_quiet_room_is_a_hair_and_a_loud_one_the_full_height() {
    let mut rig = recording();
    assert!(recording_view(&rig).band.bars().is_empty());
    let peaks = [30u16, 90, 700, 3_000, 12_000, 32_768];
    for (k, &peak) in peaks.iter().enumerate() {
        let fx = tick_with_peak(&mut rig, k as u64 + 1, peak);
        assert_eq!(fx, [Effect::Render], "one frame per tick");
    }
    let heights: Vec<u8> = recording_view(&rig).band.bars().to_vec();
    let expected: Vec<u8> = peaks.iter().map(|&p| crate::view::bar_height(p)).collect();
    assert_eq!(heights, expected);
    assert!((1..=2).contains(&heights[0]) && (1..=2).contains(&heights[1]));
    assert_eq!(heights[5], BAR_MAX);
    assert!(heights.windows(2).all(|w| w[0] <= w[1]));
}

#[test]
fn a_tick_without_a_meter_event_adds_a_bar_of_silence() {
    let mut rig = recording();
    let fx = effects_after(&mut rig, |rig| rig.advance_to(BEGAN + P_REC_TICK.get()));
    assert_eq!(fx, [Effect::Render]);
    assert_eq!(recording_view(&rig).band.bars(), [1]);
}

#[test]
fn the_peaks_between_two_ticks_are_the_loudest_and_start_again_after_the_tick() {
    let mut rig = recording();
    rig.send(BEGAN + 300, Event::Meter(2_000));
    rig.send(BEGAN + 600, Event::Meter(500));
    rig.advance_to(BEGAN + P_REC_TICK.get());
    rig.advance_to(BEGAN + 2 * P_REC_TICK.get());
    let bars = recording_view(&rig).band.bars().to_vec();
    assert_eq!(
        bars,
        [crate::view::bar_height(2_000), crate::view::bar_height(0)]
    );
}

#[test]
fn a_short_a_leaves_the_band_and_the_frames_as_they_are() {
    let mut control = recording();
    let mut pressed = recording();
    for rig in [&mut control, &mut pressed] {
        tick_with_peak(rig, 1, 2_000);
    }
    pressed.press(Button::A, BEGAN + 1_300, BEGAN + 1_400);
    pressed.press(Button::A, BEGAN + 1_600, BEGAN + 1_700);
    for rig in [&mut control, &mut pressed] {
        tick_with_peak(rig, 2, 6_000);
    }
    assert_eq!(recording_view(&pressed), recording_view(&control));
    assert_eq!(
        pressed.effects.len(),
        control.effects.len(),
        "no effect of its own"
    );
    assert_eq!(pressed.app.screen(), Screen::Recording);
}

#[test]
fn the_band_scrolls_after_k_band_bars_ticks() {
    let mut rig = recording();
    for k in 1..=K_BAND_BARS as u64 {
        tick_with_peak(&mut rig, k, 1_000 + k as u16);
    }
    let band = recording_view(&rig).band;
    assert_eq!(band.bars().len(), K_BAND_BARS, "full, not yet scrolled");

    tick_with_peak(&mut rig, K_BAND_BARS as u64 + 1, 32_768);
    let band = recording_view(&rig).band;
    assert_eq!(band.bars().len(), K_BAND_BARS);
    assert_eq!(
        band.bars()[K_BAND_BARS - 1],
        BAR_MAX,
        "the newest is at the right"
    );
}

#[test]
fn b_long_and_the_chords_do_nothing_inside_a_recording() {
    let mut rig = recording();
    rig.long(Button::B, BEGAN + 100);
    rig.chord_short(BEGAN + 2_100);
    rig.chord_long(BEGAN + 4_100);
    assert_eq!(rig.app.screen(), Screen::Recording);
    assert!(!rig
        .effects
        .iter()
        .any(|e| matches!(e, Effect::Audio(AudioCmd::StopCapture(_)))));
}

#[test]
fn a_long_a_starts_a_capture_on_home_and_cancels_on_the_joining_screen() {
    let mut rig = Rig::with_list(3, 1_000);
    let fx = rig.long(Button::A, 5_000);
    assert!(has(&fx, &Effect::Store(StoreCmd::BeginCapture)), "Home");
    assert_eq!(rig.app.screen(), Screen::RecStarting);

    // the short chord starts web mode, A long while it joins cancels it
    let mut rig = Rig::with_list(3, 1_000);
    rig.chord_short(2_000);
    assert_eq!(rig.app.screen(), Screen::Joining);
    let fx = rig.long(Button::A, 5_000);
    assert!(
        !has(&fx, &Effect::Store(StoreCmd::BeginCapture)),
        "no recording starts from the joining screen: {fx:?}"
    );
    assert!(has(&fx, &Effect::Net(NetCmd::Stop)), "the radio is stopped");
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.app.path().depth(), 1);
    rig.send(5_400, Event::Net(NetEvent::Stopped));
    assert!(!rig.app.web().is_on(), "web mode is over");
    assert_eq!(rig.app.screen(), Screen::Home);
    assert!(
        !rig.effects
            .iter()
            .any(|e| matches!(e, Effect::Store(StoreCmd::BeginCapture))),
        "no recording was made"
    );
}

#[test]
fn a_long_a_on_the_memo_detail_records_nothing_it_goes_back() {
    let mut rig = Rig::on_memos(3, 1_000);
    rig.hold(Button::B, 4_000);
    rig.store(
        4_600,
        StoreEvent::PlaybackReady {
            id: id(3),
            duration_secs: 20,
        },
    );
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    let fx = rig.long(Button::A, 6_000);
    assert!(!has(&fx, &Effect::Store(StoreCmd::BeginCapture)), "{fx:?}");
    assert_eq!(
        rig.app.screen(),
        Screen::Memos,
        "A long is BACK on the detail"
    );
}

// --- waking into a recording ---------------------------------------------------------

fn record_wake() -> Rig {
    let mut info = boot();
    info.wake = Wake::Record;
    info.wake_press = vec![Button::A];
    Rig::new(info)
}

#[test]
fn a_record_wake_begins_the_capture_at_once_with_no_list_and_no_home_in_between() {
    let mut rig = record_wake();
    let fx = rig.start(0);
    assert_eq!(fx, [Effect::Store(StoreCmd::BeginCapture)]);
    assert_eq!(rig.app.screen(), Screen::RecStarting);
    assert!(rig.app.timers.armed.is_empty());

    let fx = rig.store(120, capture_ready());
    assert_eq!(
        fx,
        [
            Effect::Audio(AudioCmd::StartCapture { id: id(4) }),
            Effect::Render
        ],
        "the recording screen is the first frame"
    );
    assert!(matches!(rig.app.view(), ViewModel::Recording(_)));
    assert!(!rig
        .effects
        .iter()
        .any(|e| matches!(e, Effect::Store(StoreCmd::LoadList { .. }))));
    assert!(!rig.effects.iter().any(|e| matches!(e, Effect::Net(_))));
}

#[test]
fn the_press_that_woke_the_device_does_nothing_when_it_ends() {
    let mut rig = record_wake();
    rig.start(0);
    rig.store(120, capture_ready());
    rig.audio(600, AudioEvent::CaptureStarted);
    let before = rig.effects.len();
    rig.send(3_000, Event::Level(Button::A, Level::Released));
    rig.advance_to(4_000);
    assert!(
        rig.effects[before..].iter().all(|e| *e == Effect::Render),
        "only the tick: {:?}",
        &rig.effects[before..]
    );
    assert_eq!(rig.app.screen(), Screen::Recording);
}

#[test]
fn a_record_wake_loads_the_list_when_the_capture_ends_whatever_the_end() {
    // too short: the toast over Home, and the list is loaded for it
    let mut rig = record_wake();
    rig.start(0);
    rig.store(120, capture_ready());
    rig.audio(600, AudioEvent::CaptureStarted);
    rig.long(Button::A, 2_000);
    let fx = rig.send(3_000, finished(CaptureEnd::User, false, 100));
    assert!(has(
        &fx,
        &Effect::Store(StoreCmd::LoadList {
            select: Select::First
        })
    ));
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.app.toast(), Some(&ToastKind::TooShort));
    settle_list(&mut rig, 3_010, 3);
    assert_eq!(rig.selected(), Some(3));

    // kept: one load, with the new memo selected, and Home shows
    let mut rig = record_wake();
    rig.start(0);
    rig.store(120, capture_ready());
    rig.audio(600, AudioEvent::CaptureStarted);
    rig.long(Button::A, 2_000);
    rig.send(3_000, finished(CaptureEnd::User, true, 17 * 16_000));
    let loads = rig
        .effects
        .iter()
        .filter(|e| matches!(e, Effect::Store(StoreCmd::LoadList { .. })))
        .count();
    assert_eq!(loads, 1);
    settle_new_memo(&mut rig, 3_010, 4);

    // refused: the toast over Home and the list
    let mut rig = record_wake();
    rig.start(0);
    let fx = rig.store(100, StoreEvent::CaptureRefused(CaptureRefusal::NoCard));
    assert!(has(
        &fx,
        &Effect::Store(StoreCmd::LoadList {
            select: Select::First
        })
    ));
    assert_eq!(rig.app.screen(), Screen::Home);
}

#[test]
fn an_unsupported_board_does_not_record_on_a_record_wake() {
    let mut info = boot();
    info.wake = Wake::Record;
    info.supported = false;
    let mut rig = Rig::new(info);
    let fx = rig.start(0);
    assert!(!has(&fx, &Effect::Store(StoreCmd::BeginCapture)));
    assert_eq!(rig.app.screen(), Screen::Unsupported);
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The low-battery warning in the application: one tone per crossing of `P_BAT_WARN`, never while something is on, at the
//! Standby frame or around a reminder, deferred to the next measurement of a later wake.

use super::navigation::recording;
use super::*;
use crate::battery::shown::ShownLevel;
use crate::params::{ToneKind, P_BAT_RISE, P_SLEEP_LIST};
use crate::CaptureEnd;

const LOW: Effect = Effect::Audio(AudioCmd::Tone(ToneKind::LowBattery));

/// The ADC samples of a cell voltage (the divider halves it). 3 600 mV is 12 %, step 10;
/// 3 450 mV is 2 %, step 0; 3 700 mV is 26 %, step 30.
fn cell(mv: u16) -> Event {
    Event::BatterySamples(vec![mv / 2; 21])
}

fn at_step(percent: u8) -> ShownLevel {
    let mut level = ShownLevel::new();
    level.rest(percent);
    level
}

/// A wake whose RTC copy holds `level`.
fn woken_with(level: ShownLevel) -> Rig {
    let mut rig = Rig::with_list(3, 1_000);
    rig.app.set_shown_level(level);
    rig
}

fn tones(fx: &[Effect]) -> usize {
    fx.iter().filter(|e| **e == LOW).count()
}

fn tones_so_far(rig: &Rig) -> usize {
    tones(&rig.effects)
}

#[test]
fn the_fall_through_p_bat_warn_plays_the_tone_once_on_a_rest_reading() {
    let mut rig = woken_with(at_step(20));
    assert_eq!(
        tones(&rig.send(1_200, cell(3_600))),
        0,
        "not a rest reading: the step stays"
    );
    assert_eq!(rig.app.shown_level().step(), Some(20));
    let fx = rig.send(3_500, cell(3_600));
    assert_eq!(rig.app.shown_level().step(), Some(10));
    assert_eq!(tones(&fx), 1, "{fx:?}");
    assert_eq!(
        rig.app.shown_level().retain()[3],
        1,
        "the flag is kept for the next wake"
    );
    assert_eq!(
        tones(&rig.send(6_000, cell(3_600))),
        0,
        "the same level: no second tone"
    );
    assert_eq!(
        tones(&rig.send(9_000, cell(3_450))),
        0,
        "a further fall is no new crossing"
    );
    assert_eq!(rig.app.shown_level().step(), Some(0));
    assert_eq!(tones_so_far(&rig), 1);
}

#[test]
fn a_rise_above_the_level_and_a_new_fall_are_a_new_crossing() {
    let mut rig = woken_with(at_step(20));
    rig.send(3_500, cell(3_600));
    // the tone restarted the rest: the readings count again from 5 500 ms
    let mut t = 5_500;
    for _ in 0..P_BAT_RISE {
        rig.send(t, cell(3_700));
        t += 500;
    }
    assert_eq!(rig.app.shown_level().step(), Some(30));
    assert_eq!(
        rig.app.shown_level().retain()[3],
        0,
        "above the level the flag is cleared"
    );
    let fx = rig.send(t, cell(3_600));
    assert_eq!(tones(&fx), 1);
    assert_eq!(tones_so_far(&rig), 2);
}

#[test]
fn a_level_first_found_low_after_a_power_on_warns_once() {
    let mut rig = woken_with(ShownLevel::new());
    assert_eq!(tones(&rig.send(1_200, cell(3_600))), 0, "no step yet");
    let fx = rig.send(3_500, cell(3_600));
    assert_eq!(tones(&fx), 1);
}

#[test]
fn a_wake_with_the_warning_already_given_plays_no_tone() {
    let mut level = at_step(10);
    level.mark_warned();
    let mut rig = woken_with(ShownLevel::restore(level.retain()));
    rig.send(1_200, cell(3_600));
    rig.send(3_500, cell(3_600));
    assert_eq!(tones_so_far(&rig), 0);
}

#[test]
fn a_crossing_the_tone_could_not_play_at_waits_for_the_first_measurement_of_the_next_wake() {
    let mut rig = woken_with(at_step(20));
    // The wake is idle: the Standby frame's reading is the one that finds the crossing.
    rig.advance_to(1_000 + P_SLEEP_LIST.get());
    assert_eq!(rig.app.screen(), Screen::Standby);
    let fx = rig.send(1_000 + P_SLEEP_LIST.get() + 100, cell(3_600));
    assert_eq!(rig.app.shown_level().step(), Some(10));
    assert_eq!(tones(&fx), 0, "no tone at the Standby frame");
    assert!(rig.app.shown_level().warning_due(), "still owed");

    let kept = ShownLevel::restore(rig.app.shown_level().retain());
    let mut next = woken_with(kept);
    let fx = next.send(1_200, cell(3_600));
    assert_eq!(
        tones(&fx),
        1,
        "the next wake's first measurement, a non-rest one"
    );
    assert_eq!(tones(&next.send(3_500, cell(3_600))), 0);
}

#[test]
fn nothing_plays_during_a_capture_and_the_tone_follows_it() {
    let mut rig = recording();
    rig.app.set_shown_level(at_step(10));
    // Measured during the capture: owed, but the microphone is on.
    let fx = rig.send(5_000, cell(3_600));
    assert_eq!(tones(&fx), 0, "{fx:?}");
    assert!(rig.app.shown_level().warning_due());
    // The same reading at a moment the rest timer has run out (the guard does not lean on it).
    let fx = rig.app.handle(at(60_000), cell(3_600));
    assert_eq!(tones(&fx), 0);
    rig.send(
        61_000,
        Event::Audio(AudioEvent::CaptureFinished {
            id: id(4),
            samples: 16_000 * 17,
            end: CaptureEnd::User,
            kept: true,
        }),
    );
    let fx = rig.send(61_500, cell(3_600));
    assert_eq!(tones(&fx), 1, "the first measurement after the capture");
}

#[test]
fn the_warning_adds_no_timer_no_render_and_no_wake() {
    let mut rig = woken_with(at_step(20));
    let before = rig.app.next_deadline();
    let fx = rig.send(3_500, cell(3_600));
    assert_eq!(fx, [LOW], "the tone is the only effect of the measurement");
    assert_eq!(rig.app.next_deadline(), before, "no timer of its own");
}

#[test]
fn at_the_cutoff_the_toast_is_the_warning_and_no_tone_follows() {
    let mut rig = woken_with(at_step(20));
    let fx = rig.send(3_500, cell(3_400));
    assert_eq!(rig.app.shown_level().step(), Some(0));
    assert_eq!(tones(&fx), 0, "{fx:?}");
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The shown battery level: rest readings only, never rising alone.

use super::navigation::recording;
use super::*;
use crate::battery::shown::ShownLevel;
use crate::params::{P_BAT_REST, P_BAT_RISE};
use crate::CaptureEnd;

/// The ADC samples of a cell voltage (the divider halves it).
fn cell(mv: u16) -> Event {
    Event::BatterySamples(vec![mv / 2; 21])
}

fn shown(rig: &Rig) -> Option<u8> {
    rig.app.battery().shown_percent()
}

/// A device that woke with `level` kept in the RTC memory.
fn woken_with(level: ShownLevel) -> Rig {
    let mut rig = Rig::new(boot());
    rig.app.set_shown_level(level);
    rig.start(0);
    rig
}

fn at_step(step_percent: u8) -> ShownLevel {
    let mut level = ShownLevel::new();
    level.rest(step_percent);
    level
}

// --- the screens ----------------------------------------------------------------------------

#[test]
fn the_retained_step_is_drawn_until_a_rest_reading_exists() {
    let mut rig = woken_with(at_step(80));
    // 3 900 mV is 73 %, 70 on the scale; it is the wake's first reading, under load
    rig.send(600, cell(3_900));
    assert_eq!(shown(&rig), Some(80));
    rig.send(2_600, cell(3_900));
    assert_eq!(
        shown(&rig),
        Some(70),
        "a rest reading lowers the step at once"
    );
}

#[test]
fn a_power_on_without_a_kept_level_draws_the_estimate_until_a_rest_reading() {
    let mut rig = woken_with(ShownLevel::new());
    assert_eq!(shown(&rig), None);
    rig.send(600, cell(3_900));
    assert_eq!(shown(&rig), Some(70));
    assert_eq!(rig.app.shown_level().step(), None);
    rig.send(2_600, cell(3_900));
    assert_eq!(rig.app.shown_level().step(), Some(70));
}

#[test]
fn the_views_draw_the_shown_step_not_the_estimate() {
    let mut rig = woken_with(at_step(80));
    rig.send(600, cell(3_900));
    match rig.view() {
        ViewModel::Home(home) => assert_eq!(home.battery.shown_percent(), Some(80)),
        other => panic!("expected Home, got {other:?}"),
    }
}

// --- the rest ---------------------------------------------------------------------------------

#[test]
fn a_reading_counts_at_rest_two_seconds_after_the_wake() {
    let rest = P_BAT_REST.get();
    let mut rig = woken_with(at_step(80));
    rig.send(rest - 1, cell(3_900));
    assert_eq!(rig.app.shown_level().step(), Some(80));
    rig.send(rest, cell(3_900));
    assert_eq!(rig.app.shown_level().step(), Some(70));
}

#[test]
fn a_recording_is_load_and_the_rest_is_counted_from_its_end() {
    let mut rig = recording();
    rig.app.set_shown_level(at_step(80));
    rig.send(20_000, cell(3_900));
    assert_eq!(
        rig.app.shown_level().step(),
        Some(80),
        "the microphone is on"
    );
    assert_eq!(rig.app.busy_since_ms(), 20_000);

    rig.send(
        21_000,
        Event::Audio(AudioEvent::CaptureFinished {
            id: id(4),
            samples: 16_000 * 17,
            end: CaptureEnd::User,
            kept: true,
        }),
    );
    assert_eq!(rig.app.busy_since_ms(), 21_000);
    rig.send(21_000 + P_BAT_REST.get() - 1, cell(3_900));
    assert_eq!(rig.app.shown_level().step(), Some(80));
    rig.send(21_000 + P_BAT_REST.get(), cell(3_900));
    assert_eq!(rig.app.shown_level().step(), Some(70));
}

#[test]
fn a_tone_or_a_radio_command_restarts_the_rest() {
    let mut rig = woken_with(at_step(80));
    rig.send(5_000, Event::Audio(AudioEvent::ToneDone));
    assert_eq!(rig.app.busy_since_ms(), 5_000);
    rig.send(6_000, cell(3_900));
    assert_eq!(rig.app.shown_level().step(), Some(80));
    rig.send(7_000, cell(3_900));
    assert_eq!(rig.app.shown_level().step(), Some(70));
}

#[test]
fn the_estimator_takes_every_reading_and_the_cutoff_does_not_wait_for_rest() {
    let mut rig = recording();
    rig.app.set_shown_level(at_step(80));
    // 3 400 mV is under the cut-off; the microphone is on, so this is no rest reading
    rig.send(4_000, cell(3_400));
    assert_eq!(rig.app.screen(), Screen::Stopping);
    assert_eq!(rig.app.shown_level().step(), Some(80));
    assert_eq!(rig.app.battery().shown_percent(), Some(80));
}

#[test]
fn a_reading_with_no_value_is_no_rest_reading() {
    let mut rig = woken_with(at_step(80));
    rig.send(3_000, Event::BatterySamples(Vec::new()));
    rig.send(3_100, Event::BatterySamples(vec![100; 21]));
    assert_eq!(rig.app.shown_level().step(), Some(80));
    assert_eq!(rig.app.shown_level().retain(), at_step(80).retain());
}

// --- the rule over wakes ----------------------------------------------------------------------

/// The kept copy of the app that goes to sleep, and the new app that wakes with it. The old
/// build kept nothing: only this function differs.
fn carry(from: &Rig) -> ShownLevel {
    ShownLevel::restore(from.app.shown_level().retain())
}

/// One button wake: the first draw either at 0.6 s, under load (the field day's 12 to 14 mV
/// below the cell at rest), or at 2.2 s, at rest (the first picture of a start
/// takes about that long); then one draw at rest. Returns the shown percents.
fn button_wake(kept: ShownLevel, first_mv: u16, first_at: u64, then_mv: u16) -> (Rig, Vec<u8>) {
    let mut rig = woken_with(kept);
    let mut seen = Vec::new();
    for (t, mv) in [(first_at, first_mv), (first_at + 3_000, then_mv)] {
        rig.send(t, cell(mv));
        seen.extend(shown(&rig));
    }
    (rig, seen)
}

#[test]
fn ten_button_wakes_in_an_hour_never_raise_the_shown_level() {
    // The cell rests at the 85 % edge (3 990 mV is 85, 3 989 mV is 84) and no two rest readings
    // in a row are above it. Even wakes draw first under load, odd ones draw late at rest.
    let loads = [12, 14, 13, 12, 14];
    let mut kept = at_step(84);
    assert_eq!(kept.step(), Some(80));
    let mut last = 80;
    for wake in 0..10_u16 {
        let (first_mv, first_at) = match wake % 2 {
            0 => (3_990 - loads[usize::from(wake / 2)], 600),
            _ => (3_990, 2_200),
        };
        let (rig, seen) = button_wake(kept, first_mv, first_at, 3_989);
        for percent in seen {
            assert!(percent <= last, "wake {wake}: {percent} % after {last} %");
            last = percent;
        }
        kept = carry(&rig);
    }
    assert_eq!(kept.step(), Some(80));
}

#[test]
fn rest_readings_in_a_row_on_a_higher_step_do_raise_it() {
    let (rig, seen) = button_wake(at_step(84), 3_990, 2_200, 3_990);
    assert_eq!(seen, [80, 90], "the second agreeing rest reading raises it");
    assert_eq!(rig.app.shown_level().step(), Some(90));
    assert_eq!(P_BAT_RISE, 2);
}

// --- the sleep entry --------------------------------------------------------------------------

fn sleep_effects(rig: &mut Rig, t: u64) -> Vec<Effect> {
    rig.advance_to(t);
    let mut fx = Vec::new();
    rig.app.begin_sleep(rig.now, SleepReason::Idle, &mut fx);
    fx
}

#[test]
fn a_short_wake_measures_before_it_sleeps() {
    let mut rig = woken_with(at_step(80));
    rig.send(600, cell(3_900));
    let fx = sleep_effects(&mut rig, 1_200);
    let n = fx.len();
    assert_eq!(fx[n - 3], Effect::Render);
    assert_eq!(fx[n - 2], Effect::MeasureBattery);
    assert_eq!(fx[n - 1], Effect::EnterDeepSleep(SleepReason::Idle));
}

#[test]
fn a_wake_that_took_a_rest_reading_does_not_measure_again() {
    let mut rig = woken_with(at_step(80));
    rig.send(3_000, cell(3_900));
    let fx = sleep_effects(&mut rig, 3_500);
    assert!(!fx.contains(&Effect::MeasureBattery));
}

#[test]
fn a_long_wake_leaves_it_to_the_frame_the_sleep_draws() {
    let mut rig = woken_with(at_step(80));
    rig.send(600, cell(3_900));
    let fx = sleep_effects(&mut rig, 60_000);
    assert!(
        !fx.contains(&Effect::MeasureBattery),
        "the Standby frame measures at rest by itself"
    );
}

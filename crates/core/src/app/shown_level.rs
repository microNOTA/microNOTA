// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The battery level the screens show, in the App: the rest reading, `busy_since_ms` and the
//! reading at the sleep entry.
//!
//! The App's side of `ShownLevel`: its `busy_since`, the rest rule and the sleep-entry reading.

use super::{App, AudioCmd, Effect, Event, Screen};
use crate::battery::shown::{saver, ShownLevel};
use crate::battery::{measured_percent, BatteryReading};
use crate::params::{ToneKind, P_BAT_REST};
use crate::time::Millis;
use crate::view::PlayState;

impl App {
    /// The level kept across deep sleep (the RTC copy), given before `start`; without it the
    /// level is empty, as after a power-on.
    pub fn set_shown_level(&mut self, level: ShownLevel) {
        self.shown_level = level;
    }

    /// The level to keep across deep sleep: read after the last event before the sleep.
    pub fn shown_level(&self) -> ShownLevel {
        self.shown_level
    }

    /// The later of the wake and the last moment the radio, the speaker or the microphone was on
    /// (milliseconds since the start).
    pub fn busy_since_ms(&self) -> u64 {
        self.busy_since.get()
    }

    /// The reading the screens and the page show: the retained step once there is one, else the
    /// estimate as it is (the first draw after a power-on has nothing kept).
    pub(super) fn shown_battery(&self) -> BatteryReading {
        let estimate = self.battery.reading();
        match (self.shown_level.step(), estimate.millivolts()) {
            (Some(step), Some(mv)) => BatteryReading::new(mv, step).unwrap_or(estimate),
            _ => estimate,
        }
    }

    /// Battery saver is on: `BAT SAVER` is on and the level on show is at or
    /// below `P_BAT_SAVER`. It reads the kept step itself, so it holds at the boot before a first
    /// measurement exists, falls with the screens' level and never rises on a reading taken while
    /// busy. A power-on has no step: the estimate, once there is one, and else no saving.
    pub(super) fn battery_saver(&self) -> bool {
        saver(self.ui.battery_saver, self.shown_step())
    }

    /// The level on show in 10 % steps: the kept step, else the estimate rounded (`None` before
    /// any reading). Battery saver and the `SENDING ›` card read it.
    pub(super) fn shown_step(&self) -> Option<u8> {
        self.shown_level
            .step()
            .or_else(|| self.battery.reading().shown_percent())
    }

    /// One measurement: the estimator takes every one (the cut-off, the web floor and the
    /// transmission minimum read it), the shown level only one taken at rest.
    pub(super) fn battery_samples(&mut self, now: Millis, samples: &[u16]) {
        self.battery.update(samples);
        if !self.at_rest(now) {
            return;
        }
        if let Some(percent) = measured_percent(samples) {
            self.shown_level.rest(percent);
            self.rest_read = true;
        }
    }

    /// The low-battery warning: one tone per crossing of `P_BAT_WARN`, at
    /// `VOLUME`, on a measurement of a wake that draws anyway. A crossing found while something
    /// is on (a capture above all), at the Standby frame or around a reminder's bell waits for the
    /// next measurement of a later wake: the flag stays unset until the tone is given. No timer,
    /// no wake of its own. At or below the recording cut-off the cut-off's own toast
    /// is the warning and no tone follows it.
    pub(super) fn warn_low_battery(&mut self, fx: &mut Vec<Effect>) {
        let held = matches!(self.screen, Screen::Standby | Screen::Reminder { .. })
            || self.reminder_holds()
            || self.battery.below_cutoff();
        if !self.shown_level.warning_due() || held || self.busy_now() {
            return;
        }
        self.shown_level.mark_warned();
        fx.push(Effect::Audio(AudioCmd::Tone(ToneKind::LowBattery)));
    }

    /// The radio, the speaker and the microphone have been off for `P_BAT_REST` at `now`: a
    /// measurement taken then is a rest reading (the executor tells the field log).
    pub fn at_rest(&self, now: Millis) -> bool {
        now.saturating_since(self.busy_since) >= P_BAT_REST
    }

    /// Whether the radio, the speaker or the microphone is on now.
    fn busy_now(&self) -> bool {
        let playing = self
            .play
            .is_some_and(|play| play.state != PlayState::Stopped || play.starting);
        self.rec.is_some()
            || self.is_recording_screen()
            || playing
            || self.web.is_on()
            || self.sync_pending
            || self.web_sync_pending
            || self.joining.is_some()
            || self.tx.is_running()
    }

    /// Before an event is handled: it was on at the moment the event came, or the event says a
    /// tone or a stream just ended.
    pub(super) fn busy_on_entry(&self, event: &Event) -> bool {
        matches!(event, Event::Audio(_)) || self.busy_now()
    }

    /// After an event: it was on at the entry or is on now, or the effects turn something on.
    pub(super) fn note_busy(&mut self, now: Millis, on_entry: bool, fx: &[Effect]) {
        let turns_on = fx.iter().any(|effect| {
            matches!(
                effect,
                Effect::Audio(_) | Effect::Net(_) | Effect::Tx(_) | Effect::Org(_)
            )
        });
        if on_entry || turns_on || self.busy_now() {
            self.busy_since = now;
        }
    }

    /// The sleep sequence draws the Standby frame, which measures. When that reading cannot be
    /// at rest and none was this wake, the sleep entry measures once more.
    pub(super) fn sleep_measure(&self, now: Millis, fx: &mut Vec<Effect>) {
        if !self.rest_read && (self.busy_now() || !self.at_rest(now)) {
            fx.push(Effect::MeasureBattery);
        }
    }
}

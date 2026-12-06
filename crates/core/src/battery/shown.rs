// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The battery level the screens show: rest readings only, never rising alone.
//!
//! `ShownLevel`: rest readings, never rising alone, the RTC copy.

use super::shown_percent;
use crate::params::{P_BAT_RISE, P_BAT_SAVER, P_BAT_WARN};

/// Battery saver: `BAT SAVER` is on and the shown level is at or
/// below `P_BAT_SAVER`. Without a level there is no saving: a session may start.
pub const fn saver(on: bool, shown: Option<u8>) -> bool {
    match shown {
        Some(percent) => on && percent <= P_BAT_SAVER,
        None => false,
    }
}

/// The low-battery mark: the level on show is at or below `P_BAT_WARN`.
pub const fn low(shown: u8) -> bool {
    shown <= P_BAT_WARN
}

/// The shown level in 10 % steps and the count of rest readings that agree on a higher one.
///
/// `saver` and `warned` are the flags of the battery saver and the low-battery warning;
/// they live here so that the copy kept across deep sleep stays four bytes.
/// The saver is not stored: it is [`saver`] of the setting and the step, so `saver` stays 0.
/// `warned` is the warning's edge: set when the tone of this
/// crossing has been given, cleared by the step rising above `P_BAT_WARN`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ShownLevel {
    step: Option<u8>,
    rising: u8,
    saver: bool,
    warned: bool,
}

impl ShownLevel {
    /// The retained copy of a level that was never read (power-on): all zero bytes, which is what
    /// a cleared RTC memory holds.
    pub const EMPTY: [u8; 4] = [0; 4];

    pub const fn new() -> ShownLevel {
        ShownLevel {
            step: None,
            rising: 0,
            saver: false,
            warned: false,
        }
    }

    /// The step on show (0, 10, …, 100); `None` before the first rest reading since power-on.
    pub const fn step(&self) -> Option<u8> {
        self.step
    }

    /// Takes one rest reading, `percent` being the measurement on its own (not smoothed), and
    /// returns whether the shown step changed. The first reading sets the step, a lower one
    /// lowers it at once, a higher one raises it only as the `P_BAT_RISE`-th in a row, an equal
    /// one starts the count again.
    pub fn rest(&mut self, percent: u8) -> bool {
        let reading = shown_percent(percent);
        let Some(step) = self.step else {
            self.set(reading);
            return true;
        };
        if reading < step {
            self.set(reading);
            return true;
        }
        if reading == step {
            self.rising = 0;
            return false;
        }
        self.rising += 1;
        if self.rising < P_BAT_RISE {
            return false;
        }
        self.set(reading);
        true
    }

    fn set(&mut self, step: u8) {
        self.step = Some(step);
        self.rising = 0;
        if !low(step) {
            self.warned = false;
        }
    }

    /// The step is at or below `P_BAT_WARN` and the warning tone of this crossing was not given
    /// yet: a fall through the level, or a level found there after a power-on.
    pub const fn warning_due(&self) -> bool {
        !self.warned && matches!(self.step, Some(step) if low(step))
    }

    /// The tone of this crossing was given: no second one until the step has been above
    /// `P_BAT_WARN` again.
    pub fn mark_warned(&mut self) {
        self.warned = true;
    }

    /// The copy kept across deep sleep: the step as `step / 10 + 1` (0 for none), the count of
    /// rising readings, and the two flags as 0 or 1.
    pub const fn retain(&self) -> [u8; 4] {
        let step = match self.step {
            Some(step) => step / 10 + 1,
            None => 0,
        };
        [step, self.rising, self.saver as u8, self.warned as u8]
    }

    /// The level of a retained copy; a copy that cannot have come from [`ShownLevel::retain`]
    /// (the RTC memory after a brown-out) gives the empty level.
    pub fn restore(bytes: [u8; 4]) -> ShownLevel {
        let [step, rising, saver, warned] = bytes;
        let valid = step <= 11 && rising < P_BAT_RISE && saver <= 1 && warned <= 1;
        if !valid {
            return ShownLevel::new();
        }
        let step = step.checked_sub(1).map(|s| s * 10);
        ShownLevel {
            step,
            rising,
            saver: saver == 1,
            warned: warned == 1 && step.is_some_and(low),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_saver_holds_at_and_below_p_bat_saver_while_the_setting_is_on() {
        assert!(saver(true, Some(P_BAT_SAVER)), "20 % is in");
        assert!(saver(true, Some(10)));
        assert!(saver(true, Some(0)));
        assert!(!saver(true, Some(P_BAT_SAVER + 10)), "30 % is out");
        assert!(!saver(true, Some(100)));
        assert!(!saver(false, Some(10)), "BAT SAVER OFF at any level");
        assert!(!saver(false, Some(0)));
        assert!(!saver(true, None), "no level, no saving");
    }

    fn after(readings: &[u8]) -> ShownLevel {
        let mut level = ShownLevel::new();
        for &reading in readings {
            level.rest(reading);
        }
        level
    }

    #[test]
    fn the_first_rest_reading_sets_the_step() {
        let mut level = ShownLevel::new();
        assert_eq!(level.step(), None);
        assert!(level.rest(83));
        assert_eq!(level.step(), Some(80));
    }

    #[test]
    fn a_lower_reading_lowers_the_step_at_once() {
        let mut level = after(&[80]);
        assert!(level.rest(70));
        assert_eq!(level.step(), Some(70));
    }

    #[test]
    fn a_higher_reading_needs_p_bat_rise_readings_in_a_row() {
        let mut level = after(&[80]);
        assert!(!level.rest(90));
        assert_eq!(level.step(), Some(80));
        assert!(level.rest(90));
        assert_eq!(level.step(), Some(90));
    }

    #[test]
    fn an_equal_reading_starts_the_count_again() {
        let level = after(&[80, 90, 80, 90]);
        assert_eq!(level.step(), Some(80));
        let level = after(&[80, 90, 80, 90, 90]);
        assert_eq!(level.step(), Some(90));
    }

    #[test]
    fn a_lower_reading_between_two_higher_ones_starts_the_count_again() {
        let level = after(&[80, 90, 70, 90]);
        assert_eq!(level.step(), Some(70));
    }

    #[test]
    fn a_rise_by_two_steps_is_taken_at_the_step_of_the_second_reading() {
        let level = after(&[50, 70, 80]);
        assert_eq!(level.step(), Some(80));
    }

    #[test]
    fn the_readings_are_compared_by_their_shown_step() {
        let level = after(&[80, 84, 76, 83]);
        assert_eq!(level.step(), Some(80));
    }

    #[test]
    fn the_retained_copy_restores_the_same_level() {
        for readings in [&[][..], &[80], &[80, 90], &[0], &[100, 40, 50]] {
            let level = after(readings);
            assert_eq!(ShownLevel::restore(level.retain()), level);
        }
        let flagged = ShownLevel {
            step: Some(10),
            rising: 1,
            saver: true,
            warned: true,
        };
        assert_eq!(ShownLevel::restore(flagged.retain()), flagged);
    }

    #[test]
    fn cleared_or_garbled_memory_restores_the_empty_level() {
        assert_eq!(ShownLevel::restore(ShownLevel::EMPTY), ShownLevel::new());
        for bytes in [
            [12, 0, 0, 0],
            [3, 2, 0, 0],
            [3, 0, 2, 0],
            [3, 0, 0, 7],
            [0xFF; 4],
        ] {
            assert_eq!(ShownLevel::restore(bytes), ShownLevel::new(), "{bytes:?}");
        }
    }

    #[test]
    fn the_warning_is_due_once_per_crossing_and_again_after_a_rise_above_p_bat_warn() {
        let mut level = after(&[30, 20]);
        assert!(!level.warning_due(), "20 % is above P_BAT_WARN");
        level.rest(10);
        assert!(level.warning_due(), "the fall to 10 % is a crossing");
        level.mark_warned();
        assert!(!level.warning_due());
        level.rest(0);
        assert!(!level.warning_due(), "a further fall is no new crossing");
        level.rest(10);
        level.rest(10);
        assert!(
            !level.warning_due(),
            "a rise within the zone is none either"
        );
        level.rest(20);
        level.rest(20);
        assert_eq!(level.step(), Some(20));
        assert!(!level.warning_due());
        level.rest(10);
        assert!(
            level.warning_due(),
            "above and down again is a new crossing"
        );
    }

    #[test]
    fn a_level_first_found_at_or_below_p_bat_warn_is_a_crossing_too() {
        assert!(after(&[10]).warning_due());
        assert!(after(&[0]).warning_due());
        assert!(!after(&[40]).warning_due());
        assert!(!ShownLevel::new().warning_due(), "no step, no warning");
    }

    #[test]
    fn the_warned_flag_survives_deep_sleep_and_only_in_the_zone() {
        let mut level = after(&[20, 10]);
        level.mark_warned();
        let kept = ShownLevel::restore(level.retain());
        assert!(!kept.warning_due());
        assert_eq!(kept.retain()[3], 1);
        // A copy with the flag above the zone cannot come from `retain`: the flag drops.
        let stray = ShownLevel::restore([5, 0, 0, 1]);
        assert_eq!(stray.step(), Some(40));
        assert_eq!(stray.retain()[3], 0);
        assert!(low(10) && low(0) && !low(20));
    }
}

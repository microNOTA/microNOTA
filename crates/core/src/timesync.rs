// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The cool-down after a failed time sync.
//!
//! The clock is not set when this matters, so the time of the last failure is remembered as
//! system-uptime seconds (`Settings::last_sync_failure`). Uptime keeps counting through deep
//! sleep but restarts from zero after a power loss, which the gate recognises.

use crate::params::P_TIMESYNC_COOLDOWN;

/// `P_TIMESYNC_COOLDOWN` in whole seconds.
pub const fn cooldown_secs() -> u64 {
    P_TIMESYNC_COOLDOWN.get() / 1000
}

/// Whether a time sync may start now.
///
/// `true` when no failure is stored; when the stored time lies in the future (`now < last`: the
/// device lost power and uptime restarted, so the old failure says nothing); or when at least
/// `cooldown_s` seconds have passed since it.
pub const fn may_attempt(now_uptime_s: u64, last_failure: Option<u64>, cooldown_s: u64) -> bool {
    match last_failure {
        None => true,
        Some(last) => now_uptime_s < last || now_uptime_s - last >= cooldown_s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const COOLDOWN: u64 = 21_600;

    #[test]
    fn the_cool_down_is_six_hours() {
        assert_eq!(cooldown_secs(), COOLDOWN);
    }

    #[test]
    fn nothing_stored_allows_an_attempt() {
        assert!(may_attempt(0, None, COOLDOWN));
        assert!(may_attempt(5, None, COOLDOWN));
        assert!(may_attempt(u64::MAX, None, COOLDOWN));
    }

    #[test]
    fn inside_the_cool_down_there_is_no_attempt() {
        for now in [1_000, 1_001, 10_000, 1_000 + COOLDOWN - 1] {
            assert!(!may_attempt(now, Some(1_000), COOLDOWN), "now {now}");
        }
    }

    #[test]
    fn the_cool_down_ends_exactly_after_its_length() {
        assert!(!may_attempt(1_000 + COOLDOWN - 1, Some(1_000), COOLDOWN));
        assert!(may_attempt(1_000 + COOLDOWN, Some(1_000), COOLDOWN));
        assert!(may_attempt(1_000 + COOLDOWN + 1, Some(1_000), COOLDOWN));
        assert!(may_attempt(u64::MAX, Some(0), COOLDOWN));
    }

    #[test]
    fn a_failure_in_the_same_second_blocks_the_next_attempt() {
        assert!(!may_attempt(1_000, Some(1_000), COOLDOWN));
        assert!(!may_attempt(0, Some(0), COOLDOWN));
    }

    #[test]
    fn a_stored_time_in_the_future_means_power_was_lost() {
        assert!(may_attempt(10, Some(11), COOLDOWN));
        assert!(may_attempt(0, Some(50_000), COOLDOWN));
        assert!(may_attempt(100, Some(u64::MAX), COOLDOWN));
    }

    #[test]
    fn a_zero_cool_down_never_blocks() {
        assert!(may_attempt(1_000, Some(1_000), 0));
        assert!(may_attempt(1_000, Some(999), 0));
    }

    proptest! {
        #[test]
        fn matches_the_plain_rule_and_never_panics(
            now in any::<u64>(),
            last in prop::option::of(any::<u64>()),
            cooldown in any::<u64>(),
        ) {
            let expected = match last {
                None => true,
                Some(l) if now < l => true,
                Some(l) => u128::from(now) - u128::from(l) >= u128::from(cooldown),
            };
            prop_assert_eq!(may_attempt(now, last, cooldown), expected);
        }

        #[test]
        fn once_open_the_gate_stays_open_as_uptime_grows(
            last in any::<u64>(),
            first in any::<u64>(),
            extra in 0u64..1_000_000,
            cooldown in any::<u64>(),
        ) {
            let later = first.saturating_add(extra);
            if first >= last && may_attempt(first, Some(last), cooldown) {
                prop_assert!(may_attempt(later, Some(last), cooldown));
            }
        }
    }
}

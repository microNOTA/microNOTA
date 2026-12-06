// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The failed-try lockout: one counter for logins and one for bearer
//! tokens, each shared by every client. In RAM only: a new web mode starts with zero.
//!
//! `Lockout` has `check`, `failure` and `success`.

use crate::params::{P_AUTH_LOCK, P_AUTH_TRIES};
use crate::time::Millis;

/// A try refused because the wait is not over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Locked {
    /// The monotonic moment the next try is accepted.
    pub until: Millis,
    /// The wait that is left at the moment asked.
    pub remaining: Millis,
}

/// After `P_AUTH_TRIES` failures in a row the next try waits `P_AUTH_LOCK`; each further failure
/// starts the wait again; a success resets the count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Lockout {
    fails: u32,
    until: Option<Millis>,
}

impl Lockout {
    pub fn new() -> Lockout {
        Lockout::default()
    }

    /// Whether a try may be judged at `now`. A refused try is not a failure and does not move
    /// the wait; not even the right password gets in while it lasts.
    pub fn check(&self, now: Millis) -> Result<(), Locked> {
        match self.until {
            Some(until) if now < until => Err(Locked {
                until,
                remaining: until.saturating_since(now),
            }),
            _ => Ok(()),
        }
    }

    /// A try that was judged and failed, at `now`.
    pub fn failure(&mut self, now: Millis) {
        self.fails = self.fails.saturating_add(1);
        if self.fails >= P_AUTH_TRIES {
            self.until = Some(now.saturating_add(P_AUTH_LOCK));
        }
    }

    /// A try that was judged and passed.
    pub fn success(&mut self) {
        *self = Lockout::new();
    }

    /// The failures in a row so far.
    pub fn fails(&self) -> u32 {
        self.fails
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCK_MS: u64 = P_AUTH_LOCK.get();

    fn fail_n(l: &mut Lockout, n: u32, now: Millis) {
        for _ in 0..n {
            assert_eq!(l.check(now), Ok(()));
            l.failure(now);
        }
    }

    #[test]
    fn the_tries_before_the_limit_are_free() {
        let mut l = Lockout::new();
        let now = Millis::new(1_000);
        fail_n(&mut l, P_AUTH_TRIES - 1, now);
        assert_eq!(l.fails(), P_AUTH_TRIES - 1);
        assert_eq!(l.check(now), Ok(()));
    }

    #[test]
    fn the_last_allowed_failure_starts_the_wait() {
        let mut l = Lockout::new();
        let now = Millis::new(1_000);
        fail_n(&mut l, P_AUTH_TRIES, now);
        let until = Millis::new(1_000 + LOCK_MS);
        assert_eq!(
            l.check(now),
            Err(Locked {
                until,
                remaining: P_AUTH_LOCK
            })
        );
    }

    #[test]
    fn the_wait_ends_exactly_at_its_moment() {
        let mut l = Lockout::new();
        fail_n(&mut l, P_AUTH_TRIES, Millis::new(1_000));
        let almost = Millis::new(1_000 + LOCK_MS - 1);
        assert_eq!(l.check(almost).unwrap_err().remaining, Millis::new(1));
        assert_eq!(l.check(Millis::new(1_000 + LOCK_MS)), Ok(()));
        assert_eq!(l.check(Millis::new(1_000 + LOCK_MS + 5)), Ok(()));
    }

    #[test]
    fn refused_tries_do_not_move_the_wait() {
        let mut l = Lockout::new();
        fail_n(&mut l, P_AUTH_TRIES, Millis::new(0));
        // the caller asks again and again and does not report failures for refused tries
        for t in [1, 1_000, LOCK_MS - 1] {
            assert!(l.check(Millis::new(t)).is_err());
        }
        assert_eq!(l.fails(), P_AUTH_TRIES);
        assert_eq!(l.check(Millis::new(LOCK_MS)), Ok(()));
    }

    #[test]
    fn each_further_failure_starts_the_wait_again() {
        let mut l = Lockout::new();
        fail_n(&mut l, P_AUTH_TRIES, Millis::new(0));
        let later = Millis::new(LOCK_MS + 10);
        assert_eq!(l.check(later), Ok(()));
        l.failure(later);
        assert_eq!(
            l.check(later).unwrap_err().until,
            Millis::new(LOCK_MS + 10 + LOCK_MS)
        );
        let again = Millis::new(2 * LOCK_MS + 10);
        assert_eq!(l.check(again), Ok(()));
        l.failure(again);
        assert!(l.check(again).is_err());
        assert_eq!(l.fails(), P_AUTH_TRIES + 2);
    }

    #[test]
    fn a_success_resets_the_count() {
        let mut l = Lockout::new();
        fail_n(&mut l, P_AUTH_TRIES - 1, Millis::new(0));
        l.success();
        assert_eq!(l, Lockout::new());
        fail_n(&mut l, P_AUTH_TRIES - 1, Millis::new(0));
        assert_eq!(l.check(Millis::new(0)), Ok(()), "the count started over");
    }

    #[test]
    fn a_success_after_the_wait_clears_it_for_good() {
        let mut l = Lockout::new();
        fail_n(&mut l, P_AUTH_TRIES, Millis::new(0));
        let later = Millis::new(LOCK_MS);
        assert_eq!(l.check(later), Ok(()));
        l.success();
        l.failure(later);
        assert_eq!(
            l.check(later),
            Ok(()),
            "one failure after a success is free"
        );
    }

    #[test]
    fn the_two_kinds_count_apart() {
        let mut logins = Lockout::new();
        let tokens = Lockout::new();
        fail_n(&mut logins, P_AUTH_TRIES, Millis::new(0));
        assert!(logins.check(Millis::new(1)).is_err());
        assert_eq!(tokens.check(Millis::new(1)), Ok(()));
    }

    #[test]
    fn the_count_and_the_moment_do_not_overflow() {
        let mut l = Lockout {
            fails: u32::MAX,
            until: None,
        };
        let end = Millis::new(u64::MAX - 1);
        l.failure(end);
        assert_eq!(l.fails(), u32::MAX);
        assert!(l.check(end).is_err());
    }
}

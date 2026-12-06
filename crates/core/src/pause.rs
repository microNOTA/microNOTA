// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The yield point of the long passes of the `app` thread.
//!
//! A pass over a thousand imported records is milliseconds on the host and seconds on the board;
//! run without a break on the `app` thread it starves the idle task and the task watchdog restarts
//! the chip. The core cannot sleep or feed a watchdog, so the firmware installs one function and
//! every pass that reads a [`Packed`](crate::packed::Packed) list calls [`point`] per record. With
//! nothing installed (the host, the sim, the tests) a point is one atomic load.
//!
//! [`WaitFloor`] is the second layer under the same rule: the `app`
//! thread's wait for the next deadline is never zero twice in a row, so a deadline that a turn leaves
//! in the past cannot keep the thread from blocking.

use std::sync::OnceLock;

use crate::time::Millis;

static HOOK: OnceLock<fn()> = OnceLock::new();

/// Installs the function that [`point`] calls; the first one stays. Returns whether this one did.
pub fn install(hook: fn()) -> bool {
    HOOK.set(hook).is_ok()
}

/// A place in a long pass where the thread may be given up for a moment.
#[inline]
pub fn point() {
    if let Some(hook) = HOOK.get() {
        hook();
    }
}

/// What the executor asks `recv_timeout` for. A past deadline is a wait of zero once (it is handled
/// by the turn that follows); a second zero in a row means the turn left it behind, and the wait is
/// one millisecond instead, so the thread blocks and the idle task runs.
#[derive(Debug, Default)]
pub struct WaitFloor {
    zero_before: bool,
}

impl WaitFloor {
    /// The wait for a deadline `due_in` from now (`None`: no deadline), floored.
    pub fn wait(&mut self, due_in: Option<Millis>) -> Option<Millis> {
        let Some(wait) = due_in else {
            self.zero_before = false;
            return None;
        };
        if wait != Millis::ZERO {
            self.zero_before = false;
            return Some(wait);
        }
        if std::mem::replace(&mut self.zero_before, true) {
            Some(Millis::new(1))
        } else {
            Some(wait)
        }
    }

    /// An event arrived or no deadline is left: the next zero is a first one again.
    pub fn reset(&mut self) {
        self.zero_before = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Option<Millis> {
        Some(Millis::new(n))
    }

    #[test]
    fn a_wait_of_zero_is_asked_once_and_then_one_millisecond() {
        let mut floor = WaitFloor::default();
        assert_eq!(floor.wait(ms(0)), ms(0), "a deadline that just passed");
        assert_eq!(floor.wait(ms(0)), ms(1), "left behind by the turn");
        assert_eq!(floor.wait(ms(0)), ms(1), "and stays floored");
    }

    #[test]
    fn a_real_wait_or_an_event_makes_the_next_zero_a_first_one() {
        let mut floor = WaitFloor::default();
        assert_eq!(floor.wait(ms(0)), ms(0));
        assert_eq!(floor.wait(ms(250)), ms(250));
        assert_eq!(floor.wait(ms(0)), ms(0));
        floor.reset();
        assert_eq!(floor.wait(ms(0)), ms(0));
        assert_eq!(floor.wait(None), None, "no deadline, no wait");
        assert_eq!(
            floor.wait(ms(0)),
            ms(0),
            "no deadline also ends a run of zeros"
        );
    }
}

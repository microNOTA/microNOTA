// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The virtual monotonic clock.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use nota_core::{Clock, Millis};

/// `n` milliseconds, to write scripts as `press(Button::A, ms(120))`.
pub const fn ms(n: u64) -> Millis {
    Millis::new(n)
}

/// Time since "boot", moved only by the test or the rig. Clones share one time.
#[derive(Debug, Clone, Default)]
pub struct SimClock {
    now: Arc<AtomicU64>,
}

impl SimClock {
    pub fn new() -> SimClock {
        SimClock::default()
    }

    /// Moves time forward to `t`; time never runs backwards, so an earlier `t` changes nothing.
    pub fn advance_to(&self, t: Millis) {
        self.now.fetch_max(t.get(), Ordering::SeqCst);
    }

    pub fn advance_by(&self, by: Millis) {
        self.now.fetch_add(by.get(), Ordering::SeqCst);
    }
}

impl Clock for SimClock {
    fn now(&self) -> Millis {
        Millis::new(self.now.load(Ordering::SeqCst))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_at_zero_and_clones_share_the_time() {
        let a = SimClock::new();
        let b = a.clone();
        assert_eq!(a.now(), Millis::ZERO);
        b.advance_by(ms(40));
        assert_eq!(a.now(), ms(40));
    }

    #[test]
    fn never_runs_backwards() {
        let clock = SimClock::new();
        clock.advance_to(ms(500));
        clock.advance_to(ms(200));
        assert_eq!(clock.now(), ms(500));
        clock.advance_to(ms(900));
        assert_eq!(clock.now(), ms(900));
    }
}

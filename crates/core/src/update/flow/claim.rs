// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Who has the buttons while an update runs: [`Claim`] is the one word the application's
//! gesture and the install thread share. A gesture that asks for a recording (or the owner's stop) `halt`s the run; the thread's
//! `take` (the keeping, from which the buttons are the update's) succeeds only if nobody halted first, and a `halt` after it is refused, so a
//! restart can never cut a recording that began in the gap between the thread's last poll and the keeping. Both are one compare-and-swap.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

const FREE: u8 = 0;
const HALTED: u8 = 1;
const TAKEN: u8 = 2;

/// The shared word; clones are the same claim.
#[derive(Debug, Clone, Default)]
pub struct Claim(Arc<AtomicU8>);

impl PartialEq for Claim {
    fn eq(&self, other: &Claim) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Claim {}

impl Claim {
    pub fn new() -> Claim {
        Claim::default()
    }

    /// The application asks the run to stop (a recording gesture, the owner's stop). `false`: the update has taken the buttons already,
    /// the gesture is the update's to ignore.
    pub fn halt(&self) -> bool {
        match self
            .0
            .compare_exchange(FREE, HALTED, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => true,
            Err(now) => now == HALTED,
        }
    }

    /// The halt is withdrawn (the recording it was for was refused). Does nothing once the buttons are taken.
    pub fn resume(&self) {
        let _ = self
            .0
            .compare_exchange(HALTED, FREE, Ordering::AcqRel, Ordering::Acquire);
    }

    /// The thread takes the buttons for the keeping and the hand-over. `false`: a halt came first, nothing is kept or handed over.
    pub fn take(&self) -> bool {
        match self
            .0
            .compare_exchange(FREE, TAKEN, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => true,
            Err(now) => now == TAKEN,
        }
    }

    /// A halt is asked for: the download stops at its next poll, a read in progress within a second.
    pub fn halted(&self) -> bool {
        self.0.load(Ordering::Acquire) == HALTED
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_halt_before_the_taking_wins_and_one_after_it_is_refused() {
        let claim = Claim::new();
        assert!(claim.halt() && claim.halted());
        assert!(!claim.take(), "the halt came first: nothing is kept");
        assert!(claim.halt(), "asking twice is the same ask");

        let claim = Claim::new();
        assert!(claim.take());
        assert!(!claim.halt(), "the buttons are the update's now");
        assert!(!claim.halted());
    }

    #[test]
    fn a_withdrawn_halt_lets_the_run_take_the_buttons() {
        let claim = Claim::new();
        assert!(claim.halt());
        claim.resume();
        assert!(!claim.halted());
        assert!(claim.take());
        claim.resume();
        assert!(!claim.halt(), "a taken claim is not given back by resume");
    }

    #[test]
    fn clones_are_one_claim() {
        let a = Claim::new();
        let b = a.clone();
        assert_eq!(a, b);
        assert!(b.halt());
        assert!(a.halted());
        assert_ne!(a, Claim::new());
    }
}

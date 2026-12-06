// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A shared, time-stamped record of what happened, for assertions on order and timing.

use std::sync::{Arc, Mutex, MutexGuard};

use nota_core::{Clock, Millis};

use crate::clock::SimClock;

/// One entry with the virtual time at which it was recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logged<T> {
    pub at: Millis,
    pub item: T,
}

/// Append-only log stamped with a [`SimClock`]. Clones share the entries. The app tasks record
/// their `Effect`s here; the fake ports record their calls (`PortLog`).
#[derive(Debug)]
pub struct Log<T> {
    clock: SimClock,
    entries: Arc<Mutex<Vec<Logged<T>>>>,
}

impl<T> Clone for Log<T> {
    fn clone(&self) -> Log<T> {
        Log {
            clock: self.clock.clone(),
            entries: Arc::clone(&self.entries),
        }
    }
}

impl<T> Log<T> {
    pub fn new(clock: &SimClock) -> Log<T> {
        Log {
            clock: clock.clone(),
            entries: Arc::default(),
        }
    }

    fn entries(&self) -> MutexGuard<'_, Vec<Logged<T>>> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn record(&self, item: T) {
        let at = self.clock.now();
        self.entries().push(Logged { at, item });
    }

    pub fn len(&self) -> usize {
        self.entries().len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries().is_empty()
    }

    /// Removes and returns everything recorded so far.
    pub fn take(&self) -> Vec<Logged<T>> {
        std::mem::take(&mut *self.entries())
    }
}

impl<T: Clone> Log<T> {
    pub fn entries_snapshot(&self) -> Vec<Logged<T>> {
        self.entries().clone()
    }

    /// The recorded items without their times.
    pub fn items(&self) -> Vec<T> {
        self.entries().iter().map(|e| e.item.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::ms;

    #[test]
    fn entries_carry_the_virtual_time_of_recording() {
        let clock = SimClock::new();
        let log = Log::new(&clock);
        log.record("a");
        clock.advance_to(ms(250));
        log.record("b");
        assert_eq!(
            log.entries_snapshot(),
            [
                Logged {
                    at: ms(0),
                    item: "a"
                },
                Logged {
                    at: ms(250),
                    item: "b"
                }
            ]
        );
        assert_eq!(log.items(), ["a", "b"]);
    }

    #[test]
    fn clones_share_and_take_empties() {
        let clock = SimClock::new();
        let log = Log::new(&clock);
        let other = log.clone();
        other.record(1);
        assert_eq!(log.len(), 1);
        assert_eq!(log.take().len(), 1);
        assert!(other.is_empty());
    }
}

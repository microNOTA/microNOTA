// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The server's activity: what the executor reads when the idle
//! deadline expires (`Effect::QueryActivity`). Requests only touch these atomics; no event per
//! request reaches the application.
//!
//! Times are milliseconds since the server started, kept in a wrapping `u32` (the board has no
//! 64-bit atomics): ages up to 49 days come out right, far more than a web session lasts.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Instant;

use nota_core::time::Millis;
use nota_core::web;

/// Request time, open transfers and the request count, shared by the workers and the executor.
#[derive(Debug)]
pub struct Activity {
    start: Instant,
    last_ms: AtomicU32,
    transfers: AtomicU32,
    requests: AtomicU32,
}

impl Activity {
    /// No request yet: the idle time counts from now.
    pub fn new() -> Activity {
        Activity::starting_at(Instant::now())
    }

    pub fn starting_at(start: Instant) -> Activity {
        Activity {
            start,
            last_ms: AtomicU32::new(0),
            transfers: AtomicU32::new(0),
            requests: AtomicU32::new(0),
        }
    }

    /// A request arrived.
    pub fn request(&self) {
        self.request_at(Instant::now());
    }

    pub fn request_at(&self, at: Instant) {
        self.requests.fetch_add(1, Ordering::Relaxed);
        self.touch(at);
    }

    /// A recording is being sent: it counts as a visitor until the guard is dropped, and its
    /// end counts as the last request (a long playback is not idle time).
    pub fn transfer(self: &Arc<Self>) -> Transfer {
        self.transfers.fetch_add(1, Ordering::AcqRel);
        Transfer {
            activity: Arc::clone(self),
        }
    }

    pub fn requests(&self) -> u32 {
        self.requests.load(Ordering::Relaxed)
    }

    /// The requests counted since the last call, and the count starts again (debug telemetry
    /// adds them up over web sessions).
    pub fn take_requests(&self) -> u32 {
        self.requests.swap(0, Ordering::Relaxed)
    }

    /// What the application's idle rule needs.
    pub fn snapshot(&self) -> web::Activity {
        self.snapshot_at(Instant::now())
    }

    pub fn snapshot_at(&self, at: Instant) -> web::Activity {
        let idle = self
            .ms(at)
            .wrapping_sub(self.last_ms.load(Ordering::Acquire));
        web::Activity {
            idle_for: Millis::new(u64::from(idle)),
            transfers: self.transfers.load(Ordering::Acquire),
        }
    }

    fn touch(&self, at: Instant) {
        self.last_ms.store(self.ms(at), Ordering::Release);
    }

    /// Milliseconds since the start, wrapping (deliberately truncated to 32 bits).
    fn ms(&self, at: Instant) -> u32 {
        at.saturating_duration_since(self.start).as_millis() as u32
    }
}

impl Default for Activity {
    fn default() -> Activity {
        Activity::new()
    }
}

/// An open transfer; dropping it ends the transfer.
#[derive(Debug)]
pub struct Transfer {
    activity: Arc<Activity>,
}

impl Drop for Transfer {
    fn drop(&mut self) {
        self.activity.touch(Instant::now());
        self.activity.transfers.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn idle_counts_from_the_start_then_from_the_last_request() {
        let start = Instant::now();
        let activity = Activity::starting_at(start);
        assert_eq!(
            activity.snapshot_at(start + secs(90)).idle_for,
            Millis::from_secs(90)
        );
        activity.request_at(start + secs(100));
        activity.request_at(start + secs(240));
        let now = activity.snapshot_at(start + secs(300));
        assert_eq!(now.idle_for, Millis::from_secs(60));
        assert_eq!(now.transfers, 0);
        assert_eq!(activity.requests(), 2);
    }

    #[test]
    fn taken_requests_are_counted_once() {
        let activity = Activity::new();
        activity.request();
        activity.request();
        assert_eq!(activity.take_requests(), 2);
        assert_eq!(activity.take_requests(), 0);
        activity.request();
        assert_eq!(activity.take_requests(), 1);
        assert_eq!(activity.requests(), 0);
    }

    #[test]
    fn a_transfer_counts_until_its_guard_is_dropped() {
        let activity = Arc::new(Activity::new());
        let one = activity.transfer();
        let two = activity.transfer();
        assert_eq!(activity.snapshot().transfers, 2);
        drop(one);
        assert_eq!(activity.snapshot().transfers, 1);
        drop(two);
        assert_eq!(activity.snapshot().transfers, 0);
    }

    #[test]
    fn the_end_of_a_transfer_is_activity() {
        let start = Instant::now() - secs(600);
        let activity = Arc::new(Activity::starting_at(start));
        activity.request_at(start);
        drop(activity.transfer());
        assert!(activity.snapshot().idle_for < Millis::from_secs(5));
    }

    #[test]
    fn ages_survive_the_wrap_of_the_millisecond_counter() {
        let start = Instant::now();
        let activity = Activity::starting_at(start);
        let wrap = Duration::from_millis(u64::from(u32::MAX));
        activity.request_at(start + wrap - secs(10));
        let idle = activity.snapshot_at(start + wrap + secs(20)).idle_for;
        assert_eq!(idle, Millis::from_secs(30));
    }

    #[test]
    fn counted_from_several_threads() {
        let activity = Arc::new(Activity::new());
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let activity = Arc::clone(&activity);
                std::thread::spawn(move || {
                    for _ in 0..250 {
                        let _transfer = activity.transfer();
                        activity.request();
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().expect("thread");
        }
        assert_eq!(activity.requests(), 1000);
        assert_eq!(activity.snapshot().transfers, 0);
    }
}

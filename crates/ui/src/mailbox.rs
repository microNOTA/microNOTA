// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The latest-wins mailbox between the `app` and the `ui` thread: the sender never waits, and while the panel is busy a newer scene replaces an older
//! one that was not taken yet, so a slow refresh never works through stale frames.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

struct Slot<T> {
    value: Option<T>,
    replaced: u32,
    /// Set by [`Mailbox::poke`], taken by the next [`Mailbox::wait_timeout`].
    poked: bool,
}

/// One slot that holds the newest value. Share it with an `Arc`.
pub struct Mailbox<T> {
    slot: Mutex<Slot<T>>,
    posted: Condvar,
}

impl<T> Default for Mailbox<T> {
    fn default() -> Self {
        Mailbox::new()
    }
}

impl<T> Mailbox<T> {
    pub const fn new() -> Mailbox<T> {
        Mailbox {
            slot: Mutex::new(Slot {
                value: None,
                replaced: 0,
                poked: false,
            }),
            posted: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Slot<T>> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts `value` in the slot and wakes the receiver. A value that was waiting there is dropped;
    /// the answer says whether that happened. Never blocks for long.
    pub fn post(&self, value: T) -> bool {
        let mut slot = self.lock();
        let replaced = slot.value.replace(value).is_some();
        if replaced {
            slot.replaced += 1;
        }
        drop(slot);
        self.posted.notify_one();
        replaced
    }

    /// As [`Mailbox::post`], but a value that was waiting is not simply dropped: `merge(old, new)`
    /// makes the value that stays (a newer frame keeps what the older one asked for).
    pub fn post_merged(&self, value: T, merge: impl FnOnce(T, T) -> T) -> bool {
        let mut slot = self.lock();
        let (value, replaced) = match slot.value.take() {
            Some(old) => (merge(old, value), true),
            None => (value, false),
        };
        slot.value = Some(value);
        if replaced {
            slot.replaced += 1;
        }
        drop(slot);
        self.posted.notify_one();
        replaced
    }

    /// Blocks until a value is there and takes it.
    pub fn wait(&self) -> T {
        let mut slot = self.lock();
        loop {
            if let Some(value) = slot.value.take() {
                return value;
            }
            slot = self
                .posted
                .wait(slot)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Blocks until a value is there and takes it, or until `limit` has passed or a
    /// [`poke`](Mailbox::poke) came (`None`).
    pub fn wait_timeout(&self, limit: Duration) -> Option<T> {
        let slot = self.lock();
        let (mut slot, _) = self
            .posted
            .wait_timeout_while(slot, limit, |slot| slot.value.is_none() && !slot.poked)
            .unwrap_or_else(PoisonError::into_inner);
        slot.poked = false;
        slot.value.take()
    }

    /// Ends a [`wait_timeout`](Mailbox::wait_timeout) early without a value, so that the receiver
    /// looks at a flag the sender set (the sleep sequence ends the panel's hold).
    pub fn poke(&self) {
        self.lock().poked = true;
        self.posted.notify_one();
    }

    /// Takes the value if there is one.
    pub fn try_take(&self) -> Option<T> {
        self.lock().value.take()
    }

    /// How many values were replaced before anybody took them, since the start.
    pub fn replaced(&self) -> u32 {
        self.lock().replaced
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn a_posted_value_is_taken_once() {
        let mailbox = Mailbox::new();
        assert!(!mailbox.post(1));
        assert_eq!(mailbox.wait(), 1);
        assert_eq!(mailbox.try_take(), None);
        assert_eq!(mailbox.replaced(), 0);
    }

    #[test]
    fn a_wait_with_a_limit_ends_without_a_value() {
        let mailbox: Mailbox<u8> = Mailbox::new();
        assert_eq!(mailbox.wait_timeout(Duration::from_millis(20)), None);
        mailbox.post(7);
        assert_eq!(mailbox.wait_timeout(Duration::from_millis(20)), Some(7));
    }

    #[test]
    fn a_poke_ends_a_long_wait_at_once_and_is_taken_with_it() {
        let mailbox: Arc<Mailbox<u8>> = Arc::new(Mailbox::new());
        let receiver = {
            let mailbox = Arc::clone(&mailbox);
            thread::spawn(move || {
                let started = std::time::Instant::now();
                let value = mailbox.wait_timeout(Duration::from_secs(30));
                (value, started.elapsed())
            })
        };
        thread::sleep(Duration::from_millis(30));
        mailbox.poke();
        let (value, waited) = receiver.join().expect("receiver");
        assert_eq!(value, None);
        assert!(waited < Duration::from_secs(5), "{waited:?}");
        // the poke was used up: the next wait runs to its limit
        assert_eq!(mailbox.wait_timeout(Duration::from_millis(20)), None);
        mailbox.post(3);
        mailbox.poke();
        assert_eq!(
            mailbox.wait_timeout(Duration::from_millis(20)),
            Some(3),
            "a value is not lost to a poke"
        );
    }

    #[test]
    fn the_newest_value_replaces_an_older_one_that_was_not_taken() {
        let mailbox = Mailbox::new();
        assert!(!mailbox.post("a"));
        assert!(mailbox.post("b"));
        assert!(mailbox.post("c"));
        assert_eq!(mailbox.wait(), "c");
        assert_eq!(mailbox.replaced(), 2);
        assert!(!mailbox.post("d"));
        assert_eq!(mailbox.replaced(), 2);
    }

    #[test]
    fn a_merged_post_keeps_what_the_replaced_value_carried() {
        let mailbox = Mailbox::new();
        let sum = |old: u32, new: u32| old + new;
        assert!(!mailbox.post_merged(1, sum));
        assert!(mailbox.post_merged(10, sum));
        assert!(mailbox.post_merged(100, sum));
        assert_eq!(mailbox.wait(), 111);
        assert_eq!(mailbox.replaced(), 2);
        assert!(!mailbox.post_merged(5, sum));
        assert_eq!(mailbox.wait(), 5);
    }

    #[test]
    fn a_waiting_receiver_wakes_for_a_post() {
        let mailbox = Arc::new(Mailbox::new());
        let receiver = {
            let mailbox = Arc::clone(&mailbox);
            thread::spawn(move || mailbox.wait())
        };
        thread::sleep(Duration::from_millis(30));
        mailbox.post(7);
        assert_eq!(receiver.join().ok(), Some(7));
    }

    #[test]
    fn a_value_posted_before_the_wait_is_not_lost() {
        let mailbox = Arc::new(Mailbox::new());
        mailbox.post(9);
        let receiver = {
            let mailbox = Arc::clone(&mailbox);
            thread::spawn(move || mailbox.wait())
        };
        assert_eq!(receiver.join().ok(), Some(9));
    }

    #[test]
    fn a_slow_receiver_only_ever_sees_increasing_values() {
        let mailbox = Arc::new(Mailbox::new());
        let sender = {
            let mailbox = Arc::clone(&mailbox);
            thread::spawn(move || {
                for n in 1..=200u32 {
                    mailbox.post(n);
                }
            })
        };
        let mut last = 0;
        while last < 200 {
            let n = mailbox.wait();
            assert!(n > last, "{n} after {last}");
            last = n;
            thread::sleep(Duration::from_millis(1));
        }
        assert!(sender.join().is_ok());
    }
}

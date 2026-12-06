// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A session's tries per memo and the memo's session budget, shared by transcription (`P_TX_TRIES`, `P_TX_TIMEOUT`) and organising
//! (`P_ORG_TRIES`, `P_ORG_TIMEOUT`).
//!
//! [`Tries`] counts the attempts of the running session, never more than the cap, and keeps how
//! long the memo's attempts and waits took against `K_TX_MEMO_SESSION`. A failed attempt
//! ([`Tries::failed`]) says by its [`Reach`] what it is worth: one that never reached the service
//! counts for nothing, a timed-out one is the memo's last of the session, an answered one gets
//! another try only within the cap and the budget. A memo that failed in a way that counts is
//! settled once ([`Tries::settle`]): the number of failed sessions in a row, and whether that
//! sets it aside (`P_SET_ASIDE`). The retry wait is per memo ([`Tries::ready`]).

use std::collections::BTreeMap;

use crate::params::{K_TX_MEMO_SESSION, P_SET_ASIDE};
use crate::recording::RecordingId;
use crate::time::{Millis, UnixSecs};
use crate::transcribe::answer::{Class, Reach};

/// What a failed attempt was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failure {
    pub class: Class,
    pub reach: Reach,
    /// The wait before another attempt of the same memo.
    pub wait: Millis,
}

/// What a failed attempt leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Another attempt of the memo at this moment (its wait is the memo's own).
    Again { due: Millis },
    /// The memo is done for this session.
    Done,
}

/// The memo's failed session, to be written once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settled {
    /// The failed sessions in a row, this one included.
    pub fails: u8,
    /// The last counted failure.
    pub class: Class,
    /// When it happened (`None`: the clock was never set).
    pub at: Option<UnixSecs>,
}

impl Settled {
    /// `P_SET_ASIDE` sessions in a row: the memo is set aside.
    pub fn aside(&self) -> bool {
        u32::from(self.fails) >= P_SET_ASIDE
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Memo {
    /// Attempts started in this session, counted or not (the cap that ends a memo's session).
    count: u8,
    /// The time of its finished attempts and of its waits.
    spent: Millis,
    /// When the attempt in flight started.
    started: Millis,
    /// Not before this moment.
    due: Option<Millis>,
    /// Nothing more of this memo in this session.
    done: bool,
    /// A counted failure of this session not yet settled.
    failed: Option<(Class, Option<UnixSecs>)>,
}

/// The tries of the running session; the session clears it when it starts and ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tries {
    max: u8,
    timeout: Millis,
    memos: BTreeMap<RecordingId, Memo>,
}

impl Tries {
    /// `max` attempts per memo and session, each given `timeout` by the request.
    pub fn new(max: u8, timeout: Millis) -> Tries {
        Tries {
            max,
            timeout,
            memos: BTreeMap::new(),
        }
    }

    pub fn clear(&mut self) {
        self.memos.clear();
    }

    /// The memo is gone or finished for good (done, deleted, failed for good).
    pub fn forget(&mut self, id: RecordingId) {
        self.memos.remove(&id);
    }

    /// Attempts of the memo in this session.
    pub fn count(&self, id: RecordingId) -> u8 {
        self.memos.get(&id).map_or(0, |m| m.count)
    }

    /// An attempt of the memo starts now.
    pub fn begin(&mut self, id: RecordingId, now: Millis) {
        let memo = self.memos.entry(id).or_insert(Memo::new(now));
        memo.count = memo.count.saturating_add(1);
        memo.started = now;
        memo.due = None;
    }

    /// A part of a long memo's request finished: the time it took was useful work
    /// and is not charged to the memo's session budget; only the time of the failed request and the
    /// waits are.
    pub fn part_done(&mut self, id: RecordingId, now: Millis) {
        if let Some(memo) = self.memos.get_mut(&id) {
            memo.started = now;
        }
    }

    /// The attempt in flight is taken back: it did not count (a service problem halted the queue,
    /// the session ended under it). A memo with no other attempt is forgotten.
    pub fn withdraw(&mut self, id: RecordingId) {
        let Some(memo) = self.memos.get_mut(&id) else {
            return;
        };
        memo.count = memo.count.saturating_sub(1);
        if memo.count == 0 {
            self.memos.remove(&id);
        }
    }

    /// The attempt in flight failed: the next step of the memo in this session.
    pub fn failed(
        &mut self,
        id: RecordingId,
        failure: Failure,
        now: Millis,
        utc: Option<UnixSecs>,
    ) -> Next {
        let (max, timeout) = (self.max, self.timeout);
        let memo = self.memos.entry(id).or_insert(Memo::new(now));
        memo.spent = memo
            .spent
            .saturating_add(now.saturating_since(memo.started));
        if failure.reach != Reach::Unreached {
            memo.failed = Some((failure.class, utc));
        }
        let fits = memo
            .spent
            .saturating_add(failure.wait)
            .saturating_add(timeout)
            <= K_TX_MEMO_SESSION;
        if failure.reach == Reach::TimedOut || memo.count >= max || !fits {
            memo.done = true;
            return Next::Done;
        }
        memo.spent = memo.spent.saturating_add(failure.wait);
        let due = now.saturating_add(failure.wait);
        memo.due = Some(due);
        Next::Again { due }
    }

    /// The memo's last attempt of this session was this one, whatever the cap and the budget allow.
    pub fn end_session(&mut self, id: RecordingId) {
        if let Some(memo) = self.memos.get_mut(&id) {
            memo.done = true;
        }
    }

    /// The memo gets no more attempts in this session.
    pub fn used_up(&self, id: RecordingId) -> bool {
        self.memos.get(&id).is_some_and(|m| m.done)
    }

    /// The memo failed and waits for its own retry: nothing waits for it, it is tried again when the
    /// session still runs past its wait, else at the next wake.
    pub fn deferred(&self, id: RecordingId) -> bool {
        self.memos
            .get(&id)
            .is_some_and(|m| !m.done && m.due.is_some())
    }

    /// The memo may be attempted now: not done, and its wait is over.
    pub fn ready(&self, id: RecordingId, now: Millis) -> bool {
        self.memos
            .get(&id)
            .is_none_or(|m| !m.done && m.due.is_none_or(|due| due <= now))
    }

    /// The earliest end of a memo's wait.
    pub fn next_due(&self) -> Option<Millis> {
        self.memos
            .values()
            .filter(|m| !m.done)
            .filter_map(|m| m.due)
            .min()
    }

    /// The memos with a counted failure of this session not yet settled.
    pub fn unsettled(&self) -> Vec<RecordingId> {
        self.memos
            .iter()
            .filter(|(_, m)| m.failed.is_some())
            .map(|(id, _)| *id)
            .collect()
    }

    /// Takes the memo's counted failure, once: `stored` is the failed sessions in a row its line
    /// holds. `None` when this session did not fail it in a way that counts.
    pub fn settle(&mut self, id: RecordingId, stored: u8) -> Option<Settled> {
        let (class, at) = self.memos.get_mut(&id)?.failed.take()?;
        Some(Settled {
            fails: stored.saturating_add(1),
            class,
            at,
        })
    }
}

impl Memo {
    fn new(now: Millis) -> Memo {
        Memo {
            count: 0,
            spent: Millis::ZERO,
            started: now,
            due: None,
            done: false,
            failed: None,
        }
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo states of the recordings and the order they are worked off in.
//!
//! [`Queue`] holds the state of every memo that was ever marked, rebuilt from the card at every
//! list load. It answers what to send next and what to write to the state file; the writing is
//! the store's job. A memo may be *set aside* (never tried by itself), and a *queued*
//! one carries the failed sessions in a row ([`Queue::fails`], the `.TXS` line's `|f<n>`).

use std::collections::BTreeMap;

use crate::recording::RecordingId;
use crate::time::{Millis, UnixSecs};
use crate::tries::Tries;

use super::state::{derive, MemoState, StateFile, Stored};

/// What the card says about one recording, as the library scan and the state directory scan
/// report it together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: RecordingId,
    pub state_file: StateFile,
    pub has_transcript: bool,
}

impl Entry {
    /// The failed sessions in a row its state line counts (`Q` with `|f<n>`).
    pub fn fails(&self) -> u8 {
        match &self.state_file {
            StateFile::Present(stored) => stored.fails(),
            StateFile::Absent | StateFile::Damaged => 0,
        }
    }
}

/// Why a state change was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkError {
    /// Not an arrow between the states (including any change out of *done* and any change to
    /// *not queued*: a delete is [`Queue::remove`]).
    Illegal { from: MemoState, to: MemoState },
    /// Another memo is *working*.
    Busy(RecordingId),
}

/// How many memos are in each state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PerState {
    pub queued: u32,
    pub working: u32,
    pub done: u32,
    pub no_speech: u32,
    pub failed: u32,
    pub set_aside: u32,
}

impl PerState {
    /// *Queued* and *working*: what the glyph's count shows.
    pub const fn pending(&self) -> u32 {
        self.queued + self.working
    }
}

/// One memo's entry: its state and, while *queued* or *working*, the sessions in a row it failed
/// (0 for every other state).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Slot {
    state: MemoState,
    fails: u8,
}

/// One of these per memo in the queue: the state, its reason and the failed-session count
/// stay within 28 B.
const _: () = assert!(std::mem::size_of::<Slot>() <= 28);

/// The memo states, newest memo last. A memo that is not in the map is *not queued*.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Queue {
    states: BTreeMap<RecordingId, Slot>,
    /// The changes since the field log took them.
    #[cfg(feature = "fieldlog")]
    log: crate::fieldlog::QueueLog,
}

impl Queue {
    pub fn new() -> Queue {
        Queue::default()
    }

    pub fn state(&self, id: RecordingId) -> MemoState {
        self.states
            .get(&id)
            .map_or(MemoState::NotQueued, |slot| slot.state)
    }

    /// The sessions in a row the memo failed, as its line says or as [`Queue::set_fails`] counted.
    pub fn fails(&self, id: RecordingId) -> u8 {
        self.states.get(&id).map_or(0, |slot| slot.fails)
    }

    /// Records the failed sessions in a row of a *queued* or *working* memo; the next
    /// [`Queue::mark`] to *queued* writes it. No change for any other state.
    pub fn set_fails(&mut self, id: RecordingId, fails: u8) {
        if let Some(slot) = self.states.get_mut(&id) {
            if matches!(slot.state, MemoState::Queued | MemoState::Working) {
                slot.fails = fails;
            }
        }
    }

    /// Every memo that was ever marked and its state, in id order (the page's copy of the queue).
    pub fn states(&self) -> impl Iterator<Item = (RecordingId, MemoState)> + Clone + '_ {
        self.states.iter().map(|(id, slot)| (*id, slot.state))
    }

    /// Replaces the states by what the card holds. A memo that is *working* here and still has no
    /// transcript stays *working* (the list is reloaded while a session runs); every other memo
    /// gets the derived state, so after a restart nothing is *working*. Memos not in `entries` are
    /// gone.
    pub fn rebuild(&mut self, entries: impl IntoIterator<Item = Entry>) {
        let working = self.working();
        let working_fails = working.map_or(0, |id| self.fails(id));
        let mut next = BTreeMap::new();
        for entry in entries {
            let mut state = derive(&entry.state_file, entry.has_transcript);
            let mut fails = if state == MemoState::Queued {
                entry.fails()
            } else {
                0
            };
            if Some(entry.id) == working && state == MemoState::Queued {
                state = MemoState::Working;
                fails = working_fails;
            }
            if state != MemoState::NotQueued {
                next.insert(entry.id, Slot { state, fails });
            }
        }
        self.states = next;
    }

    /// Puts a memo in the queue (the page's "transcribe"). Returns the
    /// state line to write, or `None` when nothing changes: the memo is *queued*, *working* or *done*.
    pub fn enqueue(&mut self, id: RecordingId, at: Option<UnixSecs>) -> Option<Stored> {
        if self.state(id) == MemoState::Working {
            return None;
        }
        self.mark(id, MemoState::Queued, at, "").ok().flatten()
    }

    /// Moves a memo along an arrow between the states. Returns the state line to write: `None` for
    /// *working*, which is never stored. `model` is the id the service was asked with.
    pub fn mark(
        &mut self,
        id: RecordingId,
        to: MemoState,
        at: Option<UnixSecs>,
        model: &str,
    ) -> Result<Option<Stored>, MarkError> {
        let from = self.state(id);
        if !from.can_become(to) {
            return Err(MarkError::Illegal { from, to });
        }
        if to == MemoState::Working {
            if let Some(other) = self.working() {
                return Err(MarkError::Busy(other));
            }
        }
        let fails = match (from, to) {
            (MemoState::Queued | MemoState::Working, MemoState::Working)
            | (MemoState::Working, MemoState::Queued) => self.fails(id),
            _ => 0,
        };
        self.states.insert(id, Slot { state: to, fails });
        #[cfg(feature = "fieldlog")]
        self.log.push(id, queue_ev(from, to));
        Ok(Stored::of(to, at, model).map(|stored| stored.with_fails(fails)))
    }

    /// The changes made since the last call (the field log's `k=q` lines).
    #[cfg(feature = "fieldlog")]
    pub fn take_log(&mut self) -> Vec<(RecordingId, crate::fieldlog::QueueEv)> {
        self.log.take()
    }

    /// The memo is gone (delete): its state is forgotten, whatever it was.
    pub fn remove(&mut self, id: RecordingId) -> bool {
        self.states.remove(&id).is_some()
    }

    /// The memo to send next: the newest *queued* one that is not used up in this session and whose
    /// wait is over; a *set aside* memo is never one. None while another
    /// memo is *working*.
    pub fn next(&self, tries: &Tries, now: Millis) -> Option<RecordingId> {
        if self.working().is_some() {
            return None;
        }
        self.states
            .iter()
            .rev()
            .find(|(id, slot)| slot.state == MemoState::Queued && tries.ready(**id, now))
            .map(|(id, _)| *id)
    }

    /// The memo being worked on, if any.
    pub fn working(&self) -> Option<RecordingId> {
        self.states
            .iter()
            .find_map(|(id, slot)| (slot.state == MemoState::Working).then_some(*id))
    }

    pub fn counts(&self) -> PerState {
        let mut counts = PerState::default();
        for slot in self.states.values() {
            let count = match slot.state {
                MemoState::Queued => &mut counts.queued,
                MemoState::Working => &mut counts.working,
                MemoState::Done => &mut counts.done,
                MemoState::NoSpeech => &mut counts.no_speech,
                MemoState::Failed(_) => &mut counts.failed,
                MemoState::SetAside(_) => &mut counts.set_aside,
                MemoState::NotQueued => continue,
            };
            *count += 1;
        }
        counts
    }

    /// Whether a sync session has anything to start for: at least one memo is *queued*. Whether it
    /// may still be tried this session is [`Queue::next`].
    pub fn workable(&self) -> bool {
        self.states.values().any(|s| s.state == MemoState::Queued)
    }
}

/// The `ev` of a change of a memo's state.
#[cfg(feature = "fieldlog")]
fn queue_ev(from: MemoState, to: MemoState) -> crate::fieldlog::QueueEv {
    use crate::fieldlog::QueueEv;
    match to {
        MemoState::Working => QueueEv::Taken,
        MemoState::Queued if from == MemoState::Working => QueueEv::Skipped,
        MemoState::Queued if matches!(from, MemoState::SetAside(_)) => QueueEv::Back,
        MemoState::Done | MemoState::NoSpeech => QueueEv::Done,
        MemoState::Failed(_) => QueueEv::Failed,
        MemoState::SetAside(_) => QueueEv::SetAside,
        MemoState::Queued | MemoState::NotQueued => QueueEv::Queued,
    }
}

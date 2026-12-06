// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The organise state of the memos and the order they are worked off in.
//!
//! [`OrgQueue`] follows the pattern of the transcription queue: one state per recording, rebuilt from
//! the card at every list load ([`OrgQueue::rebuild`]), answering what to organise next and which
//! state line to write ([`Stored`]); the writing is the store's job. A committed result in the
//! agenda means *organised* whatever a state file says, and *organised* is never left except by a
//! delete. The recording of an answer to a question is an entry of the same queue (an
//! [`OrgKind::Answer`]) and is never *organised* itself: its question ends it ([`OrgQueue::remove`]).
//!
//! `rebuild(entries, &Agenda)`: a `MemoRecord` means *organised*, else the `.OGS` file says
//! *queued* or *failed*, else *not organised*; a queued memo without a transcript reads as
//! `Failed(NoTranscript)` and that is never written. `next(&Tries, now)` is the lowest recording number
//! *queued* that is not used up and not waiting; it does not enforce `P_ORG_PARALLEL` (the organiser does).
//! Core cannot see `nota_storage::agenda`'s `OgsFile`: the caller converts it to `StateFile` and a
//! returned `Stored` to an `OgsLine`.
//!
//! [`OrgQueue::rebuild_repairing`] also queues a memo that has a transcript, no state
//! file and no commit when its `.TXS` time (the card's list of [`Unmentioned`] transcripts, a few
//! entries, not a field of every [`Entry`]) is not before `org_since`, the moment `ORGANISE` went on
//! (`STATS.JSN`'s `orgsince`); it returns those memos so the caller writes their `.OGS` *queued*
//! line. A memo transcribed before that moment was never meant to be organised.
//!
//! A memo may be [`OrgState::SetAside`] (the `S` state file; never tried by itself, never repaired)
//! and a *queued* one carries the failed sessions in a row ([`OrgQueue::fails`], the file's `Q`
//! with `|f<n>`).

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU8;

use crate::agenda::model::{Agenda, QuestionId};
use crate::recording::RecordingId;
use crate::time::{Millis, UnixSecs};
use crate::tries::Tries;

use super::answer::OrgReason;

/// The organise state of a memo; *working* exists only in RAM. A recording that is
/// not in the queue is *not organised*.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OrgState {
    NotOrganised,
    Queued,
    Working,
    Organised,
    Failed(OrgReason),
    /// Failed in `P_SET_ASIDE` sessions in a row; not tried again by itself until put back by hand.
    SetAside(OrgReason),
}

impl OrgState {
    /// The arrows between the states (a delete is not a state change). *Organised* is never left.
    pub fn can_become(self, to: OrgState) -> bool {
        use OrgState::{Failed, NotOrganised, Organised, Queued, SetAside, Working};
        matches!(
            (self, to),
            (NotOrganised | Failed(_) | SetAside(_), Queued)
                | (Queued, Working)
                | (Queued, SetAside(_))
                | (Working, Queued | Organised | Failed(_) | SetAside(_))
        )
    }

    /// The line to store for this state; `None` for *not organised* (no file), *working* (never
    /// stored) and *organised* (the agenda says so, the file is removed).
    pub fn stored(self) -> Option<Stored> {
        match self {
            OrgState::Queued => Some(Stored::Queued),
            OrgState::Failed(reason) => Some(Stored::Failed(reason)),
            OrgState::SetAside(reason) => Some(Stored::SetAside(reason)),
            OrgState::NotOrganised | OrgState::Working | OrgState::Organised => None,
        }
    }
}

/// What a state file holds (`Q`, `F` or `S` with its reason); the caller adds the time and the model id
/// when it writes the line (`nota_storage::agenda::OgsLine`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stored {
    Queued,
    /// *Queued* after this many sessions in a row failed (`Q` with `|f<n>`).
    Retry(NonZeroU8),
    Failed(OrgReason),
    SetAside(OrgReason),
}

impl Stored {
    /// *Queued* with the number of failed sessions in a row: plain for none.
    pub fn queued(fails: u8) -> Stored {
        NonZeroU8::new(fails).map_or(Stored::Queued, Stored::Retry)
    }
}

impl From<Stored> for StateFile {
    /// The state file the card holds once `stored` is written.
    fn from(stored: Stored) -> StateFile {
        match stored {
            Stored::Queued => StateFile::Queued,
            Stored::Retry(fails) => StateFile::Retry(fails),
            Stored::Failed(reason) => StateFile::Failed(reason),
            Stored::SetAside(reason) => StateFile::SetAside(reason),
        }
    }
}

/// What an entry of the queue is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OrgKind {
    /// A memo to organise: round 1 and what follows.
    Memo,
    /// The answer to this question, organised with the question as context and only for it.
    Answer(QuestionId),
}

/// What the card has for a recording's state file, as the `.OGS` scan reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateFile {
    Absent,
    Queued,
    /// `Q` with `|f<n>`: queued after this many sessions in a row failed.
    Retry(NonZeroU8),
    Failed(OrgReason),
    SetAside(OrgReason),
    /// A file that cannot be read: the memo reads as *queued* (like 's `.TXS`).
    Damaged,
}

/// What the card says about one recording that exists: its state file and whether its transcript
/// is there. The commit comes from the agenda, not from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub id: RecordingId,
    pub file: StateFile,
    pub has_transcript: bool,
}

/// A transcript with no state file and no result (`.ORG`) on the card, and the time of its `.TXS` line
/// : what [`OrgQueue::rebuild_repairing`] may queue. Kept apart from [`Entry`], which
/// there is one of per recording.
pub type Unmentioned = (RecordingId, UnixSecs);

impl Entry {
    /// The failed sessions in a row its state file counts (`Q` with `|f<n>`).
    pub fn fails(&self) -> u8 {
        match self.file {
            StateFile::Retry(fails) => fails.get(),
            _ => 0,
        }
    }
}

/// Why a state change was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkError {
    /// Not an arrow between the states (including any change out of *organised* and any change to
    /// *not organised*: a delete is [`OrgQueue::remove`]).
    Illegal { from: OrgState, to: OrgState },
    /// The recording is an answer: it ends with its question, never as *organised*.
    Answer,
}

/// How many entries are in each state (*not organised* is the absence of an entry).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PerState {
    pub queued: u32,
    pub working: u32,
    pub organised: u32,
    pub failed: u32,
    pub set_aside: u32,
}

impl PerState {
    /// *Queued* and *working*: what is still to do.
    pub const fn pending(&self) -> u32 {
        self.queued + self.working
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Slot {
    state: OrgState,
    kind: OrgKind,
    /// The sessions in a row the memo failed while *queued* or *working*.
    fails: u8,
}

/// One of these per memo in the queue: the state, its reason and the failed-session count
/// stay within 16 B.
const _: () = assert!(std::mem::size_of::<Slot>() <= 16);

/// The organise states, ordered by recording number: the oldest recording first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrgQueue {
    slots: BTreeMap<RecordingId, Slot>,
    /// The changes since the field log took them.
    #[cfg(feature = "fieldlog")]
    log: crate::fieldlog::QueueLog,
}

impl OrgQueue {
    pub fn new() -> OrgQueue {
        OrgQueue::default()
    }

    pub fn state(&self, id: RecordingId) -> OrgState {
        self.slots
            .get(&id)
            .map_or(OrgState::NotOrganised, |slot| slot.state)
    }

    /// The sessions in a row the memo failed, as its line says or as [`OrgQueue::set_fails`] counted.
    pub fn fails(&self, id: RecordingId) -> u8 {
        self.slots.get(&id).map_or(0, |slot| slot.fails)
    }

    /// Records the failed sessions in a row of a *queued* or *working* memo; the next
    /// [`OrgQueue::mark`] to *queued* writes it. No change for any other state.
    pub fn set_fails(&mut self, id: RecordingId, fails: u8) {
        if let Some(slot) = self.slots.get_mut(&id) {
            if matches!(slot.state, OrgState::Queued | OrgState::Working) {
                slot.fails = fails;
            }
        }
    }

    /// What the recording is for; a recording that is not in the queue is a memo.
    pub fn kind(&self, id: RecordingId) -> OrgKind {
        self.slots.get(&id).map_or(OrgKind::Memo, |slot| slot.kind)
    }

    /// Every recording that has a state and its state, oldest first (the page's copy of the queue).
    pub fn states(&self) -> impl Iterator<Item = (RecordingId, OrgState)> + Clone + '_ {
        self.slots.iter().map(|(id, slot)| (*id, slot.state))
    }

    /// Replaces the states by what the card and the agenda hold. In this
    /// order: a memo with a result in the agenda is *organised*, whatever its file says; else its
    /// file says *queued* (an unreadable one too) or *failed*; else it is *not organised*. A
    /// *queued* memo whose transcript is gone is *failed* with `No transcript`. An entry that is
    /// *working* here and still *queued* by the card stays *working* (the list is reloaded while a
    /// session runs); after a restart nothing is. A recording tied to a question as its answer is an
    /// [`OrgKind::Answer`] and is never *organised*. Recordings not in `entries` are gone.
    pub fn rebuild(&mut self, entries: impl IntoIterator<Item = Entry>, agenda: &Agenda) {
        self.rebuild_repairing(entries, agenda, None, &[]);
    }

    /// [`OrgQueue::rebuild`], and with `org_since` a transcribed memo that no state, commit or
    /// result mentions is *queued* when its `.TXS` time (in `unmentioned`) is not before `org_since`
    /// (the step that queued it was cut). Returns those memos, in the order of
    /// `entries`: the caller writes their `.OGS` line. An answer recording is never one.
    pub fn rebuild_repairing(
        &mut self,
        entries: impl IntoIterator<Item = Entry>,
        agenda: &Agenda,
        org_since: Option<UnixSecs>,
        unmentioned: &[Unmentioned],
    ) -> Vec<RecordingId> {
        let late: BTreeSet<RecordingId> = org_since
            .map(|since| {
                unmentioned
                    .iter()
                    .filter(|(_, at)| *at >= since)
                    .map(|(id, _)| *id)
                    .collect()
            })
            .unwrap_or_default();
        let mut repaired = Vec::new();
        let mut answers = BTreeMap::new();
        for q in agenda.questions() {
            if let Some(id) = q.answer {
                answers.insert(id, q.id);
            }
        }
        let mut next = BTreeMap::new();
        for entry in entries {
            let kind = answers
                .get(&entry.id)
                .map_or(OrgKind::Memo, |q| OrgKind::Answer(*q));
            let committed = kind == OrgKind::Memo && agenda.memo(entry.id).is_some();
            let mut state = derive(entry.file, committed, entry.has_transcript);
            let mut fails = if state == OrgState::Queued {
                entry.fails()
            } else {
                0
            };
            if state == OrgState::Queued && self.state(entry.id) == OrgState::Working {
                state = OrgState::Working;
                fails = self.fails(entry.id);
            }
            let lost = state == OrgState::NotOrganised
                && kind == OrgKind::Memo
                && entry.has_transcript
                && late.contains(&entry.id);
            if lost {
                state = OrgState::Queued;
                repaired.push(entry.id);
            }
            if state != OrgState::NotOrganised {
                next.insert(entry.id, Slot { state, kind, fails });
            }
        }
        self.slots = next;
        repaired
    }

    /// Puts a recording in the queue (the page's "organise"). Returns the state line to
    /// write, or `None` when nothing changes: it is *queued*, *working* or *organised*. A recording
    /// already in the queue keeps its kind.
    pub fn enqueue(&mut self, id: RecordingId, kind: OrgKind) -> Option<Stored> {
        let from = self.state(id);
        if !matches!(
            from,
            OrgState::NotOrganised | OrgState::Failed(_) | OrgState::SetAside(_)
        ) {
            return None;
        }
        let kind = self.slots.get(&id).map_or(kind, |slot| slot.kind);
        self.slots.insert(
            id,
            Slot {
                state: OrgState::Queued,
                kind,
                fails: 0,
            },
        );
        #[cfg(feature = "fieldlog")]
        self.log.push(id, queue_ev(from, OrgState::Queued));
        Some(Stored::Queued)
    }

    /// Moves a recording along an arrow between the states. Returns the state line to write: `None` for
    /// *working* and *organised*, which are never stored (a committed memo's file is removed).
    pub fn mark(&mut self, id: RecordingId, to: OrgState) -> Result<Option<Stored>, MarkError> {
        let from = self.state(id);
        if !from.can_become(to) {
            return Err(MarkError::Illegal { from, to });
        }
        let kind = self.kind(id);
        if to == OrgState::Organised && kind != OrgKind::Memo {
            return Err(MarkError::Answer);
        }
        let fails = match (from, to) {
            (OrgState::Queued | OrgState::Working, OrgState::Working)
            | (OrgState::Working, OrgState::Queued) => self.fails(id),
            _ => 0,
        };
        self.slots.insert(
            id,
            Slot {
                state: to,
                kind,
                fails,
            },
        );
        #[cfg(feature = "fieldlog")]
        self.log.push(id, queue_ev(from, to));
        Ok(match to.stored() {
            Some(Stored::Queued) => Some(Stored::queued(fails)),
            stored => stored,
        })
    }

    /// The changes made since the last call (the field log's `k=q` lines).
    #[cfg(feature = "fieldlog")]
    pub fn take_log(&mut self) -> Vec<(RecordingId, crate::fieldlog::QueueEv)> {
        self.log.take()
    }

    /// The recording is gone (a delete) or its question ended: its state is forgotten, whatever it was.
    pub fn remove(&mut self, id: RecordingId) -> bool {
        self.slots.remove(&id).is_some()
    }

    /// The entry to send next: the oldest *queued* one that is not used up in this session and whose
    /// wait is over (the wait is per memo). How many may run at once is
    /// the organiser's (`P_ORG_PARALLEL`).
    pub fn next(&self, tries: &Tries, now: Millis) -> Option<RecordingId> {
        self.slots
            .iter()
            .find(|(id, slot)| slot.state == OrgState::Queued && tries.ready(**id, now))
            .map(|(id, _)| *id)
    }

    /// The entries being worked on, oldest first.
    pub fn working(&self) -> impl Iterator<Item = RecordingId> + '_ {
        self.slots
            .iter()
            .filter(|(_, slot)| slot.state == OrgState::Working)
            .map(|(id, _)| *id)
    }

    pub fn counts(&self) -> PerState {
        let mut counts = PerState::default();
        for slot in self.slots.values() {
            let field = match slot.state {
                OrgState::Queued => &mut counts.queued,
                OrgState::Working => &mut counts.working,
                OrgState::Organised => &mut counts.organised,
                OrgState::Failed(_) => &mut counts.failed,
                OrgState::SetAside(_) => &mut counts.set_aside,
                OrgState::NotOrganised => continue,
            };
            *field += 1;
        }
        counts
    }

    /// Whether a sync session has anything to start for: at least one entry is *queued*. Whether it
    /// may still be tried this session is [`OrgQueue::next`].
    pub fn workable(&self) -> bool {
        self.slots
            .values()
            .any(|slot| slot.state == OrgState::Queued)
    }
}

/// The state of a recording from what exists on the card and in the agenda.
fn derive(file: StateFile, committed: bool, has_transcript: bool) -> OrgState {
    if committed {
        return OrgState::Organised;
    }
    match file {
        StateFile::Absent => OrgState::NotOrganised,
        StateFile::Failed(reason) => OrgState::Failed(reason),
        StateFile::SetAside(reason) => OrgState::SetAside(reason),
        StateFile::Queued | StateFile::Retry(_) | StateFile::Damaged if has_transcript => {
            OrgState::Queued
        }
        StateFile::Queued | StateFile::Retry(_) | StateFile::Damaged => {
            OrgState::Failed(OrgReason::NoTranscript)
        }
    }
}

/// The `ev` of a change of a recording's organise state.
#[cfg(feature = "fieldlog")]
fn queue_ev(from: OrgState, to: OrgState) -> crate::fieldlog::QueueEv {
    use crate::fieldlog::QueueEv;
    match to {
        OrgState::Working => QueueEv::Taken,
        OrgState::Queued if from == OrgState::Working => QueueEv::Skipped,
        OrgState::Queued if matches!(from, OrgState::SetAside(_)) => QueueEv::Back,
        OrgState::Organised => QueueEv::Done,
        OrgState::Failed(_) => QueueEv::Failed,
        OrgState::SetAside(_) => QueueEv::SetAside,
        OrgState::Queued | OrgState::NotOrganised => QueueEv::Queued,
    }
}

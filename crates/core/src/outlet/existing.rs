// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! **Send existing data**: what is put into the outbox, and in what pieces.
//! Pure: the App walks the memos and the items with these rules, the
//! page names the same counts in its confirmation.
//!
//! * [`memo_kind`] is the one event a memo on the card gets: `memo.organised` when the agenda holds
//!   its result, else `memo.transcribed` when it has a transcript, else `memo.recorded`. A kind the
//!   user switched off gives nothing (the memo does not fall back to a smaller event).
//! * [`Counts`] is what the confirmation names; it is built by the same rule that builds the lines, so
//!   a count is exactly the number of lines that follow ([`Counts::tally`]).
//! * [`AudioTotal`] is the separate box: the recordings whose audio goes, with their total size
//!   (a recording over `P_OUT_AUDIO_MAX` is not sent).
//! * [`next_slice`] cuts the memos into slices of [`SLICE`], oldest first, one `Append` each.
//!
//! `memo_kind`, `Counts::tally` (the question's counts, built by the rule that builds the lines),
//! `AudioTotal`, `next_slice` and `SLICE` = 50.

use crate::outlet::derive::{audio_too_long, Switches};
use crate::outlet::wire::EventKind;
use crate::recording::{Meta, RecordingId};

/// Lines per `Append`: the `app` thread is never busy long.
pub const SLICE: usize = 50;

/// The event a memo gets from **Send existing data**.
pub fn memo_kind(organised: bool, transcribed: bool) -> EventKind {
    match (organised, transcribed) {
        (true, _) => EventKind::MemoOrganised,
        (false, true) => EventKind::MemoTranscribed,
        (false, false) => EventKind::MemoRecorded,
    }
}

/// What the confirmation names: the lines that will be put into the outbox, by kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub organised: u32,
    pub transcribed: u32,
    pub recorded: u32,
    /// Open tasks, each as a `task.changed` with `op: snapshot`.
    pub tasks: u32,
    /// Events, each as an `event.changed` with `op: snapshot`.
    pub events: u32,
}

impl Counts {
    /// The memos that get a line.
    pub fn memos(&self) -> u32 {
        self.organised + self.transcribed + self.recorded
    }

    /// Every line (an audio entry is no line of this count: it has its own box).
    pub fn lines(&self) -> u32 {
        self.memos() + self.tasks + self.events
    }

    /// The counts of `memos` (organised, transcribed) and the items, with the kinds the user
    /// switched off left out: what the lines will be, because the lines are made by the same rule.
    pub fn tally(
        switches: Switches,
        memos: impl IntoIterator<Item = (bool, bool)>,
        open_tasks: u32,
        events: u32,
    ) -> Counts {
        let mut counts = Counts::default();
        for (organised, transcribed) in memos {
            let kind = memo_kind(organised, transcribed);
            if !switches.allows(kind) {
                continue;
            }
            match kind {
                EventKind::MemoOrganised => counts.organised += 1,
                EventKind::MemoTranscribed => counts.transcribed += 1,
                _ => counts.recorded += 1,
            }
        }
        if switches.allows(EventKind::TaskChanged) {
            counts.tasks = open_tasks;
        }
        if switches.allows(EventKind::EventChanged) {
            counts.events = events;
        }
        counts
    }
}

/// What the page asks of the device before it shows the question.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct View {
    /// `OUTLET` is on: nothing is offered otherwise.
    pub on: bool,
    /// A run can start now: the agenda and the outbox are loaded, the clock is set, none is under
    /// way.
    pub ready: bool,
    /// A run is under way.
    pub running: bool,
    /// **Send audio** is on: the box for the recordings' audio is offered only then, because
    /// audio is never sent while the switch is off.
    pub audio_on: bool,
    pub counts: Counts,
}

impl View {
    /// A device without the outlet.
    pub const OFF: View = View {
        on: false,
        ready: false,
        running: false,
        audio_on: false,
        counts: Counts {
            organised: 0,
            transcribed: 0,
            recorded: 0,
            tasks: 0,
            events: 0,
        },
    };
}

/// The recordings whose audio the separate box would send, and their total size.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AudioTotal {
    /// Recordings whose audio goes.
    pub count: u32,
    /// Recordings over `P_OUT_AUDIO_MAX`: their audio is not sent.
    pub too_long: u32,
    /// The bytes of the recordings counted in `count`.
    pub bytes: u64,
}

impl AudioTotal {
    pub fn add(&mut self, meta: &Meta) {
        let length = u32::try_from(meta.length_secs()).unwrap_or(u32::MAX);
        if audio_too_long(length) {
            self.too_long += 1;
        } else {
            self.count += 1;
            self.bytes += meta.size_bytes();
        }
    }

    pub fn of<'a>(metas: impl IntoIterator<Item = &'a Meta>) -> AudioTotal {
        let mut total = AudioTotal::default();
        for meta in metas {
            total.add(meta);
        }
        total
    }
}

/// The next [`SLICE`] memos above number `after`, oldest first, the `hidden` ones (answers to
/// questions, sorted) left out. `ids` is the list: strictly descending.
pub fn next_slice(ids: &[RecordingId], after: u32, hidden: &[RecordingId]) -> Vec<RecordingId> {
    let end = ids.partition_point(|id| id.number() > after);
    ids[..end]
        .iter()
        .rev()
        .filter(|id| hidden.binary_search(id).is_err())
        .take(SLICE)
        .copied()
        .collect()
}

#[cfg(test)]
mod tests;

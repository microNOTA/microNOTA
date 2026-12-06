// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Events from journal records and memo facts: what the device tells the outlet about a change
//! it has made. Pure: the App calls it after the journal line is appended and applied.
//!
//! * [`derive`] gives the events of one journal record, **memo or question first, then its items
//!   (tasks by id, then events by id)**, from the agenda after the record and what the record
//!   took out of it ([`Before`], read before `apply`). The events of several items of one change each
//!   name the change. The source is the record's ([`Record::source`]), the command its
//!   `cmd`. A switched-off kind gives nothing, but the record is derived all the same:
//!   the caller advances its watermark either way.
//! * [`memo_recorded`], [`memo_transcribed`], [`memo_deleted`], [`memo_organised`] are the memo's own
//!   events, which no journal record makes; [`snapshot`] and [`snapshot_item`] are **Send existing
//!   data** and the device's answer to a stale command.
//!
//! An event is a [`Draft`]: the whole [`Event`] but its id, which the outbox gives it (`<epoch>-<n>`).
//! A transcript is not copied into a draft: the memo's `text_len` is, and `fill_text`
//! names the memo whose words the batch builder puts in `data.text` when **include transcripts** is on.
//!
//! `derive(&Record, &Agenda, &Before, &Ctx) -> Vec<Draft>`: `Before::of` is read before `apply`. `Ctx`,
//! `Switches` and `Memos` are what it needs; a `Draft` is an `Event` without its id; `jseq` and `fill_text`
//! come with it.

mod before;
mod entry;
mod ops;

#[cfg(test)]
mod tests;

use std::fmt;

pub use before::Before;
pub use entry::entry;
pub use ops::derive;

use crate::agenda::journal::Src;
use crate::agenda::model::Agenda;
use crate::outlet::wire::{
    AudioNote, Data, Event, EventKind, Head, ItemKind, ItemRef, MemoFacts, MemoRecord, MemoStates,
    Operation, OrganiseState, Source, TranscribeState,
};
use crate::params::P_OUT_AUDIO_MAX;
use crate::recording::RecordingId;
use crate::time::UnixSecs;
use crate::tz::TzRule;

/// The seven kinds' switches: all on until the user turns one off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Switches(u8);

impl Switches {
    pub const ALL: Switches = Switches(0x7f);
    pub const NONE: Switches = Switches(0);

    fn bit(kind: EventKind) -> u8 {
        let at = EventKind::ALL.iter().position(|k| *k == kind);
        1 << at.unwrap_or(0)
    }

    pub fn allows(self, kind: EventKind) -> bool {
        self.0 & Switches::bit(kind) != 0
    }

    pub fn with(self, kind: EventKind, on: bool) -> Switches {
        let bit = Switches::bit(kind);
        Switches(if on { self.0 | bit } else { self.0 & !bit })
    }

    /// One bit per [`EventKind::ALL`] entry, in that order; what `outsw` keeps.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// The inverse of [`Switches::bits`]; a bit above the seven kinds is dropped.
    pub const fn from_bits(bits: u8) -> Switches {
        Switches(bits & Switches::ALL.0)
    }
}

/// What the agenda does not know of a memo: the library and the two queues do.
pub trait Memos {
    /// The recording's start, length and the two states, as they are now.
    fn facts(&self, memo: u32) -> MemoFacts;
    /// The transcript's length in bytes, when the memo has one.
    fn transcript_len(&self, memo: u32) -> Option<u32>;
}

/// What a derivation needs besides the record: the device, its zone, the switches, whether
/// transcripts go out and where a memo's facts come from.
#[derive(Clone, Copy)]
pub struct Ctx<'a> {
    pub device: &'a str,
    /// The zone's name, and the rule that gives the offset at an event's moment.
    pub zone: &'a str,
    pub rule: &'a TzRule,
    pub switches: Switches,
    /// **Include transcripts**.
    pub transcripts: bool,
    /// **Send audio**.
    pub audio: bool,
    pub memos: &'a dyn Memos,
}

/// A recording of `length_s` seconds is over `P_OUT_AUDIO_MAX` (strictly: the limit itself is sent).
pub fn audio_too_long(length_s: u32) -> bool {
    u64::from(length_s) * 1000 > P_OUT_AUDIO_MAX.get()
}

/// What becomes of a recording's audio when `memo.recorded` is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioPlan {
    /// **Send audio** is off: no entry, and `memo.recorded` says nothing of it.
    Off,
    /// An audio entry follows the `memo.recorded` line.
    Send,
    /// Over `P_OUT_AUDIO_MAX`: no entry, and `memo.recorded` says `"audio":"too_long"`.
    TooLong,
}

/// An event on its way to the outbox: everything but its id.
#[derive(Clone, PartialEq, Eq)]
pub struct Draft {
    /// The journal record it comes from; `None` for the memo's own events and a snapshot.
    pub jseq: Option<u64>,
    /// The moment the event reports (UTC); the span of a gap, if the outbox is over its cap.
    pub at: UnixSecs,
    /// The memo whose transcript the batch builder puts in `data.text`: set only where the
    /// transcript exists and **include transcripts** is on.
    pub fill_text: Option<u32>,
    /// The event, with an empty `id`.
    pub event: Event,
}

impl Draft {
    /// The event with the id the outbox gave it.
    pub fn numbered(self, id: &str) -> Event {
        Event {
            id: id.to_owned(),
            ..self.event
        }
    }
}

impl fmt::Debug for Draft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Draft")
    }
}

/// Who, when and under which command: what every event of one record shares.
#[derive(Clone)]
pub(crate) struct Origin {
    pub jseq: Option<u64>,
    pub at: UnixSecs,
    pub source: Source,
    pub command: Option<String>,
}

impl Origin {
    pub(crate) fn standalone(at: UnixSecs, source: Source) -> Origin {
        Origin {
            jseq: None,
            at,
            source,
            command: None,
        }
    }
}

/// The wire's word for the journal's.
pub fn source_of(src: Src) -> Source {
    match src {
        Src::Voice => Source::Voice,
        Src::Device => Source::Device,
        Src::Page => Source::Page,
        Src::Outlet => Source::Outlet,
        Src::Connector => Source::Connector,
    }
}

impl Ctx<'_> {
    pub(crate) fn draft(&self, o: &Origin, kind: EventKind, data: Data) -> Draft {
        let head = Head {
            id: "",
            at: o.at,
            zone: self.zone,
            east_secs: self.rule.offset_at(o.at).east_secs,
            device: self.device,
            source: o.source,
        };
        let mut event = Event::new(head, kind, data);
        if let Some(cmd) = &o.command {
            event = event.with_command(cmd);
        }
        Draft {
            jseq: o.jseq,
            at: o.at,
            fill_text: None,
            event,
        }
    }

    /// A memo's event with its transcript's length and, where they go out, its words' place.
    fn memo_draft(
        &self,
        o: &Origin,
        kind: EventKind,
        mut memo: MemoRecord,
        len: Option<u32>,
    ) -> Draft {
        memo.text_len = len;
        let id = memo.id;
        let mut d = self.draft(o, kind, Data::Memo(memo));
        d.fill_text = len.filter(|_| self.transcripts).map(|_| id);
        d
    }

    fn wants(&self, kind: EventKind) -> bool {
        self.switches.allows(kind)
    }

    /// The audio of a recording of `length_s` seconds kept now (a length not known is sent: the
    /// recording is on the card whatever its header says).
    pub fn audio_plan(&self, length_s: Option<u32>) -> AudioPlan {
        let over = length_s.is_some_and(audio_too_long);
        match (self.audio, over) {
            (false, _) => AudioPlan::Off,
            (true, false) => AudioPlan::Send,
            (true, true) => AudioPlan::TooLong,
        }
    }
}

/// `memo.recorded`: a recording is kept. Its source is the device.
pub fn memo_recorded(ctx: &Ctx<'_>, at: UnixSecs, memo: u32, facts: MemoFacts) -> Option<Draft> {
    ctx.wants(EventKind::MemoRecorded).then(|| {
        let o = Origin::standalone(at, Source::Device);
        let plan = ctx.audio_plan(facts.length_s);
        let mut record = MemoRecord::bare(memo, facts);
        if plan == AudioPlan::TooLong {
            record.audio = Some(AudioNote::TooLong);
        }
        ctx.draft(&o, EventKind::MemoRecorded, Data::Memo(record))
    })
}

/// `memo.transcribed`: a transcript of `text_len` bytes is stored.
pub fn memo_transcribed(
    ctx: &Ctx<'_>,
    at: UnixSecs,
    memo: u32,
    facts: MemoFacts,
    text_len: u32,
) -> Option<Draft> {
    ctx.wants(EventKind::MemoTranscribed).then(|| {
        let o = Origin::standalone(at, Source::Device);
        let record = MemoRecord::bare(memo, facts);
        ctx.memo_draft(&o, EventKind::MemoTranscribed, record, Some(text_len))
    })
}

/// `memo.deleted`: the bare id, for a memo without a result (one with a result is deleted by a
/// journal record, which [`derive`] turns into this event and the items'). `source` is the page or
/// the device's own buttons.
pub fn memo_deleted(ctx: &Ctx<'_>, at: UnixSecs, source: Source, memo: u32) -> Option<Draft> {
    ctx.wants(EventKind::MemoDeleted)
        .then(|| deleted_draft(ctx, &Origin::standalone(at, source), memo))
}

pub(crate) fn deleted_draft(ctx: &Ctx<'_>, o: &Origin, memo: u32) -> Draft {
    let facts = MemoFacts {
        started: None,
        length_s: None,
        states: MemoStates {
            transcribe: TranscribeState::NotQueued,
            organise: OrganiseState::NotOrganised,
        },
    };
    let data = Data::Memo(MemoRecord::bare(memo, facts));
    ctx.draft(o, EventKind::MemoDeleted, data)
}

/// `memo.organised` for a memo the agenda holds (**Send existing data**): the result in full.
pub fn memo_organised(
    ctx: &Ctx<'_>,
    at: UnixSecs,
    source: Source,
    a: &Agenda,
    memo: u32,
) -> Option<Draft> {
    if !ctx.wants(EventKind::MemoOrganised) {
        return None;
    }
    let stored = RecordingId::new(memo).and_then(|id| a.memo(id))?;
    let record = MemoRecord::of(a, stored, ctx.memos.facts(memo));
    let o = Origin::standalone(at, source);
    Some(organised_draft(ctx, &o, record))
}

pub(crate) fn organised_draft(ctx: &Ctx<'_>, o: &Origin, record: MemoRecord) -> Draft {
    let len = ctx.memos.transcript_len(record.id);
    ctx.memo_draft(o, EventKind::MemoOrganised, record, len)
}

/// The item as it is now, as a `snapshot` (**Send existing data**, the answer to a stale command):
/// `None` when it is gone or its kind is switched off. A command's answer names the command through
/// `command`.
pub fn snapshot_item(
    ctx: &Ctx<'_>,
    at: UnixSecs,
    source: Source,
    command: Option<&str>,
    a: &Agenda,
    item: ItemRef,
) -> Option<Draft> {
    let o = Origin {
        jseq: None,
        at,
        source,
        command: command.map(str::to_owned),
    };
    let (kind, data) = ops::item_data(a, item)?;
    ctx.wants(kind)
        .then(|| ctx.draft(&o, kind, data).with_op(Operation::Snapshot))
}

impl Draft {
    fn with_op(mut self, op: Operation) -> Draft {
        self.event = self.event.with_op(op);
        self
    }
}

/// **Send existing data**, items only: one `snapshot` per open task, then one per
/// event, by id; `skip` and `take` cut a slice of that list (the App appends them 50 at a time).
/// The memos' events are [`memo_organised`], [`memo_transcribed`] and [`memo_recorded`], one per
/// memo on the card.
pub fn snapshot(ctx: &Ctx<'_>, at: UnixSecs, a: &Agenda, skip: usize, take: usize) -> Vec<Draft> {
    let open_tasks = a.tasks().filter(|t| !t.done).map(|t| ItemRef {
        kind: ItemKind::Task,
        id: t.id.get(),
    });
    let events = a.events().map(|e| ItemRef {
        kind: ItemKind::Event,
        id: e.id.get(),
    });
    open_tasks
        .chain(events)
        .skip(skip)
        .take(take)
        .filter_map(|item| snapshot_item(ctx, at, Source::Device, None, a, item))
        .collect()
}

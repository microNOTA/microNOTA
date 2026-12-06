// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the derivation: one test per row of the derivation table, the order, the
//! source and the command, the switches and the transcript rule, the memo's own events and the
//! journal of an older version. Every derived event is checked against the published schema.

mod fixtures;
mod memo;
mod records;
mod switches;

use crate::agenda::journal::{apply, Op, Record, Src};
use crate::agenda::model::Agenda;
use crate::outlet::derive::{derive, source_of, Before, Ctx, Draft, Memos, Switches};
use crate::outlet::tests::schema::published;
use crate::outlet::tests::validate::assert_valid;
use crate::outlet::wire::tests::fixture::agenda;
use crate::outlet::wire::{
    Event, EventKind, MemoFacts, MemoStates, Operation, OrganiseState, TranscribeState,
};
use crate::time::UnixSecs;
use crate::tz::{self, TzRule};

pub(super) const NOW: i64 = 1_793_000_000;

/// The library and the queues: every memo recorded at 1_792_000_000, 95 s long, transcribed and
/// organised; `transcript` is the length every memo's transcript has.
pub(super) struct Library {
    pub transcript: Option<u32>,
}

impl Memos for Library {
    fn facts(&self, _memo: u32) -> MemoFacts {
        MemoFacts {
            started: Some(UnixSecs::new(1_792_000_000)),
            length_s: Some(95),
            states: MemoStates {
                transcribe: TranscribeState::Done,
                organise: OrganiseState::Organised,
            },
        }
    }

    fn transcript_len(&self, _memo: u32) -> Option<u32> {
        self.transcript
    }
}

/// What a derivation is given besides the record.
pub(super) struct Rig {
    pub rule: TzRule,
    pub library: Library,
    pub switches: Switches,
    pub transcripts: bool,
    pub audio: bool,
}

impl Rig {
    pub fn new() -> Rig {
        Rig {
            rule: tz::parse("CET-1CEST,M3.5.0,M10.5.0/3").expect("a rule"),
            library: Library {
                transcript: Some(1200),
            },
            switches: Switches::ALL,
            transcripts: true,
            audio: false,
        }
    }

    pub fn ctx(&self) -> Ctx<'_> {
        Ctx {
            device: "nota-1a2b",
            zone: "Europe/Berlin",
            rule: &self.rule,
            switches: self.switches,
            transcripts: self.transcripts,
            audio: self.audio,
            memos: &self.library,
        }
    }
}

/// A record the way the App makes one: `seq` one above the fixture's last, `at` later.
pub(super) fn record(seq: u64, src: Src, op: Op) -> Record {
    Record::new(seq, NOW + seq as i64, src, op)
}

/// Fits the published schema of an event, as the outbox would write it.
pub(super) fn conforms(drafts: &[Draft]) {
    for (n, d) in drafts.iter().enumerate() {
        let event = d.clone().numbered(&format!("0000002a-{n}"));
        let value = serde_json::to_value(&event).expect("serializes");
        assert_valid(
            &format!("a derived {}", event.kind),
            &published("event.json"),
            &value,
        );
    }
}

/// What the App does with a record: read what it needs before, apply, derive, and what is derived
/// fits the schema.
pub(super) fn step(rig: &Rig, a: &mut Agenda, rec: &Record) -> Vec<Draft> {
    let before = Before::of(rec, a);
    apply(a, rec).expect("the record applies");
    let drafts = derive(rec, a, &before, &rig.ctx());
    conforms(&drafts);
    drafts
}

/// The fixture agenda (tasks 1 to 3, events 1 to 3, memo 7, question 1; last record 9).
pub(super) fn fresh() -> (Rig, Agenda) {
    (Rig::new(), agenda())
}

/// `(kind, id of the data, op, change)` of each draft, the shape a test compares.
pub(super) fn shape(drafts: &[Draft]) -> Vec<(String, u32, Option<Operation>, Option<String>)> {
    drafts
        .iter()
        .map(|d| {
            let e = &d.event;
            let id = match serde_json::to_value(&e.data) {
                Ok(v) => v["id"].as_u64().unwrap_or(0) as u32,
                Err(_) => 0,
            };
            (e.kind.to_string(), id, e.op, e.change.clone())
        })
        .collect()
}

pub(super) fn row(
    kind: &str,
    id: u32,
    op: Option<Operation>,
    change: Option<&str>,
) -> (String, u32, Option<Operation>, Option<String>) {
    (kind.to_owned(), id, op, change.map(str::to_owned))
}

pub(super) fn data(e: &Event) -> serde_json::Value {
    serde_json::to_value(&e.data).expect("serializes")
}

pub(super) fn kinds(drafts: &[Draft]) -> Vec<EventKind> {
    drafts.iter().map(|d| d.event.kind).collect()
}

pub(super) fn source_word(src: Src) -> &'static str {
    source_of(src).as_str()
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The data file's two reads of the agenda, as pure functions
//! of a [`Read`] like the page's: the firmware runs them on the `app` thread, the fake in a test.
//!
//! The words are the user's own; nothing here logs them.
//!
//! `device::export::{front, records}`.

use std::io;

use nota_core::data::export::{self, ExportSettings, Head};
use nota_core::outlet::wire::{MemoFacts, MemoRecord, MemoStates, OrganiseState, TranscribeState};
use nota_core::recording::Meta;
use nota_core::transcribe::state::MemoState;

use super::Read;

/// The file up to its first memo: the head, the settings and the whole agenda, serialised in this
/// one read into one buffer.
pub fn front(r: &Read, device: &str, settings: &ExportSettings) -> io::Result<Vec<u8>> {
    export::front(
        &Head {
            device,
            exported: r.now,
        },
        settings,
        r.agenda,
    )
}

/// The record of each memo, in the order given: an organised memo with its result (title,
/// summary, what it made, its changes, its usage), any other as the recording alone. The
/// transcript is not here; it comes from the card.
pub fn records(r: &Read, memos: &[(Meta, MemoState)]) -> Vec<MemoRecord> {
    memos
        .iter()
        .map(|&(meta, state)| {
            let id = meta.id();
            let stored = r.agenda.memo(id);
            let organise = if stored.is_some() {
                OrganiseState::Organised
            } else {
                r.org.state(id).into()
            };
            let facts = MemoFacts {
                started: meta.recorded_at(),
                length_s: u32::try_from(meta.length_secs()).ok(),
                states: MemoStates {
                    transcribe: TranscribeState::from(state),
                    organise,
                },
            };
            match stored {
                Some(memo) => MemoRecord::of(r.agenda, memo, facts),
                None => MemoRecord::bare(id.number(), facts),
            }
        })
        .collect()
}

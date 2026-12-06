// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The outbox's request bodies: [`Outbox::build_next`] takes the next
//! [`nota_core::outlet::batch::next`] plan and writes it into one buffer, reading one line at a
//! time and each transcript from its `.TXT`; [`Outbox::pull_request`] is the body of a pull alone.
//!
//! The words of the request are `nota_core::outlet::batch::body`'s; this reads the card.
//! Nothing here changes the outbox: the caller sends the body and then marks
//! [`Built::carried`] and [`Built::left_out`] delivered ([`Outbox::delivered`]).
//!
//! `Outbox::{plan, build_next, pull_request}`, `Delivery` and `Built{body, carried, left_out, gap, pull,
//! last}`: the next request's body from the card, lines one at a time, the `.TXT` read for the references.

use std::io::{self, Read};

use nota_core::outlet::batch::body::{read_limit, BodyWriter, Prepared, Text};
use nota_core::outlet::batch::{self, Plan};
use nota_core::outlet::index::Item;
use nota_core::outlet::line::Kind;
use nota_core::outlet::state::Epoch;
use nota_core::outlet::wire::{event_id, AudioMeta, PullAsk, RequestKind};
use nota_core::{RecordingId, UnixSecs};

use super::{bad_data, refused, Outbox};
use crate::transcript::transcript_path;
use crate::vfs::Vfs;

/// What the next request is made with.
#[derive(Debug, Clone, Copy)]
pub struct Delivery<'a> {
    pub device: &'a str,
    pub sent: UnixSecs,
    /// The pull is due in this session and no request carried it yet: the request marks it if it
    /// is the last one.
    pub pull: bool,
    /// A fresh random epoch, used only while the outbox has none and nothing was sent.
    pub epoch: Epoch,
}

/// A request body and what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Built {
    pub body: Vec<u8>,
    /// The numbers of the lines in the body, in its order.
    pub carried: Vec<u32>,
    /// The numbers of lines that are not in it and never will be: a withdrawn memo's, or a line
    /// that holds no event. Mark them delivered with the others.
    pub left_out: Vec<u32>,
    /// The gap record is the head of the body: mark the gap delivered with it.
    pub gap: bool,
    /// The body carries the pull flag.
    pub pull: bool,
    /// The plan had nothing after it: this is the session's last delivery.
    pub last: bool,
}

/// What the answer to a built request marks: kept by the outbox between the build and
/// the answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Flight {
    /// The lines to mark delivered after a `2xx`: the body's and the ones left out.
    pub(super) ns: Vec<u32>,
    pub(super) gap: bool,
    /// The request asked for the pull.
    pub(super) pull: bool,
}

impl Built {
    /// Entries in the body's `events`.
    pub fn events(&self) -> usize {
        self.carried.len() + usize::from(self.gap)
    }

    /// Nothing to send (every line was left out and there is no gap).
    pub fn is_empty(&self) -> bool {
        self.events() == 0
    }
}

/// The words of a memo's transcript, up to what a body can hold; `None` without the file.
fn read_text<V: Vfs>(vfs: &mut V, memo: u32) -> io::Result<Option<Text>> {
    let id = RecordingId::new(memo).ok_or_else(bad_data)?;
    let file = match vfs.open_read(&transcript_path(id)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(read_limit()).read_to_end(&mut bytes)?;
    Ok(Some(Text::of_file(&bytes)))
}

impl Outbox {
    /// What the next request would hold (counts for the status, `is_last` for the pull).
    pub fn plan(&self) -> Plan {
        batch::next(&self.index, &self.state)
    }

    /// The body of the next delivery, or `None` when nothing waits. Draws the epoch first if it
    /// is still zero (the ids need it). An error is a card error: nothing changed, try again later.
    pub fn build_next<V: Vfs>(
        &mut self,
        vfs: &mut V,
        request: &Delivery<'_>,
    ) -> io::Result<Option<Built>> {
        let plan = self.plan();
        if plan.is_empty() {
            return Ok(None);
        }
        self.draw_epoch(vfs, request.epoch)?;
        if self.state.epoch.is_zero() {
            return Err(refused());
        }
        self.build(vfs, &plan, request).map(Some)
    }

    fn build<V: Vfs>(&self, vfs: &mut V, plan: &Plan, request: &Delivery<'_>) -> io::Result<Built> {
        let pull = request.pull && plan.is_last();
        let ask = pull.then(|| PullAsk {
            after: self.state.pull_after().map(str::to_owned),
        });
        let mut writer = BodyWriter::new(RequestKind::Delivery, request.device, request.sent, ask);
        if let Some(gap) = self.state.gap_record().filter(|_| plan.gap) {
            writer.gap(&gap);
        }
        let (mut carried, mut left_out) = (Vec::new(), Vec::new());
        for item in &plan.lines {
            let (n, entry) = self.read_entry(vfs, item)?;
            let withdrawn = entry.kind != nota_core::outlet::line::Kind::MemoDeleted
                && entry.memo.is_some_and(|memo| self.state.is_withdrawn(memo));
            let written = !withdrawn && self.write_line(vfs, &mut writer, n, &entry)?;
            if written {
                carried.push(n);
            } else {
                left_out.push(n);
            }
        }
        Ok(Built {
            body: writer.finish(),
            carried,
            left_out,
            gap: plan.gap,
            pull,
            last: plan.is_last(),
        })
    }

    /// Puts one line in the body; `false` when it holds no event to send.
    fn write_line<V: Vfs>(
        &self,
        vfs: &mut V,
        writer: &mut BodyWriter,
        n: u32,
        entry: &nota_core::outlet::line::Entry,
    ) -> io::Result<bool> {
        if entry.kind.is_priority() {
            return Ok(writer.results(entry).is_ok());
        }
        let Ok(prepared) = Prepared::of(entry) else {
            return Ok(false);
        };
        let text = match prepared.wants_text() {
            Some(memo) => read_text(vfs, memo)?,
            None => None,
        };
        let id = event_id(self.state.epoch.0, u64::from(n));
        writer.event(&id, prepared, text);
        Ok(true)
    }

    /// The oldest audio entry that may go now: its memo is not withdrawn
    /// and its `memo.recorded` is no longer waiting (the entry follows that event's delivery).
    pub fn next_audio(&self) -> Option<Item> {
        self.index.iter().copied().find(|item| {
            item.kind() == Kind::Audio
                && item.memo().is_some_and(|memo| {
                    !self.state.is_withdrawn(memo) && !self.index.has(memo, Kind::MemoRecorded)
                })
        })
    }

    /// The `meta` part of the audio request of `item` (an entry [`Outbox::next_audio`] gave):
    /// the event is the id of the memo's `memo.recorded` line (empty where that kind was not
    /// sent, so there is no such line). `length_s` is the recording's, from the library.
    pub fn audio_meta<V: Vfs>(
        &mut self,
        vfs: &mut V,
        item: &Item,
        device: &str,
        epoch: Epoch,
        length_s: u32,
    ) -> io::Result<Vec<u8>> {
        let memo = item.memo().ok_or_else(bad_data)?;
        let (_, entry) = self.read_entry(vfs, item)?;
        self.draw_epoch(vfs, epoch)?;
        // the entry's JSON is the number of the `memo.recorded` line, or `null`
        let epoch = self.state.epoch.0;
        let event = entry
            .json
            .parse::<u32>()
            .ok()
            .filter(|_| epoch != 0)
            .map_or_else(String::new, |n| event_id(epoch, u64::from(n)));
        Ok(AudioMeta::new(device, memo, &event, length_s).to_bytes())
    }

    /// The body of a pull alone: no events, `pull.after` the last batch applied.
    pub fn pull_request(&self, device: &str, sent: UnixSecs) -> Vec<u8> {
        let ask = PullAsk {
            after: self.state.pull_after().map(str::to_owned),
        };
        BodyWriter::new(RequestKind::Pull, device, sent, Some(ask)).finish()
    }
}

#[cfg(test)]
mod tests;

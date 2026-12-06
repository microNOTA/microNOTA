// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The next request of a delivery and its body.
//!
//! * [`next`] chooses from the store's [`Index`] which lines go in one request, from nothing but
//!   what the index holds: the gap first if one is owed, then the command results
//!   (`K_OUT_PRIORITY`), then **whole journal records in `n` order** up to `P_OUT_BATCH` (20
//!   events or 64 KiB, a transcript at its escaped size). A record is never split; a group that
//!   is larger than the batch goes alone, and nothing behind it is taken ahead of it (order). Audio entries are not events and never in a plan.
//! * [`body`] writes the request: the envelope, the gap, the results and the events without the
//!   line's own bookkeeping, with a transcript's words where a line holds a `{"$text":memo}`
//!   reference. The store reads the card and calls it (`nota-storage`'s `outbox::body`).
//!
//! Pure: no I/O.
//!
//! `next(&Index, &OutletState) -> Plan`: the gap, the command results and whole records in `n` order up to
//! `P_OUT_BATCH`; a larger group goes alone. `Item::fill` is the transcript's escaped size.

pub mod body;

#[cfg(test)]
mod tests;

use super::index::{Index, Item};
use super::line::Kind;
use super::state::OutletState;
use crate::params::P_OUT_BATCH;

/// What the gap record counts for in a batch's bytes (its JSON is about 110).
pub const GAP_BYTES: u64 = 128;

/// One request's worth of lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The state's gap record heads the request.
    pub gap: bool,
    /// The lines: command results first, then events in the order of their numbers.
    pub lines: Vec<Item>,
    /// Lines that could go are left for another request: this one is not the last.
    pub more: bool,
}

impl Plan {
    /// Nothing to send: no gap and no line.
    pub fn is_empty(&self) -> bool {
        !self.gap && self.lines.is_empty()
    }

    /// The entries of the request's `events`.
    pub fn events(&self) -> usize {
        usize::from(self.gap) + self.lines.len()
    }

    /// The numbers of the lines in the plan's order: what the store marks delivered.
    pub fn ns(&self) -> Vec<u32> {
        self.lines.iter().map(Item::n).collect()
    }

    /// Everything that could be sent is in this request: it is the one that may carry the pull
    /// flag.
    pub fn is_last(&self) -> bool {
        !self.more
    }
}

/// A line a delivery may carry: an event or results, of a memo that was not deleted
/// (the store has already taken a withdrawn memo's lines out, this is the second
/// guard).
fn sendable(item: &Item, state: &OutletState) -> bool {
    let withdrawn = item.kind() != Kind::MemoDeleted
        && item.memo().is_some_and(|memo| state.is_withdrawn(memo));
    item.kind() != Kind::Audio && !withdrawn
}

fn cost(item: &Item) -> u64 {
    item.len() + item.fill()
}

/// How far the lines from `at` that share a journal record go; a line of no record is its own.
fn group_end(items: &[&Item], at: usize) -> usize {
    let jseq = items[at].jseq();
    if jseq == 0 {
        return at + 1;
    }
    let same = items[at..].iter().take_while(|i| i.jseq() == jseq).count();
    at + same
}

struct Load {
    events: usize,
    bytes: u64,
}

impl Load {
    fn fits(&self, group: &[&Item]) -> bool {
        let events = self.events + group.len();
        let bytes = self.bytes + group.iter().map(|i| cost(i)).sum::<u64>();
        events <= P_OUT_BATCH.events as usize && bytes <= P_OUT_BATCH.bytes.get()
    }
}

/// Takes `group` into `plan` when it fits, or when the plan holds nothing yet (a group larger
/// than a batch goes alone).
fn take(plan: &mut Plan, load: &mut Load, group: &[&Item]) -> bool {
    if !plan.is_empty() && !load.fits(group) {
        return false;
    }
    load.events += group.len();
    load.bytes += group.iter().map(|i| cost(i)).sum::<u64>();
    plan.lines.extend(group.iter().map(|i| **i));
    true
}

/// The lines of the next request (module doc). Empty when nothing waits.
pub fn next(index: &Index, state: &OutletState) -> Plan {
    let (priority, normal): (Vec<&Item>, Vec<&Item>) = index
        .iter()
        .filter(|item| sendable(item, state))
        .partition(|item| item.kind().is_priority());
    let gap = state.gap.is_some();
    let mut plan = Plan {
        gap,
        lines: Vec::new(),
        more: false,
    };
    let mut load = Load {
        events: usize::from(gap),
        bytes: if gap { GAP_BYTES } else { 0 },
    };
    for item in &priority {
        if !take(&mut plan, &mut load, &[item]) {
            plan.more = true;
            return plan;
        }
    }
    let mut at = 0;
    while at < normal.len() {
        let end = group_end(&normal, at);
        if !take(&mut plan, &mut load, &normal[at..end]) {
            plan.more = true;
            break;
        }
        at = end;
    }
    plan
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The outbox's index: one small record per undelivered line.
//!
//! The store keeps it in PSRAM beside the file: at most [`P_OUT_MAX`] lines of 24 bytes (48 KB).
//! It is what the App's counts, the batch builder and the cap work from; no event is read until a
//! body is built. Lines of withdrawn memos, delivered lines and dropped ones are not in it, so
//! "pending" is "in the index".
//!
//! `Index` and `Item` are the 24-byte record of every pending line.

use super::line::{Head, Kind, Src};
use crate::params::{P_OUT_BATCH, P_OUT_MAX};
use crate::time::UnixSecs;

/// One undelivered line: its number, where it is in the file, what it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item {
    n: u32,
    /// The file offset (low 24 bits: the file is read to 16 MiB) under the transcript's size
    /// (high 8 bits, in [`FILL_UNIT`]s, saturated).
    place: u32,
    len: u32,
    /// The journal record the line came from (saturated at `u32::MAX`), 0 for none: lines of
    /// one record share it and are never split across requests.
    jseq: u32,
    /// UTC seconds, saturated: the span of a gap.
    at: u32,
    /// The memo number (24 bits, a recording is at most 9 999 999) over the kind's code.
    tag: u32,
}

/// The offsets an item can address: the outbox is never read past 16 MiB.
const OFFSET_BITS: u32 = 24;
const OFFSET_MASK: u32 = (1 << OFFSET_BITS) - 1;
/// What one step of an item's [`Item::fill`] stands for, in bytes.
pub const FILL_UNIT: u64 = 512;
/// The most an item's fill says: more than a batch holds ([`P_OUT_BATCH`]), so a line this big
/// goes alone whatever its real size.
pub const FILL_MAX: u64 = 255 * FILL_UNIT;
const _: () = assert!(FILL_MAX > P_OUT_BATCH.bytes.get());

/// The planned size of an index record.
pub const ITEM_BYTES: usize = 24;
const _: () = assert!(std::mem::size_of::<Item>() <= ITEM_BYTES);

impl Item {
    /// `None` when the file offset is beyond the 16 MiB or the line beyond the 4 GiB the index
    /// can address. `head.size` of a line that holds a transcript reference is the escaped size
    /// of the words the body will hold: the item keeps it, rounded up, so the
    /// batch can count it; of an audio entry it is the recording and the item does not keep it.
    pub fn new(head: &Head, offset: u64, len: u64) -> Option<Item> {
        let jseq = match head.src {
            Src::Journal(j) => u32::try_from(j).unwrap_or(u32::MAX),
            _ => 0,
        };
        let offset = u32::try_from(offset).ok().filter(|o| *o <= OFFSET_MASK)?;
        let fill = match head.kind {
            Kind::Audio => 0,
            _ => u64::from(head.size)
                .div_ceil(FILL_UNIT)
                .min(FILL_MAX / FILL_UNIT) as u32,
        };
        Some(Item {
            n: head.n,
            place: fill << OFFSET_BITS | offset,
            len: u32::try_from(len).ok()?,
            jseq,
            at: head.at.to_stamp(),
            tag: head.memo.unwrap_or(0) << 8 | u32::from(head.kind.code()),
        })
    }

    pub const fn n(&self) -> u32 {
        self.n
    }

    pub const fn offset(&self) -> u64 {
        (self.place & OFFSET_MASK) as u64
    }

    /// The most the words the body adds to this line come to, in escaped bytes (0 for a line
    /// with no transcript): a step of [`FILL_UNIT`], saturated at [`FILL_MAX`].
    pub const fn fill(&self) -> u64 {
        (self.place >> OFFSET_BITS) as u64 * FILL_UNIT
    }

    /// The line's bytes in the file, its sealing and newline included.
    pub const fn len(&self) -> u64 {
        self.len as u64
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn kind(&self) -> Kind {
        // The code was written from a `Kind` and the tag is private.
        Kind::from_code((self.tag & 0xff) as u8).unwrap_or(Kind::TaskChanged)
    }

    pub fn memo(&self) -> Option<u32> {
        let memo = self.tag >> 8;
        (memo != 0).then_some(memo)
    }

    pub const fn jseq(&self) -> u32 {
        self.jseq
    }

    pub fn at(&self) -> UnixSecs {
        UnixSecs::new(i64::from(self.at))
    }

    /// The file offset moved (the file was rewritten).
    pub fn moved(&mut self, offset: u64) {
        let offset = u32::try_from(offset).map_or(OFFSET_MASK, |o| o.min(OFFSET_MASK));
        self.place = self.place & !OFFSET_MASK | offset;
    }
}

/// The result of removing items: how many, and whether they were the oldest ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Removed {
    pub count: usize,
    /// Every removed item came before every item that stays: the file's head is dead, nothing
    /// in its middle.
    pub prefix: bool,
}

/// The undelivered lines in the order of their numbers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Index {
    items: Vec<Item>,
    bytes: u64,
}

impl Index {
    pub fn new() -> Index {
        Index::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The file bytes of the pending lines.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn first_n(&self) -> Option<u32> {
        self.items.first().map(Item::n)
    }

    pub fn last_n(&self) -> Option<u32> {
        self.items.last().map(Item::n)
    }

    /// The caller keeps the order: numbers rise.
    pub fn push(&mut self, item: Item) {
        debug_assert!(self.last_n().is_none_or(|last| last < item.n));
        self.bytes += item.len();
        self.items.push(item);
    }

    pub fn truncate(&mut self, len: usize) {
        for item in self.items.drain(len.min(self.items.len())..) {
            self.bytes -= item.len();
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.bytes = 0;
    }

    /// Lines about this memo of this kind (a `memo.recorded` already waiting is not added twice).
    pub fn has(&self, memo: u32, kind: Kind) -> bool {
        self.items
            .iter()
            .any(|i| i.memo() == Some(memo) && i.kind() == kind)
    }

    pub fn count_kind(&self, kind: Kind) -> usize {
        self.items.iter().filter(|i| i.kind() == kind).count()
    }

    /// How many of the oldest lines must go for the rest to fit [`P_OUT_MAX`].
    pub fn over_cap(&self) -> usize {
        let mut count = self.items.len();
        let mut bytes = self.bytes;
        let mut drop = 0;
        let events = P_OUT_MAX.events as usize;
        while count > events || bytes > P_OUT_MAX.bytes.get() {
            let Some(item) = self.items.get(drop) else {
                break;
            };
            count -= 1;
            bytes -= item.len();
            drop += 1;
        }
        drop
    }

    /// The times of the oldest `k` lines: the span a gap covers.
    pub fn span(&self, k: usize) -> Option<(UnixSecs, UnixSecs)> {
        let times = self.items.iter().take(k).map(|i| i.at);
        let from = times.clone().min()?;
        let to = times.max()?;
        Some((UnixSecs::new(i64::from(from)), UnixSecs::new(i64::from(to))))
    }

    /// Drops the oldest `k` lines.
    pub fn drop_oldest(&mut self, k: usize) {
        for item in self.items.drain(..k.min(self.items.len())) {
            self.bytes -= item.len();
        }
    }

    /// Removes the items `gone` is true of.
    pub fn remove(&mut self, mut gone: impl FnMut(&Item) -> bool) -> Removed {
        let mut count = 0;
        let mut seen_kept = false;
        let mut prefix = true;
        let mut bytes = self.bytes;
        self.items.retain(|item| {
            if gone(item) {
                count += 1;
                bytes -= item.len();
                prefix &= !seen_kept;
                false
            } else {
                seen_kept = true;
                true
            }
        });
        self.bytes = bytes;
        Removed { count, prefix }
    }

    /// The `sent` mark that follows from what is left: every line before the first pending one is
    /// done; with none pending, every line up to `n` (the last one written) is.
    pub fn done_mark(&self, n: u32) -> u32 {
        self.first_n().map_or(n, |first| first - 1)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Item> {
        self.items.iter()
    }
}

#[cfg(test)]
mod tests;

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The agenda's long-lived memory: one text arena and typed list pools.
//!
//! On the device every allocation below 2 KiB lands in internal RAM, so an item that owns a
//! `String` or a `Vec` would put several hundred KB there at `P_CAPACITY`. Items are therefore plain
//! `Copy` records whose text is a [`TextRef`] into one [`Arena`] and whose lists are a [`List`] into a
//! [`Pool`]. Both only grow by appending; what an edit leaves behind is reclaimed when the agenda is
//! compacted with the snapshot (`Agenda::compact`). The few big `Vec`s are the only allocations.

use std::fmt;
use std::marker::PhantomData;

/// A text or a list does not fit a reference (`u16` length, `u32` offset).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooLong;

/// Where a text lives in the [`Arena`]. Eight bytes, `Copy`, no heap of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextRef {
    off: u32,
    len: u16,
}

impl TextRef {
    /// The empty text: stores nothing.
    pub const EMPTY: TextRef = TextRef { off: 0, len: 0 };

    pub const fn is_empty(self) -> bool {
        self.len == 0
    }

    /// Length in bytes.
    pub const fn len(self) -> usize {
        self.len as usize
    }
}

/// All text of the agenda, appended one after another.
#[derive(Default)]
pub struct Arena {
    text: String,
}

/// The words of a memo are private: `Debug` prints the size only.
impl fmt::Debug for Arena {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Arena({} bytes)", self.text.len())
    }
}

impl Arena {
    pub const fn new() -> Arena {
        Arena {
            text: String::new(),
        }
    }

    /// An arena with room for `bytes` of text, so loading an image never grows it.
    pub(crate) fn with_capacity(bytes: usize) -> Arena {
        Arena {
            text: String::with_capacity(bytes),
        }
    }

    /// Appends `s`. The empty text takes no room.
    pub fn push(&mut self, s: &str) -> Result<TextRef, TooLong> {
        if s.is_empty() {
            return Ok(TextRef::EMPTY);
        }
        let len = u16::try_from(s.len()).map_err(|_| TooLong)?;
        let off = u32::try_from(self.text.len()).map_err(|_| TooLong)?;
        u32::try_from(self.text.len() + s.len()).map_err(|_| TooLong)?;
        self.text.push_str(s);
        Ok(TextRef { off, len })
    }

    /// The text, or `""` for a reference that does not belong to this arena.
    pub fn get(&self, r: TextRef) -> &str {
        let start = r.off as usize;
        self.text
            .get(start..start + r.len as usize)
            .unwrap_or_default()
    }

    /// Copies the text `r` of `from` to the end of this arena (compaction). It cannot fail: this
    /// arena only ever receives a subset of `from`, so every offset is below the source's, which
    /// fitted; the offset saturates, and then reads as `""`, rather than panicking.
    pub(crate) fn copy_from(&mut self, from: &Arena, r: TextRef) -> TextRef {
        let text = from.get(r);
        if text.is_empty() {
            return TextRef::EMPTY;
        }
        let off = u32::try_from(self.text.len()).unwrap_or(u32::MAX);
        self.text.push_str(text);
        TextRef { off, len: r.len }
    }

    /// Bytes in use (including text nothing refers to any more).
    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Bytes reserved from the allocator.
    pub fn capacity(&self) -> usize {
        self.text.capacity()
    }
}

/// A run of elements in a [`Pool`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    off: u32,
    len: u16,
}

impl Span {
    pub const EMPTY: Span = Span { off: 0, len: 0 };

    pub const fn len(self) -> usize {
        self.len as usize
    }

    pub const fn is_empty(self) -> bool {
        self.len == 0
    }
}

/// Lists of one element type, appended one after another.
#[derive(Debug)]
pub struct Pool<T> {
    items: Vec<T>,
}

impl<T> Default for Pool<T> {
    fn default() -> Self {
        Pool::new()
    }
}

impl<T> Pool<T> {
    pub const fn new() -> Pool<T> {
        Pool { items: Vec::new() }
    }

    /// A pool with room for `elements`, so loading an image never grows it.
    pub(crate) fn with_capacity(elements: usize) -> Pool<T> {
        Pool {
            items: Vec::with_capacity(elements),
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.items.capacity()
    }
}

impl<T: Copy> Pool<T> {
    /// Appends a list. The empty list takes no room.
    pub fn push_list(&mut self, items: &[T]) -> Result<Span, TooLong> {
        self.push_iter(items.iter().copied())
    }

    /// As [`Pool::push_list`], from an iterator that knows its length.
    pub fn push_iter(&mut self, items: impl ExactSizeIterator<Item = T>) -> Result<Span, TooLong> {
        if items.len() == 0 {
            return Ok(Span::EMPTY);
        }
        let len = u16::try_from(items.len()).map_err(|_| TooLong)?;
        let off = u32::try_from(self.items.len()).map_err(|_| TooLong)?;
        u32::try_from(self.items.len() + items.len()).map_err(|_| TooLong)?;
        self.items.extend(items);
        Ok(Span { off, len })
    }

    /// The list, or an empty slice for a span that does not belong to this pool.
    pub fn get(&self, span: Span) -> &[T] {
        let start = span.off as usize;
        self.items
            .get(start..start + span.len as usize)
            .unwrap_or_default()
    }

    pub fn get_mut(&mut self, span: Span) -> &mut [T] {
        let start = span.off as usize;
        self.items
            .get_mut(start..start + span.len as usize)
            .unwrap_or_default()
    }

    /// Copies the list `span` of `from` to the end of this pool (compaction); cannot fail for the
    /// reason given at [`Arena::copy_from`].
    pub(crate) fn copy_from(&mut self, from: &Pool<T>, span: Span) -> Span {
        let items = from.get(span);
        if items.is_empty() {
            return Span::EMPTY;
        }
        let off = u32::try_from(self.items.len()).unwrap_or(u32::MAX);
        self.items.extend_from_slice(items);
        Span { off, len: span.len }
    }
}

/// A stable number of one kind of item (`TaskId`, `TagId`, …) that a [`List`] may hold.
pub trait Id: Copy {
    fn raw(self) -> u32;
    fn from_raw(raw: u32) -> Self;
}

/// A list of `T` in one of the agenda's pools. The type says which pool (`u32` for the ids).
///
/// A list is never edited in place: records may share one (the instances of a series), so an edit
/// pushes a new list and the old one is reclaimed by compaction. The exception is a reminder list's
/// *states*, which belong to one item alone.
#[derive(Debug)]
pub struct List<T> {
    pub(crate) span: Span,
    kind: PhantomData<fn() -> T>,
}

impl<T> Clone for List<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for List<T> {}

impl<T> PartialEq for List<T> {
    fn eq(&self, other: &Self) -> bool {
        self.span == other.span
    }
}

impl<T> Eq for List<T> {}

impl<T> Default for List<T> {
    fn default() -> Self {
        List::EMPTY
    }
}

impl<T> List<T> {
    pub const EMPTY: List<T> = List::new(Span::EMPTY);

    pub(crate) const fn new(span: Span) -> List<T> {
        List {
            span,
            kind: PhantomData,
        }
    }

    pub const fn len(self) -> usize {
        self.span.len()
    }

    pub const fn is_empty(self) -> bool {
        self.span.is_empty()
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The event lines of one session: at most [`LINES_MAX`] lines and [`TEXT_MAX`]
//! bytes, in one buffer that is allocated at the first line. What does not fit is counted, not
//! kept. A `fieldlog` build keeps `K_FLD_EVENTS` lines in 24 KiB (one allocation over 2 KiB, so in
//! PSRAM) and hands the lines on while the device is awake, every `K_FLD_FLUSH`
//! lines or when the text passes three quarters of the buffer; what
//! still does not fit is counted by the kind of the line (`Drops`, the session line's `drop=`).

#[cfg(not(feature = "fieldlog"))]
pub const LINES_MAX: usize = 64;
#[cfg(not(feature = "fieldlog"))]
pub const TEXT_MAX: usize = 2048;
#[cfg(feature = "fieldlog")]
pub const LINES_MAX: usize = crate::params::K_FLD_EVENTS;
#[cfg(feature = "fieldlog")]
pub const TEXT_MAX: usize = crate::params::K_FLD_EVENTS_TEXT;

/// What was dropped, by the kind (`k=`) of the line or record: `tx:3;q:1` in the session line
/// (`;` because the session line's fields are comma-separated).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Drops(Vec<(String, u32)>);

impl Drops {
    pub fn add(&mut self, kind: &str) {
        self.add_n(kind, 1);
    }

    fn add_n(&mut self, kind: &str, n: u32) {
        match self.0.iter_mut().find(|(k, _)| k == kind) {
            Some((_, count)) => *count = count.saturating_add(n),
            None => self.0.push((kind.to_string(), n)),
        }
    }

    pub fn merge(&mut self, other: &Drops) {
        for (kind, n) in &other.0 {
            self.add_n(kind, *n);
        }
    }

    pub fn total(&self) -> u32 {
        self.0.iter().fold(0, |sum, (_, n)| sum.saturating_add(*n))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The count of one kind.
    pub fn of(&self, kind: &str) -> u32 {
        self.0
            .iter()
            .find(|(k, _)| k == kind)
            .map_or(0, |(_, n)| *n)
    }

    /// `kind:n` pairs, joined by `;`, in the order the kinds first dropped.
    pub fn text(&self) -> String {
        let pairs: Vec<String> = self.0.iter().map(|(k, n)| format!("{k}:{n}")).collect();
        pairs.join(";")
    }
}

/// Keeps `record` unless the session's table holds `max` already, in which case its kind is
/// counted in `dropped` (the platform's records).
pub fn keep_record(
    records: &mut Vec<super::Record>,
    dropped: &mut Drops,
    max: usize,
    record: super::Record,
) {
    if records.len() < max {
        records.push(record);
    } else {
        dropped.add(record.kind());
    }
}

/// A block of event lines on its way to the `store` thread (`StoreCmd::FieldAppend`); its `Debug`
/// prints the size, as the trace logs every command.
#[cfg(feature = "fieldlog")]
#[derive(Clone, PartialEq, Eq)]
pub struct FieldBlock(String);

#[cfg(feature = "fieldlog")]
impl FieldBlock {
    pub fn new(text: String) -> FieldBlock {
        FieldBlock(text)
    }

    pub fn text(&self) -> &str {
        &self.0
    }
}

#[cfg(feature = "fieldlog")]
impl core::fmt::Debug for FieldBlock {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "FieldBlock({} B)", self.0.len())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventBuf {
    text: String,
    /// Lines in `text` now.
    pending: usize,
    /// Lines kept this session, the handed-on ones included.
    kept: usize,
    drops: Drops,
}

impl EventBuf {
    pub const fn new() -> EventBuf {
        EventBuf {
            text: String::new(),
            pending: 0,
            kept: 0,
            drops: Drops(Vec::new()),
        }
    }

    /// Keeps `line` (no newline; control characters become `?`; `kind` is its `k=`) if the buffer
    /// still has room for it, else counts it under `kind`. Returns whether it was kept.
    pub fn push(&mut self, kind: &str, line: &str) -> bool {
        if self.pending >= LINES_MAX || self.text.len() + line.len() + 1 > TEXT_MAX {
            self.drops.add(kind);
            return false;
        }
        if self.text.capacity() == 0 {
            self.text.reserve_exact(TEXT_MAX);
        }
        self.text
            .extend(line.chars().map(|c| if c.is_control() { '?' } else { c }));
        self.text.push('\n');
        self.pending += 1;
        self.kept += 1;
        true
    }

    /// Whether the lines waiting should be handed on now: [`K_FLD_FLUSH`](crate::params) of
    /// them, or the text at three quarters of the buffer (a poll line is some 150 bytes).
    #[cfg(feature = "fieldlog")]
    pub fn flush_due(&self) -> bool {
        self.pending >= crate::params::K_FLD_FLUSH || self.text.len() >= TEXT_MAX / 4 * 3
    }

    /// The lines waiting, out of the buffer: it keeps its counts and allocates its text again at
    /// the next line.
    pub fn take_text(&mut self) -> String {
        self.pending = 0;
        core::mem::take(&mut self.text)
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Lines kept this session, those already handed on included.
    pub const fn lines(&self) -> usize {
        self.kept
    }

    pub fn dropped(&self) -> u32 {
        self.drops.total()
    }

    pub const fn drops(&self) -> &Drops {
        &self.drops
    }

    /// The bytes this buffer holds from the heap.
    pub fn capacity(&self) -> usize {
        self.text.capacity()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_kept_in_order_with_a_newline_each() {
        let mut buf = EventBuf::new();
        assert_eq!(buf.capacity(), 0);
        assert!(buf.push("a", "E,k=a"));
        assert!(buf.push("b", "E,k=b"));
        assert_eq!(buf.text(), "E,k=a\nE,k=b\n");
        assert_eq!((buf.lines(), buf.dropped()), (2, 0));
        assert_eq!(buf.capacity(), TEXT_MAX);
    }

    #[test]
    fn the_sixty_fifth_line_is_dropped_and_counted() {
        let mut buf = EventBuf::new();
        for _ in 0..LINES_MAX {
            assert!(buf.push("e", "E"));
        }
        assert!(!buf.push("e", "E"));
        assert!(!buf.push("e", "E"));
        assert_eq!((buf.lines(), buf.dropped()), (LINES_MAX, 2));
    }

    #[test]
    fn the_text_never_passes_two_kib() {
        let mut buf = EventBuf::new();
        let line = "x".repeat(99);
        let mut kept = 0;
        while buf.push("x", &line) {
            kept += 1;
        }
        assert_eq!(kept, TEXT_MAX / 100);
        assert!(buf.text().len() <= TEXT_MAX);
        assert_eq!(buf.dropped(), 1);
    }

    #[test]
    fn a_full_buffer_counts_what_it_dropped_by_kind() {
        let mut buf = EventBuf::new();
        for _ in 0..LINES_MAX {
            buf.push("poll", "E");
        }
        for kind in ["tx", "q", "tx", "tx"] {
            assert!(!buf.push(kind, "E"));
        }
        assert_eq!((buf.drops().of("tx"), buf.drops().of("q")), (3, 1));
        assert_eq!(buf.drops().text(), "tx:3;q:1");
        assert_eq!((buf.dropped(), buf.lines()), (4, LINES_MAX));
    }

    #[cfg(feature = "fieldlog")]
    #[test]
    fn lines_handed_on_leave_room_and_stay_counted() {
        let mut buf = EventBuf::new();
        let mut handed = 0;
        for i in 0..3 * crate::params::K_FLD_FLUSH {
            assert!(buf.push("poll", "E,k=poll,heap=1"), "line {i}");
            if buf.flush_due() {
                handed += buf.take_text().lines().count();
            }
        }
        assert_eq!(
            handed + buf.text().lines().count(),
            3 * crate::params::K_FLD_FLUSH
        );
        assert_eq!(
            (buf.lines(), buf.dropped()),
            (3 * crate::params::K_FLD_FLUSH, 0)
        );
        assert!(handed >= 2 * crate::params::K_FLD_FLUSH, "{handed}");
    }

    #[test]
    fn a_control_character_cannot_break_a_line() {
        let mut buf = EventBuf::new();
        buf.push("a", "E,m=a\nE,k=fake\r");
        assert_eq!(buf.text(), "E,m=a?E,k=fake?\n");
    }
}

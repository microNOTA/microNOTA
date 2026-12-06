// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The pages of a long text and the slot that holds it .
//!
//! The transcript view shows the whole transcript of a memo in pages of `lines` lines. The `store`
//! thread reads the text once; [`pages`] breaks it once, into the byte offsets where pages start,
//! with the same wrapping as [`crate::transcribe::preview::preview`] (the caller passes the
//! measure, so the rule is tested without a font). The page table is small (4 bytes a page); the
//! text is [`TranscriptText`], shared with the event, and lives in a [`TranscriptSlot`] that the
//! memo screen empties when it closes.
//!
//! `pages` are wrapped as `transcribe::preview`; `page_lines`, `TranscriptText` and `TranscriptSlot` (the
//! transcript view's text, freed with the memo screen) belong to it.

use std::fmt;
use std::sync::Arc;

use crate::app::{StoreCmd, StoreEvent};
use crate::nav::Rail;
use crate::recording::RecordingId;
use crate::transcribe::preview::preview;
use crate::view::{CardBody, SummaryBlock};

/// The room a transcript page has: lines of the transcript's face of at most `width` pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextBox {
    pub lines: usize,
    pub width: i32,
}

/// What the drawer tells the pager about the big card: the
/// firmware gives the `App` `nota_ui::pager()`, as it gives it the marquee's ruler. Core knows no
/// font; the sim passes fixed-pitch stand-ins.
#[derive(Clone, Copy)]
pub struct Pager {
    /// The transcript's lines per page and their width on `rail`.
    pub text: fn(Rail) -> TextBox,
    /// The width of a piece of the transcript in pixels.
    pub measure: fn(&str) -> i32,
    /// Where each page of the summary on `rail` starts (the first is `PageStart::FIRST`).
    pub blocks: fn(Rail, &[SummaryBlock]) -> Vec<PageStart>,
    /// The workbench's summary on `rail`, for a memo with (`true`) or without pills: its lines
    /// and the rows of the middle.
    pub bench: fn(Rail, bool, &[String]) -> Fit,
}

/// The summary of the workbench at the middle's width: the lines its bullets wrap to, and the rows
/// the middle has for them. The scroll has `lines - rows` steps (none when they fit).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fit {
    pub lines: usize,
    pub rows: usize,
}

impl Fit {
    /// The last first-line of the scroll: how many lines the middle cannot show, 0 when all fit.
    pub const fn overflow(self) -> usize {
        self.lines.saturating_sub(self.rows)
    }
}

/// Where a page of the summary starts: a block and the line of it. A bullet is wrapped in full, and
/// one taller than the rest of a page goes on over the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PageStart {
    pub block: usize,
    pub line: usize,
}

impl PageStart {
    pub const FIRST: PageStart = PageStart { block: 0, line: 0 };

    /// The start of a page at the top of `block`.
    pub const fn at(block: usize) -> PageStart {
        PageStart { block, line: 0 }
    }
}

/// The body of summary page `page`: the blocks from its start up to the block the next page starts
/// in (that block's lines the page has room for are the drawer's to take, with the same rule as
/// the pager), and the lines of the first block that the previous page showed.
pub fn summary_page(blocks: &[SummaryBlock], starts: &[PageStart], page: usize) -> CardBody {
    let first = starts.get(page).copied().unwrap_or(PageStart::FIRST);
    let end = match starts.get(page + 1) {
        Some(next) => (next.block + usize::from(next.line > 0)).min(blocks.len()),
        None => blocks.len(),
    };
    CardBody::Blocks {
        blocks: blocks.get(first.block..end).unwrap_or(&[]).to_vec(),
        skip: first.line,
    }
}

impl fmt::Debug for Pager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Pager")
    }
}

/// The whole text of a transcript as the `store` thread read it (at most `K_TRANSCRIPT_VIEW_MAX`,
/// closed by `…` when the file went on). `Debug` shows the size only: events and views are
/// logged and print no transcript.
#[derive(Clone, PartialEq, Eq)]
pub struct TranscriptText(Arc<str>);

impl TranscriptText {
    pub fn new(text: &str) -> TranscriptText {
        TranscriptText(Arc::from(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for TranscriptText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TranscriptText(<{} bytes>)", self.0.len())
    }
}

/// Why a transcript was not read (`StoreEvent::Transcript`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptError {
    /// The memo has no transcript file: the view shows the memo's state word.
    Missing,
    /// The card could not be read: the view shows `Card error`.
    Card,
}

/// No glyph is narrower than a pixel, so a line holds at most this many characters more than it is
/// wide in pixels: a word is looked at no further than that, which keeps one endless word from
/// being scanned again for every line.
fn scan_limit(width: i32) -> usize {
    usize::try_from(width).unwrap_or(0).saturating_add(1)
}

/// The line starts of a text, one at a time, by the rules of `preview`: the words flow (any
/// white space counts as one space), a line takes words while they fit, a word wider than a line
/// is broken where the line is full.
struct Wrap<'a, M> {
    text: &'a str,
    at: usize,
    width: i32,
    measure: M,
}

impl<'a, M: Fn(&str) -> i32> Wrap<'a, M> {
    /// The word that starts at `start` (a character that is not white space), as far as one
    /// line can show it.
    fn word(&self, start: usize) -> &'a str {
        let rest = &self.text[start..];
        let limit = scan_limit(self.width);
        let end = rest
            .char_indices()
            .enumerate()
            .find(|(n, (_, c))| *n >= limit || c.is_whitespace())
            .map_or(rest.len(), |(_, (i, _))| i);
        &rest[..end]
    }

    /// The first character at or after `from` that is not white space.
    fn skip_space(&self, from: usize) -> usize {
        let rest = &self.text[from..];
        from + rest.len() - rest.trim_start().len()
    }

    /// The longest prefix of `word` that fits a line.
    fn fit(&self, word: &str) -> usize {
        if (self.measure)(word) <= self.width {
            return word.len();
        }
        let mut cut = 0;
        for (index, c) in word.char_indices() {
            let end = index + c.len_utf8();
            if (self.measure)(&word[..end]) > self.width {
                break;
            }
            cut = end;
        }
        cut
    }

    /// The byte offset where the next line starts; `None` when no text is left or not even one
    /// character of it fits.
    fn next_line(&mut self) -> Option<usize> {
        let start = self.skip_space(self.at);
        if start >= self.text.len() {
            return None;
        }
        let word = self.word(start);
        let head = self.fit(word);
        if head == 0 {
            return None;
        }
        if head < word.len() || self.is_capped(start, word) {
            self.at = start + head;
            return Some(start);
        }
        let mut line = String::from(word);
        let mut end = start + word.len();
        loop {
            let next_start = self.skip_space(end);
            if next_start >= self.text.len() {
                break;
            }
            let next = self.word(next_start);
            line.push(' ');
            line.push_str(next);
            if (self.measure)(&line) > self.width || self.is_capped(next_start, next) {
                break;
            }
            end = next_start + next.len();
        }
        self.at = end;
        Some(start)
    }

    /// `word` stops where the scan limit cut it, not at a space.
    fn is_capped(&self, start: usize, word: &str) -> bool {
        let end = start + word.len();
        self.text[end..]
            .chars()
            .next()
            .is_some_and(|c| !c.is_whitespace())
    }
}

/// The byte offsets where each page of `lines` lines of at most `width` begins, in order: the first
/// is the first character of the text that is not white space. An empty text, no lines, or a width
/// too small for one character gives no page. A last page may be short; a text that fills its
/// pages exactly gets no empty one after them.
pub fn pages(text: &str, lines: usize, width: i32, measure: impl Fn(&str) -> i32) -> Vec<u32> {
    let mut starts = Vec::new();
    if lines == 0 {
        return starts;
    }
    let mut wrap = Wrap {
        text,
        at: 0,
        width,
        measure,
    };
    let mut count = 0_usize;
    while let Some(start) = wrap.next_line() {
        if count % lines == 0 {
            let Ok(start) = u32::try_from(start) else {
                break;
            };
            starts.push(start);
        }
        count += 1;
    }
    starts
}

/// The part of `text` that page `page` of `starts` covers (it ends where the next page starts); empty
/// for a page that does not exist.
pub fn page_text<'a>(text: &'a str, starts: &[u32], page: usize) -> &'a str {
    let Some(&first) = starts.get(page) else {
        return "";
    };
    let end = starts
        .get(page + 1)
        .map_or(text.len(), |&next| next as usize);
    text.get(first as usize..end).unwrap_or("")
}

/// The lines of page `page`, wrapped as [`pages`] did (the same `lines`, `width` and `measure`).
pub fn page_lines(
    text: &str,
    starts: &[u32],
    page: usize,
    lines: usize,
    width: i32,
    measure: impl Fn(&str) -> i32,
) -> Vec<String> {
    preview(page_text(text, starts, page), lines, width, measure)
}

/// What the slot knows of the transcript it was asked for.
enum Held {
    /// `StoreCmd::Transcript` is out.
    Asked,
    Read {
        text: TranscriptText,
        /// The page table and the `(lines, width)` it was made for.
        table: Option<(usize, i32, Vec<u32>)>,
    },
    Failed(TranscriptError),
}

/// What a slot shows of its memo's transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading<'a> {
    /// The read is out, or nothing was asked.
    Loading,
    Text(&'a TranscriptText),
    Failed(TranscriptError),
}

/// The transcript of the memo screen on show, read once from the card and dropped when the memo
/// screen closes: the `App` keeps one, asks with [`TranscriptSlot::want`] when
/// the transcript view opens, feeds `StoreEvent::Transcript` to [`TranscriptSlot::on_read`] and
/// calls [`TranscriptSlot::release`] wherever it forgets the memo screen.
#[derive(Default)]
pub struct TranscriptSlot {
    held: Option<(RecordingId, Held)>,
}

impl TranscriptSlot {
    /// The command to read the transcript of `id`, unless it is held, failed or asked for already
    /// (one card read per opening). A slot of another memo is emptied first.
    pub fn want(&mut self, id: RecordingId) -> Option<StoreCmd> {
        if self.held.as_ref().is_some_and(|(held, _)| *held == id) {
            return None;
        }
        self.held = Some((id, Held::Asked));
        Some(StoreCmd::Transcript(id))
    }

    /// Takes the answer of the `store` thread in; `true` when the slot wanted it (the view should
    /// be drawn again). An answer for a memo that is no longer the one on show is dropped here, so
    /// its text is freed at once.
    pub fn on_read(&mut self, event: &StoreEvent) -> bool {
        let StoreEvent::Transcript(id, result) = event else {
            return false;
        };
        let Some((held, state)) = self.held.as_mut() else {
            return false;
        };
        if held != id || !matches!(state, Held::Asked) {
            return false;
        }
        *state = match result {
            Ok(text) => Held::Read {
                text: text.clone(),
                table: None,
            },
            Err(e) => Held::Failed(*e),
        };
        true
    }

    /// The read found no text: the memo has none yet, or the card failed.
    pub fn is_failed(&self) -> bool {
        matches!(self.held, Some((_, Held::Failed(_))))
    }

    /// The memo screen closed: the text and the page table are freed.
    pub fn release(&mut self) {
        self.held = None;
    }

    /// The memo the slot is about.
    pub fn id(&self) -> Option<RecordingId> {
        self.held.as_ref().map(|(id, _)| *id)
    }

    pub fn reading(&self, id: RecordingId) -> Reading<'_> {
        match &self.held {
            Some((held, Held::Read { text, .. })) if *held == id => Reading::Text(text),
            Some((held, Held::Failed(e))) if *held == id => Reading::Failed(*e),
            _ => Reading::Loading,
        }
    }

    /// The page starts of the held text for `(lines, width)`, made on the first call and again only
    /// when `lines` or `width` change; empty while there is no text.
    pub fn starts(
        &mut self,
        lines: usize,
        width: i32,
        measure: impl Fn(&str) -> i32,
    ) -> (&str, &[u32]) {
        let Some((_, Held::Read { text, table })) = self.held.as_mut() else {
            return ("", &[]);
        };
        if !table
            .as_ref()
            .is_some_and(|(l, w, _)| *l == lines && *w == width)
        {
            *table = Some((lines, width, pages(text.as_str(), lines, width, measure)));
        }
        let starts = table.as_ref().map_or(&[][..], |(_, _, starts)| starts);
        (text.as_str(), starts)
    }
}

impl TranscriptSlot {
    /// The text and the page starts made by the last [`TranscriptSlot::starts`], with the
    /// `(lines, width)` they were made for; empty before the first call or without a text.
    pub fn table(&self) -> (&str, &[u32], Option<(usize, i32)>) {
        match &self.held {
            Some((_, Held::Read { text, table })) => match table {
                Some((lines, width, starts)) => {
                    (text.as_str(), starts.as_slice(), Some((*lines, *width)))
                }
                None => (text.as_str(), &[], None),
            },
            _ => ("", &[], None),
        }
    }
}

impl fmt::Debug for TranscriptSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.held {
            None => write!(f, "TranscriptSlot(empty)"),
            Some((id, Held::Asked)) => write!(f, "TranscriptSlot({}: asked)", id.number()),
            Some((id, Held::Read { text, .. })) => {
                write!(f, "TranscriptSlot({}: {} bytes)", id.number(), text.len())
            }
            Some((id, Held::Failed(e))) => write!(f, "TranscriptSlot({}: {e:?})", id.number()),
        }
    }
}

#[cfg(test)]
mod tests;

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A request's body: the envelope
//! written once, then the gap, the command results and the events one after the other into one
//! buffer, so no event is held beside the body (`K_OUT_BODY_MAX`).
//!
//! A line of the outbox holds the event without its id (the id is `<epoch>-<n>`, given here) and
//! a transcript only as a reference, `data.text = {"$text":<memo>[,"len":<bytes>]}`
//! ([`put_text_ref`]). The store reads the memo's `.TXT` ([`Text::of_file`]) and gives it to
//! [`BodyWriter::event`], which puts the words in `data.text`, cut at `P_OUT_TEXT_MAX` and, when
//! the body would pass `K_OUT_BODY_MAX`, further, and marks `text_cut`. Without the file the
//! event goes without `text`.
//!
//! The pure body writer: `BodyWriter`, `Prepared`, `Text`; `{"$text":memo}` references are cut at
//! `P_OUT_TEXT_MAX` and `K_OUT_BODY_MAX`.

use serde_json::Value;

use crate::outlet::line::{Entry, Kind};
use crate::outlet::wire::{Envelope, Gap, PullAsk, RequestKind};
use crate::params::{K_OUT_BODY_MAX, P_OUT_TEXT_MAX};
use crate::recording::RecordingId;
use crate::time::UnixSecs;

/// A line that cannot be put in a body: not an event, not an object, or a bad reference. The
/// event is the user's, so nothing of it is carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed;

/// The key of a transcript reference.
pub const TEXT_REF: &str = "$text";

/// Puts the reference to `memo`'s transcript (`len` bytes) where the words will go: the
/// `data.text` of a memo event. `false` when the event has no `data` object.
pub fn put_text_ref(event: &mut Value, memo: u32, len: u32) -> bool {
    match event.get_mut("data").and_then(Value::as_object_mut) {
        Some(data) => {
            data.insert(
                "text".to_owned(),
                serde_json::json!({ TEXT_REF: memo, "len": len }),
            );
            true
        }
        None => false,
    }
}

/// The transcript as a body holds it: whole characters, at most `P_OUT_TEXT_MAX` bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    pub words: String,
    /// The file went on past `words`.
    pub cut: bool,
}

/// How many bytes of the `.TXT` [`Text::of_file`] needs: one more than it keeps, to know it was cut.
pub fn read_limit() -> u64 {
    P_OUT_TEXT_MAX.get() + 1
}

impl Text {
    /// The words from the first [`read_limit`] bytes of the file (all of it when shorter): cut at
    /// `P_OUT_TEXT_MAX` on a character boundary. A byte that is not UTF-8 reads as U+FFFD.
    pub fn of_file(bytes: &[u8]) -> Text {
        let max = usize::try_from(P_OUT_TEXT_MAX.get()).unwrap_or(usize::MAX);
        if bytes.len() <= max {
            return Text {
                words: String::from_utf8_lossy(bytes).into_owned(),
                cut: false,
            };
        }
        let mut end = max;
        while end > 0 && bytes[end] & 0xC0 == 0x80 {
            end -= 1;
        }
        Text {
            words: String::from_utf8_lossy(&bytes[..end]).into_owned(),
            cut: true,
        }
    }

    /// The bytes the words take in a body, escaped (a quote, a backslash, a control).
    pub fn escaped(&self) -> usize {
        escaped_len(&self.words)
    }
}

/// What a line that holds a reference should say about its size, for the batch (`Entry.size`):
/// the escaped bytes of the words [`Text::of_file`] gives, saturated.
pub fn fill_size(file: &[u8]) -> u32 {
    u32::try_from(Text::of_file(file).escaped()).unwrap_or(u32::MAX)
}

fn char_escaped(c: char) -> usize {
    match c {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        c if c < ' ' => 6,
        c => c.len_utf8(),
    }
}

/// The bytes of `s` between the quotes of a JSON string.
pub fn escaped_len(s: &str) -> usize {
    s.chars().map(char_escaped).sum()
}

/// The length in bytes of the longest start of `s` whose escaped form is at most `budget`.
fn fit(s: &str, budget: usize) -> usize {
    let mut used = 0;
    for (at, c) in s.char_indices() {
        used += char_escaped(c);
        if used > budget {
            return at;
        }
    }
    s.len()
}

/// An event line ready for a body: its JSON, and the memo whose words it wants.
#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    event: Value,
    text: Option<u32>,
}

impl Prepared {
    pub fn of(entry: &Entry) -> Result<Prepared, Malformed> {
        entry.kind.event().ok_or(Malformed)?;
        let event: Value = serde_json::from_str(&entry.json).map_err(|_| Malformed)?;
        if !event.is_object() {
            return Err(Malformed);
        }
        let text = match event.pointer("/data/text") {
            Some(Value::Object(reference)) => {
                let memo = reference
                    .get(TEXT_REF)
                    .and_then(Value::as_u64)
                    .and_then(|memo| u32::try_from(memo).ok())
                    .and_then(RecordingId::new)
                    .ok_or(Malformed)?;
                Some(memo.number())
            }
            _ => None,
        };
        Ok(Prepared { event, text })
    }

    /// The memo whose transcript the event wants in its `data.text`.
    pub fn wants_text(&self) -> Option<u32> {
        self.text
    }
}

/// Room kept for what the writer does not count: the comma, `"text":"…"`, `,"text_cut":true`
/// and the closing `]}`.
const OVERHEAD: usize = 64;

/// One request body being written.
#[derive(Debug)]
pub struct BodyWriter {
    buf: Vec<u8>,
    entries: usize,
}

impl BodyWriter {
    /// The envelope up to the start of `events`.
    pub fn new(
        kind: RequestKind,
        device: &str,
        sent: UnixSecs,
        pull: Option<PullAsk>,
    ) -> BodyWriter {
        let mut buf = serde_json::to_vec(&Envelope::new(kind, device, sent, pull, Vec::new()))
            .unwrap_or_default();
        // The envelope ends `"events":[]}`: reopen the array.
        buf.truncate(buf.len().saturating_sub(2));
        BodyWriter { buf, entries: 0 }
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries == 0
    }

    pub fn entries(&self) -> usize {
        self.entries
    }

    fn open(&mut self) {
        if self.entries > 0 {
            self.buf.push(b',');
        }
        self.entries += 1;
    }

    /// The gap record (it heads the events).
    pub fn gap(&mut self, gap: &Gap) {
        self.open();
        // A struct of numbers and strings: writing it cannot fail.
        let _ = serde_json::to_writer(&mut self.buf, gap);
    }

    /// The command results of a line (`command.result`), as the line holds them.
    pub fn results(&mut self, entry: &Entry) -> Result<(), Malformed> {
        if entry.kind != Kind::CommandResult || !entry.json.starts_with('{') {
            return Err(Malformed);
        }
        self.open();
        self.buf.extend_from_slice(entry.json.as_bytes());
        Ok(())
    }

    /// An event with its `id`; `text` is the memo's transcript where the line wants it
    /// ([`Prepared::wants_text`]), `None` when the file is missing.
    pub fn event(&mut self, id: &str, prepared: Prepared, text: Option<Text>) {
        let Prepared {
            mut event,
            text: want,
        } = prepared;
        if let Some(root) = event.as_object_mut() {
            root.insert("id".to_owned(), Value::String(id.to_owned()));
        }
        if want.is_some() {
            self.fill(&mut event, text);
        }
        self.open();
        let _ = serde_json::to_writer(&mut self.buf, &event);
    }

    /// Replaces the reference in `data.text` by the words, as many as the body has room for.
    fn fill(&self, event: &mut Value, text: Option<Text>) {
        let Some(data) = event.get_mut("data").and_then(Value::as_object_mut) else {
            return;
        };
        data.remove("text");
        let Some(Text { mut words, cut }) = text else {
            return;
        };
        let rest = serde_json::to_string(&event).map_or(0, |s| s.len());
        let max = usize::try_from(K_OUT_BODY_MAX.get()).unwrap_or(usize::MAX);
        let budget = max.saturating_sub(self.buf.len() + rest + OVERHEAD);
        let keep = fit(&words, budget);
        let cut = cut || keep < words.len();
        words.truncate(keep);
        if let Some(data) = event.get_mut("data").and_then(Value::as_object_mut) {
            data.insert("text".to_owned(), Value::String(words));
            if cut {
                data.insert("text_cut".to_owned(), Value::Bool(true));
            }
        }
    }

    pub fn finish(mut self) -> Vec<u8> {
        self.buf.extend_from_slice(b"]}");
        self.buf
    }
}

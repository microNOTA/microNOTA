// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The outbox's lines: `NOTA/OUT/OUTBOX.JSL`.
//!
//! One line is `<json> <crc32>\n`, the journal's seal ([`crate::agenda::journal::seal`]). The
//! store numbers the lines (`n`, from [`super::state::OutletState::take_n`]) and keeps the event
//! as the JSON text the derivation made, so the file never needs the event's Rust type; a
//! transcript in it is a reference the body builder fills. The event's id is not
//! stored: it is `<epoch>-<n>` when the body is built, so a zero epoch drawn late
//! changes nothing already written.
//!
//! ```text
//! {"n":123,"src":{"j":456},"kind":"task.changed","at":1793541731,"event":{…}}
//! {"n":124,"src":{"m":[7,"r"]},"kind":"memo.recorded","at":…,"memo":7,"event":{…}}
//! {"n":125,"kind":"audio","at":…,"memo":7,"size":812344,"event":124}
//! ```
//!
//! `at` (UTC seconds) and `memo` are additions to the fields above: the first is the span of a
//! gap, the second is how a deleted memo's lines are found. Both are
//! read from the head of the line, so the index never parses an event.
//!
//! An outbox line is an `Entry` with `Kind` and `Src`; `encode`, `decode` and `decode_head`; sealed like the
//! journal's.

use serde::de::IgnoredAny;
use serde::Deserialize;

use super::wire::EventKind;
use crate::agenda::journal::{seal, unseal};
use crate::recording::RecordingId;
use crate::time::UnixSecs;

/// The longest line the outbox holds; a line may not make the file unreadable in pieces.
pub const LINE_MAX: usize = 256 * 1024;

/// What a line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Kind {
    MemoRecorded = 1,
    MemoTranscribed = 2,
    MemoOrganised = 3,
    MemoDeleted = 4,
    TaskChanged = 5,
    EventChanged = 6,
    QuestionSettled = 7,
    /// The report of a command batch: a priority record (`K_OUT_PRIORITY`).
    CommandResult = 8,
    /// An audio entry: a recording waits to be sent as its own request.
    Audio = 9,
}

impl Kind {
    pub const ALL: [Kind; 9] = [
        Kind::MemoRecorded,
        Kind::MemoTranscribed,
        Kind::MemoOrganised,
        Kind::MemoDeleted,
        Kind::TaskChanged,
        Kind::EventChanged,
        Kind::QuestionSettled,
        Kind::CommandResult,
        Kind::Audio,
    ];

    pub const fn code(self) -> u8 {
        self as u8
    }

    pub fn from_code(code: u8) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.code() == code)
    }

    /// The word on disk; an event's is its kind's (`memo.recorded`).
    pub const fn name(self) -> &'static str {
        match self {
            Kind::MemoRecorded => "memo.recorded",
            Kind::MemoTranscribed => "memo.transcribed",
            Kind::MemoOrganised => "memo.organised",
            Kind::MemoDeleted => "memo.deleted",
            Kind::TaskChanged => "task.changed",
            Kind::EventChanged => "event.changed",
            Kind::QuestionSettled => "question.settled",
            Kind::CommandResult => "command.result",
            Kind::Audio => "audio",
        }
    }

    pub fn from_name(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == name)
    }

    pub const fn of_event(kind: EventKind) -> Kind {
        match kind {
            EventKind::MemoRecorded => Kind::MemoRecorded,
            EventKind::MemoTranscribed => Kind::MemoTranscribed,
            EventKind::MemoOrganised => Kind::MemoOrganised,
            EventKind::MemoDeleted => Kind::MemoDeleted,
            EventKind::TaskChanged => Kind::TaskChanged,
            EventKind::EventChanged => Kind::EventChanged,
            EventKind::QuestionSettled => Kind::QuestionSettled,
        }
    }

    /// The event kind of a line that is an event.
    pub const fn event(self) -> Option<EventKind> {
        Some(match self {
            Kind::MemoRecorded => EventKind::MemoRecorded,
            Kind::MemoTranscribed => EventKind::MemoTranscribed,
            Kind::MemoOrganised => EventKind::MemoOrganised,
            Kind::MemoDeleted => EventKind::MemoDeleted,
            Kind::TaskChanged => EventKind::TaskChanged,
            Kind::EventChanged => EventKind::EventChanged,
            Kind::QuestionSettled => EventKind::QuestionSettled,
            Kind::CommandResult | Kind::Audio => return None,
        })
    }

    /// Sent at the head of a delivery, before the lines in `n` order (`K_OUT_PRIORITY`).
    pub const fn is_priority(self) -> bool {
        matches!(self, Kind::CommandResult)
    }

    /// The line is about one memo and carries its number (`memo.*` and audio; a task's event
    /// does not, a deleted memo's task events stay).
    pub const fn is_memo(self) -> bool {
        matches!(
            self,
            Kind::MemoRecorded
                | Kind::MemoTranscribed
                | Kind::MemoOrganised
                | Kind::MemoDeleted
                | Kind::Audio
        )
    }
}

/// The memo fact a line stands for, when it does not come from the journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fact {
    Recorded,
    Transcribed,
    Deleted,
}

impl Fact {
    const fn letter(self) -> char {
        match self {
            Fact::Recorded => 'r',
            Fact::Transcribed => 't',
            Fact::Deleted => 'd',
        }
    }

    fn from_letter(c: char) -> Option<Fact> {
        [Fact::Recorded, Fact::Transcribed, Fact::Deleted]
            .into_iter()
            .find(|f| f.letter() == c)
    }
}

/// Where a line came from: what the load derives again, and what it must not derive twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Src {
    /// The record of the command results, which the journal does not hold.
    None,
    /// The journal record with this `seq`.
    Journal(u64),
    /// A memo fact: the recording, its transcript or its deletion.
    Memo(u32, Fact),
}

/// One line as the App hands it over and the file holds it, without its number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub src: Src,
    pub kind: Kind,
    /// When it happened (UTC): the span of a gap.
    pub at: UnixSecs,
    /// Set exactly for [`Kind::is_memo`] kinds.
    pub memo: Option<u32>,
    /// The recording's bytes, of an audio entry; else 0.
    pub size: u32,
    /// The event (an object), the results (an object) or, of an audio entry, the number of the
    /// memo's `memo.recorded` line as an integer, or `null` where there is none (the id itself needs the epoch, which a recording kept before the radio ran does not have
    /// yet, so it is made from the number when the request is built): JSON text, never read by
    /// the line's own code.
    pub json: String,
}

/// A line that cannot be written: its JSON is not JSON, its memo is not the kind's, or it is too
/// long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused;

/// A line of the file that does not check: it ends the outbox there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Damaged;

impl Entry {
    pub fn event(
        kind: EventKind,
        src: Src,
        at: UnixSecs,
        memo: Option<u32>,
        json: String,
    ) -> Entry {
        Entry {
            src,
            kind: Kind::of_event(kind),
            at,
            memo,
            size: 0,
            json,
        }
    }

    pub fn results(at: UnixSecs, json: String) -> Entry {
        Entry {
            src: Src::None,
            kind: Kind::CommandResult,
            at,
            memo: None,
            size: 0,
            json,
        }
    }

    /// `recorded` is the number of the memo's `memo.recorded` line when it is known; the outbox
    /// fills it in for an entry appended right behind that line (`Outbox::append`).
    pub fn audio(memo: u32, recorded: Option<u32>, size: u32, at: UnixSecs) -> Entry {
        let json = recorded.map_or_else(|| "null".to_owned(), |n| n.to_string());
        Entry {
            src: Src::Memo(memo, Fact::Recorded),
            kind: Kind::Audio,
            at,
            memo: Some(memo),
            size,
            json,
        }
    }

    fn check(&self) -> Result<(), Refused> {
        let memo_ok = match (self.kind.is_memo(), self.memo) {
            (true, Some(m)) => RecordingId::new(m).is_some(),
            (false, None) => true,
            _ => false,
        };
        let src_ok = match self.src {
            Src::Memo(m, _) => self.memo == Some(m),
            _ => true,
        };
        let json_ok = serde_json::from_str::<IgnoredAny>(&self.json).is_ok();
        (memo_ok && src_ok && json_ok).then_some(()).ok_or(Refused)
    }
}

/// The line numbered `n`, sealed, with its newline.
pub fn encode(n: u32, entry: &Entry) -> Result<String, Refused> {
    entry.check()?;
    let mut body = format!("{{\"n\":{n}");
    match entry.src {
        Src::None => {}
        Src::Journal(j) => body.push_str(&format!(",\"src\":{{\"j\":{j}}}")),
        Src::Memo(m, fact) => {
            body.push_str(&format!(",\"src\":{{\"m\":[{m},\"{}\"]}}", fact.letter()))
        }
    }
    body.push_str(&format!(
        ",\"kind\":\"{}\",\"at\":{}",
        entry.kind.name(),
        entry.at.get()
    ));
    if let Some(memo) = entry.memo {
        body.push_str(&format!(",\"memo\":{memo}"));
    }
    if entry.size != 0 {
        body.push_str(&format!(",\"size\":{}", entry.size));
    }
    body.push_str(",\"event\":");
    body.push_str(&entry.json);
    body.push('}');
    let line = seal(&body);
    (line.len() <= LINE_MAX).then_some(line).ok_or(Refused)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SrcWire {
    Journal { j: u64 },
    Memo { m: (u32, char) },
}

#[derive(Deserialize)]
struct Wire<E> {
    n: u32,
    #[serde(default)]
    src: Option<SrcWire>,
    kind: String,
    at: i64,
    #[serde(default)]
    memo: Option<u32>,
    #[serde(default)]
    size: u32,
    event: E,
}

/// What the index keeps of a line: everything but the event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Head {
    pub n: u32,
    pub src: Src,
    pub kind: Kind,
    pub at: UnixSecs,
    pub memo: Option<u32>,
    pub size: u32,
}

fn head_of<E>(wire: &Wire<E>) -> Result<Head, Damaged> {
    let kind = Kind::from_name(&wire.kind).ok_or(Damaged)?;
    let src = match &wire.src {
        None => Src::None,
        Some(SrcWire::Journal { j }) => Src::Journal(*j),
        Some(SrcWire::Memo { m: (id, c) }) => Src::Memo(*id, Fact::from_letter(*c).ok_or(Damaged)?),
    };
    let memo_ok = match (kind.is_memo(), wire.memo) {
        (true, Some(m)) => RecordingId::new(m).is_some(),
        (false, None) => true,
        _ => false,
    };
    (wire.n >= 1 && memo_ok)
        .then_some(Head {
            n: wire.n,
            src,
            kind,
            at: UnixSecs::new(wire.at),
            memo: wire.memo,
            size: wire.size,
        })
        .ok_or(Damaged)
}

/// The head of a line, after its checksum; the event is checked to be JSON but not read.
pub fn decode_head(line: &str) -> Result<Head, Damaged> {
    let body = unseal(line).map_err(|_| Damaged)?;
    let wire: Wire<IgnoredAny> = serde_json::from_str(body).map_err(|_| Damaged)?;
    head_of(&wire)
}

/// A whole line: its number and entry. The event comes back as compact JSON text (the key order
/// of an object may differ from the one written).
pub fn decode(line: &str) -> Result<(u32, Entry), Damaged> {
    let body = unseal(line).map_err(|_| Damaged)?;
    let wire: Wire<serde_json::Value> = serde_json::from_str(body).map_err(|_| Damaged)?;
    let head = head_of(&wire)?;
    let entry = Entry {
        src: head.src,
        kind: head.kind,
        at: head.at,
        memo: head.memo,
        size: head.size,
        json: wire.event.to_string(),
    };
    Ok((head.n, entry))
}

#[cfg(test)]
mod tests;

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The organise state line of a memo not yet organised: one ASCII
//! line in `NOTA/ORG/R0000123.OGS` in the pattern of the transcript's `.TXS`, `1|<Q|F|S>|<utc>|<model>|<reason>`.
//!
//! Only *queued*, *failed* and *set aside* are stored: *working* is never written, so a restart turns
//! it into *queued*, and a memo that commits has no file (the agenda says *organised*).
//! `S` carries the last failure's class as its reason, and a *queued* line may end in `|f<n>`, the
//! sessions in a row that failed; an older firmware reads both as damaged, which is *queued*.

use std::borrow::Cow;
use std::num::NonZeroU8;

use nota_core::organise::answer::OrgReason;
use nota_core::{RecordingId, UnixSecs};

const VERSION: &str = "1";

/// Longest model id kept, as in the transcript's state line.
const MODEL_MAX: usize = 64;

/// What the line says (`Q`, `F`, `S`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OgsState {
    Queued,
    /// `Q` with `|f<n>`: queued after `n` failed sessions in a row.
    Retry(NonZeroU8),
    Failed(OrgReason),
    SetAside(OrgReason),
}

impl OgsState {
    /// *Queued* with the number of failed sessions in a row: plain for none.
    pub fn queued(fails: u8) -> OgsState {
        NonZeroU8::new(fails).map_or(OgsState::Queued, OgsState::Retry)
    }
}

/// One `.OGS` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OgsLine {
    state: OgsState,
    at: Option<UnixSecs>,
    model: String,
}

impl OgsLine {
    /// `at` is when the state changed (`None`, or not after 1970: the clock was not set, written as
    /// 0). `model` is cut to printable ASCII without `|`, at most 64 characters.
    pub fn new(state: OgsState, at: Option<UnixSecs>, model: &str) -> OgsLine {
        let at = at.filter(|t| t.get() > 0);
        let model = model
            .chars()
            .filter(|c| c.is_ascii_graphic() && *c != '|')
            .take(MODEL_MAX)
            .collect();
        OgsLine { state, at, model }
    }

    pub fn state(&self) -> OgsState {
        self.state
    }

    pub fn at(&self) -> Option<UnixSecs> {
        self.at
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    /// The line without a line end.
    pub fn print(&self) -> String {
        let (letter, reason) = match self.state {
            OgsState::Queued | OgsState::Retry(_) => ('Q', Cow::Borrowed("")),
            OgsState::Failed(reason) => ('F', reason.as_str()),
            OgsState::SetAside(reason) => ('S', reason.as_str()),
        };
        let utc = self.at.map_or(0, UnixSecs::get);
        let fails = match self.state {
            OgsState::Retry(fails) => format!("|f{fails}"),
            _ => String::new(),
        };
        format!("{VERSION}|{letter}|{utc}|{}|{reason}{fails}", self.model)
    }

    /// Reads a line written by [`OgsLine::print`] (one optional line end). Anything else, such as a
    /// later version, is [`Damaged`].
    pub fn parse(text: &str) -> Result<OgsLine, Damaged> {
        let line = text
            .strip_suffix("\r\n")
            .or_else(|| text.strip_suffix('\n'))
            .unwrap_or(text);
        let fields: Vec<&str> = line.split('|').collect();
        let (version, letter, utc, model, reason, fails) = match fields[..] {
            [version, letter, utc, model, reason] => (version, letter, utc, model, reason, None),
            [version, letter, utc, model, reason, fails] => {
                (version, letter, utc, model, reason, Some(fails))
            }
            _ => return Err(Damaged),
        };
        if version != VERSION {
            return Err(Damaged);
        }
        let state = match (letter, reason, fails) {
            ("Q", "", None) => OgsState::Queued,
            ("Q", "", Some(fails)) => OgsState::Retry(parse_fails(fails)?),
            ("F", reason, None) => OgsState::Failed(OrgReason::parse(reason).ok_or(Damaged)?),
            ("S", reason, None) => {
                OgsState::SetAside(OrgReason::parse_aside(reason).ok_or(Damaged)?)
            }
            _ => return Err(Damaged),
        };
        if utc.is_empty() || !utc.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Damaged);
        }
        let secs: i64 = utc.parse().map_err(|_| Damaged)?;
        let parsed = OgsLine::new(state, (secs != 0).then(|| UnixSecs::new(secs)), model);
        // Only the canonical form is accepted, so a line that had to be cut is damaged.
        if parsed.print() == line {
            Ok(parsed)
        } else {
            Err(Damaged)
        }
    }
}

/// `f<n>`, `n` from 1 to 255.
fn parse_fails(text: &str) -> Result<NonZeroU8, Damaged> {
    let digits = text.strip_prefix('f').ok_or(Damaged)?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Damaged);
    }
    digits.parse().map_err(|_| Damaged)
}

/// A state line that cannot be read: the memo reads as *queued* if its recording exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Damaged;

/// What the card holds for one memo's state line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OgsFile {
    Present(OgsLine),
    Damaged,
}

impl OgsFile {
    /// The file's content as read; a file that is not UTF-8 is damaged.
    pub fn read(bytes: &[u8]) -> OgsFile {
        std::str::from_utf8(bytes)
            .ok()
            .and_then(|text| OgsLine::parse(text).ok())
            .map_or(OgsFile::Damaged, OgsFile::Present)
    }
}

/// A memo's state file as the scan found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OgsEntry {
    pub id: RecordingId,
    pub file: OgsFile,
}

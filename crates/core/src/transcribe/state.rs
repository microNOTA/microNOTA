// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo state and the `.TXS` state line.
//!
//! [`MemoState`] is what the device knows about one memo. [`Stored`] is the part of it that goes to
//! `NOTA/TX/R0000123.TXS`: *working* is never stored, so a restart turns it into *queued*.
//! [`derive`] gives the state from what the card holds, a transcript first.
//!
//! The state is `MemoState`, `Reason`, the line `Stored` and `derive`; the file is the `.TXS` line.
//!
//! a line may also say *set aside* (`S`, the last failure's [`Class`] as its reason)
//! and, on a *queued* line, how many sessions in a row failed (`|f<n>`, only when non-zero).
//! Both are additions an older firmware reads as damaged, which is *queued*: a downgrade tries again.

use std::borrow::Cow;
use std::fmt;
use std::num::NonZeroU8;

use crate::params::K_TX_REASON_MAX;
use crate::time::UnixSecs;
use crate::usage::Audio;

use super::answer::Class;

/// Version field of the state line.
const VERSION: &str = "1";
/// Version of a done memo's line with its audio seconds; the other states keep
/// [`VERSION`].
const VERSION_AUDIO: &str = "2";
/// Longest model id kept in a state line.
const MODEL_MAX: usize = 64;

/// Why a memo failed: a fixed set plus the service's short code; or, for a memo
/// set aside, the class of its last transient failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reason {
    RejectedAudio,
    TooLarge,
    FileMissing,
    BadAnswer,
    Service(ServiceCode),
    Transient(Class),
}

impl Reason {
    /// The service's `error.code` as a reason; [`Reason::BadAnswer`] when nothing usable is left.
    pub fn service(raw: &str) -> Reason {
        ServiceCode::sanitize(raw).map_or(Reason::BadAnswer, Reason::Service)
    }

    /// The words shown after `Failed: ` and written to the state line (at most `K_TX_REASON_MAX`).
    pub fn as_str(&self) -> Cow<'_, str> {
        Cow::Borrowed(match self {
            Reason::RejectedAudio => "Rejected audio",
            Reason::TooLarge => "Too large",
            Reason::FileMissing => "File missing",
            Reason::BadAnswer => "Bad answer",
            Reason::Service(code) => code.as_str(),
            Reason::Transient(class) => return Cow::Owned(class.to_string()),
        })
    }

    fn parse(text: &str) -> Option<Reason> {
        [
            Reason::RejectedAudio,
            Reason::TooLarge,
            Reason::FileMissing,
            Reason::BadAnswer,
        ]
        .into_iter()
        .find(|reason| reason.as_str() == text)
        .or_else(|| ServiceCode::parse(text).map(Reason::Service))
    }

    /// The reason of an `S` line: a transient [`Class`], else any reason.
    pub(crate) fn parse_aside(text: &str) -> Option<Reason> {
        Class::parse(text)
            .map(Reason::Transient)
            .or_else(|| Reason::parse(text))
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_str())
    }
}

/// A short code of the service (`invalid_value`): lower-case ASCII letters, digits, `_`, `-`, `.`,
/// 1 to `K_TX_REASON_MAX` characters. Fixed size so [`MemoState`] stays `Copy`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ServiceCode {
    len: u8,
    bytes: [u8; K_TX_REASON_MAX],
}

impl ServiceCode {
    const fn allowed(b: u8) -> bool {
        b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.')
    }

    /// Exactly as given; `None` if empty, too long or holding a character that is not allowed.
    pub fn parse(text: &str) -> Option<ServiceCode> {
        let src = text.as_bytes();
        if src.is_empty() || src.len() > K_TX_REASON_MAX || !src.iter().copied().all(Self::allowed)
        {
            return None;
        }
        Some(Self::from_allowed(src.iter().copied()))
    }

    /// Lower-cases, drops what is not allowed and cuts at `K_TX_REASON_MAX`; `None` if nothing is left.
    pub fn sanitize(raw: &str) -> Option<ServiceCode> {
        let kept = raw
            .bytes()
            .map(|b| b.to_ascii_lowercase())
            .filter(|&b| Self::allowed(b))
            .take(K_TX_REASON_MAX);
        let code = Self::from_allowed(kept);
        (code.len > 0).then_some(code)
    }

    fn from_allowed(bytes: impl Iterator<Item = u8>) -> ServiceCode {
        let mut code = ServiceCode {
            len: 0,
            bytes: [0; K_TX_REASON_MAX],
        };
        for (slot, b) in code.bytes.iter_mut().zip(bytes) {
            *slot = b;
            code.len += 1;
        }
        code
    }

    pub fn as_str(&self) -> &str {
        // Only ASCII is ever stored, so the slice is valid UTF-8.
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }
}

impl fmt::Debug for ServiceCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ServiceCode({:?})", self.as_str())
    }
}

/// The memo state of a memo; *working* exists only in RAM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemoState {
    NotQueued,
    Queued,
    Working,
    Done,
    NoSpeech,
    Failed(Reason),
    /// Failed in `P_SET_ASIDE` sessions in a row; not tried again by itself until put back by hand.
    SetAside(Reason),
}

impl MemoState {
    /// The arrows between the states (a delete is not a state change). *Done* is never left. A *queued*
    /// memo whose session ended while it waited for its retry is set aside without being *working*.
    pub fn can_become(self, to: MemoState) -> bool {
        use MemoState::{Done, Failed, NoSpeech, NotQueued, Queued, SetAside, Working};
        matches!(
            (self, to),
            (NotQueued | NoSpeech | Failed(_) | SetAside(_), Queued)
                | (Queued, Working | SetAside(_))
                | (Working, Queued | Done | NoSpeech | Failed(_) | SetAside(_))
        )
    }
}

/// What the state line says (`Q`, `N`, `F`, `D`, `S`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StoredState {
    Queued,
    /// *Queued* after this many sessions in a row failed (`Q` with `|f<n>`).
    Retry(NonZeroU8),
    NoSpeech,
    Failed(Reason),
    Done,
    SetAside(Reason),
}

impl StoredState {
    /// *Queued* with the number of failed sessions in a row: plain for none.
    pub fn queued(fails: u8) -> StoredState {
        NonZeroU8::new(fails).map_or(StoredState::Queued, StoredState::Retry)
    }
}

/// One `.TXS` line: `1|<state>|<utc>|<model>|<reason>`, or for a done memo whose audio
/// seconds are known `2|D|<utc>|<model>||<audio_s>[e]`, `e` marking an estimate.
/// Both versions are read; a line without audio is written as version 1. `S` has a [`Class`]
/// as its reason, and `1|Q|<utc>|<model>||f<n>` for a memo queued after `n` failed sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    state: StoredState,
    at: Option<UnixSecs>,
    model: String,
    audio: Option<Audio>,
}

impl Stored {
    /// `at` is when the state changed (`None`, or not after 1970: the clock was not set, written
    /// as 0). `model` is cut to printable ASCII without `|`, at most 64 characters.
    pub fn new(state: StoredState, at: Option<UnixSecs>, model: &str) -> Stored {
        let at = at.filter(|t| t.get() > 0);
        let model = model
            .chars()
            .filter(|c| c.is_ascii_graphic() && *c != '|')
            .take(MODEL_MAX)
            .collect();
        Stored {
            state,
            at,
            model,
            audio: None,
        }
    }

    /// This line of a done memo with the seconds of audio transcribed; ignored for any other state.
    pub fn with_audio(mut self, audio: Option<Audio>) -> Stored {
        if self.state == StoredState::Done {
            self.audio = audio;
        }
        self
    }

    /// The audio the service transcribed, when the line says (version 2, a done memo).
    pub fn audio(&self) -> Option<Audio> {
        self.audio
    }

    /// The stored form of a memo state; `None` for *not queued* (no file) and *working* (never stored).
    pub fn of(state: MemoState, at: Option<UnixSecs>, model: &str) -> Option<Stored> {
        let state = match state {
            MemoState::Queued => StoredState::Queued,
            MemoState::NoSpeech => StoredState::NoSpeech,
            MemoState::Failed(reason) => StoredState::Failed(reason),
            MemoState::Done => StoredState::Done,
            MemoState::SetAside(reason) => StoredState::SetAside(reason),
            MemoState::NotQueued | MemoState::Working => return None,
        };
        Some(Stored::new(state, at, model))
    }

    /// This line of a *queued* memo with `fails` failed sessions in a row (none: the plain line);
    /// ignored for any other state.
    pub fn with_fails(mut self, fails: u8) -> Stored {
        if matches!(self.state, StoredState::Queued | StoredState::Retry(_)) {
            self.state = StoredState::queued(fails);
        }
        self
    }

    /// The failed sessions in a row a *queued* line counts; 0 for any other line.
    pub fn fails(&self) -> u8 {
        match self.state {
            StoredState::Retry(fails) => fails.get(),
            _ => 0,
        }
    }

    pub fn state(&self) -> StoredState {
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
            StoredState::Queued | StoredState::Retry(_) => ('Q', Cow::Borrowed("")),
            StoredState::NoSpeech => ('N', Cow::Borrowed("")),
            StoredState::Failed(ref reason) => ('F', reason.as_str()),
            StoredState::Done => ('D', Cow::Borrowed("")),
            StoredState::SetAside(ref reason) => ('S', reason.as_str()),
        };
        let utc = self.at.map_or(0, UnixSecs::get);
        if let StoredState::Retry(fails) = self.state {
            return format!("{VERSION}|{letter}|{utc}|{}||f{fails}", self.model);
        }
        match self.audio {
            Some(audio) => format!(
                "{VERSION_AUDIO}|{letter}|{utc}|{}|{reason}|{}{}",
                self.model,
                audio.secs,
                if audio.estimated { "e" } else { "" }
            ),
            None => format!("{VERSION}|{letter}|{utc}|{}|{reason}", self.model),
        }
    }

    /// Reads a line written by [`Stored::print`] (one optional line end). Anything else, such as a
    /// later version, is [`Damaged`].
    pub fn parse(text: &str) -> Result<Stored, Damaged> {
        let line = text
            .strip_suffix("\r\n")
            .or_else(|| text.strip_suffix('\n'))
            .unwrap_or(text);
        let fields: Vec<&str> = line.split('|').collect();
        let (letter, utc, model, reason, audio, fails) = match fields[..] {
            [VERSION, letter, utc, model, reason] => (letter, utc, model, reason, None, None),
            [VERSION, letter, utc, model, reason, fails] => {
                (letter, utc, model, reason, None, Some(fails))
            }
            [VERSION_AUDIO, letter, utc, model, reason, audio] => {
                (letter, utc, model, reason, Some(audio), None)
            }
            _ => return Err(Damaged),
        };
        let audio = audio.map(parse_audio).transpose()?;
        let state = match (letter, reason, fails) {
            ("Q", "", None) => StoredState::Queued,
            ("Q", "", Some(fails)) => StoredState::Retry(parse_fails(fails)?),
            ("N", "", None) => StoredState::NoSpeech,
            ("D", "", None) => StoredState::Done,
            ("F", reason, None) => StoredState::Failed(Reason::parse(reason).ok_or(Damaged)?),
            ("S", reason, None) => {
                StoredState::SetAside(Reason::parse_aside(reason).ok_or(Damaged)?)
            }
            _ => return Err(Damaged),
        };
        let secs = parse_utc(utc).ok_or(Damaged)?;
        let stored =
            Stored::new(state, (secs != 0).then(|| UnixSecs::new(secs)), model).with_audio(audio);
        // Only the canonical form is accepted, so a line that had to be cut is damaged.
        if stored.print() == line {
            Ok(stored)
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

/// `<seconds>` or `<seconds>e`.
fn parse_audio(text: &str) -> Result<Audio, Damaged> {
    let (digits, estimated) = text.strip_suffix('e').map_or((text, false), |d| (d, true));
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Damaged);
    }
    let secs = digits.parse().map_err(|_| Damaged)?;
    Ok(Audio { secs, estimated })
}

fn parse_utc(text: &str) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// A state line that cannot be read. The memo reads as *queued* if its recording exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Damaged;

/// What the card holds for one memo's state line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateFile {
    Absent,
    Present(Stored),
    Damaged,
}

impl StateFile {
    /// The file's content as read; a file that is not UTF-8 is damaged.
    pub fn read(bytes: &[u8]) -> StateFile {
        std::str::from_utf8(bytes)
            .ok()
            .and_then(|text| Stored::parse(text).ok())
            .map_or(StateFile::Damaged, StateFile::Present)
    }
}

/// The state of a memo that has a recording, from what exists on the card: a
/// transcript means *done*, whatever the state line says; a `D` line without one means the
/// transcript was lost, so the memo is *queued*; a damaged line is *queued* too.
pub fn derive(state_file: &StateFile, has_transcript: bool) -> MemoState {
    if has_transcript {
        return MemoState::Done;
    }
    match state_file {
        StateFile::Absent => MemoState::NotQueued,
        StateFile::Damaged => MemoState::Queued,
        StateFile::Present(stored) => match stored.state {
            StoredState::Queued | StoredState::Retry(_) | StoredState::Done => MemoState::Queued,
            StoredState::NoSpeech => MemoState::NoSpeech,
            StoredState::Failed(reason) => MemoState::Failed(reason),
            StoredState::SetAside(reason) => MemoState::SetAside(reason),
        },
    }
}

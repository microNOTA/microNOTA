// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The two connection rows, the three provider kinds and the epoch of one Connect:
//! the numbers, words and file or key names each is stored under.

use std::fmt;
use std::num::NonZeroU32;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A connection row: **Calendar** (events) or **Tasks** (tasks and projects). There is one of each, never more.
/// Stored as 1 and 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Slot {
    Cal,
    Task,
}

impl Slot {
    pub const ALL: [Slot; 2] = [Slot::Cal, Slot::Task];

    pub const fn number(self) -> u8 {
        match self {
            Slot::Cal => 1,
            Slot::Task => 2,
        }
    }

    pub const fn from_number(n: u8) -> Option<Slot> {
        match n {
            1 => Some(Slot::Cal),
            2 => Some(Slot::Task),
            _ => None,
        }
    }

    pub const fn other(self) -> Slot {
        match self {
            Slot::Cal => Slot::Task,
            Slot::Task => Slot::Cal,
        }
    }

    /// The NVS key of the settings blob.
    pub const fn settings_key(self) -> &'static str {
        match self {
            Slot::Cal => "c1",
            Slot::Task => "c2",
        }
    }

    /// The NVS key of the secret: the app password or the refresh token. Absent for the Tasks row while it shares the
    /// Calendar row's account.
    pub const fn secret_key(self) -> &'static str {
        match self {
            Slot::Cal => "c1s",
            Slot::Task => "c2s",
        }
    }

    /// The row whose NVS key holds this row's secret: the Tasks row signs in with the Calendar row's account while
    /// `same_account` (one token, so a rotation never splits two copies).
    pub const fn secret_owner(self, same_account: bool) -> Slot {
        match self {
            Slot::Task if same_account => Slot::Cal,
            row => row,
        }
    }

    /// The state file under `NOTA/CONN/`.
    pub const fn state_file(self) -> &'static str {
        match self {
            Slot::Cal => "C1.JSN",
            Slot::Task => "C2.JSN",
        }
    }

    /// The file of unfinished reads under `NOTA/CONN/`.
    pub const fn pending_file(self) -> &'static str {
        match self {
            Slot::Cal => "C1.PND",
            Slot::Task => "C2.PND",
        }
    }
}

/// The provider a connection talks to. Stored as 1 to 3 in the settings and as a word on the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    CalDav,
    Microsoft,
    Google,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::CalDav, Kind::Microsoft, Kind::Google];

    pub const fn number(self) -> u8 {
        match self {
            Kind::CalDav => 1,
            Kind::Microsoft => 2,
            Kind::Google => 3,
        }
    }

    pub const fn from_number(n: u8) -> Option<Kind> {
        match n {
            1 => Some(Kind::CalDav),
            2 => Some(Kind::Microsoft),
            3 => Some(Kind::Google),
            _ => None,
        }
    }

    pub const fn word(self) -> &'static str {
        match self {
            Kind::CalDav => "caldav",
            Kind::Microsoft => "microsoft",
            Kind::Google => "google",
        }
    }

    pub fn from_word(word: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.word() == word)
    }

    /// Signs in with the provider's page and a client id (Microsoft, Google) rather than a user name and password.
    pub const fn is_oauth(self) -> bool {
        !matches!(self, Kind::CalDav)
    }

    /// This build lets a connection of the kind be started: CalDAV always, Microsoft and Google with their build
    /// feature. A product build has neither, so no page offers them and no route or event starts one.
    pub const fn offered(self) -> bool {
        match self {
            Kind::CalDav => true,
            Kind::Microsoft => cfg!(feature = "microsoft-connector"),
            Kind::Google => cfg!(feature = "google-connector"),
        }
    }

    /// Some provider that signs in on its own page (and needs a client id) is offered.
    pub const fn any_oauth_offered() -> bool {
        Kind::Microsoft.offered() || Kind::Google.offered()
    }

    /// The kinds a Connect button is shown for.
    pub fn offered_kinds() -> impl Iterator<Item = Kind> {
        Kind::ALL.into_iter().filter(|kind| kind.offered())
    }
}

impl Serialize for Kind {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.word())
    }
}

impl<'de> Deserialize<'de> for Kind {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Kind, D::Error> {
        let text = String::deserialize(d)?;
        Kind::from_word(&text).ok_or_else(|| serde::de::Error::custom("unknown kind"))
    }
}

/// The identity of one Connect: random, made when the connection is set up, never zero. Links and the card's state
/// carry it, so those of an earlier connection (or another device's card) read as foreign.
/// Eight hex digits wherever it is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Epoch(NonZeroU32);

impl Epoch {
    /// The epoch for 64 random bits of the hardware generator; never zero.
    pub fn drawn(bits: u64) -> Epoch {
        let folded = (bits ^ (bits >> 32)) as u32;
        Epoch(NonZeroU32::new(folded).unwrap_or(NonZeroU32::MIN))
    }

    pub fn new(value: u32) -> Option<Epoch> {
        NonZeroU32::new(value).map(Epoch)
    }

    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// One to eight hex digits, not zero.
    pub fn from_hex(text: &str) -> Option<Epoch> {
        let ok = (1..=8).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_hexdigit());
        u32::from_str_radix(text, 16)
            .ok()
            .filter(|_| ok)
            .and_then(Epoch::new)
    }
}

impl fmt::Display for Epoch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:08x}", self.0)
    }
}

impl Serialize for Epoch {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Epoch {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Epoch, D::Error> {
        let text = String::deserialize(d)?;
        Epoch::from_hex(&text).ok_or_else(|| serde::de::Error::custom("epoch is not hex"))
    }
}

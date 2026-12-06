// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Why a connection stops, how its last try ended and why one item is not synced:
//! the classes as words, for the card, the page and the log. No text of the provider
//! travels in them.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

macro_rules! words {
    ($ty:ident) => {
        impl Serialize for $ty {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.name())
            }
        }

        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<$ty, D::Error> {
                let text = String::deserialize(d)?;
                $ty::from_name(&text).ok_or_else(|| serde::de::Error::custom("unknown word"))
            }
        }
    };
}

/// A cause that stops a connection's requests until the user fixes it. *Device full* is
/// not one: it is counted beside the status and the device's own changes still go out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Problem {
    /// The sign-in expired or was revoked (`invalid_grant`, a `401` after a refresh): sign in again.
    Revoked,
    /// The server refused the user name or app password: a new password.
    Password,
    /// The address does not exist (no such host, the address given is not found). A server that is down or slow is not
    /// this: it clears by itself (`Outcome::TryAgain`).
    Server,
    /// The server's certificate does not verify.
    Certificate,
    /// The chosen calendar or list is gone (`404`, `410`): choose another.
    Gone,
    /// The account lacks a permission (`403`).
    Permission,
}

impl Problem {
    pub const ALL: [Problem; 6] = [
        Problem::Revoked,
        Problem::Password,
        Problem::Server,
        Problem::Certificate,
        Problem::Gone,
        Problem::Permission,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Problem::Revoked => "revoked",
            Problem::Password => "password",
            Problem::Server => "server",
            Problem::Certificate => "certificate",
            Problem::Gone => "gone",
            Problem::Permission => "permission",
        }
    }

    pub fn from_name(name: &str) -> Option<Problem> {
        Problem::ALL.into_iter().find(|p| p.name() == name)
    }
}

words!(Problem);

/// How a connection's last try ended (`last.result`, the log's `cls=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Outcome {
    Ok,
    /// A cause that clears by itself (no connection, a timeout, throttling, a `5xx`): the connection waits for the next
    /// session.
    TryAgain,
    Problem(Problem),
}

impl Outcome {
    pub const fn name(self) -> &'static str {
        match self {
            Outcome::Ok => "ok",
            Outcome::TryAgain => "again",
            Outcome::Problem(p) => p.name(),
        }
    }

    pub fn from_name(name: &str) -> Option<Outcome> {
        match name {
            "ok" => Some(Outcome::Ok),
            "again" => Some(Outcome::TryAgain),
            other => Problem::from_name(other).map(Outcome::Problem),
        }
    }
}

words!(Outcome);

/// Why the other side or the device refused one item: it shows on the page as *not synced* and the others carry on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reason {
    /// An item, a link or an object over its limit.
    TooLong,
    /// The other side rejected a field (`400`, `413`, `415`, `422`).
    Rejected,
    /// A `412` the splice cannot resolve.
    Conflict,
    /// The object does not read, or the device refuses its values.
    Malformed,
    /// A repeat rule the device cannot expand.
    Repeat,
}

impl Reason {
    pub const ALL: [Reason; 5] = [
        Reason::TooLong,
        Reason::Rejected,
        Reason::Conflict,
        Reason::Malformed,
        Reason::Repeat,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Reason::TooLong => "too_long",
            Reason::Rejected => "rejected",
            Reason::Conflict => "conflict",
            Reason::Malformed => "malformed",
            Reason::Repeat => "repeat",
        }
    }

    pub fn from_name(name: &str) -> Option<Reason> {
        Reason::ALL.into_iter().find(|r| r.name() == name)
    }
}

words!(Reason);

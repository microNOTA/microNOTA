// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the user's n8n answered: the classes, the command batch of a success and the log line.
//!
//! [`classify`] looks at the HTTP status first; only a `2xx` body is read, and only when it is whole,
//! at most `K_OUT_ANSWER_MAX` and JSON that holds `commands` ([`PullAnswer::read`]). An answer that
//! cannot be read or is larger than the limit is an outlet problem, never a partial apply: the
//! caller gets a [`CommandBatch`] only from a [`Answer::Delivered`] and nothing from any other
//! class. A request that never got an HTTP answer is [`classify_failure`]. The log line
//! ([`LogLine`]) is built from numbers and class words only: it has no field that could hold the
//! URL, the token or any content.
//!
//! `classify`, `classify_audio` and `classify_failure` give an `Answer::{Delivered(Option<CommandBatch>),
//! TryAgain, Problem}`; `Class`, `Problem` and `Transport` name the failure; `LogLine` is the log's `Out k=…`
//! line, numbers and words only.

use std::fmt;

use crate::outlet::wire::{CommandBatch, PullAnswer};
use crate::params::{K_OUT_ANSWER_MAX, K_OUT_FORMAT};
use crate::recording::RecordingId;
use crate::time::Millis;

/// What the client keeps of the answer besides status and body.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Headers {
    /// `Retry-After` when it is a number of seconds.
    pub retry_after: Option<u32>,
    /// The body was longer than `K_OUT_ANSWER_MAX` and was cut by the client.
    pub truncated: bool,
}

/// How a request ended without an HTTP answer (the platform's `https::Kind`, plus the verify flag
/// of a TLS failure).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Dns,
    Connect,
    /// `verify_failed`: the certificate was refused (an outlet problem, not a retry).
    Tls {
        verify_failed: bool,
    },
    /// The certificate is not valid yet or has expired: most likely the clock.
    CertTime,
    Timeout,
    Lost,
    NoMemory,
}

/// A fault of the setup that no retry fixes: deliveries stop until the user changes the URL or the
/// token or presses the test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Problem {
    /// `401`, `403`.
    Token,
    /// `404`, `410`, `405`, a redirect.
    NotFound,
    /// The certificate does not verify.
    Certificate,
    /// `413`.
    TooLarge,
    /// An answer the device cannot read: over the limit, not a command batch, a newer format, or a
    /// status that says the receiver rejects what is sent.
    Unreadable,
}

impl Problem {
    pub const ALL: [Problem; 5] = [
        Problem::Token,
        Problem::NotFound,
        Problem::Certificate,
        Problem::TooLarge,
        Problem::Unreadable,
    ];

    /// The fixed word of the log and `STATE.JSN`.
    pub const fn name(self) -> &'static str {
        match self {
            Problem::Token => "token",
            Problem::NotFound => "not-found",
            Problem::Certificate => "certificate",
            Problem::TooLarge => "too-large",
            Problem::Unreadable => "unreadable",
        }
    }
}

/// Why a request is tried again: only for the status word and the tests, the rule is the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Dns,
    Connect,
    Tls,
    CertTime,
    Timeout,
    Lost,
    NoMemory,
    /// This HTTP status (`408`, `409`, `425`, `429`, `5xx`, or one that is none of the classes).
    Status(u16),
}

/// A failure the next attempt may not have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TryAgain {
    pub why: Why,
    /// The wait the outlet asked for (`Retry-After`, at least a second). The session decides
    /// whether it fits (one beyond the session ends the phase).
    pub retry_after: Option<Millis>,
}

/// The class of an answer. `Debug` shows the commands' type, never their content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Any `2xx`; the commands the body carried, when it carried any.
    Delivered(Option<CommandBatch>),
    TryAgain(TryAgain),
    Problem(Problem),
}

/// The class word of an answer: what the log, the state and the status keep of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    Delivered,
    TryAgain,
    Problem(Problem),
}

impl Class {
    /// The fixed word of the log and `STATE.JSN`.
    pub const fn name(self) -> &'static str {
        match self {
            Class::Delivered => "delivered",
            Class::TryAgain => "try-again",
            Class::Problem(p) => p.name(),
        }
    }

    /// The class a stored word stands for.
    pub fn from_name(name: &str) -> Option<Class> {
        match name {
            "delivered" => Some(Class::Delivered),
            "try-again" => Some(Class::TryAgain),
            _ => Problem::ALL
                .into_iter()
                .find(|p| p.name() == name)
                .map(Class::Problem),
        }
    }
}

impl Answer {
    pub fn class(&self) -> Class {
        match self {
            Answer::Delivered(_) => Class::Delivered,
            Answer::TryAgain(_) => Class::TryAgain,
            Answer::Problem(p) => Class::Problem(*p),
        }
    }

    /// The commands of a success; nothing of any other class.
    pub fn commands(&self) -> Option<&CommandBatch> {
        match self {
            Answer::Delivered(batch) => batch.as_ref(),
            _ => None,
        }
    }

    /// The outlet is in need of the user's attention: deliveries stop.
    pub fn problem(&self) -> Option<Problem> {
        match self {
            Answer::Problem(p) => Some(*p),
            _ => None,
        }
    }
}

/// Classifies the answer of a delivery, a pull or a test.
pub fn classify(status: u16, headers: &Headers, body: &[u8]) -> Answer {
    match status {
        200..=299 => match commands(headers, body) {
            Ok(batch) => Answer::Delivered(batch),
            Err(()) => Answer::Problem(Problem::Unreadable),
        },
        _ => classify_status(status, headers),
    }
}

/// Classifies the answer of an audio request: its body is not read beyond its class.
pub fn classify_audio(status: u16, headers: &Headers) -> Answer {
    match status {
        200..=299 => Answer::Delivered(None),
        _ => classify_status(status, headers),
    }
}

/// Classifies a request that got no HTTP answer.
pub fn classify_failure(failure: Transport) -> Answer {
    let again = |why| {
        Answer::TryAgain(TryAgain {
            why,
            retry_after: None,
        })
    };
    match failure {
        Transport::Tls {
            verify_failed: true,
        } => Answer::Problem(Problem::Certificate),
        Transport::Tls { .. } => again(Why::Tls),
        Transport::Dns => again(Why::Dns),
        Transport::Connect => again(Why::Connect),
        Transport::CertTime => again(Why::CertTime),
        Transport::Timeout => again(Why::Timeout),
        Transport::Lost => again(Why::Lost),
        Transport::NoMemory => again(Why::NoMemory),
    }
}

fn classify_status(status: u16, headers: &Headers) -> Answer {
    let again = Answer::TryAgain(TryAgain {
        why: Why::Status(status),
        retry_after: wait(headers.retry_after),
    });
    match status {
        401 | 403 => Answer::Problem(Problem::Token),
        // A redirect is not followed: the URL is not the receiver; so is a method the
        // receiver does not accept.
        300..=399 | 404 | 405 | 410 => Answer::Problem(Problem::NotFound),
        413 => Answer::Problem(Problem::TooLarge),
        408 | 409 | 425 | 429 | 500..=599 => again,
        // The receiver rejects what the device sends: another try sends the same.
        400..=499 => Answer::Problem(Problem::Unreadable),
        // Informational answers and numbers no server sends come from the network around.
        _ => again,
    }
}

/// The commands of a `2xx` body: `Ok(None)` for a plain acknowledgement, `Err` for an answer that
/// is cut, over the limit, holds `commands` that are no batch, or is of a newer format.
fn commands(headers: &Headers, body: &[u8]) -> Result<Option<CommandBatch>, ()> {
    if headers.truncated || body.len() as u64 > K_OUT_ANSWER_MAX.get() {
        return Err(());
    }
    match PullAnswer::read(body) {
        Ok(None) => Ok(None),
        Ok(Some(answer)) if answer.format <= K_OUT_FORMAT => Ok(Some(answer.commands)),
        Ok(Some(_)) | Err(_) => Err(()),
    }
}

/// A `Retry-After` of at least a second.
fn wait(retry_after: Option<u32>) -> Option<Millis> {
    retry_after
        .filter(|secs| *secs > 0)
        .map(|secs| Millis::from_secs(u64::from(secs)))
}

// --- The log line --------------------------------------------------------------------------

/// A line of the log: states, counts, ids, classes and times, nothing else.
/// Every field is a number or an enumerated word, so neither the URL,
/// nor the token, nor an event or a command can be put into one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLine {
    /// `Out k=deliver n=20 b=41233 st=200 cls=delivered t=1.4s`
    Deliver {
        events: u32,
        bytes: u64,
        /// The HTTP status, 0 when there was none.
        status: u16,
        class: Class,
        took: Millis,
    },
    /// `Out k=pull cmds=3`
    Pull { commands: u32 },
    /// `Out k=audio id=123 b=3.8M st=200 cls=delivered t=9.0s`
    Audio {
        memo: RecordingId,
        bytes: u64,
        status: u16,
        class: Class,
        took: Millis,
    },
    /// `Out k=test st=401 cls=token`
    Test { status: u16, class: Class },
}

impl fmt::Display for LogLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            LogLine::Deliver {
                events,
                bytes,
                status,
                class,
                took,
            } => write!(
                f,
                "Out k=deliver n={events} b={bytes} st={status} cls={} t={}",
                class.name(),
                Secs(took)
            ),
            LogLine::Pull { commands } => write!(f, "Out k=pull cmds={commands}"),
            LogLine::Audio {
                memo,
                bytes,
                status,
                class,
                took,
            } => write!(
                f,
                "Out k=audio id={} b={} st={status} cls={} t={}",
                memo.number(),
                Size(bytes),
                class.name(),
                Secs(took)
            ),
            LogLine::Test { status, class } => {
                write!(f, "Out k=test st={status} cls={}", class.name())
            }
        }
    }
}

/// Tenths of a second, `1.4s`.
struct Secs(Millis);

impl fmt::Display for Secs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tenths = self.0.get() / 100;
        write!(f, "{}.{}s", tenths / 10, tenths % 10)
    }
}

/// Bytes below a KiB as they are, then `12.3K` and `3.8M` (binary, one decimal).
struct Size(u64);

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const K: u64 = 1024;
        let (unit, per) = match self.0 {
            0..K => return write!(f, "{}", self.0),
            n if n < K * K => ('K', K),
            _ => ('M', K * K),
        };
        let tenths = self.0.saturating_mul(10) / per;
        write!(f, "{}.{}{unit}", tenths / 10, tenths % 10)
    }
}

#[cfg(test)]
mod tests;

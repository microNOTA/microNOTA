// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the service answered: the failure classes and the transcript.
//!
//! [`classify`] looks at the HTTP status first, then at `error.type` / `error.code` of the JSON
//! body for a 429, then at the top-level string `text` of a success. No `response_format` is sent,
//! so the JSON default is read. The JSON reader is a small one of our own: it finds a key of the
//! top-level object, skips everything else without recursion and decodes one string.

use std::fmt;

use crate::params::{K_TX_ANSWER_MAX, P_TX_RETRY_WAIT};
use crate::time::Millis;
use crate::usage::Usage;

use super::state::Reason;

/// A `Retry-After` above this many times [`P_TX_RETRY_WAIT`] is not honoured.
const RETRY_AFTER_FACTOR: u64 = 4;

/// A fault of the account that no retry of a memo can fix: the queue stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Problem {
    KeyRejected,
    NoCredit,
}

impl Problem {
    /// The `txprob` value of the settings storage; 0 is no problem.
    pub const fn code(self) -> u8 {
        match self {
            Problem::KeyRejected => 1,
            Problem::NoCredit => 2,
        }
    }

    /// The problem a stored `txprob` stands for; 0 and any unknown value read as none.
    pub const fn from_code(code: u8) -> Option<Problem> {
        match code {
            1 => Some(Problem::KeyRejected),
            2 => Some(Problem::NoCredit),
            _ => None,
        }
    }
}

/// What the client keeps of the answer besides status and body.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Headers {
    /// `Retry-After` when it is a number of seconds.
    pub retry_after: Option<u32>,
    /// The body was longer than `K_TX_ANSWER_MAX` and was cut by the client.
    pub truncated: bool,
}

/// How far a failed request got: what a failure counts for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reach {
    /// The service was not reached (no name, no connection, no handshake): never counted.
    Unreached,
    /// The request ran into its timeout: counted, and the memo's last attempt of the session.
    TimedOut,
    /// The service answered, or the link broke after the request went out: counted.
    Answered,
}

impl Reach {
    /// The status of an HTTP answer: the listed 4xx/5xx and a bad 2xx did reach the service; 1xx
    /// and 3xx come from the network around the device (a captive portal), not from it.
    pub const fn of_status(status: u16) -> Reach {
        match status {
            200..=299 | 400..=599 => Reach::Answered,
            _ => Reach::Unreached,
        }
    }

    /// The word of the field log's `rc` and of logs.
    pub const fn name(self) -> &'static str {
        match self {
            Reach::Unreached => "unreached",
            Reach::TimedOut => "timed-out",
            Reach::Answered => "answered",
        }
    }
}

/// The platform's kind of a network failure (`https::Kind`, plus the request body failing on the
/// device), carried as an enumerated name ('s `nk`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NetKind {
    Dns,
    Connect,
    Tls,
    CertTime,
    CertVerify,
    Timeout,
    Lost,
    NoMemory,
    /// The request body failed on the device (the card), after the request went out.
    Source,
}

impl NetKind {
    /// The one classification table of a network failure's reach.
    pub const fn reach(self) -> Reach {
        match self {
            NetKind::Dns
            | NetKind::Connect
            | NetKind::Tls
            | NetKind::CertTime
            | NetKind::CertVerify
            | NetKind::NoMemory => Reach::Unreached,
            NetKind::Timeout => Reach::TimedOut,
            NetKind::Lost | NetKind::Source => Reach::Answered,
        }
    }

    /// The `nk` value: a fixed word, never a detail.
    pub const fn name(self) -> &'static str {
        match self {
            NetKind::Dns => "dns",
            NetKind::Connect => "connect",
            NetKind::Tls => "tls",
            NetKind::CertTime => "cert-time",
            NetKind::CertVerify => "cert-verify",
            NetKind::Timeout => "timeout",
            NetKind::Lost => "lost",
            NetKind::NoMemory => "no-memory",
            NetKind::Source => "source",
        }
    }
}

impl NetKind {
    /// Every kind, for reading a [`Class`] back from its words.
    pub const ALL: [NetKind; 9] = [
        NetKind::Dns,
        NetKind::Connect,
        NetKind::Tls,
        NetKind::CertTime,
        NetKind::CertVerify,
        NetKind::Timeout,
        NetKind::Lost,
        NetKind::NoMemory,
        NetKind::Source,
    ];
}

/// An HTTP status kept unaligned (two bytes), so that a [`Class`] and the reasons holding one stay
/// one byte aligned and the state of a memo does not grow by more than the class.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Status([u8; 2]);

impl Status {
    pub const fn new(status: u16) -> Status {
        Status(status.to_be_bytes())
    }

    pub const fn get(self) -> u16 {
        u16::from_be_bytes(self.0)
    }
}

impl fmt::Debug for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.get())
    }
}

/// What a transient failure was, in the words a state line keeps: `net-<kind>` for a
/// network failure, `http-<status>` for an answer, `incomplete` for an organising answer the service
/// cut at the output limit. The reason of a set-aside memo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    Net(NetKind),
    Http(Status),
    Incomplete,
}

impl Class {
    const NET: &'static str = "net-";
    const HTTP: &'static str = "http-";
    const INCOMPLETE: &'static str = "incomplete";

    /// The class of an answer with this status.
    pub const fn http(status: u16) -> Class {
        Class::Http(Status::new(status))
    }

    /// The class of a failure: its network kind, else its status.
    pub const fn of(failure: &Transient) -> Class {
        match failure.net {
            Some(kind) => Class::Net(kind),
            None => Class::http(failure.status),
        }
    }

    /// The words of [`fmt::Display`] read back; `None` for anything else (an HTTP status is three digits).
    pub fn parse(text: &str) -> Option<Class> {
        if text == Self::INCOMPLETE {
            return Some(Class::Incomplete);
        }
        if let Some(name) = text.strip_prefix(Self::NET) {
            return NetKind::ALL
                .into_iter()
                .find(|k| k.name() == name)
                .map(Class::Net);
        }
        let digits = text.strip_prefix(Self::HTTP)?;
        let status: u16 = digits.parse().ok()?;
        (digits.len() == 3 && (100..=999).contains(&status)).then_some(Class::http(status))
    }
}

impl fmt::Display for Class {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Class::Net(kind) => write!(f, "{}{}", Self::NET, kind.name()),
            Class::Http(status) => write!(f, "{}{}", Self::HTTP, status.get()),
            Class::Incomplete => f.write_str(Self::INCOMPLETE),
        }
    }
}

/// A failure that the next attempt may not have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transient {
    /// The HTTP status; 0 when no answer came (a network failure).
    pub status: u16,
    /// The wait the service asked for, when it is within reason; `None`: the fixed
    /// `P_TX_RETRY_WAIT`.
    pub retry_after: Option<Millis>,
    pub reach: Reach,
    /// The network failure's kind; `None` for an HTTP answer.
    pub net: Option<NetKind>,
}

impl Transient {
    /// A failure the service answered with `status`.
    pub const fn http(status: u16, retry_after: Option<Millis>) -> Transient {
        Transient {
            status,
            retry_after,
            reach: Reach::of_status(status),
            net: None,
        }
    }

    /// A network failure: no status, the reach from the kind's table.
    pub const fn net(kind: NetKind) -> Transient {
        Transient {
            status: 0,
            retry_after: None,
            reach: kind.reach(),
            net: Some(kind),
        }
    }
}

/// The class of an answer. `Debug` shows the size of a transcript, never the text
/// (the `trace` build prints events).
#[derive(Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The transcript, with the whitespace around it removed.
    Text(String),
    NoSpeech,
    Transient(Transient),
    /// This memo will not be accepted: *failed* with the reason, not retried.
    MemoPermanent(Reason),
    /// The memo stays *queued* and the queue stops.
    ServiceProblem(Problem),
}

impl fmt::Debug for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Outcome::Text(text) => write!(f, "Text(<{} bytes>)", text.len()),
            Outcome::NoSpeech => f.write_str("NoSpeech"),
            Outcome::Transient(t) => f.debug_tuple("Transient").field(t).finish(),
            Outcome::MemoPermanent(r) => f.debug_tuple("MemoPermanent").field(r).finish(),
            Outcome::ServiceProblem(p) => f.debug_tuple("ServiceProblem").field(p).finish(),
        }
    }
}

impl Outcome {
    /// A fixed word for the class, for logs: it never carries the text or a reason's detail.
    pub fn class(&self) -> &'static str {
        match self {
            Outcome::Text(_) => "text",
            Outcome::NoSpeech => "no-speech",
            Outcome::Transient(_) => "transient",
            Outcome::MemoPermanent(_) => "memo",
            Outcome::ServiceProblem(_) => "service",
        }
    }
}

/// What the free key check (`GET /v1/models`) told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyOutcome {
    Accepted,
    /// 401 or 403. A key restricted by permissions may be refused here although it could
    /// transcribe.
    Rejected,
    /// Any other answer says nothing about the key.
    Unavailable {
        status: u16,
    },
}

/// Classifies the answer of the key check by its status; the body is not read.
pub fn classify_key(status: u16) -> KeyOutcome {
    match status {
        200..=299 => KeyOutcome::Accepted,
        401 | 403 => KeyOutcome::Rejected,
        _ => KeyOutcome::Unavailable { status },
    }
}

/// Classifies one answer of `POST /v1/audio/transcriptions`.
pub fn classify(status: u16, headers: &Headers, body: &[u8]) -> Outcome {
    let transient = || Outcome::Transient(Transient::http(status, honoured(headers.retry_after)));
    match status {
        200..=299 => success(headers, body),
        401 | 403 => Outcome::ServiceProblem(Problem::KeyRejected),
        429 => rate_or_credit(status, headers, body)
            .unwrap_or(Outcome::MemoPermanent(Reason::BadAnswer)),
        413 => Outcome::MemoPermanent(Reason::TooLarge),
        400 | 415 | 422 => Outcome::MemoPermanent(Reason::RejectedAudio),
        408 | 409 | 425 | 500..=599 => transient(),
        400..=499 => Outcome::MemoPermanent(Reason::BadAnswer),
        // Informational and redirect answers are not followed; they come from the network around
        // the device, not from this memo.
        _ => transient(),
    }
}

fn success(headers: &Headers, body: &[u8]) -> Outcome {
    let text = readable(headers, body).and_then(|json| extract_json_string(json, "text"));
    match text {
        None => Outcome::MemoPermanent(Reason::BadAnswer),
        Some(text) if text.trim().is_empty() => Outcome::NoSpeech,
        Some(text) => Outcome::Text(text.trim().to_string()),
    }
}

/// The audio seconds the service says it transcribed: `usage.seconds` of a success whose
/// `usage.type` is `duration`, rounded up to whole seconds. `None`
/// for any other usage block (tokens) or none; the caller then estimates from the file's length.
pub fn reported_seconds(headers: &Headers, body: &[u8]) -> Option<u32> {
    let usage = readable(headers, body).and_then(|json| extract_json_object(json, "usage"))?;
    if extract_json_string(usage, "type")? != "duration" {
        return None;
    }
    let seconds: f64 = top_level_value(usage, "seconds")?.parse().ok()?;
    (seconds.is_finite() && seconds >= 0.0).then(|| seconds.ceil().min(f64::from(u32::MAX)) as u32)
}

/// What one transcription request cost: a 2xx answer, the seconds
/// it reports, else the part's length (`part_secs`) as an estimate kept apart; any other status was
/// not served and costs nothing.
pub fn request_usage(status: u16, headers: &Headers, body: &[u8], part_secs: u32) -> Usage {
    if !(200..300).contains(&status) {
        return Usage::ZERO;
    }
    match reported_seconds(headers, body) {
        Some(secs) => Usage::transcribed(u64::from(secs)),
        None => Usage::transcribed_est(u64::from(part_secs)),
    }
}

/// A request that timed out, or whose connection broke, once its whole body was sent: the part's
/// length is estimated. Nothing before that.
pub fn unanswered_usage(part_secs: u32, whole_body_sent: bool) -> Usage {
    if whole_body_sent {
        Usage::transcribed_est(u64::from(part_secs))
    } else {
        Usage::ZERO
    }
}

/// `error.type` / `error.code` of a 429; `None` for any other pair.
fn rate_or_credit(status: u16, headers: &Headers, body: &[u8]) -> Option<Outcome> {
    const NO_CREDIT: [&str; 5] = [
        "insufficient_quota",
        "credit_balance_exhausted",
        "organization_spend_limit_exceeded",
        "project_spend_limit_exceeded",
        "organization_usage_limit_exceeded",
    ];
    const RATE_LIMIT_CODES: [&str; 2] = ["rate_limit_exceeded", "slow_down"];
    let json = readable(headers, body)?;
    let error = extract_json_object(json, "error")?;
    let kind = extract_json_string(error, "type");
    let code = extract_json_string(error, "code");
    let is = |list: &[&str]| {
        [kind.as_deref(), code.as_deref()]
            .into_iter()
            .flatten()
            .any(|value| list.contains(&value))
    };
    if is(&NO_CREDIT) {
        Some(Outcome::ServiceProblem(Problem::NoCredit))
    } else if kind.as_deref() == Some("rate_limit_error") || is(&RATE_LIMIT_CODES) {
        Some(Outcome::Transient(Transient::http(
            status,
            honoured(headers.retry_after),
        )))
    } else {
        None
    }
}

/// The body as text when it is whole and fit to read: at most `K_TX_ANSWER_MAX`, not cut by the
/// client, UTF-8.
fn readable<'a>(headers: &Headers, body: &'a [u8]) -> Option<&'a str> {
    let whole = !headers.truncated && body.len() as u64 <= K_TX_ANSWER_MAX.get();
    whole.then(|| std::str::from_utf8(body).ok()).flatten()
}

/// A `Retry-After` of 1 second up to four times the fixed wait.
fn honoured(retry_after: Option<u32>) -> Option<Millis> {
    let wait = Millis::from_secs(u64::from(retry_after?));
    let limit = P_TX_RETRY_WAIT.get() * RETRY_AFTER_FACTOR;
    (wait.get() > 0 && wait.get() <= limit).then_some(wait)
}

// --- A small JSON reader -------------------------------------------------------------------

/// The string value of `key` in the top-level object of `json`. Nested objects and arrays are
/// skipped, so a `text` inside `usage` is not taken; `None` if the key is missing, its value is
/// not a string, or the JSON is not readable up to it. Escapes and `\uXXXX` pairs are decoded;
/// a lone surrogate becomes U+FFFD. The first of two equal keys wins.
pub fn extract_json_string(json: &str, key: &str) -> Option<String> {
    let value = top_level_value(json, key)?;
    if !value.starts_with('"') {
        return None;
    }
    let mut out = String::new();
    Scan::new(value).string(Some(&mut out))?;
    Some(out)
}

/// The whole number that is the value of `key` in the top-level object; `None` if the key is
/// missing or its value is not an unsigned integer.
pub fn extract_json_number(json: &str, key: &str) -> Option<u64> {
    top_level_value(json, key)?.parse().ok()
}

/// The text of the object that is the value of `key` in the top-level object, braces included.
pub fn extract_json_object<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    top_level_value(json, key).filter(|value| value.starts_with('{'))
}

fn top_level_value<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let mut scan = Scan::new(json);
    scan.space();
    scan.expect(b'{')?;
    loop {
        scan.space();
        if scan.peek()? != b'"' {
            return None;
        }
        let mut name = String::new();
        scan.string(Some(&mut name))?;
        scan.space();
        scan.expect(b':')?;
        scan.space();
        let start = scan.at;
        scan.value()?;
        if name == key {
            return json.get(start..scan.at);
        }
        scan.space();
        scan.expect(b',')?;
    }
}

struct Scan<'a> {
    src: &'a str,
    at: usize,
}

impl<'a> Scan<'a> {
    fn new(src: &'a str) -> Scan<'a> {
        Scan { src, at: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.at).copied()
    }

    fn space(&mut self) {
        while self
            .peek()
            .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
        {
            self.at += 1;
        }
    }

    fn expect(&mut self, byte: u8) -> Option<()> {
        (self.peek()? == byte).then(|| self.at += 1)
    }

    /// Skips one value of any kind. Containers are walked with a depth counter, not recursion,
    /// so a deeply nested answer costs time, not stack.
    fn value(&mut self) -> Option<()> {
        match self.peek()? {
            b'"' => self.string(None),
            b'{' | b'[' => {
                let mut depth = 0usize;
                loop {
                    match self.peek()? {
                        b'"' => self.string(None)?,
                        b'{' | b'[' => {
                            depth += 1;
                            self.at += 1;
                        }
                        b'}' | b']' => {
                            depth -= 1;
                            self.at += 1;
                            if depth == 0 {
                                return Some(());
                            }
                        }
                        _ => self.at += 1,
                    }
                }
            }
            _ => {
                let start = self.at;
                while self.peek().is_some_and(|b| {
                    !matches!(b, b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r')
                }) {
                    self.at += 1;
                }
                (self.at > start && !matches!(self.src.as_bytes()[start], b'}' | b']'))
                    .then_some(())
            }
        }
    }

    /// Reads the string that starts at the opening quote, decoding into `out` when given.
    fn string(&mut self, mut out: Option<&mut String>) -> Option<()> {
        self.expect(b'"')?;
        loop {
            let rest = self.src.get(self.at..)?;
            let run = rest.find(['"', '\\']).unwrap_or(rest.len());
            if let Some(out) = out.as_deref_mut() {
                out.push_str(&rest[..run]);
            }
            self.at += run;
            match self.peek()? {
                b'"' => {
                    self.at += 1;
                    return Some(());
                }
                _ => {
                    self.at += 1;
                    let decoded = self.escape()?;
                    if let Some(out) = out.as_deref_mut() {
                        out.push(decoded);
                    }
                }
            }
        }
    }

    /// The character after a backslash.
    fn escape(&mut self) -> Option<char> {
        let byte = self.peek()?;
        self.at += 1;
        Some(match byte {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => return self.unicode(),
            _ => return None,
        })
    }

    fn hex4(&mut self) -> Option<u32> {
        let digits = self.src.get(self.at..self.at + 4)?;
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        self.at += 4;
        u32::from_str_radix(digits, 16).ok()
    }

    /// After `\u`: one character, or the pair of surrogates that make one; a surrogate on its own
    /// is U+FFFD and consumes nothing that follows it.
    fn unicode(&mut self) -> Option<char> {
        let first = self.hex4()?;
        if (0xD800..0xDC00).contains(&first) {
            let saved = self.at;
            if self.src.get(self.at..self.at + 2) == Some("\\u") {
                self.at += 2;
                let second = self.hex4()?;
                if (0xDC00..0xE000).contains(&second) {
                    let code = 0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00);
                    return Some(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
                }
            }
            self.at = saved;
        }
        Some(char::from_u32(first).unwrap_or(char::REPLACEMENT_CHARACTER))
    }
}

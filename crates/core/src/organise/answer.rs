// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the language model answered: the Responses envelope and the failure classes.
//!
//! [`classify`] reuses the transcription's HTTP table for every status but 2xx and adds the rows of
//! the Responses API. A 2xx is read as the envelope
//! `{"status", "output": [{"content": [{"type": "output_text", "text"}]}]}`: only `completed` with
//! an `output_text` that parses as the round's type is an [`OrgOutcome::Answer`]; an `incomplete`
//! one cut at `max_output_tokens` is [`OrgOutcome::Incomplete`], any other not `completed` a
//! transient bad answer; the structural check of §6.5 comes after, in `check`. Nothing the model
//! wrote reaches a `Debug` print or a log line: the outcome prints its class only.
//!
//! `classify::<T>(status, &Headers, body) -> OrgOutcome<T>` gives `Answer(T)`, `Transient`,
//! `MemoPermanent(OrgReason)`, `SchemaRejected` or `ServiceProblem`. The fixtures are
//! `tests/fixtures/org/*.http` (hand-written); a new one needs a row in
//! `tests/answer.rs`.

pub mod check;

use std::borrow::Cow;
use std::fmt;

use serde::de::DeserializeOwned;
use serde::Deserialize;

use crate::params::K_ORG_ANSWER_MAX;
use crate::time::UnixSecs;
use crate::transcribe::answer::{
    classify as classify_transcription, extract_json_number, extract_json_object,
    extract_json_string, Class, Headers, Outcome, Problem, Transient,
};
use crate::transcribe::state::Reason;
use crate::usage::{body_chars, estimate_tokens, Usage as CostUsage};

/// Why a memo's organising failed for good: shown after `Failed: ` and kept in the
/// organise state, at most `K_ORG_REASON_MAX` characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OrgReason {
    /// The model declined to answer this transcript.
    Refused,
    /// The transcript is longer than `K_ORG_TRANSCRIPT_MAX`, or the service found the request too large.
    TooLong,
    /// The transcript is missing or empty.
    NoTranscript,
    /// The service rejected the request, or answered with something that cannot be used and will not
    /// get better.
    BadAnswer,
    /// The agenda refused the memo's commit because it is full: nothing was
    /// created, the page's organise action tries again once there is room.
    AgendaFull,
    /// Only for a memo set aside: the class of its last transient failure.
    Transient(Class),
}

impl OrgReason {
    pub const ALL: [OrgReason; 5] = [
        OrgReason::Refused,
        OrgReason::TooLong,
        OrgReason::NoTranscript,
        OrgReason::BadAnswer,
        OrgReason::AgendaFull,
    ];

    pub fn as_str(self) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            OrgReason::Refused => "Refused",
            OrgReason::TooLong => "Too long",
            OrgReason::NoTranscript => "No transcript",
            OrgReason::BadAnswer => "Bad answer",
            OrgReason::AgendaFull => "Agenda full",
            OrgReason::Transient(class) => return Cow::Owned(class.to_string()),
        })
    }

    /// The words of a failed memo's state line: one of [`OrgReason::ALL`].
    pub fn parse(text: &str) -> Option<OrgReason> {
        Self::ALL.into_iter().find(|r| r.as_str() == text)
    }

    /// The words of a set-aside memo's state line: a transient [`Class`], else any reason.
    pub fn parse_aside(text: &str) -> Option<OrgReason> {
        Class::parse(text)
            .map(OrgReason::Transient)
            .or_else(|| Self::parse(text))
    }
}

impl fmt::Display for OrgReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_str())
    }
}

/// What kind of failure the page's status reports for organising: the failure classes below.
/// It names a class, never a title, a transcript or an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrgFailureClass {
    /// A timeout, a refusal to answer, a transient status, or a commit the card did not take; the
    /// memo is tried again.
    Transient,
    /// [`OrgFailureClass::Transient`] with its class, so a queued memo's card can say why it will be
    /// tried again.
    Retry(Class),
    /// This memo will not be accepted (its reason, `Agenda full` included).
    Memo(OrgReason),
    /// A pending problem of the key or the account.
    Service(Problem),
}

/// The newest failure of organising and when it happened (`None`: the clock was not set). Kept in
/// RAM by the application: a reboot clears it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrgFailure {
    pub class: OrgFailureClass,
    pub at: Option<UnixSecs>,
}

/// The class of an answer. `Debug` shows the class, never the answer
/// (the `trace` build prints events).
#[derive(Clone, PartialEq, Eq)]
pub enum OrgOutcome<T> {
    /// A whole, well-formed answer of the round's type, not yet checked or clamped.
    Answer(T),
    /// Network, timeout, rate limit, server error, or an answer that is broken or incomplete:
    /// the memo stays *queued* and the try is counted. A 2xx status here is a bad answer.
    Transient(Transient),
    /// This transcript will not be accepted: *failed* with the reason, retried only from the page.
    MemoPermanent(OrgReason),
    /// The service rejected one of our schemas (400 `invalid_json_schema`): the memo is
    /// memo-permanent `Bad answer` ([`OrgOutcome::reason`]) and the firmware logs a fault, because
    /// the evaluation runs against the real service are meant to make this unreachable.
    SchemaRejected,
    /// Key rejected or no credit: the memo stays *queued* and both queues stop.
    ServiceProblem(Problem),
    /// The answer was cut at the output limit (`status` `incomplete`, reason `max_output_tokens`,
    /// the output limit): the same request would be cut again, so it is a counted failure and the memo's
    /// last request of the session, not a network failure to retry at once.
    Incomplete,
}

impl<T> fmt::Debug for OrgOutcome<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OrgOutcome::Answer(_) => f.write_str("Answer(<answer>)"),
            OrgOutcome::Transient(t) => f.debug_tuple("Transient").field(t).finish(),
            OrgOutcome::MemoPermanent(r) => f.debug_tuple("MemoPermanent").field(r).finish(),
            OrgOutcome::SchemaRejected => f.write_str("SchemaRejected"),
            OrgOutcome::ServiceProblem(p) => f.debug_tuple("ServiceProblem").field(p).finish(),
            OrgOutcome::Incomplete => f.write_str("Incomplete"),
        }
    }
}

impl<T> OrgOutcome<T> {
    /// A fixed word for the class, for logs: it never carries the answer or a reason's detail.
    pub fn class(&self) -> &'static str {
        match self {
            OrgOutcome::Answer(_) => "answer",
            OrgOutcome::Transient(_) => "transient",
            OrgOutcome::MemoPermanent(_) => "memo",
            OrgOutcome::SchemaRejected => "schema",
            OrgOutcome::ServiceProblem(_) => "service",
            OrgOutcome::Incomplete => "incomplete",
        }
    }

    /// The reason the memo fails with, for the two classes that fail it.
    pub fn reason(&self) -> Option<OrgReason> {
        match self {
            OrgOutcome::MemoPermanent(reason) => Some(*reason),
            OrgOutcome::SchemaRejected => Some(OrgReason::BadAnswer),
            _ => None,
        }
    }
}

/// The tokens the service counted for one request (the `usage` object of the envelope), for the
/// `Org` log line only. Zero where the answer has none or is not whole.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: u32,
    pub output: u32,
}

/// Reads `usage.input_tokens` and `usage.output_tokens` of an answer body.
pub fn usage(headers: &Headers, body: &[u8]) -> Usage {
    reported(headers, body).unwrap_or_default()
}

/// The tokens the answer reports, `None` where the body has no usage block.
pub fn reported(headers: &Headers, body: &[u8]) -> Option<Usage> {
    let object = readable(headers, body).and_then(|json| extract_json_object(json, "usage"))?;
    let count =
        |key| extract_json_number(object, key).map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX));
    Some(Usage {
        input: count("input_tokens"),
        output: count("output_tokens"),
    })
}

/// What one organising request cost: a 2xx answer with a usage
/// block, the tokens it reports; a 2xx without one, the tokens of the sent and the received text
/// estimated by `P_COST_CHARS`, apart from the reported ones; any other status was not served
/// and costs nothing. `sent` and `received` are the bodies.
pub fn request_usage(status: u16, headers: &Headers, sent: &[u8], received: &[u8]) -> CostUsage {
    if !(200..300).contains(&status) {
        return CostUsage::ZERO;
    }
    match reported(headers, received) {
        Some(tokens) => CostUsage::tokens(u64::from(tokens.input), u64::from(tokens.output)),
        None => CostUsage::tokens_est(
            estimate_tokens(body_chars(sent)),
            estimate_tokens(body_chars(received)),
        ),
    }
}

/// A request that timed out, or whose connection broke, after its whole body was sent: the sent
/// text is estimated as input, there is no output. Nothing before that.
pub fn unanswered_usage(sent: &[u8], whole_body_sent: bool) -> CostUsage {
    if whole_body_sent {
        CostUsage::tokens_est(estimate_tokens(body_chars(sent)), 0)
    } else {
        CostUsage::ZERO
    }
}

/// Classifies one answer of `POST /v1/responses`, reading a 2xx body as the round's type `T`.
pub fn classify<T: DeserializeOwned>(status: u16, headers: &Headers, body: &[u8]) -> OrgOutcome<T> {
    if (200..300).contains(&status) {
        return success(status, headers, body);
    }
    if status == 400 && rejects_schema(headers, body) {
        return OrgOutcome::SchemaRejected;
    }
    match classify_transcription(status, headers, body) {
        Outcome::Transient(t) => OrgOutcome::Transient(t),
        Outcome::ServiceProblem(problem) => OrgOutcome::ServiceProblem(problem),
        Outcome::MemoPermanent(Reason::TooLarge) => OrgOutcome::MemoPermanent(OrgReason::TooLong),
        Outcome::MemoPermanent(_) => OrgOutcome::MemoPermanent(OrgReason::BadAnswer),
        // The transcription's table reads a 2xx only; these cannot come from another status.
        Outcome::Text(_) | Outcome::NoSpeech => bad_answer(status),
    }
}

fn bad_answer<T>(status: u16) -> OrgOutcome<T> {
    OrgOutcome::Transient(Transient::http(status, None))
}

/// A 400 whose `error.code` is `invalid_json_schema`.
fn rejects_schema(headers: &Headers, body: &[u8]) -> bool {
    readable(headers, body)
        .and_then(|json| extract_json_object(json, "error"))
        .and_then(|error| extract_json_string(error, "code"))
        .is_some_and(|code| code == "invalid_json_schema")
}

fn readable<'a>(headers: &Headers, body: &'a [u8]) -> Option<&'a str> {
    let whole = !headers.truncated && body.len() as u64 <= K_ORG_ANSWER_MAX.get();
    whole.then(|| std::str::from_utf8(body).ok()).flatten()
}

#[derive(Deserialize)]
struct Envelope {
    status: Option<String>,
    incomplete_details: Option<IncompleteDetails>,
    #[serde(default)]
    output: Vec<Item>,
}

#[derive(Deserialize)]
struct IncompleteDetails {
    reason: Option<String>,
}

#[derive(Deserialize)]
struct Item {
    #[serde(default)]
    content: Vec<Part>,
}

#[derive(Deserialize)]
struct Part {
    #[serde(rename = "type", default)]
    kind: String,
    text: Option<String>,
}

fn cut_at_the_limit(envelope: &Envelope) -> bool {
    envelope
        .incomplete_details
        .as_ref()
        .and_then(|details| details.reason.as_deref())
        == Some("max_output_tokens")
}

fn success<T: DeserializeOwned>(status: u16, headers: &Headers, body: &[u8]) -> OrgOutcome<T> {
    let Some(json) = readable(headers, body) else {
        return bad_answer(status);
    };
    let Ok(envelope) = serde_json::from_str::<Envelope>(json) else {
        return bad_answer(status);
    };
    if envelope.status.as_deref() != Some("completed") {
        return match envelope.status.as_deref() {
            Some("incomplete") if cut_at_the_limit(&envelope) => OrgOutcome::Incomplete,
            _ => bad_answer(status),
        };
    }
    let mut text = String::new();
    for part in envelope.output.iter().flat_map(|item| &item.content) {
        match part.kind.as_str() {
            "refusal" => return OrgOutcome::MemoPermanent(OrgReason::Refused),
            "output_text" => text.push_str(part.text.as_deref().unwrap_or_default()),
            _ => {}
        }
    }
    match serde_json::from_str::<T>(&text) {
        Ok(answer) => OrgOutcome::Answer(answer),
        Err(_) => bad_answer(status),
    }
}

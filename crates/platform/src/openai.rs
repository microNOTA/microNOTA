// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The OpenAI transcription service behind the [`Service`] trait.
//!
//! [`OpenAi::transcribe`] streams one part of a recording as a multipart `POST` through
//! [`https::Client::post_stream`] (head, the part's samples encoded in the request's format, tail:
//! `nota_core::transcribe::request::BodyStream`) and classifies the answer with
//! `nota_core::transcribe::answer`. A network failure is not an answer: it comes back as the
//! client's [`Error`], and the session decides (tries, waits). The key lives in a
//! `Secret`, reaches the `Authorization` header and nothing else; the only line logged is
//! [`AnswerLine`], made of numbers and fixed words.
//!
//! The connection of a successful request is kept for the next one. The real service
//! may have closed it meanwhile, so a request that fails on a kept connection before any audio
//! has been written is repeated once on a fresh one; that repeat is not a try of the memo.
//!
//! [`Organise`] sits
//! beside it: one JSON `POST /v1/responses` with the same key, client and repeat rule, answered
//! as the round's `OrgReply`. Its only log line is [`OrgLine`].

use std::fmt;

use nota_core::app::OrgReply;
#[cfg(feature = "fieldlog")]
use nota_core::fieldlog::{HeapAt, Live};
use nota_core::organise::answer::{
    classify as classify_org, request_usage as org_usage, unanswered_usage as org_unanswered,
    usage, Usage,
};
use nota_core::organise::rounds::Wire;
use nota_core::params::{K_ORG_PATH, K_TX_CHUNK, K_TX_STALL, P_TX_TIMEOUT};
use nota_core::recording::RecordingId;
use nota_core::settings::Secret;
use nota_core::transcribe::answer::{
    classify, classify_key, request_usage as tx_usage, unanswered_usage as tx_unanswered, Headers,
    KeyOutcome, Outcome,
};
use nota_core::transcribe::request::{
    authorization, BodyStream, KeyCheck, PartSource, Request, SourceFailed as PartFailed,
};
use nota_core::usage::Usage as Cost;
use nota_core::{Clock, Millis};

use crate::clock::UptimeClock;
use crate::https::{BodySource, Client, Control, Error, Kind, Response, SourceFailed};

/// What a request came to and what it cost: the answer, or the client's failure,
/// and the usage to count either way. A request that was not served costs nothing; one that timed
/// out once its whole body was sent is counted as an estimate.
#[derive(Debug)]
pub struct Served<T> {
    pub result: Result<T, Error>,
    pub usage: Cost,
}

/// A transcription provider: the `tx` thread owns one and asks it for one request at a
/// time.
pub trait Service {
    /// Sends the part of `memo` that `request` describes, read from `source` (rewound for a
    /// repeat), and classifies the answer. `progress(sent, total)` counts the bytes of the whole
    /// body and may stop the request ([`Control::Cancel`]).
    fn transcribe(
        &mut self,
        memo: RecordingId,
        source: &mut dyn PartSource,
        request: &Request,
        progress: &mut dyn FnMut(u64, u64) -> Control,
    ) -> Served<Outcome>;

    /// The free key check.
    fn check_key(&mut self) -> Result<KeyOutcome, Error>;

    /// Drops the connection.
    fn close(&mut self);
}

pub struct OpenAi {
    key: Secret<String>,
    base_url: String,
    client: Client,
}

impl OpenAi {
    /// `base_url` is `https://api.openai.com`, or the LAN fake's address in device tests.
    pub fn new(key: Secret<String>, base_url: &str, client: Client) -> OpenAi {
        OpenAi {
            key,
            base_url: base_url.trim_end_matches('/').to_string(),
            client,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    fn post(
        &mut self,
        url: &str,
        headers: &[(&str, &str)],
        stream: &mut BodyStream,
        source: &mut dyn PartSource,
        progress: &mut dyn FnMut(u64, u64) -> Control,
    ) -> Attempt {
        let deadline = UptimeClock.now().saturating_add(P_TX_TIMEOUT);
        let length = stream.content_length();
        let mut feed = Feed { stream, source };
        send(
            &mut self.client,
            Target {
                url,
                headers,
                length,
                deadline,
            },
            &mut feed,
            progress,
        )
    }
}

/// The field log's heap steps around a request: one at the begin, one when the
/// request is over by any road, and the live flag between them.
#[cfg(feature = "fieldlog")]
struct Tap {
    live: Live,
    end: HeapAt,
}

#[cfg(feature = "fieldlog")]
impl Tap {
    fn begin(live: Live, begin: HeapAt, end: HeapAt) -> Tap {
        crate::fieldlog::live(live, true);
        crate::fieldlog::heap_step(begin, None);
        Tap { live, end }
    }
}

#[cfg(feature = "fieldlog")]
impl Drop for Tap {
    fn drop(&mut self) {
        crate::fieldlog::live(self.live, false);
        crate::fieldlog::heap_step(self.end, None);
    }
}

/// Where a request goes and how long it may take.
struct Target<'a> {
    url: &'a str,
    headers: &'a [(&'a str, &'a str)],
    length: u64,
    deadline: Millis,
}

/// One `POST` with its timing marks, for both services.
fn send(
    client: &mut Client,
    to: Target<'_>,
    body: &mut dyn BodySource,
    progress: &mut dyn FnMut(u64, u64) -> Control,
) -> Attempt {
    let mut marks = Marks::new();
    let mut sent = 0;
    let result = client.post_stream(
        to.url,
        to.headers,
        to.length,
        body,
        to.deadline,
        &mut |done, total| {
            sent = done;
            marks.note(done, total);
            progress(done, total)
        },
    );
    marks.answered = Some(UptimeClock.now());
    Attempt {
        result,
        sent,
        length: to.length,
        marks,
    }
}

impl Service for OpenAi {
    fn transcribe(
        &mut self,
        memo: RecordingId,
        source: &mut dyn PartSource,
        request: &Request,
        progress: &mut dyn FnMut(u64, u64) -> Control,
    ) -> Served<Outcome> {
        #[cfg(feature = "fieldlog")]
        let _tap = Tap::begin(Live::Tx, HeapAt::TxBegin, HeapAt::TxEnd);
        let url = self.url(request.path());
        let auth = authorization(self.key.expose());
        let content_type = request.content_type();
        let headers = [
            ("Authorization", auth.as_str()),
            ("Content-Type", content_type.as_str()),
        ];
        let mut stream = BodyStream::new(request);
        let mut kept = self.client.is_kept();
        let attempt = loop {
            let attempt = self.post(&url, &headers, &mut stream, source, progress);
            let unwritten = attempt.sent <= stream.head_len();
            if kept && unwritten && attempt.went_stale() {
                kept = false;
                if stream.restart(source).is_err() {
                    return Served {
                        result: Err(Error::Source),
                        usage: Cost::ZERO,
                    };
                }
                continue;
            }
            break attempt;
        };
        let result = attempt.result.as_ref().map_err(|e| *e).map(answer);
        let class = match &result {
            Ok(outcome) => outcome.class(),
            Err(error) => error_class(error),
        };
        log_answer(
            self.key.expose(),
            &AnswerLine {
                memo,
                class,
                bytes: attempt.sent,
                total: attempt.length,
                times: attempt.marks.times(),
                #[cfg(feature = "fieldlog-content")]
                err: failure_text(&attempt.result),
            },
        );
        let part_secs = request.part().seconds();
        let usage = match &attempt.result {
            Ok(response) => {
                let headers = Headers {
                    retry_after: response.retry_after,
                    truncated: response.truncated,
                };
                tx_usage(response.status, &headers, &response.body, part_secs)
            }
            Err(_) => tx_unanswered(part_secs, attempt.timed_out_after_sending()),
        };
        Served { result, usage }
    }

    fn check_key(&mut self) -> Result<KeyOutcome, Error> {
        let url = self.url(KeyCheck.path());
        let auth = authorization(self.key.expose());
        let headers = [("Authorization", auth.as_str())];
        let mut kept = self.client.is_kept();
        loop {
            // The check is a short request: the stall bound is also its whole time.
            let deadline = UptimeClock.now().saturating_add(K_TX_STALL);
            match self.client.get(&url, &headers, deadline) {
                Err(Error::Transient(kind)) if kept && is_stale(kind) => kept = false,
                other => return other.map(|response| classify_key(response.status)),
            }
        }
    }

    fn close(&mut self) {
        self.client.close();
    }
}

/// The organising provider: one JSON request at a time over its own
/// [`Client`]; the `org` thread owns one per request slot (`P_ORG_PARALLEL`).
pub struct Organise {
    key: Secret<String>,
    url: String,
    client: Client,
}

impl Organise {
    /// `base_url` is `https://api.openai.com`, or the LAN fake's address in device tests.
    pub fn new(key: Secret<String>, base_url: &str, client: Client) -> Organise {
        Organise {
            key,
            url: format!("{}{K_ORG_PATH}", base_url.trim_end_matches('/')),
            client,
        }
    }

    /// Posts `body` (the request of `job`'s round `round`, read as `wire`) and classifies the
    /// answer as that round's type. `deadline` bounds the whole request, a repeat included. A
    /// network failure is the client's [`Error`], not a reply: the session decides what follows.
    /// A request that fails on a kept connection before its whole body was written
    /// is repeated once on a fresh one: the server cannot have acted on half a request, and that
    /// repeat is not a try of the memo.
    pub fn respond(
        &mut self,
        job: RecordingId,
        round: u8,
        wire: Wire,
        body: &[u8],
        deadline: Millis,
    ) -> Served<OrgReply> {
        #[cfg(feature = "fieldlog")]
        let _tap = Tap::begin(Live::Org, HeapAt::OrgBegin, HeapAt::OrgEnd);
        let auth = authorization(self.key.expose());
        let headers = [
            ("Authorization", auth.as_str()),
            ("Content-Type", "application/json"),
        ];
        let length = body.len() as u64;
        let mut kept = self.client.is_kept();
        let attempt = loop {
            let target = Target {
                url: &self.url,
                headers: &headers,
                length,
                deadline,
            };
            let attempt = send(
                &mut self.client,
                target,
                &mut Pieces { body, at: 0 },
                &mut |_, _| Control::Continue,
            );
            if kept && attempt.went_stale() && attempt.sent < length {
                kept = false;
                continue;
            }
            break attempt;
        };
        let reply = attempt.result.as_ref().map_err(|e| *e).map(|response| {
            let headers = Headers {
                retry_after: response.retry_after,
                truncated: response.truncated,
            };
            let counted = usage(&headers, &response.body);
            (
                reply_of(wire, response.status, &headers, &response.body),
                counted,
            )
        });
        let class = match &reply {
            Ok((reply, _)) => reply_class(reply),
            Err(error) => error_class(error),
        };
        log_org(
            self.key.expose(),
            &OrgLine {
                job,
                round,
                class,
                bytes: attempt.sent,
                total: attempt.length,
                times: attempt.marks.times(),
                tokens: reply
                    .as_ref()
                    .map_or_else(|_| Usage::default(), |(_, u)| *u),
                #[cfg(feature = "fieldlog-content")]
                err: failure_text(&attempt.result),
            },
        );
        let usage = match &attempt.result {
            Ok(response) => {
                let headers = Headers {
                    retry_after: response.retry_after,
                    truncated: response.truncated,
                };
                org_usage(response.status, &headers, body, &response.body)
            }
            Err(_) => org_unanswered(body, attempt.timed_out_after_sending()),
        };
        Served {
            result: reply.map(|(reply, _)| reply),
            usage,
        }
    }

    /// Drops the connection.
    pub fn close(&mut self) {
        self.client.close();
    }
}

fn reply_of(wire: Wire, status: u16, headers: &Headers, body: &[u8]) -> OrgReply {
    match wire {
        Wire::Round1 => OrgReply::Round1(classify_org(status, headers, body)),
        Wire::FollowUp => OrgReply::FollowUp(classify_org(status, headers, body)),
        Wire::Answer => OrgReply::Answer(classify_org(status, headers, body)),
    }
}

fn reply_class(reply: &OrgReply) -> &'static str {
    match reply {
        OrgReply::Round1(outcome) => outcome.class(),
        OrgReply::FollowUp(outcome) => outcome.class(),
        OrgReply::Answer(outcome) => outcome.class(),
    }
}

/// A request body handed to the client in pieces of at most `K_TX_CHUNK` bytes.
pub(crate) struct Pieces<'b> {
    pub(crate) body: &'b [u8],
    pub(crate) at: usize,
}

impl BodySource for Pieces<'_> {
    fn next_piece(&mut self) -> Result<Option<&[u8]>, SourceFailed> {
        let body = self.body;
        if self.at >= body.len() {
            return Ok(None);
        }
        let chunk = usize::try_from(K_TX_CHUNK.get()).unwrap_or(usize::MAX);
        let end = body.len().min(self.at.saturating_add(chunk));
        let piece = &body[self.at..end];
        self.at = end;
        Ok(Some(piece))
    }
}

/// The message of a failed request's answer, for the field log's content switch.
#[cfg(feature = "fieldlog-content")]
fn failure_text<E>(result: &Result<Response, E>) -> Option<String> {
    let response = result.as_ref().ok()?;
    nota_core::fieldlog::content::error_text(response.status, &response.body)
}

fn answer(response: &Response) -> Outcome {
    let headers = Headers {
        retry_after: response.retry_after,
        truncated: response.truncated,
    };
    classify(response.status, &headers, &response.body)
}

/// The failures a connection that the server closed meanwhile can cause.
pub(crate) fn is_stale(kind: Kind) -> bool {
    matches!(kind, Kind::Lost | Kind::Tls | Kind::Connect)
}

/// The body of one request as the HTTPS client takes it.
struct Feed<'s> {
    stream: &'s mut BodyStream,
    source: &'s mut dyn PartSource,
}

impl BodySource for Feed<'_> {
    fn next_piece(&mut self) -> Result<Option<&[u8]>, SourceFailed> {
        self.stream
            .next(&mut *self.source)
            .map_err(|PartFailed| SourceFailed)
    }
}

/// How one request went.
struct Attempt {
    result: Result<Response, Error>,
    /// Bytes of the body written when it ended.
    sent: u64,
    length: u64,
    marks: Marks,
}

impl Attempt {
    fn went_stale(&self) -> bool {
        matches!(&self.result, Err(Error::Transient(kind)) if is_stale(*kind))
    }

    /// The whole body was written and the answer never came in time: the service may have
    /// served the request, so it is counted.
    fn timed_out_after_sending(&self) -> bool {
        matches!(&self.result, Err(Error::Transient(Kind::Timeout))) && self.sent >= self.length
    }
}

/// When the request began, when its first piece (the head, after connect and handshake) and its
/// last piece were written, and when the answer was in.
struct Marks {
    start: Millis,
    first: Option<Millis>,
    last: Option<Millis>,
    answered: Option<Millis>,
}

impl Marks {
    fn new() -> Marks {
        Marks {
            start: UptimeClock.now(),
            first: None,
            last: None,
            answered: None,
        }
    }

    fn note(&mut self, done: u64, total: u64) {
        let now = UptimeClock.now();
        self.first.get_or_insert(now);
        if done == total {
            self.last = Some(now);
        }
    }

    fn times(&self) -> Times {
        let span = |from: Option<Millis>, to: Option<Millis>| match (from, to) {
            (Some(from), Some(to)) => to.saturating_since(from).get(),
            _ => 0,
        };
        Times {
            tls_ms: span(Some(self.start), self.first),
            upload_ms: span(self.first, self.last),
            wait_ms: span(self.last, self.answered),
        }
    }
}

struct Times {
    tls_ms: u64,
    upload_ms: u64,
    wait_ms: u64,
}

fn error_class(error: &Error) -> &'static str {
    match error {
        Error::Transient(Kind::Dns) => "net-dns",
        Error::Transient(Kind::Connect) => "net-connect",
        Error::Transient(Kind::Tls) => "net-tls",
        Error::Transient(Kind::CertTime) => "net-cert-time",
        Error::Transient(Kind::CertVerify) => "net-cert",
        Error::Transient(Kind::Timeout) => "net-timeout",
        Error::Transient(Kind::Lost) => "net-lost",
        Error::Transient(Kind::NoMemory) => "net-no-memory",
        Error::Source => "source",
        Error::Cancelled => "cancelled",
        Error::Url => "url",
    }
}

/// The one line the service logs (`trace`): the memo's number, a fixed class word, byte counts
/// and milliseconds. Nothing of the key, the text or a reason.
struct AnswerLine {
    memo: RecordingId,
    class: &'static str,
    bytes: u64,
    total: u64,
    times: Times,
    /// The service's message of a failed request, for the field log's content switch.
    #[cfg(feature = "fieldlog-content")]
    err: Option<String>,
}

impl fmt::Display for AnswerLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Answer id={} class={} bytes={}/{} tls_ms={} upload_ms={} wait_ms={}",
            self.memo.number(),
            self.class,
            self.bytes,
            self.total,
            self.times.tls_ms,
            self.times.upload_ms,
            self.times.wait_ms,
        )
    }
}

/// Longest line [`AnswerLine`] can make: a line that is longer or not plain ASCII carries
/// something it should not.
const ANSWER_LINE_MAX: usize = 120;

fn log_answer(key: &str, line: &AnswerLine) {
    #[cfg(feature = "fieldlog")]
    crate::fieldlog::record(nota_core::fieldlog::Record::Tx {
        bytes: u32::try_from(line.bytes).unwrap_or(u32::MAX),
        ms: u32::try_from(line.times.tls_ms + line.times.upload_ms + line.times.wait_ms)
            .unwrap_or(u32::MAX),
        class: line.class,
        #[cfg(feature = "fieldlog-content")]
        err: line.err.clone(),
        up_ms: crate::fieldlog::up_ms(),
    });
    if !wanted() {
        return;
    }
    let text = line.to_string();
    debug_assert!(key.is_empty() || !text.contains(key));
    debug_assert!(text.is_ascii() && text.len() <= ANSWER_LINE_MAX);
    emit(&text);
}

/// The one line [`Organise`] logs: the memo's number, the round, a fixed
/// class word, byte counts, milliseconds and the service's token counts. Nothing of the key, the
/// transcript, a title, a name or a question.
struct OrgLine {
    job: RecordingId,
    round: u8,
    class: &'static str,
    bytes: u64,
    total: u64,
    times: Times,
    tokens: Usage,
    /// The service's message of a failed request, for the field log's content switch.
    #[cfg(feature = "fieldlog-content")]
    err: Option<String>,
}

impl fmt::Display for OrgLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Org job={} round={} class={} bytes={}/{} tls_ms={} wait_ms={} tokens_in={} tokens_out={}",
            self.job.number(),
            self.round,
            self.class,
            self.bytes,
            self.total,
            self.times.tls_ms,
            self.times.wait_ms,
            self.tokens.input,
            self.tokens.output,
        )
    }
}

/// Longest line [`OrgLine`] can make (every number at its widest is about 190 characters).
const ORG_LINE_MAX: usize = 256;

fn log_org(key: &str, line: &OrgLine) {
    #[cfg(feature = "fieldlog")]
    crate::fieldlog::record(nota_core::fieldlog::Record::Org {
        round: line.round,
        ms: u32::try_from(line.times.tls_ms + line.times.wait_ms).unwrap_or(u32::MAX),
        class: line.class,
        tokens_in: line.tokens.input,
        tokens_out: line.tokens.output,
        #[cfg(feature = "fieldlog-content")]
        err: line.err.clone(),
        up_ms: crate::fieldlog::up_ms(),
    });
    if !wanted() {
        return;
    }
    let text = line.to_string();
    debug_assert!(key.is_empty() || !text.contains(key));
    debug_assert!(text.is_ascii() && text.len() <= ORG_LINE_MAX);
    emit(&text);
}

/// Whether a service line is made at all: debug builds always (so the assertions run), a release
/// build only with the `trace` feature.
pub(crate) fn wanted() -> bool {
    cfg!(debug_assertions) || cfg!(feature = "trace") || log::log_enabled!(log::Level::Trace)
}

/// The `trace` feature (the firmware's) shows the lines at `info`, because release builds drop
/// `trace` and `debug` (`release_max_level_info`); without it they are `trace` lines.
pub(crate) fn emit(text: &str) {
    if cfg!(feature = "trace") {
        log::info!("{text}");
    } else {
        log::trace!("{text}");
    }
}

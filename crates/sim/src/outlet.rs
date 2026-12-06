// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The user's n8n of the simulation [`FakeOutlet`] answers the outlet's requests the way
//! [`crate::FakeService`] answers the `tx` thread's, from a script per kind of request.
//!
//! A script is a queue of [`Reply`] per [`Slot`] (deliveries, pulls, tests, and the audio of one
//! memo), one for every request made to it (a retry is another request). A request nobody
//! scripted gets [`Said::Ok`]. The answer is what the client would see, so that the executor's
//! `outlet::answer::classify` reads it as it reads the real thing: an [`Http`] answer
//! (status, `Retry-After`, whether the client cut the body at `K_OUT_ANSWER_MAX`, the body) or a
//! [`Transport`] failure (no answer at all). Time costs what it costs on the wire: the body's
//! bytes at `upload_rate`, then `think_time`; a [`Said::Hang`] never answers and the thread's
//! timeout (`P_OUT_TIMEOUT`) ends the request.
//!
//! Every request is kept in [`FakeOutlet::requests`] with the body as the device built it, its
//! envelope decoded with `nota_core::outlet::wire`, and whether the server got it (a failure
//! before the connection was up never did; a dropped answer did), so a scenario checks what was
//! sent and what was sent twice.
//!
//! [`TlsClients`] counts the TLS clients open at once in the [`crate::World`]: the transcription
//! and organising clients may be open together, the outlet's never beside either.
//!
//! `World.outlet` is a `FakeOutlet`, `World.tls` its `TlsClients`.

use std::collections::{BTreeMap, VecDeque};

pub use nota_core::outlet::answer::Transport;
use nota_core::outlet::answer::{
    classify, classify_audio, classify_failure, Answer as AnswerClass, Headers,
};
use nota_core::outlet::audio::deadline_after;
use nota_core::outlet::wire::{
    AudioMeta, CommandBatch, Envelope, EventKind, Gap, Operation, Outgoing, PullAnswer, RequestKind,
};
use nota_core::params::{K_OUT_ANSWER_MAX, P_OUT_TIMEOUT};
use nota_core::{Millis, RecordingId};

/// Which script a request belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slot {
    Delivery,
    Pull,
    Test,
    /// The recording of one memo.
    Audio(RecordingId),
}

/// A request that never reached the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Dns,
    Connect,
    /// The handshake broke off.
    Tls,
    /// The server's certificate does not verify.
    Certificate,
}

/// The answer as the client hands it to the classifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Http {
    pub status: u16,
    /// `Retry-After` when it is a number of seconds.
    pub retry_after: Option<u32>,
    /// The body was longer than `K_OUT_ANSWER_MAX` and the client cut it.
    pub truncated: bool,
    pub body: Vec<u8>,
}

impl Http {
    fn headers(&self) -> Headers {
        Headers {
            retry_after: self.retry_after,
            truncated: self.truncated,
        }
    }

    pub fn new(status: u16, body: &[u8]) -> Http {
        Http {
            status,
            retry_after: None,
            truncated: false,
            body: body.to_vec(),
        }
    }
}

/// What a request got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Http(Http),
    Failed(Transport),
}

impl Outcome {
    /// The class of a delivery, pull or test request's answer, as the executor reads it.
    pub fn classified(&self) -> AnswerClass {
        match self {
            Outcome::Http(http) => classify(http.status, &http.headers(), &http.body),
            Outcome::Failed(failure) => classify_failure(*failure),
        }
    }

    /// The class of an audio request's answer: the body is not read.
    pub fn classified_audio(&self) -> AnswerClass {
        match self {
            Outcome::Http(http) => classify_audio(http.status, &http.headers()),
            Outcome::Failed(failure) => classify_failure(*failure),
        }
    }
}

/// What the outlet says to one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    /// `200` and a plain acknowledgement (`{"ok":true}`): delivered, no commands.
    Ok,
    /// `200` with commands (`{"format":1,"commands":{…}}`): delivered, and a batch to apply.
    Commands(CommandBatch),
    /// This status with an empty body (`401`, `404`, `413`, `500`, ...).
    Status(u16),
    /// This status with `Retry-After: secs` (`429`, `503`).
    RetryAfter { status: u16, secs: u32 },
    /// Whatever the test wants the client to see.
    Http(Http),
    /// `200` whose body is longer than `K_OUT_ANSWER_MAX`: the client cuts it.
    Oversized,
    /// `200` that holds `commands` and they are not a batch (it fails the batch's shape).
    BadShape,
    /// The request never reached the server.
    Fail(Failure),
    /// The server got and kept the request (so the commands and events were taken) but the
    /// answer is lost: the connection drops.
    Dropped,
    /// The server got the request and never answers: the thread's timeout ends it.
    Hang,
}

impl Said {
    /// This answer after `delay` instead of the outlet's `think_time`.
    pub fn after(self, delay: Millis) -> Reply {
        Reply {
            said: self,
            after: Some(delay),
        }
    }

    /// Whether the server had the request when the answer came.
    fn received(&self) -> bool {
        !matches!(self, Said::Fail(_))
    }
}

/// One scripted answer and, where it differs from the outlet's `think_time`, its delay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub said: Said,
    pub after: Option<Millis>,
}

impl From<Said> for Reply {
    fn from(said: Said) -> Reply {
        Reply { said, after: None }
    }
}

impl From<CommandBatch> for Reply {
    fn from(batch: CommandBatch) -> Reply {
        Said::Commands(batch).into()
    }
}

/// What the device sends: a JSON body, or an audio request (the `meta` part and the WAV's size).
#[derive(Debug, Clone, Copy)]
pub enum Sent<'a> {
    Json(&'a [u8]),
    Audio { meta: &'a [u8], bytes: u64 },
}

/// The audio request as the server read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioSeen {
    pub memo: RecordingId,
    /// The id of the memo's `memo.recorded` event.
    pub event: String,
    pub length_s: u32,
    /// The size of the `audio` part.
    pub bytes: u64,
}

/// One request the outlet saw.
#[derive(Debug, Clone)]
pub struct Seen {
    pub at: Millis,
    pub slot: Slot,
    /// The server got it (false: a [`Failure`] before the connection was up).
    pub received: bool,
    /// The JSON body as the device built it (the `meta` part of an audio request).
    pub body: String,
    /// The bytes on the wire (the body's, or the audio part's).
    pub bytes: u64,
    /// The body read as an [`Envelope`]; `None` for audio and for a body that is none.
    pub envelope: Option<Envelope>,
    pub audio: Option<AudioSeen>,
    pub outcome: Outcome,
}

impl Seen {
    /// `delivery`, `pull` or `test` (`None` for audio and for a body that is no envelope).
    pub fn kind(&self) -> Option<RequestKind> {
        self.envelope.as_ref().map(|e| e.kind)
    }

    /// The ids of the events in the request, in order.
    pub fn event_ids(&self) -> Vec<&str> {
        self.entries()
            .filter_map(|o| match o {
                Outgoing::Event(e) => Some(e.id.as_str()),
                _ => None,
            })
            .collect()
    }

    /// The kind and operation of the events in the request, in order.
    pub fn kinds(&self) -> Vec<(EventKind, Option<Operation>)> {
        self.entries()
            .filter_map(|o| match o {
                Outgoing::Event(e) => Some((e.kind, e.op)),
                _ => None,
            })
            .collect()
    }

    /// The gap records in the request.
    pub fn gaps(&self) -> Vec<&Gap> {
        self.entries()
            .filter_map(|o| match o {
                Outgoing::Gap(g) => Some(g),
                _ => None,
            })
            .collect()
    }

    /// The batch ids of the `command.result` records in the request.
    pub fn result_batches(&self) -> Vec<&str> {
        self.entries()
            .filter_map(|o| match o {
                Outgoing::Results(r) => Some(r.batch.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Whether the request asks for commands (`pull` is not null).
    pub fn asks_pull(&self) -> bool {
        self.envelope.as_ref().is_some_and(|e| e.pull.is_some())
    }

    /// The batch the request says it applied last (`pull.after`).
    pub fn pull_after(&self) -> Option<&str> {
        self.envelope.as_ref()?.pull.as_ref()?.after.as_deref()
    }

    /// Whether `text` appears in the body as the device wrote it.
    pub fn contains(&self, text: &str) -> bool {
        self.body.contains(text)
    }

    fn entries(&self) -> impl Iterator<Item = &Outgoing> {
        self.envelope.iter().flat_map(|e| e.events.iter())
    }
}

/// What the outlet does with one request: the answer and the time it takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub after: Millis,
    pub outcome: Outcome,
}

/// The fake outlet.
#[derive(Debug, Clone)]
pub struct FakeOutlet {
    scripts: BTreeMap<Slot, VecDeque<Reply>>,
    seen: Vec<Seen>,
    /// Bytes per second on the wire.
    pub upload_rate: u64,
    /// From the last byte to the answer.
    pub think_time: Millis,
    /// How long a [`Failure`] takes to show.
    pub failure_time: Millis,
}

impl Default for FakeOutlet {
    fn default() -> FakeOutlet {
        FakeOutlet {
            scripts: BTreeMap::new(),
            seen: Vec::new(),
            upload_rate: 200_000,
            think_time: Millis::new(400),
            failure_time: Millis::new(300),
        }
    }
}

impl FakeOutlet {
    pub fn new() -> FakeOutlet {
        FakeOutlet::default()
    }

    /// The next requests of `slot` are answered with these, in order.
    pub fn script<R: Into<Reply>>(&mut self, slot: Slot, replies: impl IntoIterator<Item = R>) {
        self.scripts
            .entry(slot)
            .or_default()
            .extend(replies.into_iter().map(Into::into));
    }

    /// Every request so far, in order.
    pub fn requests(&self) -> &[Seen] {
        &self.seen
    }

    /// The requests of one slot, in order.
    pub fn requests_of(&self, slot: Slot) -> Vec<&Seen> {
        self.seen.iter().filter(|r| r.slot == slot).collect()
    }

    /// The ids of the events of every request the server got, in order (an id sent again after a
    /// lost answer appears twice).
    pub fn event_ids(&self) -> Vec<&str> {
        self.seen
            .iter()
            .filter(|r| r.received)
            .flat_map(Seen::event_ids)
            .collect()
    }

    /// The kind and operation of every event the server got, in order (a resend shows twice).
    pub fn event_kinds(&self) -> Vec<(EventKind, Option<Operation>)> {
        self.seen
            .iter()
            .filter(|r| r.received)
            .flat_map(Seen::kinds)
            .collect()
    }

    /// The audio requests the server got, in order.
    pub fn audio(&self) -> Vec<&AudioSeen> {
        self.seen
            .iter()
            .filter(|r| r.received)
            .filter_map(|r| r.audio.as_ref())
            .collect()
    }

    /// Scripted answers nobody asked for (a scenario that expects every one to be used).
    pub fn unused(&self) -> usize {
        self.scripts.values().map(VecDeque::len).sum()
    }

    /// The answer to a request made at `now`, and its delay.
    pub fn command(&mut self, now: Millis, sent: Sent<'_>) -> Answer {
        let timeout = match sent {
            Sent::Json(_) => P_OUT_TIMEOUT,
            Sent::Audio { bytes, .. } => deadline_after(bytes),
        };
        let (slot, body, bytes, envelope, audio) = read(sent);
        let reply = self
            .scripts
            .get_mut(&slot)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| Said::Ok.into());
        let (after, outcome) = self.reply_to(&reply, bytes, timeout);
        self.seen.push(Seen {
            at: now,
            slot,
            received: reply.said.received(),
            body,
            bytes,
            envelope,
            audio,
            outcome: outcome.clone(),
        });
        Answer { after, outcome }
    }

    fn reply_to(&self, reply: &Reply, bytes: u64, timeout: Millis) -> (Millis, Outcome) {
        let upload = Millis::new(bytes.saturating_mul(1000) / self.upload_rate.max(1));
        let answered = upload
            .saturating_add(reply.after.unwrap_or(self.think_time))
            .max(Millis::new(1));
        let failed = |t| (self.failure_time, Outcome::Failed(t));
        match &reply.said {
            Said::Fail(Failure::Dns) => failed(Transport::Dns),
            Said::Fail(Failure::Connect) => failed(Transport::Connect),
            Said::Fail(Failure::Tls) => failed(Transport::Tls {
                verify_failed: false,
            }),
            Said::Fail(Failure::Certificate) => failed(Transport::Tls {
                verify_failed: true,
            }),
            Said::Hang => (timeout, Outcome::Failed(Transport::Timeout)),
            Said::Dropped => (answered, Outcome::Failed(Transport::Lost)),
            said => (answered, Outcome::Http(http_of(said))),
        }
    }
}

/// The slot, body, size, envelope and audio of what was sent.
fn read(sent: Sent<'_>) -> (Slot, String, u64, Option<Envelope>, Option<AudioSeen>) {
    match sent {
        Sent::Json(body) => {
            let envelope = serde_json::from_slice::<Envelope>(body).ok();
            let slot = match envelope.as_ref().map(|e| e.kind) {
                Some(RequestKind::Pull) => Slot::Pull,
                Some(RequestKind::Test) => Slot::Test,
                Some(RequestKind::Delivery) | None => Slot::Delivery,
            };
            let text = String::from_utf8_lossy(body).into_owned();
            (slot, text, body.len() as u64, envelope, None)
        }
        Sent::Audio { meta, bytes } => {
            let parsed = serde_json::from_slice::<AudioMeta>(meta).ok();
            let id = parsed
                .as_ref()
                .and_then(|m| RecordingId::parse_with_extension(&format!("{}.WAV", m.memo), "WAV"));
            let audio = parsed.zip(id).map(|(m, memo)| AudioSeen {
                memo,
                event: m.event,
                length_s: m.length_s,
                bytes,
            });
            let slot = id.map_or(Slot::Delivery, Slot::Audio);
            (
                slot,
                String::from_utf8_lossy(meta).into_owned(),
                bytes,
                None,
                audio,
            )
        }
    }
}

fn http_of(said: &Said) -> Http {
    match said {
        Said::Ok => Http::new(200, br#"{"ok":true}"#),
        Said::Commands(batch) => {
            let body = serde_json::to_vec(&PullAnswer::new(batch.clone())).unwrap_or_default();
            Http::new(200, &body)
        }
        Said::Status(status) => Http::new(*status, b""),
        Said::RetryAfter { status, secs } => Http {
            retry_after: Some(*secs),
            ..Http::new(*status, b"")
        },
        Said::Http(http) => http.clone(),
        Said::Oversized => Http {
            truncated: true,
            ..Http::new(200, &oversized_body())
        },
        Said::BadShape => Http::new(200, br#"{"format":1,"commands":"not a batch"}"#),
        Said::Fail(_) | Said::Dropped | Said::Hang => Http::new(0, b""),
    }
}

fn answer_cap() -> usize {
    usize::try_from(K_OUT_ANSWER_MAX.get()).unwrap_or(usize::MAX)
}

/// `K_OUT_ANSWER_MAX` bytes of a JSON object that holds `commands` and is cut off.
fn oversized_body() -> Vec<u8> {
    let head = br#"{"format":1,"commands":{"batch":"b-big","items":["#;
    let mut body = head.to_vec();
    body.resize(answer_cap(), b' ');
    body
}

/// The TLS clients open at once in the [`crate::World`]: the `tx`, `org` and outlet clients each
/// [`open`](TlsClients::open) before the handshake and [`close`](TlsClients::close) when the
/// connection is dropped. The transcription and organising clients may be open together (the
/// organising session keeps both until it ends); the outlet's never may be open beside either
/// ([`beside_outlet`](TlsClients::beside_outlet)), nor the connectors' ([`beside_conn`](TlsClients::beside_conn)), and none may be open when
/// the radio stops ([`stopped_under`](TlsClients::stopped_under)).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TlsClients {
    open: u32,
    peak: u32,
    overlaps: u32,
    outlet: bool,
    beside_outlet: u32,
    /// The connectors' client is open.
    conn: bool,
    beside_conn: u32,
    stopped_under: u32,
}

impl TlsClients {
    /// A transcription or organising client opens.
    pub fn open(&mut self) {
        if self.outlet {
            self.beside_outlet += 1;
        }
        if self.conn {
            self.beside_conn += 1;
        }
        self.opened();
    }

    /// The connectors' client opens (the `tx` thread's, for a connection's turn).
    pub fn open_conn(&mut self) {
        if self.open > 0 {
            self.beside_conn += 1;
        }
        self.conn = true;
        self.opened();
    }

    pub fn close_conn(&mut self) {
        self.conn = false;
        self.close();
    }

    pub fn close(&mut self) {
        self.open = self.open.saturating_sub(1);
    }

    /// The outlet's client opens.
    pub fn open_outlet(&mut self) {
        if self.open > 0 {
            self.beside_outlet += 1;
        }
        if self.conn {
            self.beside_conn += 1;
        }
        self.outlet = true;
        self.opened();
    }

    pub fn close_outlet(&mut self) {
        self.outlet = false;
        self.close();
    }

    fn opened(&mut self) {
        self.open += 1;
        self.peak = self.peak.max(self.open);
        if self.open > 1 {
            self.overlaps += 1;
        }
    }

    /// The clients open now.
    pub fn now(&self) -> u32 {
        self.open
    }

    /// The most clients that were ever open at once.
    pub fn peak(&self) -> u32 {
        self.peak
    }

    /// How many times a client opened while another was open.
    pub fn overlaps(&self) -> u32 {
        self.overlaps
    }

    /// How many times the outlet's client was open beside another one (either opening first).
    pub fn beside_outlet(&self) -> u32 {
        self.beside_outlet
    }

    /// How many times the connectors' client was open beside another one (either opening first): never.
    pub fn beside_conn(&self) -> u32 {
        self.beside_conn
    }

    /// The radio is stopped: a client still open then closes its socket after the Wi-Fi netif is
    /// gone, which on the device frees a receive buffer through the freed netif.
    pub fn radio_stopped(&mut self) {
        if self.open > 0 {
            self.stopped_under += 1;
        }
    }

    /// How many times the radio was stopped under an open client.
    pub fn stopped_under(&self) -> u32 {
        self.stopped_under
    }
}

#[cfg(test)]
mod tests {
    use nota_core::outlet::wire::{
        CommandOutcome, CommandResult, CommandResults, Data, Event, EventKind, Head, MemoFacts,
        MemoRecord, MemoStates, OrganiseState, PullAsk, Source, TranscribeState,
    };
    use nota_core::time::UnixSecs;

    use super::*;

    const T: UnixSecs = UnixSecs::new(1_793_541_731);

    fn memo(n: u32) -> RecordingId {
        RecordingId::new(n).unwrap()
    }

    fn event(id: &str) -> Outgoing {
        let head = Head {
            id,
            at: T,
            zone: "Europe/Berlin",
            east_secs: 3600,
            device: "nota-1a2b",
            source: Source::Voice,
        };
        let facts = MemoFacts {
            started: Some(T),
            length_s: Some(12),
            states: MemoStates {
                transcribe: TranscribeState::NotQueued,
                organise: OrganiseState::NotOrganised,
            },
        };
        let data = Data::Memo(MemoRecord::bare(7, facts));
        Outgoing::Event(Box::new(Event::new(head, EventKind::MemoRecorded, data)))
    }

    fn body(kind: RequestKind, pull: Option<PullAsk>, entries: Vec<Outgoing>) -> Vec<u8> {
        let envelope = Envelope::new(kind, "nota-1a2b", T, pull, entries);
        serde_json::to_vec(&envelope).unwrap()
    }

    fn delivery(ids: &[&str]) -> Vec<u8> {
        body(
            RequestKind::Delivery,
            None,
            ids.iter().map(|id| event(id)).collect(),
        )
    }

    fn ask(outlet: &mut FakeOutlet, sent: Sent<'_>) -> Answer {
        outlet.command(Millis::new(1_000), sent)
    }

    fn http(answer: &Answer) -> &Http {
        match &answer.outcome {
            Outcome::Http(http) => http,
            other => panic!("not an HTTP answer: {other:?}"),
        }
    }

    fn batch() -> CommandBatch {
        CommandBatch {
            batch: "b-19".to_owned(),
            items: vec![nota_core::outlet::wire::Item::Malformed],
        }
    }

    #[test]
    fn unscripted_requests_are_acknowledged() {
        let mut outlet = FakeOutlet::new();
        let answer = ask(&mut outlet, Sent::Json(&delivery(&["a-1"])));
        let got = http(&answer);
        assert_eq!(
            (got.status, got.truncated, got.retry_after),
            (200, false, None)
        );
        assert_eq!(PullAnswer::read(&got.body), Ok(None));
        assert!(answer.after >= outlet.think_time);
    }

    #[test]
    fn scripts_are_per_slot_and_in_order() {
        let mut outlet = FakeOutlet::new();
        outlet.script(Slot::Delivery, [Said::Status(500), Said::Status(404)]);
        outlet.script(Slot::Pull, [Said::Status(401)]);
        outlet.script(Slot::Audio(memo(7)), [Said::Status(413)]);
        let pull = body(RequestKind::Pull, Some(PullAsk { after: None }), Vec::new());
        let meta = serde_json::to_vec(&AudioMeta::new("nota-1a2b", 7, "x-1", 12)).unwrap();
        let other = serde_json::to_vec(&AudioMeta::new("nota-1a2b", 8, "x-2", 12)).unwrap();
        let status = |answer: &Answer| http(answer).status;
        let d = delivery(&["a-1"]);
        assert_eq!(status(&ask(&mut outlet, Sent::Json(&d))), 500);
        assert_eq!(status(&ask(&mut outlet, Sent::Json(&pull))), 401);
        assert_eq!(
            status(&ask(
                &mut outlet,
                Sent::Audio {
                    meta: &other,
                    bytes: 9
                }
            )),
            200
        );
        assert_eq!(
            status(&ask(
                &mut outlet,
                Sent::Audio {
                    meta: &meta,
                    bytes: 9
                }
            )),
            413
        );
        assert_eq!(status(&ask(&mut outlet, Sent::Json(&d))), 404);
        assert_eq!(status(&ask(&mut outlet, Sent::Json(&d))), 200);
        assert_eq!(outlet.unused(), 0);
    }

    #[test]
    fn a_test_request_has_its_own_slot() {
        let mut outlet = FakeOutlet::new();
        outlet.script(Slot::Test, [Said::Status(403)]);
        let test = body(RequestKind::Test, None, Vec::new());
        assert_eq!(http(&ask(&mut outlet, Sent::Json(&test))).status, 403);
        assert_eq!(outlet.requests_of(Slot::Test).len(), 1);
        assert_eq!(outlet.requests()[0].kind(), Some(RequestKind::Test));
    }

    #[test]
    fn commands_ride_on_a_plain_success() {
        let mut outlet = FakeOutlet::new();
        outlet.script(Slot::Pull, [batch()]);
        let pull = body(RequestKind::Pull, Some(PullAsk { after: None }), Vec::new());
        let answer = ask(&mut outlet, Sent::Json(&pull));
        let got = http(&answer);
        assert_eq!(got.status, 200);
        let read = PullAnswer::read(&got.body).unwrap().unwrap();
        assert_eq!(
            (read.commands.batch.as_str(), read.commands.items.len()),
            ("b-19", 1)
        );
    }

    #[test]
    fn every_class_of_the_plan_has_an_answer() {
        let mut outlet = FakeOutlet::new();
        let d = delivery(&["a-1"]);
        let said = [
            Said::Status(401),
            Said::Status(410),
            Said::Status(413),
            Said::Status(408),
            Said::Status(503),
        ];
        outlet.script(Slot::Delivery, said);
        let got: Vec<u16> = (0..5)
            .map(|_| http(&ask(&mut outlet, Sent::Json(&d))).status)
            .collect();
        assert_eq!(got, [401, 410, 413, 408, 503]);
    }

    #[test]
    fn retry_after_is_a_header() {
        let mut outlet = FakeOutlet::new();
        outlet.script(
            Slot::Delivery,
            [Said::RetryAfter {
                status: 429,
                secs: 90,
            }],
        );
        let answer = ask(&mut outlet, Sent::Json(&delivery(&["a-1"])));
        let got = http(&answer);
        assert_eq!(
            (got.status, got.retry_after, got.body.len()),
            (429, Some(90), 0)
        );
    }

    #[test]
    fn failures_before_the_connection_are_not_received() {
        let mut outlet = FakeOutlet::new();
        outlet.script(
            Slot::Delivery,
            [
                Said::Fail(Failure::Dns),
                Said::Fail(Failure::Connect),
                Said::Fail(Failure::Tls),
                Said::Fail(Failure::Certificate),
            ],
        );
        let d = delivery(&["a-1"]);
        let got: Vec<Outcome> = (0..4)
            .map(|_| ask(&mut outlet, Sent::Json(&d)).outcome)
            .collect();
        let tls = |verify_failed| Outcome::Failed(Transport::Tls { verify_failed });
        assert_eq!(
            got,
            [
                Outcome::Failed(Transport::Dns),
                Outcome::Failed(Transport::Connect),
                tls(false),
                tls(true)
            ]
        );
        assert!(outlet.requests().iter().all(|r| !r.received));
        assert!(outlet.event_ids().is_empty());
    }

    #[test]
    fn a_dropped_answer_was_received_and_a_resend_repeats_the_ids() {
        let mut outlet = FakeOutlet::new();
        outlet.script(Slot::Delivery, [Said::Dropped]);
        let d = delivery(&["a-1", "a-2"]);
        let first = ask(&mut outlet, Sent::Json(&d));
        assert_eq!(first.outcome, Outcome::Failed(Transport::Lost));
        assert_eq!(http(&ask(&mut outlet, Sent::Json(&d))).status, 200);
        assert_eq!(outlet.event_ids(), ["a-1", "a-2", "a-1", "a-2"]);
    }

    #[test]
    fn a_hang_ends_with_the_threads_timeout() {
        let mut outlet = FakeOutlet::new();
        outlet.script(Slot::Delivery, [Said::Hang]);
        let answer = ask(&mut outlet, Sent::Json(&delivery(&["a-1"])));
        assert_eq!(answer.after, P_OUT_TIMEOUT);
        assert_eq!(answer.outcome, Outcome::Failed(Transport::Timeout));
        assert!(outlet.requests()[0].received);
    }

    #[test]
    fn an_oversized_answer_is_cut_at_the_cap() {
        let mut outlet = FakeOutlet::new();
        outlet.script(Slot::Pull, [Said::Oversized]);
        let pull = body(RequestKind::Pull, Some(PullAsk { after: None }), Vec::new());
        let answer = ask(&mut outlet, Sent::Json(&pull));
        let got = http(&answer);
        assert!(got.truncated);
        assert_eq!((got.status, got.body.len()), (200, answer_cap()));
    }

    #[test]
    fn a_body_that_fails_the_shape_has_commands_that_are_none() {
        let mut outlet = FakeOutlet::new();
        outlet.script(Slot::Pull, [Said::BadShape]);
        let pull = body(RequestKind::Pull, Some(PullAsk { after: None }), Vec::new());
        let answer = ask(&mut outlet, Sent::Json(&pull));
        let got = http(&answer);
        assert_eq!(got.status, 200);
        assert!(PullAnswer::read(&got.body).is_err());
    }

    #[test]
    fn a_raw_answer_is_handed_over_as_it_is() {
        let mut outlet = FakeOutlet::new();
        let raw = Http {
            retry_after: Some(5),
            ..Http::new(502, b"<html>")
        };
        outlet.script(Slot::Delivery, [Said::Http(raw.clone())]);
        let answer = ask(&mut outlet, Sent::Json(&delivery(&["a-1"])));
        assert_eq!(http(&answer), &raw);
    }

    #[test]
    fn every_scripted_answer_is_classified_as_the_real_one_would_be() {
        use nota_core::outlet::answer::{Class, Problem};
        let mut outlet = FakeOutlet::new();
        let slow = Said::RetryAfter {
            status: 429,
            secs: 90,
        };
        let cases: Vec<(Said, Class)> = vec![
            (Said::Ok, Class::Delivered),
            (Said::Commands(batch()), Class::Delivered),
            (Said::Status(401), Class::Problem(Problem::Token)),
            (Said::Status(404), Class::Problem(Problem::NotFound)),
            (Said::Status(413), Class::Problem(Problem::TooLarge)),
            (Said::Status(500), Class::TryAgain),
            (slow, Class::TryAgain),
            (Said::Oversized, Class::Problem(Problem::Unreadable)),
            (Said::BadShape, Class::Problem(Problem::Unreadable)),
            (Said::Fail(Failure::Dns), Class::TryAgain),
            (Said::Fail(Failure::Connect), Class::TryAgain),
            (Said::Fail(Failure::Tls), Class::TryAgain),
            (
                Said::Fail(Failure::Certificate),
                Class::Problem(Problem::Certificate),
            ),
            (Said::Dropped, Class::TryAgain),
            (Said::Hang, Class::TryAgain),
        ];
        let d = delivery(&["a-1"]);
        outlet.script(Slot::Delivery, cases.iter().map(|(said, _)| said.clone()));
        for (said, class) in cases {
            let answer = ask(&mut outlet, Sent::Json(&d));
            assert_eq!(answer.outcome.classified().class(), class, "{said:?}");
        }
    }

    #[test]
    fn the_scripted_commands_reach_the_executor_only_through_a_delivered_answer() {
        let mut outlet = FakeOutlet::new();
        outlet.script(Slot::Pull, [Said::Commands(batch()), Said::Status(503)]);
        let pull = body(RequestKind::Pull, Some(PullAsk { after: None }), Vec::new());
        let first = ask(&mut outlet, Sent::Json(&pull)).outcome.classified();
        assert_eq!(first.commands(), Some(&batch()));
        let second = ask(&mut outlet, Sent::Json(&pull)).outcome.classified();
        assert_eq!(second.commands(), None);
    }

    #[test]
    fn an_audio_answer_is_classified_without_its_body() {
        use nota_core::outlet::answer::Class;
        let mut outlet = FakeOutlet::new();
        outlet.script(Slot::Audio(memo(7)), [Said::Oversized, Said::Status(503)]);
        let meta = serde_json::to_vec(&AudioMeta::new("nota-1a2b", 7, "x-1", 12)).unwrap();
        let sent = Sent::Audio {
            meta: &meta,
            bytes: 9,
        };
        let first = ask(&mut outlet, sent).outcome;
        assert_eq!(first.classified_audio().class(), Class::Delivered);
        assert_eq!(first.classified().class().name(), "unreadable");
        let second = ask(&mut outlet, sent).outcome;
        assert_eq!(second.classified_audio().class(), Class::TryAgain);
    }

    #[test]
    fn the_wait_a_retry_after_asks_for_is_kept() {
        use nota_core::outlet::answer::{Answer, TryAgain, Why};
        let mut outlet = FakeOutlet::new();
        outlet.script(
            Slot::Delivery,
            [Said::RetryAfter {
                status: 503,
                secs: 90,
            }],
        );
        let answer = ask(&mut outlet, Sent::Json(&delivery(&["a-1"])));
        assert_eq!(
            answer.outcome.classified(),
            Answer::TryAgain(TryAgain {
                why: Why::Status(503),
                retry_after: Some(Millis::from_secs(90)),
            })
        );
    }

    #[test]
    fn the_delay_is_the_upload_plus_the_thinking_unless_scripted() {
        let mut outlet = FakeOutlet::new();
        outlet.upload_rate = 1_000;
        outlet.script(
            Slot::Delivery,
            [Said::Ok.into(), Said::Ok.after(Millis::new(50))],
        );
        let d = delivery(&["a-1"]);
        let upload = d.len() as u64;
        let first = ask(&mut outlet, Sent::Json(&d));
        assert_eq!(first.after, Millis::new(upload + 400));
        let second = ask(&mut outlet, Sent::Json(&d));
        assert_eq!(second.after, Millis::new(upload + 50));
    }

    #[test]
    fn the_record_decodes_events_gaps_results_and_the_pull_flag() {
        let mut outlet = FakeOutlet::new();
        let entries = vec![
            Outgoing::Gap(Gap::new(40, T, T)),
            Outgoing::Results(CommandResults::new(
                "b-18",
                vec![CommandResult {
                    cmd: "b-18/0".to_owned(),
                    outcome: CommandOutcome::Applied,
                    class: None,
                }],
            )),
            event("a-1"),
            event("a-2"),
        ];
        let pull = Some(PullAsk {
            after: Some("b-18".to_owned()),
        });
        let sent = body(RequestKind::Delivery, pull, entries);
        outlet.command(Millis::new(5_000), Sent::Json(&sent));
        let seen = &outlet.requests()[0];
        assert_eq!(seen.at, Millis::new(5_000));
        assert_eq!(seen.slot, Slot::Delivery);
        assert_eq!(seen.kind(), Some(RequestKind::Delivery));
        assert_eq!(seen.event_ids(), ["a-1", "a-2"]);
        assert_eq!(seen.gaps().len(), 1);
        assert_eq!(seen.gaps()[0].dropped, 40);
        assert_eq!(seen.result_batches(), ["b-18"]);
        assert!(seen.asks_pull());
        assert_eq!(seen.pull_after(), Some("b-18"));
        assert!(seen.contains("\"events\""));
        assert_eq!(seen.bytes, sent.len() as u64);
    }

    #[test]
    fn a_delivery_without_the_pull_flag_does_not_ask() {
        let mut outlet = FakeOutlet::new();
        ask(&mut outlet, Sent::Json(&delivery(&["a-1"])));
        let seen = &outlet.requests()[0];
        assert!(!seen.asks_pull());
        assert_eq!(seen.pull_after(), None);
    }

    #[test]
    fn audio_is_recorded_by_memo_and_bytes() {
        let mut outlet = FakeOutlet::new();
        let meta = serde_json::to_vec(&AudioMeta::new("nota-1a2b", 123, "3f9a1c22-7", 61)).unwrap();
        let sent = Sent::Audio {
            meta: &meta,
            bytes: 1_952_044,
        };
        outlet.command(Millis::new(2_000), sent);
        let audio = outlet.audio();
        assert_eq!(audio.len(), 1);
        assert_eq!(audio[0].memo, memo(123));
        assert_eq!(audio[0].event, "3f9a1c22-7");
        assert_eq!((audio[0].length_s, audio[0].bytes), (61, 1_952_044));
        let seen = &outlet.requests()[0];
        assert_eq!(seen.slot, Slot::Audio(memo(123)));
        assert!(seen.envelope.is_none());
        assert_eq!(seen.bytes, 1_952_044);
    }

    #[test]
    fn a_body_that_is_no_envelope_is_kept_and_not_decoded() {
        let mut outlet = FakeOutlet::new();
        let answer = ask(&mut outlet, Sent::Json(b"not json"));
        assert_eq!(http(&answer).status, 200);
        let seen = &outlet.requests()[0];
        assert!(seen.envelope.is_none());
        assert_eq!(seen.body, "not json");
        assert!(seen.event_ids().is_empty());
        assert!(!seen.asks_pull());
    }

    #[test]
    fn the_record_keeps_what_each_request_got() {
        let mut outlet = FakeOutlet::new();
        outlet.script(Slot::Delivery, [Said::Status(500)]);
        let d = delivery(&["a-1"]);
        let answer = ask(&mut outlet, Sent::Json(&d));
        assert_eq!(outlet.requests()[0].outcome, answer.outcome);
    }

    #[test]
    fn tls_clients_count_the_most_open_at_once() {
        let mut tls = TlsClients::default();
        tls.open();
        tls.close();
        tls.open();
        assert_eq!((tls.now(), tls.peak(), tls.overlaps()), (1, 1, 0));
        tls.open();
        assert_eq!((tls.now(), tls.peak(), tls.overlaps()), (2, 2, 1));
        tls.close();
        tls.close();
        tls.close();
        assert_eq!((tls.now(), tls.peak()), (0, 2));
        assert_eq!(
            tls.beside_outlet(),
            0,
            "two clients of the session are no outlet's"
        );
    }

    #[test]
    fn the_outlet_s_client_beside_another_is_counted_whichever_opens_first() {
        let mut tls = TlsClients::default();
        tls.open();
        tls.open_outlet();
        assert_eq!(tls.beside_outlet(), 1);
        tls.close();
        tls.close_outlet();
        tls.open_outlet();
        tls.open();
        assert_eq!(tls.beside_outlet(), 2);
        tls.close_outlet();
        tls.close();
        tls.open_outlet();
        tls.close_outlet();
        tls.open();
        assert_eq!(tls.beside_outlet(), 2, "one after the other is fine");
    }
}

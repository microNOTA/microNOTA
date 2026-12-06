// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The transcription service of the simulation:
//! [`FakeService`] answers the `tx` thread's commands the way [`crate::SimNet`] answers the
//! `net` thread's, from a script per memo.
//!
//! A script is a queue of [`Reply`] per memo, one for every request made for it (each part of a
//! long memo is a request, each retry another); once it is used up the service answers with a
//! text. Time costs what it costs on the wire: the part's bytes at `upload_rate`, `progress`
//! events on the way, then the answer after `service_time`. A [`Reply::Hang`] never answers; the
//! thread's timeout (`P_TX_TIMEOUT`) ends the request as a transient failure.

use std::collections::{BTreeMap, VecDeque};

use nota_core::app::TxEvent;
use nota_core::params::{K_TX_FORMAT, P_TX_TIMEOUT};
use nota_core::transcribe::answer::{KeyOutcome, NetKind, Outcome, Problem, Transient};
use nota_core::transcribe::request::PartRange;
use nota_core::transcribe::session::TxCmd;
use nota_core::transcribe::state::Reason;
use nota_core::usage::Usage;
use nota_core::{Millis, RecordingId};

/// The bytes of a WAV header, which the memo's size includes and the audio does not.
const HEADER: u64 = 44;

/// What the service answers to one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// This text (a part of a long memo gets `" [k/n]"` appended).
    Text(String),
    /// Nothing was said.
    Empty,
    /// A server error or a rate limit (`status`), with the wait the service asked for.
    Transient {
        status: u16,
        retry_after: Option<Millis>,
    },
    /// The service will not take this audio.
    Rejected(Reason),
    KeyRejected,
    NoCredit,
    /// No answer: the request times out after `P_TX_TIMEOUT`.
    Hang,
}

/// One request the service saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub at: Millis,
    pub id: RecordingId,
    pub part: u32,
    pub parts: u32,
    /// The audio bytes of the part.
    pub bytes: u64,
    /// How many project names the request carried as `keywords[]`.
    pub hints: usize,
}

/// The fake service.
#[derive(Debug, Clone)]
pub struct FakeService {
    scripts: BTreeMap<RecordingId, VecDeque<Reply>>,
    seen: Vec<Seen>,
    /// The hints the last `TxCmd::Hints` gave: the `keywords[]` of the requests that follow.
    hints: Vec<String>,
    in_flight: Option<RecordingId>,
    /// Bytes of the captured audio per second: a part's `bytes` over this is its upload time. The µ-law
    /// wire carries half as many bytes, so a link of 150 KiB/s is a rate of 300 KiB/s here.
    pub upload_rate: u64,
    /// Time from the last byte to the answer.
    pub service_time: Millis,
    /// The `Progress` events of a request, evenly spread over its upload.
    pub progress_steps: u8,
    /// How long the thread takes to stop (`Ended`, `Cancelled`).
    pub stop_latency: Millis,
    /// What the free key check answers.
    pub key_outcome: KeyOutcome,
    /// How long the key check takes.
    pub key_check_time: Millis,
    /// Whether an answer carries the `usage` block (`type: duration`, the part's seconds); without
    /// it the device estimates the seconds from the part's length.
    pub reports_usage: bool,
}

impl Default for FakeService {
    fn default() -> FakeService {
        FakeService {
            scripts: BTreeMap::new(),
            seen: Vec::new(),
            hints: Vec::new(),
            in_flight: None,
            upload_rate: 200_000,
            service_time: Millis::new(1_500),
            progress_steps: 4,
            stop_latency: Millis::new(20),
            key_outcome: KeyOutcome::Accepted,
            key_check_time: Millis::new(300),
            reports_usage: true,
        }
    }
}

impl FakeService {
    pub fn new() -> FakeService {
        FakeService::default()
    }

    /// The next requests for `id` are answered with these, in order.
    pub fn script(&mut self, id: RecordingId, replies: impl IntoIterator<Item = Reply>) {
        self.scripts.entry(id).or_default().extend(replies);
    }

    /// Every request so far, in order.
    pub fn requests(&self) -> &[Seen] {
        &self.seen
    }

    /// The project names the uploads carry now.
    pub fn hints(&self) -> &[String] {
        &self.hints
    }

    /// The memo whose request is out.
    pub fn in_flight(&self) -> Option<RecordingId> {
        self.in_flight
    }

    /// The text the service returns for a memo it was not told about (a long memo's parts get
    /// `" [k/n]"` appended).
    pub fn default_text(id: RecordingId) -> String {
        format!("Transcript of memo {}.", id.number())
    }

    /// The events a command causes, each with its delay from now. `memo_bytes` is the size of the
    /// memo's file (`None`: it is gone).
    pub fn command(
        &mut self,
        cmd: &TxCmd,
        now: Millis,
        memo_bytes: Option<u64>,
    ) -> Vec<(Millis, TxEvent)> {
        match cmd {
            TxCmd::Begin => Vec::new(),
            TxCmd::Hints(hints) => {
                self.hints.clone_from(&hints.0);
                Vec::new()
            }
            TxCmd::Upload { id, part } => self.upload(*id, *part, now, memo_bytes),
            TxCmd::Cancel(id) => {
                if self.in_flight == Some(*id) {
                    self.in_flight = None;
                    vec![(self.stop_latency, TxEvent::Cancelled(*id))]
                } else {
                    Vec::new()
                }
            }
            TxCmd::End => {
                self.in_flight = None;
                vec![(self.stop_latency, TxEvent::Ended)]
            }
            TxCmd::CheckKey => vec![(self.key_check_time, TxEvent::KeyCheck(self.key_outcome))],
            TxCmd::Close => {
                self.in_flight = None;
                vec![(self.stop_latency, TxEvent::Closed)]
            }
            // the outlet's requests are the `World`'s: it asks the `FakeOutlet`
            TxCmd::Deliver(_)
            | TxCmd::Pull(_)
            | TxCmd::Test(_)
            | TxCmd::Audio { .. }
            | TxCmd::Hold => Vec::new(),
            // the connectors' conversations are the `World`'s, with the `FakeRemote`s (`world/conn.rs`)
            TxCmd::Conn(_) => Vec::new(),
        }
    }

    fn upload(
        &mut self,
        id: RecordingId,
        part: u32,
        now: Millis,
        memo_bytes: Option<u64>,
    ) -> Vec<(Millis, TxEvent)> {
        let Some(data) = memo_bytes.map(|b| b.saturating_sub(HEADER)) else {
            let outcome = Outcome::MemoPermanent(Reason::FileMissing);
            return vec![(Millis::new(1), answer(id, 0, 1, outcome, Usage::ZERO))];
        };
        let ranges = PartRange::split(u32::try_from(data).unwrap_or(u32::MAX), K_TX_FORMAT, &[]);
        let secs = ranges
            .get(usize::try_from(part).unwrap_or(usize::MAX))
            .map_or(0, PartRange::seconds);
        let parts = u32::try_from(ranges.len()).unwrap_or(u32::MAX).max(1);
        let bytes = ranges
            .get(usize::try_from(part).unwrap_or(usize::MAX))
            .map_or(0, |r| u64::from(r.bytes()));
        self.seen.push(Seen {
            at: now,
            id,
            part,
            parts,
            bytes,
            hints: self.hints.len(),
        });
        self.in_flight = Some(id);
        let reply = self
            .scripts
            .get_mut(&id)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| Reply::Text(FakeService::default_text(id)));
        let upload = Millis::new(bytes.saturating_mul(1000) / self.upload_rate.max(1));
        let mut events = self.progress(id, upload);
        let usage = self.usage_of(&reply, secs);
        let (outcome, delay) = match reply {
            Reply::Hang => (
                Outcome::Transient(Transient::net(NetKind::Timeout)),
                P_TX_TIMEOUT,
            ),
            other => (
                outcome_of(other, part, parts),
                upload.saturating_add(self.service_time),
            ),
        };
        events.push((delay, answer(id, part, parts, outcome, usage)));
        events
    }

    /// What the thread would count for this reply: a served request the seconds it reports or the
    /// part's length as an estimate, a request that timed out after its body was sent the estimate,
    /// anything else nothing.
    fn usage_of(&self, reply: &Reply, secs: u32) -> Usage {
        match reply {
            Reply::Text(_) | Reply::Empty if self.reports_usage => {
                Usage::transcribed(u64::from(secs))
            }
            Reply::Text(_) | Reply::Empty | Reply::Hang => Usage::transcribed_est(u64::from(secs)),
            _ => Usage::ZERO,
        }
    }

    fn progress(&self, id: RecordingId, upload: Millis) -> Vec<(Millis, TxEvent)> {
        let steps = u64::from(self.progress_steps.max(1));
        (1..=steps)
            .map(|k| {
                let percent = u8::try_from(k * 100 / steps).unwrap_or(100);
                (
                    Millis::new(upload.get() * k / steps),
                    TxEvent::Progress { id, percent },
                )
            })
            .collect()
    }
}

fn answer(id: RecordingId, part: u32, parts: u32, outcome: Outcome, usage: Usage) -> TxEvent {
    TxEvent::Answer {
        id,
        part,
        parts,
        outcome,
        usage,
    }
}

fn part_text(text: &str, part: u32, parts: u32) -> String {
    if parts <= 1 {
        text.to_string()
    } else {
        format!("{text} [{}/{parts}]", part + 1)
    }
}

fn outcome_of(reply: Reply, part: u32, parts: u32) -> Outcome {
    match reply {
        Reply::Text(text) => Outcome::Text(part_text(&text, part, parts)),
        Reply::Empty => Outcome::NoSpeech,
        Reply::Transient {
            status,
            retry_after,
        } => Outcome::Transient(Transient::http(status, retry_after)),
        Reply::Rejected(reason) => Outcome::MemoPermanent(reason),
        Reply::KeyRejected => Outcome::ServiceProblem(Problem::KeyRejected),
        Reply::NoCredit => Outcome::ServiceProblem(Problem::NoCredit),
        Reply::Hang => Outcome::Transient(Transient::net(NetKind::Timeout)),
    }
}

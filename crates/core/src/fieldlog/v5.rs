// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Field log v5 (feature `fieldlog` only, `fl=5`), one
//! section per line kind so that each later task appends its own: the attempt lines `k=tx` and
//! `k=org` (`m r cl st nk rc ms tx rx n fs`, made from the effect that sends and the event that
//! answers; a refused or late commit is `cl=commit` and a thread that ended under a session
//! `cl=ended`), the queue line `k=q` (`s`, `m`, `ev`, from the queues' own changes), the alarm
//! line `k=alm` (planned, fired, missed), the reason a trigger stayed offline `k=off`, each item's
//! date resolution `k=date` and the hint counts `hp` `hv` `hj` `ha` of the `k=tx` attempt line (`k=upload` is the page's data-file upload), the awake poll `k=poll`
//! (`PollReading`: heap, stacks, battery, CPU clock) and the timer wake's keys (`standby_keys`). Numbers and enumerated words only;
//! the one exception is the content switch (`ttl` ends the attempt,
//! `ended` and `commit` lines under `fieldlog-content`, from `content.rs`). The connectors' turn line `k=conn`
//! adds up the requests of a turn from `ConnReply::Wire` and is written at its `Closed`.

use super::probe::Thread;
use super::steps::HeapReading;
use super::FieldLog;
use crate::app::{Effect, Event, OrgEvent, OrgReply, TxEvent};
use crate::connect::phase::ConnReply;
use crate::connect::{Kind, Wire};
use crate::organise::answer::check::DateRes;
use crate::organise::answer::OrgOutcome;
use crate::organise::rounds::OrgCmd;
use crate::recording::RecordingId;
use crate::time::{Millis, UnixSecs};
use crate::transcribe::answer::{Outcome, Transient};
use crate::transcribe::session::{HintKinds, SkipReason, TxCmd};

/// The queue a line is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Tx,
    Org,
}

impl Step {
    pub const fn word(self) -> &'static str {
        match self {
            Step::Tx => "tx",
            Step::Org => "org",
        }
    }
}

/// What happened to a memo in a queue (`ev` of `k=q`). `SetAside` and `Back` are words for the
/// tasks that make them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueEv {
    Queued,
    Taken,
    /// Left *working* for *queued* without an answer: the memo is passed over for this session.
    Skipped,
    SetAside,
    Back,
    Done,
    /// Failed for good (a memo-permanent answer).
    Failed,
}

impl QueueEv {
    pub const fn word(self) -> &'static str {
        match self {
            QueueEv::Queued => "queued",
            QueueEv::Taken => "taken",
            QueueEv::Skipped => "skipped",
            QueueEv::SetAside => "aside",
            QueueEv::Back => "back",
            QueueEv::Done => "done",
            QueueEv::Failed => "failed",
        }
    }
}

/// The changes a queue made since the field log last took them; equal to any other, so that a
/// queue compares as before.
#[derive(Debug, Clone, Default)]
pub struct QueueLog(Vec<(RecordingId, QueueEv)>);

impl PartialEq for QueueLog {
    fn eq(&self, _: &QueueLog) -> bool {
        true
    }
}

impl Eq for QueueLog {}

impl QueueLog {
    pub fn push(&mut self, id: RecordingId, ev: QueueEv) {
        self.0.push((id, ev));
    }

    pub fn take(&mut self) -> Vec<(RecordingId, QueueEv)> {
        std::mem::take(&mut self.0)
    }
}

/// What happened to a reminder alarm (`ev` of `k=alm`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlarmEv {
    /// The moment was handed to the clock chip.
    Planned,
    /// A reminder came due: the alert (at the alarm wake or while awake).
    Fired,
    /// A reminder found late: marked without a tone.
    Missed,
}

impl AlarmEv {
    pub const fn word(self) -> &'static str {
        match self {
            AlarmEv::Planned => "planned",
            AlarmEv::Fired => "fired",
            AlarmEv::Missed => "missed",
        }
    }
}

/// The word of a trigger that stayed offline (`why` of `k=off`): the conditions of the transcription trigger.
pub const fn skip_word(reason: SkipReason) -> &'static str {
    match reason {
        SkipReason::Off => "off",
        SkipReason::NoKey => "nokey",
        SkipReason::ServiceProblem(_) => "problem",
        SkipReason::NoNetwork => "nonet",
        SkipReason::BatteryLow => "battery",
        SkipReason::BatterySaver => "saver",
        SkipReason::NothingQueued => "nothing",
        SkipReason::Cooldown => "cooldown",
        SkipReason::Hotspot => "hotspot",
        SkipReason::Ending => "ending",
    }
}

/// The session's join failed: the trigger came and the radio did not (`why` of `k=off`).
pub const JOIN_FAILED: &str = "join";

/// What the application tells the field log beside its effects (`App::field_notes`, cleared at
/// every `handle`): the facts no effect or event shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    /// A queue change.
    Queue { step: Step, memo: u32, ev: QueueEv },
    /// The organiser's commit of this memo was refused or came too late (`org_commit_failed`).
    CommitFailed { memo: u32 },
    /// A reminder alarm: `plan` the moment it is about (`None`: no alarm), `at` the clock's time.
    Alarm {
        ev: AlarmEv,
        plan: Option<UnixSecs>,
        at: Option<UnixSecs>,
    },
    /// A trigger that did not go online, and why (`skip_word`, `JOIN_FAILED`).
    Off { why: &'static str },
    /// An item of the memo had its date worked out.
    Date { memo: u32, res: DateRes },
    /// An attempt of this memo starts: the failed sessions in a row its line holds, the `fs` of the
    /// attempt line.
    Fails { step: Step, memo: u32, fs: u8 },
}

/// A request sent and not yet answered.
#[derive(Debug, Clone, Copy)]
struct Open {
    memo: u32,
    round: u32,
    at: Millis,
    sent: Option<usize>,
    /// The hints the `tx` thread held at the send, by kind (`tx` only).
    hints: HintKinds,
}

#[derive(Debug, Clone, Copy, Default)]
struct Lane {
    /// Attempts of the session, the number of the next one is `n + 1`.
    n: u32,
    open: Option<Open>,
    /// `End` was ordered: the thread's `Ended` is no finding.
    ending: bool,
    /// The memo of the attempt in flight and the failed sessions its line held at the start.
    fails: Option<(u32, u8)>,
}

/// What a connector turn cost so far: the sums of the requests the `tx` thread reported since the turn began.
#[derive(Debug, Clone, Copy, Default)]
struct Turn {
    kind: Option<Kind>,
    requests: u32,
    failed: u32,
    ms: u64,
    bytes: u64,
    items: u32,
    /// The internal heap the turn's new TLS clients took, the largest.
    heap: Option<u32>,
}

impl Turn {
    fn add(&mut self, wire: &Wire) {
        self.kind = Some(wire.kind);
        self.requests = self.requests.saturating_add(1);
        self.failed = self.failed.saturating_add(u32::from(
            wire.class.outcome() != crate::connect::Outcome::Ok,
        ));
        self.ms = self.ms.saturating_add(wire.took.get());
        self.bytes = self.bytes.saturating_add(wire.bytes);
        self.items = self.items.saturating_add(wire.items);
        self.heap = self.heap.max(wire.heap);
    }

    /// `s=1,kd=caldav,rq=3,fl=0,ms=2100,b=48211,n=12,tls=41000`: the requests, the failed ones, their time, bytes and
    /// items, and the heap of the turn's client (`na` when it reused one).
    fn fields(&self, slot: u8) -> String {
        format!(
            "s={slot},kd={},rq={},fl={},ms={},b={},n={},tls={}",
            self.kind.map_or("na", Kind::word),
            self.requests,
            self.failed,
            self.ms,
            self.bytes,
            self.items,
            na(self.heap)
        )
    }
}

/// What the collector keeps for the v5 lines.
#[derive(Debug, Clone, Default)]
pub(super) struct State {
    tx: Lane,
    org: Lane,
    /// The connectors' turns in flight, per row.
    conn: [Turn; 2],
    /// The spelling hints the `tx` thread holds, counted by kind (`TxCmd::Hints`).
    hints: HintKinds,
    /// The titles round 1 gave this session, newest last.
    #[cfg(feature = "fieldlog-content")]
    titles: Vec<(u32, String)>,
}

impl State {
    /// Keeps the title round 1 gave a memo, for the lines of its other rounds.
    #[cfg(feature = "fieldlog-content")]
    fn remember_title(&mut self, memo: u32, title: &str) {
        self.titles.retain(|(m, _)| *m != memo);
        if self.titles.len() >= super::content::TITLES_KEPT {
            self.titles.remove(0);
        }
        self.titles.push((memo, title.to_owned()));
    }

    /// The `ttl` field of a memo's line: the title when this session knows it, else empty.
    #[cfg(feature = "fieldlog-content")]
    fn ttl(&self, memo: Option<u32>) -> String {
        let title = memo.and_then(|m| self.titles.iter().find(|(t, _)| *t == m));
        super::content::ttl_field(title.map_or("", |(_, t)| t))
    }

    /// Without the content switch no line has a title.
    #[cfg(not(feature = "fieldlog-content"))]
    fn ttl(&self, _memo: Option<u32>) -> String {
        String::new()
    }
}

fn na<T: core::fmt::Display>(v: Option<T>) -> String {
    v.map_or_else(|| "na".to_string(), |v| v.to_string())
}

/// `st`, `nk` and `rc` of an answer: only a transient failure carries them.
fn failure_words(t: Option<&Transient>) -> (String, &'static str, &'static str) {
    match t {
        Some(t) => (
            t.status.to_string(),
            t.net.map_or("na", |k| k.name()),
            t.reach.name(),
        ),
        None => ("na".to_string(), "na", "na"),
    }
}

fn org_class<T>(outcome: &OrgOutcome<T>) -> &'static str {
    match outcome {
        OrgOutcome::Answer(_) => "answer",
        OrgOutcome::Transient(_) => "transient",
        OrgOutcome::MemoPermanent(_) => "memo",
        OrgOutcome::SchemaRejected => "schema",
        OrgOutcome::ServiceProblem(_) => "service",
        OrgOutcome::Incomplete => "incomplete",
    }
}

fn org_transient<T>(outcome: &OrgOutcome<T>) -> Option<&Transient> {
    match outcome {
        OrgOutcome::Transient(t) => Some(t),
        _ => None,
    }
}

fn org_words(reply: &OrgReply) -> (&'static str, Option<&Transient>) {
    match reply {
        OrgReply::Round1(o) => (org_class(o), org_transient(o)),
        OrgReply::FollowUp(o) => (org_class(o), org_transient(o)),
        OrgReply::Answer(o) => (org_class(o), org_transient(o)),
    }
}

impl FieldLog {
    /// A request leaves for the `tx` or `org` thread, or a thread is ordered to end.
    pub(super) fn v5_effect(&mut self, now: Millis, effect: &Effect) {
        match effect {
            Effect::Tx(TxCmd::Upload { id, part }) => {
                self.v5.tx.open = Some(Open {
                    memo: id.number(),
                    round: part.saturating_add(1),
                    at: now,
                    sent: None,
                    hints: self.v5.hints,
                });
            }
            Effect::Tx(TxCmd::End) => self.v5.tx.ending = true,
            Effect::Tx(TxCmd::Begin) => {
                self.v5.hints = HintKinds::default();
                self.v5.conn = Default::default();
            }
            Effect::Tx(TxCmd::Hints(hints)) => {
                self.v5.hints = hints.1;
            }
            Effect::Org(OrgCmd::Send {
                job, round, body, ..
            }) => {
                self.v5.org.open = Some(Open {
                    memo: job.number(),
                    round: u32::from(*round),
                    at: now,
                    sent: Some(body.len()),
                    hints: HintKinds::default(),
                });
            }
            Effect::Org(OrgCmd::End) => self.v5.org.ending = true,
            _ => {}
        }
    }

    /// An answer, a cancel or the end of a thread.
    pub(super) fn v5_event(&mut self, now: Millis, event: &Event) {
        match event {
            Event::Tx(TxEvent::Answer {
                id, part, outcome, ..
            }) => {
                let t = match outcome {
                    Outcome::Transient(t) => Some(t),
                    _ => None,
                };
                let rx = match outcome {
                    Outcome::Text(text) => Some(text.len()),
                    _ => None,
                };
                let round = part.saturating_add(1);
                self.v5_attempt(now, Step::Tx, id.number(), round, outcome.class(), t, rx);
            }
            Event::Tx(TxEvent::Cancelled(id)) => {
                let round = self.v5.tx.open.map_or(1, |o| o.round);
                self.v5_attempt(now, Step::Tx, id.number(), round, "cancelled", None, None);
            }
            Event::Tx(TxEvent::Ended) => self.v5_ended(now, Step::Tx),
            Event::Tx(TxEvent::Conn(reply)) => self.v5_conn(now, reply),
            Event::Org(OrgEvent::Answer {
                job, round, reply, ..
            }) => {
                #[cfg(feature = "fieldlog-content")]
                if let OrgReply::Round1(OrgOutcome::Answer(round1)) = &**reply {
                    self.v5.remember_title(job.number(), &round1.title);
                }
                let (class, t) = org_words(reply);
                self.v5_attempt(
                    now,
                    Step::Org,
                    job.number(),
                    u32::from(*round),
                    class,
                    t,
                    None,
                );
            }
            Event::Org(OrgEvent::Cancelled(job)) => {
                let round = self.v5.org.open.map_or(1, |o| o.round);
                self.v5_attempt(now, Step::Org, job.number(), round, "cancelled", None, None);
            }
            Event::Org(OrgEvent::Ended) => self.v5_ended(now, Step::Org),
            _ => {}
        }
    }

    /// A request's numbers add to its row's turn; the turn's close writes its `k=conn` line. A turn the
    /// thread never closed (a capture dropped it) is dropped at the next session's `Begin`.
    fn v5_conn(&mut self, now: Millis, reply: &ConnReply) {
        match reply {
            ConnReply::Wire(wire) => {
                let turn = &mut self.v5.conn[usize::from(wire.slot.number()) - 1];
                turn.add(wire);
            }
            ConnReply::Closed(slot) => {
                let up = self.up(now);
                let turn = std::mem::take(&mut self.v5.conn[usize::from(slot.number()) - 1]);
                if turn.requests > 0 {
                    self.line(up, "conn", &turn.fields(slot.number()));
                }
            }
            _ => {}
        }
    }

    fn lane(&mut self, step: Step) -> &mut Lane {
        match step {
            Step::Tx => &mut self.v5.tx,
            Step::Org => &mut self.v5.org,
        }
    }

    /// One attempt's line: `ms` from the sending effect to the answer on the log
    /// clock; `tx` the bytes of the request where the application knows them (the organiser's
    /// body), `rx` the transcript's bytes of an answer. The wire's own sizes stay on the
    /// platform's line.
    #[allow(clippy::too_many_arguments)]
    fn v5_attempt(
        &mut self,
        now: Millis,
        step: Step,
        memo: u32,
        round: u32,
        class: &str,
        transient: Option<&Transient>,
        rx: Option<usize>,
    ) {
        let up = self.up(now);
        let lane = self.lane(step);
        lane.n = lane.n.saturating_add(1);
        let n = lane.n;
        let open = lane.open.take();
        let fs = lane
            .fails
            .take()
            .filter(|(m, _)| *m == memo)
            .map(|(_, fs)| fs);
        let ms = open.map(|o| u64_u32(now.saturating_since(o.at).get()));
        let sent = open.and_then(|o| o.sent);
        let (st, nk, rc) = failure_words(transient);
        let mut line = format!(
            "m={memo},r={round},cl={class},st={st},nk={nk},rc={rc},ms={},tx={},rx={},n={n},fs={}",
            na(ms),
            na(sent),
            na(rx),
            na(fs)
        );
        if step == Step::Tx {
            let kinds = open.map_or(self.v5.hints, |o| o.hints);
            line.push_str(&format!(
                ",hp={},hv={},hj={},ha={}",
                kinds.product, kinds.vocab, kinds.projects, kinds.aliases
            ));
        }
        line.push_str(&self.v5.ttl(Some(memo)));
        self.line(up, step.word(), &line);
    }

    /// A thread's `Ended` that nobody asked for, or that came with a request in flight, is a line
    /// (`cl=ended`); the answer to an ordered `End` with nothing open is not.
    fn v5_ended(&mut self, now: Millis, step: Step) {
        let up = self.up(now);
        let lane = self.lane(step);
        let (open, ordered) = (lane.open.take(), lane.ending);
        lane.ending = false;
        if open.is_none() && ordered {
            return;
        }
        let memo = open.map(|o| o.memo);
        let n = lane.n;
        let ttl = self.v5.ttl(memo);
        let line = format!("m={},cl=ended,n={n}{ttl}", na(memo));
        self.line(up, step.word(), &line);
    }

    /// What the application noted in its last step: queue changes, a refused commit, alarms, the
    /// reasons for staying offline and the dates' resolutions.
    pub fn notes(&mut self, now: Millis, notes: &[Note]) {
        let up = self.up(now);
        for note in notes {
            match *note {
                Note::Queue { step, memo, ev } => {
                    let line = format!("s={},m={memo},ev={}", step.word(), ev.word());
                    self.line(up, "q", &line);
                }
                Note::CommitFailed { memo } => {
                    let ttl = self.v5.ttl(Some(memo));
                    let line = format!("m={memo},cl=commit,n={}{ttl}", self.v5.org.n);
                    self.line(up, "org", &line);
                }
                Note::Alarm { ev, plan, at } => {
                    let line = format!(
                        "ev={},for={},at={}",
                        ev.word(),
                        plan.map_or_else(|| "none".to_string(), |p| p.get().to_string()),
                        na(at.map(UnixSecs::get))
                    );
                    self.line(up, "alm", &line);
                }
                Note::Off { why } => self.line(up, "off", &format!("why={why}")),
                Note::Date { memo, res } => {
                    let sh = if res.shifted { ",sh=1" } else { "" };
                    let q = if res.asked { ",q=1" } else { "" };
                    let line = format!(
                        "m={memo},kind={},off={}{sh}{q}",
                        res.kind.word(),
                        na(res.off)
                    );
                    self.line(up, "date", &line);
                }
                Note::Fails { step, memo, fs } => self.lane(step).fails = Some((memo, fs)),
            }
        }
    }
}

fn u64_u32(v: u64) -> u32 {
    u32::try_from(v).unwrap_or(u32::MAX)
}

/// What the `app` thread read for one poll line: the heap the timer sampled, the
/// threads' lowest free stack so far, the battery's cell voltage from one sample and the CPU clock;
/// `us` is what taking that reading cost the `app` thread (the battery sample and the stack marks),
/// when the caller measured it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollReading {
    pub heap: HeapReading,
    pub stacks: Vec<(Thread, u32)>,
    pub mv: Option<u16>,
    pub mhz: Option<u32>,
    pub us: Option<u32>,
}

impl PollReading {
    /// The fields of `k=poll`: `st` is `thread:free` pairs joined by `/`, `na` before any thread
    /// reported.
    fn fields(&self) -> String {
        let st = if self.stacks.is_empty() {
            "na".to_string()
        } else {
            let pairs: Vec<String> = self
                .stacks
                .iter()
                .map(|(t, free)| format!("{}:{free}", t.name()))
                .collect();
            pairs.join("/")
        };
        let us = self.us.map_or_else(String::new, |us| format!(",us={us}"));
        format!(
            "free={},largest={},min={},mv={},mhz={},st={st}{us}",
            self.heap.free,
            self.heap.largest,
            self.heap.min,
            na(self.mv),
            na(self.mhz)
        )
    }
}

impl FieldLog {
    /// One `k=poll` line at `up_ms` (the log clock), the heap's reading being the timer's own
    /// moment. The timer is the cadence (`P_FLD_POLL_AWAKE`), so nothing is gated here.
    pub fn poll(&mut self, up_ms: u64, reading: &PollReading) {
        self.v4.poll_lines += 1;
        self.line(up_ms, "poll", &reading.fields());
    }
}

/// A reminder this long past its moment, with no alarm wake, is uncovered: a wake by the alarm
/// and the standby timer in the same minute is not.
const UNCOVERED_AFTER_S: i64 = 60;

/// What a timer wake reads of the platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StandbyFacts {
    /// The clock chip's time minus the system's, in ms, both as they were at the wake's start
    /// (the chip counts whole seconds).
    pub drift_ms: Option<i64>,
    /// The alarm the last sleep left in the chip.
    pub alarm: Option<UnixSecs>,
    /// The next pending reminder's moment, as the last sleep knew it.
    pub next: Option<UnixSecs>,
    /// The time now.
    pub utc: Option<UnixSecs>,
}

impl StandbyFacts {
    /// A reminder is due that no alarm wake took.
    pub fn uncovered(&self) -> bool {
        match (self.next, self.utc) {
            (Some(next), Some(utc)) => utc.get() - next.get() > UNCOVERED_AFTER_S,
            _ => false,
        }
    }
}

/// The keys a timer wake's line gains: `drift` (ms or `na`), `alm` (0 or 1), `for` (the alarm's
/// moment, `none` without one) and `uncov=1` only when a reminder is uncovered.
pub fn standby_keys(facts: &StandbyFacts) -> Vec<(String, String)> {
    let mut keys = vec![
        ("drift".to_string(), na(facts.drift_ms)),
        (
            "alm".to_string(),
            u8::from(facts.alarm.is_some()).to_string(),
        ),
        (
            "for".to_string(),
            facts
                .alarm
                .map_or_else(|| "none".to_string(), |a| a.get().to_string()),
        ),
    ];
    if facts.uncovered() {
        keys.push(("uncov".to_string(), "1".to_string()));
    }
    keys
}

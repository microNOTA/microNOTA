// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The organiser: the rounds of every memo, requests side by side, commits in recording order.
//!
//! [`Organiser`] is a pure state machine like the transcription's `Sync`: calls in, [`OrgOutput`]s
//! out, no clock and no I/O. A job is one memo, named by its recording id; its requests carry
//! `(job, round)`. The caller (the `App`) reads the transcript, calls [`Organiser::start`], sends
//! what comes out, feeds the answers back ([`Organiser::round1_answered`]) and applies each
//! [`Commit`] before confirming it ([`Organiser::committed`]): **one memo commits at a time and the
//! oldest memo first**, so a later memo's change meets the tasks an earlier memo created. Requests
//! are not held back by that order: up to the parallel limit run at once and a finished memo waits
//! as a result in RAM for its turn. Nothing is applied half-way: a memo that fails, is cancelled or
//! is cut off by the session's end leaves nothing but its state mark.
//!
//! A round-1 answer that reports changes needs the follow-up round: the job waits until it is the
//! oldest and no commit is open, so the candidates include what the older memos created, asks the
//! caller for them ([`OrgOutput::NeedOffers`]) and sends one follow-up with all of its changes. A
//! follow-up that contradicts itself is sent once more; when `P_ORG_ROUNDS` are used up what is
//! unresolved becomes a question, never a guess. An answer to a question
//! ([`Organiser::start_answer`]) takes one round and commits in the same order. A transient failure
//! counts a try and returns the memo to *queued*; the caller starts it again when its turn comes
//! (`OrgQueue::next` with [`Organiser::tries`]). Nothing the model wrote is printed by `Debug`.
//!
//! The tries are the transcription's [`Tries`] (`P_ORG_TRIES`,
//! `P_ORG_TIMEOUT`), the clock comes in through [`Organiser::at`]. A failed attempt counts by how far it
//! got: an unreached one for nothing, a timed-out one is the memo's last of the session, an answered
//! one goes again after its own wait within the cap and the memo's session budget. A refused or late
//! commit, a reply that cannot be used and a thread that ended ([`Organiser::lost`]) count as answered.

use std::collections::BTreeMap;
use std::fmt;
use std::mem;

use crate::agenda::model::QuestionId;
#[cfg(feature = "fieldlog")]
use crate::organise::answer::check::DateRes;
use crate::organise::answer::check::{check, ChangeItem, CheckCtx, Checked};
use crate::organise::answer::{OrgOutcome, OrgReason};
use crate::organise::limits::Limits;
use crate::organise::queue::OrgState;
use crate::organise::request::{
    self, round1, Candidate, CandidateSet, Candidates, Context, Pending, Unsendable,
};
use crate::organise::resolve::{
    self, AnswerVerdict, Inconsistent, Offer, Offers, Resolved, Verdict,
};
use crate::organise::schema::{AnswerRound, ChangeDraft, FollowUp, Round1};
use crate::params::{
    P_EDIT_CANDIDATES, P_ORG_PARALLEL, P_ORG_ROUNDS, P_ORG_TIMEOUT, P_ORG_TRIES, P_TX_RETRY_WAIT,
};
use crate::recording::RecordingId;
use crate::time::{Millis, UnixSecs};
use crate::transcribe::answer::{Class, NetKind, Problem, Reach, Transient};
use crate::tries::{Failure, Settled, Tries};
use crate::usage::Usage;

/// The follow-up is a second request: a memo must be allowed at least two.
const _: () = assert!(P_ORG_ROUNDS >= 2);

/// Which request a body is, so the executor reads the answer as the right type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wire {
    /// Round 1 of a memo: read as [`Round1`], answer with [`Organiser::round1_answered`].
    Round1,
    /// The follow-up with candidates: [`FollowUp`], [`Organiser::follow_up_answered`].
    FollowUp,
    /// An answer to a question: [`AnswerRound`], [`Organiser::answer_answered`].
    Answer,
}

/// What the app tells the `org` thread. A job is the memo's recording id.
#[derive(Clone, PartialEq, Eq)]
pub enum OrgCmd {
    /// Send this body as the job's request of this round (1-based).
    Send {
        job: RecordingId,
        round: u8,
        wire: Wire,
        body: Vec<u8>,
    },
    /// Drop the request in flight for this job; its answer is not wanted.
    Cancel(RecordingId),
    /// The session is over: stop the `org` thread and close its connections. Sent by the
    /// app, never by the organiser.
    End,
}

impl fmt::Debug for OrgCmd {
    /// A body holds the transcript: its size only.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OrgCmd::Send {
                job,
                round,
                wire,
                body,
            } => write!(
                f,
                "Send(job {}, round {round}, {wire:?}, <{} B>)",
                job.number(),
                body.len()
            ),
            OrgCmd::Cancel(job) => write!(f, "Cancel(job {})", job.number()),
            OrgCmd::End => f.write_str("End"),
        }
    }
}

/// A memo's finished organising, to be stored together: the checked result of round 1
/// and the verdict on each of its changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub memo: RecordingId,
    pub result: Checked,
    /// One per `result.changes`, in order; empty where the memo asked for no change.
    pub changes: Vec<Resolved>,
    /// What all the memo's requests of the session cost, the failed ones too.
    pub usage: Usage,
}

/// An answer to a question, organised: the caller applies the verdict to the question,
/// then confirms with [`Organiser::committed`] under the answer recording's id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerCommit {
    pub answer: RecordingId,
    pub question: QuestionId,
    pub verdict: AnswerVerdict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrgOutput {
    /// A command for the `org` thread.
    Send(OrgCmd),
    /// The memo's changes need candidates: answer with [`Organiser::offers`], built from the agenda as
    /// it is now (everything older has committed). `sets` are the lists the changes look in.
    NeedOffers {
        memo: RecordingId,
        sets: Vec<CandidateSet>,
    },
    /// Apply and store this result, then call [`Organiser::committed`] (or [`Organiser::commit_failed`]).
    Commit(Box<Commit>),
    /// Apply this answer's verdict, then call [`Organiser::committed`] (or [`Organiser::commit_failed`]).
    AnswerCommit(Box<AnswerCommit>),
    /// The state to record for the memo (`OrgQueue::mark`, and the `.OGS` line for *queued* and *failed*).
    Mark(RecordingId, OrgState),
    /// The key was rejected or the credit is gone: the memo is *queued* again, no try is
    /// counted, and the organiser sends nothing more until [`Organiser::abort`].
    Problem(Problem),
    /// The last job is gone: the caller starts the next queued memo or lets the session end.
    Ended,
}

/// What an answer to a question needs to be organised.
#[derive(Debug, Clone, Copy)]
pub struct AnswerTo<'a> {
    pub question: QuestionId,
    /// The question as asked; empty where the device worded it.
    pub text: &'a str,
    pub pending: Pending<'a>,
    /// For a pending change, the list its candidates are numbered in (the question's own, or a fresh
    /// one).
    pub offers: Option<(CandidateSet, &'a [Offer])>,
}

/// What is left of a finished job until its commit.
#[derive(Clone, PartialEq, Eq)]
enum Finished {
    Memo(Box<Checked>, Vec<Resolved>),
    Answer(AnswerCommit),
}

#[derive(Clone, PartialEq, Eq)]
enum Stage {
    /// Its body is built; no request slot is free.
    Waiting(Vec<u8>),
    /// Request sent, answer awaited.
    InFlight,
    /// Round 1 reported changes; the follow-up starts when this job is the oldest.
    NeedsFollowUp,
    /// [`OrgOutput::NeedOffers`] is out.
    AwaitingOffers,
    /// Answered and checked; commits when every older job is done.
    Ready(Box<Finished>),
    /// Handed out as a commit, not yet confirmed.
    Committing,
}

impl fmt::Debug for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Stage::Waiting(_) => "Waiting",
            Stage::InFlight => "InFlight",
            Stage::NeedsFollowUp => "NeedsFollowUp",
            Stage::AwaitingOffers => "AwaitingOffers",
            Stage::Ready(_) => "Ready",
            Stage::Committing => "Committing",
        })
    }
}

/// What a job keeps between its rounds.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Held {
    None,
    /// Round 1's checked result and, once asked for, the offers the follow-up was numbered with.
    Memo {
        checked: Box<Checked>,
        offers: Offers,
    },
    Answer {
        question: QuestionId,
        /// The question holds a change: `match` must name one of `offers`.
        change: bool,
        offers: Vec<Offer>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Job {
    stage: Stage,
    /// The round of the request waiting, in flight or last answered (1-based).
    round: u8,
    wire: Wire,
    /// The summary and item limits of a memo's round 1, from its transcript's length;
    /// the check takes them when the answer comes.
    limits: Limits,
    held: Held,
    /// [`request::recorded_block`] of a memo's recording, for its follow-up; empty for an answer.
    recorded: String,
}

impl Job {
    /// Its first request has gone out: the tries count an attempt of it.
    fn begun(&self) -> bool {
        self.round > 1 || !matches!(self.stage, Stage::Waiting(_))
    }
}

/// The rounds of every memo being organised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Organiser {
    parallel: u8,
    /// Oldest recording first: the order commits are made in.
    jobs: BTreeMap<RecordingId, Job>,
    tries: Tries,
    /// The moment of the call being handled, and the wall clock when it is set.
    now: Millis,
    utc: Option<UnixSecs>,
    halted: bool,
    /// No request goes out until [`Organiser::set_paused`] lifts it; jobs wait.
    paused: bool,
    /// What each job's requests cost so far, kept over a requeue so the
    /// memo's sum has every try of the session; handed out with its commit, dropped at `abort`.
    spent: BTreeMap<RecordingId, Usage>,
    /// How the dates of each checked round 1 were resolved, until the field log takes them.
    #[cfg(feature = "fieldlog")]
    dates: Vec<(RecordingId, Vec<DateRes>)>,
}

impl Default for Organiser {
    fn default() -> Organiser {
        Organiser::new(P_ORG_PARALLEL)
    }
}

impl Organiser {
    /// At most `parallel` requests in flight (`P_ORG_PARALLEL`; at least one).
    pub fn new(parallel: u8) -> Organiser {
        Organiser {
            parallel: parallel.max(1),
            jobs: BTreeMap::new(),
            tries: Tries::new(P_ORG_TRIES, P_ORG_TIMEOUT),
            now: Millis::ZERO,
            utc: None,
            halted: false,
            paused: false,
            spent: BTreeMap::new(),
            #[cfg(feature = "fieldlog")]
            dates: Vec::new(),
        }
    }

    /// What the request just answered for `job` cost; added to the memo's sum for its commit. The
    /// caller counts it in the month apart (`Effect::Usage`).
    pub fn counted(&mut self, job: RecordingId, usage: &Usage) {
        if !usage.is_zero() {
            self.spent.entry(job).or_default().add(usage);
        }
    }

    /// The moment the following calls happen at, and the wall clock if it is set: what the tries
    /// measure a memo's session budget and waits with. The caller sets it before every call.
    pub fn at(&mut self, now: Millis, utc: Option<UnixSecs>) {
        self.now = now;
        self.utc = utc;
    }

    /// The attempts of this session, for `OrgQueue::next`.
    pub fn tries(&self) -> &Tries {
        &self.tries
    }

    /// The memo's failed session, once: `stored` is the failed sessions in a row
    /// its line holds. `None` when this session did not fail it in a way that counts.
    pub fn settle_tries(&mut self, memo: RecordingId, stored: u8) -> Option<Settled> {
        self.tries.settle(memo, stored)
    }

    /// A memo is being worked on or waits for its commit: the session is held.
    pub fn busy(&self) -> bool {
        !self.jobs.is_empty()
    }

    /// Requests sent whose answer has not come.
    pub fn in_flight(&self) -> usize {
        self.count(|stage| matches!(stage, Stage::InFlight))
    }

    /// Whether the caller should start another memo now: fewer than the limit are sent or waiting
    /// for a slot, and no service problem stopped the session.
    pub fn has_room(&self) -> bool {
        !self.halted
            && !self.paused
            && self.count(|stage| matches!(stage, Stage::Waiting(_) | Stage::InFlight))
                < usize::from(self.parallel)
    }

    /// Holds back every request (a capture beside web mode) or lets them go: the jobs keep
    /// their place, no try is spent, and what is due goes out at once when the hold ends. A request in
    /// flight is not touched.
    pub fn set_paused(&mut self, paused: bool) -> Vec<OrgOutput> {
        let mut out = Vec::new();
        if self.paused != paused {
            self.paused = paused;
            if !paused {
                self.pump(&mut out);
            }
        }
        out
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    fn count(&self, pred: impl Fn(&Stage) -> bool) -> usize {
        self.jobs.values().filter(|job| pred(&job.stage)).count()
    }

    /// Takes a memo up: round 1 is sent now or as soon as a slot is free, oldest memo first. The memo
    /// is *working*; one without a usable transcript is *failed* at once. Nothing happens for a memo
    /// that is already a job or after a service problem.
    pub fn start(
        &mut self,
        memo: RecordingId,
        transcript: Option<&str>,
        ctx: &Context,
    ) -> Vec<OrgOutput> {
        let body = transcript.map_or(Err(Unsendable::NoTranscript), |text| round1(ctx, text));
        let limits = transcript.map_or(Limits::SHORT, |text| Limits::of(text.len()));
        self.begin(
            memo,
            body,
            (Wire::Round1, limits),
            Held::None,
            request::recorded_block(ctx),
        )
    }

    /// Takes the recording of an answer up: one round with its question as context. The
    /// job is named by the answer recording; its question ends it, never an *organised* mark.
    pub fn start_answer(
        &mut self,
        answer: RecordingId,
        to: &AnswerTo,
        transcript: Option<&str>,
        ctx: &Context,
    ) -> Vec<OrgOutput> {
        let list = to.offers.map_or(&[][..], |(_, list)| list);
        let list = &list[..list.len().min(P_EDIT_CANDIDATES)];
        let shown: Vec<Candidate> = list.iter().map(|offer| offer.shown.clone()).collect();
        let candidates = to.offers.map(|(set, _)| (set, shown.as_slice()));
        let body = transcript.map_or(Err(Unsendable::NoTranscript), |text| {
            request::answer(ctx, to.text, to.pending, candidates, text)
        });
        let held = Held::Answer {
            question: to.question,
            change: matches!(to.pending, Pending::Change(_)),
            offers: list.to_vec(),
        };
        self.begin(
            answer,
            body,
            (Wire::Answer, Limits::SHORT),
            held,
            String::new(),
        )
    }

    fn begin(
        &mut self,
        job: RecordingId,
        body: Result<Vec<u8>, Unsendable>,
        (wire, limits): (Wire, Limits),
        held: Held,
        recorded: String,
    ) -> Vec<OrgOutput> {
        if self.halted || self.jobs.contains_key(&job) {
            return Vec::new();
        }
        let mut out = vec![OrgOutput::Mark(job, OrgState::Working)];
        // A job that cannot be sent is *working* and *failed* in the same breath.
        let failed = match body {
            Ok(body) => {
                let stage = Stage::Waiting(body);
                self.jobs.insert(
                    job,
                    Job {
                        stage,
                        round: 1,
                        wire,
                        limits,
                        held,
                        recorded,
                    },
                );
                None
            }
            Err(Unsendable::TooLong) => Some(OrgReason::TooLong),
            Err(Unsendable::NoTranscript) => Some(OrgReason::NoTranscript),
        };
        if let Some(reason) = failed {
            out.push(OrgOutput::Mark(job, OrgState::Failed(reason)));
        }
        self.advance(&mut out);
        out
    }

    /// The date resolutions of the rounds checked since the last call (the field log's `k=date`).
    #[cfg(feature = "fieldlog")]
    pub fn take_dates(&mut self) -> Vec<(RecordingId, Vec<DateRes>)> {
        std::mem::take(&mut self.dates)
    }

    /// The answer to round 1 of `job` (stale answers, of a cancelled job or another round, are ignored).
    pub fn round1_answered(
        &mut self,
        job: RecordingId,
        round: u8,
        outcome: OrgOutcome<Round1>,
        ctx: &CheckCtx,
    ) -> Vec<OrgOutput> {
        if !self.expects(job, round, Wire::Round1) {
            return Vec::new();
        }
        let limits = self.jobs.get(&job).map_or(Limits::SHORT, |j| j.limits);
        let mut out = Vec::new();
        if let Some(draft) = self.take(job, outcome, &mut out) {
            let checked = check(draft, ctx, limits);
            #[cfg(feature = "fieldlog")]
            if let Ok(checked) = &checked {
                self.dates.push((job, checked.resolutions.clone()));
            }
            match checked {
                Ok(checked) if checked.changes.is_empty() => {
                    self.ready(job, Finished::Memo(Box::new(checked), Vec::new()));
                }
                Ok(checked) => self.hold_for_follow_up(job, checked),
                Err(_) => self.requeue(job, &mut out, Some(unusable())),
            }
        }
        self.advance(&mut out);
        out
    }

    /// The candidates for the memo's follow-up, asked for by [`OrgOutput::NeedOffers`]: one follow-up
    /// with all of its changes goes out as soon as a slot is free.
    pub fn offers(&mut self, memo: RecordingId, offers: Offers) -> Vec<OrgOutput> {
        let mut out = Vec::new();
        let Some(job) = self.jobs.get_mut(&memo) else {
            return out;
        };
        let Held::Memo {
            checked,
            offers: slot,
        } = &mut job.held
        else {
            return out;
        };
        if job.stage != Stage::AwaitingOffers {
            return out;
        }
        *slot = offers;
        job.stage = Stage::Waiting(follow_up_body(&job.recorded, checked, slot));
        job.round += 1;
        job.wire = Wire::FollowUp;
        self.advance(&mut out);
        out
    }

    /// The answer to the follow-up of `job`. A reply that contradicts itself is sent once more; with
    /// `P_ORG_ROUNDS` used up, what is unresolved becomes a question.
    pub fn follow_up_answered(
        &mut self,
        job: RecordingId,
        round: u8,
        outcome: OrgOutcome<FollowUp>,
    ) -> Vec<OrgOutput> {
        if !self.expects(job, round, Wire::FollowUp) {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let Some(reply) = self.take(job, outcome, &mut out) {
            self.read_follow_up(job, &reply);
        }
        self.advance(&mut out);
        out
    }

    fn read_follow_up(&mut self, job: RecordingId, reply: &FollowUp) {
        let Some(entry) = self.jobs.get_mut(&job) else {
            return;
        };
        let verdicts = match &entry.held {
            Held::Memo { checked, offers } => {
                match resolve::follow_up(&checked.changes, offers, reply)
                    .into_iter()
                    .collect::<Result<Vec<Verdict>, Inconsistent>>()
                {
                    Ok(verdicts) => verdicts,
                    Err(Inconsistent) if entry.round < P_ORG_ROUNDS => {
                        entry.stage =
                            Stage::Waiting(follow_up_body(&entry.recorded, checked, offers));
                        entry.round += 1;
                        return;
                    }
                    Err(Inconsistent) => resolve::settle(&checked.changes, offers, reply),
                }
            }
            _ => return,
        };
        if let Held::Memo { checked, .. } = mem::replace(&mut entry.held, Held::None) {
            let resolved = verdicts
                .into_iter()
                .enumerate()
                .map(|(change, verdict)| Resolved { change, verdict })
                .collect();
            entry.stage = Stage::Ready(Box::new(Finished::Memo(checked, resolved)));
        }
    }

    /// The answer to an answer recording's round (stale ones are ignored). A reply that cannot be read
    /// is a bad answer: *queued* again with a try counted, nothing applied.
    pub fn answer_answered(
        &mut self,
        job: RecordingId,
        round: u8,
        outcome: OrgOutcome<AnswerRound>,
    ) -> Vec<OrgOutput> {
        if !self.expects(job, round, Wire::Answer) {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let Some(reply) = self.take(job, outcome, &mut out) {
            match self.read_answer(job, &reply) {
                Some(commit) => self.ready(job, Finished::Answer(commit)),
                None => self.requeue(job, &mut out, Some(unusable())),
            }
        }
        self.advance(&mut out);
        out
    }

    fn read_answer(&self, job: RecordingId, reply: &AnswerRound) -> Option<AnswerCommit> {
        let Some(Job {
            held:
                Held::Answer {
                    question,
                    change,
                    offers,
                },
            ..
        }) = self.jobs.get(&job)
        else {
            return None;
        };
        let verdict = resolve::answer_round(change.then_some(offers.as_slice()), reply).ok()?;
        Some(AnswerCommit {
            answer: job,
            question: *question,
            verdict,
        })
    }

    /// The job's commit is applied and stored: a memo is *organised*; an answer's question ends it,
    /// so no mark follows (the caller removes the entry).
    pub fn committed(&mut self, job: RecordingId) -> Vec<OrgOutput> {
        let mut out = Vec::new();
        if self.committing(job) {
            self.tries.forget(job);
            let answer = self
                .jobs
                .remove(&job)
                .is_some_and(|entry| entry.wire == Wire::Answer);
            if !answer {
                out.push(OrgOutput::Mark(job, OrgState::Organised));
            }
            self.advance(&mut out);
        }
        out
    }

    /// The card refused the job's commit: nothing is kept, it is *queued* and the try counts (the
    /// service answered, the device failed after).
    pub fn commit_failed(&mut self, job: RecordingId) -> Vec<OrgOutput> {
        let mut out = Vec::new();
        if self.committing(job) {
            self.requeue(job, &mut out, Some(device_failed()));
            self.advance(&mut out);
        }
        out
    }

    /// The agenda refused the job's commit because it is full: nothing is kept,
    /// no try is counted and the job is not tried again in this session. It is *failed* with
    /// [`OrgReason::AgendaFull`]; the page's organise action queues it again.
    pub fn commit_full(&mut self, job: RecordingId) -> Vec<OrgOutput> {
        let mut out = Vec::new();
        if self.committing(job) {
            self.finish(job, OrgState::Failed(OrgReason::AgendaFull), &mut out);
            self.advance(&mut out);
        }
        out
    }

    fn committing(&self, job: RecordingId) -> bool {
        matches!(self.jobs.get(&job), Some(entry) if entry.stage == Stage::Committing)
    }

    /// The memo was deleted: its request is dropped and its answer, finished or not,
    /// is discarded; no state is marked (the recording is gone). A commit already handed out is
    /// the app's to undo.
    pub fn cancel(&mut self, memo: RecordingId) -> Vec<OrgOutput> {
        let mut out = Vec::new();
        self.spent.remove(&memo);
        self.tries.forget(memo);
        match self.jobs.remove(&memo) {
            Some(Job {
                stage: Stage::InFlight,
                ..
            }) => out.push(OrgOutput::Send(OrgCmd::Cancel(memo))),
            Some(_) => {}
            None => return out,
        }
        self.advance(&mut out);
        out
    }

    /// The `org` thread ended under the session: each open job is *queued* again and counts as an
    /// answered failure, each with its own wait; the session goes on with the tries
    /// it has. What the failure cost is kept.
    pub fn lost(&mut self) -> Vec<OrgOutput> {
        let mut out = Vec::new();
        let open: Vec<RecordingId> = self
            .jobs
            .iter()
            .filter(|(_, job)| job.stage != Stage::Committing)
            .map(|(id, _)| *id)
            .collect();
        for id in open {
            let begun = self.jobs.remove(&id).is_some_and(|job| job.begun());
            if begun {
                self.requeue_counted(id, device_failed(), &mut out);
            } else {
                out.push(OrgOutput::Mark(id, OrgState::Queued));
            }
        }
        self.advance(&mut out);
        out
    }

    /// The session ends: every job that is not being committed is *queued* again and its request
    /// dropped; the tries and a service problem are forgotten (what failed was settled before, by
    /// [`Organiser::settle_tries`]).
    pub fn abort(&mut self) -> Vec<OrgOutput> {
        let mut out = Vec::new();
        let open: Vec<RecordingId> = self
            .jobs
            .iter()
            .filter(|(_, job)| job.stage != Stage::Committing)
            .map(|(id, _)| *id)
            .collect();
        for id in open {
            let Some(job) = self.jobs.remove(&id) else {
                continue;
            };
            if job.stage == Stage::InFlight {
                out.push(OrgOutput::Send(OrgCmd::Cancel(id)));
            }
            out.push(OrgOutput::Mark(id, OrgState::Queued));
        }
        self.tries.clear();
        self.spent.clear();
        self.halted = false;
        if !out.is_empty() {
            self.settle(&mut out);
        }
        out
    }

    /// Whether `job` has a request of this round and kind in flight.
    fn expects(&self, job: RecordingId, round: u8, wire: Wire) -> bool {
        matches!(
            self.jobs.get(&job),
            Some(entry) if entry.stage == Stage::InFlight && entry.round == round && entry.wire == wire
        )
    }

    /// The reply's answer, or `None` after a failure class has been handled.
    fn take<T>(
        &mut self,
        job: RecordingId,
        outcome: OrgOutcome<T>,
        out: &mut Vec<OrgOutput>,
    ) -> Option<T> {
        match outcome {
            OrgOutcome::Answer(answer) => return Some(answer),
            OrgOutcome::Transient(t) => self.requeue(job, out, Some(of_transient(&t))),
            OrgOutcome::ServiceProblem(problem) => {
                self.requeue(job, out, None);
                self.halt(problem, out);
            }
            OrgOutcome::MemoPermanent(reason) => self.finish(job, OrgState::Failed(reason), out),
            OrgOutcome::SchemaRejected => {
                self.finish(job, OrgState::Failed(OrgReason::BadAnswer), out);
            }
            OrgOutcome::Incomplete => {
                // the job leaves, or `busy` holds the session for a memo that will not be sent again
                // in it
                self.requeue(job, out, Some(cut()));
                self.tries.end_session(job);
            }
        }
        None
    }

    fn ready(&mut self, job: RecordingId, done: Finished) {
        if let Some(entry) = self.jobs.get_mut(&job) {
            entry.held = Held::None;
            entry.stage = Stage::Ready(Box::new(done));
        }
    }

    fn hold_for_follow_up(&mut self, job: RecordingId, checked: Checked) {
        if let Some(entry) = self.jobs.get_mut(&job) {
            entry.held = Held::Memo {
                checked: Box::new(checked),
                offers: Offers::default(),
            };
            entry.stage = Stage::NeedsFollowUp;
        }
    }

    /// A job leaves with a final state.
    fn finish(&mut self, job: RecordingId, state: OrgState, out: &mut Vec<OrgOutput>) {
        self.jobs.remove(&job);
        self.tries.forget(job);
        out.push(OrgOutput::Mark(job, state));
    }

    /// A job goes back to *queued*; a `failure` counts its attempt, `None` takes the attempt back
    /// (a service problem: nothing is the memo's fault).
    fn requeue(&mut self, job: RecordingId, out: &mut Vec<OrgOutput>, failure: Option<Failure>) {
        self.jobs.remove(&job);
        match failure {
            Some(failure) => self.requeue_counted(job, failure, out),
            None => {
                self.tries.withdraw(job);
                out.push(OrgOutput::Mark(job, OrgState::Queued));
            }
        }
    }

    fn requeue_counted(&mut self, job: RecordingId, failure: Failure, out: &mut Vec<OrgOutput>) {
        self.tries.failed(job, failure, self.now, self.utc);
        out.push(OrgOutput::Mark(job, OrgState::Queued));
    }

    /// A service problem: the jobs that have not been sent go back to *queued*, and nothing else is sent.
    fn halt(&mut self, problem: Problem, out: &mut Vec<OrgOutput>) {
        self.halted = true;
        let unsent: Vec<RecordingId> = self
            .jobs
            .iter()
            .filter(|(_, job)| {
                matches!(
                    job.stage,
                    Stage::Waiting(_) | Stage::NeedsFollowUp | Stage::AwaitingOffers
                )
            })
            .map(|(id, _)| *id)
            .collect();
        for job in unsent {
            if self.jobs.remove(&job).is_some_and(|entry| entry.begun()) {
                self.tries.withdraw(job);
            }
            out.push(OrgOutput::Mark(job, OrgState::Queued));
        }
        out.push(OrgOutput::Problem(problem));
    }

    /// What every handled input ends with: requests and commits that are due, then the end.
    fn advance(&mut self, out: &mut Vec<OrgOutput>) {
        self.pump(out);
        self.settle(out);
    }

    /// Last output of a call that handled its input: no job left means [`OrgOutput::Ended`].
    fn settle(&self, out: &mut Vec<OrgOutput>) {
        if self.jobs.is_empty() {
            out.push(OrgOutput::Ended);
        }
    }

    /// Sends what a free slot allows (oldest first), asks for the oldest follow-up's candidates and
    /// hands out the next commit, if it is due.
    fn pump(&mut self, out: &mut Vec<OrgOutput>) {
        while !self.halted && !self.paused && self.in_flight() < usize::from(self.parallel) {
            let Some(id) = self
                .jobs
                .iter()
                .find_map(|(id, job)| matches!(job.stage, Stage::Waiting(_)).then_some(*id))
            else {
                break;
            };
            let Some(job) = self.jobs.get_mut(&id) else {
                break;
            };
            let Stage::Waiting(body) = mem::replace(&mut job.stage, Stage::InFlight) else {
                break;
            };
            if job.round == 1 {
                self.tries.begin(id, self.now);
            }
            out.push(OrgOutput::Send(OrgCmd::Send {
                job: id,
                round: job.round,
                wire: job.wire,
                body,
            }));
        }
        self.request_offers(out);
        self.hand_out_commit(out);
    }

    /// The oldest job asks for its candidates when no commit is open: everything older has been
    /// applied, so a change meets the tasks and events the earlier memos created.
    fn request_offers(&mut self, out: &mut Vec<OrgOutput>) {
        if self.halted || self.jobs.values().any(|job| job.stage == Stage::Committing) {
            return;
        }
        let Some((&memo, job)) = self.jobs.iter_mut().next() else {
            return;
        };
        if job.stage != Stage::NeedsFollowUp {
            return;
        }
        let Held::Memo { checked, .. } = &job.held else {
            return;
        };
        let sets = sets_of(&checked.changes);
        job.stage = Stage::AwaitingOffers;
        out.push(OrgOutput::NeedOffers { memo, sets });
    }

    /// The oldest job commits when it is ready and no commit is open.
    fn hand_out_commit(&mut self, out: &mut Vec<OrgOutput>) {
        let Some((&memo, job)) = self.jobs.iter_mut().next() else {
            return;
        };
        if !matches!(job.stage, Stage::Ready(_)) {
            return;
        }
        if let Stage::Ready(done) = mem::replace(&mut job.stage, Stage::Committing) {
            out.push(match *done {
                Finished::Memo(result, changes) => OrgOutput::Commit(Box::new(Commit {
                    memo,
                    result: *result,
                    changes,
                    usage: self.spent.remove(&memo).unwrap_or_default(),
                })),
                Finished::Answer(commit) => {
                    self.spent.remove(&memo);
                    OrgOutput::AnswerCommit(Box::new(commit))
                }
            });
        }
    }
}

/// A failed request of the service: by how far it got, its wait is the one it asked for.
fn of_transient(failure: &Transient) -> Failure {
    Failure {
        class: Class::of(failure),
        reach: failure.reach,
        wait: failure.retry_after.unwrap_or(P_TX_RETRY_WAIT),
    }
}

/// The service answered with something that cannot be used (a reply the check refuses): counted, tried
/// again at once while the cap and the budget allow.
fn unusable() -> Failure {
    Failure {
        class: Class::http(200),
        reach: Reach::Answered,
        wait: Millis::ZERO,
    }
}

/// The service cut the answer at the output limit: counted, and the same request would be
/// cut again, so the caller ends the memo's session.
fn cut() -> Failure {
    Failure {
        class: Class::Incomplete,
        reach: Reach::Answered,
        wait: Millis::ZERO,
    }
}

/// The service answered and the device failed after it (a refused commit, a thread that ended).
fn device_failed() -> Failure {
    Failure {
        class: Class::Net(NetKind::Source),
        reach: Reach::Answered,
        wait: P_TX_RETRY_WAIT,
    }
}

/// The candidate lists the changes look in, each once, in the order first used.
fn sets_of(changes: &[ChangeItem]) -> Vec<CandidateSet> {
    let mut sets = Vec::new();
    for change in changes {
        let set = CandidateSet::of(change.kind);
        if !sets.contains(&set) {
            sets.push(set);
        }
    }
    sets
}

/// The one follow-up request: every change, with the lists they need.
fn follow_up_body(recorded: &str, checked: &Checked, offers: &Offers) -> Vec<u8> {
    let drafts: Vec<ChangeDraft> = checked
        .changes
        .iter()
        .map(|change| ChangeDraft {
            kind: change.kind,
            phrase: change.phrase.clone(),
            all: change.all,
            new_date: change.new_date.map(|date| date.to_string()),
            new_time: change.new_time.map(|time| time.to_string()),
            day_part: None,
            weekend: false,
            date_origin: change.origin,
        })
        .collect();
    let open_tasks = offers.shown(CandidateSet::OpenTasks);
    let done_tasks = offers.shown(CandidateSet::DoneTasks);
    let events = offers.shown(CandidateSet::Events);
    let items = offers.shown(CandidateSet::Items);
    request::follow_up(
        recorded,
        &drafts,
        &Candidates {
            open_tasks: &open_tasks,
            done_tasks: &done_tasks,
            events: &events,
            items: &items,
        },
    )
}

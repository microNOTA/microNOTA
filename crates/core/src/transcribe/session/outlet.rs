// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The outlet's phase of the session machine.
//!
//! Where the session would end for want of work ([`Sync::outlet_or_end`]) it enters `Closing`: the
//! transcription connection (`TxCmd::Close`) and the organising thread (`SyncOutput::CloseOrg`) go
//! first, so the outlet's TLS client is the only one. Then one request after the other, each built
//! by the `store` and sent by the `tx` thread: `Testing` first when the page's Send test waits (no
//! line, no try, no delivery), `Delivering` per batch (the last carries the pull when it is due),
//! `Audio` per entry (the `store` builds the `meta` part of the oldest entry, the `app` answers
//! `None` itself while
//! **send audio** is off, and a failed request is built again, so the switch is looked at before
//! every try), `Pulling` when no delivery carried the pull, then the session ends. Before each
//! request the phase asks whether to go on ([`Sync::go_on`]): a stop (battery) ends it, a memo
//! queued meanwhile returns the machine to transcription, and the phase comes again before the end.
//!
//! A capture while web mode runs (`OutletWork::capture`) holds the phase: it makes no
//! request until the capture ends, and a request in flight is dropped (`TxCmd::Hold`) without a
//! try, then made again whole (same ids). Transcription goes on, as for the organiser.
//!
//! `P_OUT_TRIES` failed requests per session end the phase with the outbox waiting; a problem
//! (token, URL, certificate, …) ends it too and is kept by the `store`. A card error building a
//! body is no failed request and counts no try. The awake limit ends the phase like any step.
//!
//! Gate: `Sync::outlet_gate(capture, at)` answers `OutStep::Held(Resume)`, `TxCmd::Hold`
//! is reply-less and counted in the `tx` thread's `holds`, and `OutletOut::TestWaits` tells a waiting test.
//! Phase: `Closing`, `Delivering`, `Audio`, `Pulling`; `built`, `build_failed`,
//! `outlet_replied`, `tx_closed`, `org_closed`, `set_audio`, `set_outlet`; `TxCmd::{Close, Deliver, Pull,
//! Audio}`, `TxEvent::{Closed, Outlet}` and `EndReason::OutletFailed`.
//!
//! `is_online` is false in the phase on purpose (no organising request starts in it).

use super::{EndReason, Now, State, Sync, SyncOutput, TxCmd};
use crate::outlet::answer::{Answer, TryAgain, Why};
use crate::outlet::phase::{
    Ask, AudioRequest, OutletOut, OutletWork, Reply, Request, Sent, Settle,
};
use crate::outlet::wire::CommandBatch;
use crate::params::{P_OUT_TRIES, P_TX_AWAKE_MAX, P_TX_RETRY_WAIT};

/// Where a request of the phase stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    /// The `store` builds the body.
    Building,
    /// The `tx` thread has it.
    Out,
    /// A try failed; the request is made again at `retry_at`.
    Waiting,
}

/// A step of the phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OutStep {
    /// `Close` and the `org` thread's end are out; each flag is an answer still missing.
    Closing { tx: bool, org: bool },
    /// The deliveries, a batch at a time.
    Delivering(Stage),
    /// The audio of one memo: the oldest entry, built, sent, and built again after a failure.
    Audio(Stage),
    /// A pull alone.
    Pulling(Stage),
    /// The page's test, which heads the phase.
    Testing(Stage),
    /// A capture holds the phase before the step that is named.
    Held(Resume),
}

/// Where a held phase goes on when the capture ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Resume {
    /// Before the connections are closed: the phase begins again.
    Open,
    Deliver,
    Audio,
    Pull,
}

impl OutStep {
    fn stage(&self) -> Option<Stage> {
        match self {
            OutStep::Closing { .. } | OutStep::Held(_) => None,
            OutStep::Delivering(s)
            | OutStep::Audio(s)
            | OutStep::Pulling(s)
            | OutStep::Testing(s) => Some(*s),
        }
    }

    fn at(&self, stage: Stage) -> OutStep {
        match self {
            OutStep::Closing { .. } | OutStep::Held(_) => self.clone(),
            OutStep::Delivering(_) => OutStep::Delivering(stage),
            OutStep::Audio(_) => OutStep::Audio(stage),
            OutStep::Pulling(_) => OutStep::Pulling(stage),
            OutStep::Testing(_) => OutStep::Testing(stage),
        }
    }
}

impl Sync {
    /// What the outlet has to send, as the application knows it now (call before the events that
    /// can end the session, like [`Sync::hold`]).
    pub fn set_outlet(&mut self, work: OutletWork) {
        self.outlet = work;
    }

    /// The outlet's phase runs.
    pub fn in_outlet(&self) -> bool {
        matches!(self.state, State::Outlet(_))
    }

    /// Nothing more to transcribe or organise: the outlet's phase when it has work or a pull is
    /// due, else the end.
    pub(super) fn outlet_or_end(&mut self, out: &mut Vec<SyncOutput>) {
        if !self.outlet.due(self.pulled) {
            return self.look_or_end(out);
        }
        if self.outlet.capture {
            self.state = State::Outlet(OutStep::Held(Resume::Open));
            return;
        }
        let tx = self.tx_up;
        self.state = State::Outlet(OutStep::Closing { tx, org: true });
        if tx {
            out.push(SyncOutput::Tx(TxCmd::Close));
        }
        out.push(SyncOutput::CloseOrg);
    }

    /// The `tx` thread dropped its connection (`TxEvent::Closed`).
    pub fn tx_closed(&mut self, at: &Now) -> Vec<SyncOutput> {
        let State::Outlet(OutStep::Closing { tx: true, org }) = self.state else {
            return self.conn_tx_closed(at);
        };
        self.state = State::Outlet(OutStep::Closing { tx: false, org });
        self.opened(at)
    }

    /// The `org` thread is gone, or never ran (the answer to [`SyncOutput::CloseOrg`]).
    pub fn org_closed(&mut self, at: &Now) -> Vec<SyncOutput> {
        let State::Outlet(OutStep::Closing { tx, org: true }) = self.state else {
            return self.conn_org_closed(at);
        };
        self.state = State::Outlet(OutStep::Closing { tx, org: false });
        self.opened(at)
    }

    /// Both connections are closed: the `tx` thread is started if no transcription did, and the
    /// first request is asked for.
    fn opened(&mut self, at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        if self.state
            != State::Outlet(OutStep::Closing {
                tx: false,
                org: false,
            })
        {
            return out;
        }
        if !self.tx_up {
            self.tx_up = true;
            out.push(SyncOutput::Tx(TxCmd::Begin));
        }
        self.deliver_next(at, &mut out);
        out
    }

    /// The checkpoint before each request. `false`: the phase does not go on (a stop ended the
    /// session, or a memo queued meanwhile is being sent).
    fn go_on(&mut self, resume: Resume, at: &Now, out: &mut Vec<SyncOutput>) -> bool {
        if let Some(reason) = self.stop {
            self.end_phase(reason, out);
            return false;
        }
        if self.next_queued(at).is_some() {
            self.next_memo(at, out);
            return false;
        }
        if self.outlet.capture {
            self.state = State::Outlet(OutStep::Held(resume));
            return false;
        }
        true
    }

    /// Ends the phase and the session; the `store` finishes what a card error left.
    fn end_phase(&mut self, reason: EndReason, out: &mut Vec<SyncOutput>) {
        out.push(SyncOutput::Outlet(OutletOut::Tidy));
        if reason == EndReason::Empty && self.stop.is_none() {
            return self.look_or_end(out);
        }
        self.finish(self.stop.unwrap_or(reason), out);
    }

    /// The test heads the next request. The `app` builds its body itself, so the
    /// step is asked for like the others and answered at once.
    fn test_next(&mut self, out: &mut Vec<SyncOutput>) {
        self.outlet.test = false;
        self.state = State::Outlet(OutStep::Testing(Stage::Building));
        out.push(SyncOutput::Outlet(OutletOut::Build(Ask::Test)));
    }

    fn deliver_next(&mut self, at: &Now, out: &mut Vec<SyncOutput>) {
        if !self.go_on(Resume::Deliver, at, out) {
            return;
        }
        if self.outlet.test {
            return self.test_next(out);
        }
        self.state = State::Outlet(OutStep::Delivering(Stage::Building));
        let pull = self.outlet.pull && !self.pulled;
        out.push(SyncOutput::Outlet(OutletOut::Build(Ask::Delivery { pull })));
    }

    fn audio_next(&mut self, at: &Now, out: &mut Vec<SyncOutput>) {
        if !self.go_on(Resume::Audio, at, out) {
            return;
        }
        if !self.outlet.audio {
            return self.pull_next(at, out);
        }
        self.state = State::Outlet(OutStep::Audio(Stage::Building));
        out.push(SyncOutput::Outlet(OutletOut::Build(Ask::Audio)));
    }

    fn pull_next(&mut self, at: &Now, out: &mut Vec<SyncOutput>) {
        if !self.go_on(Resume::Pull, at, out) {
            return;
        }
        if self.outlet.pull && !self.pulled {
            self.state = State::Outlet(OutStep::Pulling(Stage::Building));
            out.push(SyncOutput::Outlet(OutletOut::Build(Ask::Pull)));
        } else {
            self.end_phase(EndReason::Empty, out);
        }
    }

    /// The `store` built the request asked for (`None`: nothing is left to send).
    pub fn built(&mut self, request: Option<Request>, at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        match (self.state.clone(), request) {
            (State::Outlet(OutStep::Delivering(Stage::Building)), Some(_))
                if self.outlet.capture =>
            {
                self.state = State::Outlet(OutStep::Held(Resume::Deliver));
            }
            (State::Outlet(OutStep::Pulling(Stage::Building)), Some(_)) if self.outlet.capture => {
                self.state = State::Outlet(OutStep::Held(Resume::Pull));
            }
            (State::Outlet(OutStep::Delivering(Stage::Building)), Some(request)) => {
                self.asked_pull = request.pull;
                self.state = State::Outlet(OutStep::Delivering(Stage::Out));
                out.push(SyncOutput::Tx(TxCmd::Deliver(request)));
            }
            (State::Outlet(OutStep::Delivering(Stage::Building)), None) => {
                self.audio_next(at, &mut out);
            }
            (State::Outlet(OutStep::Pulling(Stage::Building)), Some(request)) => {
                self.asked_pull = true;
                self.state = State::Outlet(OutStep::Pulling(Stage::Out));
                out.push(SyncOutput::Tx(TxCmd::Pull(request)));
            }
            (State::Outlet(OutStep::Pulling(Stage::Building)), None) => {
                self.end_phase(EndReason::Empty, &mut out);
            }
            (State::Outlet(OutStep::Testing(Stage::Building)), Some(request)) => {
                self.state = State::Outlet(OutStep::Testing(Stage::Out));
                out.push(SyncOutput::Tx(TxCmd::Test(request)));
            }
            (State::Outlet(OutStep::Testing(Stage::Building)), None) => {
                self.end_phase(EndReason::Empty, &mut out);
            }
            _ => {}
        }
        out
    }

    /// The `store` built the audio request asked for (`None`: no entry may go now, the phase
    /// goes on to the pull).
    pub fn built_audio(&mut self, audio: Option<AudioRequest>, at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        if self.state != State::Outlet(OutStep::Audio(Stage::Building)) {
            return out;
        }
        match audio {
            _ if self.outlet.capture => {
                self.state = State::Outlet(OutStep::Held(Resume::Audio));
            }
            Some(request) => {
                self.state = State::Outlet(OutStep::Audio(Stage::Out));
                out.push(SyncOutput::Tx(TxCmd::Audio(request)));
            }
            None => self.pull_next(at, &mut out),
        }
        out
    }

    /// The `store` could not build the request: a card error, no failed request and no try. The
    /// outbox keeps everything; the phase and the session end.
    pub fn build_failed(&mut self) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        if matches!(
            self.state,
            State::Outlet(
                OutStep::Delivering(Stage::Building)
                    | OutStep::Audio(Stage::Building)
                    | OutStep::Pulling(Stage::Building)
                    | OutStep::Testing(Stage::Building)
            )
        ) {
            self.end_phase(EndReason::Empty, &mut out);
        }
        out
    }

    /// The `tx` thread's report of the request in flight. A report for another request is
    /// dropped.
    pub fn outlet_replied(&mut self, reply: Reply, at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        let State::Outlet(step) = self.state.clone() else {
            return out;
        };
        let expected = matches!(
            (&step, reply.sent),
            (OutStep::Delivering(Stage::Out), Sent::Delivery)
                | (OutStep::Pulling(Stage::Out), Sent::Pull)
                | (OutStep::Testing(Stage::Out), Sent::Test)
                | (OutStep::Audio(Stage::Out), Sent::Audio(_))
        );
        if !expected {
            return out;
        }
        out.push(SyncOutput::Outlet(OutletOut::Settle(Settle {
            sent: reply.sent,
            class: reply.answer.class(),
            status: reply.status,
        })));
        if reply.sent == Sent::Test {
            self.tested(&reply.answer, at, &mut out);
            return out;
        }
        match reply.answer {
            Answer::Delivered(commands) => self.sent_ok(&step, commands, at, &mut out),
            Answer::TryAgain(again) => self.sent_again(&step, again, at, &mut out),
            Answer::Problem(_) => self.end_phase(EndReason::Empty, &mut out),
        }
        out
    }

    /// The test's answer. It is no delivery and no try: whatever it was, the `store` has it
    /// (a pass lifts a problem). A pass goes on to the deliveries when the outlet is on (or only
    /// held by the problem it lifted), else the phase ends; any other answer ends the phase.
    fn tested(&mut self, answer: &Answer, at: &Now, out: &mut Vec<SyncOutput>) {
        let passed = matches!(answer, Answer::Delivered(_));
        if passed && self.outlet.delivers_after_test() {
            self.deliver_next(at, out);
        } else {
            self.end_phase(EndReason::Empty, out);
        }
    }

    fn sent_ok(
        &mut self,
        step: &OutStep,
        commands: Option<CommandBatch>,
        at: &Now,
        out: &mut Vec<SyncOutput>,
    ) {
        if std::mem::take(&mut self.asked_pull) {
            self.pulled = true;
            out.extend(commands.map(|batch| SyncOutput::Outlet(OutletOut::Commands(batch))));
        }
        match step {
            OutStep::Delivering(_) => self.deliver_next(at, out),
            OutStep::Audio(..) => self.audio_next(at, out),
            OutStep::Pulling(_)
            | OutStep::Testing(_)
            | OutStep::Closing { .. }
            | OutStep::Held(_) => {
                self.end_phase(EndReason::Empty, out);
            }
        }
    }

    /// One try used. With tries left the same request is made again after the wait; a wait the
    /// session cannot hold ends the phase.
    fn sent_again(&mut self, step: &OutStep, again: TryAgain, at: &Now, out: &mut Vec<SyncOutput>) {
        if again.why == Why::CertTime {
            self.clock_fault = true;
        }
        self.out_tries += 1;
        let wait = again.retry_after.unwrap_or(P_TX_RETRY_WAIT);
        if self.out_tries >= P_OUT_TRIES || wait > P_TX_AWAKE_MAX {
            return self.end_phase(EndReason::OutletFailed, out);
        }
        self.state = State::Outlet(step.at(Stage::Waiting));
        self.retry_at = Some(at.mono.saturating_add(wait));
    }

    /// The wait of a failed request ended: the request is made again.
    pub(super) fn outlet_deadline(&mut self, step: OutStep, at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        if step.stage() != Some(Stage::Waiting) || self.retry_at.is_none_or(|due| at.mono < due) {
            return out;
        }
        self.retry_at = None;
        match step {
            OutStep::Delivering(_) => self.deliver_next(at, &mut out),
            OutStep::Pulling(_) => self.pull_next(at, &mut out),
            OutStep::Audio(_) => self.audio_next(at, &mut out),
            OutStep::Testing(_) | OutStep::Closing { .. } | OutStep::Held(_) => {}
        }
        out
    }

    /// A capture started or ended while web mode runs; call
    /// it at the end of every event with the organiser's rule (`org_blocked`). A request in flight
    /// is dropped (`TxCmd::Hold`, no answer is waited for, no try is counted) and made again
    /// whole when the capture ends; a request being built is dropped when it arrives
    /// ([`Sync::built`]); the closing of the connections runs on to its checkpoint.
    pub fn outlet_gate(&mut self, capture: bool, at: &Now) -> Vec<SyncOutput> {
        self.outlet.capture = capture;
        let mut out = Vec::new();
        let State::Outlet(step) = self.state.clone() else {
            return out;
        };
        match (capture, step) {
            (true, OutStep::Delivering(Stage::Out | Stage::Waiting)) => {
                self.hold_request(Resume::Deliver, &mut out);
            }
            (true, OutStep::Pulling(Stage::Out | Stage::Waiting)) => {
                self.hold_request(Resume::Pull, &mut out);
            }
            (true, OutStep::Audio(Stage::Out | Stage::Waiting)) => {
                self.hold_request(Resume::Audio, &mut out);
            }
            (true, OutStep::Testing(Stage::Out)) => {
                self.outlet.test = true;
                out.push(SyncOutput::Outlet(OutletOut::TestWaits));
                self.hold_request(Resume::Deliver, &mut out);
            }
            (false, OutStep::Held(resume)) => match resume {
                Resume::Open => self.outlet_or_end(&mut out),
                Resume::Deliver => self.deliver_next(at, &mut out),
                Resume::Audio => self.audio_next(at, &mut out),
                Resume::Pull => self.pull_next(at, &mut out),
            },
            _ => {}
        }
        out
    }

    /// The request in flight (or waiting for its retry) is given up for the capture; its try, if
    /// it had failed before, stays counted, and no new one is.
    fn hold_request(&mut self, resume: Resume, out: &mut Vec<SyncOutput>) {
        if self.state_stage() == Some(Stage::Out) {
            out.push(SyncOutput::Tx(TxCmd::Hold));
        }
        self.retry_at = None;
        self.asked_pull = false;
        self.state = State::Outlet(OutStep::Held(resume));
    }

    fn state_stage(&self) -> Option<Stage> {
        match &self.state {
            State::Outlet(step) => step.stage(),
            _ => None,
        }
    }

    /// A battery stop in the phase: a request in flight is answered first, any other step ends
    /// now.
    pub(super) fn stop_outlet(
        &mut self,
        step: OutStep,
        reason: EndReason,
        out: &mut Vec<SyncOutput>,
    ) {
        if step.stage() == Some(Stage::Out) {
            self.stop.get_or_insert(reason);
        } else {
            self.finish(reason, out);
        }
    }
}

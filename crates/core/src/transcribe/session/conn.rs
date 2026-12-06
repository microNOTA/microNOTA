// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The connectors' phase of the session machine.
//!
//! Where the session would end for want of work ([`Sync::conn_or_outlet`], before the outlet's
//! phase) it enters `Closing`: the transcription connection (`TxCmd::Close`) and the organising
//! thread (`SyncOutput::CloseOrg`) go first, so the connector's TLS client is the only one. Then
//! each ready connection takes its turn, calendar first and tasks second, never beside each other:
//! `Refresh` (OAuth kinds), pushes, reads and `Close` (see `connect::phase` for the steps and who
//! answers them); a connection's first sync (`SlotWork::first`) reads first and pushes after its
//! reads have ended, then ends the turn. A turn ends at a boundary only: after `P_CONN_BUDGET`
//! (counted from its first request), after `P_CONN_APPLY_MAX` items of a read, after `P_CONN_TRIES`
//! failed requests, or at a problem. Its end is stored (`Store::End`) with the read time when every
//! read ended without a failure. The other connection and the session carry on.
//!
//! Before each request the phase asks whether to go on ([`Sync::conn_go_on`]): a stop (battery) ends the session, a
//! memo queued meanwhile returns the machine to transcription (the turn resumes when it is done), and a capture
//! while web mode runs holds the phase (`ConnWork::capture`, [`Sync::conn_gate`]). A request in flight is dropped
//! (`TxCmd::Hold`) without a try and made again whole.
//!
//! `is_online` is false in the phase on purpose (no organising request starts in it).

use super::{EndReason, Now, State, Sync, SyncOutput, TxCmd};
use crate::connect::conv::Class;
use crate::connect::phase::{Ask, Built, ConnOrder, ConnOut, ConnReply, Fail, Job, Settle, Store};
use crate::connect::{Outcome, ReadCursor, Slot};
use crate::params::{
    P_CONN_APPLY_MAX, P_CONN_BUDGET, P_CONN_LISTS, P_CONN_TRIES, P_TX_AWAKE_MAX, P_TX_RETRY_WAIT,
};
use crate::time::Millis;

/// The request a held or waiting turn makes again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Redo {
    Refresh,
    Push,
    Read,
    Redeem,
    List,
}

/// What a stored state is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stored {
    /// A read's cursor: the next read, or the end of the turn, follows.
    Read,
    /// The turn's end: the connection is closed next.
    End,
}

/// Where a connection's turn stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum At {
    /// `Refresh` is out.
    Refresh,
    /// The `app` builds the next push.
    BuildPush,
    /// A push is out.
    Push,
    /// The `app` builds the next read.
    BuildRead,
    /// A read is out (or its next batch is asked for).
    Read,
    /// The `app` records what a push confirmed.
    Settle,
    /// The `app` applies a batch of remote items.
    Apply,
    /// The `app` keeps the lines of a listing.
    Seen,
    /// The `app` stores the state.
    Store(Stored),
    /// `Redeem` is out (the sign-in's code).
    Redeem,
    /// `List` is out (the calendars or lists to choose from).
    List,
    /// `Revoke` is out.
    Revoke,
    /// The `app` makes what the redeem, the list or the revoke came to; `Close` follows its answer.
    Told,
    /// `Close` is out.
    Close,
    /// A request failed; it is made again at `retry_at`.
    Wait(Redo),
    /// A capture holds the turn before this request.
    Held(Redo),
}

/// A step of the phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ConnStep {
    /// `Close` and the `org` thread's end are out; each flag is an answer still missing.
    Closing { tx: bool, org: bool },
    /// A capture holds the phase before it opens.
    HeldOpen,
    /// The turn of this connection.
    Slot(Slot, At),
}

/// What follows once the `app` has recorded a push.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    /// The next push.
    Push,
    /// The reads.
    Read,
    /// The push failed with this class.
    Fail(Class, Option<u16>),
}

/// The turn of one connection and which turns are over in this session.
#[derive(Debug, Clone, Default)]
pub(super) struct Run {
    done: [bool; 2],
    /// The connection whose turn is under way (kept across a transcription that interrupts it).
    turn: Option<Slot>,
    /// The time of the turn's first request (`P_CONN_BUDGET`).
    started: Option<Millis>,
    /// Failed requests of the turn (`P_CONN_TRIES`).
    tries: u32,
    /// Items handed to the `app` by the turn's reads (`P_CONN_APPLY_MAX`).
    applied: usize,
    /// Reads asked for in the turn (a guard against an `app` that never says it is done).
    reads: usize,
    refreshed: bool,
    /// The connection's first sync: the turn reads first and pushes after.
    first: bool,
    /// A first sync's reads are over: only the pushes are left.
    reads_over: bool,
    /// Every read of the turn ended without a failure.
    read_ok: bool,
    after: Option<After>,
}

impl Run {
    fn begin(&mut self, slot: Slot) {
        *self = Run {
            done: self.done,
            turn: Some(slot),
            ..Run::default()
        };
    }

    fn elapsed(&self, at: &Now) -> Millis {
        self.started
            .map_or(Millis::new(0), |started| at.mono.saturating_since(started))
    }
}

const fn index(slot: Slot) -> usize {
    slot.number() as usize - 1
}

impl Sync {
    /// What the connectors have to do, as the application knows it now (call before the events that can end the
    /// session, like [`Sync::set_outlet`]).
    pub fn set_conn(&mut self, work: crate::connect::ConnWork) {
        self.conn = work;
    }

    /// The connector phase runs.
    pub fn in_conn(&self) -> bool {
        matches!(self.state, State::Conn(_))
    }

    /// The connection whose turn is under way.
    pub fn conn_slot(&self) -> Option<Slot> {
        match self.state {
            State::Conn(ConnStep::Slot(slot, _)) => Some(slot),
            _ => None,
        }
    }

    /// Nothing more to transcribe or organise: the connectors' phase when a ready connection has its turn to come,
    /// else the outlet's or the end.
    pub(super) fn conn_or_outlet(&mut self, out: &mut Vec<SyncOutput>) {
        if !self.conn.due(self.conn_run.done) {
            return self.outlet_or_end(out);
        }
        if self.conn.capture {
            self.state = State::Conn(ConnStep::HeldOpen);
            return;
        }
        self.conn_open(out);
    }

    fn conn_open(&mut self, out: &mut Vec<SyncOutput>) {
        let tx = self.tx_up;
        self.state = State::Conn(ConnStep::Closing { tx, org: true });
        if tx {
            out.push(SyncOutput::Tx(TxCmd::Close));
        }
        out.push(SyncOutput::CloseOrg);
    }

    /// The `tx` thread dropped its transcription connection (`TxEvent::Closed`).
    pub(super) fn conn_tx_closed(&mut self, at: &Now) -> Vec<SyncOutput> {
        let State::Conn(ConnStep::Closing { tx: true, org }) = self.state else {
            return self.look_tx_closed();
        };
        self.state = State::Conn(ConnStep::Closing { tx: false, org });
        self.conn_opened(at)
    }

    /// The `org` thread is gone, or never ran.
    pub(super) fn conn_org_closed(&mut self, at: &Now) -> Vec<SyncOutput> {
        let State::Conn(ConnStep::Closing { tx, org: true }) = self.state else {
            return self.look_org_closed();
        };
        self.state = State::Conn(ConnStep::Closing { tx, org: false });
        self.conn_opened(at)
    }

    /// Both connections are closed: the `tx` thread is started if no transcription did, and the first turn begins.
    fn conn_opened(&mut self, at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        if self.state
            != State::Conn(ConnStep::Closing {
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
        self.conn_next(at, &mut out);
        out
    }

    /// The next ready connection whose turn is not over, calendar first; none left: the outlet.
    fn conn_next(&mut self, at: &Now, out: &mut Vec<SyncOutput>) {
        let next = Slot::ALL
            .into_iter()
            .find(|&slot| self.conn.has_turn(slot) && !self.conn_run.done[index(slot)]);
        let Some(slot) = next else {
            return self.outlet_or_end(out);
        };
        if self.conn_run.turn != Some(slot) {
            self.conn_run.begin(slot);
            self.conn_run.first = self.conn.slot(slot).first;
        }
        let refreshes = self.conn.slot(slot).oauth
            && !self.conn_run.refreshed
            && matches!(self.conn.job(slot), Job::Sync | Job::List);
        if refreshes {
            self.refresh_next(slot, at, out);
        } else {
            self.turn_starts(slot, at, out);
        }
    }

    /// The first request of the turn after the refresh: the pushes, but a first sync reads first so
    /// that the items the other side holds are linked before the device sends its own.
    fn turn_starts(&mut self, slot: Slot, at: &Now, out: &mut Vec<SyncOutput>) {
        match self.conn.job(slot) {
            Job::Redeem => self.job_next(slot, Redo::Redeem, at, out),
            Job::List => self.job_next(slot, Redo::List, at, out),
            Job::Revoke => self.revoke_next(slot, at, out),
            Job::Sync if self.conn_run.first => self.read_next(slot, at, out),
            Job::Sync => self.push_next(slot, at, out),
        }
    }

    /// The order of a job's turn: the code redeemed, or the lists asked for.
    fn job_next(&mut self, slot: Slot, redo: Redo, at: &Now, out: &mut Vec<SyncOutput>) {
        if !self.conn_go_on(slot, redo, at, out) {
            return;
        }
        self.conn_run.started.get_or_insert(at.mono);
        let (step, order) = match redo {
            Redo::Redeem => (At::Redeem, ConnOrder::Redeem { slot }),
            _ => (At::List, ConnOrder::List { slot }),
        };
        self.state = State::Conn(ConnStep::Slot(slot, step));
        out.push(SyncOutput::Tx(TxCmd::Conn(order)));
    }

    /// A disconnect's take-back: nothing is renewed first, and it is never tried again (the provider's answer does not
    /// hold a disconnect back).
    fn revoke_next(&mut self, slot: Slot, at: &Now, out: &mut Vec<SyncOutput>) {
        if let Some(reason) = self.stop {
            return self.finish(reason, out);
        }
        self.conn_run.started.get_or_insert(at.mono);
        self.state = State::Conn(ConnStep::Slot(slot, At::Revoke));
        out.push(SyncOutput::Tx(TxCmd::Conn(ConnOrder::Revoke { slot })));
    }

    /// The checkpoint before each request. `false`: the phase does not go on (a stop ended the session, a memo
    /// queued meanwhile is being sent, or a capture holds the turn).
    fn conn_go_on(&mut self, slot: Slot, redo: Redo, at: &Now, out: &mut Vec<SyncOutput>) -> bool {
        if let Some(reason) = self.stop {
            self.finish(reason, out);
            return false;
        }
        if self.next_queued(at).is_some() {
            self.next_memo(at, out);
            return false;
        }
        if self.conn.capture {
            self.state = State::Conn(ConnStep::Slot(slot, At::Held(redo)));
            return false;
        }
        true
    }

    /// The turn has used `P_CONN_BUDGET` since its first request: it ends at this boundary.
    fn conn_over_budget(&self, at: &Now) -> bool {
        self.conn_run.elapsed(at) >= P_CONN_BUDGET
    }

    fn refresh_next(&mut self, slot: Slot, at: &Now, out: &mut Vec<SyncOutput>) {
        if !self.conn_go_on(slot, Redo::Refresh, at, out) {
            return;
        }
        self.conn_run.started.get_or_insert(at.mono);
        self.state = State::Conn(ConnStep::Slot(slot, At::Refresh));
        out.push(SyncOutput::Tx(TxCmd::Conn(ConnOrder::Refresh { slot })));
    }

    fn push_next(&mut self, slot: Slot, at: &Now, out: &mut Vec<SyncOutput>) {
        if self.conn_over_budget(at) {
            return self.slot_end(slot, None, out);
        }
        if !self.conn_go_on(slot, Redo::Push, at, out) {
            return;
        }
        self.state = State::Conn(ConnStep::Slot(slot, At::BuildPush));
        out.push(SyncOutput::Conn(ConnOut::Build {
            slot,
            ask: Ask::Push,
        }));
    }

    fn read_next(&mut self, slot: Slot, at: &Now, out: &mut Vec<SyncOutput>) {
        if self.conn_run.reads_over
            || self.conn_run.reads > P_CONN_LISTS
            || self.conn_over_budget(at)
        {
            return self.slot_end(slot, None, out);
        }
        if !self.conn_go_on(slot, Redo::Read, at, out) {
            return;
        }
        self.state = State::Conn(ConnStep::Slot(slot, At::BuildRead));
        out.push(SyncOutput::Conn(ConnOut::Build {
            slot,
            ask: Ask::Read,
        }));
    }

    fn redo(&mut self, slot: Slot, redo: Redo, at: &Now, out: &mut Vec<SyncOutput>) {
        match redo {
            Redo::Refresh => self.refresh_next(slot, at, out),
            Redo::Push => self.push_next(slot, at, out),
            Redo::Read => self.read_next(slot, at, out),
            Redo::Redeem | Redo::List => self.job_next(slot, redo, at, out),
        }
    }

    /// The `app` built the push or read asked for (`None`, or the other kind: nothing is left to send or read).
    pub fn conn_built(&mut self, slot: Slot, built: Option<Built>, at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        let State::Conn(ConnStep::Slot(current, step)) = self.state else {
            return out;
        };
        if current != slot {
            return out;
        }
        match (step, built) {
            (At::BuildPush, Some(Built::Push(puts))) => {
                if self.conn_go_on(slot, Redo::Push, at, &mut out) {
                    self.conn_run.started.get_or_insert(at.mono);
                    self.state = State::Conn(ConnStep::Slot(slot, At::Push));
                    out.push(SyncOutput::Tx(TxCmd::Conn(ConnOrder::Push { slot, puts })));
                }
            }
            (At::BuildPush, _) => self.read_next(slot, at, &mut out),
            (At::BuildRead, Some(Built::Read(ask))) => {
                if self.conn_go_on(slot, Redo::Read, at, &mut out) {
                    self.conn_run.started.get_or_insert(at.mono);
                    self.conn_run.reads += 1;
                    self.state = State::Conn(ConnStep::Slot(slot, At::Read));
                    out.push(SyncOutput::Tx(TxCmd::Conn(ConnOrder::Read { slot, ask })));
                }
            }
            (At::BuildRead, _) => {
                self.conn_run.read_ok = true;
                if self.conn_run.first && !self.conn_run.reads_over {
                    self.conn_run.reads_over = true;
                    self.push_next(slot, at, &mut out);
                } else {
                    self.slot_end(slot, None, &mut out);
                }
            }
            _ => {}
        }
        out
    }

    /// The `tx` thread's report of the order in flight. A report for another slot or step is dropped.
    pub fn conn_replied(&mut self, reply: ConnReply, at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        let State::Conn(ConnStep::Slot(slot, step)) = self.state else {
            return out;
        };
        if reply.slot() != slot {
            return out;
        }
        match (step, reply) {
            (At::Refresh, ConnReply::Refreshed(_)) => {
                self.conn_run.refreshed = true;
                self.turn_starts(slot, at, &mut out);
            }
            (
                At::Push,
                ConnReply::Pushed {
                    settle,
                    end,
                    status,
                    ..
                },
            ) => self.pushed(slot, settle, end, status, at, &mut out),
            (At::Read, ConnReply::Items { batch, resume, .. }) => {
                let n = batch.len();
                if self.conn_run.applied.saturating_add(n) > P_CONN_APPLY_MAX {
                    // this batch is read again by the next session
                    self.slot_end(slot, None, &mut out);
                } else {
                    self.conn_run.applied += n;
                    self.state = State::Conn(ConnStep::Slot(slot, At::Apply));
                    out.push(SyncOutput::Conn(ConnOut::Apply {
                        slot,
                        batch,
                        resume,
                    }));
                }
            }
            (At::Read, ConnReply::Listed { lines, .. }) => {
                self.state = State::Conn(ConnStep::Slot(slot, At::Seen));
                out.push(SyncOutput::Conn(ConnOut::Seen { slot, lines }));
            }
            (
                At::Read,
                ConnReply::ReadDone {
                    cursor,
                    full,
                    refused,
                    margin,
                    ..
                },
            ) => self.read_ended(slot, (cursor, full, margin), refused, &mut out),
            (
                At::Refresh | At::Push | At::Read | At::Redeem | At::List,
                ConnReply::Failed { class, status, .. },
            ) => {
                let redo = match step {
                    At::Refresh => Redo::Refresh,
                    At::Push => Redo::Push,
                    At::Redeem => Redo::Redeem,
                    At::List => Redo::List,
                    _ => Redo::Read,
                };
                self.request_failed(slot, redo, class, status, at, &mut out);
            }
            (
                At::Redeem,
                ConnReply::Redeemed {
                    connect,
                    refresh,
                    label,
                    ..
                },
            ) => {
                self.state = State::Conn(ConnStep::Slot(slot, At::Told));
                out.push(SyncOutput::Conn(ConnOut::Signed {
                    slot,
                    connect,
                    refresh,
                    label,
                }));
            }
            (At::Redeem, ConnReply::SignRefused { why, .. }) => {
                self.state = State::Conn(ConnStep::Slot(slot, At::Told));
                out.push(SyncOutput::Conn(ConnOut::SignFailed { slot, why }));
            }
            (At::List, ConnReply::Lists { lists, .. }) => {
                self.state = State::Conn(ConnStep::Slot(slot, At::Told));
                out.push(SyncOutput::Conn(ConnOut::Offered { slot, lists }));
            }
            (At::Revoke, ConnReply::Revoked(_)) => {
                self.state = State::Conn(ConnStep::Slot(slot, At::Told));
                out.push(SyncOutput::Conn(ConnOut::Revoked { slot }));
            }
            (At::Revoke, ConnReply::Failed { .. }) => {
                self.state = State::Conn(ConnStep::Slot(slot, At::Told));
                out.push(SyncOutput::Conn(ConnOut::Revoked { slot }));
            }
            (At::Close, ConnReply::Closed(_) | ConnReply::Failed { .. }) => {
                self.slot_closed(at, &mut out);
            }
            _ => {}
        }
        out
    }

    fn pushed(
        &mut self,
        slot: Slot,
        settle: Settle,
        end: Class,
        status: Option<u16>,
        at: &Now,
        out: &mut Vec<SyncOutput>,
    ) {
        self.conn_run.after = Some(match end {
            Class::Ok | Class::ItemRefused(_) if settle.confirmed.is_empty() => After::Read,
            Class::Ok | Class::ItemRefused(_) => After::Push,
            failed => After::Fail(failed, status),
        });
        if settle.is_empty() {
            return self.after_push(slot, at, out);
        }
        self.state = State::Conn(ConnStep::Slot(slot, At::Settle));
        out.push(SyncOutput::Conn(ConnOut::Settle { slot, settle }));
    }

    fn after_push(&mut self, slot: Slot, at: &Now, out: &mut Vec<SyncOutput>) {
        match self.conn_run.after.take() {
            Some(After::Push) => self.push_next(slot, at, out),
            Some(After::Fail(class, status)) => {
                self.request_failed(slot, Redo::Push, class, status, at, out);
            }
            Some(After::Read) | None => self.read_next(slot, at, out),
        }
    }

    fn read_ended(
        &mut self,
        slot: Slot,
        (cursor, full, margin): (Option<ReadCursor>, bool, Option<Vec<String>>),
        refused: Vec<crate::connect::conv::Refusal>,
        out: &mut Vec<SyncOutput>,
    ) {
        self.state = State::Conn(ConnStep::Slot(slot, At::Store(Stored::Read)));
        out.push(SyncOutput::Conn(ConnOut::Store {
            slot,
            store: Store::Read {
                cursor,
                full,
                refused,
                margin,
            },
        }));
    }

    /// A request failed for good in this try: a problem ends the turn; anything else is tried again after
    /// the server's `Retry-After` (raw seconds) or `P_TX_RETRY_WAIT`, up to `P_CONN_TRIES` failed requests
    /// in all, unless the wait does not fit in the turn's budget or the awake limit.
    fn request_failed(
        &mut self,
        slot: Slot,
        redo: Redo,
        class: Class,
        status: Option<u16>,
        at: &Now,
        out: &mut Vec<SyncOutput>,
    ) {
        let retry_after = match class {
            Class::Problem(problem) => {
                let fail = Fail {
                    outcome: Outcome::Problem(problem),
                    status,
                };
                return self.slot_end(slot, Some(fail), out);
            }
            Class::TryAgain { retry_after } => retry_after,
            Class::Ok | Class::ItemRefused(_) => None,
        };
        if let Some(reason) = self.stop {
            return self.finish(reason, out);
        }
        self.conn_run.tries += 1;
        let wait = retry_after.map_or(P_TX_RETRY_WAIT, |secs| Millis::from_secs(u64::from(secs)));
        let spent = self.conn_run.elapsed(at).saturating_add(wait);
        if self.conn_run.tries >= P_CONN_TRIES || wait > P_TX_AWAKE_MAX || spent >= P_CONN_BUDGET {
            let fail = Fail {
                outcome: Outcome::TryAgain,
                status,
            };
            return self.slot_end(slot, Some(fail), out);
        }
        self.state = State::Conn(ConnStep::Slot(slot, At::Wait(redo)));
        self.retry_at = Some(at.mono.saturating_add(wait));
    }

    /// The turn is over: its end is stored, then the connection is closed. `fail`: what ended it, if anything.
    fn slot_end(&mut self, slot: Slot, fail: Option<Fail>, out: &mut Vec<SyncOutput>) {
        self.retry_at = None;
        self.conn_run.after = None;
        let read = self.conn_run.read_ok && fail.is_none();
        self.state = State::Conn(ConnStep::Slot(slot, At::Store(Stored::End)));
        out.push(SyncOutput::Conn(ConnOut::Store {
            slot,
            store: Store::End { read, fail },
        }));
    }

    /// The `app` has what the last `Settle`, `Apply`, `Seen` or `Store` asked for on the card: the next
    /// step starts after the last record's `Appended`.
    pub fn conn_done(&mut self, slot: Slot, at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        let State::Conn(ConnStep::Slot(current, step)) = self.state else {
            return out;
        };
        if current != slot {
            return out;
        }
        match step {
            At::Told => {
                self.state = State::Conn(ConnStep::Slot(slot, At::Close));
                out.push(SyncOutput::Tx(TxCmd::Conn(ConnOrder::Close { slot })));
            }
            At::Settle => self.after_push(slot, at, &mut out),
            At::Apply | At::Seen => self.read_on(slot, at, &mut out),
            At::Store(Stored::Read) => self.read_next(slot, at, &mut out),
            At::Store(Stored::End) => {
                if let Some(reason) = self.stop {
                    return self.finished(reason);
                }
                self.state = State::Conn(ConnStep::Slot(slot, At::Close));
                out.push(SyncOutput::Tx(TxCmd::Conn(ConnOrder::Close { slot })));
            }
            _ => {}
        }
        out
    }

    fn finished(&mut self, reason: EndReason) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        self.finish(reason, &mut out);
        out
    }

    /// The batch or listing is dealt with: the read goes on, unless the turn's budget is spent.
    fn read_on(&mut self, slot: Slot, at: &Now, out: &mut Vec<SyncOutput>) {
        if self.conn_over_budget(at) {
            return self.slot_end(slot, None, out);
        }
        if !self.conn_go_on(slot, Redo::Read, at, out) {
            return;
        }
        self.state = State::Conn(ConnStep::Slot(slot, At::Read));
        out.push(SyncOutput::Tx(TxCmd::Conn(ConnOrder::Next { slot })));
    }

    /// The connection is closed: the turn is over for this session and the next connection follows.
    fn slot_closed(&mut self, at: &Now, out: &mut Vec<SyncOutput>) {
        if let Some(slot) = self.conn_run.turn.take() {
            self.conn_run.done[index(slot)] = true;
        }
        if let Some(reason) = self.stop {
            return self.finish(reason, out);
        }
        self.conn_next(at, out);
    }

    /// The wait of a failed request ended: the request is made again.
    pub(super) fn conn_deadline(&mut self, step: ConnStep, at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        let ConnStep::Slot(slot, At::Wait(redo)) = step else {
            return out;
        };
        if self.retry_at.is_none_or(|due| at.mono < due) {
            return out;
        }
        self.retry_at = None;
        self.redo(slot, redo, at, &mut out);
        out
    }

    /// A capture started or ended while web mode runs; call it at the end of every event with the
    /// organiser's rule, beside [`Sync::outlet_gate`]. A request in flight is dropped
    /// (`TxCmd::Hold`, no answer is waited for, no try is counted) and made again whole when the
    /// capture ends; the closing of the connections runs on to its checkpoint.
    pub fn conn_gate(&mut self, capture: bool, at: &Now) -> Vec<SyncOutput> {
        self.conn.capture = capture;
        let mut out = Vec::new();
        let State::Conn(step) = self.state else {
            return out;
        };
        match (capture, step) {
            (true, ConnStep::Slot(slot, at_step)) => {
                let redo = match at_step {
                    At::Refresh => Redo::Refresh,
                    At::Push => Redo::Push,
                    At::Read => Redo::Read,
                    At::Redeem => Redo::Redeem,
                    At::List => Redo::List,
                    At::Wait(redo) => redo,
                    _ => return out,
                };
                if at_step != At::Wait(redo) {
                    out.push(SyncOutput::Tx(TxCmd::Hold));
                }
                self.retry_at = None;
                self.state = State::Conn(ConnStep::Slot(slot, At::Held(redo)));
            }
            (false, ConnStep::HeldOpen) => self.conn_open(&mut out),
            (false, ConnStep::Slot(slot, At::Held(redo))) => self.redo(slot, redo, at, &mut out),
            _ => {}
        }
        out
    }

    /// A battery stop in the phase: a step that waits for nothing ends now; any other is answered first and the
    /// session ends at the next checkpoint.
    pub(super) fn stop_conn(
        &mut self,
        step: ConnStep,
        reason: EndReason,
        out: &mut Vec<SyncOutput>,
    ) {
        match step {
            ConnStep::Closing { .. }
            | ConnStep::HeldOpen
            | ConnStep::Slot(_, At::Wait(_) | At::Held(_)) => self.finish(reason, out),
            ConnStep::Slot(..) => {
                self.stop.get_or_insert(reason);
            }
        }
    }
}

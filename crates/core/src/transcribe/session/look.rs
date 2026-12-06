// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The update look's phase of the session machine (rule 12): the last step of a session that ends
//! clean, after the transcription, the organising, the connectors' turns and the outlet's delivery.
//! Where the session would end for want of work ([`Sync::look_or_end`]) and the application says
//! the look is due ([`Sync::set_look`]), the transcription connection (`TxCmd::Close`) and the
//! organising thread (`SyncOutput::CloseOrg`) go first, so the look's TLS client is the only one;
//! then `SyncOutput::Look` asks the application for the job and [`Sync::look_done`] answers when it
//! ended. Once per session. A stop (battery) or an end for any reason but a clean one (a failed
//! outlet, the awake limit) makes no look; a memo queued meanwhile is sent when the look is over.
//!
//! `is_online` is false in the phase on purpose (no organising request starts in it).

use super::{EndReason, Now, State, Sync, SyncOutput, TxCmd};

/// A step of the phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LookStep {
    /// `Close` and the `org` thread's end are out; each flag is an answer still missing.
    Closing { tx: bool, org: bool },
    /// The application has the job.
    Running,
}

impl Sync {
    /// Whether the update look is due now, as the application knows it (call before the events that can end the session, like
    /// [`Sync::set_conn`]).
    pub fn set_look(&mut self, due: bool) {
        self.look_due = due;
    }

    /// The look's phase runs.
    pub fn in_look(&self) -> bool {
        matches!(self.state, State::Look(_))
    }

    /// Nothing more to send: the look when it is due and has not run in this session, else the end.
    pub(super) fn look_or_end(&mut self, out: &mut Vec<SyncOutput>) {
        if !self.look_due || self.looked || self.stop.is_some() {
            return self.finish(EndReason::Empty, out);
        }
        self.looked = true;
        let tx = self.tx_up;
        self.state = State::Look(LookStep::Closing { tx, org: true });
        if tx {
            out.push(SyncOutput::Tx(TxCmd::Close));
        }
        out.push(SyncOutput::CloseOrg);
    }

    /// The `tx` thread dropped its transcription connection (`TxEvent::Closed`).
    pub(super) fn look_tx_closed(&mut self) -> Vec<SyncOutput> {
        let State::Look(LookStep::Closing { tx: true, org }) = self.state else {
            return Vec::new();
        };
        self.state = State::Look(LookStep::Closing { tx: false, org });
        self.look_opened()
    }

    /// The `org` thread is gone, or never ran.
    pub(super) fn look_org_closed(&mut self) -> Vec<SyncOutput> {
        let State::Look(LookStep::Closing { tx, org: true }) = self.state else {
            return Vec::new();
        };
        self.state = State::Look(LookStep::Closing { tx, org: false });
        self.look_opened()
    }

    /// Both connections are closed: the application runs the look.
    fn look_opened(&mut self) -> Vec<SyncOutput> {
        if self.state
            != State::Look(LookStep::Closing {
                tx: false,
                org: false,
            })
        {
            return Vec::new();
        }
        self.state = State::Look(LookStep::Running);
        vec![SyncOutput::Look]
    }

    /// The look ended, whatever the answer (`upd.look` is written either way): a memo queued meanwhile is sent, else the session ends.
    pub fn look_done(&mut self, at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        if self.state != State::Look(LookStep::Running) {
            return out;
        }
        if let Some(reason) = self.stop {
            self.finish(reason, &mut out);
        } else if self.next_queued(at).is_some() {
            self.next_memo(at, &mut out);
        } else {
            self.finish(EndReason::Empty, &mut out);
        }
        out
    }

    /// A stop (battery) while the phase runs: before the job went out the session ends at once; with the job out it ends when the job
    /// answers (the radio stays up until then, the application holds it).
    pub(super) fn stop_look(
        &mut self,
        step: LookStep,
        reason: EndReason,
        out: &mut Vec<SyncOutput>,
    ) {
        match step {
            LookStep::Closing { .. } => self.finish(reason, out),
            LookStep::Running => {
                self.stop.get_or_insert(reason);
            }
        }
    }
}

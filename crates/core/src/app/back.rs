// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Back by hand: a memo set aside is put back in its queue: `RETRY` on the memo detail's row above `DELETE` and, for an answer recording,
//! on its question; and the page's **process again** (`WebEvent::ProcessAgain`), which starts the first step that has no result.
//!
//! [`App::put_back`] makes the state `queued` with a count of zero (the queues' `enqueue` does both) and
//! writes the state line; it asks for a session only where the work goes at once: over web mode's open
//! connection on the home network, or into a session that runs. Otherwise the memo waits for the next
//! session (a recording's, a wake with work), so `RETRY` itself never wakes the radio (FR-PWR-*).
//! Tests: `app/tests/back.rs`, `crates/sim/tests/app_back.rs`.

use super::{App, Effect};
use crate::agenda::model::QuestionId;
use crate::organise::queue::OrgState;
use crate::recording::RecordingId;
use crate::time::Millis;
use crate::transcribe::state::MemoState;
use crate::view::ToastKind;
use crate::web::WebState;
use crate::web::{Ticket, WebReply};

/// The step in which a memo is set aside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Tx,
    Org,
}

impl App {
    /// The step `id` is set aside in: organising first (a memo organised from a transcript has one), else
    /// transcription; `None` for a memo that is not set aside.
    pub(super) fn set_aside_step(&self, id: RecordingId) -> Option<Step> {
        if matches!(self.org.state(id), OrgState::SetAside(_)) {
            Some(Step::Org)
        } else if matches!(self.tx.queue().state(id), MemoState::SetAside(_)) {
            Some(Step::Tx)
        } else {
            None
        }
    }

    /// The open memo's detail has the `RETRY` row: the memo is set aside.
    pub(super) fn detail_retry(&self) -> bool {
        self.play
            .as_ref()
            .is_some_and(|play| self.set_aside_step(play.id).is_some())
    }

    /// Puts the memo `id` back in the queue of `step`: state `queued`, count 0, the state line written. In
    /// web mode on the home network, and while a session runs, the work starts over that connection (a
    /// trigger); else it waits for the next session. `false` when the memo is not set aside in `step`.
    pub(super) fn put_back(
        &mut self,
        now: Millis,
        id: RecordingId,
        step: Step,
        fx: &mut Vec<Effect>,
    ) -> bool {
        if self.set_aside_step(id) != Some(step) {
            return false;
        }
        match step {
            Step::Tx => self.tx_enqueue(now, &[id], fx),
            Step::Org => self.org_enqueue(now, &[id], fx),
        }
        if self.web.state() == WebState::Home || self.tx.is_running() {
            self.tx_trigger(now, self.tx_resume_kind(), fx);
        }
        true
    }

    /// The organising half of `page_again` for a memo set aside in organising (`edit.rs`).
    pub(super) fn org_put_back(
        &mut self,
        now: Millis,
        id: RecordingId,
        fx: &mut Vec<Effect>,
    ) -> WebReply {
        if self.put_back(now, id, Step::Org, fx) {
            WebReply::Saved
        } else {
            WebReply::Failed
        }
    }

    /// The page's **process again**: the first step with no result starts over,
    /// the transcription (a set aside memo is `put_back`, any other not done memo is queued), else, with
    /// the transcript done, the organising (a job: it needs the agenda, `organise_again`). A memo with both
    /// steps done is `Failed`, a memo that is gone `AlreadyGone`.
    pub(super) fn page_again(
        &mut self,
        now: Millis,
        ticket: Ticket,
        id: RecordingId,
        fx: &mut Vec<Effect>,
    ) {
        let reply = if !self.list.contains(id) {
            WebReply::AlreadyGone
        } else {
            match self.tx.queue().state(id) {
                MemoState::Done => return self.organise_again(ticket, id),
                MemoState::SetAside(_) => {
                    if self.put_back(now, id, Step::Tx, fx) {
                        WebReply::Saved
                    } else {
                        WebReply::Failed
                    }
                }
                _ => {
                    self.tx_queue_up(now, &[id], fx);
                    WebReply::Saved
                }
            }
        };
        fx.push(Effect::WebReply(ticket, reply));
    }

    /// B long on the detail's `RETRY` row: the memo goes back, the toast says so, and the cursor goes to
    /// `PLAY` (the row is gone; `DELETE` would open a dialog on the next B long).
    pub(super) fn detail_retry_gesture(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let Some(id) = self.play.as_ref().map(|play| play.id) else {
            return;
        };
        let Some(step) = self.set_aside_step(id) else {
            return;
        };
        if self.put_back(now, id, step, fx) {
            self.path.set_cursor(0);
            self.show_toast(now, ToastKind::Queued, fx);
        }
    }

    /// B long on a question's `RETRY`: its answer recording goes back; the question stays, with
    /// `Answer waiting`, and the cursor on its first item, `PLAY`.
    pub(super) fn question_retry(
        &mut self,
        now: Millis,
        question: QuestionId,
        fx: &mut Vec<Effect>,
    ) {
        let answer = self
            .agenda()
            .and_then(|agenda| agenda.question(question))
            .and_then(|q| q.answer);
        let Some(answer) = answer else {
            return;
        };
        let Some(step) = self.set_aside_step(answer) else {
            return;
        };
        if self.put_back(now, answer, step, fx) {
            self.path.set_cursor(0);
            self.show_toast(now, ToastKind::Queued, fx);
        }
    }
}

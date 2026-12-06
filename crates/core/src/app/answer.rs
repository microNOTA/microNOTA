// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Answer recordings inside the application.
//!
//! A question's `ANSWER` starts a recording like Home's long A ([`App::answer_question`]); the
//! capture is an overlay, so the place it came from is still on top when it ends. **Nothing is
//! written during the capture**: when it has ended and is kept, the link from the
//! recording to its question is one journal record (`question.tie`), sent once the agenda is in
//! memory and no other record is in flight. A power loss before that record is on the card leaves an
//! ordinary memo, transcribed and organised as one, and the question still waiting; the recording is
//! never lost.
//!
//! From then on the recording is an answer: it goes through the transcription queue like any memo,
//! is **hidden from the memo list** ([`App::hide_answers`], also while its tie is not on the card
//! yet), is played from its question ([`App::play_answer`]) and enters the organise queue as
//! `OrgKind::Answer(question)` (`app/org.rs` runs it). Whatever ends the question (an answer, a drop,
//! `YES`, a deleted memo) deletes the recording with it (`Planned::answers`); a second answer to a
//! question replaces the first.
//!
//! Nothing here prints a transcript, a title or a question.
//!
//! The tie queue is `answer_kept` and `answer_settle`: written **after** the capture, applied on
//! `Appended`, an untied recording is put back into the list. `app/org` runs the round
//! (`org_start_answer`, `org_answer_commit`, `org_answer_done`; the follow-up of a commit in flight
//! lives in `committing`). A new place that lists recordings must call `hide_answers_quietly`.
//! Tests: `app/tests/answer.rs`, `crates/sim/tests/app_answers.rs`.

use std::collections::VecDeque;

use super::agenda::CommitError;
use super::page::Deleter;
use super::{is_transient, AgendaState, App, AudioCmd, Effect, Screen, StoreCmd};
use crate::agenda::edit::Env;
use crate::agenda::journal::Src;
use crate::agenda::model::QuestionId;
use crate::organise::answered::plan_tie;
use crate::organise::queue::{OrgKind, OrgState, StateFile};
use crate::recording::RecordingId;
use crate::time::Millis;

use super::playback::Play;
use super::types::AgendaStore;

/// Why `ANSWER` or `PLAY` on a question did nothing (a toast says it where the card or the battery
/// is the reason).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerRefused {
    /// The agenda is not in memory yet (it is asked for) or the question is not there any more.
    NoQuestion,
    /// A capture, a transition or a playback is on: the screens do not offer it now.
    Busy,
    /// No card, or a low battery: the capture was refused with its toast.
    Refused,
    /// `PLAY` on a question with no answer recording.
    NoAnswer,
}

/// A kept answer recording and the question it answers, until its tie is on the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Tie {
    recording: RecordingId,
    question: QuestionId,
}

/// The tie record on its way to the card.
#[derive(Debug)]
struct Tying {
    seq: u64,
    tie: Tie,
    /// An answer this one replaces: deleted once the card has the record.
    replaced: Vec<RecordingId>,
}

/// What the application keeps for answer recordings.
#[derive(Debug, Default)]
pub(super) struct AnswerFlow {
    /// The question a capture that is starting is the answer to.
    pub(super) starting: Option<QuestionId>,
    ties: VecDeque<Tie>,
    tying: Option<Tying>,
    /// An answer recording the store is opening for `PLAY`.
    opening: Option<RecordingId>,
    /// Answers may be waiting for the organise queue (a transcript arrived, the agenda loaded).
    rescan: bool,
}

impl AnswerFlow {
    /// The recordings that are answers before the agenda says so.
    fn hidden(&self) -> impl Iterator<Item = RecordingId> + '_ {
        self.ties
            .iter()
            .map(|t| t.recording)
            .chain(self.tying.as_ref().map(|t| t.tie.recording))
    }

    fn question_of(&self, recording: RecordingId) -> Option<QuestionId> {
        self.ties
            .iter()
            .chain(self.tying.as_ref().map(|t| &t.tie))
            .find(|t| t.recording == recording)
            .map(|t| t.question)
    }
}

impl App {
    // --- starting and playing -----------------------------------------------------------------

    /// `ANSWER` on a question: the answer recording starts. The capture ends as any
    /// recording does (A long) and the device returns to where it was started from.
    pub fn answer_question(
        &mut self,
        now: Millis,
        question: QuestionId,
        fx: &mut Vec<Effect>,
    ) -> Result<(), AnswerRefused> {
        let waiting = self
            .agenda()
            .is_some_and(|agenda| agenda.question(question).is_some());
        if !waiting {
            self.want_agenda();
            return Err(AnswerRefused::NoQuestion);
        }
        if self.rec.is_some() || self.is_recording_screen() || is_transient(&self.screen) {
            return Err(AnswerRefused::Busy);
        }
        if !self.begin_capture(now, fx) {
            return Err(AnswerRefused::Refused);
        }
        self.answer_flow.starting = Some(question);
        Ok(())
    }

    /// `PLAY` on a question with an answer recording: the store opens it, it plays from the start and
    /// the question stays on show. The pause and the stop are the playback's own
    /// (`App::toggle_playback`, `App::leave_playback`).
    pub fn play_answer(
        &mut self,
        now: Millis,
        question: QuestionId,
        fx: &mut Vec<Effect>,
    ) -> Result<(), AnswerRefused> {
        let recording = self
            .agenda()
            .and_then(|agenda| agenda.question(question))
            .ok_or(AnswerRefused::NoQuestion)?
            .answer
            .ok_or(AnswerRefused::NoAnswer)?;
        if self.rec.is_some() || is_transient(&self.screen) || !self.card_ok {
            return Err(AnswerRefused::Busy);
        }
        self.stop_playback_audio(fx);
        self.stash_playback_for(recording);
        self.answer_flow.opening = Some(recording);
        fx.push(Effect::Store(StoreCmd::OpenPlayback(recording)));
        self.enter(now, Screen::PlayStarting, fx);
        Ok(())
    }

    /// The store opened the recording of `PLAY`: it plays at once and the screen it came from is
    /// shown again. `false` when the answer is not for an answer recording.
    pub(super) fn answer_playback_ready(
        &mut self,
        now: Millis,
        id: RecordingId,
        duration_secs: u64,
        fx: &mut Vec<Effect>,
    ) -> bool {
        if self.answer_flow.opening.take() != Some(id) {
            return false;
        }
        let mut play = Play::new(id, duration_secs);
        play.start_from_new_reader();
        self.play = Some(play);
        fx.push(Effect::Audio(AudioCmd::StartPlayback {
            id,
            volume: self.volume,
        }));
        self.show_current(now, fx);
        true
    }

    /// The store could not open it (the playback failed): nothing is opening any more.
    pub(super) fn answer_playback_failed(&mut self) {
        self.answer_flow.opening = None;
    }

    // --- the tie -------------------------------------------------------------------------------

    /// A kept capture was an answer: its tie waits for the agenda and for the record in flight.
    pub(super) fn answer_kept(&mut self, recording: RecordingId, question: QuestionId) {
        self.answer_flow.ties.push_back(Tie {
            recording,
            question,
        });
        self.want_agenda();
    }

    /// Runs at the end of every event, before the load is served: the next tie goes to the card.
    pub(super) fn answer_settle(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.answer_flow.tying.is_some() {
            return;
        }
        let Some(tie) = self.answer_flow.ties.front().copied() else {
            return;
        };
        let AgendaState::Loaded(agenda) = &self.agenda else {
            if self.card_ok && self.agenda_books.failure.is_none() {
                self.want_agenda();
            } else {
                self.answer_untied(now, fx);
            }
            return;
        };
        let env = Env {
            now: self.tx_clock(now).utc,
            zone: self.zone_name,
        };
        let Ok(planned) = plan_tie(agenda, tie.question, tie.recording, &env) else {
            return self.answer_untied(now, fx);
        };
        match self.agenda_commit(planned.at, Src::Device, planned.op, fx) {
            Ok(seq) => {
                self.answer_flow.ties.pop_front();
                self.answer_flow.tying = Some(Tying {
                    seq,
                    tie,
                    replaced: planned.answers,
                });
            }
            Err(CommitError::Busy | CommitError::NotLoaded) => {}
            Err(CommitError::Refused(_)) => self.answer_untied(now, fx),
        }
    }

    /// The question is gone or the card refused the tie: the recording is an ordinary memo again,
    /// and shows in the list (it is never lost).
    fn answer_untied(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let Some(tie) = self.answer_flow.ties.pop_front() else {
            return;
        };
        self.rebuild_org(fx);
        self.list.insert(tie.recording);
        self.settle_fetch(fx);
        if self.shows_list() {
            self.render_if_ready(now, fx);
        }
    }

    /// The tie is on the card and applied (the hook of `Appended`).
    pub(super) fn answer_appended(&mut self, now: Millis, seq: u64, fx: &mut Vec<Effect>) {
        if self.answer_flow.tying.as_ref().map(|t| t.seq) != Some(seq) {
            return;
        }
        let Some(done) = self.answer_flow.tying.take() else {
            return;
        };
        if self.agenda_seq() < seq {
            self.answer_flow.ties.push_front(done.tie);
            return self.answer_untied(now, fx);
        }
        for old in done.replaced {
            self.delete_recording(old, Deleter::Quiet, fx);
        }
        self.rebuild_org(fx);
        self.answer_flow.rescan = true;
        self.hide_answers(now, fx);
    }

    /// The card refused the tie (the hook of `AgendaFailed(Append)`).
    pub(super) fn answer_append_failed(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if let Some(done) = self.answer_flow.tying.take() {
            self.answer_flow.ties.push_front(done.tie);
            self.answer_untied(now, fx);
        }
    }

    // --- hidden from the list --------------------------------------------------------------------

    /// The recordings that are answers: the agenda's questions, the index before the agenda is in
    /// memory, and the ones whose tie is not on the card yet.
    pub(super) fn hidden_answers(&self) -> Vec<RecordingId> {
        let mut hidden: Vec<RecordingId> = self.answer_flow.hidden().collect();
        hidden.extend(self.rec.filter(|r| r.answer.is_some()).map(|r| r.id));
        match &self.agenda {
            AgendaState::Loaded(agenda) => {
                hidden.extend(agenda.questions().filter_map(|q| q.answer))
            }
            AgendaState::Index(Some(index)) | AgendaState::Loading(Some(index)) => hidden.extend(
                self.list
                    .ids()
                    .iter()
                    .copied()
                    .filter(|id| index.is_hidden(*id)),
            ),
            AgendaState::Index(None) | AgendaState::Loading(None) => {}
        }
        hidden
    }

    /// Takes the answer recordings out of the memo list (not the card): a list that was just loaded,
    /// or an agenda that just learned of an answer.
    pub(super) fn hide_answers_quietly(&mut self) -> bool {
        let mut removed = false;
        for id in self.hidden_answers() {
            if self.list.contains(id) {
                self.list.remove(id);
                removed = true;
            }
        }
        removed
    }

    /// As [`App::hide_answers_quietly`], and a list on show is drawn again.
    pub(super) fn hide_answers(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.hide_answers_quietly() && self.shows_list() {
            self.render_if_ready(now, fx);
        }
    }

    // --- the organise queue ----------------------------------------------------------------------

    /// What an organise-queue entry for this recording is for: an answer when the agenda (or a tie
    /// on its way) says so, else a memo.
    pub(super) fn answer_kind(&self, recording: RecordingId) -> OrgKind {
        let tied = self.answer_flow.question_of(recording).or_else(|| {
            self.agenda()?
                .questions()
                .find(|q| q.answer == Some(recording))
                .map(|q| q.id)
        });
        tied.map_or(OrgKind::Memo, OrgKind::Answer)
    }

    /// An answer whose tie is not on the card yet is not started as anything.
    pub(super) fn answer_untied_yet(&self, recording: RecordingId) -> bool {
        self.answer_flow.question_of(recording).is_some()
    }

    /// A queued answer waits for its tie: the session is kept for it, or the first
    /// request would never be made.
    pub(super) fn answer_waits_for_its_tie(&self) -> bool {
        self.answer_flow
            .hidden()
            .any(|recording| self.org.state(recording) == OrgState::Queued)
    }

    /// Something that decides whether an answer is waiting changed (a transcript, a load, a tie).
    pub(super) fn answer_rescan(&mut self) {
        self.answer_flow.rescan = true;
    }

    /// An answer with a transcript and no organise state joins the queue (a tie that came after
    /// its transcript, `ORGANISE` switched on later). A failed one stays failed: the user answers
    /// again.
    pub(super) fn answers_queue_up(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if !std::mem::take(&mut self.answer_flow.rescan) || !self.organise_allowed() {
            return;
        }
        let AgendaState::Loaded(agenda) = &self.agenda else {
            self.answer_flow.rescan = true;
            return;
        };
        let waiting: Vec<(RecordingId, QuestionId)> = agenda
            .questions()
            .filter_map(|q| q.answer.map(|recording| (recording, q.id)))
            .filter(|(recording, _)| {
                self.org.state(*recording) == OrgState::NotOrganised
                    && self.has_transcript(*recording)
            })
            .collect();
        let at = self.tx_clock(now).utc;
        let mut queued = false;
        for (recording, question) in waiting {
            if let Some(stored) = self.org.enqueue(recording, OrgKind::Answer(question)) {
                self.org_patch(recording, StateFile::Queued, true);
                fx.push(Effect::Store(StoreCmd::Agenda(AgendaStore::MarkOrg {
                    id: recording,
                    state: stored,
                    at,
                })));
                queued = true;
            }
        }
        if queued {
            self.tx_trigger(now, self.tx_resume_kind(), fx);
        }
    }
}

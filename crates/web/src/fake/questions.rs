// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fake device's questions: the waiting questions a test puts in, the
//! drops and the `YES`es that reached the device, and the answer recording that goes with a
//! dropped question. What a `YES` does to the candidate is the application's
//! (`agenda::edit::plan_yes`); the fake only ends the question.
//!
//! Test hooks: `add_question`, `waiting_question_ids`, `dropped_questions`, `yes_questions`,
//! `picked_questions`, `set_question_reply`.

use nota_core::agenda::model::QuestionId;
use nota_core::web::WebReply;

use super::{FakeBackend, State};
use crate::backend::{PendingChange, WaitingQuestion};

/// What a fake device knows of the questions.
#[derive(Debug, Default)]
pub(super) struct QuestionFake {
    waiting: Vec<WaitingQuestion>,
    /// The drops and the `YES`es that reached the device, in order.
    dropped: Vec<QuestionId>,
    yeses: Vec<QuestionId>,
    /// The picks of the small hours' question that reached the device, in order.
    picks: Vec<(QuestionId, u8)>,
    /// Forces the answer of a drop and of a `YES`; `None` = the rules.
    reply: Option<WebReply>,
}

impl State {
    pub(super) fn waiting_questions(&self) -> Vec<WaitingQuestion> {
        self.questions.waiting.clone()
    }

    pub(super) fn waiting_question(&self, id: QuestionId) -> Option<WaitingQuestion> {
        self.questions.waiting.iter().find(|q| q.id == id).cloned()
    }

    /// Ends the question and deletes its answer recording; `None` = no such question.
    fn end_question(&mut self, id: QuestionId) -> Option<WaitingQuestion> {
        let at = self.questions.waiting.iter().position(|q| q.id == id)?;
        let question = self.questions.waiting.remove(at);
        if let Some(answer) = question.answer {
            self.revoke(answer.id);
            self.ids.retain(|&i| i != answer.id);
            self.tx.remove(&answer.id);
            self.org.forget(answer.id);
        }
        Some(question)
    }

    pub(super) fn drop_question(&mut self, id: QuestionId) -> WebReply {
        self.questions.dropped.push(id);
        if let Some(reply) = self.questions.reply {
            return reply;
        }
        match self.end_question(id) {
            Some(_) => WebReply::Saved,
            None => WebReply::AlreadyGone,
        }
    }

    pub(super) fn yes_question(&mut self, id: QuestionId) -> WebReply {
        self.questions.yeses.push(id);
        if let Some(reply) = self.questions.reply {
            return reply;
        }
        match self.waiting_question(id) {
            None => WebReply::AlreadyGone,
            Some(question) if !question.yes_offered => WebReply::Failed,
            Some(_) => {
                self.end_question(id);
                WebReply::Saved
            }
        }
    }
}

impl State {
    pub(super) fn pick_question(&mut self, id: QuestionId, n: u8) -> WebReply {
        self.questions.picks.push((id, n));
        if let Some(reply) = self.questions.reply {
            return reply;
        }
        match self.waiting_question(id) {
            None => WebReply::AlreadyGone,
            Some(question)
                if !matches!(question.pending, PendingChange::Day { .. })
                    || !(1..=2).contains(&n) =>
            {
                WebReply::Failed
            }
            Some(_) => {
                self.end_question(id);
                WebReply::Saved
            }
        }
    }
}

impl FakeBackend {
    /// A waiting question (the status' count of questions is `set_org_report`'s).
    pub fn add_question(&self, question: WaitingQuestion) {
        self.state().questions.waiting.push(question);
    }

    /// The questions that wait now, oldest first.
    pub fn waiting_question_ids(&self) -> Vec<QuestionId> {
        self.state()
            .questions
            .waiting
            .iter()
            .map(|q| q.id)
            .collect()
    }

    /// The drops that reached the device, in order (a refused request never gets here).
    pub fn dropped_questions(&self) -> Vec<QuestionId> {
        self.state().questions.dropped.clone()
    }

    /// The `YES`es that reached the device, in order.
    pub fn yes_questions(&self) -> Vec<QuestionId> {
        self.state().questions.yeses.clone()
    }

    /// The picks (question, 1 or 2) that reached the device, in order.
    pub fn picked_questions(&self) -> Vec<(QuestionId, u8)> {
        self.state().questions.picks.clone()
    }

    /// Makes a drop, a `YES` and a pick answer this; `None` = the rules.
    pub fn set_question_reply(&self, reply: Option<WebReply>) {
        self.state().questions.reply = reply;
    }
}

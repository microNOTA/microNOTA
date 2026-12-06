// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The waiting questions on the page, built from the agenda: the text, the pending change in words'
//! pieces, the candidates, the memo and the answer recording.

use nota_core::agenda::model::{ItemRef, Pending, Question, QuestionId};
use nota_core::agenda::question::{self, yes_offered};

use super::{stamp, Read};
use crate::backend::{AnswerRecording, Candidate, PendingChange, WaitingQuestion};

fn item_title(r: &Read, item: ItemRef) -> String {
    let a = r.agenda;
    match item {
        ItemRef::Task(id) => a.task(id).map(|t| a.text(t.body.title)),
        ItemRef::Event(id) => a.event(id).map(|e| a.text(e.title)),
    }
    .unwrap_or_default()
    .to_string()
}

fn candidate(r: &Read, item: ItemRef) -> Option<Candidate> {
    let a = r.agenda;
    let (when, title) = match item {
        ItemRef::Task(id) => {
            let task = a.task(id)?;
            (task.body.due, item_title(r, item))
        }
        ItemRef::Event(id) => (a.event(id)?.start, item_title(r, item)),
    };
    Some(Candidate {
        item,
        title,
        date: when.map(|w| w.date),
        clock: when.and_then(|w| w.clock),
    })
}

fn pending(r: &Read, pending: &Pending) -> PendingChange {
    let a = r.agenda;
    match pending {
        Pending::Change {
            kind,
            phrase,
            new_date,
            new_clock,
            ..
        } => PendingChange::Change {
            kind: *kind,
            new_date: *new_date,
            new_clock: *new_clock,
            phrase: a.text(*phrase).to_string(),
        },
        Pending::Series { task, .. } => PendingChange::Series {
            title: a.text(task.title).to_string(),
        },
        Pending::Reminder { item, .. } => PendingChange::Reminder {
            title: item_title(r, *item),
        },
        Pending::Day { word, began, other } => PendingChange::Day {
            word: *word,
            began: *began,
            other: *other,
        },
    }
}

fn waiting(r: &Read, question: &Question) -> WaitingQuestion {
    let a = r.agenda;
    WaitingQuestion {
        id: question.id,
        memo: question.memo,
        memo_title: a
            .memo(question.memo)
            .map(|m| a.text(m.title).to_string())
            .unwrap_or_default(),
        text: a.text(question.text).to_string(),
        pending: pending(r, &question.pending),
        candidates: a
            .items(question.candidates)
            .iter()
            .filter_map(|item| candidate(r, *item))
            .collect(),
        asked: stamp(question.asked),
        // The length is the card's to tell: the caller fills it from the recording's size.
        answer: question
            .answer
            .map(|id| AnswerRecording { id, length_secs: 0 }),
        yes_offered: yes_offered(a, question.id),
    }
}

/// How many questions are waiting: the number next to the rail's `07 clarify`.
pub fn count(r: &Read) -> u32 {
    u32::try_from(question::waiting(r.agenda)).unwrap_or(u32::MAX)
}

/// The waiting questions, oldest first.
pub fn all(r: &Read) -> Vec<WaitingQuestion> {
    let mut list: Vec<&Question> = r.agenda.questions().collect();
    nota_core::sorted::by_cached_key(&mut list, |q| (q.asked, q.id));
    list.into_iter().map(|q| waiting(r, q)).collect()
}

/// One waiting question; `None` = answered, dropped or never there.
pub fn one(r: &Read, id: QuestionId) -> Option<WaitingQuestion> {
    r.agenda.question(id).map(|q| waiting(r, q))
}

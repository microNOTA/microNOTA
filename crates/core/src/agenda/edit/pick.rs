// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The small hours' question answered, as one `question.pick` record.
//!
//! Pick 1 keeps the day that has just begun (`began`): the question ends and nothing moves. Pick 2 is
//! the other day (`other`): every candidate that is still on `began` moves one day on through the edit
//! path (`change::record_for`, so a fixed reminder of its old day follows), all of it one
//! change record whose legs undo together; a candidate that is gone or was moved since is left as it
//! is, the latter with a line on the memo. [`plan_pick`] is the page's and the buttons' entry;
//! [`pick_op`] is also the voice answer's (`organise::answered`), which maps the answer's date to the
//! pick.

use super::{first_stamp, in_zone, Env, Planned, Rejected, R};
use crate::agenda::arena::{Id, TextRef};
use crate::agenda::change::{record_for, Change, Records};
use crate::agenda::journal::{ChangeRow, Op, Outcome};
use crate::agenda::model::{
    Agenda, ChangeId, ChangeKind, ItemRef, Pending, Question, QuestionId, Sym,
};
use crate::date::CivilDate;
use crate::time::UnixSecs;

/// The line on the memo when a candidate was moved since the question was asked and stays where it is.
const NOT_MOVED: &str = "Left on its day, changed since";

/// Plans the page's or the buttons' pick of the small hours' question: `n` is 1 or 2.
pub fn plan_pick(agenda: &Agenda, id: QuestionId, n: u8, env: &Env) -> R<Planned> {
    let question = agenda.question(id).ok_or(Rejected::Gone)?;
    let (op, at) = pick_op(agenda, question, n, env)?;
    Ok(Planned {
        op,
        at,
        memos: vec![question.memo],
        answers: question.answer.into_iter().collect(),
    })
}

/// The record of pick `n` and the stamp it is made at. `NotOffered` for a question that is not the
/// small hours' or an `n` that is neither 1 nor 2.
pub(crate) fn pick_op(agenda: &Agenda, question: &Question, n: u8, env: &Env) -> R<(Op, UnixSecs)> {
    let Pending::Day { began, other, .. } = question.pending else {
        return Err(Rejected::NotOffered);
    };
    let outcome = match n {
        1 => (Outcome::default(), first_stamp(env)),
        2 => moved(agenda, question, began, other, env),
        _ => return Err(Rejected::NotOffered),
    };
    let (outcome, at) = outcome;
    Ok((
        Op::QuestionPick {
            id: question.id.get(),
            n,
            outcome,
        },
        at,
    ))
}

/// The change that moves every candidate on `began` to `other`, as it is now.
fn moved(
    agenda: &Agenda,
    question: &Question,
    began: CivilDate,
    other: CivilDate,
    env: &Env,
) -> (Outcome, UnixSecs) {
    let id = ChangeId::from_raw(agenda.next_ids().change);
    let mut planned = Vec::new();
    let mut notes = Vec::new();
    for item in agenda.items(question.candidates) {
        let (kind, day) = match *item {
            ItemRef::Task(task) => match agenda.task(task) {
                Some(t) => (ChangeKind::RescheduleTask, t.body.due.map(|w| w.date)),
                None => continue,
            },
            ItemRef::Event(event) => match agenda.event(event) {
                Some(e) => (ChangeKind::RescheduleEvent, e.start.map(|w| w.date)),
                None => continue,
            },
        };
        if day != Some(began) {
            if notes.is_empty() {
                notes.push(NOT_MOVED.to_owned());
            }
            continue;
        }
        let change = Change {
            kind,
            item: *item,
            memo: question.memo,
            phrase: TextRef::EMPTY,
            new_date: Some(other),
            new_clock: None,
            zone: Sym(0),
        };
        if let Ok(record) = record_for(agenda, &change, id, env.now) {
            planned.push(record);
        }
    }
    let mut planned = planned.into_iter();
    let Some(record) = planned.next() else {
        let outcome = Outcome {
            notes,
            ..Outcome::default()
        };
        return (outcome, first_stamp(env));
    };
    let at = record.stamp;
    let records = Records {
        record,
        more: planned.collect(),
        refused: Vec::new(),
    };
    let mut row = ChangeRow::of_records(agenda, &records);
    in_zone(&mut row.after, env.zone);
    for more in &mut row.more {
        in_zone(&mut more.after, env.zone);
    }
    let outcome = Outcome {
        changes: vec![row],
        notes,
        ..Outcome::default()
    };
    (outcome, at)
}

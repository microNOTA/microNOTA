// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! An answer recording and what it settles, as journal records.
//!
//! Both functions are pure, like `agenda::edit`'s: they read the agenda as it is and return the
//! [`Planned`] record, or say why not; the app appends it and applies it only when the card has it.
//!
//! * [`plan_tie`] writes the link from an answer recording to its question (`question.tie`). It runs
//!   when the capture is over, never during it, so a power loss before it leaves an
//!   ordinary memo and the question still waiting.
//! * [`plan_answer`] turns the organiser's [`AnswerCommit`] into one `question.answer` or
//!   `question.drop` record: the pending change is applied to the chosen item as it is now, the
//!   series is made from its end date, the reminder is placed, "never mind" drops the question, and
//!   "still unclear" puts one follow-up question in its place. The small hours' day question is
//!   answered by the date alone: the day after the one that began is `question.pick` 2, the one
//!   that began is 1, any other closes the question with a note. Whatever the answer cannot settle
//!   (an item gone, a series the rule cannot expand, a reminder without a clock) closes the
//!   question with a note on its memo, as `YES` does; nothing is guessed. The answer recording goes
//!   with the question (`Planned::answers`).
//!
//! Nothing here logs, and no `Debug` prints a title or a question.
//!
//! `plan_tie(&Agenda, question, recording, &Env) -> Result<Planned, Rejected>` and
//! `plan_answer(&Agenda, &AnswerCommit, &Env)` answer `Gone` when the question is not there or
//! holds another answer recording; an earlier answer is in `answers` to delete, which always holds
//! the answer recording. Journal additions: `Op::QuestionTie` and `Outcome.reminders`
//! (`ReminderAddRow`, only in `question.answer`); `REMINDERS_MAX` lives in `agenda::model`.

use crate::agenda::arena::Id;
use crate::agenda::change::{records_for, stamp_after, Change, Refused};
use crate::agenda::edit::{in_zone, pick_op, Env, Planned, Rejected};
use crate::agenda::journal::{
    rule_row, ChangeRow, ItemRow, Op, Outcome, QuestionRow, ReminderAddRow, ReminderRow,
    ReminderSpecRow, ReminderStateRow, SeriesRow, SourceRow, TaskRow, WhenRow,
};
use crate::agenda::model::{
    Agenda, ChangeId, ItemRef, Pending, ProjectId, Question, QuestionId, Sym, TagId, TaskBody,
    REMINDERS_MAX,
};
use crate::agenda::question::{note, Why};
use crate::agenda::series::{expand, Rule};
use crate::date::{CivilDate, Clock};
use crate::organise::commit::quoted;
use crate::organise::resolve::AnswerVerdict;
use crate::organise::rounds::AnswerCommit;
use crate::recording::RecordingId;
use crate::time::UnixSecs;

type R<T> = Result<T, Rejected>;

fn at_of(env: &Env) -> UnixSecs {
    env.now.unwrap_or(UnixSecs::new(0))
}

/// The recording `recording` becomes the answer of `question`. An answer recorded
/// before is replaced and handed back in `answers`: the caller deletes it once the card has the
/// record (it is hidden, so nothing else would).
pub fn plan_tie(
    agenda: &Agenda,
    question: QuestionId,
    recording: RecordingId,
    env: &Env,
) -> R<Planned> {
    let held = agenda.question(question).ok_or(Rejected::Gone)?;
    if held.answer == Some(recording) {
        return Err(Rejected::Unchanged);
    }
    Ok(Planned {
        op: Op::QuestionTie {
            id: question.get(),
            answer: recording.number(),
        },
        at: at_of(env),
        memos: Vec::new(),
        answers: held.answer.into_iter().collect(),
    })
}

/// The record for an organised answer. `Gone` when the question is not there any more
/// or already has another answer recording: nothing is left to settle.
pub fn plan_answer(agenda: &Agenda, commit: &AnswerCommit, env: &Env) -> R<Planned> {
    let question = agenda.question(commit.question).ok_or(Rejected::Gone)?;
    if question.answer != Some(commit.answer) {
        return Err(Rejected::Gone);
    }
    let plan = Plan {
        agenda,
        question,
        env,
    };
    let (op, at) = match &commit.verdict {
        AnswerVerdict::Drop => (
            Op::QuestionDrop {
                id: question.id.get(),
                note: note(agenda, question, Why::Dropped),
            },
            at_of(env),
        ),
        AnswerVerdict::Unclear { text } => plan.unclear(text),
        AnswerVerdict::Resolve {
            items,
            new_date,
            new_time,
        } => plan.resolve(items, *new_date, *new_time)?,
    };
    Ok(Planned {
        op,
        at,
        memos: vec![question.memo],
        answers: vec![commit.answer],
    })
}

struct Plan<'a> {
    agenda: &'a Agenda,
    question: &'a Question,
    env: &'a Env<'a>,
}

impl Plan<'_> {
    /// The question closes with a line on its memo (style), nothing else changes.
    fn close(&self, why: Why) -> (Op, UnixSecs) {
        (
            self.answered(Outcome {
                notes: vec![note(self.agenda, self.question, why)],
                ..Outcome::default()
            }),
            at_of(self.env),
        )
    }

    fn answered(&self, outcome: Outcome) -> Op {
        Op::QuestionAnswer {
            id: self.question.id.get(),
            outcome,
        }
    }

    /// One question takes the place of this one: the same pending change or series, candidates and
    /// moment, the model's new text; it needs no room.
    fn unclear(&self, text: &str) -> (Op, UnixSecs) {
        let next = self.agenda.next_ids().question;
        let mut row = QuestionRow::of(self.agenda, self.question);
        row.id = next;
        row.text = text.to_owned();
        row.answer = None;
        row.asked = at_of(self.env).get();
        let outcome = Outcome {
            questions: vec![row],
            ..Outcome::default()
        };
        (self.answered(outcome), at_of(self.env))
    }

    fn resolve(
        &self,
        items: &[ItemRef],
        new_date: Option<CivilDate>,
        new_time: Option<Clock>,
    ) -> R<(Op, UnixSecs)> {
        match self.question.pending {
            Pending::Change { .. } => self.change(items, new_date, new_time),
            Pending::Series { task, rule } => Ok(self.series(task, rule, new_date)),
            Pending::Reminder { item: target, .. } => Ok(self.reminder(target, new_date, new_time)),
            Pending::Day { began, other, .. } => self.day(began, other, new_date),
        }
    }

    /// The small hours' question: the answer's date is one of the two days, or the question closes
    /// with a note and the items stay where the check put them.
    fn day(
        &self,
        began: CivilDate,
        other: CivilDate,
        new_date: Option<CivilDate>,
    ) -> R<(Op, UnixSecs)> {
        let n = match new_date {
            Some(day) if day == other => 2,
            Some(day) if day == began => 1,
            _ => return Ok(self.close(Why::CannotApply)),
        };
        pick_op(self.agenda, self.question, n, self.env)
    }

    /// The pending change, applied to each item the answer chose as it is now and
    /// recorded once; the answer's date and time replace the change's where it gave
    /// them. An item that cannot take it is left out with a line on the memo.
    fn change(
        &self,
        items: &[ItemRef],
        new_date: Option<CivilDate>,
        new_time: Option<Clock>,
    ) -> R<(Op, UnixSecs)> {
        let Pending::Change {
            kind,
            phrase,
            new_date: asked_date,
            new_clock: asked_clock,
            ..
        } = self.question.pending
        else {
            return Ok(self.close(Why::CannotApply));
        };
        let Some(first) = items.first() else {
            return Ok(self.close(Why::CannotApply));
        };
        let change = Change {
            kind,
            item: *first,
            memo: self.question.memo,
            phrase,
            new_date: new_date.or(asked_date),
            new_clock: new_time.or(asked_clock),
            zone: Sym(0),
        };
        let id = ChangeId::from_raw(self.agenda.next_ids().change);
        match records_for(self.agenda, &change, items, id, self.env.now) {
            Ok(records) => {
                let mut row = ChangeRow::of_records(self.agenda, &records);
                in_zone(&mut row.after, self.env.zone);
                for more in &mut row.more {
                    in_zone(&mut more.after, self.env.zone);
                }
                let at = records.record.stamp;
                let words = self.agenda.text(phrase);
                let outcome = Outcome {
                    changes: vec![row],
                    notes: records
                        .refused
                        .iter()
                        .map(|(_, why)| match why {
                            Refused::NoChange => {
                                quoted("Already as asked, nothing changed:", words)
                            }
                            _ => quoted("Change not applied:", words),
                        })
                        .collect(),
                    ..Outcome::default()
                };
                Ok((self.answered(outcome), at))
            }
            Err(Refused::Agenda(error)) => Err(Rejected::Refused(error)),
            Err(Refused::NotFound) => Ok(self.close(Why::ItemDeleted)),
            Err(Refused::NoChange) => Ok(self.close(Why::AlreadyAsked)),
            Err(_) => Ok(self.close(Why::CannotApply)),
        }
    }

    /// The withheld repeating task, made once for each date up to the end the answer named.
    fn series(
        &self,
        task: TaskBody,
        rule: Option<Rule>,
        until: Option<CivilDate>,
    ) -> (Op, UnixSecs) {
        let first = task.due.map(|w| w.date);
        let (Some(rule), Some(first), Some(until)) = (rule, first, until) else {
            return self.close(Why::CannotApply);
        };
        let dates = match expand(rule, first, until) {
            Ok(dates) if !dates.is_empty() && dates.len() <= self.agenda.slots().tasks => dates,
            _ => return self.close(Why::CannotApply),
        };
        let at = at_of(self.env);
        let next = self.agenda.next_ids();
        let mut body = crate::agenda::journal::BodyRow::of(self.agenda, &task);
        if self.agenda.project(task.project).is_none() {
            body.project_id = ProjectId::INBOX.get();
        }
        body.labels
            .retain(|t| TagId::new(*t).is_some_and(|t| self.agenda.tag(t).is_some()));
        let tasks = dates
            .iter()
            .zip(next.task..)
            .map(|(date, id)| {
                let mut body = body.clone();
                body.due_date = Some(date.to_string());
                TaskRow {
                    id,
                    body,
                    done: false,
                    done_at: None,
                    series: Some(SeriesRow {
                        id: next.series,
                        rule: rule_row(rule),
                    }),
                    source: SourceRow::Memo(self.question.memo.number()),
                    created: at.get(),
                    changed: at.get(),
                    remote_id: String::new(),
                    link: None,
                }
            })
            .collect();
        let outcome = Outcome {
            tasks,
            ..Outcome::default()
        };
        (self.answered(outcome), at)
    }

    /// A reminder at the date and time the answer gave (the item's own date when it gave none).
    fn reminder(
        &self,
        target: ItemRef,
        new_date: Option<CivilDate>,
        new_time: Option<Clock>,
    ) -> (Op, UnixSecs) {
        let (anchor, held, changed) = match target {
            ItemRef::Task(id) => self
                .agenda
                .task(id)
                .map(|t| (t.body.due, t.body.reminders.len(), t.changed)),
            ItemRef::Event(id) => self
                .agenda
                .event(id)
                .map(|e| (e.start, e.reminders.len(), e.changed)),
        }
        .unwrap_or((None, 0, UnixSecs::new(0)));
        let exists = match target {
            ItemRef::Task(id) => self.agenda.task(id).is_some(),
            ItemRef::Event(id) => self.agenda.event(id).is_some(),
        };
        if !exists {
            return self.close(Why::ItemDeleted);
        }
        let date = new_date.or(anchor.map(|w| w.date));
        let (Some(date), Some(clock), true) = (date, new_time, held < REMINDERS_MAX) else {
            return self.close(Why::CannotApply);
        };
        let stamp = stamp_after(changed, self.env.now);
        let add = ReminderAddRow {
            item: match target {
                ItemRef::Task(id) => ItemRow::Task(id.get()),
                ItemRef::Event(id) => ItemRow::Event(id.get()),
            },
            reminder: ReminderRow {
                spec: ReminderSpecRow::At(WhenRow {
                    date: date.to_string(),
                    time: Some(clock.to_string()),
                    zone: self.env.zone.to_owned(),
                }),
                state: ReminderStateRow::Pending,
                o: false,
            },
            stamp: stamp.get(),
        };
        let outcome = Outcome {
            reminders: vec![add],
            ..Outcome::default()
        };
        (self.answered(outcome), stamp)
    }
}

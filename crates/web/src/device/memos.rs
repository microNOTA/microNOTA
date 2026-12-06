// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Memos and organising on the page, built from the agenda: the memos a tag or a project names, a
//! list row's generated title and state, a memo's result with its changes and questions, and the
//! organise numbers of the status.

use nota_core::agenda::model::{ChangeRecord, Fields, MemoRecord, Pending, Question, When};
use nota_core::agenda::{question, reminder};
use nota_core::organise::queue::{OrgState, PerState};
use nota_core::recording::RecordingId;
use nota_core::transcribe::answer::Problem;

use super::{same_name, stamp, Read};
use crate::backend::{
    ChangeLine, ChangeValue, Linked, MemoFilter, MemoOrg, MemoResult, NextReminder, OrgDone,
    OrgFailure, OrgFailureClass, OrgStatus, QuestionLine, RowOrg,
};

/// The memos of the agenda that carry the tag, are in the project and have the text the filter
/// names, in recording order (ascending); an answer recording is none. A name no tag
/// or project has matches nothing; the text is looked for in the title, the summary and the tags.
pub fn matching(r: &Read, filter: &MemoFilter) -> Vec<RecordingId> {
    let a = r.agenda;
    let mut found: Vec<RecordingId> =
        a.memos()
            .filter(|m| !r.is_answer(m.memo))
            .filter(|m| {
                filter.tag.as_ref().is_none_or(|wanted| {
                    a.ids(m.tags).any(|id| same_name(wanted, &r.tag_title(id)))
                })
            })
            .filter(|m| {
                filter.project.as_ref().is_none_or(|wanted| {
                    a.ids(m.projects)
                        .any(|id| same_name(wanted, &r.project_title(id)))
                })
            })
            .filter(|m| {
                filter.text.is_none() || {
                    let tags: Vec<String> = a.ids(m.tags).map(|id| r.tag_title(id)).collect();
                    filter.has_text(
                        std::iter::once(a.text(m.title))
                            .chain(a.texts(m.summary))
                            .chain(tags.iter().map(String::as_str)),
                    )
                }
            })
            .map(|m| m.memo)
            .collect();
    found.sort_unstable();
    found
}

/// The generated title and the organise state of each row; the title is the
/// result's, so only an *organised* memo has one.
pub fn rows(r: &Read, ids: &[RecordingId]) -> Vec<RowOrg> {
    ids.iter()
        .map(|&id| {
            let state = r.org.state(id);
            let title = match (state, r.agenda.memo(id)) {
                (OrgState::Organised, Some(memo)) => {
                    Some(r.agenda.text(memo.title).to_string()).filter(|t| !t.is_empty())
                }
                _ => None,
            };
            RowOrg { title, state }
        })
        .collect()
}

/// A memo's organising and, when it is *organised* and the agenda has its result, the result.
/// `None` for an answer recording: it is not a memo.
pub fn memo(r: &Read, id: RecordingId) -> Option<MemoOrg> {
    if r.is_answer(id) {
        return None;
    }
    let state = r.org.state(id);
    let result = (state == OrgState::Organised)
        .then(|| r.agenda.memo(id).map(|m| result_of(r, m)))
        .flatten();
    Some(MemoOrg {
        state,
        result,
        retry: None,
    })
}

fn value(when: Option<When>) -> ChangeValue {
    when.map_or(ChangeValue::NoDate, |w| ChangeValue::Date {
        date: w.date,
        clock: w.clock,
    })
}

fn fields(fields: Fields) -> ChangeValue {
    match fields {
        Fields::Done { done, .. } => ChangeValue::Done(done),
        Fields::Due(due) => value(due),
        Fields::Span { start, .. } => value(start),
        Fields::Whole | Fields::Gone => ChangeValue::Gone,
    }
}

fn change_line(r: &Read, change: &ChangeRecord) -> ChangeLine {
    let a = r.agenda;
    ChangeLine {
        id: change.id,
        kind: change.kind,
        title: a.text(change.title).to_string(),
        phrase: a.text(change.phrase).to_string(),
        before: fields(change.before),
        after: fields(change.after),
        at: change.at,
        undone: change.undone,
        more: u32::try_from(a.parts(change.id).len()).unwrap_or(u32::MAX),
    }
}

pub(super) fn question_line(r: &Read, question: &Question) -> QuestionLine {
    QuestionLine {
        id: question.id,
        text: r.agenda.text(question.text).to_string(),
        day: match question.pending {
            Pending::Day { began, other, .. } => Some((began, other)),
            _ => None,
        },
    }
}

/// The result of one memo with the tasks and events it made that still exist, its changes and
/// its open questions.
pub fn result_of(r: &Read, m: &MemoRecord) -> MemoResult {
    let a = r.agenda;
    let texts = |list| a.texts(list).map(str::to_string).collect::<Vec<_>>();
    MemoResult {
        title: a.text(m.title).to_string(),
        summary: texts(m.summary),
        tags: a.ids(m.tags).map(|id| r.tag_title(id)).collect(),
        people: texts(m.people),
        projects: a.ids(m.projects).map(|id| r.project_title(id)).collect(),
        tasks: a
            .ids(m.tasks)
            .filter_map(|id| {
                a.task(id).map(|t| Linked {
                    id,
                    title: a.text(t.body.title).to_string(),
                })
            })
            .collect(),
        events: a
            .ids(m.events)
            .filter_map(|id| {
                a.event(id).map(|e| Linked {
                    id,
                    title: a.text(e.title).to_string(),
                })
            })
            .collect(),
        changes: a
            .ids(m.changes)
            .filter_map(|id| a.change(id))
            .map(|c| change_line(r, c))
            .collect(),
        questions: a
            .questions()
            .filter(|q| q.memo == m.memo)
            .map(|q| question_line(r, q))
            .collect(),
        notes: texts(m.notes),
        model: a.model(m.model).to_string(),
        at: stamp(m.at),
    }
}

/// What the application knows of organising that the agenda does not hold.
#[derive(Debug, Clone, Copy)]
pub struct OrgInputs {
    /// `ORGANISE`.
    pub on: bool,
    /// The memos *organise all* would queue.
    pub waiting: u32,
    /// The pending problem of the key or the account.
    pub problem: Option<Problem>,
    /// The newest failure the application kept since the power-on: class and time.
    pub failure: Option<OrgFailure>,
}

/// The newest committed organising: the memo with the latest result time.
fn last_done(r: &Read) -> Option<OrgDone> {
    let newest = r.agenda.memos().max_by_key(|m| (m.at, m.memo))?;
    Some(OrgDone {
        at: stamp(newest.at),
        model: r.agenda.model(newest.model).to_string(),
    })
}

/// The failure that is on show: a pending problem of the key or the account
/// first (it outlives a reboot, so it can be on show without a kept failure; its time is the kept
/// failure's when that was the same problem), else the failure the application kept since the
/// power-on. A reboot clears the kept one: the page then shows none.
pub fn last_failure(kept: Option<OrgFailure>, problem: Option<Problem>) -> Option<OrgFailure> {
    let Some(problem) = problem else {
        return kept;
    };
    let class = OrgFailureClass::Service(problem);
    Some(OrgFailure {
        class,
        at: kept
            .filter(|failure| failure.class == class)
            .and_then(|f| f.at),
    })
}

/// The next reminder, or why there is none: reminders are waiting but there is no
/// clock to set an alarm by.
fn next_reminder(r: &Read) -> NextReminder {
    match r.now {
        Some(now) => reminder::next_alarm(r.agenda, now, r.rule, r.remind)
            .map_or(NextReminder::None, NextReminder::At),
        None if reminders_waiting(r) => NextReminder::NoClock,
        None => NextReminder::None,
    }
}

fn reminders_waiting(r: &Read) -> bool {
    use nota_core::agenda::model::ReminderState::{Pending, Snoozed};
    let a = r.agenda;
    let pending = |list| {
        a.reminders(list)
            .iter()
            .any(|x| matches!(x.state, Pending | Snoozed(_)))
    };
    a.tasks().any(|t| !t.done && pending(t.body.reminders))
        || a.events().any(|e| pending(e.reminders))
}

/// The organise numbers of the settings group, the list's offer and the status.
pub fn status(r: &Read, input: OrgInputs) -> OrgStatus {
    let counts: PerState = r.org.counts();
    OrgStatus {
        on: input.on,
        not_organised: input.waiting,
        counts,
        last_done: last_done(r),
        last_failure: last_failure(input.failure, input.problem),
        questions: u32::try_from(question::waiting(r.agenda)).unwrap_or(u32::MAX),
        reminder: next_reminder(r),
    }
}

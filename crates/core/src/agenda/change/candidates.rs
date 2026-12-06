// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The candidates a follow-up round offers for a change (`P_EDIT_CANDIDATES`, `P_TASKS_DONE_DAYS`).
//!
//! The order is the one the evaluation scorer uses for the same lists (`lists()` in
//! `tests/evalset.rs`): nearest date first, undated last, ties in id order.

use crate::agenda::arena::TextRef;
use crate::agenda::model::{Agenda, ChangeKind, Event, ItemRef, ProjectId, Task};
use crate::date::{CivilDate, Clock};
use crate::params::{P_EDIT_CANDIDATES, P_TASKS_DONE_DAYS};
use crate::time::UnixSecs;

/// When the memo was recorded, in the speaker's zone and as an instant. `None` where the device had
/// no clock: nothing is then filtered by time and every distance counts as zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recorded {
    pub day: CivilDate,
    pub at: UnixSecs,
}

/// A task or event that may be the one a phrase means. The title is read with `Agenda::text`; the
/// model sees the candidate's position in the list, never its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub item: ItemRef,
    pub title: TextRef,
    /// A task's project; an event has none.
    pub project: Option<ProjectId>,
    pub date: Option<CivilDate>,
    pub clock: Option<Clock>,
}

/// The candidates for a change of `kind`, at most `P_EDIT_CANDIDATES`:
/// open tasks for `done` and `reschedule_task`, tasks done in the last `P_TASKS_DONE_DAYS` for
/// `reopen` (a task done with no clock cannot be judged old and stays in), events from the
/// recording's day on, and those without a date, for `reschedule_event`, and both open tasks and
/// those events in one list for `delete` (a task or an event).
pub fn candidates(kind: ChangeKind, agenda: &Agenda, recorded: Option<Recorded>) -> Vec<Candidate> {
    let mut list = match kind {
        ChangeKind::Done | ChangeKind::RescheduleTask => tasks(agenda, |t| !t.done),
        ChangeKind::Reopen => {
            let window = i64::from(P_TASKS_DONE_DAYS) * 86_400;
            tasks(agenda, |t| {
                t.done
                    && match (t.done_at, recorded) {
                        (Some(done), Some(rec)) => done.get() >= rec.at.get() - window,
                        _ => true,
                    }
            })
        }
        ChangeKind::RescheduleEvent => events(agenda, recorded),
        ChangeKind::Delete => {
            let mut both = tasks(agenda, |t| !t.done);
            both.extend(events(agenda, recorded));
            both
        }
    };
    let distance = |c: &Candidate| match (c.date, recorded) {
        (Some(d), Some(rec)) => (false, (d.days() - rec.day.days()).unsigned_abs()),
        (Some(_), None) => (false, 0),
        (None, _) => (true, 0),
    };
    crate::sorted::by_cached_key(&mut list, distance);
    list.truncate(P_EDIT_CANDIDATES);
    list
}

/// The candidate for one item that exists, as the lists above make it: what a question's own
/// candidates are shown as.
pub fn candidate_of(agenda: &Agenda, item: ItemRef) -> Option<Candidate> {
    match item {
        ItemRef::Task(id) => {
            let t = agenda.task(id)?;
            Some(task_candidate(t))
        }
        ItemRef::Event(id) => {
            let e = agenda.event(id)?;
            Some(event_candidate(e))
        }
    }
}

fn task_candidate(t: &Task) -> Candidate {
    Candidate {
        item: ItemRef::Task(t.id),
        title: t.body.title,
        project: Some(t.body.project),
        date: t.body.due.map(|w| w.date),
        clock: t.body.due.and_then(|w| w.clock),
    }
}

fn event_candidate(e: &Event) -> Candidate {
    Candidate {
        item: ItemRef::Event(e.id),
        title: e.title,
        project: None,
        date: e.start.map(|w| w.date),
        clock: e.start.and_then(|w| w.clock),
    }
}

fn tasks(agenda: &Agenda, keep: impl Fn(&Task) -> bool) -> Vec<Candidate> {
    agenda
        .tasks()
        .filter(|t| keep(t))
        .map(task_candidate)
        .collect()
}

fn events(agenda: &Agenda, recorded: Option<Recorded>) -> Vec<Candidate> {
    agenda
        .events()
        .filter(|e| match (e.start, recorded) {
            (Some(start), Some(rec)) => start.date >= rec.day,
            _ => true,
        })
        .map(event_candidate)
        .collect()
}

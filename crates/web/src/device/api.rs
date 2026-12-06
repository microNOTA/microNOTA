// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The device API's lists, built from the agenda: the tasks,
//! the events and the questions as `outlet::wire`'s records, the page of a list only. Pure
//! functions of a [`Read`], like the page's reads, so the firmware and the host tests run one code.
//!
//! The words are the user's own; nothing here logs them.
//!
//! Pure: `ApiTasks`, `ApiEvents`, `ApiPage`.

use nota_core::agenda::index::{event_begins, event_between};
use nota_core::outlet::wire::{EventRecord, QuestionRecord, TaskRecord};

use super::tasks::in_scope;
use super::Read;
use crate::backend::{ApiEvents, ApiPage, ApiTasks, DoneFilter, TaskFilter, TaskState};

/// One page of the tasks the query names, in the order of their numbers.
pub fn tasks(r: &Read, query: &ApiTasks) -> ApiPage<TaskRecord> {
    let filter = TaskFilter {
        project: query.project.clone(),
        tag: query.tag.clone(),
        done: DoneFilter::Listed,
    };
    let wanted: Vec<_> = r
        .agenda
        .tasks()
        .filter(|task| match query.state {
            TaskState::Open => !task.done,
            TaskState::Done => task.done,
            TaskState::All => true,
        })
        .filter(|task| in_scope(r, task, &filter))
        .map(|task| task.id)
        .collect();
    ApiPage::of(&wanted, query.page, |id| {
        r.agenda
            .task(*id)
            .map(|task| TaskRecord::of(r.agenda, task))
    })
}

/// One page of the events on the days the query names, by the day and time they begin and then
/// by number; the undated ones come last.
pub fn events(r: &Read, query: &ApiEvents) -> ApiPage<EventRecord> {
    let mut wanted: Vec<_> = r
        .agenda
        .events()
        .filter(|event| event_between(event, query.from, query.to))
        .map(|event| (event_begins(event).is_none(), event_begins(event), event.id))
        .collect();
    nota_core::sorted::ordered(&mut wanted);
    ApiPage::of(&wanted, query.page, |&(.., id)| {
        r.agenda
            .event(id)
            .map(|event| EventRecord::of(r.agenda, event))
    })
}

/// The waiting questions, oldest first (at most `P_QST_MAX`: one page).
pub fn questions(r: &Read) -> Vec<QuestionRecord> {
    let mut waiting: Vec<_> = r.agenda.questions().collect();
    nota_core::sorted::by_key(&mut waiting, |q| (q.asked, q.id));
    waiting
        .into_iter()
        .map(|q| QuestionRecord::of(r.agenda, q))
        .collect()
}

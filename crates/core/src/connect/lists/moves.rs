// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A task changes list: [`moves`] finds the device's moves for the push, and
//! [`recognise`] the remote ones that Microsoft To Do and Google Tasks show as a delete in one list and a new task in
//! another, within one read.
//!
//! **Where a linked task is.** A link keeps no list, so a Tasks link's `href` says: the chosen list whose id the `href`
//! equals or, when the id ends in `/` (a CalDAV collection), starts with. Graph and Google write the list id into the
//! link's `h` when they link a task, so a move rewrites it. A link with no such list cannot be moved (it is skipped).
//!
//! **A remote move.** The App holds back the deletes of linked tasks until the read ends, applies the creates as they
//! come and notes the tasks they made; then [`recognise`] pairs each deleted task with a created one of the same
//! normalised title and due (a date alone against a date and time counts: Microsoft and Google lose the time) in another
//! project. The deleted one keeps its tags, reminders and history and takes the new one's link and project; the created
//! one is removed without a tombstone (the other side holds it).

use super::list_for;
use crate::agenda::model::{Agenda, Task, TaskId, When};
use crate::connect::{ConnSettings, ConnState, ListChoice, Slot};
use crate::normalise;
use crate::pause;

/// How many tasks a walk looks at between two [`pause::point`]s.
const PAUSE_EVERY: usize = 200;

/// What a changed task asks of the other side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Moved {
    /// Into another chosen list: create it there, delete it from `from` (the id changes on the providers that move so;
    /// CalDAV puts the same `UID` into the new collection).
    To { from: String, to: String },
    /// Into a project with no list (device-only): the other side's copy is deleted and the link dropped, the task stays.
    Leave { from: String },
}

/// The moves of the linked tasks of this connection that changed since their send, in task order. A task whose list
/// cannot be told (see the module description) is not here.
pub fn moves(agenda: &Agenda, state: &ConnState, settings: &ConnSettings) -> Vec<(TaskId, Moved)> {
    let mut out = Vec::new();
    if !state.belongs_to(settings) {
        return out;
    }
    for (n, task) in agenda.tasks().enumerate() {
        if n % PAUSE_EVERY == 0 {
            pause::point();
        }
        let Some(link) = task
            .link
            .filter(|l| l.slot == Slot::Task && l.epoch == settings.epoch && task.changed > l.ds)
        else {
            continue;
        };
        let Some(held) = held_in(state, agenda.text(link.href)) else {
            continue;
        };
        match list_for(state, task.body.project) {
            Some(to) if to.id == held.id => {}
            Some(to) => out.push((
                task.id,
                Moved::To {
                    from: held.id.clone(),
                    to: to.id.clone(),
                },
            )),
            None => out.push((
                task.id,
                Moved::Leave {
                    from: held.id.clone(),
                },
            )),
        }
    }
    out
}

/// The chosen list an object address says it is in.
fn held_in<'a>(state: &'a ConnState, href: &str) -> Option<&'a ListChoice> {
    if href.is_empty() {
        return None;
    }
    state
        .lists
        .iter()
        .filter(|l| href == l.id || (l.id.ends_with('/') && href.starts_with(&l.id)))
        .max_by_key(|l| l.id.len())
}

/// A deleted task and the task a read made of its moved copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Merge {
    /// The task the user knows: keeps its history, takes `created`'s link and project.
    pub keep: TaskId,
    /// The task the read made: removed, with no tombstone.
    pub created: TaskId,
}

/// Pairs the tasks whose remote copy was deleted in this read (`deleted`) with the tasks this read created (`created`):
/// the same normalised title, the same due and another project. One to one, the earliest created first.
pub fn recognise(agenda: &Agenda, deleted: &[TaskId], created: &[TaskId]) -> Vec<Merge> {
    let mut pool: Vec<Option<Sig>> = created.iter().map(|&id| Sig::of(agenda, id)).collect();
    let mut out = Vec::new();
    for (n, &old) in deleted.iter().enumerate() {
        if n % PAUSE_EVERY == 0 {
            pause::point();
        }
        let Some(old_sig) = Sig::of(agenda, old) else {
            continue;
        };
        let hit = pool
            .iter()
            .position(|new| new.as_ref().is_some_and(|new| old_sig.moved_to(new)));
        if let Some(at) = hit {
            if let Some(new) = pool[at].take() {
                out.push(Merge {
                    keep: old,
                    created: new.id,
                });
            }
        }
    }
    out
}

/// What identifies a task across a move.
struct Sig {
    id: TaskId,
    key: String,
    due: Option<When>,
    project: u32,
}

impl Sig {
    fn of(agenda: &Agenda, id: TaskId) -> Option<Sig> {
        let task: &Task = agenda.task(id)?;
        let key = normalise::key(agenda.text(task.body.title));
        (!key.is_empty()).then_some(Sig {
            id,
            key,
            due: task.body.due,
            project: task.body.project.get(),
        })
    }

    fn moved_to(&self, new: &Sig) -> bool {
        self.id != new.id
            && self.key == new.key
            && self.project != new.project
            && same_due(self.due, new.due)
    }
}

/// Equal days; times too when both sides have one (Microsoft and Google keep the date only).
fn same_due(a: Option<When>, b: Option<When>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.date == b.date && (a.clock.is_none() || b.clock.is_none() || a.clock == b.clock)
        }
        _ => false,
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What waits for a connection:
//! [`waiting`] walks the agenda once and says which projects need a list, which deletes, creates and updates are due.
//!
//! * an **update** is a linked task, event or project of the slot's epoch with `changed > link.ds` (the stamp the item
//!   had when its last batch was built, so an item changed again meanwhile keeps waiting);
//! * a **create** is an unlinked item in scope: every dated event for the Calendar row, every task of a project that has
//!   a chosen list (Inbox: the default list) for the Tasks row; *Only new items* admits those made at or after `from`;
//! * a **delete** is a `gone` row of the slot's epoch; a **list** is a project that needs one made, under `P_CONN_LISTS`.
//!
//! An item whose link belongs to another connection counts as unlinked. A state of another connection or kind than the
//! settings' waits for nothing: the caller starts a fresh one (a first sync). Memos, questions, tags and settings are
//! never read. The count feeds the status and the session's trigger. [`waiting_at`] also leaves out the creates of tasks
//! done longer than `P_CONN_DONE_PAST` ago.

use std::collections::BTreeSet;

use super::lists::same_name;
use super::{list_for, ConnSettings, ConnState, First, Gone, Link, Slot, Subject};
use crate::agenda::model::{Agenda, Project, ProjectId};
use crate::params::{P_CONN_DONE_PAST, P_CONN_LISTS};
use crate::pause;
use crate::time::UnixSecs;

/// How many items one walk looks at between two [`pause::point`]s.
const PAUSE_EVERY: usize = 200;
const DONE_PAST_SECS: i64 = (P_CONN_DONE_PAST.get() / 1000) as i64;

/// What a push has to send, in the order it goes out: lists, deletes, creates, updates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Waiting {
    /// Projects that need a list made on the other side (the Tasks row only).
    pub lists: Vec<ProjectId>,
    /// Device deletes the other side has not confirmed.
    pub deletes: Vec<Gone>,
    /// Items the other side does not hold yet.
    pub creates: Vec<Subject>,
    /// Linked items changed since their last send; a project here was renamed.
    pub updates: Vec<Subject>,
    /// Projects that would get a list but for `P_CONN_LISTS`: device only, which the page says. Not counted.
    pub device_only: Vec<ProjectId>,
}

impl Waiting {
    /// The number the status and the session's trigger use (`ConnWork.waiting`).
    pub fn count(&self) -> usize {
        self.lists.len() + self.deletes.len() + self.creates.len() + self.updates.len()
    }

    pub fn is_empty(&self) -> bool {
        self.count() == 0
    }
}

/// What waits for `slot`: see the module description. `state` and `settings` are the connection's own. This one has no
/// clock: a done task of any age is a create; the session uses [`waiting_at`].
pub fn waiting(agenda: &Agenda, state: &ConnState, settings: &ConnSettings, slot: Slot) -> Waiting {
    waiting_since(agenda, state, settings, slot, None)
}

/// [`waiting`] at `now`: a task done longer than `P_CONN_DONE_PAST` ago is not a create (it is not sent), so it
/// is not counted either and cannot start a session that has nothing to send.
pub fn waiting_at(
    agenda: &Agenda,
    state: &ConnState,
    settings: &ConnSettings,
    slot: Slot,
    now: UnixSecs,
) -> Waiting {
    let cutoff = now.get().saturating_sub(DONE_PAST_SECS);
    waiting_since(agenda, state, settings, slot, Some(cutoff))
}

fn waiting_since(
    agenda: &Agenda,
    state: &ConnState,
    settings: &ConnSettings,
    slot: Slot,
    done_before: Option<i64>,
) -> Waiting {
    let mut walk = Walk {
        agenda,
        state,
        slot,
        epoch: settings.epoch,
        steps: 0,
        done_before,
    };
    let mut out = Waiting::default();
    if !state.belongs_to(settings) {
        return out;
    }
    match slot {
        Slot::Cal => walk.events(&mut out),
        Slot::Task => walk.tasks_and_projects(&mut out),
    }
    out.deletes = walk.deletes();
    out
}

struct Walk<'a> {
    agenda: &'a Agenda,
    state: &'a ConnState,
    slot: Slot,
    epoch: super::Epoch,
    steps: usize,
    /// Done before this moment (UTC seconds) is too old to send.
    done_before: Option<i64>,
}

impl Walk<'_> {
    fn step(&mut self) {
        self.steps += 1;
        if self.steps % PAUSE_EVERY == 0 {
            pause::point();
        }
    }

    /// A done task whose day is past `P_CONN_DONE_PAST` (the clock is known).
    fn too_old(&self, task: &crate::agenda::model::Task) -> bool {
        let at = task.done_at.unwrap_or(task.changed).get();
        task.done && self.done_before.is_some_and(|before| at < before)
    }

    /// The link is this connection's own.
    fn mine(&self, link: Option<Link>) -> Option<Link> {
        link.filter(|l| l.slot == self.slot && l.epoch == self.epoch)
    }

    /// An unlinked item made at `created` goes out: always after *Send my items* (and while the question is
    /// unanswered, the default), only if made since the connection began after *Only new items*, or
    /// if the device's version won over the other side's delete and the other side must get it again (`name`: `t12`).
    fn admits(&self, created: UnixSecs, name: impl FnOnce() -> String) -> bool {
        self.state.first != Some(First::New)
            || created.get() >= self.state.from
            || (!self.state.again.is_empty() && self.state.is_again(&name()))
    }

    fn events(&mut self, out: &mut Waiting) {
        let agenda = self.agenda;
        for event in agenda.events() {
            self.step();
            if event.is_undated() {
                continue;
            }
            match self.mine(event.link) {
                Some(link) if event.changed > link.ds => out.updates.push(Subject::Event(event.id)),
                Some(_) => {}
                None if self.admits(event.created, || format!("e{}", event.id.get())) => {
                    out.creates.push(Subject::Event(event.id))
                }
                None => {}
            }
        }
    }

    fn tasks_and_projects(&mut self, out: &mut Waiting) {
        let agenda = self.agenda;
        // Projects without a list whose tasks would go out, if they had one.
        let mut wanted = BTreeSet::new();
        for task in agenda.tasks() {
            self.step();
            match self.mine(task.link) {
                Some(link) if task.changed > link.ds => out.updates.push(Subject::Task(task.id)),
                Some(_) => {}
                None if !self.admits(task.created, || format!("t{}", task.id.get()))
                    || self.too_old(task) => {}
                None if list_for(self.state, task.body.project).is_some() => {
                    out.creates.push(Subject::Task(task.id));
                }
                None => {
                    wanted.insert(task.body.project.get());
                }
            }
        }
        self.projects(&wanted, out);
    }

    /// Linked projects renamed since their send are updates (an archive or a reorder also moves `changed`, but not the
    /// name the list had at the last sync); a project with no list gets one while there is room, when the user
    /// sent everything, or it or one of its tasks is new (a project has no creation stamp, its `changed` is the nearest:
    /// a rename of an old project after the connect counts as touched), else it is device only.
    fn projects(&mut self, wanted: &BTreeSet<u32>, out: &mut Waiting) {
        let agenda = self.agenda;
        let mut room = P_CONN_LISTS.saturating_sub(self.state.lists.len());
        for project in agenda.projects() {
            self.step();
            if let Some(link) = self.mine(project.link) {
                if project.id != ProjectId::INBOX
                    && project.changed > link.ds
                    && self.renamed(project, link)
                {
                    out.updates.push(Subject::Project(project.id));
                }
                continue;
            }
            let listed = self
                .state
                .lists
                .iter()
                .any(|l| l.project == project.id.get());
            let new =
                self.admits(project.changed, String::new) || wanted.contains(&project.id.get());
            if project.id == ProjectId::INBOX || project.archived || listed || !new {
                continue;
            }
            if room == 0 {
                out.device_only.push(project.id);
                continue;
            }
            room -= 1;
            out.lists.push(project.id);
        }
    }

    /// The project's name is not the one its list had at the last sync.
    fn renamed(&self, project: &Project, link: Link) -> bool {
        let id = self.agenda.text(link.id);
        self.state
            .lists
            .iter()
            .find(|l| l.id == id)
            .is_some_and(|l| !same_name(&l.name, self.agenda.text(project.title)))
    }

    fn deletes(&mut self) -> Vec<Gone> {
        let agenda = self.agenda;
        let mut deletes = Vec::new();
        for gone in agenda.gone() {
            self.step();
            if gone.slot == self.slot && gone.epoch == self.epoch {
                deletes.push(*gone);
            }
        }
        deletes
    }
}

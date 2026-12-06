// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What an [`Agenda`] keeps for the connectors: the links on its rows, the unconfirmed deletes and the
//! creates about to be sent.
//!
//! The two tables are small (rows exist only between a device delete or create and the other side's
//! confirmation), so they are plain vectors searched in order, beyond `P_CAPACITY` of the items they are about.

use super::store::Agenda;
use super::{Error, Kind};
use crate::agenda::arena::TextRef;
use crate::connect::{Epoch, Gone, Link, Pending, Slot, Subject, What};
use crate::params::P_CAPACITY;
use crate::time::UnixSecs;

impl Agenda {
    /// The link of a task, event or project, if it has one.
    pub fn link_of(&self, subject: Subject) -> Option<Link> {
        match subject {
            Subject::Task(id) => self.task(id)?.link,
            Subject::Event(id) => self.event(id)?.link,
            Subject::Project(id) => self.project(id)?.link,
        }
    }

    /// Whether the task, event or project is there.
    pub fn has_subject(&self, subject: Subject) -> bool {
        match subject {
            Subject::Task(id) => self.task(id).is_some(),
            Subject::Event(id) => self.event(id).is_some(),
            Subject::Project(id) => self.project(id).is_some(),
        }
    }

    /// Sets (or, with `None`, removes) the link of an item; `false` when the item is not there.
    pub fn set_link(&mut self, subject: Subject, link: Option<Link>) -> bool {
        let slot = match subject {
            Subject::Task(id) => self.task_mut(id).map(|t| &mut t.link),
            Subject::Event(id) => self.event_mut(id).map(|e| &mut e.link),
            Subject::Project(id) => self.project_mut(id).map(|p| &mut p.link),
        };
        slot.map(|slot| *slot = link).is_some()
    }

    /// Drops every link of `slot` made by the connection `epoch`, or only those of one list
    /// (`Some(list)`): the list's own project link, its tasks' links, and the tombstones and pending
    /// creates of its tasks. Items stay; so does everything that is not that connection's.
    pub fn drop_links(&mut self, slot: Slot, epoch: Epoch, list: Option<&str>) {
        let mine = |l: &Link| l.slot == slot && l.epoch == epoch;
        let in_list = |a: &Agenda, project| {
            list.is_none_or(|list| {
                a.project(project)
                    .and_then(|p| p.link)
                    .is_some_and(|l| a.text(l.id) == list)
            })
        };
        let pending: Vec<bool> = self
            .pending
            .iter()
            .map(|p| {
                mine_of(p.slot, p.epoch, slot, epoch)
                    && self
                        .task(p.task)
                        .is_none_or(|t| in_list(self, t.body.project))
            })
            .collect();
        let gone: Vec<bool> = self
            .gone
            .iter()
            .map(|g| {
                mine_of(g.slot, g.epoch, slot, epoch) && list.is_none_or(|l| self.text(g.list) == l)
            })
            .collect();
        let tasks: Vec<_> = self
            .tasks()
            .filter(|t| t.link.is_some_and(|l| mine(&l)) && in_list(self, t.body.project))
            .map(|t| t.id)
            .collect();
        let events: Vec<_> = self
            .events()
            .filter(|e| list.is_none() && e.link.is_some_and(|l| mine(&l)))
            .map(|e| e.id)
            .collect();
        let projects: Vec<_> = self
            .projects()
            .filter(|p| {
                p.link
                    .is_some_and(|l| mine(&l) && list.is_none_or(|list| self.text(l.id) == list))
            })
            .map(|p| p.id)
            .collect();
        for id in tasks {
            self.set_link(Subject::Task(id), None);
        }
        for id in events {
            self.set_link(Subject::Event(id), None);
        }
        for id in projects {
            self.set_link(Subject::Project(id), None);
        }
        drop_flagged(&mut self.pending, &pending);
        drop_flagged(&mut self.gone, &gone);
    }

    // --- tombstones ------------------------------------------------------------------------

    /// The deletes the other side has not confirmed, in the order they were made.
    pub fn gone(&self) -> &[Gone] {
        &self.gone
    }

    /// Adds a tombstone; beyond as many as the agenda has room for items it is [`Error::Full`].
    pub fn add_gone(&mut self, gone: Gone) -> Result<(), Error> {
        if self.gone.len() >= items_room() {
            return Err(Error::Full(Kind::Task));
        }
        self.gone.push(gone);
        Ok(())
    }

    /// Leaves the tombstone of a linked task or event that is about to be removed: everything the delete
    /// request needs, since the item is gone then. Nothing for an item with no link or none there, and for a project (a
    /// list's fate is `link.drop`'s). A table with no room (as many unconfirmed deletes as items the device can hold)
    /// gives up its oldest: the newest delete is the one the user just made.
    pub fn tomb(&mut self, subject: Subject, at: UnixSecs) {
        let (what, link, project) = match subject {
            Subject::Task(id) => match self.task(id) {
                Some(t) => (What::Task, t.link, Some(t.body.project)),
                None => return,
            },
            Subject::Event(id) => match self.event(id) {
                Some(e) => (What::Event, e.link, None),
                None => return,
            },
            Subject::Project(_) => return,
        };
        let Some(link) = link else { return };
        let list = project
            .and_then(|p| self.project(p)?.link)
            .filter(|l| l.slot == link.slot && l.epoch == link.epoch)
            .map_or(TextRef::EMPTY, |l| l.id);
        if self.gone.len() >= items_room() {
            self.gone.remove(0);
        }
        self.gone.push(Gone {
            slot: link.slot,
            epoch: link.epoch,
            what,
            id: link.id,
            version: link.version,
            href: link.href,
            occ: link.occ,
            list,
            at,
        });
    }

    /// Whether the delete of the item `link` names (same connection, id and occurrence) is still unconfirmed.
    pub fn has_tomb(&self, link: &Link) -> bool {
        self.gone.iter().any(|g| self.tomb_of_link(g, link))
    }

    /// Removes the tombstone of the item `link` names: the delete was undone, or the other side's item came back as a new
    /// one. `true` when there was one.
    pub fn untomb(&mut self, link: &Link) -> bool {
        let hit: Vec<bool> = self
            .gone
            .iter()
            .map(|g| self.tomb_of_link(g, link))
            .collect();
        let found = hit.contains(&true);
        drop_flagged(&mut self.gone, &hit);
        found
    }

    fn tomb_of_link(&self, g: &Gone, link: &Link) -> bool {
        let (id, occ) = (self.text(link.id), self.text(link.occ));
        self.is_tomb_of(g, link.slot, Some(link.epoch), id, occ)
    }

    /// Sets the version of the tombstone of remote item `id` (occurrence `occ`) of `slot`: the other side changed the
    /// item after the device deleted it, the device's delete stands, and its precondition must name what is there now.
    /// `false` when there is no such tombstone.
    pub fn renew_gone(
        &mut self,
        slot: Slot,
        id: &str,
        occ: &str,
        version: &str,
    ) -> Result<bool, Error> {
        let at = self
            .gone
            .iter()
            .position(|g| self.is_tomb_of(g, slot, None, id, occ));
        let Some(at) = at else { return Ok(false) };
        let version = self.add_text(version)?;
        self.gone[at].version = version;
        Ok(true)
    }

    fn is_tomb_of(&self, g: &Gone, slot: Slot, epoch: Option<Epoch>, id: &str, occ: &str) -> bool {
        g.slot == slot
            && epoch.is_none_or(|e| g.epoch == e)
            && self.text(g.id) == id
            && self.text(g.occ) == occ
    }

    /// Removes the tombstones of `slot` whose remote id is among `ids` (the other side confirmed them). A tombstone of one
    /// occurrence of a series is not among them: its own id and occurrence are confirmed by [`Agenda::confirm_gone_occ`].
    pub fn confirm_gone(&mut self, slot: Slot, ids: &[String]) {
        let hit: Vec<bool> = self
            .gone
            .iter()
            .map(|g| {
                g.slot == slot
                    && self.text(g.occ).is_empty()
                    && ids.iter().any(|id| id == self.text(g.id))
            })
            .collect();
        drop_flagged(&mut self.gone, &hit);
    }

    /// Removes the tombstone of occurrence `occ` of remote item `id`: the other side confirmed that
    /// occurrence's delete, the series' and its other occurrences' tombstones stay.
    pub fn confirm_gone_occ(&mut self, slot: Slot, id: &str, occ: &str) {
        let hit: Vec<bool> = self
            .gone
            .iter()
            .map(|g| self.is_tomb_of(g, slot, None, id, occ))
            .collect();
        drop_flagged(&mut self.gone, &hit);
    }

    // --- creates about to go out -----------------------------------------------------------

    /// The creates recorded before their request.
    pub fn pending_creates(&self) -> &[Pending] {
        &self.pending
    }

    /// Records a create; one for the same task and row is replaced.
    pub fn set_pending(&mut self, pending: Pending) -> Result<(), Error> {
        let same = |p: &Pending| p.slot == pending.slot && p.task == pending.task;
        if let Some(held) = self.pending.iter_mut().find(|p| same(p)) {
            *held = pending;
        } else if self.pending.len() < P_CAPACITY.tasks as usize {
            self.pending.push(pending);
        } else {
            return Err(Error::Full(Kind::Task));
        }
        Ok(())
    }

    /// Whether [`Agenda::set_pending`] would take a create of `task` on `slot`.
    pub fn pending_room(&self, slot: Slot, task: crate::agenda::model::TaskId) -> bool {
        self.pending.len() < P_CAPACITY.tasks as usize
            || self
                .pending
                .iter()
                .any(|p| p.slot == slot && p.task == task)
    }

    /// Takes the pending create of `task` on `slot` away (its link was set).
    pub fn clear_pending(&mut self, slot: Slot, task: crate::agenda::model::TaskId) {
        self.pending.retain(|p| !(p.slot == slot && p.task == task));
    }
}

/// As many tombstones as items the device can hold.
fn items_room() -> usize {
    let c = P_CAPACITY;
    (c.tasks + c.events + c.projects) as usize
}

/// Removes the elements whose flag is set (the flags were computed with the agenda's texts at hand).
fn drop_flagged<T>(rows: &mut Vec<T>, flags: &[bool]) {
    let mut flags = flags.iter();
    rows.retain(|_| !flags.next().copied().unwrap_or(false));
}

fn mine_of(slot: Slot, epoch: Epoch, want_slot: Slot, want_epoch: Epoch) -> bool {
    slot == want_slot && epoch == want_epoch
}

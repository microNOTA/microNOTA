// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A plan as the record the device writes: [`act`]
//! finds the device's side of one remote item ([`find`]: by link, else the unconfirmed delete, else in the first read the
//! unlinked item it matches), plans it ([`plan`]) and
//! turns the plan into one [`Act`]: nothing, a refusal, a tag to make first, or a [`Write`], the `Op` of **one** record
//! (`src: connector`) with the undo line it leaves. Pure, on the agenda as it is now; the App sends the record and
//! counts the item only after `Appended`.
//!
//! * a created or changed row is checked as the page's form is (`check_task_row`, `check_event_row`): an item the device
//!   refuses is `Act::Refuse` (*not synced*), the read goes on; its tags are looked up by the normalised name, a missing
//!   one is made first (`Act::Tag`, its own record), one that cannot be made is left off (`skipped`);
//! * the undo line of a remote win holds the device's row before (`Prior`), of a device win the other side's version as a
//!   device row with `lost` (its `after` is the item's own stamp, which the record leaves alone: only the link moves);
//! * **deletes**: a remote delete the device follows is `Act::Delete` (`Op::TaskDelete` or
//!   `EventDelete` with the line that makes the item again, `What::Deleted`; no tombstone, the other side knows); a device
//!   change that wins over a remote delete takes the link away (`task.set` without it: the item goes out as a new one, the
//!   old link's version is stale); a remote change after a device delete either makes a new item (it wins; the `gone` row
//!   goes with the record, `journal::apply`) or renews the `gone` row's version (the device's delete stands); a remote
//!   delete of an item the device already deleted confirms the `gone` row (`link.gone`).

use crate::agenda::edit::{check_event_row, check_task_row, Rejected};
use crate::agenda::journal::{
    ConfirmRow, EventRow, LinkRow, LinkSetRow, Op, RenewRow, SubjectRow, TagRow, TaskRow,
};
use crate::agenda::model::{Agenda, EventId, TagId, Task, TaskId};
use crate::connect::conv::RemoteItem;
use crate::connect::{push, Kind, Reason, Slot};
use crate::normalise;
use crate::outlet::undo::{Draft, Item, Prior, What};
use crate::pause;
use crate::settings::Invalid;
use crate::text::pct;
use crate::time::UnixSecs;

use super::first::{matching, Hit};
use super::{plan, Device, Env, Held, Made, Plan, Remote, Row, Tomb, Winner};

/// Rows looked at between two [`pause::point`]s.
const PAUSE_EVERY: usize = 200;

/// What the record does to the device, for the count of a read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Did {
    /// A new item.
    Created,
    /// The other side's version replaced the device's.
    Changed,
    /// Only the link was set.
    Linked,
    /// The device's version won; the other side's is in the undo list (or, over a delete, the other side's change or
    /// delete is simply not followed).
    Lost,
    /// The other side deleted the item and the device followed.
    Deleted,
    /// The device's change won over the other side's delete: the item lost its link and goes out again as a new one
    /// (counts as `lost`; `ConnState::send_again` names it).
    Remade,
    /// The other side confirmed a delete the device made (`link.gone`): nothing changes on the device.
    Confirmed,
}

/// One record to send.
pub struct Write {
    pub op: Op,
    /// The record's `at`, the stamp the item takes.
    pub at: UnixSecs,
    /// `None` for a tag.
    pub did: Option<Did>,
    pub draft: Option<Draft>,
    /// The names under which the item may be in the *not synced* list; applied, it leaves it.
    pub names: Vec<String>,
    /// The name to refuse it under if the agenda refuses the record (`Act::Refuse`'s).
    pub name: String,
}

impl Write {
    /// A record with nothing to count, no line and no name: a clean-up or the place made for another item.
    pub fn bare(op: Op, at: UnixSecs) -> Write {
        Write {
            op,
            at,
            did: None,
            draft: None,
            names: Vec::new(),
            name: String::new(),
        }
    }
}

/// What to do with one remote item.
pub enum Act {
    /// No record: the same version again, or the push sends the device's change.
    Nothing,
    /// *Not synced*: `name` is the device's name for the item (`t12`, `e7`) or the remote id of one the device never had.
    Refuse {
        name: String,
        why: Reason,
    },
    /// A plan the record cannot carry (an item the plan names that is not there): nothing is applied.
    Deferred,
    /// The other side's delete, followed: the App may hold a task's until the read ends (a move between lists shows as a
    /// delete and a create).
    Delete(Write),
    /// The tag (its normalised key is the first part) must exist before the item's record.
    Tag(String, Write),
    Write(Write),
}

enum Owned {
    Task(TaskRow, Vec<String>),
    Event(EventRow),
}

/// The device's side of a remote item, owned (the agenda changes under a record).
pub struct Found {
    item: Option<Owned>,
    tomb: Option<(String, UnixSecs)>,
}

impl Found {
    pub fn device(&self) -> Device<'_> {
        match (&self.item, &self.tomb) {
            (Some(Owned::Task(row, tags)), _) => Device::held(Held::Task { row, tags }),
            (Some(Owned::Event(row)), _) => Device::held(Held::Event(row)),
            (None, Some((version, at))) => Device::deleted(Tomb { version, at: *at }),
            (None, None) => Device::none(),
        }
    }

    /// The device's name for the item.
    pub fn name(&self) -> Option<String> {
        match self.item.as_ref()? {
            Owned::Task(row, _) => Some(format!("t{}", row.id)),
            Owned::Event(row) => Some(format!("e{}", row.id)),
        }
    }

    fn prior(&self) -> Option<Prior> {
        match self.item.as_ref()? {
            Owned::Task(row, _) => Some(Prior::Task(row.clone())),
            Owned::Event(row) => Some(Prior::Event(row.clone())),
        }
    }

    /// The device's number of the task, if the item is one.
    pub fn task(&self) -> Option<u32> {
        match self.item.as_ref()? {
            Owned::Task(row, _) => Some(row.id),
            Owned::Event(_) => None,
        }
    }

    fn changed(&self) -> Option<i64> {
        match self.item.as_ref()? {
            Owned::Task(row, _) => Some(row.changed),
            Owned::Event(row) => Some(row.changed),
        }
    }

    fn subject(&self) -> Option<SubjectRow> {
        match self.item.as_ref()? {
            Owned::Task(row, _) => Some(SubjectRow::Task(row.id)),
            Owned::Event(row) => Some(SubjectRow::Event(row.id)),
        }
    }
}

/// The device's item that carries this remote item's link (same connection and epoch, same id and occurrence), else the
/// unconfirmed delete of it, else the unlinked item whose create key it carries, else (the first read,
/// `Env::first`) the unlinked item it is the same as.
pub fn find(agenda: &Agenda, env: &Env, remote: &RemoteItem) -> Found {
    let id = remote.link.id.as_str();
    let occ = remote.link.occ.as_deref().unwrap_or("");
    // a delete of an address the item has left (CalDAV: the same UID now lives in another collection) is not about it
    let left = |l: &crate::connect::Link| {
        let (own, said) = (agenda.text(l.href), remote.link.href.as_deref());
        remote.deleted && said.is_some_and(|said| !own.is_empty() && !pct::eq_decoded(own, said))
    };
    let mine = |l: &crate::connect::Link| {
        l.slot == env.slot
            && l.epoch == env.epoch
            && agenda.text(l.id) == id
            && agenda.text(l.occ) == occ
            && !left(l)
    };
    let item = match env.slot {
        Slot::Task => agenda.tasks().enumerate().find_map(|(i, task)| {
            if i % PAUSE_EVERY == 0 {
                pause::point();
            }
            task.link.as_ref().filter(|l| mine(l))?;
            Some(owned_task(agenda, task))
        }),
        Slot::Cal => agenda.events().enumerate().find_map(|(i, event)| {
            if i % PAUSE_EVERY == 0 {
                pause::point();
            }
            event.link.as_ref().filter(|l| mine(l))?;
            Some(Owned::Event(EventRow::of(agenda, event)))
        }),
    };
    let tomb = match item {
        Some(_) => None,
        None => agenda
            .gone()
            .iter()
            .find(|g| {
                g.slot == env.slot
                    && g.epoch == env.epoch
                    && agenda.text(g.id) == id
                    && agenda.text(g.occ) == occ
            })
            .map(|g| (agenda.text(g.version).to_owned(), g.at)),
    };
    let item = match (item, &tomb) {
        (None, None) => keyed(agenda, env, remote)
            .or_else(|| pended(agenda, env, remote))
            .or_else(|| match env.first {
                true => match matching(agenda, env, remote) {
                    Some(Hit::Task(task)) => Some(owned_task(agenda, task)),
                    Some(Hit::Event(event)) => Some(Owned::Event(EventRow::of(agenda, event))),
                    None => None,
                },
                false => None,
            }),
        (item, _) => item,
    };
    Found { item, tomb }
}

/// The unlinked device item whose create key (`push::create_key`) the remote item carries: the device's create went
/// through and the answer was lost, so the read links the item instead of importing it.
fn keyed(agenda: &Agenda, env: &Env, remote: &RemoteItem) -> Option<Owned> {
    let key = remote.key.as_deref().filter(|_| !remote.deleted)?;
    let (kind, number) = push::parse_key(env.epoch, key)?;
    let free = |link: Option<crate::connect::Link>| {
        link.is_none_or(|l| l.slot != env.slot || l.epoch != env.epoch)
    };
    match (env.slot, kind) {
        (Slot::Task, 't') => {
            let task = agenda.task(TaskId::new(number)?)?;
            free(task.link).then(|| owned_task(agenda, task))
        }
        (Slot::Cal, 'e') => {
            let event = agenda.event(EventId::new(number)?)?;
            free(event.link).then(|| Owned::Event(EventRow::of(agenda, event)))
        }
        _ => None,
    }
}

/// How far before a create's pending row a remote task's `updated` may lie and still be the create's: the device's clock and
/// Google's differ a little.
const SKEW_SECS: i64 = 60;

/// The unlinked device task whose create went out without a key (Google Tasks) and has a pending row: the first remote task
/// of its list and title made after the row is that create. The oldest row of that title goes first.
fn pended(agenda: &Agenda, env: &Env, remote: &RemoteItem) -> Option<Owned> {
    if env.kind != Kind::Google || env.slot != Slot::Task || remote.deleted {
        return None;
    }
    let (project, modified) = (env.project?, remote.modified?);
    let title = normalise::key(&remote.fields.title);
    if title.is_empty() {
        return None;
    }
    agenda
        .pending_creates()
        .iter()
        .filter(|p| {
            p.slot == env.slot
                && p.epoch == env.epoch
                && modified.get().saturating_add(SKEW_SECS) >= p.at.get()
        })
        .filter_map(|p| agenda.task(p.task))
        .find(|task| {
            task.link
                .is_none_or(|l| l.slot != env.slot || l.epoch != env.epoch)
                && task.body.project.get() == project
                && normalise::key(agenda.text(task.body.title)) == title
        })
        .map(|task| owned_task(agenda, task))
}

fn owned_task(agenda: &Agenda, task: &Task) -> Owned {
    let row = TaskRow::of(agenda, task);
    let tags = row
        .body
        .labels
        .iter()
        .filter_map(|id| agenda.tag(TagId::new(*id)?))
        .map(|tag| agenda.text(tag.name).to_owned())
        .collect();
    Owned::Task(row, tags)
}

fn why(rejected: Rejected) -> Reason {
    match rejected {
        Rejected::Invalid(Invalid::TextLong { .. }) => Reason::TooLong,
        _ => Reason::Malformed,
    }
}

/// The row with its tag names as ids; the first name no tag has is `Err` where tags may be made (`make`), else left off
/// (also those in `skipped`, keys of tags that could not be made).
fn with_tags(agenda: &Agenda, made: &Made, make: bool, skipped: &[String]) -> Result<Row, String> {
    let mut row = made.row.clone();
    let (Some(names), Row::Task(task)) = (&made.tags, &mut row) else {
        return Ok(row);
    };
    let mut ids = Vec::new();
    for name in names {
        let key = normalise::key(name);
        match agenda.tag_by_key(&key) {
            Some(id) if !ids.contains(&id.get()) => ids.push(id.get()),
            Some(_) => {}
            None if make && !skipped.contains(&key) => return Err(name.clone()),
            None => {}
        }
    }
    task.body.labels = ids;
    Ok(row)
}

fn tag_record(agenda: &Agenda, name: &str, env: &Env) -> Write {
    let tag = TagRow {
        id: agenda.next_ids().tag,
        title: name.trim().to_owned(),
        changed: env.now.get(),
    };
    Write {
        op: Op::TagSet { tag },
        at: env.now,
        did: None,
        draft: None,
        names: Vec::new(),
        name: String::new(),
    }
}

/// Only `done` (and its time) differs: the line says *marked done* or *reopened*.
fn what_of(before: Option<&Prior>, after: &Row) -> What {
    let (Some(Prior::Task(old)), Row::Task(new)) = (before, after) else {
        return if before.is_none() {
            What::Created
        } else {
            What::Changed
        };
    };
    let mut same = old.clone();
    (same.done, same.done_at, same.changed, same.link) =
        (new.done, new.done_at, new.changed, new.link.clone());
    match (same == *new, new.done) {
        (true, true) if old.done != new.done => What::Done,
        (true, false) if old.done != new.done => What::Reopened,
        _ => What::Changed,
    }
}

fn item_of(row: &Row) -> (Item, &str, i64) {
    match row {
        Row::Task(t) => (Item::Task(t.id), &t.body.title, t.changed),
        Row::Event(e) => (Item::Event(e.id), &e.title, e.changed),
    }
}

/// The other side deleted the item and the device follows: the delete as `src: connector` (no tombstone) and
/// the line that makes the item again as a new one.
fn delete(found: &Found, remote: &RemoteItem, env: &Env) -> Act {
    let Some(owned) = &found.item else {
        return Act::Deferred;
    };
    let (op, item, title, prior, device) = match owned {
        Owned::Task(row, _) => (
            Op::TaskDelete { id: row.id },
            Item::Task(row.id),
            row.body.title.as_str(),
            Prior::Task(TaskRow {
                link: None,
                ..row.clone()
            }),
            format!("t{}", row.id),
        ),
        Owned::Event(row) => (
            Op::EventDelete { id: row.id },
            Item::Event(row.id),
            row.title.as_str(),
            Prior::Event(EventRow {
                link: None,
                ..row.clone()
            }),
            format!("e{}", row.id),
        ),
    };
    Act::Delete(Write {
        op,
        at: env.now,
        did: Some(Did::Deleted),
        draft: Some(Draft::connector(
            item,
            What::Deleted,
            title,
            env.now,
            Some(prior),
        )),
        names: vec![remote.link.id.clone(), device.clone()],
        name: device,
    })
}

/// The device's change won over the other side's delete: the other side must get the item again. Its link names an item
/// that is gone, so it goes (the item is a new one for the push); nothing else changes, not even the stamp.
fn make_again(found: &Found) -> Act {
    let Some(owned) = &found.item else {
        return Act::Deferred;
    };
    let (op, at, name) = match owned {
        Owned::Task(row, _) => (
            Op::TaskSet {
                task: TaskRow {
                    link: None,
                    ..row.clone()
                },
            },
            row.changed,
            format!("t{}", row.id),
        ),
        Owned::Event(row) => (
            Op::EventSet {
                event: EventRow {
                    link: None,
                    ..row.clone()
                },
            },
            row.changed,
            format!("e{}", row.id),
        ),
    };
    Act::Write(Write {
        op,
        at: UnixSecs::new(at),
        did: Some(Did::Remade),
        draft: None,
        names: vec![name.clone()],
        name,
    })
}

/// The `link.gone` record of a device delete the other side confirmed, or the renewed version of one it changed instead.
fn tomb_record(remote: &RemoteItem, env: &Env, renew: bool, did: Did) -> Act {
    let link = &remote.link;
    let o = link.occ.clone().unwrap_or_default();
    let (mut ids, mut occ, mut renewed) = (Vec::new(), Vec::new(), Vec::new());
    if renew {
        renewed.push(RenewRow {
            id: link.id.clone(),
            v: link.version.clone(),
            o,
        });
    } else if o.is_empty() {
        ids.push(link.id.clone());
    } else {
        occ.push(ConfirmRow {
            id: link.id.clone(),
            o,
        });
    }
    Act::Write(Write {
        op: Op::LinkGone {
            c: env.slot.number(),
            ids,
            occ,
            renew: renewed,
        },
        at: env.now,
        did: Some(did),
        draft: None,
        names: Vec::new(),
        name: link.id.clone(),
    })
}

/// The record that sets `row` (a new item gets the next free number) and the line that undoes it.
fn put(agenda: &Agenda, mut row: Row, found: &Found, remote: &RemoteItem) -> Act {
    let checked = match &mut row {
        Row::Task(task) => check_task_row(agenda, task),
        Row::Event(event) => check_event_row(event),
    };
    let name = found.name().unwrap_or_else(|| remote.link.id.clone());
    if let Err(rejected) = checked {
        return Act::Refuse {
            name,
            why: why(rejected),
        };
    }
    match &mut row {
        Row::Task(task) if task.id == 0 => task.id = agenda.next_ids().task,
        Row::Event(event) if event.id == 0 => event.id = agenda.next_ids().event,
        _ => {}
    }
    let device = match &row {
        Row::Task(task) => format!("t{}", task.id),
        Row::Event(event) => format!("e{}", event.id),
    };
    let names = vec![remote.link.id.clone(), device];
    let name = found.name().unwrap_or_else(|| remote.link.id.clone());
    let before = found.prior();
    let (item, title, changed) = item_of(&row);
    let at = UnixSecs::new(changed);
    let what = what_of(before.as_ref(), &row);
    let did = if before.is_none() {
        Did::Created
    } else {
        Did::Changed
    };
    let draft = Draft::connector(item, what, title, at, before);
    let op = match row {
        Row::Task(task) => Op::TaskSet { task },
        Row::Event(event) => Op::EventSet { event },
    };
    Act::Write(Write {
        op,
        at,
        did: Some(did),
        draft: Some(draft),
        names,
        name,
    })
}

fn link_set(found: &Found, env: &Env, link: &LinkRow, draft: Option<Draft>, did: Did) -> Act {
    let Some(subject) = found.subject() else {
        return Act::Deferred;
    };
    let op = Op::LinkSet {
        c: link.c,
        e: link.e,
        rows: vec![LinkSetRow {
            subject,
            id: link.id.clone(),
            v: link.v.clone(),
            ds: link.ds,
            h: link.h.clone(),
            o: link.o.clone(),
        }],
    };
    Act::Write(Write {
        op,
        at: env.now,
        did: Some(did),
        draft,
        names: [Some(link.id.clone()), found.name()]
            .into_iter()
            .flatten()
            .collect(),
        name: found.name().unwrap_or_default(),
    })
}

/// The device lost nothing and the other side's version lost: the line that brings it back.
fn lost_line(found: &Found, row: Row) -> Option<Draft> {
    let after = UnixSecs::new(found.changed()?);
    let (item, title, _) = item_of(&row);
    let title = title.to_owned();
    let before = match row {
        Row::Task(task) => Prior::Task(task),
        Row::Event(event) => Prior::Event(event),
    };
    Some(Draft::connector(
        item,
        What::Changed,
        &title,
        after,
        Some(before),
    ))
}

/// What the device does with `remote`: see the module description. `skipped` are the keys of tags that could not be made
/// for this item.
pub fn act(agenda: &Agenda, remote: &RemoteItem, env: &Env, skipped: &[String]) -> Act {
    let found = find(agenda, env, remote);
    let name = found.name().unwrap_or_else(|| remote.link.id.clone());
    match plan(&found.device(), remote, env) {
        Plan::Nothing if found.tomb.is_some() && remote.deleted => {
            tomb_record(remote, env, false, Did::Confirmed)
        }
        Plan::Nothing | Plan::Skip => Act::Nothing,
        Plan::Refuse(why) => Act::Refuse { name, why },
        Plan::Delete => delete(&found, remote, env),
        Plan::Conflict {
            winner: Winner::Remote,
            remote: Remote::Deleted,
            ..
        } => delete(&found, remote, env),
        Plan::Conflict {
            winner: Winner::Device,
            remote: Remote::Deleted,
            ..
        } => make_again(&found),
        Plan::Conflict {
            winner: Winner::Remote,
            remote: Remote::Changed(made),
            ..
        } if found.item.is_none() => written(agenda, env, &found, remote, &made, skipped),
        Plan::Conflict {
            winner: Winner::Device,
            remote: Remote::Changed(_),
            ..
        } if found.item.is_none() => tomb_record(remote, env, true, Did::Lost),
        Plan::Create(made) | Plan::Change(made) => {
            written(agenda, env, &found, remote, &made, skipped)
        }
        Plan::Link(link) => link_set(&found, env, &link, None, Did::Linked),
        Plan::Conflict {
            winner: Winner::Remote,
            remote: Remote::Changed(made),
            ..
        } if found.item.is_some() => written(agenda, env, &found, remote, &made, skipped),
        Plan::Conflict {
            winner: Winner::Device,
            remote: Remote::Changed(made),
            link: Some(link),
        } if found.item.is_some() => match with_tags(agenda, &made, false, skipped) {
            Ok(row) => link_set(&found, env, &link, lost_line(&found, row), Did::Lost),
            Err(_) => Act::Deferred,
        },
        Plan::Conflict { .. } => Act::Deferred,
    }
}

fn written(
    agenda: &Agenda,
    env: &Env,
    found: &Found,
    remote: &RemoteItem,
    made: &Made,
    skipped: &[String],
) -> Act {
    match with_tags(agenda, made, true, skipped) {
        Ok(row) => put(agenda, row, found, remote),
        Err(name) => Act::Tag(normalise::key(&name), tag_record(agenda, &name, env)),
    }
}

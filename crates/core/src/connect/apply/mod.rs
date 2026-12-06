// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a remote item does to the device:
//! [`plan`] turns the device's side of one item ([`Device`]) and the
//! other side's ([`RemoteItem`]) into a [`Plan`] by one table of cases and the conflict rule. Pure: nothing is
//! applied, journaled or linked here; the App turns a plan into one record. The fields lay over the device's row
//! by the keep rule (`make`, [`fold`]): what the other side cannot hold stays on the device.
//! `Debug` of a plan prints its kind, never the item.

use std::fmt;

use crate::agenda::change::stamp_after;
use crate::agenda::journal::{EventRow, LinkRow, TaskRow};
use crate::connect::conv::{RemoteItem, RemoteRef};
use crate::connect::{Epoch, Kind, Reason, Slot};
use crate::params::P_CONN_DONE_PAST;
use crate::time::UnixSecs;

mod first;
pub mod fold;
mod gone;
mod make;
mod record;

pub use gone::{confirmed, disconnect, duplicates, missing};
pub use record::{act, find, Act, Did, Found, Write};

#[cfg(test)]
mod tests;

/// Tasks done on the other side longer ago than `P_CONN_DONE_PAST` are not brought in.
const DONE_PAST_SECS: i64 = (P_CONN_DONE_PAST.get() / 1000) as i64;

/// What a plan needs to know of the connection and the device.
#[derive(Debug, Clone, Copy)]
pub struct Env<'a> {
    /// The row: [`Slot::Cal`] is events, [`Slot::Task`] tasks.
    pub slot: Slot,
    pub kind: Kind,
    pub epoch: Epoch,
    /// The device's zone: a floating time takes it, a remote reminder moment is written in it.
    pub zone: &'a str,
    pub now: UnixSecs,
    /// The project of the list the remote task is in; `None`: a new task goes to Inbox, a linked one stays where it is.
    pub project: Option<u32>,
    /// The first read of the connection: a remote item with no link on the device is matched with
    /// an unlinked device item of the same title and start (events) or list (tasks) ([`find`]); the device's version wins
    /// if they differ.
    pub first: bool,
}

/// The device's item, as the agenda holds it now.
#[derive(Debug, Clone, Copy)]
pub enum Held<'a> {
    /// The row and the names of its tags (the keep rule compares names).
    Task {
        row: &'a TaskRow,
        tags: &'a [String],
    },
    Event(&'a EventRow),
}

impl Held<'_> {
    fn slot(&self) -> Slot {
        match self {
            Held::Task { .. } => Slot::Task,
            Held::Event(_) => Slot::Cal,
        }
    }

    fn changed(&self) -> i64 {
        match self {
            Held::Task { row, .. } => row.changed,
            Held::Event(row) => row.changed,
        }
    }

    fn link(&self) -> Option<&LinkRow> {
        match self {
            Held::Task { row, .. } => row.link.as_ref(),
            Held::Event(row) => row.link.as_ref(),
        }
    }

    fn merge(&self, remote: &RemoteItem, env: &Env) -> Result<Merged, Reason> {
        match self {
            Held::Task { row, tags } => make::task(Some((row, tags)), remote, env),
            Held::Event(row) => make::event(Some(row), remote, env),
        }
    }
}

/// A delete the device made that the other side has not confirmed: the `gone` row.
#[derive(Debug, Clone, Copy)]
pub struct Tomb<'a> {
    /// The remote version at the time of the delete.
    pub version: &'a str,
    pub at: UnixSecs,
}

/// The device's side of one remote item.
#[derive(Debug, Clone, Copy)]
pub struct Device<'a> {
    /// The item the App found by link, by the create key the remote item carries or by the first read's match;
    /// one without a link of this connection is judged as made before its link was set.
    pub item: Option<Held<'a>>,
    pub gone: Option<Tomb<'a>>,
}

impl<'a> Device<'a> {
    /// No item and no tombstone: a new one.
    pub const fn none() -> Device<'a> {
        Device {
            item: None,
            gone: None,
        }
    }

    pub const fn held(item: Held<'a>) -> Device<'a> {
        Device {
            item: Some(item),
            gone: None,
        }
    }

    pub const fn deleted(gone: Tomb<'a>) -> Device<'a> {
        Device {
            item: None,
            gone: Some(gone),
        }
    }
}

/// A row for the agenda: `id` 0 on a new one (the App gives it the next free number).
#[derive(Clone, PartialEq, Eq)]
pub enum Row {
    Task(TaskRow),
    Event(EventRow),
}

/// The row an item becomes, with its link and `changed` stamp set, and the tag names the App resolves to ids (by the
/// normalised name, made if missing) when `tags` is `Some`; `None` leaves the row's `labels` as they are.
#[derive(Clone, PartialEq, Eq)]
pub struct Made {
    pub row: Row,
    pub tags: Option<Vec<String>>,
}

/// Which side's version stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Winner {
    Remote,
    Device,
}

/// What the other side said in a conflict.
#[derive(Clone, PartialEq, Eq)]
pub enum Remote {
    /// Its version as a device row (what a [`Plan::Change`] or [`Plan::Create`] would make of it).
    Changed(Box<Made>),
    Deleted,
}

/// What to do with one remote item.
#[derive(Clone, PartialEq, Eq)]
pub enum Plan {
    /// No item here: make this one (`src: connector`), with its link.
    Create(Made),
    /// The device's item did not change since the sync: it becomes this (same `id`, the link inside).
    Change(Made),
    /// The other side deleted the item and the device did not change it since the sync.
    Delete,
    /// The item is the remote one and nothing in it changes; only the link is set (a found item, a new version of an item
    /// whose fields the keep rule leaves alone, both sides changed to the same).
    Link(LinkRow),
    /// The device's change is newer than the link (or its delete is unconfirmed) and the other side did not change: the
    /// push sends it.
    Skip,
    /// Both sides changed, or one deleted and the other changed: the later wins as a whole. `Winner::Remote`:
    /// apply `remote` with the device's before-row in the undo line. `Winner::Device`: the item keeps waiting, the undo
    /// line is `lost` and holds `remote`; `link` is the link to hold meanwhile (the new version, `ds` unchanged) where the
    /// item goes on existing.
    Conflict {
        winner: Winner,
        remote: Remote,
        link: Option<LinkRow>,
    },
    /// Nothing to do: the same version again, a delete of what is not here, a done task older than `P_CONN_DONE_PAST`.
    Nothing,
    /// The device refuses it: *not synced* with this reason, the read goes on.
    Refuse(Reason),
}

/// The result of laying a remote item over the device's row.
pub(crate) struct Merged {
    pub made: Made,
    /// Nothing in the row differs from the device's.
    pub same: bool,
}

impl fmt::Debug for Row {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Row::Task(_) => "Row::Task",
            Row::Event(_) => "Row::Event",
        })
    }
}

impl fmt::Debug for Made {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Made({:?})", self.row)
    }
}

impl fmt::Debug for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Remote::Changed(made) => write!(f, "Remote::Changed({made:?})"),
            Remote::Deleted => f.write_str("Remote::Deleted"),
        }
    }
}

impl fmt::Debug for Plan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Plan::Create(m) => write!(f, "Create({m:?})"),
            Plan::Change(m) => write!(f, "Change({m:?})"),
            Plan::Delete => f.write_str("Delete"),
            Plan::Link(_) => f.write_str("Link"),
            Plan::Skip => f.write_str("Skip"),
            Plan::Conflict { winner, remote, .. } => {
                write!(f, "Conflict({winner:?}, {remote:?})")
            }
            Plan::Nothing => f.write_str("Nothing"),
            Plan::Refuse(r) => write!(f, "Refuse({})", r.name()),
        }
    }
}

impl Plan {
    /// The row a plan makes or changes, if it does.
    pub fn made(&self) -> Option<&Made> {
        match self {
            Plan::Create(m) | Plan::Change(m) => Some(m),
            Plan::Conflict {
                winner: Winner::Remote,
                remote: Remote::Changed(m),
                ..
            } => Some(m.as_ref()),
            _ => None,
        }
    }
}

/// What the device does with one remote item. A device item of another connection's link is left alone.
pub fn plan(device: &Device, remote: &RemoteItem, env: &Env) -> Plan {
    decide(device, remote, env).unwrap_or_else(Plan::Refuse)
}

fn decide(device: &Device, remote: &RemoteItem, env: &Env) -> Result<Plan, Reason> {
    match (&device.item, &device.gone) {
        (Some(held), _) if held.slot() != env.slot => Err(Reason::Malformed),
        (Some(held), _) => on_item(held, remote, env),
        (None, Some(tomb)) => after_delete(tomb, remote, env),
        (None, None) => new_item(remote, env),
    }
}

fn merge_new(remote: &RemoteItem, env: &Env) -> Result<Merged, Reason> {
    match env.slot {
        Slot::Task => make::task(None, remote, env),
        Slot::Cal => make::event(None, remote, env),
    }
}

fn link_row(env: &Env, remote: &RemoteRef, ds: i64) -> LinkRow {
    LinkRow {
        c: env.slot.number(),
        e: env.epoch,
        id: remote.id.clone(),
        v: remote.version.clone(),
        ds,
        h: remote.href.clone().unwrap_or_default(),
        o: remote.occ.clone().unwrap_or_default(),
    }
}

/// The merged row with the new `changed` stamp (strictly above the old one) and a link in sync with it.
fn stamped(mut merged: Merged, old: i64, remote: &RemoteItem, env: &Env) -> Made {
    let changed = stamp_after(UnixSecs::new(old), Some(env.now)).get();
    let link = Some(link_row(env, &remote.link, changed));
    match &mut merged.made.row {
        Row::Task(row) => {
            row.changed = changed;
            row.link = link;
        }
        Row::Event(row) => {
            row.changed = changed;
            row.link = link;
        }
    }
    merged.made
}

/// The other side's change is later than the device's: strictly, and only if it says when (with no time, the
/// device's change stands).
fn remote_later(remote: &RemoteItem, device_changed: i64) -> bool {
    remote.modified.is_some_and(|m| m.get() > device_changed)
}

fn new_item(remote: &RemoteItem, env: &Env) -> Result<Plan, Reason> {
    if remote.deleted {
        return Ok(Plan::Nothing);
    }
    let fields = &remote.fields;
    let done_at = fields.done_at.or(remote.modified);
    if fields.done && done_at.is_some_and(|t| env.now.get() - t.get() > DONE_PAST_SECS) {
        return Ok(Plan::Nothing);
    }
    let merged = merge_new(remote, env)?;
    Ok(Plan::Create(stamped(merged, 0, remote, env)))
}

/// The device deleted the item (its `gone` row stands) and the other side has not confirmed.
fn after_delete(tomb: &Tomb, remote: &RemoteItem, env: &Env) -> Result<Plan, Reason> {
    if remote.deleted {
        return Ok(Plan::Nothing);
    }
    if remote.link.version == tomb.version {
        return Ok(Plan::Skip);
    }
    let made = stamped(merge_new(remote, env)?, 0, remote, env);
    let winner = if remote_later(remote, tomb.at.get()) {
        Winner::Remote
    } else {
        Winner::Device
    };
    Ok(Plan::Conflict {
        winner,
        remote: Remote::Changed(Box::new(made)),
        link: None,
    })
}

fn on_item(held: &Held, remote: &RemoteItem, env: &Env) -> Result<Plan, Reason> {
    match held.link() {
        // another connection's link says nothing about this one: a read that matches by title meets it as unlinked
        Some(l) if (l.c != env.slot.number() || l.e != env.epoch) && env.first => {
            unlinked(held, remote, env)
        }
        Some(l) if l.c != env.slot.number() || l.e != env.epoch => Ok(Plan::Nothing),
        Some(l) => linked(held, l, remote, env),
        None => unlinked(held, remote, env),
    }
}

/// An item found by key or by match: its link was never set, so it counts as changed and its sync stamp as before it.
/// In the first read the device's version wins whatever the times say: it is the user's, and the other side's
/// is kept as the `lost` line; the link waits as an update.
fn unlinked(held: &Held, remote: &RemoteItem, env: &Env) -> Result<Plan, Reason> {
    let changed = held.changed();
    if remote.deleted {
        return Ok(Plan::Nothing);
    }
    let merged = held.merge(remote, env)?;
    if merged.same {
        return Ok(Plan::Link(link_row(env, &remote.link, changed)));
    }
    let waiting = link_row(env, &remote.link, changed.saturating_sub(1));
    let winner = if env.first {
        Winner::Device
    } else {
        winner_of(remote, changed)
    };
    Ok(conflict(winner, held, merged, Some(waiting), remote, env))
}

fn linked(held: &Held, l: &LinkRow, remote: &RemoteItem, env: &Env) -> Result<Plan, Reason> {
    let changed = held.changed();
    let waiting = changed > l.ds;
    if remote.deleted {
        if !waiting {
            return Ok(Plan::Delete);
        }
        let winner = winner_of(remote, changed);
        return Ok(Plan::Conflict {
            winner,
            remote: Remote::Deleted,
            link: None,
        });
    }
    if remote.link.version == l.v {
        return Ok(if waiting { Plan::Skip } else { Plan::Nothing });
    }
    let merged = held.merge(remote, env)?;
    if merged.same {
        return Ok(Plan::Link(link_row(env, &remote.link, changed.max(l.ds))));
    }
    if !waiting {
        return Ok(Plan::Change(stamped(merged, changed, remote, env)));
    }
    let keep = link_row(env, &remote.link, l.ds);
    let winner = winner_of(remote, changed);
    Ok(conflict(winner, held, merged, Some(keep), remote, env))
}

fn winner_of(remote: &RemoteItem, device_changed: i64) -> Winner {
    if remote_later(remote, device_changed) {
        Winner::Remote
    } else {
        Winner::Device
    }
}

/// Both sides changed the item's fields: `winner` (the later change; the device's in the first read) wins as a whole.
fn conflict(
    winner: Winner,
    held: &Held,
    merged: Merged,
    waiting: Option<LinkRow>,
    remote: &RemoteItem,
    env: &Env,
) -> Plan {
    let changed = held.changed();
    Plan::Conflict {
        winner,
        remote: Remote::Changed(Box::new(stamped(merged, changed, remote, env))),
        link: (winner == Winner::Device).then_some(waiting).flatten(),
    }
}

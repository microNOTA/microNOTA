// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A synced item's link and the two small tables beside it:
//! [`Link`] sits on a task, event or project row of the agenda, [`Gone`] is a delete the other
//! side has not confirmed, [`Pending`] a Google Tasks create about to be sent.
//!
//! Text is kept as [`TextRef`]s into the agenda's arena (a link costs 48 B in its row plus its text); the wire rows
//! (`LinkRow`, `GoneRow`, `PendRow` in `agenda::journal`) own theirs. [`LINK_MAX`] is `K_CONN_LINK_MAX`: one link's
//! text (id, version, href, occurrence together); a longer one makes the item *not synced*.

use super::{Epoch, Slot};
use crate::agenda::arena::TextRef;
use crate::agenda::model::{EventId, ProjectId, TaskId};
use crate::params::K_CONN_LINK_MAX;
use crate::time::UnixSecs;

/// One link's text, in bytes (`K_CONN_LINK_MAX`).
pub const LINK_MAX: usize = K_CONN_LINK_MAX;

/// The other side's identity of an item. A task or project is linked through the Tasks row, an event through the
/// Calendar row; `epoch` is that of the connection that made it, so a link of an earlier Connect reads as foreign.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Link {
    pub slot: Slot,
    pub epoch: Epoch,
    /// The remote id (a project's is its list's).
    pub id: TextRef,
    /// The remote version: ETag, `changeKey` or `updated`.
    pub version: TextRef,
    /// The device's `changed` stamp at the last sync: an item with a later one waits.
    pub ds: UnixSecs,
    /// The object's address, for CalDAV; empty elsewhere.
    pub href: TextRef,
    /// An occurrence's id; empty for an item that is not one.
    pub occ: TextRef,
}

/// What a link, a tombstone or a `link.set` row is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    Task(TaskId),
    Event(EventId),
    Project(ProjectId),
}

/// The kind of item a [`Gone`] row was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Task,
    Event,
    Project,
}

impl What {
    pub const fn word(self) -> &'static str {
        match self {
            What::Task => "task",
            What::Event => "event",
            What::Project => "project",
        }
    }

    /// The row an item of this kind is linked through.
    pub const fn slot(self) -> Slot {
        match self {
            What::Event => Slot::Cal,
            What::Task | What::Project => Slot::Task,
        }
    }
}

/// A linked item deleted on the device whose delete the other side has not confirmed: everything the
/// delete request needs, since the item itself is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gone {
    pub slot: Slot,
    pub epoch: Epoch,
    pub what: What,
    pub id: TextRef,
    pub version: TextRef,
    pub href: TextRef,
    pub occ: TextRef,
    /// The list the item was in (the Tasks row), so dropping one list takes its tombstones; empty otherwise.
    pub list: TextRef,
    /// When the device deleted it.
    pub at: UnixSecs,
}

/// A task whose create is about to go to a provider that takes no key of ours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pending {
    pub slot: Slot,
    pub epoch: Epoch,
    pub task: TaskId,
    pub at: UnixSecs,
}

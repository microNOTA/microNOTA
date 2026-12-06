// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `store` thread's part of the connectors: [`ConnStore`] commands and
//! [`ConnEvent`] answers for `NOTA/CONN/` (a connection's state and the listing of an unfinished read), the
//! card side being `nota_storage::conn`. `Debug` names the slot and the operation, never an address or an id.

use std::fmt;

use super::{ConnSettings, ConnState, Slot};

/// One line of an unfinished listing: the href (or id) the other side listed and its version tag (`<href> <etag>`).
#[derive(Clone, PartialEq, Eq)]
pub struct Seen {
    pub href: String,
    pub etag: String,
}

/// Why a connection's read starts as a first sync (links match, so nothing is doubled).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fresh {
    /// The card has no state file for the slot.
    Missing,
    /// The file did not read (damaged, another version, out of a limit); the reason is in the log.
    Unreadable,
    /// The file is another connection's: another epoch or provider (a card from another device).
    Foreign,
}

/// What the app asks the `store` thread about `NOTA/CONN/`.
#[derive(Clone, PartialEq, Eq)]
pub enum ConnStore {
    /// The slot's state for these settings. Answered with `ConnEvent::Loaded` (or `Failed`).
    Load { slot: Slot, settings: ConnSettings },
    /// Replaces the slot's state (temp, sync, rename). Answered with `Saved` (or `Failed`).
    Save { slot: Slot, state: Box<ConnState> },
    /// Appends the lines a batch of a listing named to the unfinished listing. Answered with `Kept`.
    Seen { slot: Slot, lines: Vec<Seen> },
    /// The unfinished listing. Answered with `SeenRead`.
    ReadSeen(Slot),
    /// The listing ended: forget it. Answered with `Cleared`.
    ClearSeen(Slot),
    /// Disconnect: the state and the listing go. Answered with `Cleared`.
    Remove(Slot),
}

/// The operation a [`ConnEvent::Failed`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnOp {
    Load,
    Save,
    Seen,
    ReadSeen,
    Clear,
}

/// What the `store` thread answers.
#[derive(Clone, PartialEq, Eq)]
pub enum ConnEvent {
    /// The state, or why the read starts as a first sync.
    Loaded {
        slot: Slot,
        state: Result<Box<ConnState>, Fresh>,
    },
    Saved(Slot),
    /// The lines are on the card; `full` is true when they would pass `K_CONN_SEEN_MAX` and **none** of the batch was
    /// written: the listing is too long to track, so the end of the read must not conclude any delete from it.
    Kept {
        slot: Slot,
        full: bool,
    },
    SeenRead {
        slot: Slot,
        lines: Vec<Seen>,
    },
    Cleared(Slot),
    /// The card refused (missing, dead, full): nothing is assumed to have happened.
    Failed {
        slot: Slot,
        op: ConnOp,
    },
}

impl fmt::Debug for Seen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Seen")
    }
}

impl fmt::Debug for ConnStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConnStore::Load { slot, .. } => write!(f, "ConnLoad({})", slot.number()),
            ConnStore::Save { slot, .. } => write!(f, "ConnSave({})", slot.number()),
            ConnStore::Seen { slot, lines } => {
                write!(f, "ConnSeen({}, {} lines)", slot.number(), lines.len())
            }
            ConnStore::ReadSeen(slot) => write!(f, "ConnReadSeen({})", slot.number()),
            ConnStore::ClearSeen(slot) => write!(f, "ConnClearSeen({})", slot.number()),
            ConnStore::Remove(slot) => write!(f, "ConnRemove({})", slot.number()),
        }
    }
}

impl fmt::Debug for ConnEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConnEvent::Loaded { slot, state } => match state {
                Ok(_) => write!(f, "ConnLoaded({}, state)", slot.number()),
                Err(why) => write!(f, "ConnLoaded({}, {why:?})", slot.number()),
            },
            ConnEvent::Saved(slot) => write!(f, "ConnSaved({})", slot.number()),
            ConnEvent::Kept { slot, full } => write!(f, "ConnKept({}, full {full})", slot.number()),
            ConnEvent::SeenRead { slot, lines } => {
                write!(f, "ConnSeenRead({}, {} lines)", slot.number(), lines.len())
            }
            ConnEvent::Cleared(slot) => write!(f, "ConnCleared({})", slot.number()),
            ConnEvent::Failed { slot, op } => write!(f, "ConnFailed({}, {op:?})", slot.number()),
        }
    }
}

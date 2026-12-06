// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A connection's state on the card: `NOTA/CONN/C1.JSN`, `C2.JSN`.
//!
//! [`ConnState`] holds what a read needs to carry on and what the page shows: the chosen calendar and lists, the read
//! cursor, the window, the last read and its class, the problem that stops the connection, the count of events that did
//! not fit and the items the other side refused. No credential: Graph's and Google's cursors need the bearer token.
//! The store keeps the file (temp + sync + rename); `encode` and `decode` are the bytes. `decode` ignores fields it does
//! not know, fails on a version it does not read or a value out of its limits (the caller reads the connection as a
//! first sync: nothing doubles, links match), and the state of another kind or epoch than the settings' is foreign
//! ([`ConnState::belongs_to`]). [`first_read`] says whether the next turn is the first sync. `Debug` prints counts, never
//! names or tokens.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::problem::{Outcome, Problem, Reason};
use super::settings::ConnSettings;
use super::slot::{Epoch, Kind};
use crate::date::CivilDate;
use crate::params::P_CONN_LISTS;
use crate::time::UnixSecs;

/// The file's version.
pub const STATE_VERSION: u32 = 1;
/// A file larger than this is not read.
pub const STATE_MAX: usize = 128 * 1024;
/// An id of a calendar, list or remote object.
pub const ID_MAX: usize = 256;
/// A calendar's or list's name.
pub const NAME_MAX: usize = 128;
/// A cursor text (a sync token, a delta or page link).
pub const CURSOR_MAX: usize = 2_048;
/// Ids kept in `margin`.
pub const MARGIN_MAX: usize = 128;
/// Refused items kept for the page; the count beyond is in [`ConnState::refused_more`].
pub const REFUSED_MAX: usize = 50;
/// Items kept in [`ConnState::again`]; the oldest goes when it is full.
pub const AGAIN_MAX: usize = 64;
const ITEM_MAX: usize = 16;

/// What the user's first-sync answer was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum First {
    /// *Send my items*.
    Send,
    /// *Only new items*.
    New,
}

/// The calendar the user chose.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chosen {
    pub id: String,
    pub name: String,
}

/// A task list that syncs.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListChoice {
    pub id: String,
    pub name: String,
    /// The device project it is matched to.
    pub project: u32,
    /// Where Inbox goes.
    #[serde(default, skip_serializing_if = "is_false")]
    pub default: bool,
    /// The list's own read position (Graph's per-list delta, Google's `updatedMin`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<ReadCursor>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Where a read stands. The kinds use it as they need (CalDAV: `token` is the `sync-token`; Graph: `token` the
/// `deltaLink`, `page` the `nextLink` while a read runs; Google: `since` the `updatedMin` time, `page` a `pageToken`);
/// a field is added when a kind needs one.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadCursor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
}

/// The days the last read covered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    #[serde(with = "civil")]
    pub from: CivilDate,
    #[serde(with = "civil")]
    pub to: CivilDate,
}

mod civil {
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::date::CivilDate;

    pub fn serialize<S: Serializer>(date: &CivilDate, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(date)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<CivilDate, D::Error> {
        let text = String::deserialize(d)?;
        CivilDate::parse(&text).ok_or_else(|| serde::de::Error::custom("not a date"))
    }
}

/// The last read and how the last try ended. A read that failed does not count as a read: `read` moves
/// only on success.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Last {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Outcome>,
}

/// The problem that stops the connection until the user fixes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProblemNote {
    pub class: Problem,
    /// The HTTP status, when there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http: Option<u16>,
    pub at: i64,
}

/// An item the other side or the device refused: *not synced* on the page. `item` is the device's own
/// name for it (`t12`, `e7`, `p3`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refused {
    pub item: String,
    pub why: Reason,
}

/// `Cn.JSN`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnState {
    pub kind: Kind,
    pub epoch: Epoch,
    /// The Connect time (UTC): *Only new items* sends what is made after it.
    pub from: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<First>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cal: Option<Chosen>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lists: Vec<ListChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<ReadCursor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Window>,
    /// Graph's items beyond the window, fetched by id when they enter it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub margin: Vec<String>,
    #[serde(default)]
    pub last: Last,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<ProblemNote>,
    /// Events the last read could not take because the device is full.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub full: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<Refused>,
    /// Refusals beyond `REFUSED_MAX`, counted only.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub refused_more: u32,
    /// Items (`t12`, `e7`) the device's version won over the other side's delete: the other side must get them again, which
    /// *Only new items* would not send for an item made before the connection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub again: Vec<String>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl fmt::Debug for ConnState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ConnState({}, lists {}, refused {}, problem {})",
            self.kind.word(),
            self.lists.len(),
            self.refused.len(),
            self.problem.map_or("none", |p| p.class.name()),
        )
    }
}

/// Whether the connection's next turn is its first sync: no state on the card, a state of another connection (another epoch
/// or kind: a card from another device, or a new Connect) or one that never ended a read. The first read runs before any push
/// and links what the other side holds.
pub fn first_read(state: Option<&ConnState>, settings: &ConnSettings) -> bool {
    state.is_none_or(|s| !s.belongs_to(settings) || s.is_first_read())
}

/// The file does not read as a state (damaged, another version, out of a limit, too large).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable;

impl ConnState {
    /// The state of a connection made at `from`: nothing chosen, nothing read.
    pub fn new(kind: Kind, epoch: Epoch, from: UnixSecs) -> ConnState {
        ConnState {
            kind,
            epoch,
            from: from.get(),
            first: None,
            cal: None,
            lists: Vec::new(),
            cursor: None,
            window: None,
            margin: Vec::new(),
            last: Last::default(),
            problem: None,
            full: 0,
            refused: Vec::new(),
            refused_more: 0,
            again: Vec::new(),
        }
    }

    /// The file's bytes; `Err` when `decode` would refuse them.
    pub fn encode(&self) -> Result<Vec<u8>, Unreadable> {
        #[derive(Serialize)]
        struct Disk<'a> {
            v: u32,
            #[serde(flatten)]
            state: &'a ConnState,
        }
        self.check()?;
        let disk = Disk {
            v: STATE_VERSION,
            state: self,
        };
        let bytes = serde_json::to_vec(&disk).map_err(|_| Unreadable)?;
        (bytes.len() <= STATE_MAX)
            .then_some(bytes)
            .ok_or(Unreadable)
    }

    /// Reads the file; unknown fields are ignored (a later version that only adds keeps its `v`).
    pub fn decode(bytes: &[u8]) -> Result<ConnState, Unreadable> {
        #[derive(Deserialize)]
        struct Version {
            v: u32,
        }
        if bytes.len() > STATE_MAX {
            return Err(Unreadable);
        }
        let version: Version = serde_json::from_slice(bytes).map_err(|_| Unreadable)?;
        if version.v != STATE_VERSION {
            return Err(Unreadable);
        }
        let state: ConnState = serde_json::from_slice(bytes).map_err(|_| Unreadable)?;
        state.check()?;
        Ok(state)
    }

    fn check(&self) -> Result<(), Unreadable> {
        let cursor_ok = |c: &Option<ReadCursor>| {
            c.as_ref().is_none_or(|c| {
                [&c.token, &c.page]
                    .into_iter()
                    .flatten()
                    .all(|t| t.len() <= CURSOR_MAX)
            })
        };
        let ok = self.lists.len() <= P_CONN_LISTS
            && self.margin.len() <= MARGIN_MAX
            && self.refused.len() <= REFUSED_MAX
            && self.again.len() <= AGAIN_MAX
            && self.again.iter().all(|a| a.len() <= ITEM_MAX)
            && self.margin.iter().all(|id| id.len() <= ID_MAX)
            && self.refused.iter().all(|r| r.item.len() <= ITEM_MAX)
            && self
                .cal
                .iter()
                .all(|c| c.id.len() <= ID_MAX && c.name.len() <= NAME_MAX)
            && self
                .lists
                .iter()
                .all(|l| l.id.len() <= ID_MAX && l.name.len() <= NAME_MAX && cursor_ok(&l.cursor))
            && cursor_ok(&self.cursor);
        ok.then_some(()).ok_or(Unreadable)
    }

    /// Whether this state is the settings' connection: another epoch or kind is a card from another connection or
    /// device and reads as a first sync.
    pub fn belongs_to(&self, settings: &ConnSettings) -> bool {
        self.kind == settings.kind && self.epoch == settings.epoch
    }

    /// The connection makes no requests until the user fixes it.
    pub fn is_stopped(&self) -> bool {
        self.problem.is_some()
    }

    /// No read of this connection has ended without a failure: its first read comes before any push.
    pub fn is_first_read(&self) -> bool {
        self.last.read.is_none()
    }

    /// `name` (`t12`, `e7`) goes out again as a new item whatever *Only new items* says; the oldest goes when the list
    /// is full, a name already there stays once.
    pub fn send_again(&mut self, name: &str) {
        if name.is_empty() || name.len() > ITEM_MAX || self.again.iter().any(|a| a == name) {
            return;
        }
        if self.again.len() >= AGAIN_MAX {
            self.again.remove(0);
        }
        self.again.push(name.to_owned());
    }

    /// Whether `send_again` named this item.
    pub fn is_again(&self, name: &str) -> bool {
        self.again.iter().any(|a| a == name)
    }

    pub fn last_read(&self) -> Option<UnixSecs> {
        self.last.read.map(UnixSecs::new)
    }

    /// A read finished at `at` (also when nothing was new).
    pub fn read_done(&mut self, at: UnixSecs) {
        self.last = Last {
            read: Some(at.get()),
            result: Some(Outcome::Ok),
        };
    }

    /// A read begins (not one that resumes after the budget): its window is kept and the count of items the device had no
    /// room for starts over; the batches that follow add to it (`Applied::settle`).
    pub fn begin_read(&mut self, window: Window) {
        self.window = Some(window);
        self.full = 0;
    }

    /// Items of a batch the device had no room for: *device full* with the count.
    pub fn add_full(&mut self, n: u32) {
        self.full = self.full.saturating_add(n);
    }

    /// A try failed: a `TryAgain` only notes the class; a problem also stops the connection. `read` does not move.
    pub fn failed(&mut self, outcome: Outcome, http: Option<u16>, at: UnixSecs) {
        self.last.result = Some(outcome);
        if let Outcome::Problem(class) = outcome {
            self.problem = Some(ProblemNote {
                class,
                http,
                at: at.get(),
            });
        }
    }

    /// The user fixed the cause (signed in again, a new password, another calendar): requests may resume.
    pub fn problem_fixed(&mut self) {
        self.problem = None;
    }

    /// Notes an item *not synced*; `false` when the page's list is full (the count goes to `refused_more`). One item
    /// has one reason: a second refusal replaces the first.
    pub fn refuse(&mut self, item: &str, why: Reason) -> bool {
        if let Some(known) = self.refused.iter_mut().find(|r| r.item == item) {
            known.why = why;
            return true;
        }
        if self.refused.len() >= REFUSED_MAX || item.len() > ITEM_MAX {
            self.refused_more = self.refused_more.saturating_add(1);
            return false;
        }
        self.refused.push(Refused {
            item: item.to_owned(),
            why,
        });
        true
    }

    /// The item synced after all (or went away).
    pub fn unrefuse(&mut self, item: &str) {
        self.refused.retain(|r| r.item != item);
    }

    /// Items not synced, those on the page and those beyond it.
    pub fn not_synced(&self) -> u32 {
        (self.refused.len() as u32).saturating_add(self.refused_more)
    }
}

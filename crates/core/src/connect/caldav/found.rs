// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What discovery finds and why it finds nothing: [`Want`], [`Collection`], [`Found`], [`Moved`] and [`Cause`].
//!
//! A [`Collection`] is a calendar or task list the page may offer: it holds the kind asked for and the user may write to it.
//! `Debug` prints sizes only; a name, an address or a token never reaches a log through it.

use std::fmt;

use crate::connect::conv::{Class, Host};
use crate::connect::{Problem, Slot};

/// What the connection syncs: events for the calendar row, tasks for the task row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    Events,
    Tasks,
}

impl Want {
    pub const fn of(slot: Slot) -> Want {
        match slot {
            Slot::Cal => Want::Events,
            Slot::Task => Want::Tasks,
        }
    }
}

/// One calendar collection the user may choose.
#[derive(Clone, PartialEq, Eq)]
pub struct Collection {
    /// Its address on the server as sent, a path ending in `/` (the id the state keeps and every link's `href` starts
    /// with); compare two with `text::pct::eq_decoded`.
    pub id: String,
    /// The display name, or the last part of the address when the server sent none.
    pub name: String,
    pub events: bool,
    pub tasks: bool,
    /// The `sync-token` of the listing, when the server has one.
    pub token: Option<String>,
}

impl Collection {
    pub(super) fn holds(&self, want: Want) -> bool {
        match want {
            Want::Events => self.events,
            Want::Tasks => self.tasks,
        }
    }
}

impl fmt::Debug for Collection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Collection(id {} B, name {} B, events {}, tasks {}, token {})",
            self.id.len(),
            self.name.len(),
            self.events,
            self.tasks,
            self.token.is_some()
        )
    }
}

/// Another host than the one the user typed (a redirect, or an iCloud-style home on a partition host): shown on the page,
/// and the connection's server only when the user confirms it (`Discovery::new` with `confirmed`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub host: Host,
    /// Where discovery goes on there, a path with its query.
    pub path: String,
}

impl Moved {
    /// The address to start the confirmed discovery at.
    pub fn url(&self) -> String {
        self.host.url(&self.path)
    }
}

/// How discovery ended when it found something to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// At least one collection of the kind asked for, on `host` (the address's host unless the user confirmed another:
    /// the page then keeps `https://host` as the connection's address).
    Collections {
        host: Host,
        list: Vec<Collection>,
    },
    Moved(Moved),
}

/// The four reasons the page names when it stores nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cause {
    /// No answer, no such name, a timeout, or an answer that is not CalDAV.
    Unreachable,
    /// The server's certificate does not verify.
    Certificate,
    /// The user name or app password was refused (or the account may not look).
    Login,
    /// The account has no collection of the kind asked for that the user may write to.
    NoCollection,
}

impl Cause {
    pub const ALL: [Cause; 4] = [
        Cause::Unreachable,
        Cause::Certificate,
        Cause::Login,
        Cause::NoCollection,
    ];

    /// The cause of a request that ended in `class` (a `TryAgain` that used up its tries is unreachable).
    pub const fn of(class: Class) -> Cause {
        match class {
            Class::Problem(Problem::Certificate) => Cause::Certificate,
            Class::Problem(Problem::Password | Problem::Permission | Problem::Revoked) => {
                Cause::Login
            }
            Class::Ok | Class::TryAgain { .. } | Class::ItemRefused(_) | Class::Problem(_) => {
                Cause::Unreachable
            }
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Cause::Unreachable => "unreachable",
            Cause::Certificate => "certificate",
            Cause::Login => "login",
            Cause::NoCollection => "none",
        }
    }
}

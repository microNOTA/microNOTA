// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the page's CalDAV set-up and its choose step ask of the application and what they show:
//! [`SetupAsk`] is the page's request, [`SetupView`] the application's answer to a poll. The password
//! travels once, in [`SetupAsk::Probe`], as a write-only [`Secret`]; no view holds it. `Debug` prints sizes and variants only
//! (the address, the user and the names are the user's).

use std::fmt;

use super::caldav::Cause;
use super::conv::Host;
use super::{First, Secret as Conn, Slot};
use crate::params::{P_CONN_PASS_MAX, P_CONN_URL_MAX, P_CONN_USER_MAX};
use crate::settings::Secret;

/// What the page asks of the set-up of the connection in a row.
#[derive(Clone, PartialEq, Eq)]
pub enum SetupAsk {
    /// Look at the server with this address, user and app password; nothing is stored.
    Probe {
        address: String,
        user: String,
        password: Secret<String>,
    },
    /// Look again at the server of a connected row, with its own address, user and password, to change the choice.
    Change,
    /// The user confirmed the other host discovery found.
    Confirm,
    /// Forget the set-up (a failure, an unconfirmed host, a choice not made).
    Cancel,
    /// The choice: store the connection (a new one) or the choice (a connected row).
    Pick(Pick),
}

impl fmt::Debug for SetupAsk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SetupAsk::Probe { address, user, .. } => {
                write!(f, "Probe({} B, {} B)", address.len(), user.len())
            }
            SetupAsk::Change => f.write_str("Change"),
            SetupAsk::Confirm => f.write_str("Confirm"),
            SetupAsk::Cancel => f.write_str("Cancel"),
            SetupAsk::Pick(pick) => write!(f, "Pick({pick:?})"),
        }
    }
}

/// The user's choice among the collections offered, by their place in the offer: the calendar (Calendar) or the default list
/// (Tasks), and for Tasks the other lists, at most `P_CONN_LISTS` in all. `sync` is the answer of the first-sync
/// question a new connection takes with its choice; a connected row's stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub chosen: usize,
    pub others: Vec<usize>,
    pub sync: Option<First>,
}

/// Where the set-up of one row stands.
#[derive(Clone, PartialEq, Eq)]
pub struct SetupView {
    pub slot: Slot,
    /// The address as typed (or the confirmed host's); the page shows it again after a failure.
    pub address: String,
    pub user: String,
    /// A connected row looks again to change its choice.
    pub change: bool,
    pub stage: SetupStage,
}

impl fmt::Debug for SetupView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SetupView({}, {:?})", self.slot.number(), self.stage)
    }
}

/// How far the set-up has come.
#[derive(Clone, PartialEq, Eq)]
pub enum SetupStage {
    /// The device is asking the server.
    Working,
    /// Nothing was stored, for this reason.
    Failed(Cause),
    /// Discovery leads to another host than the one typed: shown for the user to confirm.
    Moved { host: String },
    /// The collections of the kind asked for that the user may write to.
    Offered(Offer),
}

impl fmt::Debug for SetupStage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SetupStage::Working => f.write_str("Working"),
            SetupStage::Failed(cause) => write!(f, "Failed({cause:?})"),
            SetupStage::Moved { .. } => f.write_str("Moved"),
            SetupStage::Offered(offer) => write!(f, "Offered({})", offer.names.len()),
        }
    }
}

/// What the server offers and what is chosen now (a connected row's present choice).
#[derive(Clone, PartialEq, Eq)]
pub struct Offer {
    pub names: Vec<String>,
    pub chosen: Option<usize>,
    pub others: Vec<usize>,
}

/// Whether `address` can be a CalDAV server's address: `https`, at most `P_CONN_URL_MAX`, a host that can be reached by
/// name, and no user name or password in it (a password in an address would be kept with the address).
pub fn address_ok(address: &str) -> bool {
    if address.len() > P_CONN_URL_MAX || Host::split_url(address).is_none() {
        return false;
    }
    let rest = address.get(8..).unwrap_or("");
    let authority = rest.find(['/', '?']).map_or(rest, |end| &rest[..end]);
    !authority.contains('@')
}

/// Whether `user` can be a CalDAV user name: 1 to `P_CONN_USER_MAX` bytes without control characters.
pub fn user_ok(user: &str) -> bool {
    !user.is_empty() && user.len() <= P_CONN_USER_MAX && !user.chars().any(char::is_control)
}

/// Whether `password` can be an app password: 1 to `P_CONN_PASS_MAX` bytes without control characters.
pub fn password_ok(password: &str) -> bool {
    password.len() <= P_CONN_PASS_MAX && Conn::from_text(password).is_ok()
}

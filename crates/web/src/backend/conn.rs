// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The two connections as the page's Connections group sees them: [`ConnRow`] is the card's
//! [`ConnCard`] with what only the page shows (the account, the reminders switch, the first-sync
//! question). No type here holds a password, a token or a client secret.
//!
//! `WebBackend::{conn_rows, conn_remind, conn_first, conn_disconnect, conn_setup, conn_setup_ask}`;
//! the sign-in's are `WebBackend::{sign_panel, conn_connect, conn_finish}` and [`SignPanel`].

use nota_core::connect::{ClientIds, First, SignView};
use nota_core::settings::sending::ConnCard;

/// Where a row's first-sync question stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstSync {
    /// Not asked: the connection has read already, or its state is not here yet.
    Closed,
    /// Asked, until the first read ends; the answer so far, if any (an unanswered question sends the device's items).
    Open(Option<First>),
}

/// One row of the group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnRow {
    pub card: ConnCard,
    /// The account as the connection names it (an address or a name); empty when it has none.
    pub account: String,
    /// *Remind me of these on the device*.
    pub remind: bool,
    /// The Tasks row signs in with the Calendar row's account.
    pub same_account: bool,
    pub first: FirstSync,
    /// What a CalDAV row syncs, by name: the calendar, or the default list and then the other
    /// lists.
    pub picked: Vec<String>,
}

impl ConnRow {
    /// A row with only what the card knows: a device that keeps nothing more.
    pub fn of_card(card: ConnCard) -> ConnRow {
        ConnRow {
            card,
            account: String::new(),
            remind: false,
            same_account: false,
            first: FirstSync::Closed,
            picked: Vec::new(),
        }
    }

    pub fn connected(&self) -> bool {
        self.card.kind.is_some()
    }
}

/// What the group shows of signing in: the user's client ids (never a secret: only whether Google's
/// secret is stored) and the Connect under way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignPanel {
    pub ids: ClientIds,
    pub view: SignView,
}

impl Default for SignPanel {
    fn default() -> SignPanel {
        SignPanel {
            ids: ClientIds::default(),
            view: SignView::Idle,
        }
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the Connections group on the page, its Disconnect question and its notices. Part of [`super`] (re-exported
//! there): the literal test of `pages/mod.rs` reads the files of `pages/` and leaves this directory to the string table. The
//! wording is open for the user's review; English only.

use nota_core::connect::{First, Kind, Line, Problem, Slot};
use nota_core::settings::sending::ConnCard;

pub const CONN_TITLE: &str = "Calendar and tasks";
pub const CONN_NOTE: &str = "Connect a calendar and a task app. A change on either side goes to the other when the device is online. Nothing is read or sent by itself while the device sleeps.";
pub const CONN_ON_HOTSPOT: &str = "A connection needs the internet, for the device and for this browser. You are on the device's own network: join your home network and open this page again. Nothing can be set up from here.";
pub const CONN_N8N: &str = "Your n8n pull is on. If a workflow of yours writes to the same calendar or task app as a connection, it makes doubles: use one of the two.";
pub const CONN_SLOT_CAL: &str = "Calendar";
pub const CONN_SLOT_TASK: &str = "Tasks";
pub const CONN_NOT_CONNECTED: &str = "Not connected";
pub const CONN_CONNECT: &str = "Connect";
pub const CONN_DISCONNECT: &str = "Disconnect";
pub const CONN_SAME_ACCOUNT: &str = "Same account as the calendar.";
pub const CONN_SYNC_TITLE: &str = "Sync now";
pub const CONN_SYNC_HINT: &str =
    "Reads both connections now and sends what waits, as a session does.";
pub const CONN_SYNC_BUTTON: &str = "Sync now";
pub const CONN_REMIND: &str = "Remind me of these on the device";
pub const CONN_REMIND_HINT: &str =
    "The reminders of the other side's items ring on the device. Off, they are kept and do not ring.";
pub const CONN_SAVE: &str = "Save";
pub const CONN_FIRST_TITLE: &str = "First sync";
pub const CONN_FIRST_ASK: &str =
    "The device already has items of its own. Which of them go to the other side?";
pub const CONN_FIRST_SEND: &str = "Send my items";
pub const CONN_FIRST_NEW: &str = "Only new items";
pub const CONN_FIRST_UNANSWERED: &str =
    "Not chosen yet. Until you choose, the device sends its items.";
pub const CONN_FIRST_CHOSEN: &str = "Chosen:";
pub const CONN_FIRST_LATER: &str = "You can change it until the first read has finished.";

/// The Disconnect question.
pub const CONN_DISCONNECT_TITLE: &str = "Disconnect";
pub const CONN_DISCONNECT_EFFECT: &str = "The device forgets the password or the sign-in. Every item stays on the device and is no longer linked to the connection. Nothing is deleted on the other side.";
pub const CONN_DISCONNECT_SHARED: &str = "The tasks use the same account: they keep working.";
pub const CONN_DISCONNECT_YES: &str = "Disconnect";

/// The message codes of the redirects.
pub const MSG_CONN_SAVED: &str = "conn-saved";
pub const MSG_CONN_DISCONNECTED: &str = "conn-disconnected";
pub const MSG_CONN_SYNCING: &str = "conn-syncing";
pub const MSG_CONN_NOT_NOW: &str = "conn-not-now";
pub const NOTICE_CONN_SAVED: &str = "Saved.";
pub const NOTICE_CONN_DISCONNECTED: &str =
    "Disconnected. Every item stays on the device; nothing was deleted on the other side.";
pub const NOTICE_CONN_SYNCING: &str =
    "The device is reading your connections. The status below shows the time when it is done.";
pub const NOTICE_CONN_NOT_NOW: &str =
    "The device cannot do that now. Try again in a minute; nothing was changed.";

/// The form fields and the values of `first`.
pub const F_CONN_REMIND: &str = "remind";
pub const F_CONN_FIRST: &str = "first";
pub const F_CONN_KIND: &str = "kind";
pub const CONN_FIRST_SEND_VALUE: &str = "send";
pub const CONN_FIRST_NEW_VALUE: &str = "new";

/// The row's name.
pub const fn conn_slot(slot: Slot) -> &'static str {
    match slot {
        Slot::Cal => CONN_SLOT_CAL,
        Slot::Task => CONN_SLOT_TASK,
    }
}

/// The provider's name.
pub const fn conn_kind(kind: Kind) -> &'static str {
    match kind {
        Kind::CalDav => "CalDAV",
        Kind::Microsoft => "Microsoft",
        Kind::Google => "Google",
    }
}

/// The value `first` carries for an answer, and back.
pub const fn conn_first_value(first: First) -> &'static str {
    match first {
        First::Send => CONN_FIRST_SEND_VALUE,
        First::New => CONN_FIRST_NEW_VALUE,
    }
}

pub fn conn_first_of(value: &str) -> Option<First> {
    match value {
        CONN_FIRST_SEND_VALUE => Some(First::Send),
        CONN_FIRST_NEW_VALUE => Some(First::New),
        _ => None,
    }
}

pub const fn conn_first_label(first: First) -> &'static str {
    match first {
        First::Send => CONN_FIRST_SEND,
        First::New => CONN_FIRST_NEW,
    }
}

/// The cause of a problem in words; a vanished calendar and a vanished list have their own.
pub const fn conn_cause(slot: Slot, problem: Problem) -> &'static str {
    match problem {
        Problem::Revoked => "Sign-in expired or revoked",
        Problem::Password => "Password refused",
        Problem::Server => "Server not found",
        Problem::Certificate => "Certificate refused",
        Problem::Gone => match slot {
            Slot::Cal => "Calendar gone",
            Slot::Task => "List gone",
        },
        Problem::Permission => "Permission missing",
    }
}

fn plural(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The first line of a connected row: `Last read: Today 14:32`, or `Not read yet`.
pub fn conn_read(card: &ConnCard) -> String {
    match (card.status.line, card.read) {
        (
            Line::Connected {
                last_read: None, ..
            },
            _,
        ) => "Not read yet".to_owned(),
        (_, Some(stamp)) => format!("Last read: {}", stamp.text()),
        _ => "Read".to_owned(),
    }
}

/// The counts under a row: `2 changes waiting`, `1 item not synced`, `40 events left out, the device is full`; `None` when
/// there is nothing to say.
pub fn conn_counts(card: &ConnCard, slot: Slot) -> Option<String> {
    let waiting = match card.status.line {
        Line::Connected { waiting, .. } | Line::Problem { waiting, .. } => waiting,
        Line::NotConnected => 0,
    };
    let mut parts = Vec::new();
    if waiting > 0 {
        parts.push(plural(waiting, "change waiting", "changes waiting"));
    }
    if card.status.not_synced > 0 {
        parts.push(plural(
            card.status.not_synced,
            "item not synced",
            "items not synced",
        ));
    }
    if card.status.full > 0 {
        let what = match slot {
            Slot::Cal => ("event", "events"),
            Slot::Task => ("task", "tasks"),
        };
        parts.push(format!(
            "{} left out, the device is full",
            plural(card.status.full, what.0, what.1)
        ));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

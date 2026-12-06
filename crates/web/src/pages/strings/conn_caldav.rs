// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the CalDAV set-up and the choose page: the form and its guide, the progress, the plain words of the four
//! causes, another host to confirm and the choice. Part of [`super`] (re-exported there). The wording is open for the user's
//! review; English only.

use nota_core::connect::caldav::Cause;
use nota_core::connect::{Kind, Slot};

pub const CALDAV_TITLE: &str = "Connect with CalDAV";
pub const CALDAV_NOTE: &str = "CalDAV works with Nextcloud, Fastmail, iCloud and many other services. Make an app password in your account's security settings and use it here, not your main password. The address is your server's: Nextcloud https://your-server/remote.php/dav, Fastmail https://caldav.fastmail.com, iCloud https://caldav.icloud.com. The address of one calendar works too.";
pub const CALDAV_ADDRESS: &str = "Server address";
pub const CALDAV_ADDRESS_HINT: &str =
    "Starts with https://, without a user name or password in it.";
pub const CALDAV_USER: &str = "User name";
pub const CALDAV_PASSWORD: &str = "App password";
pub const CALDAV_PASSWORD_HINT: &str =
    "Kept on the device and never shown again. Nothing is kept if the connection fails.";
pub const CALDAV_LOOK: &str = "Look for my calendars";
pub const CALDAV_BACK: &str = "Back";
pub const CALDAV_WORKING: &str =
    "The device is asking the server. This page shows the result as soon as it is here.";
pub const CALDAV_BAD_ADDRESS: &str = "The address must start with https:// and name a server, with no user name or password in it, and be short enough.";
pub const CALDAV_BAD_USER: &str = "Enter the user name.";
pub const CALDAV_BAD_PASSWORD: &str = "Enter the app password.";
pub const CALDAV_NOT_NOW: &str = "The device cannot look now. Is it on your home network, and not syncing? Try again in a minute; nothing was kept.";

/// Why nothing was kept.
pub const CALDAV_CAUSE_UNREACHABLE: &str =
    "The server did not answer, or the address is not a CalDAV server. Check the address.";
pub const CALDAV_CAUSE_CERTIFICATE: &str =
    "The server's certificate is not trusted. The device does not connect to it.";
pub const CALDAV_CAUSE_LOGIN: &str =
    "The server refused the user name or the password. Check both; use an app password.";
pub const CALDAV_NOTHING_KEPT: &str = "Nothing was kept.";

pub const fn caldav_cause(slot: Slot, cause: Cause) -> &'static str {
    match cause {
        Cause::Unreachable => CALDAV_CAUSE_UNREACHABLE,
        Cause::Certificate => CALDAV_CAUSE_CERTIFICATE,
        Cause::Login => CALDAV_CAUSE_LOGIN,
        Cause::NoCollection => match slot {
            Slot::Cal => "The account has no calendar for events that the device may write to.",
            Slot::Task => "The account has no task list that the device may write to.",
        },
    }
}

/// Another host.
pub const CALDAV_MOVED_TITLE: &str = "Another server";
pub const CALDAV_MOVED_ASK: &str =
    "The address leads to another server. Your user name and password go there only if you agree:";
pub const CALDAV_MOVED_YES: &str = "Use this server";
pub const CALDAV_MOVED_NO: &str = "Cancel";

/// The choice.
pub const CHOOSE_TITLE_CAL: &str = "Choose a calendar";
pub const CHOOSE_TITLE_TASK: &str = "Choose task lists";
pub const CHOOSE_CAL_HINT: &str =
    "The calendar the device's events are kept in. Calendars you cannot write to are not offered.";
pub const CHOOSE_DEFAULT_TITLE: &str = "Default list";
pub const CHOOSE_DEFAULT_HINT: &str = "Tasks without a project of their own (Inbox) go here.";
pub const CHOOSE_OTHERS_TITLE: &str = "Other lists";
pub const CHOOSE_OTHERS_HINT: &str =
    "Each becomes a project on the device. At most 20 lists in all, the default one included.";
pub const CHOOSE_CONNECT: &str = "Connect";
pub const CHOOSE_SAVE: &str = "Save";
pub const CHOOSE_CHANGE_NOTE: &str = "A change takes effect at the next read. Items of a calendar or list no longer chosen stay on the device and are no longer linked.";
pub const CHOOSE_CHANGE_UNLINK: &str = "Choosing another calendar, or another default list, unlinks every item of this connection. They stay on the device and are linked again by the next read.";
pub const CHOOSE_INVALID: &str = "Choose one, and no list twice.";
pub const CHOOSE_CANCEL: &str = "Cancel";

/// The group's CalDAV lines.
pub const CONN_CHANGE_CAL: &str = "Change the calendar";
pub const CONN_CHANGE_TASK: &str = "Change the lists";
pub const CONN_CHOOSE_CAL: &str = "Choose the calendar";
pub const CONN_CHOOSE_TASK: &str = "Choose the lists";
pub const CONN_CHOOSE_HINT: &str =
    "Nothing is read or sent before you choose. The device asks the account for its calendars or lists.";
pub const CONN_SYNCS: &str = "Syncs:";
pub const LIST_COMMA: &str = ",";
const CONN_CONNECT_HINT_CALDAV: &str = "CalDAV needs the server's address and an app password.";
const CONN_CONNECT_HINT_OAUTH: &str =
    "CalDAV needs the server's address and an app password. Microsoft and Google sign in on their own page.";

/// What the Connect buttons need said: the second sentence only where a provider that signs in on its own page is offered.
pub fn connect_hint() -> &'static str {
    if Kind::any_oauth_offered() {
        CONN_CONNECT_HINT_OAUTH
    } else {
        CONN_CONNECT_HINT_CALDAV
    }
}

/// The form fields.
pub const F_CALDAV_URL: &str = "url";
pub const F_CALDAV_USER: &str = "user";
pub const F_CALDAV_PASSWORD: &str = "password";
pub const F_CALDAV_CONFIRM: &str = "confirm";
pub const F_CALDAV_CANCEL: &str = "cancel";
pub const F_CHOOSE_STEP: &str = "step";
pub const F_CHOOSE_STEP_CHANGE: &str = "change";
pub const F_CHOOSE_ONE: &str = "chosen";
pub const F_CHOOSE_OTHER: &str = "other";

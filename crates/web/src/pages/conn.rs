// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Connections group of the settings page and the Disconnect question: two rows, Calendar and Tasks, each with its
//! provider and account or `Not connected`, the status words of the card, **Connect** or **Disconnect**, and for a connected
//! row the reminders switch and the first-sync question. **Sync now** follows them while a connection exists and the device is
//! on the home network. On the hotspot the group says why and offers nothing. Server-rendered: every form works without a
//! script. No type here can hold a password, a token or a client secret.
//!
//! `group` is called by `settings/connections.rs`; the routes are `routes/conn.rs`; the texts are `pages/strings/conn.rs`.

use nota_core::connect::{First, Kind, Line, Slot};

use super::conn_sign;
use super::{form_error, layout, strings, Readouts, Section};
use crate::backend::{ConnRow, FirstSync, SignPanel};
use crate::html::Html;

/// What the group needs besides the rows.
#[derive(Debug, Clone, Copy)]
pub struct Where {
    /// The device is on the home network: the provider's sign-in and a read can be reached.
    pub home: bool,
    /// The outlet is on with the pull on.
    pub n8n_pull: bool,
}

/// The group.
pub fn group(main: &mut Html, rows: &[ConnRow; 2], sign: &SignPanel, at: Where) {
    main.raw("<section class=\"card\" id=\"conn\"><h2>")
        .text(strings::CONN_TITLE)
        .raw("</h2><p class=\"note\">")
        .text(strings::CONN_NOTE)
        .raw("</p>");
    if !at.home {
        main.raw("<p class=\"note\">")
            .text(strings::CONN_ON_HOTSPOT)
            .raw("</p>");
    } else if at.n8n_pull {
        main.raw("<p class=\"note\">")
            .text(strings::CONN_N8N)
            .raw("</p>");
    }
    if at.home && Kind::any_oauth_offered() {
        conn_sign::status(main, &sign.view);
    }
    for (slot, row) in Slot::ALL.into_iter().zip(rows) {
        let other_free = !rows[usize::from(slot.number() == 1)].connected();
        row_card(main, slot, row, at.home, other_free);
    }
    if at.home && Kind::any_oauth_offered() {
        conn_sign::apps(main, &sign.ids);
    }
    if at.home && rows.iter().any(ConnRow::connected) {
        main.raw("<h3>")
            .text(strings::CONN_SYNC_TITLE)
            .raw("</h3><p class=\"hint\">")
            .text(strings::CONN_SYNC_HINT)
            .raw(
                "</p><form method=\"post\" action=\"/settings/conn/sync\"><button type=\"submit\">",
            )
            .text(strings::CONN_SYNC_BUTTON)
            .raw("</button></form>");
    }
    main.raw("</section>");
}

fn row_card(main: &mut Html, slot: Slot, row: &ConnRow, home: bool, other_free: bool) {
    main.raw("<h3>").text(strings::conn_slot(slot)).raw("</h3>");
    let Some(kind) = row.card.kind else {
        main.raw("<p>")
            .text(strings::CONN_NOT_CONNECTED)
            .raw("</p>");
        if home {
            connect(main, slot, other_free);
        }
        return;
    };
    main.raw("<p><strong>")
        .text(strings::conn_kind(kind))
        .raw("</strong>");
    if !row.account.is_empty() {
        main.text(strings::SEP).text(&row.account);
    }
    main.raw("</p>");
    if row.same_account {
        main.raw("<p class=\"hint\">")
            .text(strings::CONN_SAME_ACCOUNT)
            .raw("</p>");
    }
    status(main, slot, row);
    picked(main, row);
    if !home {
        return;
    }
    change(main, slot, row, kind);
    first_sync(main, slot, row);
    remind(main, slot, row);
    main.raw("<p><a class=\"button\" href=\"/settings/conn/")
        .display(slot.number())
        .raw("/disconnect\">")
        .text(strings::CONN_DISCONNECT)
        .raw("</a></p>");
}

/// What a row syncs: the calendar, or the lists.
fn picked(main: &mut Html, row: &ConnRow) {
    if row.picked.is_empty() {
        return;
    }
    main.raw("<p>").text(strings::CONN_SYNCS);
    for name in &row.picked {
        main.raw(" ").text(name);
        if Some(name) != row.picked.last() {
            main.text(strings::LIST_COMMA);
        }
    }
    main.raw("</p>");
}

/// **Change the calendar** or **the lists** of a connected row: the device looks at the server (CalDAV) or asks the
/// account for its calendars or lists (Microsoft, Google), then the choose page follows. A row of the second kind that has
/// nothing chosen yet says **Choose**: it does not sync before.
fn change(main: &mut Html, slot: Slot, row: &ConnRow, kind: Kind) {
    let choosing = kind.is_oauth() && row.picked.is_empty();
    main.raw("<form method=\"post\" action=\"/settings/conn/")
        .display(slot.number())
        .raw("/choose\" class=\"actions\"><input type=\"hidden\" name=\"")
        .text(strings::F_CHOOSE_STEP)
        .raw("\" value=\"")
        .text(strings::F_CHOOSE_STEP_CHANGE)
        .raw("\"><button type=\"submit\">")
        .text(match (slot, choosing) {
            (Slot::Cal, false) => strings::CONN_CHANGE_CAL,
            (Slot::Task, false) => strings::CONN_CHANGE_TASK,
            (Slot::Cal, true) => strings::CONN_CHOOSE_CAL,
            (Slot::Task, true) => strings::CONN_CHOOSE_TASK,
        })
        .raw("</button></form>");
    if choosing {
        main.raw("<p class=\"hint\">")
            .text(strings::CONN_CHOOSE_HINT)
            .raw("</p>");
    }
}

/// **Connect**: one button per offered provider (CalDAV; Microsoft and Google only in a build with their feature), each a
/// post of its own. While the other row is free and a provider that signs in on its own page is offered, a switch asks one
/// sign-in for both.
fn connect(main: &mut Html, slot: Slot, other_free: bool) {
    main.raw("<form method=\"post\" action=\"/settings/conn/")
        .display(slot.number())
        .raw("/connect\" class=\"actions\"><span class=\"lbl\">")
        .text(strings::CONN_CONNECT)
        .raw("</span> ");
    for kind in Kind::offered_kinds() {
        main.raw("<button type=\"submit\" name=\"")
            .text(strings::F_CONN_KIND)
            .raw("\" value=\"")
            .text(kind.word())
            .raw("\">")
            .text(strings::conn_kind(kind))
            .raw("</button> ");
    }
    if other_free && Kind::any_oauth_offered() {
        main.raw("<label class=\"chk\"><input type=\"checkbox\" name=\"")
            .text(strings::F_SIGN_BOTH)
            .raw("\" value=\"1\"><span>")
            .text(strings::SIGN_BOTH)
            .raw("</span></label>");
    }
    main.raw("</form><p class=\"hint\">")
        .text(strings::connect_hint())
        .raw("</p>");
}

/// The card's words: a problem as an alert with its changes held back, else the last read and the counts.
fn status(main: &mut Html, slot: Slot, row: &ConnRow) {
    let counts = strings::conn_counts(&row.card, slot);
    match row.card.status.line {
        Line::NotConnected => {}
        Line::Problem { cause, .. } => form_error(main, strings::conn_cause(slot, cause)),
        Line::Connected { .. } => {
            main.raw("<p>")
                .text(&strings::conn_read(&row.card))
                .raw("</p>");
        }
    }
    if let Some(counts) = counts {
        main.raw("<p class=\"note\">").text(&counts).raw("</p>");
    }
}

/// The question before the first read: two answers, the one given marked.
fn first_sync(main: &mut Html, slot: Slot, row: &ConnRow) {
    let FirstSync::Open(given) = row.first else {
        return;
    };
    main.raw("<h4>")
        .text(strings::CONN_FIRST_TITLE)
        .raw("</h4><p>")
        .text(strings::CONN_FIRST_ASK)
        .raw("</p><form method=\"post\" action=\"/settings/conn/")
        .display(slot.number())
        .raw("/first\" class=\"actions\">");
    for first in [First::Send, First::New] {
        main.raw("<button type=\"submit\" name=\"")
            .text(strings::F_CONN_FIRST)
            .raw("\" value=\"")
            .text(strings::conn_first_value(first))
            .raw("\">")
            .text(strings::conn_first_label(first))
            .raw("</button> ");
    }
    main.raw("</form><p class=\"hint\">");
    match given {
        Some(first) => main
            .text(strings::CONN_FIRST_CHOSEN)
            .raw(" ")
            .text(strings::conn_first_label(first))
            .raw(". ")
            .text(strings::CONN_FIRST_LATER),
        None => main.text(strings::CONN_FIRST_UNANSWERED),
    };
    main.raw("</p>");
}

/// The switch *Remind me of these on the device*: a checkbox is on when its field is there.
fn remind(main: &mut Html, slot: Slot, row: &ConnRow) {
    main.raw("<form method=\"post\" action=\"/settings/conn/")
        .display(slot.number())
        .raw("/remind\" class=\"fields\"><label class=\"chk\"><input type=\"checkbox\" name=\"")
        .text(strings::F_CONN_REMIND)
        .raw("\" value=\"1\"");
    if row.remind {
        main.raw(" checked");
    }
    main.raw("><span>")
        .text(strings::CONN_REMIND)
        .raw("</span></label><p class=\"hint\">")
        .text(strings::CONN_REMIND_HINT)
        .raw("</p><button type=\"submit\">")
        .text(strings::CONN_SAVE)
        .raw("</button></form>");
}

/// The question of **Disconnect**: what goes, what stays, and a post that does it. `shared`: the Tasks row signs
/// in with this Calendar row's account and keeps working.
pub fn confirm_disconnect(slot: Slot, row: &ConnRow, shared: bool, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::CONN_DISCONNECT_TITLE)
        .raw("</h1><section class=\"card\"><p class=\"when\">")
        .text(strings::conn_slot(slot));
    if let Some(kind) = row.card.kind {
        main.text(strings::SEP).text(strings::conn_kind(kind));
    }
    if !row.account.is_empty() {
        main.text(strings::SEP).text(&row.account);
    }
    main.raw("</p><p>")
        .text(strings::CONN_DISCONNECT_EFFECT)
        .raw("</p>");
    if shared {
        main.raw("<p>")
            .text(strings::CONN_DISCONNECT_SHARED)
            .raw("</p>");
    }
    main.raw("<form method=\"post\" action=\"/settings/conn/")
        .display(slot.number())
        .raw("/disconnect\" class=\"fields\"><button type=\"submit\" class=\"danger\">")
        .text(strings::CONN_DISCONNECT_YES)
        .raw("</button> <a class=\"button\" href=\"/settings/connections#conn\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Settings),
        strings::CONN_DISCONNECT_TITLE,
        None,
        readouts,
        &main,
    )
}

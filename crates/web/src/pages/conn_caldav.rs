// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The pages of the CalDAV set-up and of the choose step: the form with its guide, the progress page that reloads itself,
//! the plain words when nothing was kept, another host to confirm, and the calendars or lists to pick. **No page holds or
//! echoes the password**: the form is always shown with an empty password field, and no type here can carry one.
//! Server-rendered; every form works without a script.
//!
//! The routes are `routes/conn.rs`; the texts are `pages/strings/conn_caldav.rs`.

use nota_core::connect::{First, Offer, Slot};
use nota_core::params::{P_CONN_PASS_MAX, P_CONN_URL_MAX, P_CONN_USER_MAX};

use super::setup::REFRESH_SECS;
use super::{form_error, layout, layout_refreshing, strings, Readouts, Section};
use crate::html::Html;

/// What the form shows again after a failure: the address and the user name as typed, and the reason.
#[derive(Debug, Clone, Copy, Default)]
pub struct Typed<'a> {
    pub address: &'a str,
    pub user: &'a str,
    pub error: Option<&'a str>,
}

fn title(slot: Slot) -> String {
    format!("{} · {}", strings::conn_slot(slot), strings::CALDAV_TITLE)
}

/// `GET /settings/conn/{n}/caldav`: the form with the guide.
pub fn form(slot: Slot, typed: Typed<'_>, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>").text(&title(slot)).raw("</h1>");
    main.raw("<section class=\"card\"><p class=\"note\">")
        .text(strings::CALDAV_NOTE)
        .raw("</p>");
    if let Some(error) = typed.error {
        form_error(&mut main, error);
    }
    main.raw("<form method=\"post\" action=\"/settings/conn/")
        .display(slot.number())
        .raw("/caldav\" class=\"fields\"><label for=\"cd-url\">")
        .text(strings::CALDAV_ADDRESS)
        .raw("</label><input id=\"cd-url\" name=\"")
        .text(strings::F_CALDAV_URL)
        .raw("\" type=\"url\" maxlength=\"")
        .display(P_CONN_URL_MAX)
        .raw("\" required autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\" value=\"")
        .text(typed.address)
        .raw("\"><p class=\"hint\">")
        .text(strings::CALDAV_ADDRESS_HINT)
        .raw("</p><label for=\"cd-user\">")
        .text(strings::CALDAV_USER)
        .raw("</label><input id=\"cd-user\" name=\"")
        .text(strings::F_CALDAV_USER)
        .raw("\" type=\"text\" maxlength=\"")
        .display(P_CONN_USER_MAX)
        .raw("\" required autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\" value=\"")
        .text(typed.user)
        .raw("\"><label for=\"cd-pass\">")
        .text(strings::CALDAV_PASSWORD)
        .raw("</label><input id=\"cd-pass\" name=\"")
        .text(strings::F_CALDAV_PASSWORD)
        .raw("\" type=\"password\" maxlength=\"")
        .display(P_CONN_PASS_MAX)
        .raw("\" required autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\"><p class=\"hint\">")
        .text(strings::CALDAV_PASSWORD_HINT)
        .raw("</p><button type=\"submit\">")
        .text(strings::CALDAV_LOOK)
        .raw("</button> <a class=\"button\" href=\"/settings/connections#conn\">")
        .text(strings::CALDAV_BACK)
        .raw("</a></form></section>");
    layout(Some(Section::Settings), &title(slot), None, readouts, &main)
}

/// While the device asks the server: the page asks again every [`REFRESH_SECS`] without a script.
pub fn progress(slot: Slot, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(&title(slot))
        .raw("</h1><p class=\"card progress\" role=\"status\">")
        .text(strings::CALDAV_WORKING)
        .raw("</p>");
    layout_refreshing(
        Some(Section::Settings),
        &title(slot),
        REFRESH_SECS,
        readouts,
        &main,
    )
}

/// Nothing was kept, for a row that looks again (a new connection shows the form with the words instead).
pub fn failed(slot: Slot, words: &str, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(&title(slot))
        .raw("</h1><section class=\"card\">");
    form_error(&mut main, words);
    main.raw("<p>")
        .text(strings::CALDAV_NOTHING_KEPT)
        .raw("</p>")
        .raw("<form method=\"post\" action=\"/settings/conn/")
        .display(slot.number())
        .raw("/caldav\" class=\"fields\"><button type=\"submit\" name=\"")
        .text(strings::F_CALDAV_CANCEL)
        .raw("\" value=\"1\">")
        .text(strings::CALDAV_BACK)
        .raw("</button></form></section>");
    layout(Some(Section::Settings), &title(slot), None, readouts, &main)
}

/// Another host: shown for the user to confirm before anything is sent there.
pub fn moved(slot: Slot, host: &str, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::CALDAV_MOVED_TITLE)
        .raw("</h1><section class=\"card\"><p>")
        .text(strings::CALDAV_MOVED_ASK)
        .raw("</p><p class=\"when\">")
        .text(host)
        .raw("</p><form method=\"post\" action=\"/settings/conn/")
        .display(slot.number())
        .raw("/caldav\" class=\"actions\"><button type=\"submit\" name=\"")
        .text(strings::F_CALDAV_CONFIRM)
        .raw("\" value=\"1\">")
        .text(strings::CALDAV_MOVED_YES)
        .raw("</button> <button type=\"submit\" class=\"danger\" name=\"")
        .text(strings::F_CALDAV_CANCEL)
        .raw("\" value=\"1\">")
        .text(strings::CALDAV_MOVED_NO)
        .raw("</button></form></section>");
    layout(
        Some(Section::Settings),
        strings::CALDAV_MOVED_TITLE,
        None,
        readouts,
        &main,
    )
}

/// What the choose page needs besides the offer.
#[derive(Clone, Copy)]
pub struct Choosing<'a> {
    pub slot: Slot,
    pub offer: &'a Offer,
    /// A connected row changes its choice: no first-sync question, the note on what a change does.
    pub change: bool,
    pub error: Option<&'a str>,
}

/// `GET /settings/conn/{n}/choose`: one calendar, or the default list and the other lists.
pub fn choose(at: Choosing<'_>, readouts: &Readouts) -> Html {
    let Choosing {
        slot,
        offer,
        change,
        error,
    } = at;
    let heading = match slot {
        Slot::Cal => strings::CHOOSE_TITLE_CAL,
        Slot::Task => strings::CHOOSE_TITLE_TASK,
    };
    let mut main = Html::new();
    main.raw("<h1>")
        .text(heading)
        .raw("</h1><section class=\"card\">");
    if let Some(error) = error {
        form_error(&mut main, error);
    }
    main.raw("<form method=\"post\" action=\"/settings/conn/")
        .display(slot.number())
        .raw("/choose\" class=\"fields\">");
    main.raw("<h3>")
        .text(match slot {
            Slot::Cal => heading,
            Slot::Task => strings::CHOOSE_DEFAULT_TITLE,
        })
        .raw("</h3><p class=\"hint\">")
        .text(match slot {
            Slot::Cal => strings::CHOOSE_CAL_HINT,
            Slot::Task => strings::CHOOSE_DEFAULT_HINT,
        })
        .raw("</p>");
    for (n, name) in offer.names.iter().enumerate() {
        main.raw("<label class=\"chk\"><input type=\"radio\" name=\"")
            .text(strings::F_CHOOSE_ONE)
            .raw("\" value=\"")
            .display(n)
            .raw("\"");
        if offer.chosen == Some(n) || (offer.chosen.is_none() && n == 0) {
            main.raw(" checked");
        }
        main.raw("><span>").text(name).raw("</span></label>");
    }
    if slot == Slot::Task && offer.names.len() > 1 {
        main.raw("<h3>")
            .text(strings::CHOOSE_OTHERS_TITLE)
            .raw("</h3><p class=\"hint\">")
            .text(strings::CHOOSE_OTHERS_HINT)
            .raw("</p>");
        for (n, name) in offer.names.iter().enumerate() {
            main.raw("<label class=\"chk\"><input type=\"checkbox\" name=\"")
                .text(strings::F_CHOOSE_OTHER)
                .raw("\" value=\"")
                .display(n)
                .raw("\"");
            if offer.others.contains(&n) {
                main.raw(" checked");
            }
            main.raw("><span>").text(name).raw("</span></label>");
        }
    }
    if change {
        main.raw("<p class=\"hint\">")
            .text(strings::CHOOSE_CHANGE_NOTE)
            .raw("</p><p class=\"hint\">")
            .text(strings::CHOOSE_CHANGE_UNLINK)
            .raw("</p>");
    } else {
        first_sync(&mut main);
    }
    main.raw("<button type=\"submit\">")
        .text(if change {
            strings::CHOOSE_SAVE
        } else {
            strings::CHOOSE_CONNECT
        })
        .raw("</button></form><form method=\"post\" action=\"/settings/conn/")
        .display(slot.number())
        .raw("/caldav\"><button type=\"submit\" name=\"")
        .text(strings::F_CALDAV_CANCEL)
        .raw("\" value=\"1\">")
        .text(strings::CHOOSE_CANCEL)
        .raw("</button></form></section>");
    layout(Some(Section::Settings), heading, None, readouts, &main)
}

/// The first-sync question of a new connection: the choice ends on it, so no read comes before the answer.
fn first_sync(main: &mut Html) {
    main.raw("<h3>")
        .text(strings::CONN_FIRST_TITLE)
        .raw("</h3><p class=\"hint\">")
        .text(strings::CONN_FIRST_ASK)
        .raw("</p>");
    for (first, checked) in [(First::Send, true), (First::New, false)] {
        main.raw("<label class=\"chk\"><input type=\"radio\" name=\"")
            .text(strings::F_CONN_FIRST)
            .raw("\" value=\"")
            .text(strings::conn_first_value(first))
            .raw("\"");
        if checked {
            main.raw(" checked");
        }
        main.raw("><span>")
            .text(strings::conn_first_label(first))
            .raw("</span></label>");
    }
}

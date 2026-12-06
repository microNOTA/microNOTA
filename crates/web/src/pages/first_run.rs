// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The first run's step pages: what a visitor sees
//! while the settings are not complete. Bare pages (no rail, no readouts, no script), each with
//! its `Step n of 4`; the password step is the first and the only one served before a password
//! exists. A refused form is shown again with the reason, never with what was typed.
//!
//! `first_run::password_step(refusal)` and the three that follow it: the time
//! zone (its script fills the zone of the browser and, while no clock is set, its time),
//! the networks (their names only) and the key (write-only, skippable).

use nota_core::params::{P_SSID_MAX, P_TX_KEY_MAX, P_WIFI_PASS};
use nota_core::settings::Ssid;

use super::layout::{layout_bare, layout_bare_script};
use super::password::{password_field, Refusal};
use super::settings::zone_select;
use super::{form_error, strings};
use crate::backend::SettingsView;
use crate::html::Html;

/// The password step: two fields and the rule, posting to `/setup/password`.
pub fn password_step(refusal: Option<Refusal<'_>>) -> Html {
    let mut main = Html::new();
    header(&mut main, 1, strings::PW_STEP_TITLE, strings::PW_STEP_LEDE);
    if let Some(refusal) = refusal {
        form_error(&mut main, &strings::pw_not_saved(refusal.words()));
    }
    main.raw("<form method=\"post\" action=\"/setup/password\" class=\"fields\">");
    password_field(
        &mut main,
        strings::ID_PW_NEW,
        strings::F_PW_NEW,
        strings::PW_LABEL_NEW,
        strings::AUTOCOMPLETE_NEW,
    );
    password_field(
        &mut main,
        strings::ID_PW_AGAIN,
        strings::F_PW_AGAIN,
        strings::PW_LABEL_AGAIN,
        strings::AUTOCOMPLETE_NEW,
    );
    main.raw("<p class=\"hint\">")
        .text(&strings::pw_hint_min())
        .raw("</p><button type=\"submit\">")
        .text(strings::PW_STEP_SUBMIT)
        .raw("</button></form>");
    layout_bare(strings::PW_STEP_TITLE, &main)
}

/// The zone step: the select (the script picks the browser's zone) and, while the device clock is
/// not set, the browser's time in `utc`.
pub fn zone_step(view: &SettingsView, clock_unset: bool, problem: Option<&str>) -> Html {
    let mut main = Html::new();
    header(
        &mut main,
        2,
        strings::ZONE_STEP_TITLE,
        strings::ZONE_STEP_LEDE,
    );
    if let Some(words) = problem {
        form_error(&mut main, words);
    }
    main.raw("<form method=\"post\" action=\"/setup/zone\" class=\"fields\"");
    if clock_unset {
        main.raw(" data-clock");
    }
    main.raw("><label for=\"")
        .text(strings::ID_ZONE_PAGE)
        .raw("\">")
        .text(strings::ZONE_LABEL)
        .raw("</label>");
    zone_select(&mut main, strings::ID_ZONE_PAGE, view);
    if clock_unset {
        main.raw("<input type=\"hidden\" name=\"utc\" value=\"\"><p class=\"hint\">")
            .text(strings::ZONE_STEP_CLOCK)
            .raw("</p><noscript><p class=\"hint\">")
            .text(strings::CLOCK_NEEDS_SCRIPT)
            .raw("</p></noscript>");
    }
    main.raw("<button type=\"submit\">")
        .text(strings::SAVE_ZONE)
        .raw("</button></form>");
    layout_bare_script(strings::ZONE_STEP_TITLE, &main)
}

/// The networks step: the saved names (the Improv network among them), a form to add one and the
/// way on. A refused form is shown again with the name as typed, never the password.
pub fn networks_step(names: &[Ssid], full: bool, problem: Option<(&str, &str)>) -> Html {
    let mut main = Html::new();
    header(
        &mut main,
        3,
        strings::NET_STEP_TITLE,
        strings::NET_STEP_LEDE,
    );
    if names.is_empty() {
        main.raw("<p>").text(strings::NET_STEP_NONE).raw("</p>");
    } else {
        main.raw("<p>")
            .text(&strings::networks_saved(names.len()))
            .raw("</p><ul class=\"networks\">");
        for name in names {
            main.raw("<li><strong>")
                .text(name.as_str())
                .raw("</strong></li>");
        }
        main.raw("</ul>");
    }
    let typed = problem.map_or("", |(ssid, _)| ssid);
    if let Some((_, words)) = problem {
        form_error(&mut main, words);
    }
    if full {
        main.raw("<p class=\"note\">")
            .text(strings::LIST_FULL)
            .raw("</p>");
    }
    main.raw("<form method=\"post\" action=\"/setup/networks\" class=\"fields\"><label for=\"ssid\">")
        .text(strings::SSID_LABEL)
        .raw("</label><input id=\"ssid\" name=\"ssid\" maxlength=\"")
        .display(P_SSID_MAX)
        .raw("\" required autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\" value=\"")
        .text(typed)
        .raw("\"><label for=\"pass\">")
        .text(strings::PASS_LABEL)
        .raw("</label><input id=\"pass\" name=\"pass\" type=\"password\" maxlength=\"")
        .display(P_WIFI_PASS.1)
        .raw("\" autocomplete=\"new-password\" aria-describedby=\"pass-hint\"><p class=\"hint\" id=\"pass-hint\">")
        .text(strings::PASS_HINT)
        .raw("</p><button type=\"submit\">")
        .text(strings::SAVE_NETWORK)
        .raw("</button></form>");
    skip_form(
        &mut main,
        "<form method=\"post\" action=\"/setup/networks\">",
        strings::STEP_CONTINUE,
    );
    layout_bare(strings::NET_STEP_TITLE, &main)
}

/// The key step: write-only like the Settings field, with a way to skip it.
pub fn key_step(problem: Option<&str>) -> Html {
    let mut main = Html::new();
    header(
        &mut main,
        4,
        strings::KEY_STEP_TITLE,
        strings::KEY_STEP_LEDE,
    );
    if let Some(words) = problem {
        form_error(&mut main, words);
    }
    main.raw("<form method=\"post\" action=\"/setup/key\" class=\"fields\"><label for=\"tx-key\">")
        .text(strings::KEY_LABEL)
        .raw("</label><input id=\"tx-key\" name=\"key\" type=\"password\" maxlength=\"")
        .display(P_TX_KEY_MAX)
        .raw("\" required autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\" aria-describedby=\"tx-key-hint\"><p class=\"hint\" id=\"tx-key-hint\">")
        .text(strings::KEY_HINT)
        .raw("</p><button type=\"submit\">")
        .text(strings::SAVE_KEY)
        .raw("</button></form>");
    skip_form(
        &mut main,
        "<form method=\"post\" action=\"/setup/key\">",
        strings::KEY_STEP_SKIP,
    );
    layout_bare(strings::KEY_STEP_TITLE, &main)
}

/// A second button that passes the step as it is; `open` is the form's opening tag.
fn skip_form(main: &mut Html, open: &'static str, label: &str) {
    main.raw(open)
        .raw("<input type=\"hidden\" name=\"")
        .text(strings::F_SKIP)
        .raw("\" value=\"1\"><button type=\"submit\">")
        .text(label)
        .raw("</button></form>");
}

fn header(main: &mut Html, number: u8, title: &str, lede: &str) {
    main.raw("<p class=\"note\">")
        .text(&strings::step_of(number))
        .raw("</p><h1>")
        .text(title)
        .raw("</h1><p class=\"lede\">")
        .text(lede)
        .raw("</p>");
}

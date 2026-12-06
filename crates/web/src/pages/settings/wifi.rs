// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Wi-Fi and time section: the home networks (their names only; the password field is always
//! empty), the removal of one behind a confirmation, and the time zone from the table
//! of named zones. Setup mode's network form carries the zone select: its forms are this section's.

use nota_core::params::{P_SSID_MAX, P_WIFI_PASS};
use nota_core::settings::{Ssid, ZoneName};
use nota_core::tzdb::ZONES;

use super::Refused;
use crate::backend::SettingsView;
use crate::html::Html;
use crate::http::percent_encode;
use crate::pages::{form_error, strings};

/// The section: the networks, then the zone.
pub(super) fn section(main: &mut Html, view: &SettingsView, refused: Option<Refused<'_>>) {
    network(main, view, refused);
    zone(main, view, refused);
}

fn network(main: &mut Html, view: &SettingsView, refused: Option<Refused<'_>>) {
    main.raw("<section class=\"card\" id=\"network\"><h2>")
        .text(strings::NETWORK_TITLE)
        .raw("</h2>");
    if view.networks.is_empty() {
        main.raw("<p>").text(strings::NETWORK_NONE).raw("</p>");
    } else {
        main.raw("<p>")
            .text(&strings::networks_saved(view.networks.len()))
            .raw("</p><ul class=\"networks\">");
        for ssid in &view.networks {
            saved_row(main, ssid);
        }
        main.raw("</ul>");
    }
    main.raw("<p class=\"note\">");
    match (&view.joined, view.setup) {
        (_, true) => main.text(strings::NOTE_SETUP),
        (Some(joined), false) => main.text(&strings::stays_on(joined)),
        (None, false) => main.text(strings::NOTE_HOTSPOT),
    };
    main.raw("</p><h3>").text(strings::ADD_TITLE).raw("</h3>");
    let typed = match refused {
        Some(Refused::Network { ssid, reason }) => {
            form_error(main, &strings::not_saved(&reason));
            Some(ssid)
        }
        _ => None,
    };
    if view.is_full() {
        main.raw("<p class=\"note\">")
            .text(strings::LIST_FULL)
            .raw("</p>");
    }
    main.raw("<form method=\"post\" action=\"/settings/network\" class=\"fields\">")
        .raw("<label for=\"ssid\">")
        .text(strings::SSID_LABEL)
        .raw("</label><input id=\"ssid\" name=\"ssid\" maxlength=\"")
        .display(P_SSID_MAX)
        .raw("\" required autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\" value=\"")
        .text(typed.unwrap_or_default())
        .raw("\"><label for=\"pass\">")
        .text(strings::PASS_LABEL)
        .raw("</label><input id=\"pass\" name=\"pass\" type=\"password\" maxlength=\"")
        .display(P_WIFI_PASS.1)
        .raw("\" autocomplete=\"new-password\" aria-describedby=\"pass-hint\">")
        .raw("<p class=\"hint\" id=\"pass-hint\">")
        .text(strings::PASS_HINT)
        .raw("</p>");
    // Setup saves the zone with the first network.
    if view.setup {
        main.raw("<label for=\"setup-zone\">")
            .text(strings::ZONE_LABEL)
            .raw("</label>");
        zone_select(main, strings::ID_ZONE_SETUP, view);
        main.raw("<p class=\"hint\">")
            .text(strings::ZONE_SETUP_HINT)
            .raw("</p>");
    }
    main.raw("<button type=\"submit\">")
        .text(strings::SAVE_NETWORK)
        .raw("</button></form></section>");
}

/// One saved network: its name and a link to the confirmation of its removal; the script asks
/// in the page instead.
fn saved_row(main: &mut Html, ssid: &Ssid) {
    main.raw("<li><strong>")
        .text(ssid.as_str())
        .raw("</strong><a class=\"button danger\" href=\"/settings/network/remove?ssid=")
        .text(&percent_encode(ssid.as_str()))
        .raw("\" data-confirm=\"")
        .text(&strings::remove_question(ssid))
        .raw("\" aria-label=\"")
        .text(&strings::remove_label(ssid))
        .raw("\">")
        .text(strings::REMOVE)
        .raw("</a></li>");
}

fn zone(main: &mut Html, view: &SettingsView, refused: Option<Refused<'_>>) {
    main.raw("<section class=\"card\" id=\"zone\"><h2>")
        .text(strings::ZONE_TITLE)
        .raw("</h2>");
    match view.zone {
        Some(zone) => {
            main.raw("<p>").text(&strings::zone_now(zone)).raw("</p>");
        }
        // the device says the same on Home and in Settings
        None => form_error(main, strings::ZONE_NONE),
    }
    if let (Some(zone), true) = (view.zone, view.zone_moved > 0) {
        main.raw("<form method=\"post\" action=\"/settings/zone/undo\"><p>")
            .text(&strings::zone_moved(view.zone_moved, zone))
            .raw(" <button type=\"submit\">")
            .text(strings::UNDO_ZONE)
            .raw("</button></p></form>");
    }
    if let Some(Refused::Zone { reason }) = refused {
        form_error(main, &strings::not_saved(&reason));
    }
    main.raw("<form method=\"post\" action=\"/settings/zone\" class=\"fields\">")
        .raw("<label for=\"zone-name\">")
        .text(strings::ZONE_LABEL)
        .raw("</label>");
    zone_select(main, strings::ID_ZONE_PAGE, view);
    main.raw("<p class=\"hint\">")
        .text(strings::ZONE_HINT)
        .raw("</p><button type=\"submit\">")
        .text(strings::SAVE_ZONE)
        .raw("</button></form></section>");
}

/// The zone field. Without a saved zone the script selects the browser's zone.
pub(crate) fn zone_select(main: &mut Html, id: &str, view: &SettingsView) {
    main.raw("<select id=\"").text(id).raw("\" name=\"zone\"");
    if view.zone.is_none() {
        main.raw(" data-browser");
    }
    main.raw(">");
    zone_options(main, view.zone.map_or(strings::UTC_ZONE, ZoneName::as_str));
    main.raw("</select>");
}

/// Every zone of the table, grouped by its region (`Europe`, `America`, …), labelled with the
/// rest of its name.
fn zone_options(main: &mut Html, selected: &str) {
    let mut region_now = None;
    for &(name, _) in ZONES {
        let (region, place) = name.split_once('/').unwrap_or(("", name));
        if region_now != Some(region) {
            if region_now.is_some() {
                main.raw("</optgroup>");
            }
            main.raw("<optgroup label=\"").text(region).raw("\">");
            region_now = Some(region);
        }
        main.raw("<option value=\"")
            .text(name)
            .raw(if name == selected {
                "\" selected>"
            } else {
                "\">"
            });
        main.text(&place.replace('_', " ")).raw("</option>");
    }
    if region_now.is_some() {
        main.raw("</optgroup>");
    }
}

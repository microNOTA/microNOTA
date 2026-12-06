// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The setup join's progress (`/setup/join`): while the device joins the
//! saved network the page reloads itself every [`REFRESH_SECS`] (no script needed); then it shows
//! the new addresses, or why the join failed and the way back to the form.

use super::status::link;
use super::{form_error, layout, layout_refreshing, strings, Readouts, Section};
use crate::backend::JoinProgress;
use crate::html::Html;

/// Seconds between two reloads while the join runs.
pub const REFRESH_SECS: u8 = 2;

pub fn join(progress: &JoinProgress, readouts: &Readouts) -> Html {
    let title = match progress {
        JoinProgress::Joined { .. } => strings::JOINED_TITLE,
        _ => strings::JOIN_TITLE,
    };
    let mut main = Html::new();
    main.raw("<h1>").text(title).raw("</h1>");
    match progress {
        JoinProgress::Idle => {
            main.raw("<p>").text(strings::JOIN_IDLE).raw("</p>");
            to_settings(&mut main);
        }
        JoinProgress::Joining { ssid } => {
            main.raw("<p class=\"card progress\" role=\"status\">")
                .text(&strings::joining(ssid))
                .raw("</p>");
            return layout_refreshing(
                Some(Section::Settings),
                strings::JOIN_TITLE,
                REFRESH_SECS,
                readouts,
                &main,
            );
        }
        JoinProgress::Joined { addr, host } => {
            main.raw("<section class=\"card\"><p role=\"status\">")
                .text(strings::JOINED)
                .raw("</p><ul class=\"links\"><li>");
            link(&mut main, &strings::host_url(host));
            main.raw("</li><li>");
            link(&mut main, &strings::addr_url(*addr));
            main.raw("</li></ul></section>");
        }
        JoinProgress::Failed { ssid, error } => {
            form_error(&mut main, &strings::join_failed(ssid, *error));
            main.raw("<p>").text(strings::JOIN_RETRY).raw("</p>");
            to_settings(&mut main);
        }
    }
    layout(Some(Section::Settings), title, None, readouts, &main)
}

fn to_settings(main: &mut Html) {
    main.raw("<p><a class=\"button\" href=\"/settings/wifi#network\">")
        .text(strings::TO_SETTINGS)
        .raw("</a></p>");
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The settings' sections: each one's address key and name, in the order of the
//! menu, the pieces of the menu's markup and the words of its status lines. Part of [`super`] (re-exported
//! there): the literal test of `pages/mod.rs` leaves this directory to the string table.

use nota_core::settings::KeyState;

use crate::backend::SettingsSummary;

/// The address key (`/settings/<key>`) and the name of each section, in the order of
/// `SettingsSection::ALL`.
pub const SECTIONS: [(&str, &str); 9] = [
    ("device", "Device"),
    ("wifi", "Wi-Fi and time"),
    ("transcription", "Transcription and organising"),
    ("connections", "Connections"),
    ("access", "Access"),
    ("data", "Data and costs"),
    ("card", "Card encryption"),
    ("update", "Updates"),
    ("advanced", "Advanced"),
];

/// The menu: a column beside the section on a wide screen, a list above it on a narrow one (CSS only).
/// Each entry is a link, the current one marked, with the section's name and its status line.
pub const SECTIONS_FRAME_OPEN: &str = "<div class=\"sset\">";
pub const SECTIONS_NAV_OPEN: &str = "<nav class=\"smenu\" aria-label=\"";
pub const SECTIONS_NAV_LABEL: &str = "Settings sections";
pub const SECTIONS_NAV_LIST: &str = "\"><ul>";
pub const SECTIONS_NAV_CLOSE: &str = "</ul></nav><div class=\"sbody\">";
pub const SECTIONS_FRAME_CLOSE: &str = "</div></div>";
pub const SECTION_ITEM_OPEN: &str = "<li><a href=\"/settings/";
pub const SECTION_ITEM_CURRENT: &str = "\" aria-current=\"page\"><span class=\"sn\">";
pub const SECTION_ITEM_OTHER: &str = "\"><span class=\"sn\">";
pub const SECTION_ITEM_STATUS: &str = "</span><span class=\"ss\">";
pub const SECTION_ITEM_CLOSE: &str = "</span></a></li>";

/// The status lines of the menu: words and counts only, never a secret.
pub const STATUS_JOIN: &str = " · ";
pub const STATUS_DATA: &str = "Export · import · prices";
pub const STATUS_NO_ZONE: &str = "No time zone";
pub const STATUS_KEY_NOT_SET: &str = "No key";
pub const STATUS_KEY_SET: &str = "Key set";
pub const STATUS_KEY_REJECTED: &str = "Key rejected";
pub const STATUS_KEY_NO_CREDIT: &str = "No credit";
pub const STATUS_OUTLET_ON: &str = "Outlet on";
pub const STATUS_OUTLET_OFF: &str = "Outlet off";
pub const STATUS_NO_PASSWORD: &str = "No password";
pub const STATUS_PASSWORD: &str = "Password set";

/// `Volume 60 · Sleep 20 s`: the device section's rows as the page shows them.
pub fn status_device(summary: &SettingsSummary) -> String {
    format!(
        "Volume {}{STATUS_JOIN}Sleep {} s",
        summary.volume.percent(),
        summary.sleep.get() / 1000
    )
}

/// `2 networks · Europe/Berlin`.
pub fn status_wifi(summary: &SettingsSummary) -> String {
    let networks = match summary.networks {
        0 => "No network".to_owned(),
        1 => "1 network".to_owned(),
        n => format!("{n} networks"),
    };
    match summary.zone {
        Some(zone) => format!("{networks}{STATUS_JOIN}{zone}"),
        None => format!("{networks}{STATUS_JOIN}{STATUS_NO_ZONE}"),
    }
}

/// `Key set · transcribe on · organise off`.
pub fn status_transcription(summary: &SettingsSummary) -> String {
    let key = match summary.key {
        KeyState::NotSet => STATUS_KEY_NOT_SET,
        KeyState::Set => STATUS_KEY_SET,
        KeyState::Rejected => STATUS_KEY_REJECTED,
        KeyState::NoCredit => STATUS_KEY_NO_CREDIT,
    };
    let word = |on: bool| if on { "on" } else { "off" };
    format!(
        "{key}{STATUS_JOIN}Transcribe {}{STATUS_JOIN}Organise {}",
        word(summary.transcribe),
        word(summary.organise)
    )
}

pub fn status_outlet(summary: &SettingsSummary) -> &'static str {
    if summary.outlet {
        STATUS_OUTLET_ON
    } else {
        STATUS_OUTLET_OFF
    }
}

/// `Password set · 1 token`; without a password there are no tokens to count.
pub fn status_access(summary: &SettingsSummary) -> String {
    if !summary.password {
        return STATUS_NO_PASSWORD.to_owned();
    }
    match summary.tokens {
        0 => format!("{STATUS_PASSWORD}{STATUS_JOIN}No tokens"),
        1 => format!("{STATUS_PASSWORD}{STATUS_JOIN}1 token"),
        n => format!("{STATUS_PASSWORD}{STATUS_JOIN}{n} tokens"),
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The list of the sections as links: a column
//! beside the section on a wide screen, a list above it on a narrow one (`more.css`, below 860 px);
//! the current one is `aria-current`, each entry has its status line from one `SettingsSummary`.
//! Without scripts this is how a section is reached.

use super::SettingsSection;
use crate::backend::SettingsSummary;
use crate::html::Html;
use crate::pages::strings;

/// The menu, then the opening of the box the section goes in; [`close`] ends both.
pub(super) fn open(main: &mut Html, current: SettingsSection, summary: &SettingsSummary) {
    main.raw(strings::SECTIONS_FRAME_OPEN)
        .raw(strings::SECTIONS_NAV_OPEN)
        .text(strings::SECTIONS_NAV_LABEL)
        .raw(strings::SECTIONS_NAV_LIST);
    for section in SettingsSection::ALL {
        main.raw(strings::SECTION_ITEM_OPEN)
            .raw(section.key())
            .raw(if section == current {
                strings::SECTION_ITEM_CURRENT
            } else {
                strings::SECTION_ITEM_OTHER
            })
            .text(section.title());
        if let Some(status) = status_of(section, summary) {
            main.raw(strings::SECTION_ITEM_STATUS).text(&status);
        }
        main.raw(strings::SECTION_ITEM_CLOSE);
    }
    main.raw(strings::SECTIONS_NAV_CLOSE);
}

pub(super) fn close(main: &mut Html) {
    main.raw(strings::SECTIONS_FRAME_CLOSE);
}

/// The line beside a section's name; Card, Updates and Advanced have none (the page reads their state only in that section).
fn status_of(section: SettingsSection, summary: &SettingsSummary) -> Option<String> {
    match section {
        SettingsSection::Device => Some(strings::status_device(summary)),
        SettingsSection::Wifi => Some(strings::status_wifi(summary)),
        SettingsSection::Transcription => Some(strings::status_transcription(summary)),
        SettingsSection::Connections => Some(strings::status_outlet(summary).to_owned()),
        SettingsSection::Access => Some(strings::status_access(summary)),
        SettingsSection::Data => Some(strings::STATUS_DATA.to_owned()),
        SettingsSection::Card | SettingsSection::Update | SettingsSection::Advanced => None,
    }
}

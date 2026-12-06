// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The settings' sections and their addresses: `/settings/<key>`,
//! with `/settings` the Device section; the names and keys are `strings::SECTIONS`.

use crate::pages::strings::SECTIONS;

/// One section of the settings page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Device,
    Wifi,
    Transcription,
    Connections,
    Access,
    Data,
    /// Card encryption.
    Card,
    /// The firmware update.
    Update,
    Advanced,
}

impl SettingsSection {
    /// In the order of the menu and of `strings::SECTIONS`.
    pub const ALL: [SettingsSection; 9] = [
        SettingsSection::Device,
        SettingsSection::Wifi,
        SettingsSection::Transcription,
        SettingsSection::Connections,
        SettingsSection::Access,
        SettingsSection::Data,
        SettingsSection::Card,
        SettingsSection::Update,
        SettingsSection::Advanced,
    ];

    /// The address key: `/settings/<key>`.
    pub fn key(self) -> &'static str {
        SECTIONS[self as usize].0
    }

    pub fn title(self) -> &'static str {
        SECTIONS[self as usize].1
    }

    /// The section a key names; anything else is none.
    pub fn from_key(key: &str) -> Option<SettingsSection> {
        SettingsSection::ALL
            .into_iter()
            .find(|section| section.key() == key)
    }
}

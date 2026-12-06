// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Settings rows `UPDATE ›` and `ABOUT ›`: the top level with `UPDATE ›` after `WEB UI` (the
//! running version, an offered one on an ink chip, the cursor on it at both rails) and `ABOUT ›` last, then the `ABOUT` card's
//! pages: the device open, locked, partly locked and unread, the trusted keys of an open device (the project's and the backup's
//! real digests and an owner's), a locked chip's slots named, inverted twins. The `UPDATE` card is `gallery/update.rs`'s.

use nota_core::about::{trusted_keys, AboutFacts, KeyName};
use nota_core::chip::{ChipState, Fuses, KeyBlock, PURPOSE_DIGEST0};
use nota_core::nav::Rail;
use nota_core::params::UpdateChannel;
use nota_core::update::shown::{Offer, Source, UpdateShown};
use nota_core::update::version::Version;
use nota_core::view::{AboutView, SettingKey, SettingState, SettingsLevel};
use nota_core::Theme;
use nota_sim::world::about_facts;
use nota_ui::screens::about::about;
use nota_ui::screens::settings::settings;
use nota_ui::EN;

use super::battery;
use super::settings::{state, top};
use crate::Fixture;

/// The owner's key of the fixtures (made up: a digest is public data).
const OWNER: [u8; 32] = [
    0xE1, 0xD2, 0x7B, 0x44, 0x91, 0xC0, 0x3F, 0x2A, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0,
];
/// A further key in a locked chip's eFuse that is no built-in one (made up).
const OTHER: [u8; 32] = [
    0x05, 0xB9, 0x6E, 0x12, 0xA4, 0x77, 0xC3, 0x08, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0,
];

fn update(offered: bool) -> UpdateShown {
    UpdateShown {
        running: Version::new(0, 1, 0),
        channel: UpdateChannel::Stable,
        look: None,
        result: None,
        offer: offered.then(|| Offer {
            version: Version::new(0, 2, 0),
            source: Source::CardFile,
        }),
    }
}

fn with_rows(offered: bool) -> SettingState {
    SettingState {
        update: Some(update(offered)),
        about: true,
        ..state()
    }
}

fn row(state: &SettingState, key: SettingKey) -> usize {
    state
        .rows(SettingsLevel::Top)
        .iter()
        .position(|r| r.key == key)
        .unwrap_or(0)
}

/// The built-in keys of a product build, by name.
fn built_in() -> Vec<(KeyName, [u8; 32])> {
    about_facts()
        .keys
        .iter()
        .map(|k| (k.name, k.digest))
        .collect()
}

fn open_with_owner() -> AboutFacts {
    let facts = about_facts();
    AboutFacts {
        keys: trusted_keys(facts.chip.as_ref(), &built_in(), Some(OWNER)),
        updater: Some(1),
        ..facts
    }
}

fn chip(fuses: Fuses) -> AboutFacts {
    let chip = ChipState::from_fuses(&fuses);
    AboutFacts {
        keys: trusted_keys(Some(&chip), &built_in(), None),
        chip: Some(chip),
        ..open_with_owner()
    }
}

/// Secure boot, flash encryption, JTAG off and the secure download mode: the project's key in slot 0, an owner's in slot 1 and
/// another in slot 2.
fn locked() -> AboutFacts {
    let mut fuses = Fuses {
        secure_boot_en: true,
        spi_boot_crypt_cnt: 1,
        dis_pad_jtag: true,
        dis_usb_jtag: true,
        enable_security_download: true,
        ..Fuses::default()
    };
    let project = built_in().first().map(|(_, d)| *d);
    for (n, digest) in [project, Some(OWNER), Some(OTHER)].into_iter().enumerate() {
        fuses.key_blocks[n] = KeyBlock {
            purpose: PURPOSE_DIGEST0 + n as u8,
            digest,
        };
    }
    chip(fuses)
}

/// Secure boot on and nothing else: a lock-down that was not finished.
fn partial() -> AboutFacts {
    let mut fuses = Fuses {
        secure_boot_en: true,
        ..Fuses::default()
    };
    fuses.key_blocks[0] = KeyBlock {
        purpose: PURPOSE_DIGEST0,
        digest: built_in().first().map(|(_, d)| *d),
    };
    chip(fuses)
}

fn card(facts: AboutFacts, page: usize) -> AboutView {
    AboutView {
        facts,
        page,
        battery: battery(82),
        rail: Rail::Slim,
        glyph: Default::default(),
    }
}

pub fn fixtures() -> Vec<Fixture> {
    let mut list = Vec::new();
    let running = with_rows(false);
    let offered = with_rows(true);
    let update_row = row(&running, SettingKey::Update);
    let about_row = row(&running, SettingKey::About);
    for (name, state, cursor, rail, theme) in [
        (
            "settings_update",
            &running,
            0,
            Rail::Expanded,
            Theme::NORMAL,
        ),
        (
            "settings_update_cursor",
            &running,
            update_row,
            Rail::Expanded,
            Theme::NORMAL,
        ),
        (
            "settings_update_offered",
            &offered,
            0,
            Rail::Expanded,
            Theme::NORMAL,
        ),
        (
            "settings_update_offered_cursor",
            &offered,
            update_row,
            Rail::Expanded,
            Theme::NORMAL,
        ),
        (
            "settings_update_offered_slim",
            &offered,
            update_row,
            Rail::Slim,
            Theme::NORMAL,
        ),
        (
            "settings_update_offered_inverted",
            &offered,
            0,
            Rail::Expanded,
            Theme::INVERTED,
        ),
        (
            "settings_about",
            &running,
            about_row,
            Rail::Expanded,
            Theme::NORMAL,
        ),
    ] {
        let scene = settings(&top(state, cursor, rail), &EN);
        list.push(Fixture::themed(name, scene, theme));
    }
    let unread = AboutFacts {
        chip: None,
        ..open_with_owner()
    };
    let no_updater = AboutFacts {
        updater: None,
        ..about_facts()
    };
    for (name, view, theme) in [
        ("about_device", card(open_with_owner(), 0), Theme::NORMAL),
        (
            "about_device_inverted",
            card(open_with_owner(), 0),
            Theme::INVERTED,
        ),
        (
            "about_device_no_updater",
            card(no_updater, 0),
            Theme::NORMAL,
        ),
        ("about_device_locked", card(locked(), 0), Theme::NORMAL),
        ("about_device_partial", card(partial(), 0), Theme::NORMAL),
        ("about_device_unread", card(unread, 0), Theme::NORMAL),
        ("about_keys", card(open_with_owner(), 1), Theme::NORMAL),
        (
            "about_keys_inverted",
            card(open_with_owner(), 1),
            Theme::INVERTED,
        ),
        ("about_keys_two", card(about_facts(), 1), Theme::NORMAL),
        ("about_keys_locked", card(locked(), 1), Theme::NORMAL),
        ("about_keys_partial", card(partial(), 1), Theme::NORMAL),
    ] {
        list.push(Fixture::themed(name, about(&view, &EN), theme));
    }
    list
}

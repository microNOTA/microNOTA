// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Settings: the cursor on each row of each level of the tree, every
//! `WIFI` and `WEB UI` state (joined with a 32-byte name and the longest address, the hotspot,
//! joining, nothing saved), the other values of each setting, `ADVANCED ›` shown, inverted and
//! the slim rail. The look of the levels is provisional.

use std::net::Ipv4Addr;

use nota_core::nav::{Rail, RailMode, Shortcut};
use nota_core::params::{P_EVT_LEN_STEPS, P_MORNING_STEPS, P_SSID_MAX};
use nota_core::settings::{DrawMode, KeyState, Reminders, Ssid, UiSettings, ZoneName};
use nota_core::view::{
    SettingState, SettingsLevel, SettingsView, WebUi, WifiState, FIRMWARE_VERSION,
};
use nota_core::{Millis, Theme, VolumeLevel};
use nota_ui::screens::settings::settings;
use nota_ui::EN;

use nota_core::transcribe::session::GlyphState;

use super::{battery, tx};
use crate::{need, Fallible, Fixture};

pub(super) fn state() -> SettingState {
    SettingState::new(WifiState::Off { saved: 2 }, WebUi::Off)
}

pub(super) fn view(
    state: &SettingState,
    level: SettingsLevel,
    cursor: usize,
    rail: Rail,
) -> SettingsView {
    SettingsView {
        level,
        rows: state.rows(level),
        cursor,
        fw: FIRMWARE_VERSION,
        battery: battery(82),
        rail,
        glyph: Default::default(),
    }
}

pub(super) fn top(state: &SettingState, cursor: usize, rail: Rail) -> SettingsView {
    view(state, SettingsLevel::Top, cursor, rail)
}

fn joined(name: &str) -> Fallible<WifiState> {
    Ok(WifiState::Joined(need(
        Ssid::parse(name).ok(),
        "network name",
    )?))
}

/// The fixture names of the rows of each level, in the order of the rows.
const ROWS: [(SettingsLevel, &[&str]); 6] = [
    (
        SettingsLevel::Top,
        &[
            "settings",
            "settings_zone",
            "settings_web",
            "settings_volume",
            "settings_sleep",
            "settings_transcribe",
            "settings_organise",
            "settings_reminders",
            "settings_costs",
            "settings_bat_saver",
            "settings_defaults_row",
            "settings_display_row",
            "settings_buttons_row",
            "settings_tutorial",
            "settings_advanced",
            "settings_reset_row",
        ],
    ),
    (
        SettingsLevel::Defaults,
        &["settings_event_len", "settings_morning"],
    ),
    (
        SettingsLevel::Display,
        &["settings_display", "settings_rail", "settings_refresh"],
    ),
    (
        SettingsLevel::Buttons,
        &[
            "settings_buttons",
            "settings_shortcut_a",
            "settings_shortcut_b",
        ],
    ),
    (
        SettingsLevel::Advanced,
        &["settings_api_key", "settings_draw_mode"],
    ),
    (
        SettingsLevel::Reset,
        &["settings_reset", "settings_reset_all"],
    ),
];

pub fn fixtures() -> Fallible<Vec<Fixture>> {
    let mut list: Vec<(String, SettingsView, Theme)> = Vec::new();
    for (level, names) in ROWS {
        for (cursor, name) in names.iter().enumerate() {
            let view = view(&state(), level, cursor, Rail::Expanded);
            list.push((name.to_string(), view, Theme::NORMAL));
        }
    }
    // a chip that is not open: `RESET ›` without `USB FLASH`
    let closed = SettingState {
        chip_closed: true,
        ..state()
    };
    list.push((
        "settings_reset_closed".to_string(),
        view(&closed, SettingsLevel::Reset, 2, Rail::Expanded),
        Theme::NORMAL,
    ));
    let mut counted = top(&state(), 0, Rail::Expanded);
    counted.glyph = tx(GlyphState::Working, 5);
    list.push(("settings_tx_working".to_string(), counted, Theme::NORMAL));
    let longest_name: String = "Fritz!Box 7590 Guest Wing West 5G"
        .chars()
        .take(P_SSID_MAX)
        .collect();
    let with = |wifi: WifiState, web: WebUi| SettingState {
        wifi,
        web,
        ..state()
    };
    let advanced = SettingState {
        ui: UiSettings {
            advanced: true,
            ..UiSettings::DEFAULT
        },
        ..state()
    };
    let other = SettingState {
        volume: VolumeLevel::new(0).unwrap_or_default(),
        ui: UiSettings {
            hold: Millis::new(800),
            sleep: Millis::from_secs(60),
            invert: true,
            rail: RailMode::Slim,
            shortcuts: [Shortcut::Memos, Shortcut::Off],
            tutorial_seen: true,
            refresh: 30,
            advanced: true,
            event_len: P_EVT_LEN_STEPS[0],
            morning: P_MORNING_STEPS[0],
            reminders: Reminders::Off,
            battery_saver: false,
            draw: DrawMode::SuperFast,
        },
        transcribe: true,
        ..state()
    };
    let drawn = |draw| SettingState {
        ui: UiSettings {
            draw,
            ..UiSettings::DEFAULT
        },
        ..state()
    };
    let key = |key| SettingState {
        transcribe: true,
        key,
        ..state()
    };
    let states = [
        (
            "settings_web_on",
            with(
                joined("HomeNet")?,
                WebUi::On(Ipv4Addr::new(192, 168, 1, 37)),
            ),
            SettingsLevel::Top,
            1,
            Rail::Expanded,
        ),
        (
            "settings_longest",
            with(
                joined(&longest_name)?,
                WebUi::On(Ipv4Addr::new(192, 168, 100, 200)),
            ),
            SettingsLevel::Top,
            0,
            Rail::Expanded,
        ),
        (
            "settings_longest_slim",
            with(
                joined(&longest_name)?,
                WebUi::On(Ipv4Addr::new(192, 168, 100, 200)),
            ),
            SettingsLevel::Top,
            1,
            Rail::Slim,
        ),
        (
            "settings_hotspot",
            with(WifiState::Hotspot, WebUi::On(Ipv4Addr::new(192, 168, 4, 1))),
            SettingsLevel::Top,
            1,
            Rail::Expanded,
        ),
        (
            "settings_joining",
            with(WifiState::Joining, WebUi::Starting),
            SettingsLevel::Top,
            1,
            Rail::Expanded,
        ),
        (
            "settings_zone_saved",
            SettingState {
                zone: ZoneName::parse("Europe/Berlin").ok(),
                ..state()
            },
            SettingsLevel::Top,
            1,
            Rail::Expanded,
        ),
        (
            "settings_not_set_up",
            with(WifiState::Off { saved: 0 }, WebUi::Off),
            SettingsLevel::Top,
            1,
            Rail::Expanded,
        ),
        (
            "settings_advanced_on",
            advanced.clone(),
            SettingsLevel::Top,
            13,
            Rail::Expanded,
        ),
        (
            "settings_advanced_row",
            advanced,
            SettingsLevel::Top,
            14,
            Rail::Expanded,
        ),
        (
            "settings_other_values",
            other.clone(),
            SettingsLevel::Top,
            2,
            Rail::Expanded,
        ),
        (
            "settings_other_values_page_two",
            other.clone(),
            SettingsLevel::Top,
            12,
            Rail::Expanded,
        ),
        (
            "settings_other_values_defaults",
            other.clone(),
            SettingsLevel::Defaults,
            1,
            Rail::Expanded,
        ),
        (
            "settings_other_values_display",
            other.clone(),
            SettingsLevel::Display,
            2,
            Rail::Expanded,
        ),
        (
            "settings_other_values_buttons",
            other,
            SettingsLevel::Buttons,
            1,
            Rail::Expanded,
        ),
        ("settings_slim", state(), SettingsLevel::Top, 3, Rail::Slim),
        (
            "settings_slim_page_two",
            state(),
            SettingsLevel::Top,
            14,
            Rail::Slim,
        ),
        (
            "settings_display_slim",
            state(),
            SettingsLevel::Display,
            0,
            Rail::Slim,
        ),
        (
            "settings_draw_fast",
            drawn(DrawMode::Fast),
            SettingsLevel::Advanced,
            1,
            Rail::Expanded,
        ),
        (
            "settings_draw_super_fast",
            drawn(DrawMode::SuperFast),
            SettingsLevel::Advanced,
            1,
            Rail::Expanded,
        ),
        (
            "settings_draw_super_fast_slim",
            drawn(DrawMode::SuperFast),
            SettingsLevel::Advanced,
            1,
            Rail::Slim,
        ),
        (
            "settings_tx_on",
            key(KeyState::Set),
            SettingsLevel::Top,
            5,
            Rail::Expanded,
        ),
        (
            "settings_tx_key_set",
            key(KeyState::Set),
            SettingsLevel::Advanced,
            0,
            Rail::Expanded,
        ),
        (
            "settings_tx_key_rejected",
            key(KeyState::Rejected),
            SettingsLevel::Advanced,
            0,
            Rail::Expanded,
        ),
        (
            "settings_tx_key_no_credit",
            key(KeyState::NoCredit),
            SettingsLevel::Advanced,
            0,
            Rail::Slim,
        ),
    ];
    list.extend(states.map(|(name, state, level, cursor, rail)| {
        (
            name.to_string(),
            view(&state, level, cursor, rail),
            Theme::NORMAL,
        )
    }));
    for (name, level, cursor) in [
        ("settings_inverted", SettingsLevel::Top, 0),
        ("settings_organise_inverted", SettingsLevel::Top, 6),
        ("settings_display_inverted", SettingsLevel::Display, 0),
    ] {
        let view = view(&state(), level, cursor, Rail::Expanded);
        list.push((name.to_string(), view, Theme::INVERTED));
    }
    Ok(list
        .into_iter()
        .map(|(name, view, theme)| Fixture::themed(&name, settings(&view, &EN), theme))
        .collect())
}

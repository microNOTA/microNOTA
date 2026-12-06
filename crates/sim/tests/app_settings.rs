// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The Settings screen end to end in virtual time: a B long sets a row's next value at once, the flash write
//! follows `K_SETTINGS_SETTLE` after the last press, and the values survive a reboot. Settings is a tree: B long
//! opens a sub-menu, A long returns to its row.

mod common;

use common::*;
use nota_core::app::{AudioCmd, Effect, Screen};
use nota_core::params::{
    K_SETTINGS_SETTLE, P_EVT_LEN_STEPS, P_HOLD, P_MORNING_STEPS, P_SLEEP_LIST, P_SLEEP_STEPS,
};
use nota_core::settings::{DrawMode, Reminders, SettingsChange, StoredUiValues, UiSettings};
use nota_core::view::{SettingKey, SettingValue, SettingsLevel, ViewModel};
use nota_core::{Button, Millis, VolumeLevel};
use nota_sim::{ms, World};
use nota_storage::Persistence;

const VOLUME: usize = 3;
const SLEEP: usize = 4;
const TRANSCRIBE: usize = 5;
const REMINDERS: usize = 9;
const BAT_SAVER: usize = 10;
const DEFAULTS: usize = 11;
const DISPLAY: usize = 12;
const BUTTONS: usize = 13;
/// After `LOCK` (row 15), which the sim tells the application.
const ADVANCED: usize = 16;

/// A device on Home with Settings open (the long chord) and the cursor on `row`.
fn settings_at(row: usize) -> World {
    let mut world = device(true, true);
    chord_long(&mut world);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    // clear of the rail's collapse
    world.run_for(ms(4_000));
    for _ in 0..row {
        short(&mut world, Button::B);
    }
    assert_eq!(world.app.path().current().cursor, row);
    world
}

/// B long: the next value of the row under the cursor, at `P_HOLD`; released 200 ms later, and
/// the time to its release.
fn set(world: &mut World) {
    world.press(Button::B, ms(P_HOLD.get() + 200));
    world.run_for(ms(P_HOLD.get() + 250));
}

fn row(world: &World, key: SettingKey) -> SettingValue {
    match last_frame(world) {
        ViewModel::Settings(view) => view
            .rows
            .into_iter()
            .find(|r| r.key == key)
            .map(|r| r.value)
            .expect("the row"),
        other => panic!("expected Settings, got {other:?}"),
    }
}

fn writes(world: &World) -> Vec<(Millis, SettingsChange)> {
    world
        .effects
        .entries_snapshot()
        .into_iter()
        .filter_map(|e| match e.item {
            Effect::PersistSettings(change) => Some((e.at, change)),
            _ => None,
        })
        .collect()
}

#[test]
fn the_volume_reaches_the_audio_thread_at_once_and_the_flash_a_second_later() {
    let mut world = settings_at(VOLUME);
    let next = VolumeLevel::DEFAULT.next();
    let pressed = world.now();
    set(&mut world);
    world.run_for(ms(300));
    let audio = world
        .effects
        .entries_snapshot()
        .into_iter()
        .find(|e| e.item == Effect::Audio(AudioCmd::SetVolume(next)))
        .expect("SetVolume");
    assert!(
        audio.at.saturating_since(pressed) <= ms(P_HOLD.get() + 50),
        "at once, at the hold time"
    );
    assert_eq!(row(&world, SettingKey::Volume), SettingValue::Volume(next));
    assert_eq!(world.settings.stored_volume(), None, "not yet in the flash");
    assert!(writes(&world).is_empty());

    world.run_for(K_SETTINGS_SETTLE);
    assert_eq!(world.settings.stored_volume(), Some(next.index()));
    let written = writes(&world);
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].1, SettingsChange::Volume(next));
    let delay = written[0].0.saturating_since(audio.at);
    assert!(
        (K_SETTINGS_SETTLE.get()..K_SETTINGS_SETTLE.get() + 100).contains(&delay.get()),
        "a second after the press: {delay:?}"
    );
}

#[test]
fn a_burst_of_presses_is_one_write_and_a_full_turn_is_none() {
    let mut world = settings_at(SLEEP);
    for _ in 0..3 {
        set(&mut world);
        world.run_for(ms(100));
    }
    world.run_for(ms(3_000));
    let written = writes(&world);
    assert_eq!(written.len(), 1, "{written:?}");
    let at = P_SLEEP_STEPS
        .iter()
        .position(|&s| s == P_SLEEP_LIST)
        .unwrap();
    let expected = P_SLEEP_STEPS[(at + 3) % P_SLEEP_STEPS.len()];
    assert_eq!(written[0].1, SettingsChange::Sleep(expected));

    // a full turn of the list ends where it began: nothing more to write
    for _ in 0..P_SLEEP_STEPS.len() {
        set(&mut world);
        world.run_for(ms(100));
    }
    world.run_for(ms(3_000));
    assert_eq!(writes(&world).len(), 1, "no second write");
}

#[test]
fn leaving_settings_writes_at_once_and_the_values_survive_a_reboot() {
    let mut world = settings_at(DISPLAY);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Settings(SettingsLevel::Display));
    // INVERT, the level's first row
    set(&mut world);
    world.run_for(ms(300));
    assert!(world.app.theme().invert);
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    assert_eq!(world.app.path().current().cursor, DISPLAY);
    short(&mut world, Button::B);
    assert_eq!(world.app.path().current().cursor, BUTTONS);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Settings(SettingsLevel::Buttons));
    // HOLD, the level's first row
    set(&mut world);
    world.run_for(ms(200));
    chord_short(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(writes(&world).len(), 2, "both, when the screen was left");
    assert_eq!(world.settings.stored_ui().invert, Some(1));

    let mut again = world.reboot(Persistence::Synced);
    again.start();
    again.run_for(ms(1_000));
    assert!(again.app.theme().invert, "the theme is back");
    assert_eq!(again.app.ui_settings().hold, world.app.ui_settings().hold);
    assert_ne!(again.app.ui_settings().hold, P_HOLD);
    assert!(
        writes(&again).is_empty(),
        "what was read is not written again"
    );
}

/// The row flips the setting at once, the flash holds it a second later, and it is the same value
/// after a reboot.
#[test]
fn transcribe_is_flipped_on_the_device_written_once_and_kept_over_a_reboot() {
    let mut world = settings_at(TRANSCRIBE);
    assert_eq!(
        row(&world, SettingKey::Transcribe),
        SettingValue::Toggle(false)
    );
    set(&mut world);
    world.run_for(ms(300));
    assert!(world.app.tx_config().transcribe);
    assert_eq!(
        row(&world, SettingKey::Transcribe),
        SettingValue::Toggle(true)
    );
    assert!(writes(&world).is_empty(), "not yet in the flash");
    world.run_for(K_SETTINGS_SETTLE);
    let written = writes(&world);
    assert_eq!(written.len(), 1, "{written:?}");
    assert_eq!(written[0].1, SettingsChange::Transcribe(true));
    world.run_for(ms(5_000));
    assert_eq!(writes(&world).len(), 1, "once");

    let mut again = world.reboot(Persistence::Synced);
    again.start();
    again.run_for(ms(1_000));
    assert!(again.app.tx_config().transcribe, "back after the reboot");
    assert!(
        writes(&again).is_empty(),
        "what was read is not written again"
    );
}

#[test]
fn a_stored_value_outside_its_list_shows_and_uses_the_default() {
    let world = device(true, true);
    world.settings.store_ui_raw(StoredUiValues {
        hold: Some(777),
        sleep: Some(7),
        invert: Some(2),
        rail: Some(9),
        shortcut_a: Some(9),
        shortcut_b: Some(99),
        tutorial: Some(1),
        refresh: Some(16),
        advanced: Some(7),
        event_len: Some(3),
        morning: Some(4),
        reminders: None,
        battery_saver: Some(2),
        draw: Some(3),
    });
    let mut again = world.reboot(Persistence::Synced);
    again.start();
    again.run_for(ms(1_000));
    let seen = UiSettings {
        tutorial_seen: true,
        ..UiSettings::DEFAULT
    };
    assert_eq!(again.app.ui_settings(), seen);
    assert!(!again.app.theme().invert);
    chord_long(&mut again);
    assert_eq!(
        row(&again, SettingKey::Sleep),
        SettingValue::Seconds(P_SLEEP_LIST)
    );
    for _ in 0..BUTTONS {
        short(&mut again, Button::B);
    }
    long(&mut again, Button::B);
    assert_eq!(row(&again, SettingKey::Hold), SettingValue::Millis(P_HOLD));
}

/// The two rows of `DEFAULTS ›` are written as list indices when Settings is left and read back at
/// the next boot (`app_defaults.rs` has the two memos).
#[test]
fn the_defaults_are_written_as_indices_and_survive_a_reboot() {
    let mut world = settings_at(DEFAULTS);
    long(&mut world, Button::B);
    assert_eq!(
        world.app.screen(),
        Screen::Settings(SettingsLevel::Defaults)
    );
    // EVENT LENGTH 1 h -> 2 h, MORNING 09:00 -> 10:00
    set(&mut world);
    short(&mut world, Button::B);
    set(&mut world);
    chord_short(&mut world);
    assert_eq!(world.settings.stored_ui().event_len, Some(2));
    assert_eq!(world.settings.stored_ui().morning, Some(3));
    assert_eq!(writes(&world).len(), 2);

    let mut again = world.reboot(Persistence::Synced);
    again.start();
    again.run_for(ms(1_000));
    assert_eq!(again.app.ui_settings().event_len, P_EVT_LEN_STEPS[2]);
    assert_eq!(again.app.ui_settings().morning, P_MORNING_STEPS[3]);
    assert!(writes(&again).is_empty(), "what was read is not written");
}

/// `REMINDERS` off is `rem` = 0 in the settings, written when Settings is left and read back at the
/// next boot.
#[test]
fn reminders_off_is_written_as_zero_and_survives_a_reboot() {
    let mut world = settings_at(REMINDERS);
    assert_eq!(world.settings.stored_ui().reminders, None, "absent is on");
    set(&mut world);
    assert_eq!(world.app.ui_settings().reminders, Reminders::Off);
    chord_short(&mut world);
    assert_eq!(world.settings.stored_ui().reminders, Some(0));
    assert_eq!(writes(&world).len(), 1);

    let mut again = world.reboot(Persistence::Synced);
    again.start();
    again.run_for(ms(1_000));
    assert_eq!(again.app.ui_settings().reminders, Reminders::Off);
    assert!(writes(&again).is_empty(), "what was read is not written");
}

/// `BAT SAVER` off is `bsav` = 0, written when Settings is left and read back at the next boot;
/// absent is on.
#[test]
fn bat_saver_off_is_written_as_zero_and_survives_a_reboot() {
    let mut world = settings_at(BAT_SAVER);
    assert_eq!(world.settings.stored_ui().battery_saver, None, "absent");
    assert_eq!(
        row(&world, SettingKey::BatterySaver),
        SettingValue::Toggle(true)
    );
    set(&mut world);
    assert!(!world.app.ui_settings().battery_saver);
    chord_short(&mut world);
    assert_eq!(world.settings.stored_ui().battery_saver, Some(0));
    assert_eq!(writes(&world).len(), 1);

    let mut again = world.reboot(Persistence::Synced);
    again.start();
    again.run_for(ms(1_000));
    assert!(!again.app.ui_settings().battery_saver);
    assert!(writes(&again).is_empty(), "what was read is not written");
}

/// `DRAW MODE` is `draw` in the settings (0 `NORMAL`, 1 `FAST`, 2 `SUPER FAST`; absent is
/// `NORMAL`), written when Settings is left and read back at the next boot; it lives in `ADVANCED
/// ›`, which the `ADVANCED` toggle shows.
#[test]
fn draw_mode_is_written_as_its_code_and_survives_a_reboot() {
    let mut world = settings_at(ADVANCED);
    assert_eq!(world.settings.stored_ui().draw, None, "absent");
    set(&mut world); // ADVANCED on
    short(&mut world, Button::B);
    long(&mut world, Button::B); // ADVANCED ›
    short(&mut world, Button::B); // DRAW MODE, below API KEY
    assert_eq!(
        row(&world, SettingKey::DrawMode),
        SettingValue::Draw(DrawMode::Normal)
    );
    set(&mut world);
    set(&mut world);
    assert_eq!(world.app.ui_settings().draw, DrawMode::SuperFast);
    assert_eq!(
        row(&world, SettingKey::DrawMode),
        SettingValue::Draw(DrawMode::SuperFast)
    );
    chord_short(&mut world);
    assert_eq!(world.settings.stored_ui().draw, Some(2));

    let mut again = world.reboot(Persistence::Synced);
    again.start();
    again.run_for(ms(1_000));
    assert_eq!(again.app.ui_settings().draw, DrawMode::SuperFast);
    assert!(writes(&again).is_empty(), "what was read is not written");
}

/// B long on a sub-menu opens its level with the header naming it, A long returns to `SETTINGS`
/// with the cursor on the row it came from.
#[test]
fn a_sub_menu_opens_its_level_and_back_returns_to_its_row() {
    let mut world = settings_at(DISPLAY);
    long(&mut world, Button::B);
    match last_frame(&world) {
        ViewModel::Settings(view) => {
            assert_eq!(view.level, SettingsLevel::Display);
            assert_eq!(view.cursor, 0);
        }
        other => panic!("expected Settings, got {other:?}"),
    }
    short(&mut world, Button::B);
    short(&mut world, Button::B);
    short(&mut world, Button::B);
    assert_eq!(world.app.path().current().cursor, 0, "three rows wrap");
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    match last_frame(&world) {
        ViewModel::Settings(view) => {
            assert_eq!(view.level, SettingsLevel::Top);
            assert_eq!(view.cursor, DISPLAY, "on the row it came from");
        }
        other => panic!("expected Settings, got {other:?}"),
    }
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Home);
}

#[test]
fn an_idle_settings_screen_sleeps_once_with_one_frame_for_the_whole_idle_time() {
    let mut world = settings_at(SLEEP);
    let frames = world.frames.len();
    world.run_for(ms(P_SLEEP_LIST.get() + 5_000));
    assert_eq!(world.app.screen(), Screen::Standby);
    assert_eq!(world.sleeps.len(), 1);
    // the rail collapsed before `settings_at` returned: only the Standby frame is new
    assert_eq!(world.frames.len() - frames, 1);
}

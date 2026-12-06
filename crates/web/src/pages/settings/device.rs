// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Device section: the rows the device draws in its Settings
//! (rows and words), a press stepping a row to its next value.

use nota_core::nav::RailMode;
use nota_core::params::{P_FULL_REFRESH_STEPS, P_HOLD_STEPS, P_SLEEP_STEPS};
use nota_core::settings::{SettingsChange, UiRow};
use nota_core::volume::VolumeLevel;

use super::rows::{next_of, setting_row, stepper_of, Drawing};
use crate::backend::SettingsView;
use crate::html::Html;
use crate::pages::strings;

/// The device's rows: one form per row, the value a submit button with the device's
/// drawing; the draw mode, read-only, is the Advanced section's.
pub(super) fn section(main: &mut Html, view: &SettingsView) {
    let ui = view.ui;
    main.raw("<section class=\"card\" id=\"device\"><h2>")
        .text(strings::DEVICE_TITLE)
        .raw("</h2><p class=\"note\">")
        .text(strings::DEVICE_NOTE)
        .raw("</p><div class=\"rows\">");
    let volume = view.volume;
    setting_row(
        main,
        strings::ROW_VOLUME,
        "<input type=\"hidden\" name=\"volume\" value=\"",
        &volume.next().percent().to_string(),
        &volume.percent().to_string(),
        Drawing::Stepper(volume.index() + 1, VolumeLevel::COUNT),
    );
    setting_row(
        main,
        strings::ROW_SLEEP,
        "<input type=\"hidden\" name=\"sleep\" value=\"",
        &(next_of(&ui, UiRow::Sleep).get() / 1000).to_string(),
        &strings::with_unit(ui.sleep.get() / 1000, strings::UNIT_S),
        stepper_of(P_SLEEP_STEPS, ui.sleep),
    );
    setting_row(
        main,
        strings::ROW_INVERT,
        "<input type=\"hidden\" name=\"invert\" value=\"",
        if ui.invert { "0" } else { "1" },
        if ui.invert {
            strings::VALUE_ON
        } else {
            strings::VALUE_OFF
        },
        Drawing::Toggle(ui.invert),
    );
    setting_row(
        main,
        strings::ROW_HOLD,
        "<input type=\"hidden\" name=\"hold\" value=\"",
        &next_of(&ui, UiRow::Hold).get().to_string(),
        &strings::with_unit(ui.hold.get(), strings::UNIT_MS),
        stepper_of(P_HOLD_STEPS, ui.hold),
    );
    setting_row(
        main,
        strings::ROW_REFRESH,
        "<input type=\"hidden\" name=\"refresh\" value=\"",
        &ui.with(&ui.step(UiRow::Refresh)).refresh.to_string(),
        &ui.refresh.to_string(),
        stepper_of(P_FULL_REFRESH_STEPS, ui.refresh),
    );
    let next_rail = ui.rail.next();
    setting_row(
        main,
        strings::ROW_RAIL,
        "<input type=\"hidden\" name=\"rail\" value=\"",
        &next_rail.code().to_string(),
        match ui.rail {
            RailMode::Auto => strings::VALUE_AUTO,
            RailMode::Slim => strings::VALUE_SLIM,
        },
        None,
    );
    for (row, key, field_open) in [
        (
            UiRow::ShortcutA,
            strings::ROW_SHORTCUT_A,
            "<input type=\"hidden\" name=\"a_short\" value=\"",
        ),
        (
            UiRow::ShortcutB,
            strings::ROW_SHORTCUT_B,
            "<input type=\"hidden\" name=\"b_short\" value=\"",
        ),
    ] {
        let (now, next) = match (row, ui.step(row)) {
            (UiRow::ShortcutA, SettingsChange::ShortcutA(next)) => (ui.shortcuts[0], next),
            (_, SettingsChange::ShortcutB(next)) => (ui.shortcuts[1], next),
            _ => continue,
        };
        setting_row(
            main,
            key,
            field_open,
            &next.code().to_string(),
            strings::shortcut_word(now),
            None,
        );
    }
    main.raw("</div></section>");
}

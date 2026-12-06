// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Settings screen: B long sets the next value of a row at once, the flash write follows
//! `K_SETTINGS_SETTLE` after the last press, and the page's change is applied the same way. Settings is a tree: B long opens a sub-menu, A long returns to its row.

use super::navigation::collect;
use super::*;
use crate::nav::Shortcut;
use crate::organise::dayparts::Defaults;
use crate::params::{
    K_SETTINGS_SETTLE, P_EVT_LEN_STEPS, P_HOLD, P_HOLD_STEPS, P_MORNING_STEPS, P_SLEEP_LIST,
    P_SLEEP_STEPS,
};
use crate::ports::SettingsError;
use crate::settings::tree::{self, SettingsLevel};
use crate::settings::{DrawMode, Reminders};
use crate::view::{SettingKey, SettingValue, ToastKind};
use crate::web::{Ticket, WebEvent, WebReply};

// the top level, `ADVANCED` off
const WIFI: usize = 0;
const ZONE: usize = 1;
const VOLUME: usize = 3;
const SLEEP: usize = 4;
const TRANSCRIBE: usize = 5;
const SENDING: usize = 6;
const ORGANISE: usize = 7;
/// `COSTS ›`, the card after `ORGANISE`.
const COSTS: usize = 8;
const REMINDERS: usize = 9;
const BAT_SAVER: usize = 10;
const DEFAULTS: usize = 11;
const DISPLAY: usize = 12;
const BUTTONS: usize = 13;
const TUTORIAL: usize = 14;
const ADVANCED: usize = 15;
/// `ADVANCED ›`, right below its toggle while it is on.
const ADVANCED_MENU: usize = 16;
/// `RESET ›` while `ADVANCED` is off.
const RESET_MENU: usize = 16;
// `DEFAULTS ›`
const EVENT_LEN: usize = 0;
const MORNING: usize = 1;
// `DISPLAY ›`
const INVERT: usize = 0;
const RAIL: usize = 1;
const REFRESH: usize = 2;
// `BUTTONS ›`
const HOLD: usize = 0;
const SHORTCUT_A: usize = 1;
// `ADVANCED ›`
const API_KEY: usize = 0;
const DRAW_MODE: usize = 1;

fn ms(n: u64) -> Millis {
    Millis::new(n)
}

/// Home with three recordings and the Settings screen open (the long chord) at 2 000 ms; the
/// cursor is on `WIFI`. The returned clock is the time the next step may start at.
fn settings() -> (Rig, u64) {
    let mut rig = Rig::with_list(3, 1_000);
    rig.chord_long(2_000);
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
    // past the rail's collapse, so that a press is the only reason for a frame
    rig.advance_to(6_000);
    (rig, 6_500)
}

/// Steps the cursor down to `row` with B short; returns the time after.
fn cursor_to(rig: &mut Rig, mut t: u64, row: usize) -> u64 {
    while rig.app.path().current().cursor != row {
        rig.short(Button::B, t);
        t += 600;
    }
    t
}

/// B long on the sub-menu row `row` of the level on show: its level is open, the cursor on its
/// first row; returns the time after.
fn open_menu(rig: &mut Rig, t: u64, row: usize) -> u64 {
    let t = cursor_to(rig, t, row);
    let Some(SettingKey::Menu(level)) = view_rows(rig).get(row).map(|r| r.0) else {
        panic!("row {row} is no sub-menu");
    };
    rig.long(Button::B, t);
    assert_eq!(rig.app.screen(), Screen::Settings(level));
    assert_eq!(rig.app.path().current().cursor, 0);
    // past the fresh rail's collapse, as `settings()`
    let t = rig.now.get() + 4_000;
    rig.advance_to(t);
    t + 500
}

/// `ADVANCED` on with B long at `t` (applied at once); returns the time after.
fn advanced_on(rig: &mut Rig, t: u64) -> u64 {
    let t = cursor_to(rig, t, ADVANCED);
    set(rig, t);
    assert!(rig.app.ui_settings().advanced);
    rig.now.get() + 600
}

fn level(rig: &Rig) -> SettingsLevel {
    match rig.app.view() {
        ViewModel::Settings(view) => view.level,
        other => panic!("expected Settings, got {other:?}"),
    }
}

fn view_rows(rig: &Rig) -> Vec<(SettingKey, SettingValue)> {
    match rig.app.view() {
        ViewModel::Settings(view) => view.rows.into_iter().map(|r| (r.key, r.value)).collect(),
        ViewModel::Toast { under, .. } => match *under {
            ViewModel::Settings(view) => view.rows.into_iter().map(|r| (r.key, r.value)).collect(),
            other => panic!("expected Settings under the toast, got {other:?}"),
        },
        other => panic!("expected Settings, got {other:?}"),
    }
}

fn written(fx: &[Effect]) -> Vec<SettingsChange> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::PersistSettings(change) => Some(change.clone()),
            _ => None,
        })
        .collect()
}

/// The executor answers a write in the same work step.
fn executor_writes(rig: &mut Rig, t: u64, fx: &[Effect]) {
    for _ in written(fx) {
        rig.send(t, Event::SettingsWritten(Ok(())));
    }
}

/// B long at `t`: the row's next value. It acts at `t + HOLD` (the current setting); released
/// 100 ms later.
fn set(rig: &mut Rig, t: u64) -> Vec<Effect> {
    let hold = rig.app.ui_settings().hold.get();
    rig.press(Button::B, t, t + hold + 100)
}

/// [`set`], with the writes of the following time (the settle) answered too.
fn set_answered(rig: &mut Rig, t: u64) -> Vec<Effect> {
    let fx = set(rig, t);
    let now = rig.now.get();
    executor_writes(rig, now, &fx);
    fx
}

/// When the write is due, as armed by the last change.
fn settle_at(rig: &Rig) -> u64 {
    rig.app
        .timers
        .get(Timer::SettingsSettle)
        .expect("a write is waiting")
        .get()
}

fn persists(rig: &Rig) -> Vec<SettingsChange> {
    written(&rig.effects)
}

// --- the rows -----------------------------------------------------------------------------------

#[test]
fn the_rows_follow_the_order_of_the_tree_and_the_cursor_walks_them_with_b() {
    let (mut rig, mut t) = settings();
    let keys: Vec<_> = view_rows(&rig).into_iter().map(|(k, _)| k).collect();
    assert_eq!(
        keys,
        tree::rows(
            SettingsLevel::Top,
            &UiSettings::DEFAULT,
            tree::Present::NONE
        )
    );
    assert_eq!(keys[DISPLAY], SettingKey::Menu(SettingsLevel::Display));
    assert_eq!(keys[RESET_MENU], SettingKey::Menu(SettingsLevel::Reset));
    for row in 1..keys.len() {
        rig.short(Button::B, t);
        t += 600;
        assert_eq!(rig.app.path().current().cursor, row);
    }
    rig.short(Button::B, t);
    assert_eq!(rig.app.path().current().cursor, 0, "the last row wraps");
}

#[test]
fn the_volume_steps_and_wraps_and_reaches_the_audio_thread_at_once() {
    let (mut rig, t) = settings();
    let t = cursor_to(&mut rig, t, VOLUME);
    assert_eq!(rig.app.volume(), VolumeLevel::DEFAULT);
    let mut level = VolumeLevel::DEFAULT;
    let mut t = t;
    for _ in 0..VolumeLevel::COUNT {
        level = level.next();
        let fx = set_answered(&mut rig, t);
        t += 600;
        assert_eq!(rig.app.volume(), level);
        assert!(
            has(&fx, &Effect::Audio(AudioCmd::SetVolume(level))),
            "{fx:?}"
        );
        assert_eq!(Rig::renders(&fx), 1, "one partial for the new value");
        assert!(written(&fx).is_empty(), "a press never writes: {fx:?}");
    }
    assert_eq!(level, VolumeLevel::DEFAULT, "five presses are a full turn");
    let shown = view_rows(&rig)[VOLUME].1.clone();
    assert_eq!(shown, SettingValue::Volume(VolumeLevel::DEFAULT));
}

#[test]
fn sleep_and_hold_step_through_their_lists_and_wrap() {
    let (mut rig, t) = settings();
    let t = cursor_to(&mut rig, t, SLEEP);
    let mut t = t;
    let start = rig.app.ui_settings().sleep;
    let at = P_SLEEP_STEPS.iter().position(|&s| s == start).unwrap();
    for k in 1..=P_SLEEP_STEPS.len() {
        set_answered(&mut rig, t);
        t += 1_500;
        assert_eq!(
            rig.app.ui_settings().sleep,
            P_SLEEP_STEPS[(at + k) % P_SLEEP_STEPS.len()]
        );
    }
    let t = open_menu(&mut rig, t, BUTTONS);
    let t = cursor_to(&mut rig, t, HOLD);
    let mut t = t;
    let at = P_HOLD_STEPS.iter().position(|&s| s == P_HOLD).unwrap();
    for k in 1..=P_HOLD_STEPS.len() {
        set_answered(&mut rig, t);
        t += 1_500;
        assert_eq!(
            rig.app.ui_settings().hold,
            P_HOLD_STEPS[(at + k) % P_HOLD_STEPS.len()]
        );
    }
    let rows = view_rows(&rig);
    assert_eq!(rows[HOLD].1, SettingValue::Millis(P_HOLD));
}

/// `EVENT LENGTH` steps 30 min, 1 h, 2 h and wraps, `MORNING` steps
/// 07:00 to 10:00; each is written once as its index when settled.
#[test]
fn the_defaults_rows_step_through_their_lists_and_wrap() {
    let (mut rig, t) = settings();
    let t = open_menu(&mut rig, t, DEFAULTS);
    assert_eq!(
        view_rows(&rig)[EVENT_LEN].1,
        SettingValue::EventLen(P_EVT_LEN_STEPS[1])
    );
    assert_eq!(
        view_rows(&rig)[MORNING].1,
        SettingValue::Morning(P_MORNING_STEPS[2])
    );
    let mut t = t;
    for expected in [2, 0, 1] {
        set_answered(&mut rig, t);
        t += 800;
        assert_eq!(rig.app.ui_settings().event_len, P_EVT_LEN_STEPS[expected]);
        assert_eq!(
            view_rows(&rig)[EVENT_LEN].1,
            SettingValue::EventLen(P_EVT_LEN_STEPS[expected])
        );
    }
    let mut t = cursor_to(&mut rig, t, MORNING);
    for expected in [3, 0, 1, 2] {
        set_answered(&mut rig, t);
        t += 800;
        assert_eq!(rig.app.ui_settings().morning, P_MORNING_STEPS[expected]);
    }
    assert!(
        persists(&rig).is_empty(),
        "both are back at the stored values"
    );
    set_answered(&mut rig, t);
    rig.advance_to(settle_at(&rig));
    assert_eq!(
        persists(&rig),
        [SettingsChange::Morning(P_MORNING_STEPS[3])]
    );
}

#[test]
fn the_defaults_reach_the_organiser_when_a_round_is_checked() {
    let mut ui = UiSettings::DEFAULT;
    ui.event_len = P_EVT_LEN_STEPS[2];
    ui.morning = P_MORNING_STEPS[0];
    let defaults = ui.defaults();
    assert_eq!(defaults.event_len, P_EVT_LEN_STEPS[2]);
    assert_eq!(defaults.morning, P_MORNING_STEPS[0]);
    assert_eq!(UiSettings::DEFAULT.defaults(), Defaults::default());
}

#[test]
fn invert_flips_the_theme_and_redraws_and_flips_back() {
    let (mut rig, t) = settings();
    let t = open_menu(&mut rig, t, DISPLAY);
    let t = cursor_to(&mut rig, t, INVERT);
    assert!(!rig.app.theme().invert);
    let fx = set_answered(&mut rig, t);
    assert!(rig.app.theme().invert);
    assert_eq!(Rig::renders(&fx), 1);
    assert_eq!(view_rows(&rig)[INVERT].1, SettingValue::Toggle(true));
    set_answered(&mut rig, t + 800);
    assert!(!rig.app.theme().invert);
}

#[test]
fn refresh_steps_80_50_30_and_wraps_and_is_written_once_when_settled() {
    let (mut rig, t) = settings();
    let t = open_menu(&mut rig, t, DISPLAY);
    let mut t = cursor_to(&mut rig, t, REFRESH);
    assert_eq!(view_rows(&rig)[REFRESH].1, SettingValue::Count(80));
    for expected in [50, 30, 80] {
        let fx = set(&mut rig, t);
        t += 800;
        assert_eq!(rig.app.ui_settings().refresh, expected);
        assert_eq!(Rig::renders(&fx), 1, "one partial for the new value");
        assert!(written(&fx).is_empty(), "a press never writes: {fx:?}");
        assert_eq!(view_rows(&rig)[REFRESH].1, SettingValue::Count(expected));
    }
    assert!(persists(&rig).is_empty(), "back at the stored 80: no write");
    set_answered(&mut rig, t);
    rig.advance_to(settle_at(&rig));
    assert_eq!(persists(&rig), [SettingsChange::Refresh(50)]);
}

#[test]
fn the_wifi_row_is_read_only_and_no_level_holds_a_placeholder() {
    let (mut rig, t) = settings();
    assert_eq!(rig.app.path().current().cursor, WIFI);
    let fx = rig.long(Button::B, t);
    assert!(fx.is_empty(), "B long is unlabelled on WIFI: {fx:?}");
    assert_eq!(rig.app.toast(), None);
    let ui = UiSettings {
        advanced: true,
        ..UiSettings::DEFAULT
    };
    for level in SettingsLevel::ALL {
        for key in tree::rows(level, &ui, tree::Present::ALL) {
            assert!(
                !format!("{key:?}").contains("Lang") && !format!("{key:?}").contains("Mic"),
                "{key:?}: LANG and MIC GAIN are gone"
            );
        }
    }
}

// --- the rows of transcription -------------------------------------

#[test]
fn transcribe_flips_at_once_and_is_written_once_when_it_settles() {
    let (mut rig, t) = settings();
    let t = cursor_to(&mut rig, t, TRANSCRIBE);
    assert!(!rig.app.tx_config().transcribe);
    let fx = set(&mut rig, t);
    assert!(rig.app.tx_config().transcribe, "applied at once");
    assert_eq!(Rig::renders(&fx), 1, "one partial for the new value");
    assert_eq!(view_rows(&rig)[TRANSCRIBE].1, SettingValue::Toggle(true));
    assert!(written(&fx).is_empty(), "a press never writes");
    assert!(persists(&rig).is_empty());
    set_answered(&mut rig, t + 800);
    assert!(!rig.app.tx_config().transcribe);
    assert!(
        persists(&rig).is_empty(),
        "back at the stored value: no write"
    );

    let t = t + 3_000;
    set(&mut rig, t);
    let settle = settle_at(&rig);
    let fx = collect(&mut rig, settle);
    assert_eq!(written(&fx), [SettingsChange::Transcribe(true)]);
    executor_writes(&mut rig, settle, &fx);
    rig.advance_to(settle + 10_000);
    assert_eq!(persists(&rig), [SettingsChange::Transcribe(true)], "once");
    rig.chord_short(settle + 11_000);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(
        persists(&rig),
        [SettingsChange::Transcribe(true)],
        "leaving the screen does not write it again"
    );
}

#[test]
fn the_api_key_row_says_it_is_set_on_the_page_and_changes_nothing() {
    let (mut rig, t) = settings();
    let t = advanced_on(&mut rig, t);
    let t = open_menu(&mut rig, t, ADVANCED_MENU);
    let t = cursor_to(&mut rig, t, API_KEY);
    assert_eq!(rig.app.settings_row_kind(), crate::nav::SettingsRow::Normal);
    let fx = set(&mut rig, t);
    assert_eq!(rig.app.toast(), Some(&ToastKind::SetOnThePage));
    assert!(Rig::renders(&fx) >= 1);
    assert!(written(&fx).is_empty());
    rig.advance_to(t + 20_000);
    assert_eq!(
        persists(&rig),
        [SettingsChange::Advanced(true)],
        "only the toggle that opened the way"
    );
    assert_eq!(rig.app.toast(), None, "the toast times out");
}

// --- the row of sending ----------------------------------------------------------

#[test]
fn sending_is_a_sub_menu_like_row_after_transcribe_that_opens_the_card() {
    let (mut rig, t) = settings();
    let rows = view_rows(&rig);
    assert_eq!(rows[SENDING], (SettingKey::Sending, SettingValue::Menu));
    assert_eq!(rows[TRANSCRIBE].0, SettingKey::Transcribe);
    let t = cursor_to(&mut rig, t, SENDING);
    assert_eq!(rig.app.labels().b[1], Some(crate::nav::Label::Open));
    rig.long(Button::B, t);
    assert_eq!(rig.app.screen(), Screen::Sending);
    assert_eq!(rig.app.path().current().screen, Screen::Sending);
}

// --- the row of costs ------------------------------------------------------------

#[test]
fn costs_is_a_card_row_right_after_organise_labelled_open() {
    let (mut rig, t) = settings();
    let rows = view_rows(&rig);
    assert_eq!(rows[ORGANISE].0, SettingKey::Organise);
    assert_eq!(rows[COSTS], (SettingKey::Costs, SettingValue::Menu));
    assert_eq!(rows[REMINDERS].0, SettingKey::Reminders);
    let t = cursor_to(&mut rig, t, COSTS);
    assert_eq!(rig.app.labels().b[1], Some(crate::nav::Label::Open));
    rig.long(Button::B, t);
    assert_eq!(rig.app.screen(), Screen::Costs);
    assert_eq!(rig.app.path().current().screen, Screen::Costs);
}

// --- the row of organising -----------------------------------------------------

#[test]
fn organise_is_a_real_row_after_the_transcription_rows_and_on_by_default() {
    let (rig, _) = settings();
    assert!(rig.app.organise());
    let rows = view_rows(&rig);
    assert_eq!(rows[ORGANISE].0, SettingKey::Organise);
    assert_eq!(rows[ORGANISE].1, SettingValue::Toggle(true));
    assert_eq!(rows[TRANSCRIBE].0, SettingKey::Transcribe);
}

#[test]
fn organise_flips_at_once_and_is_written_once_when_it_settles() {
    let (mut rig, t) = settings();
    let t = cursor_to(&mut rig, t, ORGANISE);
    let fx = set(&mut rig, t);
    assert!(!rig.app.organise(), "applied at once");
    assert_eq!(Rig::renders(&fx), 1, "one partial for the new value");
    assert_eq!(view_rows(&rig)[ORGANISE].1, SettingValue::Toggle(false));
    assert!(written(&fx).is_empty(), "a press never writes");
    set_answered(&mut rig, t + 800);
    assert!(rig.app.organise());
    assert!(
        persists(&rig).is_empty(),
        "back at the stored value: no write"
    );

    let t = t + 3_000;
    set(&mut rig, t);
    let settle = settle_at(&rig);
    let fx = collect(&mut rig, settle);
    assert_eq!(written(&fx), [SettingsChange::Organise(false)]);
    executor_writes(&mut rig, settle, &fx);
    rig.advance_to(settle + 10_000);
    assert_eq!(persists(&rig), [SettingsChange::Organise(false)], "once");
}

#[test]
fn the_stored_organise_value_at_boot_is_what_the_row_shows_and_what_counts_as_saved() {
    let mut rig = Rig::new(boot());
    rig.app.set_organise(false);
    rig.start(0);
    rig.store(400, StoreEvent::ListLoaded { ids: Vec::new() });
    assert!(!rig.app.organise());
    rig.chord_long(2_000);
    rig.advance_to(6_000);
    assert_eq!(view_rows(&rig)[ORGANISE].1, SettingValue::Toggle(false));
    let t = cursor_to(&mut rig, 6_500, ORGANISE);
    set(&mut rig, t);
    assert!(rig.app.organise());
    let settle = settle_at(&rig);
    let fx = collect(&mut rig, settle);
    assert_eq!(written(&fx), [SettingsChange::Organise(true)]);
}

#[test]
fn the_pages_organise_change_is_applied_once_written() {
    let (mut rig, t) = settings();
    let ticket = Ticket::new(7);
    let fx = rig.send(
        t,
        Event::Web(WebEvent::Settings {
            ticket,
            change: SettingsChange::Organise(false),
        }),
    );
    assert_eq!(written(&fx), [SettingsChange::Organise(false)]);
    assert!(rig.app.organise(), "not before it is written");
    let fx = rig.send(t + 10, Event::SettingsWritten(Ok(())));
    assert!(fx.contains(&Effect::WebReply(ticket, WebReply::Saved)));
    assert!(!rig.app.organise());
    assert_eq!(view_rows(&rig)[ORGANISE].1, SettingValue::Toggle(false));
    rig.advance_to(t + 20_000);
    assert_eq!(
        persists(&rig),
        [SettingsChange::Organise(false)],
        "no second write"
    );
}

#[test]
fn the_pages_setup_done_mark_is_written_and_answered_and_changes_nothing_else() {
    let (mut rig, t) = settings();
    let before = view_rows(&rig);
    for (written_ok, reply) in [
        (Ok(()), WebReply::Saved),
        (Err(SettingsError::Storage), WebReply::Failed),
    ] {
        let ticket = Ticket::new(9);
        let fx = rig.send(
            t,
            Event::Web(WebEvent::Settings {
                ticket,
                change: SettingsChange::SetupDone,
            }),
        );
        assert_eq!(written(&fx), [SettingsChange::SetupDone]);
        let fx = rig.send(t + 10, Event::SettingsWritten(written_ok));
        assert!(fx.contains(&Effect::WebReply(ticket, reply)));
    }
    assert_eq!(view_rows(&rig), before, "no row moves");
    rig.advance_to(t + 20_000);
    assert!(
        persists(&rig)
            .iter()
            .all(|c| *c == SettingsChange::SetupDone),
        "only the two writes the page asked for"
    );
}

// --- the row of reminders -------------------------------------------

#[test]
fn reminders_is_a_real_row_after_organise_and_on_by_default() {
    let (rig, _) = settings();
    let rows = view_rows(&rig);
    assert_eq!(rows[REMINDERS].0, SettingKey::Reminders);
    assert_eq!(rows[REMINDERS].1, SettingValue::Toggle(true));
    assert_eq!(rows[ORGANISE].0, SettingKey::Organise);
    assert_eq!(rows[DEFAULTS].0, SettingKey::Menu(SettingsLevel::Defaults));
    assert_eq!(rig.app.ui_settings().reminders, Reminders::Always);
}

#[test]
fn reminders_off_is_written_as_off_and_on_again_as_the_moment_it_was_turned_on() {
    let (mut rig, t) = settings();
    rig.app.set_utc(Some(UnixSecs::new(1_793_102_400)));
    let t = cursor_to(&mut rig, t, REMINDERS);
    let fx = set(&mut rig, t);
    assert_eq!(rig.app.ui_settings().reminders, Reminders::Off, "at once");
    assert_eq!(Rig::renders(&fx), 1, "one partial for the new value");
    assert_eq!(view_rows(&rig)[REMINDERS].1, SettingValue::Toggle(false));
    assert!(written(&fx).is_empty(), "a press never writes");
    let settle = settle_at(&rig);
    let fx = collect(&mut rig, settle);
    assert_eq!(written(&fx), [SettingsChange::Reminders(Reminders::Off)]);
    executor_writes(&mut rig, settle, &fx);

    let t = settle + 3_000;
    set(&mut rig, t);
    let Reminders::Since(since) = rig.app.ui_settings().reminders else {
        panic!("on since now: {:?}", rig.app.ui_settings().reminders);
    };
    assert!(
        since.get() > 1_793_102_400,
        "the app's clock at the press: {since:?}"
    );
    assert_eq!(view_rows(&rig)[REMINDERS].1, SettingValue::Toggle(true));
    let settle = settle_at(&rig);
    let fx = collect(&mut rig, settle);
    assert_eq!(
        written(&fx),
        [SettingsChange::Reminders(Reminders::Since(since))],
        "`rem = now`"
    );
}

#[test]
fn the_stored_reminders_value_at_boot_is_what_the_row_shows_and_counts_as_saved() {
    let mut info = boot();
    info.ui_settings.reminders = Reminders::Off;
    let mut rig = Rig::new(info);
    rig.start(0);
    rig.store(400, StoreEvent::ListLoaded { ids: Vec::new() });
    rig.chord_long(2_000);
    rig.advance_to(6_000);
    assert_eq!(view_rows(&rig)[REMINDERS].1, SettingValue::Toggle(false));
    rig.advance_to(60_000);
    assert!(persists(&rig).is_empty(), "what was read is not written");
}

// --- the row of battery saver -----------------------------------------------------

#[test]
fn bat_saver_is_a_real_row_after_reminders_and_on_by_default() {
    let (rig, _) = settings();
    let rows = view_rows(&rig);
    assert_eq!(rows[BAT_SAVER].0, SettingKey::BatterySaver);
    assert_eq!(rows[BAT_SAVER].1, SettingValue::Toggle(true));
    assert_eq!(rows[REMINDERS].0, SettingKey::Reminders);
    assert_eq!(rows[DEFAULTS].0, SettingKey::Menu(SettingsLevel::Defaults));
    assert!(rig.app.ui_settings().battery_saver);
}

#[test]
fn bat_saver_off_applies_at_once_and_is_written_once_settled() {
    let (mut rig, t) = settings();
    let t = cursor_to(&mut rig, t, BAT_SAVER);
    let fx = set(&mut rig, t);
    assert!(!rig.app.ui_settings().battery_saver, "at once");
    assert_eq!(Rig::renders(&fx), 1, "one partial for the new value");
    assert_eq!(view_rows(&rig)[BAT_SAVER].1, SettingValue::Toggle(false));
    assert!(written(&fx).is_empty(), "a press never writes");
    let settle = settle_at(&rig);
    let fx = collect(&mut rig, settle);
    assert_eq!(written(&fx), [SettingsChange::BatterySaver(false)]);
    executor_writes(&mut rig, settle, &fx);

    set(&mut rig, settle + 3_000);
    assert!(rig.app.ui_settings().battery_saver, "on again");
    let settle = settle_at(&rig);
    let fx = collect(&mut rig, settle);
    assert_eq!(written(&fx), [SettingsChange::BatterySaver(true)]);
}

#[test]
fn the_stored_bat_saver_value_at_boot_is_what_the_row_shows_and_counts_as_saved() {
    let mut info = boot();
    info.ui_settings.battery_saver = false;
    let mut rig = Rig::new(info);
    rig.start(0);
    rig.store(400, StoreEvent::ListLoaded { ids: Vec::new() });
    rig.chord_long(2_000);
    rig.advance_to(6_000);
    assert_eq!(view_rows(&rig)[BAT_SAVER].1, SettingValue::Toggle(false));
    rig.advance_to(60_000);
    assert!(persists(&rig).is_empty(), "what was read is not written");
}

// --- the write ------------------------------------------------------------------------------------

#[test]
fn a_burst_of_presses_is_one_write_a_second_after_the_last() {
    let (mut rig, t) = settings();
    let t = cursor_to(&mut rig, t, SLEEP);
    // three presses, each less than a second after the one before
    let mut last = t;
    for k in 0..3 {
        last = t + k * 800;
        set(&mut rig, last);
    }
    let expected = P_SLEEP_STEPS[(P_SLEEP_STEPS
        .iter()
        .position(|&s| s == P_SLEEP_LIST)
        .unwrap()
        + 3)
        % P_SLEEP_STEPS.len()];
    assert_eq!(rig.app.ui_settings().sleep, expected);
    assert!(persists(&rig).is_empty(), "nothing is written by a press");
    let settle = settle_at(&rig);
    assert_eq!(
        settle,
        last + P_HOLD.get() + K_SETTINGS_SETTLE.get(),
        "a second after the last change, which acted at the hold time"
    );
    rig.advance_to(settle - 1);
    assert!(persists(&rig).is_empty());
    let fx = collect(&mut rig, settle);
    assert_eq!(written(&fx), [SettingsChange::Sleep(expected)]);
    executor_writes(&mut rig, settle, &fx);
    rig.advance_to(settle + 10_000);
    assert_eq!(persists(&rig).len(), 1, "once");
}

#[test]
fn a_value_that_came_back_to_the_stored_one_is_not_written() {
    let (mut rig, t) = settings();
    let t = cursor_to(&mut rig, t, SLEEP);
    let mut t = t;
    for _ in 0..P_SLEEP_STEPS.len() {
        set(&mut rig, t);
        t += 800;
    }
    assert_eq!(rig.app.ui_settings().sleep, P_SLEEP_LIST);
    rig.advance_to(t + 5_000);
    assert!(persists(&rig).is_empty());
}

#[test]
fn changes_of_two_settings_in_one_window_are_two_writes_after_the_last_press() {
    let (mut rig, t) = settings();
    let t = cursor_to(&mut rig, t, VOLUME);
    set(&mut rig, t);
    // two quick B taps to the TRANSCRIBE row
    rig.press(Button::B, t + 700, t + 740);
    rig.press(Button::B, t + 850, t + 890);
    assert_eq!(rig.app.path().current().cursor, TRANSCRIBE);
    set(&mut rig, t + 1_000);
    let settle = settle_at(&rig);
    assert_eq!(settle, t + 1_000 + P_HOLD.get() + K_SETTINGS_SETTLE.get());
    rig.advance_to(settle - 1);
    assert!(
        persists(&rig).is_empty(),
        "the window restarted with each change"
    );
    let fx = collect(&mut rig, settle);
    assert_eq!(
        written(&fx),
        [
            SettingsChange::Volume(VolumeLevel::DEFAULT.next()),
            SettingsChange::Transcribe(true)
        ]
    );
}

#[test]
fn leaving_the_screen_writes_at_once() {
    let (mut rig, t) = settings();
    let t = open_menu(&mut rig, t, DISPLAY);
    let t = cursor_to(&mut rig, t, INVERT);
    set(&mut rig, t);
    let before = rig.effects.len();
    rig.chord_short(t + 800);
    let fx = rig.effects[before..].to_vec();
    assert_eq!(written(&fx), [SettingsChange::Invert(true)]);
    assert_eq!(rig.app.screen(), Screen::Home);
    let now = rig.now.get();
    executor_writes(&mut rig, now, &fx);
    rig.advance_to(now + 5_000);
    assert_eq!(
        persists(&rig).len(),
        1,
        "the settle deadline is gone with it"
    );
}

#[test]
fn a_chord_that_leaves_settings_writes_too() {
    let (mut rig, t) = settings();
    let t = open_menu(&mut rig, t, DISPLAY);
    let t = cursor_to(&mut rig, t, INVERT);
    set(&mut rig, t);
    let fx = rig.chord_short(t + 800);
    assert_eq!(written(&fx), [SettingsChange::Invert(true)]);
    assert_eq!(rig.app.screen(), Screen::Home);
}

#[test]
fn the_write_comes_before_the_standby_frame() {
    let (mut rig, t) = settings();
    let t = open_menu(&mut rig, t, DISPLAY);
    let t = cursor_to(&mut rig, t, INVERT);
    set(&mut rig, t);
    let mut fx = Vec::new();
    rig.app.begin_sleep(at(t + 200), SleepReason::Idle, &mut fx);
    let write = fx
        .iter()
        .position(|e| matches!(e, Effect::PersistSettings(_)))
        .expect("the pending write");
    let frame = fx
        .iter()
        .position(|e| *e == Effect::Render)
        .expect("the frame");
    let sleep = fx
        .iter()
        .position(|e| matches!(e, Effect::EnterDeepSleep(_)))
        .expect("the sleep");
    assert!(write < frame && frame < sleep, "{fx:?}");
}

#[test]
fn a_failed_write_stays_unsaved_and_is_tried_again_at_the_next_flush() {
    let (mut rig, t) = settings();
    let t = open_menu(&mut rig, t, DISPLAY);
    let t = cursor_to(&mut rig, t, INVERT);
    set(&mut rig, t);
    let settle = settle_at(&rig);
    let fx = collect(&mut rig, settle);
    assert_eq!(written(&fx).len(), 1);
    rig.send(settle, Event::SettingsWritten(Err(SettingsError::Storage)));
    assert!(rig.app.theme().invert, "the value is in use anyway");
    let before = rig.effects.len();
    rig.chord_short(settle + 500);
    assert_eq!(
        written(&rig.effects[before..]),
        [SettingsChange::Invert(true)],
        "leaving tries again"
    );
}

#[test]
fn a_write_under_way_is_not_asked_for_twice() {
    let (mut rig, t) = settings();
    let t = open_menu(&mut rig, t, DISPLAY);
    let t = cursor_to(&mut rig, t, INVERT);
    set(&mut rig, t);
    let mut fx = Vec::new();
    rig.app.flush_settings(&mut fx);
    rig.app.flush_settings(&mut fx);
    assert_eq!(written(&fx).len(), 1);
}

// --- the values take effect --------------------------------------------------------------------------

#[test]
fn a_new_hold_applies_to_the_next_press_only() {
    let (mut rig, t) = settings();
    let t = open_menu(&mut rig, t, BUTTONS);
    let t = cursor_to(&mut rig, t, HOLD);
    // 500 -> 600 -> 800
    set_answered(&mut rig, t);
    set_answered(&mut rig, t + 1_000);
    assert_eq!(rig.app.ui_settings().hold, ms(800));
    // a press of 600 ms is now a short: A moves the cursor up instead of going back
    let t = t + 2_500;
    let rows = view_rows(&rig).len();
    rig.press(Button::A, t, t + 600);
    let buttons = Screen::Settings(SettingsLevel::Buttons);
    assert_eq!(rig.app.screen(), buttons, "not a long press");
    assert_eq!(
        rig.app.path().current().cursor,
        rows - 1,
        "up from HOLD wraps"
    );
    // and 900 ms is the long one: BACK to the top level
    rig.press(Button::A, t + 2_000, t + 2_900);
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
}

#[test]
fn the_sleep_setting_moves_the_idle_deadline_at_once() {
    let (mut rig, t) = settings();
    let t = cursor_to(&mut rig, t, SLEEP);
    let before = rig.now.get();
    // 20 s -> 30 s
    set(&mut rig, t);
    let idle = rig
        .app
        .timers
        .get(Timer::Idle)
        .expect("the idle deadline")
        .get();
    assert!(
        idle == t + P_HOLD.get() + 30_000,
        "counted from the change, with the new time: {idle}"
    );
    assert!(idle > before);
}

#[test]
fn the_volume_row_leaves_a_playback_alone_because_settings_stops_it() {
    // SETTINGS from a playing detail stops the audio first; the volume then goes to the
    // idle audio thread, which keeps it for the next sound
    let (mut rig, t) = settings();
    let t = cursor_to(&mut rig, t, VOLUME);
    let fx = set(&mut rig, t);
    assert!(has(
        &fx,
        &Effect::Audio(AudioCmd::SetVolume(VolumeLevel::DEFAULT.next()))
    ));
}

// --- the boot and the page ------------------------------------------------------------------------------

#[test]
fn the_stored_settings_seed_the_timings_the_theme_and_the_sleep_time() {
    let ui = UiSettings {
        hold: ms(800),
        sleep: Millis::from_secs(10),
        invert: true,
        rail: RailMode::Slim,
        shortcuts: [Shortcut::Off, Shortcut::Off],
        tutorial_seen: true,
        refresh: 30,
        advanced: true,
        event_len: P_EVT_LEN_STEPS[0],
        morning: P_MORNING_STEPS[0],
        reminders: Reminders::Off,
        battery_saver: false,
        draw: DrawMode::SuperFast,
    };
    let mut rig = Rig::new(BootInfo {
        ui_settings: ui,
        ..boot()
    });
    rig.start(0);
    rig.load(1_000, 3);
    assert!(rig.app.theme().invert);
    assert_eq!(rig.app.ui_settings(), ui);
    assert_eq!(rig.app.timers.get(Timer::Idle), Some(ms(11_000)));
    // 700 ms is not a long press with a hold of 800 (a long A on Home records)
    rig.press(Button::A, 2_000, 2_700);
    assert_eq!(rig.app.screen(), Screen::Home);
    rig.press(Button::A, 4_000, 4_900);
    assert_eq!(rig.app.screen(), Screen::RecStarting);
    // what the flash holds is what the boot read: nothing to write at the first flush
    let mut fx = Vec::new();
    rig.app.flush_settings(&mut fx);
    assert!(fx.is_empty());
}

fn page_change(rig: &mut Rig, t: u64, n: u32, change: SettingsChange) -> Vec<Effect> {
    let before = rig.effects.len();
    rig.send(
        t,
        Event::Web(WebEvent::Settings {
            ticket: Ticket::new(n),
            change,
        }),
    );
    rig.send(t, Event::SettingsWritten(Ok(())));
    rig.effects[before..].to_vec()
}

#[test]
fn a_page_change_is_applied_when_it_is_written_and_replaces_an_unsaved_local_value() {
    let (mut rig, t) = settings();
    let t = cursor_to(&mut rig, t, SLEEP);
    // the user stepped SLEEP on the device: 30 s, not stored yet
    set(&mut rig, t);
    assert_eq!(rig.app.ui_settings().sleep, Millis::from_secs(30));

    let page_value = Millis::from_secs(60);
    let fx = page_change(&mut rig, t + 300, 7, SettingsChange::Sleep(page_value));
    assert_eq!(
        fx,
        [
            Effect::PersistSettings(SettingsChange::Sleep(page_value)),
            Effect::WebReply(Ticket::new(7), WebReply::Saved),
            Effect::Render,
        ]
    );
    assert_eq!(rig.app.ui_settings().sleep, page_value);
    assert_eq!(view_rows(&rig)[SLEEP].1, SettingValue::Seconds(page_value));
    // the page's value is the stored one: the local value that lost is not written
    let fx = collect(&mut rig, t + 5_000);
    assert!(written(&fx).is_empty(), "{fx:?}");
}

#[test]
fn a_page_change_takes_effect_everywhere_it_matters() {
    let mut rig = Rig::with_list(3, 1_000);
    // INVERT redraws the screen on show, whatever it is
    let fx = page_change(&mut rig, 2_000, 1, SettingsChange::Invert(true));
    assert!(rig.app.theme().invert);
    assert_eq!(Rig::renders(&fx), 1, "Home is redrawn");
    // HOLD applies to the next press
    page_change(&mut rig, 3_000, 2, SettingsChange::ShortcutA(Shortcut::Off));
    page_change(&mut rig, 3_000, 2, SettingsChange::Hold(ms(800)));
    rig.press(Button::A, 4_000, 4_700);
    assert_eq!(
        rig.app.screen(),
        Screen::Home,
        "700 ms is short now (A SHORT is OFF)"
    );
    assert!(!has(&rig.effects, &Effect::Store(StoreCmd::BeginCapture)));
    // the volume reaches the audio thread, the sleep time the idle deadline
    let level = VolumeLevel::new(0).unwrap();
    let fx = page_change(&mut rig, 6_000, 3, SettingsChange::Volume(level));
    assert!(has(&fx, &Effect::Audio(AudioCmd::SetVolume(level))));
    assert_eq!(rig.app.volume(), level);
    assert_eq!(Rig::renders(&fx), 0, "nothing on Home shows the volume");
    page_change(
        &mut rig,
        7_000,
        4,
        SettingsChange::Sleep(Millis::from_secs(10)),
    );
    assert_eq!(rig.app.timers.get(Timer::Idle), Some(ms(17_000)));
}

#[test]
fn a_failed_page_write_changes_nothing() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.send(
        2_000,
        Event::Web(WebEvent::Settings {
            ticket: Ticket::new(1),
            change: SettingsChange::Invert(true),
        }),
    );
    let fx = rig.send(2_000, Event::SettingsWritten(Err(SettingsError::Storage)));
    assert_eq!(fx, [Effect::WebReply(Ticket::new(1), WebReply::Failed)]);
    assert!(!rig.app.theme().invert);
}

// --- the rows RAIL, the shortcuts, TUTORIAL ------------------------------------------

#[test]
fn the_shortcut_rows_step_through_the_targets_and_home_follows() {
    let (mut rig, t) = settings();
    let t = open_menu(&mut rig, t, BUTTONS);
    let t = cursor_to(&mut rig, t, SHORTCUT_A);
    let start = rig.app.ui_settings().shortcuts[0];
    set_answered(&mut rig, t);
    let next = rig.app.ui_settings().shortcuts[0];
    assert_eq!(next, start.next());
    assert_eq!(view_rows(&rig)[SHORTCUT_A].1, SettingValue::Shortcut(next));
    let fx = collect(&mut rig, t + 3_000);
    assert!(
        written(&fx).contains(&SettingsChange::ShortcutA(next)),
        "{fx:?}"
    );
}

#[test]
fn the_rail_row_flips_between_auto_and_slim() {
    let (mut rig, t) = settings();
    let t = open_menu(&mut rig, t, DISPLAY);
    let t = cursor_to(&mut rig, t, RAIL);
    set_answered(&mut rig, t);
    assert_eq!(
        view_rows(&rig)[RAIL].1,
        SettingValue::RailMode(RailMode::Slim)
    );
    set_answered(&mut rig, t + 800);
    assert_eq!(
        view_rows(&rig)[RAIL].1,
        SettingValue::RailMode(RailMode::Auto)
    );
}

#[test]
fn the_tutorial_row_opens_the_cards_and_back_marks_them_seen() {
    let mut info = boot();
    info.ui_settings.tutorial_seen = false;
    info.wake = Wake::Chord;
    let mut rig = Rig::new(info);
    rig.start(0);
    rig.load(1_000, 3);
    assert_eq!(
        rig.app.screen(),
        Screen::Home,
        "a wake never shows the tutorial"
    );
    rig.chord_long(2_000);
    let t = cursor_to(&mut rig, 3_000, TUTORIAL);
    assert_eq!(
        view_rows(&rig)[TUTORIAL].1,
        SettingValue::Tutorial { seen: false }
    );
    assert_eq!(rig.app.labels().b[1], Some(crate::nav::Label::Open));
    rig.long(Button::B, t);
    assert_eq!(rig.app.screen(), Screen::Tutorial);
    rig.long(Button::A, t + 2_000);
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
    assert_eq!(rig.app.path().current().cursor, TUTORIAL, "back on its row");
    assert_eq!(
        view_rows(&rig)[TUTORIAL].1,
        SettingValue::Tutorial { seen: true }
    );
}

// --- the tree -----------------------------

#[test]
fn b_long_opens_a_sub_menu_and_a_long_returns_to_its_row() {
    let (mut rig, t) = settings();
    let t = open_menu(&mut rig, t, DISPLAY);
    assert_eq!(
        level(&rig),
        SettingsLevel::Display,
        "the header names the level"
    );
    assert_eq!(
        view_rows(&rig)
            .into_iter()
            .map(|(k, _)| k)
            .collect::<Vec<_>>(),
        tree::rows(
            SettingsLevel::Display,
            &UiSettings::DEFAULT,
            tree::Present::NONE
        )
    );
    assert_eq!(
        rig.app.path().places().len(),
        3,
        "Home, SETTINGS, DISPLAY: one place per level"
    );
    let t = cursor_to(&mut rig, t, REFRESH);
    rig.long(Button::A, t);
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
    assert_eq!(
        rig.app.path().current().cursor,
        DISPLAY,
        "the cursor on the row it came from"
    );
    let t = rig.now.get() + 600;
    let t = open_menu(&mut rig, t, DISPLAY);
    assert_eq!(
        rig.app.path().current().cursor,
        0,
        "a level opens on its first row"
    );
    rig.long(Button::A, t);
    rig.long(Button::A, rig.now.get() + 600);
    assert_eq!(rig.app.screen(), Screen::Home, "BACK from the top level");
}

#[test]
fn the_shorts_move_and_wrap_inside_a_level() {
    let (mut rig, t) = settings();
    let t = open_menu(&mut rig, t, BUTTONS);
    let rows = view_rows(&rig).len();
    assert_eq!(rows, 3);
    rig.short(Button::A, t);
    assert_eq!(
        rig.app.path().current().cursor,
        rows - 1,
        "A short wraps up"
    );
    rig.short(Button::B, t + 600);
    assert_eq!(rig.app.path().current().cursor, 0, "B short wraps down");
    rig.short(Button::B, t + 1_200);
    assert_eq!(rig.app.path().current().cursor, 1);
    assert_eq!(rig.app.screen(), Screen::Settings(SettingsLevel::Buttons));
}

#[test]
fn a_sub_menu_row_is_labelled_open_and_changes_nothing() {
    let (mut rig, t) = settings();
    let t = cursor_to(&mut rig, t, DISPLAY);
    assert_eq!(
        rig.app.settings_row_kind(),
        crate::nav::SettingsRow::SubMenu
    );
    assert_eq!(rig.app.labels().b[1], Some(crate::nav::Label::Open));
    let fx = set(&mut rig, t);
    assert!(written(&fx).is_empty());
    assert_eq!(Rig::renders(&fx), 1, "the level's first frame");
}

#[test]
fn a_change_in_a_sub_menu_is_written_when_settings_is_left_not_when_the_level_is() {
    let (mut rig, t) = settings();
    let t = open_menu(&mut rig, t, DISPLAY);
    set(&mut rig, t);
    assert!(rig.app.theme().invert);
    let fx = rig.long(Button::A, t + 1_000);
    assert!(written(&fx).is_empty(), "the tree is one screen: {fx:?}");
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
    let fx = rig.long(Button::A, rig.now.get() + 600);
    assert_eq!(written(&fx), [SettingsChange::Invert(true)]);
}

#[test]
fn the_long_chord_inside_a_level_is_home_with_the_path_cleared() {
    let (mut rig, t) = settings();
    let t = open_menu(&mut rig, t, DISPLAY);
    rig.chord_long(t);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.app.path().places().len(), 1);
}

#[test]
fn advanced_shows_its_sub_menu_and_hides_it_again_with_the_values_kept() {
    let (mut rig, t) = settings();
    let keys =
        |rig: &Rig| -> Vec<SettingKey> { view_rows(rig).into_iter().map(|(k, _)| k).collect() };
    let menu = SettingKey::Menu(SettingsLevel::Advanced);
    assert!(!keys(&rig).contains(&menu), "off by default");
    assert_eq!(view_rows(&rig)[ADVANCED].1, SettingValue::Toggle(false));
    let t = advanced_on(&mut rig, t);
    assert_eq!(keys(&rig)[ADVANCED_MENU], menu);
    assert_eq!(
        rig.app.path().current().cursor,
        ADVANCED,
        "the cursor stays"
    );
    let t = open_menu(&mut rig, t, ADVANCED_MENU);
    let key = view_rows(&rig)[API_KEY].clone();
    assert_eq!(
        key,
        (
            SettingKey::ApiKey,
            SettingValue::Key(crate::settings::KeyState::NotSet)
        )
    );
    rig.long(Button::A, t);
    assert_eq!(rig.app.path().current().cursor, ADVANCED_MENU);
    let t = rig.now.get() + 600;
    let t = cursor_to(&mut rig, t, ADVANCED);
    set(&mut rig, t);
    assert!(!keys(&rig).contains(&menu), "hidden again");
    assert_eq!(
        rig.app.tx_key_state(),
        crate::settings::KeyState::NotSet,
        "its rows keep their values"
    );
}

#[test]
fn advanced_is_written_once_settled_and_read_back_at_boot() {
    let (mut rig, t) = settings();
    advanced_on(&mut rig, t);
    let settle = settle_at(&rig);
    let fx = collect(&mut rig, settle);
    assert_eq!(written(&fx), [SettingsChange::Advanced(true)]);
    let mut info = boot();
    info.ui_settings.advanced = true;
    let mut rig = Rig::new(info);
    rig.start(0);
    rig.load(1_000, 3);
    rig.chord_long(2_000);
    assert_eq!(
        view_rows(&rig)[ADVANCED_MENU].0,
        SettingKey::Menu(SettingsLevel::Advanced)
    );
}

// --- the row of `DRAW MODE` ----------------------------------------------------

/// `ADVANCED ›` opened with the toggle on; the cursor on its first row.
fn advanced_level(rig: &mut Rig, t: u64) -> u64 {
    let t = advanced_on(rig, t);
    open_menu(rig, t, ADVANCED_MENU)
}

#[test]
fn draw_mode_is_the_second_row_of_advanced_and_normal_by_default() {
    let (mut rig, t) = settings();
    advanced_level(&mut rig, t);
    let rows = view_rows(&rig);
    assert_eq!(rows[DRAW_MODE].0, SettingKey::DrawMode);
    assert_eq!(rows[DRAW_MODE].1, SettingValue::Draw(DrawMode::Normal));
    assert_eq!(rows[API_KEY].0, SettingKey::ApiKey);
    assert_eq!(rig.app.ui_settings().draw, DrawMode::Normal);
}

#[test]
fn draw_mode_steps_normal_fast_super_fast_and_back_and_is_written_each_time() {
    let (mut rig, t) = settings();
    let t = advanced_level(&mut rig, t);
    // opening the sub-menu wrote `ADVANCED`; the executor answers it
    let now = rig.now.get();
    rig.send(now, Event::SettingsWritten(Ok(())));
    let mut t = cursor_to(&mut rig, t, DRAW_MODE);
    for expected in [DrawMode::Fast, DrawMode::SuperFast, DrawMode::Normal] {
        let fx = set(&mut rig, t);
        t += 1_500;
        assert_eq!(rig.app.ui_settings().draw, expected, "at once");
        assert_eq!(view_rows(&rig)[DRAW_MODE].1, SettingValue::Draw(expected));
        assert_eq!(Rig::renders(&fx), 1, "one partial for the new value");
        assert!(written(&fx).is_empty(), "a press never writes");
        let settle = settle_at(&rig);
        let fx = collect(&mut rig, settle);
        assert_eq!(written(&fx), [SettingsChange::Draw(expected)]);
        executor_writes(&mut rig, settle, &fx);
        t = t.max(settle + 600);
    }
}

#[test]
fn the_stored_draw_mode_at_boot_is_what_the_row_shows_and_counts_as_saved() {
    let mut info = boot();
    info.ui_settings.advanced = true;
    info.ui_settings.draw = DrawMode::Fast;
    let mut rig = Rig::new(info);
    rig.start(0);
    rig.load(1_000, 3);
    rig.chord_long(2_000);
    rig.advance_to(6_000);
    let t = open_menu(&mut rig, 6_500, ADVANCED_MENU);
    assert_eq!(
        view_rows(&rig)[DRAW_MODE].1,
        SettingValue::Draw(DrawMode::Fast)
    );
    rig.advance_to(t + 60_000);
    assert!(persists(&rig).is_empty(), "what was read is not written");
}

// --- the two rows of `RESET ›` and their questions ---

const RESET_SETTINGS: usize = 0;
const RESET_ALL: usize = 1;
const RESET_PASSWORD: usize = 2;
const RESET_DOWNLOAD: usize = 3;

fn reset_view(rig: &Rig) -> crate::view::ResetDialogView {
    match rig.app.view() {
        ViewModel::ResetDialog(view) => view,
        other => panic!("a reset question is expected, got {other:?}"),
    }
}

fn resets(rig: &Rig) -> Vec<crate::boot::ResetScope> {
    rig.effects
        .iter()
        .filter_map(|e| match e {
            Effect::Reset(scope) => Some(*scope),
            _ => None,
        })
        .collect()
}

/// The question of the `RESET ›` row `row`, open; returns a time past its guard.
fn question(rig: &mut Rig, t: u64, row: usize) -> u64 {
    let t = open_menu(rig, t, RESET_MENU);
    let t = cursor_to(rig, t, row);
    rig.hold(Button::B, t);
    let kind = match row {
        RESET_ALL => crate::nav::DialogKind::ResetCard,
        RESET_PASSWORD => crate::nav::DialogKind::ResetPassword,
        RESET_DOWNLOAD => crate::nav::DialogKind::UsbFlash,
        _ => crate::nav::DialogKind::Reset,
    };
    assert_eq!(
        rig.app.screen(),
        Screen::Dialog {
            kind,
            under: Box::new(rig.app.path().current().clone()),
        }
    );
    after_guard(rig)
}

/// A time at which a press of the open dialog is past `P_DIALOG_GUARD`.
fn after_guard(rig: &Rig) -> u64 {
    rig.app.entered.get().max(rig.now.get()) + crate::params::P_DIALOG_GUARD.get() + 200
}

#[test]
fn reset_is_the_last_sub_menu_with_its_four_rows_labelled_open() {
    let (mut rig, t) = settings();
    let rows = view_rows(&rig);
    assert_eq!(rows.len(), RESET_MENU + 1, "the last row");
    assert_eq!(
        rows[RESET_MENU],
        (SettingKey::Menu(SettingsLevel::Reset), SettingValue::Menu)
    );
    let t = open_menu(&mut rig, t, RESET_MENU);
    assert_eq!(
        view_rows(&rig),
        [
            (SettingKey::ResetSettings, SettingValue::Action),
            (SettingKey::ResetAll, SettingValue::Action),
            (SettingKey::ResetPassword, SettingValue::Action),
            (SettingKey::UsbFlash, SettingValue::Action)
        ]
    );
    for row in [RESET_SETTINGS, RESET_ALL, RESET_PASSWORD, RESET_DOWNLOAD] {
        cursor_to(&mut rig, t, row);
        assert_eq!(rig.app.labels().b[1], Some(crate::nav::Label::Open));
    }
}

#[test]
fn each_row_asks_one_question_and_yes_resets_with_the_rows_scope() {
    use crate::boot::ResetScope::{Device, DeviceAndCard, Download, Password};
    for (row, scope) in [
        (RESET_SETTINGS, Device),
        (RESET_ALL, DeviceAndCard),
        (RESET_PASSWORD, Password),
        (RESET_DOWNLOAD, Download),
    ] {
        let (mut rig, t) = settings();
        let t = question(&mut rig, t, row);
        assert_eq!(reset_view(&rig).scope, scope);
        assert!(matches!(
            reset_view(&rig).under.as_ref(),
            ViewModel::Settings(view) if view.level == SettingsLevel::Reset
        ));
        rig.short(Button::A, t);
        assert_eq!(resets(&rig), [scope], "row {row}");
    }
}

/// The reset questions know whether card encryption is on: they are drawn with the line that says what happens to the card.
#[test]
fn the_reset_questions_carry_whether_the_card_is_encrypted() {
    for (on, row) in [
        (false, RESET_SETTINGS),
        (false, RESET_ALL),
        (true, RESET_SETTINGS),
        (true, RESET_ALL),
    ] {
        let (mut rig, t) = settings();
        rig.app.set_card_encrypted(on);
        question(&mut rig, t, row);
        assert_eq!(reset_view(&rig).encrypted, on, "row {row}");
    }
}

#[test]
fn no_back_and_the_timeout_leave_the_reset_at_once() {
    for row in [RESET_SETTINGS, RESET_ALL, RESET_PASSWORD, RESET_DOWNLOAD] {
        for how in ["no inside the guard", "no", "back", "timeout"] {
            let (mut rig, t) = settings();
            let t = question(&mut rig, t, row);
            match how {
                "no inside the guard" => {
                    let inside = rig.now.get().max(rig.app.entered.get()) + 50;
                    assert!(inside < rig.app.entered.get() + crate::params::P_DIALOG_GUARD.get());
                    rig.short(Button::B, inside);
                }
                "no" => {
                    rig.short(Button::B, t);
                }
                "back" => {
                    rig.hold(Button::A, t);
                }
                _ => rig
                    .advance_to(rig.app.entered.get() + crate::params::P_DELETE_TIMEOUT.get() + 1),
            }
            assert_eq!(
                rig.app.screen(),
                Screen::Settings(SettingsLevel::Reset),
                "{row} {how}"
            );
            assert_eq!(rig.app.path().current().cursor, row, "{row} {how}");
            assert_eq!(resets(&rig), [], "{row} {how}");
            assert!(persists(&rig).is_empty());
        }
    }
}

#[test]
fn the_guard_holds_back_yes() {
    for row in [RESET_SETTINGS, RESET_ALL, RESET_PASSWORD, RESET_DOWNLOAD] {
        let (mut rig, t) = settings();
        question(&mut rig, t, row);
        let inside = rig.now.get().max(rig.app.entered.get()) + 50;
        assert!(inside < rig.app.entered.get() + crate::params::P_DIALOG_GUARD.get());
        rig.short(Button::A, inside);
        assert_eq!(resets(&rig), [], "YES inside the guard is ignored");
        assert!(matches!(rig.app.view(), ViewModel::ResetDialog(_)));
    }
}

#[test]
fn the_password_question_closes_on_yes_over_the_row_it_came_from() {
    let (mut rig, t) = settings();
    let t = question(&mut rig, t, RESET_PASSWORD);
    rig.short(Button::A, t);
    assert_eq!(resets(&rig), [crate::boot::ResetScope::Password]);
    assert_eq!(rig.app.screen(), Screen::Settings(SettingsLevel::Reset));
    assert_eq!(rig.app.path().current().cursor, RESET_PASSWORD);
    assert!(
        persists(&rig).is_empty(),
        "the executor erases, not a setting"
    );
}

#[test]
fn the_password_scope_alone_needs_no_restart() {
    use crate::boot::ResetScope::{Device, DeviceAndCard, Password};
    assert!(Device.restarts() && DeviceAndCard.restarts());
    assert!(!Password.restarts());
}

// --- USB FLASH -----------------------------------------

/// A capture that is running behind the Settings screen (the app holds it from `CaptureReady`).
fn capture_runs(rig: &mut Rig) {
    let id = crate::recording::RecordingId::new(9).expect("id");
    rig.app.rec = Some(super::super::capture::Rec::new(id, None));
}

fn playback_plays(rig: &mut Rig, state: crate::view::PlayState) {
    let id = crate::recording::RecordingId::new(9).expect("id");
    let mut play = super::super::playback::Play::new(id, 60);
    play.state = state;
    rig.app.play = Some(play);
}

#[test]
fn yes_on_the_download_question_restarts_and_changes_nothing_else() {
    let (mut rig, t) = settings();
    let t = question(&mut rig, t, RESET_DOWNLOAD);
    rig.short(Button::A, t);
    assert_eq!(resets(&rig), [crate::boot::ResetScope::Download]);
    assert!(persists(&rig).is_empty(), "no setting is written");
    assert!(!crate::boot::ResetScope::Download.restarts(), "no request");
}

/// the panel says `USB flash` before the board restarts, and the picture is requested
/// before the restart; no press changes it while the board waits for the restart.
#[test]
fn yes_on_the_download_question_draws_the_download_screen_before_the_restart() {
    let (mut rig, t) = settings();
    let t = question(&mut rig, t, RESET_DOWNLOAD);
    assert!(matches!(rig.app.view(), ViewModel::ResetDialog(_)));
    let yes = rig.short(Button::A, t);
    assert_eq!(rig.app.view(), ViewModel::UsbFlash);
    let render = yes.iter().position(|e| matches!(e, Effect::Render));
    let reset = yes
        .iter()
        .position(|e| matches!(e, Effect::Reset(_)))
        .expect("the restart");
    assert!(
        render.is_some_and(|at| at < reset),
        "drawn before the restart"
    );
    let before = rig.effects.len();
    let t = t + 2_000;
    rig.short(Button::B, t);
    rig.short(Button::A, t + 1_000);
    rig.long(Button::A, t + 2_000);
    assert_eq!(rig.app.view(), ViewModel::UsbFlash);
    assert_eq!(resets(&rig).len(), 1, "one restart");
    assert!(
        rig.effects[before..]
            .iter()
            .all(|e| !matches!(e, Effect::Reset(_) | Effect::Render)),
        "the screen stays as it is"
    );
}

#[test]
fn the_other_reset_questions_draw_no_download_screen() {
    for row in [RESET_SETTINGS, RESET_ALL, RESET_PASSWORD] {
        let (mut rig, t) = settings();
        let t = question(&mut rig, t, row);
        rig.short(Button::A, t);
        assert_ne!(rig.app.view(), ViewModel::UsbFlash, "row {row}");
    }
}

#[test]
fn no_on_the_download_question_changes_nothing() {
    let (mut rig, t) = settings();
    let t = question(&mut rig, t, RESET_DOWNLOAD);
    let before = rig.effects.len();
    rig.short(Button::B, t);
    assert_eq!(rig.app.screen(), Screen::Settings(SettingsLevel::Reset));
    assert_eq!(rig.app.path().current().cursor, RESET_DOWNLOAD);
    assert_eq!((resets(&rig), persists(&rig)), (vec![], vec![]));
    assert!(
        rig.effects[before..]
            .iter()
            .all(|e| matches!(e, Effect::Render)),
        "{:?}",
        &rig.effects[before..]
    );
}

#[test]
fn the_row_is_refused_with_a_toast_while_a_recording_or_a_playback_runs() {
    use crate::view::PlayState;
    for busy in ["recording", "playing"] {
        let (mut rig, t) = settings();
        let t = open_menu(&mut rig, t, RESET_MENU);
        let t = cursor_to(&mut rig, t, RESET_DOWNLOAD);
        match busy {
            "recording" => capture_runs(&mut rig),
            _ => playback_plays(&mut rig, PlayState::Playing),
        }
        rig.hold(Button::B, t);
        assert_eq!(
            rig.app.screen(),
            Screen::Settings(SettingsLevel::Reset),
            "{busy}: no question"
        );
        assert_eq!(rig.app.toast(), Some(&ToastKind::UsbFlashBusy), "{busy}");
        assert_eq!(resets(&rig), [], "{busy}: no restart");
    }
}

#[test]
fn a_paused_playback_does_not_block_the_row() {
    let (mut rig, t) = settings();
    playback_plays(&mut rig, crate::view::PlayState::Paused);
    let t = question(&mut rig, t, RESET_DOWNLOAD);
    rig.short(Button::A, t);
    assert_eq!(resets(&rig), [crate::boot::ResetScope::Download]);
}

#[test]
fn a_recording_that_starts_while_the_question_is_up_refuses_yes() {
    let (mut rig, t) = settings();
    let t = question(&mut rig, t, RESET_DOWNLOAD);
    capture_runs(&mut rig);
    rig.short(Button::A, t);
    assert_eq!(resets(&rig), [], "the memo is not cut");
    assert_eq!(rig.app.screen(), Screen::Settings(SettingsLevel::Reset));
    assert_eq!(rig.app.toast(), Some(&ToastKind::UsbFlashBusy));
}

/// The lock-down takes the row out of the list for a closed chip: the row is the last one, so the
/// other three keep their places.
#[test]
fn usb_flash_is_the_last_row_and_a_closed_chip_takes_only_it_out() {
    let ui = UiSettings::DEFAULT;
    let open = tree::rows(SettingsLevel::Reset, &ui, tree::Present::NONE);
    assert_eq!(open.last(), Some(&SettingKey::UsbFlash));
    let closed = tree::Present {
        chip_closed: true,
        ..tree::Present::NONE
    };
    assert_eq!(
        tree::rows(SettingsLevel::Reset, &ui, closed),
        &open[..open.len() - 1]
    );
}

#[test]
fn the_page_resets_after_answering_and_names_the_scope() {
    use crate::boot::ResetScope::DeviceAndCard;
    let (mut rig, _) = settings();
    let ticket = Ticket::new(7);
    let fx = rig.send(
        7_000,
        Event::Web(WebEvent::Reset {
            ticket,
            scope: DeviceAndCard,
        }),
    );
    assert_eq!(
        fx,
        [
            Effect::WebReply(ticket, WebReply::Saved),
            Effect::Reset(DeviceAndCard)
        ]
    );
}

// --- the zone -----------------------------------------------------------------

fn home_zone_missing(rig: &Rig) -> bool {
    match rig.view() {
        ViewModel::Home(view) => view.zone_missing,
        other => panic!("expected Home, got {other:?}"),
    }
}

#[test]
fn the_zone_mark_needs_a_set_clock_and_no_saved_zone() {
    let berlin = crate::settings::ZoneName::parse("Europe/Berlin").unwrap();
    let at = UnixSecs::new(1_790_000_000);
    let mut rig = Rig::with_list(3, 1_000);
    rig.app.set_utc(Some(at));
    assert!(home_zone_missing(&rig), "clock set, no zone");

    let mut saved = Rig::new(boot());
    saved.app.set_zone_name(Some(berlin));
    saved.app.set_utc(Some(at));
    saved.start(0);
    saved.load(300, 3);
    assert!(!home_zone_missing(&saved), "a zone saved before the boot");

    let mut unset = Rig::new(super::timesync::unset(false));
    unset.start(0);
    assert!(
        !home_zone_missing(&unset),
        "no clock: the clock note is enough"
    );

    rig.chord_long(2_000);
    let rows = view_rows(&rig);
    assert_eq!(rows[ZONE], (SettingKey::Zone, SettingValue::Zone(None)));
}

#[test]
fn the_zone_row_shows_the_name_and_is_read_only() {
    let berlin = crate::settings::ZoneName::parse("Europe/Berlin").unwrap();
    let mut rig = Rig::new(boot());
    rig.app.set_zone_name(Some(berlin));
    rig.start(0);
    rig.load(300, 3);
    rig.chord_long(2_000);
    rig.advance_to(6_000);
    let t = cursor_to(&mut rig, 6_500, ZONE);
    assert_eq!(
        view_rows(&rig)[ZONE],
        (SettingKey::Zone, SettingValue::Zone(Some(berlin)))
    );
    assert_eq!(
        rig.app.settings_row_kind(),
        crate::nav::SettingsRow::ReadOnly
    );
    let fx = set(&mut rig, t);
    assert!(written(&fx).is_empty(), "B long changes nothing: {fx:?}");
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
}

// --- the field log's reads --------------------------------------------

#[test]
fn a_step_reports_the_gestures_it_classified_and_the_next_step_none() {
    use crate::gesture::{Gesture, GestureKind, Target};
    let (mut rig, t) = settings();
    let mut seen: Vec<Vec<Gesture>> = Vec::new();
    rig.send(t, Event::Level(Button::A, Level::Pressed));
    rig.send(t + 100, Event::Level(Button::A, Level::Released));
    seen.push(rig.app.last_gestures().to_vec());
    // the steps are the app's own deadlines, as the executor runs them
    while let Some(deadline) = rig.app.next_deadline().filter(|d| d.get() <= t + 400) {
        rig.now = deadline.max(rig.now);
        rig.app.handle(rig.now, Event::Tick);
        seen.push(rig.app.last_gestures().to_vec());
    }
    let found: Vec<&Vec<Gesture>> = seen.iter().filter(|g| !g.is_empty()).collect();
    assert_eq!(found.len(), 1, "one step classified the press: {seen:?}");
    assert_eq!(found[0].len(), 1);
    assert_eq!(
        (found[0][0].target, found[0][0].kind),
        (Target::A, GestureKind::Short)
    );
    let at = seen.iter().position(|g| !g.is_empty()).unwrap_or(0);
    assert!(
        seen[at + 1..].iter().all(Vec::is_empty),
        "cleared by the next step"
    );
}

#[cfg(feature = "fieldlog")]
mod mark {
    use super::*;
    use crate::params::P_FLD_MARKS;

    /// `MARK`, the last row of `ADVANCED ›`.
    const MARK: usize = 2;

    #[test]
    fn the_mark_row_numbers_the_markers_and_stops_at_the_limit() {
        let (mut rig, t) = settings();
        let t = advanced_level(&mut rig, t);
        let mut t = cursor_to(&mut rig, t, MARK);
        assert_eq!(
            view_rows(&rig)[MARK],
            (SettingKey::Mark, SettingValue::Action)
        );
        for n in 1..=P_FLD_MARKS + 2 {
            set(&mut rig, t);
            let shown = u8::try_from(n.min(P_FLD_MARKS)).unwrap_or(u8::MAX);
            assert_eq!(rig.app.toast(), Some(&ToastKind::Mark(shown)), "press {n}");
            t = rig.now.get() + 300;
            rig.short(Button::A, t);
            assert!(rig.app.toast().is_none(), "a short A takes the toast away");
            t = rig.now.get() + 300;
        }
        assert!(
            persists(&rig)
                .iter()
                .all(|c| *c == SettingsChange::Advanced(true)),
            "a marker is no setting: only the toggle that showed the row is written"
        );
    }
}

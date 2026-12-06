// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `SENDING ›` in the application: the row
//! opens the card, the card says what stops sending from the session's own conditions, A long
//! closes it, and the page's status carries the same list.

use super::tx::on;
use super::*;
use crate::nav::{Label, Rail};
use crate::settings::sending::{Hm, Stop};
use crate::settings::tree::{self, SettingsLevel};
use crate::settings::{Networks, UiSettings};
use crate::transcribe::answer::Problem;
use crate::view::{SendingView, SettingKey};

const UTC: i64 = 1_790_000_000;

/// The ADC samples of a cell voltage (the divider halves it).
fn cell(mv: u16) -> Event {
    Event::BatterySamples(vec![mv / 2; 21])
}

/// 3 673 mV is 18 % on the curve: shown as 20 %.
const MV_18: u16 = 3_673;
/// 3 850 mV is 65 %.
const MV_65: u16 = 3_850;

/// A device on Home with three recordings, `boot` as given and transcription as `tx`.
fn device(boot: BootInfo, tx: TxBoot) -> Rig {
    let mut rig = Rig::new(boot);
    rig.app.set_organise(false);
    rig.app.set_transcription(tx);
    rig.app.set_utc(Some(UnixSecs::new(UTC)));
    rig.start(0);
    rig.load(1_000, 3);
    rig
}

/// The Settings screen open and the cursor on `SENDING ›`, B long pressed: the card.
fn open_card(rig: &mut Rig, t: u64) {
    rig.chord_long(t);
    assert!(rig.app.screen().is_settings());
    let rows = tree::rows(SettingsLevel::Top, &rig.app.ui, rig.app.settings_present());
    let row = rows
        .iter()
        .position(|key| *key == SettingKey::Sending)
        .expect("SENDING › is a row");
    for i in 0..row {
        rig.short(Button::B, t + 1_000 + i as u64 * 600);
    }
    assert_eq!(rig.app.path().current().cursor, row);
    rig.long(Button::B, t + 1_000 + row as u64 * 600 + 700);
}

fn card(rig: &Rig) -> SendingView {
    match rig.view() {
        ViewModel::Sending(view) => view,
        other => panic!("expected the SENDING card, got {other:?}"),
    }
}

fn stops(rig: &Rig) -> Vec<Stop> {
    card(rig).stops.iter().collect()
}

#[test]
fn the_row_opens_the_first_of_two_pages_with_down_and_back() {
    let mut rig = device(boot(), on());
    rig.send(20_000, cell(MV_65));
    open_card(&mut rig, 30_000);
    assert_eq!(rig.app.screen(), Screen::Sending);
    let labels = rig.app.labels();
    assert_eq!(labels.a, [None, Some(Label::Back)]);
    assert_eq!(
        labels.b,
        [Some(Label::Down), None],
        "B short is the next page"
    );
    assert_eq!(rig.app.rail(), Rail::Slim, "slim from the first frame");
    assert_eq!(card(&rig).rail, Rail::Slim);
    assert_eq!(card(&rig).page, 0);
    assert!(card(&rig).stops.is_empty(), "everything is ready");
}

#[test]
fn a_long_closes_the_card_with_the_cursor_on_the_row_it_came_from() {
    let mut rig = device(boot(), on());
    open_card(&mut rig, 30_000);
    let rows = tree::rows(SettingsLevel::Top, &rig.app.ui, rig.app.settings_present());
    let row = rows.iter().position(|key| *key == SettingKey::Sending);
    let fx = rig.long(Button::A, 40_000);
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
    assert_eq!(Some(rig.app.path().current().cursor), row);
    assert!(Rig::renders(&fx) >= 1);
}

#[test]
fn b_short_turns_to_the_next_page_and_a_short_back_and_nothing_else_acts() {
    let mut rig = device(boot(), on());
    open_card(&mut rig, 30_000);
    let before = rig.effects.len();
    rig.short(Button::A, 40_000);
    rig.long(Button::B, 42_000);
    assert_eq!(card(&rig).page, 0, "A short has no page before the first");
    assert!(
        rig.effects[before..].is_empty(),
        "{:?}",
        &rig.effects[before..]
    );
    let fx = rig.short(Button::B, 43_000);
    assert!(Rig::renders(&fx) >= 1);
    assert_eq!(card(&rig).page, 1);
    let labels = rig.app.labels();
    assert_eq!(labels.a, [Some(Label::Up), Some(Label::Back)]);
    assert_eq!(
        labels.b,
        [Some(Label::Down), None],
        "the outlet's page goes on"
    );
    rig.short(Button::B, 44_000);
    assert_eq!(card(&rig).page, 2);
    let labels = rig.app.labels();
    assert_eq!(labels.a, [Some(Label::Up), Some(Label::Back)]);
    assert_eq!(labels.b, [None, None], "the last page has no DOWN");
    let before = rig.effects.len();
    rig.short(Button::B, 45_000);
    rig.long(Button::B, 46_000);
    assert_eq!(card(&rig).page, 2);
    assert!(rig.effects[before..].is_empty());
    rig.short(Button::A, 47_000);
    assert_eq!(card(&rig).page, 1, "A short is one page back");
    rig.short(Button::A, 48_000);
    assert_eq!(card(&rig).page, 0);
    assert_eq!(rig.app.screen(), Screen::Sending);
}

#[test]
fn the_card_opens_on_its_first_page_every_time() {
    let mut rig = device(boot(), on());
    open_card(&mut rig, 30_000);
    rig.short(Button::B, 40_000);
    rig.short(Button::B, 40_500);
    assert_eq!(card(&rig).page, 2);
    rig.long(Button::A, 41_000);
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
    rig.long(Button::B, 43_000);
    assert_eq!(rig.app.screen(), Screen::Sending);
    assert_eq!(card(&rig).page, 0);
}

#[test]
fn the_chords_leave_the_card_like_any_screen() {
    let mut rig = device(boot(), on());
    open_card(&mut rig, 30_000);
    rig.chord_long(40_000);
    assert_eq!(rig.app.screen(), Screen::Home);
}

/// `TRANSCRIBE` on, a key and a saved network, the battery at 18 % with `BAT SAVER` on:
/// sending is stopped by battery saver, shown with the level on show (20 %).
#[test]
fn at_18_percent_with_the_saver_on_the_card_names_the_saver_and_nothing_else() {
    let mut rig = device(boot(), on());
    rig.send(200_000, cell(MV_18));
    assert_eq!(
        rig.app.shown_level().step(),
        Some(20),
        "shown in steps of 10"
    );
    open_card(&mut rig, 210_000);
    assert_eq!(stops(&rig), [Stop::Saver(20)]);
    assert_eq!(
        card(&rig).stops.lines(),
        ["Battery saver (20 %)"],
        "the same words as the approved sheet"
    );
}

#[test]
fn with_the_saver_off_the_same_level_stops_nothing() {
    let info = BootInfo {
        ui_settings: UiSettings {
            battery_saver: false,
            ..boot().ui_settings
        },
        ..boot()
    };
    let mut rig = device(info, on());
    rig.send(200_000, cell(MV_18));
    open_card(&mut rig, 210_000);
    assert_eq!(stops(&rig), []);
}

#[test]
fn below_p_tx_bat_min_the_cell_and_the_saver_are_both_listed_in_the_sessions_order() {
    let mut rig = device(boot(), on());
    rig.send(200_000, cell(3_540));
    let percent = rig.app.battery().percent().expect("a reading");
    assert!(percent < crate::params::P_TX_BAT_MIN, "{percent}");
    open_card(&mut rig, 210_000);
    assert_eq!(stops(&rig), [Stop::BatteryLow, Stop::Saver(10)]);
}

#[test]
fn transcribe_off_no_key_and_no_network_are_listed_together() {
    let info = BootInfo {
        networks: Networks::new(),
        wake: Wake::Chord,
        ..boot()
    };
    let tx = TxBoot {
        transcribe: false,
        key_set: false,
        ..on()
    };
    let mut rig = device(info, tx);
    open_card(&mut rig, 30_000);
    assert_eq!(
        stops(&rig),
        [Stop::TranscribeOff, Stop::NoKey, Stop::NoNetwork]
    );
    assert_eq!(
        card(&rig).stops.lines(),
        ["TRANSCRIBE is off", "No API key", "No saved network"]
    );
}

#[test]
fn a_pending_service_problem_stops_sending() {
    let tx = TxBoot {
        problem: Some(Problem::KeyRejected),
        ..on()
    };
    let mut rig = device(boot(), tx);
    open_card(&mut rig, 30_000);
    assert_eq!(stops(&rig), [Stop::Problem(Problem::KeyRejected)]);
}

#[test]
fn the_cooldown_names_the_local_time_it_ends() {
    let tx = TxBoot {
        cooldown_until: Some(UnixSecs::new(UTC + 600)),
        ..on()
    };
    let mut rig = device(boot(), tx);
    open_card(&mut rig, 30_000);
    let day = (UTC + 600) % 86_400;
    let end = Hm {
        hour: u8::try_from(day / 3_600).expect("hour"),
        minute: u8::try_from(day % 3_600 / 60).expect("minute"),
    };
    // the clock ran 30 s since the start: the cooldown still has 570 s
    assert_eq!(stops(&rig), [Stop::Cooldown(Some(end))]);
    let line = card(&rig).stops.lines();
    assert_eq!(line[0], "No network found,");
    assert_eq!(
        line[1],
        format!("tries again at {:02}:{:02}", end.hour, end.minute)
    );
}

#[test]
fn the_status_for_the_page_carries_the_cards_list() {
    let tx = TxBoot {
        transcribe: false,
        ..on()
    };
    let mut rig = device(boot(), tx);
    open_card(&mut rig, 30_000);
    assert_eq!(rig.app.tx_status().sending, card(&rig).stops);
    assert_eq!(rig.app.tx_status().sending, rig.app.sending_stops());
    let ready = device(boot(), on());
    assert!(ready.app.tx_status().sending.is_empty());
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `COSTS ›` in the application:
//! the row opens the card and asks the `store` for `STATS.JSN` (the card is never read here), the
//! press waits for the answer, the card shows this month and the total split into transcription
//! and organising, with the amounts worked out here from the counts by integer arithmetic.

use super::*;
use crate::app::{StatsStore, StoreCmd, StoreEvent};
use crate::nav::{Label, Rail};
use crate::params::MicroUsd;
use crate::settings::tree::{self, SettingsLevel};
use crate::stats::Stats;
use crate::time::ClockState;
use crate::usage::{Cents, Month, Months, Prices, Usage};
use crate::view::{CostsView, SettingKey};

const UTC: i64 = 1_790_000_000;
/// 2026-09-21 14:13:20 UTC.
const THIS_MONTH: (u16, u8) = (2026, 9);

fn month(year: u16, month: u8) -> Month {
    Month::new(year, month).expect("a month")
}

fn device() -> Rig {
    let mut rig = Rig::new(boot());
    rig.app.set_organise(false);
    rig.app.set_utc(Some(UnixSecs::new(UTC)));
    rig.start(0);
    rig.load(1_000, 3);
    rig
}

/// Settings open, the cursor walked to `COSTS ›` and B long pressed; the effects of that press.
fn open_card(rig: &mut Rig, t: u64) -> Vec<Effect> {
    rig.chord_long(t);
    assert!(rig.app.screen().is_settings());
    let rows = tree::rows(SettingsLevel::Top, &rig.app.ui, rig.app.settings_present());
    let row = rows
        .iter()
        .position(|key| *key == SettingKey::Costs)
        .expect("COSTS › is a row");
    for i in 0..row {
        rig.short(Button::B, t + 1_000 + i as u64 * 600);
    }
    assert_eq!(rig.app.path().current().cursor, row);
    rig.long(Button::B, t + 1_000 + row as u64 * 600 + 700)
}

fn reads(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| matches!(e, Effect::Store(StoreCmd::Stats(StatsStore::Read))))
        .count()
}

fn answer(rig: &mut Rig, t: u64, stats: Stats) -> Vec<Effect> {
    rig.store(t, StoreEvent::Stats(Box::new(stats)))
}

fn card(rig: &Rig) -> CostsView {
    match rig.view() {
        ViewModel::Costs(view) => view,
        other => panic!("expected the COSTS card, got {other:?}"),
    }
}

/// August 2026 and this September, and an older sum folded: the counts the costs card test is made of
/// (September: 42 audio minutes and known tokens).
fn stats() -> Stats {
    let mut stats = Stats::new();
    let (y, m) = THIS_MONTH;
    stats.months = Months::from_parts(Vec::new(), Usage::transcribed(600));
    stats.add(month(2026, 8), &Usage::transcribed(1_800));
    stats.add(month(2026, 8), &Usage::tokens(400_000, 100_000));
    stats.add(month(y, m), &Usage::transcribed(42 * 60));
    stats.add(month(y, m), &Usage::tokens(1_800_000, 600_000));
    stats
}

/// Cents of `micro` millionths of a dollar, half up: the rule of the cards, written out.
fn cents(micro: u64) -> u64 {
    (micro + 5_000) / 10_000
}

#[test]
fn the_row_sends_one_read_and_draws_nothing_until_the_store_answers() {
    let mut rig = device();
    let fx = open_card(&mut rig, 30_000);
    assert_eq!(rig.app.screen(), Screen::Costs);
    assert_eq!(reads(&fx), 1, "one read, from the app's own effect");
    assert_eq!(Rig::renders(&fx), 0, "the press waits for the numbers");
    assert_eq!(rig.app.rail(), Rail::Slim, "slim from the first frame");
    let fx = answer(&mut rig, 31_000, stats());
    assert!(Rig::renders(&fx) >= 1);
    assert_eq!(reads(&fx), 0);
}

#[test]
fn the_card_shows_this_month_and_the_total_split_by_service() {
    let mut rig = device();
    open_card(&mut rig, 30_000);
    answer(&mut rig, 31_000, stats());
    let view = card(&rig);
    // September: 42 min × $0.0045 = $0.189 and 1.8 M in × $0.10 + 0.6 M out × $0.50 = $0.48
    assert_eq!(view.month.tx_micro, 42 * 4_500);
    assert_eq!(view.month.org_micro, 180_000 + 300_000);
    assert_eq!(
        (view.month.tx(), view.month.org(), view.month.total()),
        (
            Cents(cents(189_000)),
            Cents(cents(480_000)),
            Cents(cents(189_000) + cents(480_000))
        )
    );
    assert_eq!(
        (view.month.tx().0, view.month.org().0, view.month.total().0),
        (19, 48, 67)
    );
    // everything: 30 + 42 + 10 min = 82 min of audio and 2.2 M in, 0.7 M out
    assert_eq!(view.total.tx_micro, 82 * 4_500);
    assert_eq!(view.total.org_micro, 220_000 + 350_000);
    assert_eq!(
        (view.total.tx().0, view.total.org().0, view.total.total().0),
        (
            cents(369_000),
            cents(570_000),
            cents(369_000) + cents(570_000)
        )
    );
    assert!(!view.any_estimated(), "every count is reported");
    assert_eq!(rig.app.labels().a, [None, Some(Label::Back)]);
}

#[test]
fn a_part_that_holds_an_estimate_is_flagged_alone() {
    let mut rig = device();
    open_card(&mut rig, 30_000);
    let mut counted = Stats::new();
    counted.add(month(2026, 8), &Usage::transcribed_est(600));
    counted.add(month(2026, 9), &Usage::transcribed(600));
    counted.add(month(2026, 9), &Usage::tokens(1_000, 1_000));
    answer(&mut rig, 31_000, counted);
    let view = card(&rig);
    assert!(
        !view.month.tx_estimated && !view.month.org_estimated,
        "this month is all reported"
    );
    assert!(view.total.tx_estimated, "an estimate in an older month");
    assert!(!view.total.org_estimated);
    assert!(view.any_estimated());
    assert!(view.total.estimated() && !view.month.estimated());
}

#[test]
fn an_empty_file_is_zero_and_the_amounts_follow_the_prices_in_force() {
    let mut rig = device();
    open_card(&mut rig, 30_000);
    answer(&mut rig, 31_000, Stats::new());
    let view = card(&rig);
    assert_eq!((view.month.total().0, view.total.total().0), (0, 0));
    rig.long(Button::A, 40_000);
    rig.long(Button::B, 42_000);
    assert_eq!(rig.app.screen(), Screen::Costs);
    answer(&mut rig, 43_000, stats());
    let reference = card(&rig).month.total();
    rig.app.set_prices(Prices {
        tx: MicroUsd::new(9_000),
        ..Prices::REFERENCE
    });
    let view = card(&rig);
    assert_eq!(view.month.tx_micro, 42 * 9_000);
    assert!(view.month.total() > reference, "twice the minute price");
}

#[test]
fn without_a_clock_this_month_is_the_one_everything_was_counted_in() {
    let mut late = boot();
    late.clock = ClockState::NotSet;
    let mut rig = Rig::new(late);
    rig.app.set_organise(false);
    rig.start(0);
    rig.load(1_000, 3);
    open_card(&mut rig, 30_000);
    let mut counted = Stats::new();
    counted.add(Month::FIRST, &Usage::transcribed(60));
    counted.add(month(2026, 9), &Usage::transcribed(120));
    answer(&mut rig, 31_000, counted);
    let view = card(&rig);
    assert_eq!(
        view.month.tx_micro, 4_500,
        "the month an unset clock counts in"
    );
    assert_eq!(view.total.tx_micro, 3 * 4_500);
}

#[test]
fn a_long_closes_the_card_and_it_asks_again_next_time() {
    let mut rig = device();
    open_card(&mut rig, 30_000);
    answer(&mut rig, 31_000, stats());
    let rows = tree::rows(SettingsLevel::Top, &rig.app.ui, rig.app.settings_present());
    let row = rows.iter().position(|key| *key == SettingKey::Costs);
    let fx = rig.long(Button::A, 40_000);
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
    assert_eq!(Some(rig.app.path().current().cursor), row);
    assert!(Rig::renders(&fx) >= 1);
    let fx = rig.long(Button::B, 42_000);
    assert_eq!(reads(&fx), 1, "the numbers of the last visit are gone");
    assert_eq!(Rig::renders(&fx), 0);
    assert_eq!(
        card(&rig).month.total().0,
        0,
        "nothing is kept over a visit"
    );
}

#[test]
fn an_answer_that_comes_after_the_card_is_gone_draws_nothing() {
    let mut rig = device();
    assert_eq!(rig.app.screen(), Screen::Home);
    let fx = answer(&mut rig, 5_000, stats());
    assert_eq!(Rig::renders(&fx), 0);
    assert_eq!(rig.app.screen(), Screen::Home);
}

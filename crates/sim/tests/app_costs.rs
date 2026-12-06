// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! `COSTS ›` in the whole device: the real `App` and the sim's store, `STATS.JSN` on an in-memory
//! card. The card is opened with the buttons, the app asks the store for the file (the card is
//! never read by the app), the frame is drawn once the answer is in, and the amounts are worked out
//! here in millionths of a dollar from the counts and the reference prices. The statistics page
//! showing the same numbers has its own tests.

mod common;

use common::org::{unstarted_org_device, MONDAY};
use common::{last_frame, open_settings, short};
use nota_core::settings::tree::{self, SettingsLevel};
use nota_core::stats::Stats;
use nota_core::usage::{Cents, Month, Usage};
use nota_core::view::{CostsView, SettingKey, ViewModel};
use nota_core::{Button, Screen};
use nota_sim::{card_with, ms, World};
use nota_storage::{stats, MemVfs};

/// The device's clock is Monday 2025-10-06, so this month is October 2025.
fn october() -> Month {
    Month::new(2025, 10).expect("a month")
}

fn september() -> Month {
    Month::new(2025, 9).expect("a month")
}

fn device(card: MemVfs) -> World {
    let mut world = unstarted_org_device(card, MONDAY, false, false);
    world.start();
    world.run_for(ms(2_000));
    world
}

/// A card whose `STATS.JSN` holds: October 42 audio minutes and 1.8 M input and 0.6 M output
/// tokens, September 40 minutes and 0.2 M and 0.1 M, and an older sum of 10 minutes folded.
fn card_with_usage() -> MemVfs {
    let mut card = card_with(&[]);
    let mut counted = Stats::new();
    counted.add(october(), &Usage::transcribed(42 * 60));
    counted.add(october(), &Usage::tokens(1_800_000, 600_000));
    counted.add(september(), &Usage::transcribed(40 * 60));
    counted.add(september(), &Usage::tokens(200_000, 100_000));
    counted.months = nota_core::usage::Months::from_parts(
        counted.months.months().to_vec(),
        Usage::transcribed(10 * 60),
    );
    stats::write(&mut card, &counted).expect("the card takes the file");
    card
}

/// Settings, the cursor on `COSTS ›`, B long.
fn open_card(world: &mut World) {
    open_settings(world);
    let rows = tree::rows(
        SettingsLevel::Top,
        &world.app.ui_settings(),
        world.app.settings_present(),
    );
    let row = rows
        .iter()
        .position(|key| *key == SettingKey::Costs)
        .expect("COSTS › is a row");
    while world.app.path().current().cursor < row {
        short(world, Button::B);
    }
    common::long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::Costs);
}

fn drawn(world: &World) -> CostsView {
    match last_frame(world) {
        ViewModel::Costs(view) => view,
        other => panic!("expected the COSTS card on the panel, got {other:?}"),
    }
}

/// Cents of `micro` millionths of a dollar, half up.
fn cents(micro: u64) -> u64 {
    (micro + 5_000) / 10_000
}

#[test]
fn the_card_shows_this_month_and_the_total_split_into_transcription_and_organising() {
    let mut world = device(card_with_usage());
    let before = world.card().snapshot();
    open_card(&mut world);
    let view = drawn(&world);

    // October: 42 min × 4 500 and 1.8 M × 0.10 + 0.6 M × 0.50; the total adds 40 + 10 minutes and
    // 0.2 M and 0.1 M tokens
    let month = (42 * 4_500, 1_800_000 / 10 + 600_000 / 2);
    let total = (92 * 4_500, 2_000_000 / 10 + 700_000 / 2);
    assert_eq!((view.month.tx_micro, view.month.org_micro), month);
    assert_eq!((view.total.tx_micro, view.total.org_micro), total);
    assert_eq!(
        (view.month.tx(), view.month.org()),
        (Cents(cents(month.0)), Cents(cents(month.1)))
    );
    assert_eq!(
        (view.total.tx(), view.total.org()),
        (Cents(cents(total.0)), Cents(cents(total.1)))
    );
    assert_eq!(view.month.total(), Cents(19 + 48));
    assert_eq!(view.total.total(), Cents(41 + 55));
    assert!(!view.any_estimated());
    assert_eq!(
        world.card().snapshot(),
        before,
        "the card is read, never written"
    );
}

#[test]
fn a_card_without_the_file_shows_zero_and_the_first_draw_waits_for_the_answer() {
    let mut world = device(card_with(&[]));
    let drawn_before = world.frames.items().len();
    open_card(&mut world);
    let view = drawn(&world);
    assert_eq!(
        (view.month.total(), view.total.total()),
        (Cents(0), Cents(0))
    );
    let on_the_card = world.frames.items()[drawn_before..]
        .iter()
        .filter(|f| matches!(f, ViewModel::Costs(_)))
        .count();
    assert_eq!(on_the_card, 1, "the card is drawn once, with its numbers");
}

#[test]
fn a_file_that_does_not_read_is_an_empty_card() {
    let card = card_with_usage();
    card.put(stats::STATS_PATH, b"not json at all");
    let mut world = device(card);
    open_card(&mut world);
    let view = drawn(&world);
    assert_eq!(
        (view.month.total(), view.total.total()),
        (Cents(0), Cents(0))
    );
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The prices end to end in virtual time: a save from the page is answered after the flash holds
//! it, the application runs with it and the data file carries it, a reboot reads it back, a price
//! equal to the reference is no key, an absent and a damaged key read the reference, and a reset
//! erases the keys.

mod common;

use common::device;
use nota_core::params::{MicroUsd, P_PRICE_IN, P_PRICE_OUT, P_PRICE_TX};
use nota_core::ports::Settings;
use nota_core::settings::SettingsChange;
use nota_core::usage::{Prices, StoredPrices, PRICE_TOKENS_MAX};
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_sim::{ms, World};
use nota_storage::Persistence;

fn save(world: &mut World, n: u32, change: SettingsChange) -> Option<WebReply> {
    world.request(WebEvent::Settings {
        ticket: Ticket::new(n),
        change,
    });
    world.run_for(ms(100));
    world.reply_to(Ticket::new(n))
}

fn changed() -> Prices {
    Prices {
        tx: MicroUsd::new(6_000),
        input: P_PRICE_IN,
        output: MicroUsd::new(750_000),
    }
}

#[test]
fn a_device_with_no_stored_prices_runs_with_the_reference_prices() {
    let world = device(true, true);
    assert_eq!(world.settings.stored_prices(), StoredPrices::default());
    assert_eq!(world.settings.clone().prices().unwrap(), Prices::REFERENCE);
    assert_eq!(world.app.prices(), &Prices::REFERENCE);
    assert_eq!(world.app.export_settings().prices, Prices::REFERENCE);
}

#[test]
fn a_save_is_written_applied_exported_and_read_back_after_a_reboot() {
    let mut world = device(true, true);
    assert_eq!(
        save(&mut world, 1, SettingsChange::Prices(changed())),
        Some(WebReply::Saved)
    );
    assert_eq!(world.app.prices(), &changed());
    assert_eq!(world.app.export_settings().prices, changed());
    // only the prices that differ from the reference are keys
    assert_eq!(
        world.settings.stored_prices(),
        StoredPrices {
            tx: Some(6_000),
            input: None,
            output: Some(750_000)
        }
    );

    let mut again = world.reboot(Persistence::Synced);
    again.start();
    again.run_for(ms(1_000));
    assert_eq!(again.app.prices(), &changed());
    assert_eq!(again.app.export_settings().prices, changed());
}

#[test]
fn the_same_save_twice_is_one_write() {
    let mut world = device(true, true);
    save(&mut world, 1, SettingsChange::Prices(changed()));
    let writes = world.settings.settings_writes();
    save(&mut world, 2, SettingsChange::Prices(changed()));
    assert_eq!(
        world.settings.settings_writes(),
        writes,
        "an equal value is not written"
    );
}

#[test]
fn the_reset_removes_the_keys_and_the_reference_is_in_force_again() {
    let mut world = device(true, true);
    save(&mut world, 1, SettingsChange::Prices(changed()));
    assert_ne!(world.settings.stored_prices(), StoredPrices::default());
    assert_eq!(
        save(&mut world, 2, SettingsChange::Prices(Prices::REFERENCE)),
        Some(WebReply::Saved)
    );
    assert_eq!(world.app.prices(), &Prices::REFERENCE);
    assert_eq!(world.settings.stored_prices(), StoredPrices::default());
}

#[test]
fn a_failed_write_is_answered_failed_and_changes_nothing() {
    let mut world = device(true, true);
    world.settings.set_failing(true);
    assert_eq!(
        save(&mut world, 1, SettingsChange::Prices(changed())),
        Some(WebReply::Failed)
    );
    assert_eq!(world.app.prices(), &Prices::REFERENCE);
    world.settings.set_failing(false);
    assert_eq!(world.settings.stored_prices(), StoredPrices::default());
}

#[test]
fn a_damaged_key_reads_as_the_reference_and_the_others_still_count() {
    let stored = StoredPrices {
        tx: Some(0),
        input: Some(PRICE_TOKENS_MAX.get() + 1),
        output: Some(900_000),
    };
    let mut world = device(true, true);
    world.settings = world.settings.clone().with_stored_prices(stored);
    let mut again = world.reboot(Persistence::Synced);
    again.start();
    again.run_for(ms(1_000));
    assert_eq!(
        again.app.prices(),
        &Prices {
            tx: P_PRICE_TX,
            input: P_PRICE_IN,
            output: MicroUsd::new(900_000),
        }
    );
    assert_ne!(again.app.prices().output, P_PRICE_OUT);
}

#[test]
fn a_reset_of_settings_erases_the_keys() {
    let mut world = device(true, true);
    save(&mut world, 1, SettingsChange::Prices(changed()));
    assert_ne!(world.settings.stored_prices(), StoredPrices::default());
    world.settings.erase_all();
    assert!(world.settings.is_blank());
    assert_eq!(world.settings.clone().prices().unwrap(), Prices::REFERENCE);
}

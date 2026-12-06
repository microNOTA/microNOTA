// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The outlet's settings end to end in virtual time: a save from the page is answered after the
//! flash holds it, the application runs with it, a reboot reads it back, the token is never in a
//! print, a device that never stored them reads the defaults and a reset erases the keys.

mod common;

use common::device;
use nota_core::outlet::derive::Switches;
use nota_core::outlet::settings::{
    validate_token, OutletForm, OutletSettings, OutletUrl, StoredOutlet,
};
use nota_core::outlet::wire::EventKind;
use nota_core::ports::Settings;
use nota_core::settings::SettingsChange;
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_sim::{ms, World};
use nota_storage::Persistence;

const URL: &str = "https://n8n.example.com/webhook/0123-secret-path";
const TOKEN: &str = "tok-4f9a-never-shown";

fn save(world: &mut World, n: u32, change: SettingsChange) -> Option<WebReply> {
    world.request(WebEvent::Settings {
        ticket: Ticket::new(n),
        change,
    });
    world.run_for(ms(100));
    world.reply_to(Ticket::new(n))
}

fn form() -> OutletForm {
    OutletForm {
        on: true,
        url: Some(OutletUrl::parse(URL).unwrap()),
        switches: Switches::ALL.with(EventKind::QuestionSettled, false),
        transcripts: false,
        audio: true,
        pull: false,
    }
}

#[test]
fn a_device_that_never_stored_them_reads_the_defaults() {
    let world = device(true, true);
    assert!(world.settings.stored_outlet() == StoredOutlet::default());
    assert_eq!(
        world.settings.clone().outlet().unwrap(),
        OutletSettings::DEFAULT
    );
    assert_eq!(world.app.outlet(), &OutletSettings::DEFAULT);
    assert_eq!(world.settings.clone().outlet_token().unwrap(), None);
}

#[test]
fn a_save_is_written_applied_and_read_back_after_a_reboot() {
    let mut world = device(true, true);
    assert_eq!(
        save(&mut world, 1, SettingsChange::Outlet(form())),
        Some(WebReply::Saved)
    );
    assert_eq!(world.app.outlet().form, form());
    assert!(!world.app.outlet().token_set);
    assert_eq!(world.settings.stored_outlet().on, Some(1));
    assert_eq!(world.settings.stored_outlet().url.as_deref(), Some(URL));
    assert_eq!(
        world.settings.stored_outlet().switches,
        Some(0x7f - 0x40 + 0x100)
    );

    let token = validate_token(TOKEN).unwrap();
    assert_eq!(
        save(&mut world, 2, SettingsChange::SetOutletToken(token)),
        Some(WebReply::Saved)
    );
    assert!(world.app.outlet().token_set);
    assert_eq!(world.settings.stored_outlet_token().as_deref(), Some(TOKEN));

    let mut again = world.reboot(Persistence::Synced);
    again.start();
    again.run_for(ms(1_000));
    assert_eq!(again.app.outlet().form, form());
    assert!(again.app.outlet().token_set);
    assert_eq!(
        again
            .settings
            .clone()
            .outlet_token()
            .unwrap()
            .unwrap()
            .expose(),
        TOKEN
    );
}

#[test]
fn the_same_save_twice_is_one_write_and_off_then_on_keeps_the_url() {
    let mut world = device(true, true);
    save(&mut world, 1, SettingsChange::Outlet(form()));
    let writes = world.settings.settings_writes();
    save(&mut world, 2, SettingsChange::Outlet(form()));
    assert_eq!(
        world.settings.settings_writes(),
        writes,
        "an equal value is not written"
    );

    let mut off = form();
    off.on = false;
    save(&mut world, 3, SettingsChange::Outlet(off));
    assert!(!world.app.outlet().form.on);
    assert_eq!(world.app.outlet().form.url, form().url, "the URL stays");
    save(&mut world, 4, SettingsChange::Outlet(form()));
    assert!(world.app.outlet().ready());
}

#[test]
fn removing_the_token_clears_the_flag_and_the_key() {
    let mut world = device(true, true);
    let token = validate_token(TOKEN).unwrap();
    save(&mut world, 1, SettingsChange::SetOutletToken(token));
    assert!(world.app.outlet().token_set);
    assert_eq!(
        save(&mut world, 2, SettingsChange::RemoveOutletToken),
        Some(WebReply::Saved)
    );
    assert!(!world.app.outlet().token_set);
    assert_eq!(world.settings.stored_outlet_token(), None);
    // Removing what is not there is not an error.
    assert_eq!(
        save(&mut world, 3, SettingsChange::RemoveOutletToken),
        Some(WebReply::Saved)
    );
}

#[test]
fn a_failed_write_is_answered_failed_and_changes_nothing() {
    let mut world = device(true, true);
    world.settings.set_failing(true);
    assert_eq!(
        save(&mut world, 1, SettingsChange::Outlet(form())),
        Some(WebReply::Failed)
    );
    assert_eq!(world.app.outlet(), &OutletSettings::DEFAULT);
    let token = validate_token(TOKEN).unwrap();
    assert_eq!(
        save(&mut world, 2, SettingsChange::SetOutletToken(token)),
        Some(WebReply::Failed)
    );
    assert!(!world.app.outlet().token_set);
}

#[test]
fn the_token_is_in_no_debug_print_of_the_settings_or_the_store() {
    let mut world = device(true, true);
    let token = validate_token(TOKEN).unwrap();
    save(&mut world, 1, SettingsChange::SetOutletToken(token));
    save(&mut world, 2, SettingsChange::Outlet(form()));
    assert!(!format!("{:?}", world.app.outlet()).contains(TOKEN));
    assert!(!format!("{:?}", world.settings).contains(TOKEN));
    assert!(!world.settings.snapshot().contains(TOKEN));
    assert!(!format!("{:?}", world.settings.stored_outlet()).contains(TOKEN));
}

#[test]
fn a_reset_of_settings_erases_the_four_keys() {
    let mut world = device(true, true);
    save(&mut world, 1, SettingsChange::Outlet(form()));
    save(
        &mut world,
        2,
        SettingsChange::SetOutletToken(validate_token(TOKEN).unwrap()),
    );
    assert!(!world.settings.is_blank());
    world.settings.erase_all();
    assert!(world.settings.is_blank());
    assert_eq!(
        world.settings.clone().outlet().unwrap(),
        OutletSettings::DEFAULT
    );
    assert_eq!(world.settings.clone().outlet_token().unwrap(), None);
}

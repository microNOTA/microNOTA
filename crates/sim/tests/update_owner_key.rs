// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The owner's own signing key on an open device, end to end in virtual time: the page's change is written to `key.owner` and answered,
//! `ABOUT ›` lists the key at once, a removal takes it away, a chip with secure boot on refuses both and keeps nothing, a card file that
//! was refused for its key is looked at again (the reported list is forgotten), and the key survives a reboot.

mod common;

use common::device;
use nota_core::about::KeyName;
use nota_core::chip::{ChipState, Fuses};
use nota_core::settings::SettingsChange;
use nota_core::update::flow::store::{BadFiles, Write};
use nota_core::update::keys::OwnerKey;
use nota_core::update::version::Version;
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_sim::{ms, UpdateJobLog, World};
use nota_storage::Persistence;

fn owner() -> OwnerKey {
    OwnerKey::parse(include_str!("../../core/tests/fixtures/sig/key1.pub.pem")).expect("a key")
}

fn other() -> OwnerKey {
    OwnerKey::parse(include_str!("../../core/tests/fixtures/sig/key2.pub.pem")).expect("a key")
}

fn ask(world: &mut World, n: u32, change: SettingsChange) -> Option<WebReply> {
    world.request(WebEvent::Settings {
        ticket: Ticket::new(n),
        change,
    });
    world.run_for(ms(100));
    world.reply_to(Ticket::new(n))
}

fn listed(world: &World) -> Option<[u8; 32]> {
    world
        .app
        .about_facts()
        .and_then(|about| about.owner())
        .map(|key| key.digest)
}

#[test]
fn a_key_is_stored_listed_replaced_and_removed() {
    let mut world = device(true, true);
    assert_eq!(listed(&world), None);
    assert_eq!(
        ask(&mut world, 1, SettingsChange::SetOwnerKey(owner())),
        Some(WebReply::Saved)
    );
    assert_eq!(world.settings.owner_key(), Some(owner()));
    assert_eq!(listed(&world), Some(owner().digest()));
    assert_eq!(
        world.app.about_facts().map(|about| about.keys.len()),
        Some(3)
    );

    assert_eq!(
        ask(&mut world, 2, SettingsChange::SetOwnerKey(other())),
        Some(WebReply::Saved)
    );
    assert_eq!(listed(&world), Some(other().digest()), "replaced");

    assert_eq!(
        ask(&mut world, 3, SettingsChange::RemoveOwnerKey),
        Some(WebReply::Saved)
    );
    assert_eq!(world.settings.owner_key(), None);
    assert_eq!(listed(&world), None);
    assert_eq!(
        ask(&mut world, 4, SettingsChange::RemoveOwnerKey),
        Some(WebReply::Saved),
        "removing an absent key is no error"
    );
}

#[test]
fn a_failed_write_keeps_the_list_as_it_was() {
    let mut world = device(true, true);
    world.settings.set_failing(true);
    assert_eq!(
        ask(&mut world, 1, SettingsChange::SetOwnerKey(owner())),
        Some(WebReply::Failed)
    );
    assert_eq!(listed(&world), None);
}

#[test]
fn a_chip_with_secure_boot_on_takes_no_key_from_the_page() {
    let mut world = World::new(common::boot(true, true), Some(nota_sim::card_with(&[])));
    let mut about = nota_sim::world::about_facts();
    about.chip = Some(ChipState::from_fuses(&Fuses {
        secure_boot_en: true,
        ..Fuses::default()
    }));
    about.keys = Vec::new();
    world.about = about;
    world.start();
    world.run_for(ms(1_000));
    assert_eq!(
        ask(&mut world, 1, SettingsChange::SetOwnerKey(owner())),
        Some(WebReply::Failed)
    );
    assert_eq!(world.settings.owner_key(), None, "nothing was written");
    assert_eq!(
        ask(&mut world, 2, SettingsChange::RemoveOwnerKey),
        Some(WebReply::Failed)
    );
    assert_eq!(listed(&world), None);
}

#[test]
fn the_key_survives_a_reboot_and_a_reset_erase_takes_it() {
    let mut world = device(true, true);
    ask(&mut world, 1, SettingsChange::SetOwnerKey(owner()));
    let mut again = world.reboot(Persistence::Synced);
    again.start();
    again.run_for(ms(1_000));
    assert_eq!(again.settings.owner_key(), Some(owner()));
    again.settings.erase_all();
    assert_eq!(again.settings.owner_key(), None);
}

#[test]
fn a_new_key_forgets_the_reported_card_files_and_scans_the_card_again() {
    let mut world = device(true, true);
    world.update_run = Some(Version::parse("0.1.0").expect("version"));
    Write::Bad(BadFiles::default().with([7; 32]))
        .commit(&mut world.upd_kv.clone())
        .expect("seeded");
    world.start();
    world.run_for(ms(2_000));
    let reported = |world: &World| {
        world
            .app
            .update_parts()
            .expect("the update state")
            .flow
            .state()
            .bad_files
            .len()
    };
    assert_eq!(reported(&world), 1);
    let scans = |world: &World| {
        world
            .update_jobs
            .iter()
            .filter(|job| matches!(job, UpdateJobLog::Scan))
            .count()
    };
    let before = scans(&world);
    assert_eq!(
        ask(&mut world, 1, SettingsChange::SetOwnerKey(owner())),
        Some(WebReply::Saved)
    );
    world.run_for(ms(2_000));
    assert_eq!(reported(&world), 0, "forgotten in the application");
    assert!(world.upd_kv.writes().contains(&"upd.bad"));
    assert_eq!(
        scans(&world),
        before + 1,
        "the card file is looked at again"
    );
    assert!(listed(&world).is_some());
    let name = world
        .app
        .about_facts()
        .and_then(|about| about.owner())
        .map(|key| key.name);
    assert_eq!(name, Some(KeyName::Owner));
}

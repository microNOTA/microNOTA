// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The page password's and the API tokens' keys end to end in virtual time: a save from the page is
//! answered after the flash holds it, a reboot reads it back, an absent key reads as none, a
//! damaged `pwh` is an error (the page stays closed), removing the password takes the tokens, a
//! reset erases both and no print holds a hash or a token.

mod common;

use common::device;
use nota_core::auth::hash::sha256;
use nota_core::auth::{check_password, make_token, token_hash, PasswordHash, Tokens};
use nota_core::ports::{Settings, SettingsError};
use nota_core::settings::SettingsChange;
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_sim::{ms, World};
use nota_storage::Persistence;

const PASSWORD: &str = "marker-password-4f9a";

fn save(world: &mut World, n: u32, change: SettingsChange) -> Option<WebReply> {
    world.request(WebEvent::Settings {
        ticket: Ticket::new(n),
        change,
    });
    world.run_for(ms(100));
    world.reply_to(Ticket::new(n))
}

fn hash() -> PasswordHash {
    PasswordHash::new(PASSWORD, [5; 16], 3).unwrap()
}

fn tokens() -> Tokens {
    let mut tokens = Tokens::new();
    let text = make_token([7; 20]);
    tokens.add("laptop", token_hash(&text), 1_000).unwrap();
    tokens.add("phone", sha256(b"other"), 2_000).unwrap();
    tokens
}

#[test]
fn a_device_that_never_stored_them_has_no_password_and_no_tokens() {
    let world = device(true, true);
    let mut settings = world.settings.clone();
    assert_eq!(settings.password().unwrap(), None);
    assert!(settings.api_tokens().unwrap().is_empty());
    assert_eq!(world.settings.stored_pwh(), None);
    assert_eq!(world.settings.stored_apitok(), None);
}

#[test]
fn a_password_and_tokens_are_written_and_read_back_after_a_reboot() {
    let mut world = device(true, true);
    assert_eq!(
        save(&mut world, 1, SettingsChange::SetPassword(hash())),
        Some(WebReply::Saved)
    );
    assert_eq!(
        save(&mut world, 2, SettingsChange::ApiTokens(tokens())),
        Some(WebReply::Saved)
    );
    assert_eq!(world.settings.stored_pwh().unwrap().len(), 53);
    assert_eq!(world.settings.stored_apitok().unwrap().len(), 2 + 2 * 65);

    let mut again = world.reboot(Persistence::Synced);
    again.start();
    again.run_for(ms(1_000));
    let mut settings = again.settings.clone();
    let read = settings
        .password()
        .unwrap()
        .expect("the password is stored");
    assert!(check_password(&read, PASSWORD));
    assert!(!check_password(&read, "another one"));
    assert_eq!(settings.api_tokens().unwrap(), tokens());
}

#[test]
fn the_same_value_twice_is_one_write() {
    let mut world = device(true, true);
    save(&mut world, 1, SettingsChange::SetPassword(hash()));
    save(&mut world, 2, SettingsChange::ApiTokens(tokens()));
    let writes = world.settings.settings_writes();
    save(&mut world, 3, SettingsChange::SetPassword(hash()));
    save(&mut world, 4, SettingsChange::ApiTokens(tokens()));
    assert_eq!(world.settings.settings_writes(), writes);
    let mut used = tokens();
    used.touch(0, 5_000);
    save(&mut world, 5, SettingsChange::ApiTokens(used));
    assert_eq!(
        world.settings.settings_writes(),
        writes + 1,
        "a later used time is one write"
    );
}

#[test]
fn removing_the_password_takes_every_token_with_it() {
    let mut world = device(true, true);
    save(&mut world, 1, SettingsChange::SetPassword(hash()));
    save(&mut world, 2, SettingsChange::ApiTokens(tokens()));
    assert_eq!(
        save(&mut world, 3, SettingsChange::RemovePassword),
        Some(WebReply::Saved)
    );
    assert_eq!(world.settings.stored_pwh(), None);
    assert_eq!(world.settings.stored_apitok(), None);
    let mut settings = world.settings.clone();
    assert_eq!(settings.password().unwrap(), None);
    assert!(settings.api_tokens().unwrap().is_empty());
    // Removing what is not there is not an error.
    assert_eq!(
        save(&mut world, 4, SettingsChange::RemovePassword),
        Some(WebReply::Saved)
    );
}

#[test]
fn an_empty_set_of_tokens_removes_the_key() {
    let mut world = device(true, true);
    save(&mut world, 1, SettingsChange::ApiTokens(tokens()));
    assert!(world.settings.stored_apitok().is_some());
    save(&mut world, 2, SettingsChange::ApiTokens(Tokens::new()));
    assert_eq!(world.settings.stored_apitok(), None);
}

#[test]
fn a_damaged_pwh_is_an_error_and_a_damaged_apitok_is_none() {
    let good = hash().encode();
    let blob = tokens().encode();
    let cases: [(&[u8], &[u8]); 4] = [
        (&good[..52], &blob[..blob.len() - 1]),
        (&[], &[]),
        (&[0xff; 53], &[0xff; 197]),
        (&[0; 60], &[0; 300]),
    ];
    for (pwh, apitok) in cases {
        let world = device(true, true);
        let mut settings = world
            .settings
            .clone()
            .with_auth_blobs(Some(pwh), Some(apitok));
        assert_eq!(
            settings.password(),
            Err(SettingsError::Corrupt),
            "pwh {} bytes",
            pwh.len()
        );
        assert!(
            settings.api_tokens().unwrap().is_empty(),
            "apitok {} bytes",
            apitok.len()
        );
    }
}

#[test]
fn a_failed_write_is_answered_failed_and_stores_nothing() {
    let mut world = device(true, true);
    world.settings.set_failing(true);
    assert_eq!(
        save(&mut world, 1, SettingsChange::SetPassword(hash())),
        Some(WebReply::Failed)
    );
    assert_eq!(
        save(&mut world, 2, SettingsChange::ApiTokens(tokens())),
        Some(WebReply::Failed)
    );
    assert_eq!(
        save(&mut world, 3, SettingsChange::RemovePassword),
        Some(WebReply::Failed)
    );
    world.settings.set_failing(false);
    assert_eq!(world.settings.stored_pwh(), None);
    assert_eq!(world.settings.stored_apitok(), None);
}

#[test]
fn a_reset_of_settings_erases_both_keys() {
    let mut world = device(true, true);
    save(&mut world, 1, SettingsChange::SetPassword(hash()));
    save(&mut world, 2, SettingsChange::ApiTokens(tokens()));
    assert!(!world.settings.is_blank());
    world.settings.erase_all();
    assert!(world.settings.is_blank());
    let mut settings = world.settings.clone();
    assert_eq!(settings.password().unwrap(), None);
    assert!(settings.api_tokens().unwrap().is_empty());
}

#[test]
fn no_print_holds_a_hash_a_token_or_the_password() {
    let mut world = device(true, true);
    let text = make_token([7; 20]);
    save(&mut world, 1, SettingsChange::SetPassword(hash()));
    save(&mut world, 2, SettingsChange::ApiTokens(tokens()));
    let hex_hash: String = hash().encode().iter().map(|b| format!("{b:02x}")).collect();
    let prints = [
        format!("{:?}", world.settings),
        world.settings.snapshot(),
        format!("{:?}", SettingsChange::SetPassword(hash())),
        format!("{:?}", SettingsChange::ApiTokens(tokens())),
    ];
    for print in prints {
        assert!(!print.contains(PASSWORD) && !print.contains(&text));
        assert!(!print.contains(&hex_hash));
        assert!(!print.contains("laptop"), "no token name: {print}");
        assert!(!print.contains(&format!("{:?}", hash().encode())));
    }
}

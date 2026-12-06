// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Adopting a card another device encrypted: a device that was reset without its card finds the card encrypted by a key it no longer has; the page
//! takes the recovery code of the owner's note, the store thread's fake checks it against the card's header, and a match turns encryption on with
//! that key and shows the memos that were on the card, byte for byte. A code of another card, a typo and a card of another kind are refused and
//! nothing is written.

mod common;

use common::*;
use nota_core::app::{Effect, Screen, StoreCmd};
use nota_core::boot::ResetScope;
use nota_core::cardcrypt::{
    CardAsk, CardFailure, CardRefusal, CardReply, CardSecret, CardSetting, Typed, Unreadable,
};
use nota_core::lock::input::{Pattern, Pin, Symbol};
use nota_core::lock::policy::{LockRecord, Wipe, SALT_LEN};
use nota_core::view::{MemoCount, ToastKind, ViewModel};
use nota_core::web::{Ticket, WebEvent};
use nota_sim::{card_with, ms, World};
use nota_storage::{MemVfs, Persistence};

const T: Ticket = Ticket::new(11);

fn secret() -> CardSecret {
    CardSecret::from_bytes([0x42; 16])
}

fn memos_card() -> MemVfs {
    card_with(&[(1, recording_bytes(30)), (2, recording_bytes(30))])
}

fn ask(world: &mut World, code: &str) -> Vec<CardReply> {
    let before = world.card_replies.len();
    world.request(WebEvent::Card {
        ticket: T,
        ask: CardAsk::Adopt(Typed(code.to_string())),
    });
    world.run_for(ms(300));
    world.card_replies.items()[before..]
        .iter()
        .map(|(_, reply)| reply.clone())
        .collect()
}

/// The owner's device before the reset: encryption on with `secret()`, two memos on the card; reset without the card, and the next start.
fn reset_device() -> World {
    let mut world = World::new(boot(true, false), Some(memos_card()));
    nota_core::ports::Settings::set_setup_done(&mut world.settings.clone()).expect("the mark");
    for write in CardSetting::turn_on(secret()) {
        world.card_setting.apply(&write);
    }
    world.card_header = true;
    world.start();
    world.run_for(ms(3_000));
    world.request(WebEvent::Reset {
        ticket: T,
        scope: ResetScope::Device,
    });
    world.run_for(ms(200));
    let next = world.reset_boot(Persistence::Written, None);
    let mut woken = next.wake(Persistence::Written);
    woken.start();
    woken.run_for(ms(3_000));
    assert_eq!(woken.app.card_unreadable(), Some(Unreadable::AnotherDevice));
    assert!(!woken.app.card_encrypted());
    woken
}

fn memos(world: &World) -> MemoCount {
    match last_frame(world) {
        ViewModel::Home(view) => view.memos,
        ViewModel::Toast { under, .. } => match *under {
            ViewModel::Home(view) => view.memos,
            other => panic!("expected Home, got {other:?}"),
        },
        other => panic!("expected Home, got {other:?}"),
    }
}

#[test]
fn the_cards_own_code_opens_it_with_its_memos_and_encryption_is_on() {
    let mut world = reset_device();
    let files = world.card().snapshot();
    assert_eq!(
        ask(&mut world, &secret().recovery_text()),
        [CardReply::Adopted]
    );
    assert!(world.app.card_encrypted());
    assert_eq!(world.card_setting.secret(), Some(&secret()));
    assert_eq!(
        world.card().snapshot(),
        files,
        "nothing was erased or written"
    );
    assert_eq!(world.card_erases, 0);
    assert_eq!(world.app.card_unreadable(), None);
    assert!(matches!(
        world.app.view(),
        ViewModel::Toast { toast, .. } if toast.kind == ToastKind::CardAdopted
    ));
    world.run_for(ms(6_000));
    assert!(world.selected().is_some(), "the card's memos are listed");
    assert_eq!(memos(&world), MemoCount::Count(2));
}

#[test]
fn the_adoption_survives_a_wake() {
    let mut world = reset_device();
    assert_eq!(
        ask(&mut world, &secret().recovery_text()),
        [CardReply::Adopted]
    );
    let mut woken = world.wake(Persistence::Written);
    woken.start();
    woken.run_for(ms(3_000));
    assert!(woken.app.card_encrypted());
    assert_eq!(woken.app.card_unreadable(), None);
    assert!(woken.selected().is_some());
}

#[test]
fn a_code_of_another_card_is_refused_and_nothing_is_written() {
    let mut world = reset_device();
    let files = world.card().snapshot();
    let setting = world.card_setting.clone();
    let other = CardSecret::from_bytes([0x43; 16]);
    assert_eq!(
        ask(&mut world, &other.recovery_text()),
        [CardReply::WrongCode]
    );
    assert_eq!(world.card_setting, setting, "no key was stored");
    assert!(!world.app.card_encrypted());
    assert_eq!(world.card().snapshot(), files);
    assert_eq!(world.app.card_unreadable(), Some(Unreadable::AnotherDevice));
    // the right code still works afterwards
    assert_eq!(
        ask(&mut world, &secret().recovery_text()),
        [CardReply::Adopted]
    );
}

#[test]
fn a_typo_is_no_code_and_the_store_thread_is_not_asked() {
    let mut world = reset_device();
    let mut typo = secret().recovery_text().into_bytes();
    typo[1] = if typo[1] == b'2' { b'3' } else { b'2' };
    let jobs = |world: &World| {
        world
            .asked()
            .iter()
            .filter(|e| matches!(e, Effect::Store(StoreCmd::Card(_))))
            .count()
    };
    let before = jobs(&world);
    assert_eq!(
        ask(&mut world, &String::from_utf8(typo).unwrap()),
        [CardReply::BadCode]
    );
    assert_eq!(jobs(&world), before, "no job was handed to the card");
    assert!(!world.app.card_encrypted());
}

#[test]
fn a_card_that_is_not_another_devices_cannot_be_adopted() {
    for case in [None, Some(Unreadable::Plain), Some(Unreadable::Unknown)] {
        let mut world = World::new(boot(true, false), Some(memos_card()));
        nota_core::ports::Settings::set_setup_done(&mut world.settings.clone()).expect("the mark");
        world.card_case = case;
        world.start();
        world.run_for(ms(3_000));
        assert_eq!(
            ask(&mut world, &secret().recovery_text()),
            [CardReply::Refused(CardRefusal::NotAdoptable)],
            "{case:?}"
        );
        assert!(!world.app.card_encrypted());
    }
}

#[test]
fn a_card_that_fails_to_mount_after_a_good_code_leaves_the_settings_alone() {
    let mut world = reset_device();
    world.card_fails = Some(CardFailure::Failed);
    let setting = world.card_setting.clone();
    assert_eq!(
        ask(&mut world, &secret().recovery_text()),
        [CardReply::Refused(CardRefusal::Failed)]
    );
    assert_eq!(world.card_setting, setting);
    assert_eq!(world.app.card_unreadable(), Some(Unreadable::AnotherDevice));
}

#[test]
fn while_the_device_is_locked_nothing_is_adopted() {
    let record = LockRecord::setup(
        &Pattern::new(&[Symbol::A, Symbol::Both, Symbol::B, Symbol::B]),
        [7; SALT_LEN],
        &Pin::new(&[1, 3, 3, 7]).expect("a pin"),
        [9; SALT_LEN],
        Wipe::OFF,
        false,
    )
    .expect("a lock");
    let mut world = World::new(boot(true, false), Some(memos_card()));
    world.lock = Some(record.to_raw());
    world.card_case = Some(Unreadable::AnotherDevice);
    world.card_foreign = Some(secret());
    nota_core::ports::Settings::set_setup_done(&mut world.settings.clone()).expect("the mark");
    world.start();
    world.run_for(ms(3_000));
    assert_eq!(world.app.screen(), Screen::Locked);
    let setting = world.card_setting.clone();
    assert_eq!(
        ask(&mut world, &secret().recovery_text()),
        [CardReply::Refused(CardRefusal::Locked)]
    );
    assert_eq!(world.card_setting, setting);
}

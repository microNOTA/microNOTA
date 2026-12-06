// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Turning card encryption on and off in the `World`: the page asks, the store thread's fake draws, formats (the card is emptied) and
//! writes `card.on` and `card.key` in their real order, and the device shows the formatting card and then the ready toast.

mod common;

use common::*;
use nota_core::app::Effect;
use nota_core::cardcrypt::{
    CardAsk, CardFailure, CardFormat, CardRefusal, CardReply, CardSecret, Code, Typed,
};
use nota_core::view::{ToastKind, ViewModel};
use nota_core::web::{Ticket, WebEvent};
use nota_sim::{ms, World};

const T: Ticket = Ticket::new(5);

fn ask(world: &mut World, ask: CardAsk) -> Vec<CardReply> {
    let before = world.card_replies.len();
    world.request(WebEvent::Card { ticket: T, ask });
    world.run_for(ms(200));
    world.card_replies.items()[before..]
        .iter()
        .map(|(_, reply)| reply.clone())
        .collect()
}

/// The code the page was given, after `Begin`.
fn begin(world: &mut World) -> String {
    match ask(world, CardAsk::Begin(CardFormat::Encrypted)).as_slice() {
        [CardReply::Code(Code(code))] => code.clone(),
        other => panic!("expected the code, got {other:?}"),
    }
}

fn tail(code: &str) -> CardAsk {
    let symbols: String = code.chars().filter(|c| *c != '-').collect();
    CardAsk::Confirm(Typed(symbols[symbols.len() - 7..].to_string()))
}

fn shown(world: &World) -> ViewModel {
    world.app.view()
}

fn toast_of(world: &World) -> Option<ToastKind> {
    match shown(world) {
        ViewModel::Toast { toast, .. } => Some(toast.kind),
        _ => None,
    }
}

#[test]
fn the_page_turns_encryption_on_and_the_card_starts_empty() {
    let mut world = ready();
    assert!(!world.app.card_encrypted());
    assert!(world.selected().is_some(), "the card holds memos");
    let code = begin(&mut world);
    assert_eq!(code, CardSecret::from_bytes([1; 16]).recovery_text());
    assert!(
        !world.card_setting.encrypted(),
        "nothing is stored before the confirm"
    );

    world.card_held = true;
    assert_eq!(
        ask(&mut world, tail(&code)),
        [CardReply::Started],
        "the typed tail passed"
    );
    assert!(matches!(shown(&world), ViewModel::CardBusy(_)));
    assert!(
        world.card_setting.encrypted(),
        "the key and the flag are written before the erase"
    );
    world.run_for(ms(600_000));
    assert!(
        matches!(shown(&world), ViewModel::CardBusy(_)),
        "the held job neither ends nor lets the device sleep"
    );

    world.release_card();
    world.run_for(ms(2_000));
    assert!(world.app.card_encrypted());
    assert_eq!(
        toast_of(&world),
        Some(ToastKind::CardReady(CardFormat::Encrypted))
    );
    assert_eq!(world.selected(), None, "the card is empty");
}

#[test]
fn a_mistyped_tail_starts_nothing() {
    let mut world = ready();
    begin(&mut world);
    let replies = ask(&mut world, CardAsk::Confirm(Typed("AAAAAAA".into())));
    assert_eq!(replies, [CardReply::Mismatch]);
    assert!(!world.card_setting.encrypted());
    assert!(!matches!(shown(&world), ViewModel::CardBusy(_)));
    assert!(!world.effects.items().iter().any(|e| matches!(
        e,
        Effect::Store(nota_core::app::StoreCmd::Card(
            nota_core::cardcrypt::CardJob::TurnOn(_)
        ))
    )));
}

#[test]
fn turning_it_off_empties_the_card_and_destroys_the_key() {
    let mut world = ready();
    let code = begin(&mut world);
    ask(&mut world, tail(&code));
    world.run_for(ms(2_000));
    assert!(world.app.card_encrypted());
    world.run_for(ms(10_000));

    assert_eq!(
        ask(&mut world, CardAsk::Begin(CardFormat::Plain)),
        [CardReply::Started]
    );
    world.run_for(ms(2_000));
    assert!(!world.app.card_encrypted());
    assert!(!world.card_setting.encrypted());
    assert_eq!(world.card_setting.secret(), None, "the key is gone");
    assert_eq!(
        toast_of(&world),
        Some(ToastKind::CardReady(CardFormat::Plain))
    );
    assert_eq!(
        ask(&mut world, CardAsk::Begin(CardFormat::Plain)),
        [CardReply::Refused(CardRefusal::AlreadyThere)]
    );
}

#[test]
fn a_job_that_fails_after_the_key_was_written_leaves_the_device_saying_on() {
    let mut world = ready();
    let code = begin(&mut world);
    world.card_fails = Some(CardFailure::Failed);
    ask(&mut world, tail(&code));
    world.run_for(ms(2_000));
    assert_eq!(
        toast_of(&world),
        Some(ToastKind::CardFailed(CardFailure::Failed))
    );
    assert!(
        world.app.card_encrypted(),
        "the settings say on: Format encrypted is the way on"
    );
    assert!(world.card_setting.encrypted());
}

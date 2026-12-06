// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Adopting a card another device encrypted with its recovery code: who may ask, what the device does with a typed
//! code before it asks the store thread, the answers to the page, what the end changes, and that no code is kept or printed.

use super::*;
use crate::cardcrypt::{
    CardAsk, CardEvent, CardFailure, CardJob, CardRefusal, CardReply, CardSecret, Typed, Unreadable,
};
use crate::list::Select;
use crate::nav::DialogKind;
use crate::view::ToastKind;
use crate::web::{Ticket, WebEvent};

const T: Ticket = Ticket::new(52);

fn secret() -> CardSecret {
    CardSecret::from_bytes(std::array::from_fn(|i| i as u8 + 7))
}

/// Web mode on over a card the store thread refused as another device's.
fn rig(encrypted: bool) -> Rig {
    let mut rig = Rig::with_list(3, 1_000);
    rig.app.set_card_encrypted(encrypted);
    rig.chord_short(2_000);
    assert!(rig.app.web().is_on());
    rig.store(2_500, StoreEvent::CardRefused(Unreadable::AnotherDevice));
    rig
}

fn ask(rig: &mut Rig, t: u64, code: &str) -> Vec<Effect> {
    rig.send(
        t,
        Event::Web(WebEvent::Card {
            ticket: T,
            ask: CardAsk::Adopt(Typed(code.to_string())),
        }),
    )
}

fn card(rig: &mut Rig, t: u64, event: CardEvent) -> Vec<Effect> {
    rig.store(t, StoreEvent::Card(event))
}

fn jobs(fx: &[Effect]) -> Vec<CardJob> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Card(job)) => Some(job.clone()),
            _ => None,
        })
        .collect()
}

fn replies(fx: &[Effect]) -> Vec<CardReply> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::WebCard(T, reply) => Some(reply.clone()),
            _ => None,
        })
        .collect()
}

fn asked(rig: &mut Rig, t: u64) -> Vec<Effect> {
    let fx = ask(rig, t, &secret().recovery_text());
    assert_eq!(jobs(&fx), [CardJob::Adopt(Box::new(secret()))], "{fx:?}");
    assert!(replies(&fx).is_empty(), "the answer waits for the card");
    fx
}

#[test]
fn a_good_code_goes_to_the_store_thread_and_the_answer_waits_for_the_card() {
    for encrypted in [false, true] {
        let mut rig = rig(encrypted);
        asked(&mut rig, 3_000);
    }
}

#[test]
fn a_code_in_lower_case_and_without_dashes_is_the_same_code() {
    let mut rig = rig(false);
    let typed = secret().recovery_text().to_lowercase().replace('-', "");
    let fx = ask(&mut rig, 3_000, &typed);
    assert_eq!(jobs(&fx), [CardJob::Adopt(Box::new(secret()))]);
}

#[test]
fn what_is_no_code_is_answered_here_and_the_card_is_not_asked() {
    let mut rig = rig(false);
    let good = secret().recovery_text();
    let mut typo = good.clone().into_bytes();
    typo[0] = if typo[0] == b'7' { b'8' } else { b'7' };
    for text in [
        String::new(),
        "AAAA".to_string(),
        "I O U L ILOU-ILOU-ILOU-ILOU-ILOU-ILOU-ILO".to_string(),
        String::from_utf8(typo).unwrap(),
        format!("{good}-0000"),
    ] {
        let fx = ask(&mut rig, 3_000, &text);
        assert_eq!(replies(&fx), [CardReply::BadCode], "{text:?}");
        assert!(jobs(&fx).is_empty(), "{text:?}");
    }
}

#[test]
fn only_a_card_the_store_thread_called_another_devices_may_be_adopted() {
    for (case, note) in [
        (None, "no card refused yet"),
        (Some(Unreadable::Plain), "a plain card"),
        (Some(Unreadable::Unknown), "a blank or damaged card"),
    ] {
        let mut rig = Rig::with_list(3, 1_000);
        rig.chord_short(2_000);
        if let Some(case) = case {
            rig.store(2_500, StoreEvent::CardRefused(case));
        }
        let fx = ask(&mut rig, 3_000, &secret().recovery_text());
        assert_eq!(
            replies(&fx),
            [CardReply::Refused(CardRefusal::NotAdoptable)],
            "{note}"
        );
        assert!(jobs(&fx).is_empty(), "{note}");
    }
}

#[test]
fn the_other_refusals_come_first_in_their_order() {
    let mut rig = rig(false);
    asked(&mut rig, 3_000);
    let fx = ask(&mut rig, 3_100, &secret().recovery_text());
    assert_eq!(replies(&fx), [CardReply::Refused(CardRefusal::Busy)]);
    for other in [
        CardAsk::Cancel,
        CardAsk::Confirm(Typed("ABCDEFG".into())),
        CardAsk::Begin(crate::cardcrypt::CardFormat::Encrypted),
    ] {
        let fx = rig.send(
            3_200,
            Event::Web(WebEvent::Card {
                ticket: T,
                ask: other.clone(),
            }),
        );
        assert_eq!(
            replies(&fx),
            [CardReply::Refused(CardRefusal::Busy)],
            "{other:?}"
        );
    }
}

#[test]
fn the_match_turns_encryption_on_reads_the_card_and_answers_the_page() {
    let mut rig = rig(false);
    asked(&mut rig, 3_000);
    let fx = card(&mut rig, 3_400, CardEvent::Adopted);
    assert_eq!(replies(&fx), [CardReply::Adopted]);
    assert!(rig.app.card_encrypted());
    assert_eq!(rig.app.card_unreadable(), None);
    assert!(
        has(
            &fx,
            &Effect::Store(StoreCmd::LoadList {
                select: Select::First
            })
        ),
        "{fx:?}"
    );
    match rig.view() {
        ViewModel::Toast { toast, .. } => assert_eq!(toast.kind, ToastKind::CardAdopted),
        other => panic!("expected the toast, got {other:?}"),
    }
    let again = ask(&mut rig, 4_000, &secret().recovery_text());
    assert_eq!(
        replies(&again),
        [CardReply::Refused(CardRefusal::NotAdoptable)],
        "the card is adopted: there is nothing to adopt"
    );
}

#[test]
fn a_wrong_code_changes_nothing_and_the_card_stays_offered() {
    let mut rig = rig(false);
    asked(&mut rig, 3_000);
    let fx = card(&mut rig, 3_400, CardEvent::WrongCode);
    assert_eq!(replies(&fx), [CardReply::WrongCode]);
    assert!(!rig.app.card_encrypted());
    assert_eq!(rig.app.card_unreadable(), Some(Unreadable::AnotherDevice));
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::Store(StoreCmd::LoadList { .. }))),
        "the card was not reloaded: {fx:?}"
    );
    asked(&mut rig, 4_000);
}

#[test]
fn a_failure_is_the_pages_refusal_and_changes_nothing() {
    for (why, refusal) in [
        (CardFailure::Gone, CardRefusal::NoCard),
        (CardFailure::Failed, CardRefusal::Failed),
        (CardFailure::TooSmall, CardRefusal::Failed),
    ] {
        let mut rig = rig(false);
        asked(&mut rig, 3_000);
        let fx = card(&mut rig, 3_400, CardEvent::Failed { why, on: false });
        assert_eq!(replies(&fx), [CardReply::Refused(refusal)], "{why:?}");
        assert!(!rig.app.card_encrypted());
        assert!(rig.app.card_unreadable().is_some());
    }
}

#[test]
fn the_offer_on_the_device_ends_with_the_adoption() {
    for question in [false, true] {
        let mut rig = Rig::new(boot());
        rig.start(0);
        rig.store(500, StoreEvent::CardRefused(Unreadable::AnotherDevice));
        assert_eq!(rig.app.screen(), Screen::CardNotReadable);
        if question {
            rig.short(Button::A, 2_000);
            assert!(matches!(
                rig.app.screen(),
                Screen::Dialog {
                    kind: DialogKind::CardPlain,
                    ..
                }
            ));
        }
        asked(&mut rig, 3_000);
        card(&mut rig, 3_400, CardEvent::Adopted);
        assert_eq!(rig.app.screen(), Screen::Home, "question: {question}");
        assert_eq!(rig.app.card_unreadable(), None);
    }
}

#[test]
fn the_code_is_in_no_effect_but_the_job_and_in_no_debug_text() {
    let mut rig = rig(false);
    let text = secret().recovery_text();
    let fx = ask(&mut rig, 3_000, &text);
    let flat = text.replace('-', "");
    for e in &fx {
        let shown = format!("{e:?}");
        assert!(!shown.contains(&text) && !shown.contains(&flat), "{shown}");
    }
    let fx = card(&mut rig, 3_400, CardEvent::Adopted);
    for e in &fx {
        let shown = format!("{e:?}");
        assert!(!shown.contains(&text) && !shown.contains(&flat), "{shown}");
    }
    assert_eq!(
        format!("{:?}", CardAsk::Adopt(Typed(text.clone()))),
        format!("Adopt(Typed({} B))", text.len())
    );
}

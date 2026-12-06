// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Turning card encryption on and off: the page's asks and the answers, the code once and the tail
//! typed back, the formatting card, the buttons and the sleep while it runs, the end, and what never shows the secret.

use super::*;
use crate::cardcrypt::{
    CardAsk, CardEvent, CardFailure, CardFormat, CardJob, CardRefusal, CardReply, CardSecret, Code,
    Step, Typed,
};
use crate::list::Select;
use crate::view::{CardBusyView, ToastKind};
use crate::web::{NetEvent, Ticket, WebEvent};

const T: Ticket = Ticket::new(41);
const CODE: &str = "000G-40R4-0M30-E209-185G-R38E-1W0";

fn secret() -> CardSecret {
    CardSecret::from_bytes(std::array::from_fn(|i| i as u8))
}

/// Web mode on over a card with three memos.
fn rig() -> Rig {
    let mut rig = Rig::with_list(3, 1_000);
    rig.chord_short(2_000);
    assert!(rig.app.web().is_on());
    rig
}

fn ask(rig: &mut Rig, t: u64, ask: CardAsk) -> Vec<Effect> {
    rig.send(t, Event::Web(WebEvent::Card { ticket: T, ask }))
}

fn card(rig: &mut Rig, t: u64, event: CardEvent) -> Vec<Effect> {
    rig.store(t, StoreEvent::Card(event))
}

fn typed(text: &str) -> CardAsk {
    CardAsk::Confirm(Typed(text.to_string()))
}

/// The code is on its way to the page.
fn with_code(rig: &mut Rig, t: u64) {
    ask(rig, t, CardAsk::Begin(CardFormat::Encrypted));
    let fx = card(rig, t + 10, CardEvent::Drawn(Box::new(secret())));
    assert_eq!(fx, [Effect::WebCard(T, CardReply::Code(Code(CODE.into())))]);
}

/// The job runs: the code was shown and typed back.
fn working(rig: &mut Rig, t: u64) {
    with_code(rig, t);
    let fx = ask(rig, t + 100, typed("R38E-1W0"));
    assert!(has(&fx, &Effect::WebCard(T, CardReply::Started)), "{fx:?}");
}

fn busy(rig: &Rig) -> Option<CardBusyView> {
    match rig.view() {
        ViewModel::CardBusy(view) => Some(view),
        _ => None,
    }
}

fn sleeps(rig: &Rig) -> usize {
    rig.effects
        .iter()
        .filter(|e| matches!(e, Effect::EnterDeepSleep(_)))
        .count()
}

fn refused(why: CardRefusal) -> [Effect; 1] {
    [Effect::WebCard(T, CardReply::Refused(why))]
}

#[test]
fn begin_draws_a_secret_and_the_code_goes_to_the_page_once() {
    let mut rig = rig();
    let fx = ask(&mut rig, 3_000, CardAsk::Begin(CardFormat::Encrypted));
    assert_eq!(fx, [Effect::Store(StoreCmd::Card(CardJob::Draw))]);
    let fx = card(&mut rig, 3_050, CardEvent::Drawn(Box::new(secret())));
    assert_eq!(fx, [Effect::WebCard(T, CardReply::Code(Code(CODE.into())))]);
    // a secret nobody asked for is dropped
    let fx = card(&mut rig, 3_060, CardEvent::Drawn(Box::new(secret())));
    assert!(fx.is_empty(), "{fx:?}");
    assert!(
        !rig.app.card_encrypted(),
        "nothing is on before the confirm"
    );
}

#[test]
fn a_wrong_tail_keeps_the_code_pending_and_a_right_one_starts_the_job_with_the_secret() {
    let mut rig = rig();
    with_code(&mut rig, 3_000);
    for wrong in ["", "1W0", "R38E-1W1"] {
        let fx = ask(&mut rig, 3_200, typed(wrong));
        assert_eq!(fx, [Effect::WebCard(T, CardReply::Mismatch)], "{wrong:?}");
    }
    let fx = ask(&mut rig, 3_300, typed("r38e 1w0"));
    assert_eq!(
        fx,
        [
            Effect::Store(StoreCmd::Card(CardJob::TurnOn(Box::new(secret())))),
            Effect::Render,
            Effect::WebCard(T, CardReply::Started),
        ]
    );
    let again = ask(&mut rig, 3_400, typed("R38E-1W0"));
    assert_eq!(
        again,
        refused(CardRefusal::Busy),
        "the pending secret went into the job"
    );
}

#[test]
fn a_confirm_without_a_code_or_after_a_cancel_is_refused() {
    let mut rig = rig();
    let fx = ask(&mut rig, 3_000, typed("R38E-1W0"));
    assert_eq!(fx, refused(CardRefusal::NoCode));
    with_code(&mut rig, 3_100);
    let fx = ask(&mut rig, 3_200, CardAsk::Cancel);
    assert_eq!(fx, [Effect::WebCard(T, CardReply::Cancelled)]);
    let fx = ask(&mut rig, 3_300, typed("R38E-1W0"));
    assert_eq!(fx, refused(CardRefusal::NoCode));
}

#[test]
fn a_second_begin_replaces_the_pending_secret() {
    let mut rig = rig();
    with_code(&mut rig, 3_000);
    ask(&mut rig, 3_200, CardAsk::Begin(CardFormat::Encrypted));
    let other = CardSecret::from_bytes([9; 16]);
    let fx = card(&mut rig, 3_250, CardEvent::Drawn(Box::new(other.clone())));
    assert_eq!(
        fx,
        [Effect::WebCard(
            T,
            CardReply::Code(Code(other.recovery_text()))
        )]
    );
    assert_eq!(
        ask(&mut rig, 3_300, typed("R38E-1W0")),
        [Effect::WebCard(T, CardReply::Mismatch)],
        "the first code no longer fits"
    );
}

#[test]
fn ending_web_mode_drops_the_pending_secret() {
    let mut rig = rig();
    with_code(&mut rig, 3_000);
    rig.long(Button::A, 4_000);
    rig.send(4_500, Event::Net(NetEvent::Stopped));
    assert!(!rig.app.web().is_on());
    let fx = ask(&mut rig, 5_000, typed("R38E-1W0"));
    assert_eq!(fx, refused(CardRefusal::NoCode));
}

#[test]
fn nothing_starts_without_a_card_or_where_it_already_is() {
    let mut rig = rig();
    assert_eq!(
        ask(&mut rig, 3_000, CardAsk::Begin(CardFormat::Plain)),
        refused(CardRefusal::AlreadyThere),
        "off already"
    );
    rig.app.set_card_encrypted(true);
    assert_eq!(
        ask(&mut rig, 3_100, CardAsk::Begin(CardFormat::Encrypted)),
        refused(CardRefusal::AlreadyThere),
        "on already"
    );
    rig.store(3_200, StoreEvent::NoCard);
    assert_eq!(
        ask(&mut rig, 3_300, CardAsk::Begin(CardFormat::Plain)),
        refused(CardRefusal::NoCard)
    );
}

#[test]
fn the_formatting_card_shows_with_no_labels_and_the_bar_follows_the_steps() {
    let mut rig = rig();
    assert_eq!(rig.app.card_formatting(), None);
    working(&mut rig, 3_000);
    assert_eq!(rig.app.card_formatting(), Some(CardFormat::Encrypted));
    let view = busy(&rig).expect("the formatting card");
    assert_eq!(view.kind, CardFormat::Encrypted);
    assert_eq!(view.step, Step::Erase);
    assert_eq!(rig.app.labels(), crate::nav::Labels::NONE);
    let before = view.segments();
    let fx = card(&mut rig, 4_000, CardEvent::Step(Step::Header));
    assert_eq!(fx, [Effect::Render]);
    let view = busy(&rig).expect("still");
    assert_eq!(view.step, Step::Header);
    assert!(view.segments() > before);
}

#[test]
fn no_press_acts_and_the_device_does_not_sleep_while_the_job_runs() {
    let mut rig = rig();
    working(&mut rig, 3_000);
    let screen = rig.app.screen();
    rig.short(Button::A, 4_000);
    rig.long(Button::A, 5_000);
    rig.short(Button::B, 6_000);
    rig.long(Button::B, 7_000);
    rig.chord_short(8_000);
    rig.chord_long(9_000);
    assert_eq!(rig.app.screen(), screen);
    assert!(busy(&rig).is_some());
    rig.advance_to(600_000);
    assert_eq!(sleeps(&rig), 0);
    assert!(busy(&rig).is_some());
}

#[test]
fn a_second_ask_while_the_job_runs_is_busy() {
    let mut rig = rig();
    working(&mut rig, 3_000);
    for second in [
        CardAsk::Begin(CardFormat::Plain),
        CardAsk::Begin(CardFormat::Encrypted),
        CardAsk::Cancel,
        typed("R38E-1W0"),
    ] {
        let fx = ask(&mut rig, 4_000, second);
        assert_eq!(fx, refused(CardRefusal::Busy));
    }
}

#[test]
fn the_end_of_a_turn_on_says_ready_and_loads_the_new_card() {
    let mut rig = rig();
    working(&mut rig, 3_000);
    let fx = card(&mut rig, 9_000, CardEvent::Done(CardFormat::Encrypted));
    assert!(rig.app.card_encrypted());
    assert!(
        has(
            &fx,
            &Effect::Store(StoreCmd::LoadList {
                select: Select::First
            })
        ),
        "{fx:?}"
    );
    assert!(busy(&rig).is_none());
    match rig.view() {
        ViewModel::Toast { toast, .. } => {
            assert_eq!(toast.kind, ToastKind::CardReady(CardFormat::Encrypted));
        }
        other => panic!("expected the toast, got {other:?}"),
    }
}

#[test]
fn turning_it_off_formats_plain_at_once_and_ends_plain() {
    let mut rig = rig();
    rig.app.set_card_encrypted(true);
    let fx = ask(&mut rig, 3_000, CardAsk::Begin(CardFormat::Plain));
    assert_eq!(
        fx,
        [
            Effect::Store(StoreCmd::Card(CardJob::TurnOff)),
            Effect::Render,
            Effect::WebCard(T, CardReply::Started),
        ]
    );
    let view = busy(&rig).expect("the formatting card");
    assert_eq!(view.kind, CardFormat::Plain);
    card(&mut rig, 6_000, CardEvent::Done(CardFormat::Plain));
    assert!(!rig.app.card_encrypted());
    match rig.view() {
        ViewModel::Toast { toast, .. } => {
            assert_eq!(toast.kind, ToastKind::CardReady(CardFormat::Plain));
        }
        other => panic!("expected the toast, got {other:?}"),
    }
}

#[test]
fn a_failed_job_ends_with_the_settings_as_the_executor_holds_them() {
    let mut rig = rig();
    working(&mut rig, 3_000);
    // the turn-on wrote the key and the flag before the erase: the device says on
    card(
        &mut rig,
        5_000,
        CardEvent::Failed {
            why: CardFailure::Failed,
            on: true,
        },
    );
    assert!(rig.app.card_encrypted());
    assert!(busy(&rig).is_none());
    match rig.view() {
        ViewModel::Toast { toast, .. } => {
            assert_eq!(toast.kind, ToastKind::CardFailed(CardFailure::Failed))
        }
        other => panic!("expected the toast, got {other:?}"),
    }
    rig.store(5_100, StoreEvent::ListLoaded { ids: Vec::new() });
    let fx = ask(&mut rig, 6_000, CardAsk::Begin(CardFormat::Plain));
    assert!(
        has(&fx, &Effect::Store(StoreCmd::Card(CardJob::TurnOff))),
        "off can be tried: {fx:?}"
    );
}

#[test]
fn a_secret_that_cannot_be_drawn_is_refused_to_the_page() {
    let mut rig = rig();
    ask(&mut rig, 3_000, CardAsk::Begin(CardFormat::Encrypted));
    let fx = card(
        &mut rig,
        3_100,
        CardEvent::Failed {
            why: CardFailure::Failed,
            on: false,
        },
    );
    assert_eq!(fx, refused(CardRefusal::Failed));
}

#[test]
fn nothing_the_application_shows_or_logs_holds_the_secret_the_code_or_the_typed_tail() {
    let mut rig = rig();
    let mut seen = String::new();
    seen.push_str(&format!(
        "{:?}",
        ask(&mut rig, 3_000, CardAsk::Begin(CardFormat::Encrypted))
    ));
    seen.push_str(&format!(
        "{:?}",
        card(&mut rig, 3_050, CardEvent::Drawn(Box::new(secret())))
    ));
    seen.push_str(&format!("{:?}", ask(&mut rig, 3_100, typed("R38E-1W1"))));
    seen.push_str(&format!("{:?}", rig.view()));
    seen.push_str(&format!("{:?}", rig.app));
    let started = ask(&mut rig, 3_200, typed("R38E-1W0"));
    seen.push_str(&format!("{started:?}"));
    seen.push_str(&format!("{:?}", rig.view()));
    seen.push_str(&format!("{:?}", rig.app));
    seen.push_str(&format!(
        "{:?}",
        card(&mut rig, 9_000, CardEvent::Done(CardFormat::Encrypted))
    ));
    for piece in ["R38E", "1W0", "185G", "E209", "000G", "[0, 1, 2, 3"] {
        assert!(!seen.contains(piece), "{piece:?} in {seen}");
    }
    assert!(seen.contains("Code(33 B)"), "{seen}");
    assert!(seen.contains("Typed(8 B)") || !seen.contains("Typed("));
}

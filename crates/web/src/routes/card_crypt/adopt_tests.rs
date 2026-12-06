// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Opening a card another device encrypted with its recovery code on the Card section: the card
//! appears only for such a card, a typed code is checked by the device (a typo, another card's
//! code, the card's own), nothing but the card's own code changes the state, every refusal has its
//! words, and **the typed code is in no answer and in no printed ask**.

use nota_core::cardcrypt::{CardAsk, CardRefusal, Unreadable};

use super::super::test_http::{get, post, Answer};
use crate::fake::FakeBackend;
use crate::pages::strings;

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const CROSS: &str = "Sec-Fetch-Site: cross-site\r\n";

/// A device with an unreadable card of the given kind in the slot.
fn device(encrypted: bool, case: Option<Unreadable>) -> FakeBackend {
    let fake = FakeBackend::new(2);
    fake.set_card_encrypted(encrypted);
    fake.set_card_unreadable(case);
    fake
}

fn foreign() -> FakeBackend {
    device(false, Some(Unreadable::AnotherDevice))
}

fn section(fake: &FakeBackend) -> String {
    let answer = get(fake, "/settings/card");
    assert_eq!(answer.code, 200);
    answer.text()
}

fn adopt(fake: &FakeBackend, code: &str) -> Answer {
    post(fake, "/settings/card/adopt", SAME, &format!("code={code}"))
}

fn flat(code: &str) -> String {
    code.chars().filter(|c| *c != '-').collect()
}

#[test]
fn only_a_card_of_another_device_is_offered_the_code_form() {
    for (case, offered) in [
        (None, false),
        (Some(Unreadable::Plain), false),
        (Some(Unreadable::Unknown), false),
        (Some(Unreadable::AnotherDevice), true),
    ] {
        let page = section(&device(false, case));
        assert_eq!(
            page.contains("action=\"/settings/card/adopt\""),
            offered,
            "{case:?}"
        );
        assert_eq!(
            page.contains(strings::CARD_ADOPT_TITLE),
            offered,
            "{case:?}"
        );
    }
}

#[test]
fn the_form_has_a_code_field_that_remembers_nothing() {
    let page = section(&foreign());
    assert!(page.contains("name=\"code\""), "{page}");
    assert!(page.contains("autocomplete=\"off\""));
    assert!(!page.contains("value=\""), "no field carries a value");
}

#[test]
fn encryption_that_is_on_says_the_devices_own_key_is_replaced() {
    let words = "This device encrypts its card with a key of its own.";
    assert!(strings::CARD_ADOPT_REPLACES.starts_with(words));
    assert!(!section(&foreign()).contains(words));
    let on = section(&device(true, Some(Unreadable::AnotherDevice)));
    assert!(on.contains(words), "{on}");
}

#[test]
fn a_formatting_card_offers_no_code_form() {
    let fake = foreign();
    fake.set_card_view(Some(crate::backend::CardView {
        encrypted: false,
        working: Some(nota_core::cardcrypt::CardFormat::Encrypted),
        unreadable: Some(Unreadable::AnotherDevice),
    }));
    assert!(!section(&fake).contains("action=\"/settings/card/adopt\""));
}

#[test]
fn the_cards_own_code_opens_it_with_dashes_and_capitals_as_it_comes() {
    for spell in [
        |c: &str| c.to_owned(),
        |c: &str| flat(&c.to_lowercase()),
        |c: &str| c.replace('-', "+"),
    ] {
        let fake = foreign();
        let code = spell(&fake.card_adopt_code_text());
        let answer = adopt(&fake, &code);
        if code.contains('+') {
            // a '+' is a space in a form: the device reads separators as such
            assert_eq!(answer.code, 303, "{}", answer.text());
        }
        assert_eq!(answer.code, 303, "{}", answer.text());
        assert_eq!(
            answer.header("location"),
            Some("/settings/card?msg=card-adopted")
        );
        let page = section(&fake);
        assert!(page.contains(strings::CARD_STATE_ON), "{page}");
        assert!(!page.contains("action=\"/settings/card/adopt\""));
    }
}

#[test]
fn another_cards_code_is_refused_in_words_and_changes_nothing() {
    let fake = foreign();
    let other = nota_core::cardcrypt::CardSecret::from_bytes([3; 16]).recovery_text();
    let answer = adopt(&fake, &other);
    assert_eq!(answer.code, 422);
    let page = answer.text();
    assert!(page.contains(strings::CARD_WRONG_CODE_TITLE), "{page}");
    assert!(
        page.contains("name=\"code\""),
        "the form is there to try again"
    );
    assert!(section(&fake).contains(strings::CARD_STATE_OFF));
    assert!(section(&fake).contains(strings::CARD_ADOPT_TITLE));
}

#[test]
fn a_typo_or_a_short_text_is_no_code_in_words() {
    let fake = foreign();
    let mut typo = fake.card_adopt_code_text().into_bytes();
    typo[0] = if typo[0] == b'7' { b'8' } else { b'7' };
    let typo = String::from_utf8(typo).unwrap();
    for text in [typo.as_str(), "ABCD", "x"] {
        let answer = adopt(&fake, text);
        assert_eq!(answer.code, 422, "{text}");
        assert!(
            answer.text().contains(strings::CARD_BAD_CODE_TITLE),
            "{text}"
        );
    }
    assert!(section(&fake).contains(strings::CARD_STATE_OFF));
}

#[test]
fn an_empty_or_huge_text_is_no_code_and_asks_the_device_nothing() {
    let fake = foreign();
    for body in [
        "code=",
        "code=%20%20",
        "",
        &format!("code={}", "A".repeat(65)),
    ] {
        let answer = post(&fake, "/settings/card/adopt", SAME, body);
        assert_eq!(answer.code, 422, "{body}");
        assert!(answer.text().contains(strings::CARD_BAD_CODE_TITLE));
    }
    assert!(fake.card_asks().is_empty());
}

#[test]
fn a_card_that_is_not_another_devices_refuses_in_words() {
    for case in [None, Some(Unreadable::Plain), Some(Unreadable::Unknown)] {
        let fake = device(false, case);
        let answer = adopt(&fake, &fake.card_adopt_code_text());
        assert_eq!(answer.code, 409, "{case:?}");
        assert!(answer
            .text()
            .contains(strings::card_refusal(CardRefusal::NotAdoptable)));
    }
}

#[test]
fn a_refusal_of_the_device_is_said_and_the_state_stays() {
    for why in [CardRefusal::Busy, CardRefusal::Locked, CardRefusal::NoCard] {
        let fake = foreign();
        fake.set_card_refusal(Some(why));
        let answer = adopt(&fake, &fake.card_adopt_code_text());
        assert_eq!(answer.code, 409, "{why:?}");
        assert!(answer.text().contains(strings::card_refusal(why)));
    }
    let fake = foreign();
    fake.set_card_refusal(Some(CardRefusal::Failed));
    assert_eq!(adopt(&fake, &fake.card_adopt_code_text()).code, 503);
}

#[test]
fn a_cross_site_post_asks_the_device_nothing() {
    let fake = foreign();
    let body = format!("code={}", fake.card_adopt_code_text());
    let answer = post(&fake, "/settings/card/adopt", CROSS, &body);
    assert_ne!(answer.code, 303);
    assert!(fake.card_asks().is_empty());
    assert!(section(&fake).contains(strings::CARD_STATE_OFF));
}

#[test]
fn a_device_without_card_encryption_cannot_be_asked() {
    let fake = FakeBackend::new(2);
    let code = nota_core::cardcrypt::CardSecret::from_bytes([1; 16]).recovery_text();
    let answer = adopt(&fake, &code);
    assert_eq!(answer.code, 503, "the default backend refuses");
}

// --- secrecy ---

fn assert_clean(answer: &Answer, what: &str, code: &str) {
    let all = format!("{}{}", answer.head, answer.text()).to_uppercase();
    let marks = [code.to_owned(), flat(code)]
        .into_iter()
        .chain(code.split('-').map(str::to_owned));
    for mark in marks {
        assert!(!all.contains(&mark.to_uppercase()), "{what} holds {mark}");
    }
}

#[test]
fn the_typed_code_is_in_no_answer_and_in_no_printed_ask() {
    let other = nota_core::cardcrypt::CardSecret::from_bytes([3; 16]).recovery_text();
    let fake = foreign();
    let own = fake.card_adopt_code_text();
    for typed in [other.as_str(), own.as_str()] {
        let answer = adopt(&fake, typed);
        assert_clean(&answer, "the answer to the adopt", typed);
        if answer.code == 303 {
            assert_clean(
                &get(&fake, "/settings/card?msg=card-adopted"),
                "the notice",
                typed,
            );
        }
        for path in ["/settings/card", "/settings", "/settings/data", "/"] {
            assert_clean(&get(&fake, path), path, typed);
        }
    }
    let printed = format!("{:?}", fake.card_asks());
    assert!(printed.contains("Adopt(Typed(33 B))"), "{printed}");
    for code in [&other, &own] {
        assert!(!printed.contains(code.as_str()), "{printed}");
        assert!(!printed.contains(&flat(code)), "{printed}");
    }
    assert!(matches!(fake.card_asks()[0], CardAsk::Adopt(_)));
    let answer = adopt(&fake, &own);
    assert_eq!(answer.header("cache-control"), Some("no-store"));
}

#[test]
fn a_page_that_failed_is_never_kept_by_a_browser() {
    let fake = foreign();
    let other = nota_core::cardcrypt::CardSecret::from_bytes([3; 16]).recovery_text();
    for typed in [other.as_str(), "ABCD"] {
        assert_eq!(
            adopt(&fake, typed).header("cache-control"),
            Some("no-store")
        );
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The owner's own signing key: the keys card, the form and the question with the whole
//! fingerprint, the confirmation that stores the key, the removal, every refusal in words (a
//! private key above all: never kept, never repeated), a locked chip, a built-in key pasted as the
//! owner's, the cross-site rule and a failed write.

use nota_core::about::{full_fingerprint, trusted_keys, AboutFacts, KeyName};
use nota_core::chip::{ChipState, Fuses};
use nota_core::update::keys::OwnerKey;

use super::super::test_http::{get, post, Answer};
use crate::backend::WebBackend;
use crate::fake::FakeBackend;
use crate::http::percent_encode;
use crate::pages::strings;

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const CROSS: &str = "Sec-Fetch-Site: cross-site\r\n";
const KEY1: &str = include_str!("../../../../core/tests/fixtures/sig/key1.pub.pem");
const KEY2: &str = include_str!("../../../../core/tests/fixtures/sig/key2.pub.pem");
const RSA4096: &str = include_str!("../../../../core/tests/fixtures/sig/rsa4096.pub.pem");
const PKCS1: &str = include_str!("../../../../core/tests/fixtures/sig/rsa3072-pkcs1.pub.pem");
const PROJECT: &str = include_str!("../../../../../tools/release/keys/project.pub.pem");

fn open_device() -> FakeBackend {
    let fake = FakeBackend::new(2);
    fake.set_open_device();
    fake
}

fn locked_device() -> FakeBackend {
    let fake = FakeBackend::new(2);
    let chip = ChipState::from_fuses(&Fuses {
        secure_boot_en: true,
        spi_boot_crypt_cnt: 0b001,
        dis_pad_jtag: true,
        dis_usb_jtag: true,
        enable_security_download: true,
        ..Fuses::default()
    });
    fake.set_about(Some(AboutFacts {
        keys: trusted_keys(Some(&chip), &[], None),
        chip: Some(chip),
        firmware: "0.1.0",
        updater: Some(1),
    }));
    fake
}

fn key(pem: &str) -> OwnerKey {
    OwnerKey::parse(pem).expect("a key")
}

fn send(fake: &FakeBackend, target: &str, body: &str) -> Answer {
    post(fake, target, SAME, body)
}

fn pem_field(pem: &str) -> String {
    format!("{}={}", strings::F_KEY_PEM, percent_encode(pem))
}

fn confirmed(pem: &str) -> String {
    format!("{}&{}=1", pem_field(pem), strings::F_KEY_CONFIRM)
}

fn location(answer: &Answer) -> String {
    assert_eq!(answer.code, 303, "{}", answer.head);
    answer.header("location").expect("a location").to_string()
}

fn card_of(page: &str) -> String {
    let start = page.find("id=\"update-keys\"").expect("the keys card");
    let end = start + page[start..].find("</section>").expect("end of card");
    page[start..end].to_string()
}

/// The `value` of the hidden field `name`, as a browser sends it back.
fn hidden(page: &str, name: &str) -> String {
    let at = page
        .find(&format!("name=\"{name}\" value=\""))
        .expect("the hidden field");
    let from = at + format!("name=\"{name}\" value=\"").len();
    page[from..from + page[from..].find('"').expect("end")].to_string()
}

#[test]
fn the_card_lists_the_state_and_each_key_with_its_whole_fingerprint() {
    let fake = open_device();
    let page = get(&fake, "/settings/update").text();
    let card = card_of(&page);
    assert!(card.contains("Lock state"), "{card}");
    assert!(card.contains("<dd>Open</dd>"), "{card}");
    assert!(card.contains("Project key"), "{card}");
    assert!(card.contains(&full_fingerprint(&[0x3F; 32])), "{card}");
    assert!(card.contains(&full_fingerprint(&[0x91; 32])), "{card}");
    assert!(card.contains("href=\"/settings/update/key\""), "{card}");
    assert!(!card.contains("/settings/update/key/remove"), "{card}");
}

#[test]
fn a_device_without_the_facts_or_with_a_locked_chip_offers_no_key() {
    let bare = FakeBackend::new(2);
    let card = card_of(&get(&bare, "/settings/update").text());
    assert!(card.contains(strings::KEYS_UNAVAILABLE), "{card}");
    let locked = locked_device();
    let card = card_of(&get(&locked, "/settings/update").text());
    assert!(card.contains("<dd>Locked</dd>"), "{card}");
    assert!(card.contains(strings::KEYS_LOCKED_NOTE), "{card}");
    assert!(!card.contains("/settings/update/key\""), "{card}");
    for target in ["/settings/update/key", "/settings/update/key/remove"] {
        let answer = get(&locked, target);
        assert!(
            location(&answer).contains("msg=upd-not-now"),
            "{target}: nothing to ask"
        );
    }
    let answer = send(&locked, "/settings/update/key", &confirmed(KEY1));
    assert!(location(&answer).contains("msg=upd-not-now"));
    assert_eq!(locked.owner_key(), None);
}

#[test]
fn a_pasted_key_is_shown_by_its_fingerprint_and_stored_only_after_the_confirmation() {
    let fake = open_device();
    let form = get(&fake, "/settings/update/key");
    assert_eq!(form.code, 200);
    assert!(form.text().contains("<textarea name=\"pem\""), "the form");

    let question = send(&fake, "/settings/update/key", &pem_field(KEY1));
    assert_eq!(question.code, 200);
    let text = question.text();
    assert!(
        text.contains(&full_fingerprint(&key(KEY1).digest())),
        "{text}"
    );
    assert!(text.contains(strings::OWN_KEY_CONFIRM_YES), "{text}");
    assert_eq!(fake.owner_key(), None, "asking stores nothing");

    // The question carries the key to the confirmation in a hidden field; what a browser sends back is the field's value, CRLF and all.
    let carried = hidden(&text, strings::F_KEY_PEM).replace('\n', "\r\n");
    let stored = send(&fake, "/settings/update/key", &confirmed(&carried));
    assert_eq!(location(&stored), "/settings/update?msg=key-added");
    assert_eq!(fake.owner_key(), Some(key(KEY1)));

    let card = card_of(&get(&fake, "/settings/update").text());
    assert!(card.contains("Your key"), "{card}");
    assert!(
        card.contains(&full_fingerprint(&key(KEY1).digest())),
        "{card}"
    );
    assert!(card.contains("/settings/update/key/remove"), "{card}");
}

#[test]
fn a_second_key_says_it_replaces_the_first() {
    let fake = open_device();
    send(&fake, "/settings/update/key", &confirmed(KEY1));
    let question = send(&fake, "/settings/update/key", &pem_field(KEY2)).text();
    assert!(question.contains(strings::OWN_KEY_REPLACES), "{question}");
    send(&fake, "/settings/update/key", &confirmed(KEY2));
    assert_eq!(fake.owner_key(), Some(key(KEY2)));
}

#[test]
fn every_refusal_says_why_and_a_private_key_is_never_kept_or_repeated() {
    let fake = open_device();
    let junk = "QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVo";
    let private = format!(
        "-----BEGIN {k}-----\n{junk}\n-----END {k}-----\n",
        k = "PRIVATE KEY"
    );
    let cases = [
        (private.as_str(), nota_core::update::keys::KeyError::Private),
        (RSA4096, nota_core::update::keys::KeyError::Der),
        (PKCS1, nota_core::update::keys::KeyError::Pem),
        ("hello", nota_core::update::keys::KeyError::Pem),
        ("", nota_core::update::keys::KeyError::Pem),
    ];
    for (text, error) in cases {
        for body in [pem_field(text), confirmed(text)] {
            let answer = send(&fake, "/settings/update/key", &body);
            assert_eq!(answer.code, 422, "{error:?}");
            let page = answer.text();
            assert!(
                page.contains(strings::key_refusal(error)),
                "{error:?}: {page}"
            );
            assert!(!page.contains(junk), "the text is not repeated: {page}");
            assert!(!page.contains("hello"), "{page}");
            assert_eq!(fake.owner_key(), None, "{error:?}");
        }
    }
    let both = format!("{KEY1}{private}");
    let answer = send(&fake, "/settings/update/key", &confirmed(&both));
    assert_eq!(answer.code, 422, "a private key behind a public one");
    assert_eq!(fake.owner_key(), None);
}

#[test]
fn a_key_that_is_trusted_already_is_not_added_again() {
    let fake = open_device();
    let mut about = fake.about().expect("facts");
    about.keys[0].digest = key(PROJECT).digest();
    about.keys[0].name = KeyName::Project;
    fake.set_about(Some(about));
    let answer = send(&fake, "/settings/update/key", &confirmed(PROJECT));
    assert_eq!(answer.code, 200, "the question, not a store");
    let page = answer.text();
    assert!(
        page.contains(&strings::key_already(KeyName::Project)),
        "{page}"
    );
    assert!(!page.contains(strings::OWN_KEY_CONFIRM_YES), "{page}");
    assert_eq!(fake.owner_key(), None);
}

#[test]
fn the_key_is_removed_after_its_question() {
    let fake = open_device();
    assert!(location(&get(&fake, "/settings/update/key/remove")).contains("upd-not-now"));
    send(&fake, "/settings/update/key", &confirmed(KEY1));
    let question = get(&fake, "/settings/update/key/remove");
    assert_eq!(question.code, 200);
    assert!(question
        .text()
        .contains(&full_fingerprint(&key(KEY1).digest())));
    let ask_again = send(&fake, "/settings/update/key/remove", "");
    assert_eq!(location(&ask_again), "/settings/update/key/remove");
    assert_eq!(
        fake.owner_key(),
        Some(key(KEY1)),
        "no confirmation, no removal"
    );
    let gone = send(&fake, "/settings/update/key/remove", "confirm=1");
    assert_eq!(location(&gone), "/settings/update?msg=key-removed-own");
    assert_eq!(fake.owner_key(), None);
    let card = card_of(&get(&fake, "/settings/update").text());
    assert!(!card.contains("Your key"), "{card}");
    let again = send(&fake, "/settings/update/key/remove", "confirm=1");
    assert!(
        location(&again).contains("upd-not-now"),
        "nothing to remove"
    );
}

#[test]
fn a_cross_site_post_and_a_failed_write_change_nothing() {
    let fake = open_device();
    let cross = post(&fake, "/settings/update/key", CROSS, &confirmed(KEY1));
    assert_eq!(cross.code, 403);
    assert_eq!(fake.owner_key(), None);
    fake.set_change_fails(true);
    let failed = send(&fake, "/settings/update/key", &confirmed(KEY1));
    assert!(
        location(&failed).contains("msg=not-saved"),
        "{}",
        failed.head
    );
    assert_eq!(fake.owner_key(), None);
    fake.set_change_fails(false);
    send(&fake, "/settings/update/key", &confirmed(KEY1));
    let cross = post(&fake, "/settings/update/key/remove", CROSS, "confirm=1");
    assert_eq!(cross.code, 403);
    assert_eq!(fake.owner_key(), Some(key(KEY1)));
    fake.set_change_fails(true);
    let failed = send(&fake, "/settings/update/key/remove", "confirm=1");
    assert!(location(&failed).contains("msg=not-saved"));
    assert_eq!(fake.owner_key(), Some(key(KEY1)));
}

#[test]
fn only_the_methods_of_each_path_are_answered() {
    let fake = open_device();
    let put = super::super::test_http::request(
        &fake,
        "PUT /settings/update/key HTTP/1.1\r\nHost: nota.local\r\nContent-Length: 0\r\n\r\n",
    );
    assert_eq!(put.code, 405);
    assert_eq!(put.header("allow"), Some("GET, HEAD, POST"));
}

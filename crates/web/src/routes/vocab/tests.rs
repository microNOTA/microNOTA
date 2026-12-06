// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The vocabulary list: the card in the
//! Transcription section, the add and the remove, every refusal with its reason, the cross-site
//! rule, the list in the data file, and that no other section shows it.

use nota_core::params::{P_VOCAB_MAX, P_VOCAB_WORD_MAX};
use nota_core::vocab::{VocabEdit, Vocabulary};

use crate::backend::WebBackend;
use crate::device::tests::{ts, world, NOW};
use crate::fake::FakeBackend;
use crate::pages::strings;
use crate::routes::test_http::{get, post, Answer};

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const CROSS: &str = "Sec-Fetch-Site: cross-site\r\n";
const HERE: &str = "/settings/transcription?msg=";

fn device() -> FakeBackend {
    FakeBackend::new(10)
}

fn card_of(html: &str) -> String {
    let start = html
        .find("<section class=\"card\" id=\"vocab\">")
        .expect("the vocabulary card");
    let end = start + html[start..].find("</section>").expect("end of card");
    html[start..end].to_string()
}

fn add(fake: &FakeBackend, body: &str) -> Answer {
    post(fake, "/settings/vocab", SAME, body)
}

fn assert_redirect(answer: &Answer, notice: &str) {
    assert_eq!(answer.code, 303, "{}", answer.head);
    assert_eq!(
        answer.header("location").map(str::to_string),
        Some(format!("{HERE}{notice}"))
    );
}

fn listed(fake: &FakeBackend) -> Vec<String> {
    fake.vocabulary().words().to_vec()
}

#[test]
fn an_empty_list_says_so_and_offers_the_field() {
    let fake = device();
    let card = card_of(&get(&fake, "/settings/transcription").text());
    assert!(card.contains(strings::VOCAB_TITLE));
    assert!(card.contains(strings::VOCAB_EMPTY));
    assert!(card.contains(&strings::vocab_count(0)));
    assert!(card.contains("action=\"/settings/vocab\""));
    assert!(card.contains("name=\"word\""));
    assert!(!card.contains("/settings/vocab/remove"));
}

#[test]
fn an_add_lists_the_word_in_order_with_a_remove_per_word() {
    let fake = device();
    assert_redirect(&add(&fake, "word=Anneliese"), "vocab-added");
    assert_redirect(&add(&fake, "word=M%C3%BCller+%26+Sohn"), "vocab-added");
    assert_eq!(listed(&fake), ["Anneliese", "Müller & Sohn"]);

    let page = get(&fake, "/settings/transcription?msg=vocab-added").text();
    assert!(page.contains(strings::NOTICE_VOCAB_ADDED));
    let card = card_of(&page);
    assert!(card.contains(&strings::vocab_count(2)));
    assert!(card.find("Anneliese") < card.find("M&#252;ller").or(card.find("Müller")));
    assert!(card.contains("Müller &amp; Sohn"), "{card}");
    assert_eq!(card.matches("action=\"/settings/vocab/remove\"").count(), 2);
    assert!(card.contains("aria-label=\"Remove Anneliese\""));
}

#[test]
fn the_list_is_on_the_transcription_section_only() {
    let fake = device();
    add(&fake, "word=Anneliese");
    for section in [
        "device",
        "wifi",
        "connections",
        "access",
        "data",
        "advanced",
    ] {
        let page = get(&fake, &format!("/settings/{section}")).text();
        assert!(!page.contains("Anneliese"), "{section}");
        assert!(!page.contains("/settings/vocab"), "{section}");
    }
    assert!(get(&fake, "/settings/transcription")
        .text()
        .contains("Anneliese"));
}

#[test]
fn a_remove_takes_the_word_and_a_word_that_is_gone_counts_as_removed() {
    let fake = device();
    fake.vocab_edit(VocabEdit::Add("Anneliese".into()));
    fake.vocab_edit(VocabEdit::Add("Graz".into()));
    let answer = post(&fake, "/settings/vocab/remove", SAME, "word=anneliese");
    assert_redirect(&answer, "vocab-removed");
    assert_eq!(listed(&fake), ["Graz"]);
    let again = post(&fake, "/settings/vocab/remove", SAME, "word=anneliese");
    assert_redirect(&again, "vocab-removed");
    let page = get(&fake, "/settings/transcription?msg=vocab-removed").text();
    assert!(page.contains(strings::NOTICE_VOCAB_REMOVED));
}

fn refused(fake: &FakeBackend, body: &str) -> (Answer, String) {
    let answer = add(fake, body);
    let text = answer.text();
    (answer, text)
}

#[test]
fn every_refusal_saves_nothing_and_says_why_with_the_word_as_typed() {
    let too_long = format!("word={}", "a".repeat(P_VOCAB_WORD_MAX + 1));
    for (body, words) in [
        ("word=+++".to_string(), "type a word or name first"),
        ("".to_string(), "type a word or name first"),
        (too_long, "a word has at most 32 characters"),
        (
            "word=a%0Ab".to_string(),
            "the word has a character that cannot be shown",
        ),
        ("word=NOTA".to_string(), "the list has this word already"),
    ] {
        let fake = device();
        fake.vocab_edit(VocabEdit::Add("Nota".into()));
        let (answer, page) = refused(&fake, &body);
        assert_eq!(answer.code, 400, "{body}");
        assert!(
            page.contains(&format!("Not saved: {words}")),
            "{body}: {page}"
        );
        assert_eq!(listed(&fake), ["Nota"], "{body}");
    }
}

#[test]
fn a_refused_word_comes_back_in_the_field() {
    let fake = device();
    fake.vocab_edit(VocabEdit::Add("Nota".into()));
    let (_, page) = refused(&fake, "word=nota");
    assert!(card_of(&page).contains("value=\"nota\""));
}

#[test]
fn a_full_list_refuses_one_more_and_says_so() {
    let fake = device();
    for n in 0..P_VOCAB_MAX {
        assert_redirect(&add(&fake, &format!("word=w{n}")), "vocab-added");
    }
    let (answer, page) = refused(&fake, "word=one+more");
    assert_eq!(answer.code, 400);
    assert!(page.contains("the list holds at most 30 words"), "{page}");
    assert_eq!(fake.vocabulary().len(), P_VOCAB_MAX);
}

#[test]
fn a_device_that_cannot_write_answers_not_saved() {
    let fake = device();
    fake.set_change_fails(true);
    assert_redirect(&add(&fake, "word=Anneliese"), "not-saved");
    assert_redirect(
        &post(&fake, "/settings/vocab/remove", SAME, "word=x"),
        "not-saved",
    );
    assert_eq!(fake.vocabulary(), Vocabulary::new());
}

#[test]
fn a_cross_site_post_changes_nothing() {
    let fake = device();
    fake.vocab_edit(VocabEdit::Add("Nota".into()));
    for path in ["/settings/vocab", "/settings/vocab/remove"] {
        let answer = post(&fake, path, CROSS, "word=Nota");
        assert_eq!(answer.code, 403, "{path}");
    }
    assert_eq!(listed(&fake), ["Nota"]);
}

#[test]
fn only_posts_reach_the_two_addresses() {
    let fake = device();
    for path in ["/settings/vocab", "/settings/vocab/remove"] {
        let answer = get(&fake, path);
        assert_eq!(answer.code, 405, "{path}");
        assert_eq!(answer.header("allow"), Some("POST"), "{path}");
    }
}

#[test]
fn the_data_file_carries_the_list() {
    let fake = device();
    fake.set_api_agenda(Some(world().agenda), Some(ts(NOW)));
    let text = |fake: &FakeBackend| {
        String::from_utf8(fake.export_front().expect("a front")).expect("utf-8")
    };
    assert!(text(&fake).contains("\"vocab\":[]"));
    add(&fake, "word=Anneliese");
    add(&fake, "word=M%C3%BCller");
    assert!(
        text(&fake).contains("\"vocab\":[\"Anneliese\",\"Müller\"]"),
        "{}",
        text(&fake)
    );
}

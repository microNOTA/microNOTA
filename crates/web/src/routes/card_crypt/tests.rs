// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Card section: what it shows for each state of the device, the two
//! questions (the erase, the USB drive first), the recovery code **shown once** and its typed-back
//! check (a right tail starts the
//! format; a wrong tail, half the code or the whole code does not), the way out, every refusal in
//! words, the cross-site rule, and the
//! secrecy cases: the code is in the one answer that shows it and in no other answer, and what was
//! typed back is never repeated.

use nota_core::cardcrypt::{CardAsk, CardFormat, CardRefusal, TAIL_SYMBOLS};

use super::super::test_http::{get, post, Answer};
use crate::backend::WebBackend;
use crate::fake::FakeBackend;
use crate::pages::strings;

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const CROSS: &str = "Sec-Fetch-Site: cross-site\r\n";

fn device(encrypted: bool) -> FakeBackend {
    let fake = FakeBackend::new(2);
    fake.set_card_encrypted(encrypted);
    fake
}

fn location(answer: &Answer) -> String {
    assert_eq!(answer.code, 303, "{}", answer.head);
    answer.header("location").expect("a location").to_string()
}

fn section(fake: &FakeBackend) -> String {
    let answer = get(fake, "/settings/card");
    assert_eq!(answer.code, 200);
    answer.text()
}

fn start(fake: &FakeBackend) -> Answer {
    post(fake, "/settings/card/on", SAME, "confirm=1")
}

fn typed(fake: &FakeBackend, tail: &str) -> Answer {
    post(
        fake,
        "/settings/card/confirm",
        SAME,
        &format!("tail={tail}"),
    )
}

/// The last `TAIL_SYMBOLS` symbols of the fake's code, in lower case and without dashes.
fn tail_of(fake: &FakeBackend) -> String {
    let code: String = fake
        .card_code_text()
        .chars()
        .filter(|c| *c != '-')
        .collect();
    code[code.len() - TAIL_SYMBOLS..].to_lowercase()
}

// --- what the section shows ---

#[test]
fn a_device_without_card_encryption_says_so_and_asks_nothing() {
    let fake = FakeBackend::new(2);
    assert!(section(&fake).contains(strings::CARD_UNAVAILABLE));
    assert_eq!(
        location(&get(&fake, "/settings/card/on")),
        "/settings/card?msg=card-not-now"
    );
    assert_eq!(start(&fake).code, 503, "the device cannot make a key");
    assert!(!fake.card_pending());
}

#[test]
fn the_state_and_the_switch_follow_the_card() {
    let off = section(&device(false));
    assert!(off.contains(strings::CARD_STATE_OFF), "{off}");
    assert!(off.contains("href=\"/settings/card/on\""));
    assert!(!off.contains("href=\"/settings/card/off\""));
    let on = section(&device(true));
    assert!(on.contains(strings::CARD_STATE_ON), "{on}");
    assert!(on.contains("href=\"/settings/card/off\""));
    assert!(!on.contains("href=\"/settings/card/on\""));
}

#[test]
fn a_card_being_formatted_says_so_offers_no_switch_and_reloads_itself() {
    for format in [CardFormat::Encrypted, CardFormat::Plain] {
        let fake = device(format == CardFormat::Plain);
        fake.set_card_view(Some(crate::backend::CardView {
            encrypted: format == CardFormat::Plain,
            working: Some(format),
            unreadable: None,
        }));
        let answer = get(&fake, "/settings/card");
        let page = answer.text();
        assert!(page.contains(strings::card_working(format)), "{page}");
        assert!(!page.contains("href=\"/settings/card/on\""));
        assert!(!page.contains("href=\"/settings/card/off\""));
        assert!(page.contains("http-equiv=\"refresh\""), "{page}");
    }
}

#[test]
fn each_protection_is_said_in_two_lines_on_the_section() {
    let page = section(&device(false));
    for (name, lines) in strings::card_protects() {
        assert!(page.contains(&format!("<dt>{name}</dt>")), "{name}");
        assert!(page.contains(lines), "{name}");
        assert!(
            lines.matches(". ").count() <= 1,
            "{name}: two sentences at most"
        );
    }
    assert_eq!(strings::CARD_PROTECTS.len(), 3);
    assert!(page.contains(strings::card_protects_note()));
    assert_eq!(
        page.contains(&format!("<dt>{}</dt>", strings::CARD_LOCK_DOWN)),
        nota_core::chip::LOCKED_INSTALL_OFFERED,
        "the lock-down is named only where the locked install is offered"
    );
    assert_eq!(
        strings::card_protects().count(),
        if nota_core::chip::LOCKED_INSTALL_OFFERED {
            3
        } else {
            2
        }
    );
}

#[test]
fn the_menu_lists_the_section_and_only_it_reads_the_card_state() {
    let fake = device(false);
    for section in [
        "device",
        "wifi",
        "transcription",
        "connections",
        "access",
        "data",
        "update",
        "advanced",
    ] {
        assert_eq!(get(&fake, &format!("/settings/{section}")).code, 200);
    }
    assert_eq!(get(&fake, "/status").code, 200);
    assert_eq!(fake.card_view_reads(), 0, "no other page asks for the card");
    let page = section(&fake);
    assert_eq!(fake.card_view_reads(), 1);
    assert!(page.contains("<a href=\"/settings/card\""), "{page}");
    assert!(page.contains("Card encryption"));
}

// --- the questions ---

#[test]
fn turning_on_asks_first_that_it_erases_and_offers_the_drive() {
    let fake = device(false);
    let answer = get(&fake, "/settings/card/on");
    assert_eq!(answer.code, 200);
    let page = answer.text();
    assert!(page.contains(strings::CARD_ON_ERASES), "{page}");
    assert!(page.contains(strings::CARD_DRIVE_TITLE));
    assert!(page.contains(strings::CARD_DRIVE_NOTE));
    assert!(page.contains("action=\"/settings/card/on\""));
    assert!(
        fake.card_asks().is_empty(),
        "a question asks the device nothing"
    );
}

#[test]
fn turning_off_asks_first_that_it_erases_too_and_offers_the_drive() {
    let fake = device(true);
    let page = get(&fake, "/settings/card/off").text();
    assert!(page.contains(strings::CARD_OFF_ERASES), "{page}");
    assert!(page.contains(strings::CARD_DRIVE_NOTE));
    assert!(page.contains("action=\"/settings/card/off\""));
    assert!(fake.card_asks().is_empty());
}

#[test]
fn a_question_for_a_switch_that_is_already_there_or_under_way_goes_back() {
    let on = device(true);
    assert_eq!(
        location(&get(&on, "/settings/card/on")),
        "/settings/card?msg=card-not-now"
    );
    let off = device(false);
    assert_eq!(
        location(&get(&off, "/settings/card/off")),
        "/settings/card?msg=card-not-now"
    );
    off.set_card_view(Some(crate::backend::CardView {
        encrypted: false,
        working: Some(CardFormat::Encrypted),
        unreadable: None,
    }));
    assert_eq!(get(&off, "/settings/card/on").code, 303);
    assert!(section(&off).contains(strings::card_working(CardFormat::Encrypted)));
}

#[test]
fn the_notices_have_their_words() {
    let fake = device(false);
    for (code, text) in [
        ("card-started", strings::NOTICE_CARD_STARTED),
        ("card-cancelled", strings::NOTICE_CARD_CANCELLED),
        ("card-not-now", strings::NOTICE_CARD_NOT_NOW),
        ("card-adopted", strings::NOTICE_CARD_ADOPTED),
    ] {
        let page = get(&fake, &format!("/settings/card?msg={code}")).text();
        assert!(page.contains(text), "{code}");
    }
}

// --- the code and its check ---

#[test]
fn a_post_without_its_confirmation_asks_the_device_nothing() {
    let fake = device(false);
    let answer = post(&fake, "/settings/card/on", SAME, "");
    assert_eq!(location(&answer), "/settings/card/on");
    let fake = device(true);
    let answer = post(&fake, "/settings/card/off", SAME, "confirm=0");
    assert_eq!(location(&answer), "/settings/card/off");
    assert!(fake.card_asks().is_empty());
}

#[test]
fn the_code_is_shown_once_with_the_form_that_types_its_end_back() {
    let fake = device(false);
    let answer = start(&fake);
    assert_eq!(answer.code, 200);
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    let page = answer.text();
    let code = fake.card_code_text();
    assert_eq!(page.matches(&code).count(), 1, "the code, once: {page}");
    assert!(page.contains(strings::CARD_CODE_NOTE));
    assert!(page.contains(&strings::card_code_tail()));
    assert!(page.contains("action=\"/settings/card/confirm\""));
    assert!(page.contains("action=\"/settings/card/cancel\""));
    assert!(fake.card_pending());
    assert_eq!(fake.card_asks(), [CardAsk::Begin(CardFormat::Encrypted)]);
    assert!(!section(&fake).contains(&code), "the section never has it");
}

#[test]
fn the_right_end_starts_the_format_and_the_page_says_when_it_is_ready() {
    let fake = device(false);
    start(&fake);
    let answer = typed(&fake, &tail_of(&fake));
    assert_eq!(location(&answer), "/settings/card?msg=card-started");
    assert!(!fake.card_pending(), "the code is spent");
    assert!(section(&fake).contains(strings::card_working(CardFormat::Encrypted)));
    fake.finish_card_job();
    let ready = section(&fake);
    assert!(ready.contains(strings::CARD_STATE_ON), "{ready}");
    assert!(!ready.contains("http-equiv=\"refresh\""));
    assert_eq!(get(&fake, "/settings/card/on").code, 303, "it is on now");
}

#[test]
fn the_end_typed_with_dashes_spaces_and_capitals_is_the_same_end() {
    let fake = device(false);
    start(&fake);
    let code = fake.card_code_text();
    let groups: Vec<&str> = code.split('-').collect();
    let n = groups.len();
    let spaced = format!("%20{}-{}%20", groups[n - 2], groups[n - 1]);
    assert_eq!(typed(&fake, &spaced).code, 303);
}

#[test]
fn a_wrong_end_half_the_code_or_all_of_it_starts_nothing_and_keeps_the_code_waiting() {
    let fake = device(false);
    start(&fake);
    let right = tail_of(&fake);
    let wrong = format!("{}Z", &right[1..]).to_lowercase();
    let first_half: String = fake.card_code_text().replace('-', "")[..TAIL_SYMBOLS].to_owned();
    let last_group = &right[TAIL_SYMBOLS - 3..];
    let all = fake.card_code_text();
    for attempt in [
        wrong.as_str(),
        first_half.as_str(),
        last_group,
        all.as_str(),
    ] {
        let answer = typed(&fake, attempt);
        assert_eq!(answer.code, 422, "{attempt}");
        let page = answer.text();
        assert!(page.contains(strings::CARD_MISMATCH_NOTE), "{attempt}");
        assert!(page.contains("action=\"/settings/card/confirm\""));
        assert!(fake.card_pending(), "{attempt}: the code stays pending");
    }
    assert!(fake.card_view().is_some_and(|v| v.working.is_none()));
    assert_eq!(
        typed(&fake, &right).code,
        303,
        "and the right end still works"
    );
}

#[test]
fn a_tail_that_is_empty_or_too_long_is_no_code_and_asks_the_device_nothing() {
    let fake = device(false);
    start(&fake);
    let before = fake.card_asks().len();
    assert_eq!(typed(&fake, "").code, 422);
    assert_eq!(typed(&fake, "%20%20").code, 422);
    assert_eq!(typed(&fake, &"A".repeat(500)).code, 422);
    assert_eq!(post(&fake, "/settings/card/confirm", SAME, "").code, 422);
    assert_eq!(fake.card_asks().len(), before);
}

#[test]
fn a_check_with_no_code_waiting_says_so() {
    let fake = device(false);
    let answer = typed(&fake, "ABCDEFG");
    assert_eq!(answer.code, 409);
    assert!(answer
        .text()
        .contains(strings::card_refusal(CardRefusal::NoCode)));
}

#[test]
fn cancelling_drops_the_waiting_code() {
    let fake = device(false);
    start(&fake);
    let answer = post(&fake, "/settings/card/cancel", SAME, "");
    assert_eq!(location(&answer), "/settings/card?msg=card-cancelled");
    assert!(!fake.card_pending());
    assert_eq!(
        typed(&fake, &tail_of(&fake)).code,
        409,
        "nothing left to type back"
    );
    let again = post(&fake, "/settings/card/cancel", SAME, "");
    assert_eq!(
        location(&again),
        "/settings/card?msg=card-cancelled",
        "nothing waits: still fine"
    );
}

#[test]
fn turning_off_formats_plain_at_once_after_its_question() {
    let fake = device(true);
    let answer = post(&fake, "/settings/card/off", SAME, "confirm=1");
    assert_eq!(location(&answer), "/settings/card?msg=card-started");
    assert_eq!(fake.card_asks(), [CardAsk::Begin(CardFormat::Plain)]);
    assert!(section(&fake).contains(strings::card_working(CardFormat::Plain)));
    fake.finish_card_job();
    assert!(section(&fake).contains(strings::CARD_STATE_OFF));
}

// --- refusals ---

#[test]
fn every_refusal_is_said_in_its_own_words_and_changes_nothing() {
    let all = [
        CardRefusal::NoCard,
        CardRefusal::Busy,
        CardRefusal::AlreadyThere,
        CardRefusal::NoCode,
        CardRefusal::Locked,
        CardRefusal::Failed,
        CardRefusal::NotAdoptable,
    ];
    let mut seen = Vec::new();
    for why in all {
        let fake = device(false);
        fake.set_card_refusal(Some(why));
        let want = if why == CardRefusal::Failed { 503 } else { 409 };
        for answer in [
            start(&fake),
            typed(&fake, "ABCDEFG"),
            post(&fake, "/settings/card/off", SAME, "confirm=1"),
        ] {
            assert_eq!(answer.code, want, "{why:?}");
            let page = answer.text();
            assert!(page.contains(strings::card_refusal(why)), "{why:?}: {page}");
            assert!(page.contains(strings::CARD_BACK));
        }
        assert!(!fake.card_pending(), "{why:?}");
        seen.push(strings::card_refusal(why));
    }
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), all.len(), "each reason has its own words");
}

// --- the cross-site rule and the methods ---

#[test]
fn a_cross_site_post_asks_the_device_nothing() {
    let fake = device(false);
    for (path, body) in [
        ("/settings/card/on", "confirm=1"),
        ("/settings/card/confirm", "tail=ABCDEFG"),
        ("/settings/card/off", "confirm=1"),
        ("/settings/card/cancel", ""),
    ] {
        assert_eq!(post(&fake, path, CROSS, body).code, 403, "{path}");
    }
    assert!(fake.card_asks().is_empty());
}

#[test]
fn only_the_questions_answer_a_get_and_only_a_post_asks() {
    let fake = device(false);
    for path in [
        "/settings/card/confirm",
        "/settings/card/cancel",
        "/settings/card/adopt",
    ] {
        let answer = get(&fake, path);
        assert_eq!(answer.code, 405, "{path}");
        assert_eq!(answer.header("allow"), Some("POST"), "{path}");
    }
    for path in ["/settings/card/on", "/settings/card/off"] {
        assert_eq!(
            get(&fake, path).header("allow"),
            None,
            "{path}: a GET is the question"
        );
    }
    assert!(fake.card_asks().is_empty());
}

// --- secrecy ---

/// Every page a browser can get, in each state the switch goes through.
const PAGES: [&str; 18] = [
    "/",
    "/settings",
    "/settings/device",
    "/settings/wifi",
    "/settings/transcription",
    "/settings/connections",
    "/settings/access",
    "/settings/data",
    "/settings/card",
    "/settings/card?msg=card-started",
    "/settings/card?msg=card-cancelled",
    "/settings/card/on",
    "/settings/card/off",
    "/settings/update",
    "/settings/advanced",
    "/status",
    "/data",
    "/crashes",
];

/// What the code looks like to a search: with its dashes, without, and each group on its own.
fn marks(code: &str) -> Vec<String> {
    let mut marks = vec![code.to_owned(), code.replace('-', "")];
    marks.extend(code.split('-').filter(|g| g.len() == 4).map(str::to_owned));
    marks
}

fn assert_clean(answer: &Answer, what: &str, code: &str) {
    let all = format!("{}{}", answer.head, answer.text()).to_uppercase();
    for mark in marks(code) {
        assert!(!all.contains(&mark.to_uppercase()), "{what} holds {mark}");
    }
}

#[test]
fn the_code_is_in_the_one_answer_that_shows_it_and_in_no_other() {
    let fake = device(false);
    let code = fake.card_code_text();
    let shown = start(&fake);
    assert!(shown.text().contains(&code), "control: the answer shows it");
    for path in PAGES {
        assert_clean(&get(&fake, path), path, &code);
    }
    let wrong = typed(&fake, "ZZZZZZZ");
    assert_eq!(wrong.code, 422);
    assert_clean(&wrong, "a wrong end", &code);
    assert!(
        !wrong.text().contains("ZZZZ"),
        "what was typed is not repeated"
    );
    let started = typed(&fake, &tail_of(&fake));
    assert_clean(&started, "the start", &code);
    for path in PAGES {
        assert_clean(&get(&fake, path), path, &code);
    }
    let cancelled = post(&fake, "/settings/card/cancel", SAME, "");
    assert_clean(&cancelled, "the cancel", &code);
    assert_clean(
        &typed(&fake, "ABCDEFG"),
        "a check with nothing waiting",
        &code,
    );
    for why in [CardRefusal::Busy, CardRefusal::NoCard, CardRefusal::Locked] {
        fake.set_card_refusal(Some(why));
        assert_clean(&start(&fake), "a refusal", &code);
    }
}

#[test]
fn what_the_page_asked_never_prints_the_code_or_the_typed_end() {
    let fake = device(false);
    start(&fake);
    let tail = tail_of(&fake);
    typed(&fake, &tail);
    let printed = format!("{:?}", fake.card_asks());
    assert!(printed.contains("Confirm(Typed(7 B))"), "{printed}");
    assert!(!printed.to_lowercase().contains(&tail), "{printed}");
    assert!(!printed.contains(&fake.card_code_text()), "{printed}");
}

#[test]
fn a_reloaded_code_page_is_a_new_post_that_makes_the_code_again_never_a_kept_page() {
    let fake = device(false);
    start(&fake);
    let again = start(&fake);
    assert_eq!(again.header("cache-control"), Some("no-store"));
    assert_eq!(
        fake.card_asks().len(),
        2,
        "each showing is its own ask of the device"
    );
    assert!(
        get(&fake, "/settings/card/on").code == 200,
        "the first question is unchanged"
    );
}

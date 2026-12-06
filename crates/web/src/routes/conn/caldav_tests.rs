// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The CalDAV set-up and the choose step through the routes: the form and its guide, the progress,
//! the four causes in plain words with nothing stored, another host to confirm, the choice for
//! Calendar and Tasks, a connected row that changes its choice, the refusals, and that the password
//! is in no answer.

use nota_core::connect::caldav::Cause;
use nota_core::connect::{Offer, Pick, SetupStage, SetupView, Slot};
use nota_core::params::{P_CONN_LISTS, P_CONN_PASS_MAX, P_CONN_URL_MAX, P_CONN_USER_MAX};

use super::tests::{
    assert_redirect, card, device, notice, on_hotspot, read, settings, with_tasks, CROSS, SAME,
};
use crate::backend::FirstSync;
use crate::fake::{ConnOp, FakeBackend};
use crate::pages::strings;
use crate::routes::test_http::{get, post, Answer};

const MARK: &str = "MARKPW-7c1e correct horse";
const ADDRESS: &str = "https://dav.example.org/remote.php/dav";
const FORM: &str = "url=https%3A%2F%2Fdav.example.org%2Fremote.php%2Fdav&user=anna&password=MARKPW-7c1e+correct+horse";

fn view(slot: Slot, change: bool, stage: SetupStage) -> SetupView {
    SetupView {
        slot,
        address: ADDRESS.to_owned(),
        user: "anna".to_owned(),
        change,
        stage,
    }
}

fn offer(names: &[&str]) -> Offer {
    Offer {
        names: names.iter().map(|n| (*n).to_owned()).collect(),
        chosen: None,
        others: Vec::new(),
    }
}

/// A text as the page writes it (escaped).
fn esc(text: &str) -> String {
    crate::html::Html::new().text(text).as_str().to_owned()
}

fn everything(answer: &Answer) -> String {
    format!("{}{}", answer.head, answer.text())
}

#[test]
fn the_form_has_the_guide_three_fields_and_a_password_that_is_never_filled_in() {
    let fake = device();
    let answer = get(&fake, "/settings/conn/1/caldav");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains("Calendar · Connect with CalDAV"));
    assert!(
        html.contains(&esc(strings::CALDAV_NOTE)),
        "the guide of the CalDAV note"
    );
    for needle in [
        "action=\"/settings/conn/1/caldav\"",
        "name=\"url\" type=\"url\"",
        "name=\"user\" type=\"text\"",
        "name=\"password\" type=\"password\"",
    ] {
        assert!(html.contains(needle), "{needle}");
    }
    assert!(html.contains(&format!("maxlength=\"{P_CONN_URL_MAX}\"")));
    assert!(html.contains(&format!("maxlength=\"{P_CONN_USER_MAX}\"")));
    assert!(html.contains(&format!("maxlength=\"{P_CONN_PASS_MAX}\"")));
    assert!(html.contains("autocomplete=\"off\""));
    assert!(!html.contains("name=\"password\" type=\"password\" maxlength=\"256\" required autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\" value"));
    assert_eq!(get(&fake, "/settings/conn/2/caldav").code, 200);
    assert_eq!(request_method(&fake, "PUT").code, 405);
}

fn request_method(fake: &FakeBackend, method: &str) -> Answer {
    crate::routes::test_http::request(
        fake,
        &format!("{method} /settings/conn/1/caldav HTTP/1.1\r\nHost: nota.local\r\n\r\n"),
    )
}

#[test]
fn a_connected_row_has_no_form_and_the_hotspot_none() {
    let fake = with_tasks();
    assert_redirect(
        &get(&fake, "/settings/conn/2/caldav"),
        "/settings/connections#conn",
    );
    let hotspot = device();
    on_hotspot(&hotspot);
    assert_redirect(
        &get(&hotspot, "/settings/conn/1/caldav"),
        "/settings/connections#conn",
    );
    let answer = post(&hotspot, "/settings/conn/1/caldav", SAME, FORM);
    assert_redirect(&answer, &notice("conn-not-now"));
    assert!(hotspot.conn_ops().is_empty(), "the device was not asked");
    let answer = post(&hotspot, "/settings/conn/1/connect", SAME, "kind=caldav");
    assert_redirect(&answer, &notice("conn-not-now"));
    let answer = post(&fake, "/settings/conn/2/connect", SAME, "kind=caldav");
    assert_redirect(&answer, &notice("conn-not-now"));
}

#[test]
fn the_post_asks_the_device_once_with_the_password_and_the_answer_is_the_progress() {
    let fake = device();
    let answer = post(&fake, "/settings/conn/1/caldav", SAME, FORM);
    assert_redirect(&answer, "/settings/conn/1/caldav");
    assert!(!everything(&answer).contains(MARK));
    let ops = fake.conn_ops();
    assert_eq!(ops.len(), 1);
    let ConnOp::Probe {
        slot,
        address,
        user,
        password,
    } = &ops[0]
    else {
        panic!("{ops:?}");
    };
    assert_eq!(
        (*slot, address.as_str(), user.as_str()),
        (Slot::Cal, ADDRESS, "anna")
    );
    assert_eq!(password.expose(), MARK);
    assert!(!format!("{ops:?}").contains(MARK), "Debug shows ***");
    let progress = get(&fake, "/settings/conn/1/caldav");
    assert_eq!(progress.code, 200);
    let html = progress.text();
    assert!(html.contains("http-equiv=\"refresh\""));
    assert!(html.contains(&esc(strings::CALDAV_WORKING)));
    assert!(!html.contains(MARK) && !html.contains("<form"));
    assert!(
        fake.connection(Slot::Cal).is_none(),
        "nothing is stored while it works"
    );
}

#[test]
fn a_bad_address_user_or_password_shows_the_form_again_and_asks_nothing() {
    let fake = device();
    let long = "a".repeat(P_CONN_URL_MAX);
    let cases = [
        (
            "url=http%3A%2F%2Fdav.example.org%2F&user=anna&password=pw",
            strings::CALDAV_BAD_ADDRESS,
        ),
        (
            "url=https%3A%2F%2Fanna%3Apw%40dav.example.org%2F&user=anna&password=pw",
            strings::CALDAV_BAD_ADDRESS,
        ),
        (
            "url=dav.example.org&user=anna&password=pw",
            strings::CALDAV_BAD_ADDRESS,
        ),
        (
            &format!("url=https%3A%2F%2F{long}.example&user=anna&password=pw"),
            strings::CALDAV_BAD_ADDRESS,
        ),
        (
            "url=https%3A%2F%2Fdav.example.org%2F&user=&password=pw",
            strings::CALDAV_BAD_USER,
        ),
        (
            "url=https%3A%2F%2Fdav.example.org%2F&user=anna&password=",
            strings::CALDAV_BAD_PASSWORD,
        ),
        (
            "url=https%3A%2F%2Fdav.example.org%2F&user=anna&password=a%0Ab",
            strings::CALDAV_BAD_PASSWORD,
        ),
        ("", strings::CALDAV_BAD_ADDRESS),
    ];
    for (body, words) in cases {
        let answer = post(&fake, "/settings/conn/1/caldav", SAME, body);
        assert_eq!(answer.code, 200, "{body}");
        let html = answer.text();
        assert!(html.contains(&esc(words)), "{body}");
        assert!(html.contains("role=\"alert\""));
    }
    assert!(fake.conn_ops().is_empty());
    let answer = post(
        &fake,
        "/settings/conn/1/caldav",
        SAME,
        "url=https%3A%2F%2Fdav.example.org%2F&user=anna%3Cb%3E&password=",
    );
    let html = answer.text();
    assert!(
        html.contains("value=\"https://dav.example.org/\""),
        "the address is kept for the next try"
    );
    assert!(
        html.contains("value=\"anna&lt;b&gt;\""),
        "and the user name, escaped"
    );
}

#[test]
fn a_device_that_cannot_look_now_says_so_and_keeps_what_was_typed_but_not_the_password() {
    let fake = device();
    fake.set_conn_reply(Some(nota_core::web::WebReply::Failed));
    let answer = post(&fake, "/settings/conn/1/caldav", SAME, FORM);
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains(&esc(strings::CALDAV_NOT_NOW)));
    assert!(html.contains(&format!("value=\"{ADDRESS}\"")));
    assert!(!everything(&answer).contains(MARK));
}

#[test]
fn each_cause_is_said_in_plain_words_and_nothing_is_stored() {
    let causes = [
        (Cause::Unreachable, strings::CALDAV_CAUSE_UNREACHABLE),
        (Cause::Certificate, strings::CALDAV_CAUSE_CERTIFICATE),
        (Cause::Login, strings::CALDAV_CAUSE_LOGIN),
        (
            Cause::NoCollection,
            strings::caldav_cause(Slot::Cal, Cause::NoCollection),
        ),
    ];
    for (cause, words) in causes {
        let fake = device();
        fake.script_conn_look(Some(SetupStage::Failed(cause)));
        post(&fake, "/settings/conn/1/caldav", SAME, FORM);
        let answer = get(&fake, "/settings/conn/1/caldav");
        assert_eq!(answer.code, 200);
        let html = answer.text();
        assert!(html.contains(&esc(words)), "{cause:?}");
        assert!(html.contains("role=\"alert\""));
        assert!(
            html.contains(&format!("value=\"{ADDRESS}\"")),
            "the address is back in the form"
        );
        assert!(html.contains("value=\"anna\""));
        assert!(!everything(&answer).contains(MARK), "{cause:?}");
        assert!(fake.connection(Slot::Cal).is_none() && fake.connection(Slot::Task).is_none());
    }
    assert_ne!(
        strings::caldav_cause(Slot::Cal, Cause::NoCollection),
        strings::caldav_cause(Slot::Task, Cause::NoCollection),
        "events and tasks have their own word"
    );
    let words = [
        strings::CALDAV_CAUSE_UNREACHABLE,
        strings::CALDAV_CAUSE_CERTIFICATE,
        strings::CALDAV_CAUSE_LOGIN,
        strings::caldav_cause(Slot::Cal, Cause::NoCollection),
    ];
    for (n, a) in words.iter().enumerate() {
        assert!(
            words[n + 1..].iter().all(|b| a != b),
            "four different words"
        );
    }
}

#[test]
fn another_host_is_shown_for_the_user_to_confirm_and_cancel_forgets_it() {
    let fake = device();
    post(&fake, "/settings/conn/2/caldav", SAME, FORM);
    fake.set_conn_setup(Some(view(
        Slot::Task,
        false,
        SetupStage::Moved {
            host: "https://p12-caldav.icloud.example".to_owned(),
        },
    )));
    let html = get(&fake, "/settings/conn/2/caldav").text();
    assert!(html.contains("https://p12-caldav.icloud.example"));
    assert!(html.contains(&esc(strings::CALDAV_MOVED_ASK)));
    assert!(html.contains("name=\"confirm\" value=\"1\""));
    assert!(
        fake.connection(Slot::Task).is_none(),
        "nothing is stored before the user confirms"
    );
    let answer = post(&fake, "/settings/conn/2/caldav", SAME, "confirm=1");
    assert_redirect(&answer, "/settings/conn/2/caldav");
    assert_eq!(fake.conn_ops().last(), Some(&ConnOp::Confirm(Slot::Task)));
    assert!(get(&fake, "/settings/conn/2/caldav")
        .text()
        .contains(&esc(strings::CALDAV_WORKING)));
    fake.set_conn_setup(Some(view(
        Slot::Task,
        false,
        SetupStage::Moved {
            host: "https://other.example".to_owned(),
        },
    )));
    let answer = post(&fake, "/settings/conn/2/caldav", SAME, "cancel=1");
    assert_redirect(&answer, "/settings/connections#conn");
    assert_eq!(fake.conn_ops().last(), Some(&ConnOp::Cancel(Slot::Task)));
    assert!(fake.conn_setup_now().is_none());
    let answer = post(&fake, "/settings/conn/2/caldav", SAME, "confirm=1");
    assert_redirect(&answer, &notice("conn-not-now"));
}

#[test]
fn the_calendar_is_one_radio_and_a_new_connection_ends_on_the_first_sync_question() {
    let fake = device();
    post(&fake, "/settings/conn/1/caldav", SAME, FORM);
    fake.set_conn_setup(Some(view(
        Slot::Cal,
        false,
        SetupStage::Offered(offer(&["Work <b>", "Home"])),
    )));
    assert_redirect(
        &get(&fake, "/settings/conn/1/caldav"),
        "/settings/conn/1/choose",
    );
    let answer = get(&fake, "/settings/conn/1/choose");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains(strings::CHOOSE_TITLE_CAL));
    assert!(html.contains("<span>Work &lt;b&gt;</span>") && html.contains("<span>Home</span>"));
    assert_eq!(html.matches("type=\"radio\" name=\"chosen\"").count(), 2);
    assert!(!html.contains("type=\"checkbox\""), "Calendar picks one");
    assert!(
        html.contains("name=\"first\" value=\"send\" checked") && html.contains("value=\"new\"")
    );
    let answer = post(&fake, "/settings/conn/1/choose", SAME, "chosen=1&first=new");
    assert_redirect(&answer, &notice("conn-saved"));
    assert_eq!(
        fake.conn_ops().last(),
        Some(&ConnOp::Pick(
            Slot::Cal,
            Pick {
                chosen: 1,
                others: Vec::new(),
                sync: Some(nota_core::connect::First::New)
            }
        ))
    );
    assert_eq!(
        fake.conn_first_sync(Slot::Cal),
        Some(FirstSync::Open(Some(nota_core::connect::First::New)))
    );
    assert!(group_has(&fake, "Syncs: Home"));
}

fn group_has(fake: &FakeBackend, text: &str) -> bool {
    super::tests::group(fake).contains(text)
}

#[test]
fn tasks_pick_a_default_list_and_other_lists_and_no_list_twice() {
    let fake = device();
    post(&fake, "/settings/conn/2/caldav", SAME, FORM);
    fake.set_conn_setup(Some(view(
        Slot::Task,
        false,
        SetupStage::Offered(offer(&["Inbox", "Shopping", "Work"])),
    )));
    let html = get(&fake, "/settings/conn/2/choose").text();
    assert!(
        html.contains(strings::CHOOSE_DEFAULT_TITLE) && html.contains(strings::CHOOSE_OTHERS_TITLE)
    );
    assert_eq!(html.matches("type=\"checkbox\" name=\"other\"").count(), 3);
    for body in [
        "chosen=0&other=0&first=send",
        "chosen=0&other=1&other=1&first=send",
        "chosen=5&first=send",
        "chosen=0&other=7&first=send",
        "first=send",
    ] {
        let answer = post(&fake, "/settings/conn/2/choose", SAME, body);
        assert_eq!(answer.code, 200, "{body}");
        assert!(
            answer.text().contains(&esc(strings::CHOOSE_INVALID)),
            "{body}"
        );
    }
    assert!(fake
        .conn_ops()
        .iter()
        .all(|op| !matches!(op, ConnOp::Pick(..))));
    let answer = post(
        &fake,
        "/settings/conn/2/choose",
        SAME,
        "chosen=0&other=1&other=2&first=send",
    );
    assert_redirect(&answer, &notice("conn-saved"));
    assert!(group_has(&fake, "Syncs: Inbox, Shopping, Work"));
}

#[test]
fn at_most_p_conn_lists_in_all_and_malformed_fields_are_bad_requests() {
    let fake = device();
    post(&fake, "/settings/conn/2/caldav", SAME, FORM);
    let names: Vec<String> = (0..=P_CONN_LISTS).map(|n| format!("L{n}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    fake.set_conn_setup(Some(view(
        Slot::Task,
        false,
        SetupStage::Offered(offer(&refs)),
    )));
    let others: String = (1..=P_CONN_LISTS).map(|n| format!("&other={n}")).collect();
    let answer = post(
        &fake,
        "/settings/conn/2/choose",
        SAME,
        &format!("chosen=0{others}&first=send"),
    );
    assert_eq!(answer.code, 200, "21 in all");
    assert!(answer.text().contains(&esc(strings::CHOOSE_INVALID)));
    let ok: String = (1..P_CONN_LISTS).map(|n| format!("&other={n}")).collect();
    let answer = post(
        &fake,
        "/settings/conn/2/choose",
        SAME,
        &format!("chosen=0{ok}&first=send"),
    );
    assert_redirect(&answer, &notice("conn-saved"));
    for body in [
        "chosen=x",
        "chosen=-1",
        "chosen=0&other=x",
        "chosen=0&first=maybe",
    ] {
        post(&fake, "/settings/conn/2/caldav", SAME, FORM);
        fake.set_conn_setup(Some(view(
            Slot::Task,
            false,
            SetupStage::Offered(offer(&refs)),
        )));
        let answer = post(&fake, "/settings/conn/2/choose", SAME, body);
        assert_eq!(answer.code, 400, "{body}");
    }
    post(&fake, "/settings/conn/1/caldav", SAME, FORM);
    fake.set_conn_setup(Some(view(
        Slot::Cal,
        false,
        SetupStage::Offered(offer(&["A", "B"])),
    )));
    assert_eq!(
        post(&fake, "/settings/conn/1/choose", SAME, "chosen=0&other=1").code,
        400,
        "Calendar has no other lists"
    );
}

#[test]
fn without_an_offer_the_choose_page_and_the_choice_go_back() {
    let fake = device();
    assert_redirect(
        &get(&fake, "/settings/conn/1/choose"),
        "/settings/connections#conn",
    );
    assert_redirect(
        &post(&fake, "/settings/conn/1/choose", SAME, "chosen=0"),
        &notice("conn-not-now"),
    );
    post(&fake, "/settings/conn/1/caldav", SAME, FORM);
    assert_redirect(
        &get(&fake, "/settings/conn/1/choose"),
        "/settings/conn/1/caldav",
    );
}

#[test]
fn a_connected_row_changes_its_choice_after_looking_again() {
    let fake = with_tasks();
    fake.set_conn_picked(Slot::Task, &["Inbox", "Shopping"]);
    let shown = super::tests::group(&fake);
    assert!(shown.contains("Syncs: Inbox, Shopping"));
    assert!(shown.contains("action=\"/settings/conn/2/choose\""));
    assert!(shown.contains("name=\"step\" value=\"change\""));
    assert!(shown.contains(strings::CONN_CHANGE_TASK));
    let answer = post(&fake, "/settings/conn/2/choose", SAME, "step=change");
    assert_redirect(&answer, "/settings/conn/2/caldav");
    assert_eq!(fake.conn_ops().last(), Some(&ConnOp::Change(Slot::Task)));
    assert!(get(&fake, "/settings/conn/2/caldav")
        .text()
        .contains(&esc(strings::CALDAV_WORKING)));
    let mut names = offer(&["Inbox", "Shopping", "Work"]);
    names.chosen = Some(0);
    names.others = vec![1];
    fake.set_conn_setup(Some(view(Slot::Task, true, SetupStage::Offered(names))));
    let html = get(&fake, "/settings/conn/2/choose").text();
    assert!(html.contains("name=\"chosen\" value=\"0\" checked"));
    assert!(html.contains("name=\"other\" value=\"1\" checked"));
    assert!(!html.contains("name=\"other\" value=\"2\" checked"));
    assert!(
        html.contains(&esc(strings::CHOOSE_CHANGE_NOTE))
            && html.contains(&esc(strings::CHOOSE_CHANGE_UNLINK))
    );
    assert!(
        !html.contains("name=\"first\""),
        "the first sync was asked once"
    );
    let answer = post(
        &fake,
        "/settings/conn/2/choose",
        SAME,
        "chosen=2&other=0&first=new",
    );
    assert_redirect(&answer, &notice("conn-saved"));
    let Some(ConnOp::Pick(_, pick)) = fake.conn_ops().last().cloned() else {
        panic!("no pick");
    };
    assert_eq!(
        pick.sync, None,
        "a connected row's first-sync answer is not changed here"
    );
    assert!(group_has(&fake, "Syncs: Work, Inbox"));
}

#[test]
fn a_look_that_fails_for_a_connected_row_says_so_and_goes_back() {
    let fake = with_tasks();
    post(&fake, "/settings/conn/2/choose", SAME, "step=change");
    fake.set_conn_setup(Some(view(
        Slot::Task,
        true,
        SetupStage::Failed(Cause::Login),
    )));
    let html = get(&fake, "/settings/conn/2/caldav").text();
    assert!(
        html.contains(&esc(strings::CALDAV_CAUSE_LOGIN))
            && html.contains(strings::CALDAV_NOTHING_KEPT)
    );
    assert!(
        !html.contains("name=\"password\""),
        "a connected row has no form"
    );
    let answer = post(&fake, "/settings/conn/2/caldav", SAME, "cancel=1");
    assert_redirect(&answer, "/settings/connections#conn");
    assert!(
        fake.connection(Slot::Task).is_some(),
        "the connection is as it was"
    );
    let none = device();
    assert_redirect(
        &post(&none, "/settings/conn/1/choose", SAME, "step=change"),
        &notice("conn-not-now"),
    );
}

#[test]
fn the_choice_of_a_change_is_not_asked_on_the_hotspot() {
    let fake = with_tasks();
    on_hotspot(&fake);
    let answer = post(&fake, "/settings/conn/2/choose", SAME, "step=change");
    assert_redirect(&answer, &notice("conn-not-now"));
    assert!(fake.conn_ops().is_empty());
    assert!(!super::tests::group(&fake).contains("/choose"));
}

#[test]
fn every_new_post_takes_the_cross_site_rule_first() {
    let fake = with_tasks();
    for (path, body) in [
        ("/settings/conn/1/caldav", FORM),
        ("/settings/conn/1/caldav", "confirm=1"),
        ("/settings/conn/1/caldav", "cancel=1"),
        ("/settings/conn/2/choose", "step=change"),
        ("/settings/conn/2/choose", "chosen=0"),
    ] {
        assert_eq!(post(&fake, path, CROSS, body).code, 403, "{path} {body}");
    }
    assert!(fake.conn_ops().is_empty());
}

#[test]
fn the_password_is_in_no_answer_of_the_whole_flow() {
    let fake = device();
    let mut seen = vec![
        get(&fake, "/settings/conn/1/caldav"),
        post(&fake, "/settings/conn/1/caldav", SAME, FORM),
        get(&fake, "/settings/conn/1/caldav"),
    ];
    fake.set_conn_setup(Some(view(
        Slot::Cal,
        false,
        SetupStage::Failed(Cause::Login),
    )));
    seen.push(get(&fake, "/settings/conn/1/caldav"));
    let wrong = FORM.replace("anna", "x");
    seen.push(post(
        &fake,
        "/settings/conn/1/caldav",
        SAME,
        &wrong.replace("https%3A%2F%2F", "http%3A%2F%2F"),
    ));
    fake.set_conn_setup(Some(view(
        Slot::Cal,
        false,
        SetupStage::Moved {
            host: "https://other.example".to_owned(),
        },
    )));
    seen.push(get(&fake, "/settings/conn/1/caldav"));
    fake.set_conn_setup(Some(view(
        Slot::Cal,
        false,
        SetupStage::Offered(offer(&["A", "B"])),
    )));
    seen.push(get(&fake, "/settings/conn/1/choose"));
    seen.push(post(
        &fake,
        "/settings/conn/1/choose",
        SAME,
        "chosen=1&first=send",
    ));
    seen.push(get(&fake, "/settings/connections"));
    for (n, answer) in seen.iter().enumerate() {
        let all = everything(answer);
        assert!(!all.contains(MARK) && !all.contains("MARKPW"), "answer {n}");
        assert!(!all.contains("correct horse"), "answer {n}");
    }
    let _ = (card, read, settings);
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Signing in through the routes (the host half): the client ids and their guides, Connect's `303`
//! to each provider, the fixed back page that never holds a code, the finish and the paste with a
//! state that is used once, young enough and the one made, and that no answer echoes a code, a
//! state or a secret.

use nota_core::connect::oauth::Connect;
use nota_core::connect::{ClientIds, Kind, SignRefusal, SignView, Slot};
use nota_core::params::P_SIGN_WAIT;

use super::tests::{
    assert_redirect, card, device, group, notice, on_hotspot, read, settings, CROSS, SAME,
};
use crate::backend::FirstSync;
use crate::fake::{ConnOp, FakeBackend};
use crate::http::percent_decode;
use crate::pages::strings;
use crate::routes::test_http::{get, post, Answer};

const GOOGLE_ID: &str = "123-abc.apps.googleusercontent.com";
const MS_ID: &str = "0f1e2d3c-aaaa-bbbb-cccc-1234567890ab";
const SECRET: &str = "GOCSPX-MARKSECRET-91ac";
const CODE: &str = "4/0AbC-MARKCODE-5d1f";

fn with_ids() -> FakeBackend {
    let fake = device();
    let mut ids = ClientIds::default();
    ids.set(Kind::Google, GOOGLE_ID).unwrap();
    ids.set(Kind::Microsoft, MS_ID).unwrap();
    fake.set_client_ids(ids);
    fake
}

/// The `303`'s address, as a query: what the browser is sent to.
fn param(location: &str, name: &str) -> Option<String> {
    let query = location.split_once('?')?.1;
    let value = query
        .split('&')
        .find_map(|pair| pair.strip_prefix(&format!("{name}=")))?;
    String::from_utf8(percent_decode(value.as_bytes(), false)?).ok()
}

fn connect(fake: &FakeBackend, slot: u8, body: &str) -> Answer {
    post(fake, &format!("/settings/conn/{slot}/connect"), SAME, body)
}

/// Connect for `kind` on the Calendar row; the state the device made.
fn started(fake: &FakeBackend, kind: &str) -> String {
    let answer = connect(fake, 1, &format!("kind={kind}"));
    assert_eq!(answer.code, 303, "{}", answer.head);
    param(answer.header("location").expect("a location"), "state").expect("a state")
}

fn finish(fake: &FakeBackend, body: &str) -> Answer {
    post(fake, "/connect/finish", SAME, body)
}

fn encoded(text: &str) -> String {
    crate::http::percent_encode(text)
}

// --- the client ids ---------------------------------------------------------------------------------------------

#[test]
fn the_group_has_a_form_and_a_guide_per_provider_with_the_exact_redirect_and_scopes() {
    let shown = group(&device());
    for kind in ["google", "microsoft"] {
        assert!(shown.contains(&format!("action=\"/settings/conn/{kind}\"")));
        assert!(shown.contains(&format!("id=\"sg-{kind}-id\"")));
    }
    assert!(shown.contains("name=\"tenant\""), "Microsoft's tenant");
    assert!(
        shown.contains("name=\"secret\" type=\"password\""),
        "Google's secret"
    );
    assert_eq!(
        shown
            .matches("<code>https://micronota.io/connect/</code>")
            .count(),
        2
    );
    assert!(shown.contains("openid email https://www.googleapis.com/auth/calendar.events"));
    assert!(shown.contains("https://www.googleapis.com/auth/tasks"));
    assert!(shown.contains("openid profile offline_access Calendars.ReadWrite Tasks.ReadWrite"));
    assert!(shown.contains("Allow public client flows"));
    assert!(shown.contains("In production"));
}

#[test]
fn a_saved_client_id_shows_and_a_secret_is_never_shown() {
    let fake = device();
    let body = format!("client={GOOGLE_ID}&secret={SECRET}");
    let answer = post(&fake, "/settings/conn/google", SAME, &body);
    assert_redirect(&answer, &notice("conn-saved"));
    let answer = post(
        &fake,
        "/settings/conn/microsoft",
        SAME,
        &format!("client={MS_ID}&tenant=contoso.onmicrosoft.com&secret={SECRET}"),
    );
    assert_redirect(&answer, &notice("conn-saved"));
    let ids = fake.client_ids();
    assert_eq!(ids.get(Kind::Google), Some(GOOGLE_ID));
    assert!(ids.google_secret());
    assert_eq!(ids.get(Kind::Microsoft), Some(MS_ID));
    assert_eq!(ids.tenant(), "contoso.onmicrosoft.com");
    let page = get(&fake, "/settings/connections").text();
    assert!(page.contains(&format!("value=\"{GOOGLE_ID}\"")));
    assert!(page.contains("value=\"contoso.onmicrosoft.com\""));
    assert!(page.contains(strings::SIGN_SECRET_STORED));
    assert!(!page.contains(SECRET), "a secret is write-only");
    assert!(!page.contains("MARKSECRET"));
}

#[test]
fn an_empty_secret_keeps_the_stored_one_and_an_empty_id_removes_the_app() {
    let fake = device();
    post(
        &fake,
        "/settings/conn/google",
        SAME,
        &format!("client={GOOGLE_ID}&secret={SECRET}"),
    );
    post(
        &fake,
        "/settings/conn/google",
        SAME,
        &format!("client={GOOGLE_ID}&secret="),
    );
    assert!(fake.client_ids().google_secret(), "kept");
    let answer = post(&fake, "/settings/conn/google", SAME, "client=&secret=");
    assert_redirect(&answer, &notice("conn-saved"));
    assert_eq!(fake.client_ids().get(Kind::Google), None);
    assert!(!fake.client_ids().google_secret(), "removed with the id");
}

#[test]
fn a_client_id_that_cannot_be_used_changes_nothing() {
    let fake = device();
    let long = "a".repeat(257);
    for body in [
        "client=has+a+space".to_owned(),
        format!("client={long}"),
        "client=caf%C3%A9".to_owned(),
    ] {
        let answer = post(&fake, "/settings/conn/google", SAME, &body);
        assert_redirect(&answer, &notice("conn-client-bad"));
    }
    let answer = post(
        &fake,
        "/settings/conn/microsoft",
        SAME,
        &format!("client={MS_ID}&tenant=a%2Fb"),
    );
    assert_redirect(&answer, &notice("conn-client-bad"));
    let answer = post(
        &fake,
        "/settings/conn/google",
        SAME,
        &format!("client={GOOGLE_ID}&secret=a%0Ab"),
    );
    assert_redirect(&answer, &notice("conn-client-bad"));
    assert_eq!(fake.client_ids(), ClientIds::default());
}

#[test]
fn the_client_app_form_is_state_changing_and_home_only() {
    let fake = device();
    let answer = post(
        &fake,
        "/settings/conn/google",
        CROSS,
        &format!("client={GOOGLE_ID}"),
    );
    assert_eq!(answer.code, 403);
    assert_eq!(get(&fake, "/settings/conn/google").code, 405);
    on_hotspot(&fake);
    let answer = post(
        &fake,
        "/settings/conn/google",
        SAME,
        &format!("client={GOOGLE_ID}"),
    );
    assert_redirect(&answer, &notice("conn-not-now"));
    assert_eq!(fake.client_ids(), ClientIds::default());
}

// --- Connect ----------------------------------------------------------------------------------------------------

#[test]
fn connect_sends_the_browser_to_each_provider_with_a_new_state_and_the_challenge() {
    let fake = with_ids();
    let answer = connect(&fake, 1, "kind=microsoft");
    assert_eq!(answer.code, 303);
    let at = answer.header("location").unwrap();
    assert!(
        at.starts_with("https://login.microsoftonline.com/common/oauth2/v2.0/authorize?"),
        "{at}"
    );
    assert_eq!(param(at, "client_id").as_deref(), Some(MS_ID));
    assert_eq!(
        param(at, "redirect_uri").as_deref(),
        Some("https://micronota.io/connect/")
    );
    assert_eq!(param(at, "code_challenge_method").as_deref(), Some("S256"));
    assert_eq!(param(at, "code_challenge").unwrap().len(), 43);
    assert_eq!(
        param(at, "scope").as_deref(),
        Some("openid profile offline_access Calendars.ReadWrite")
    );
    let state = param(at, "state").unwrap();
    assert!(
        state.ends_with(".nota.local"),
        "{state}: the request's own address"
    );
    let answer = connect(&fake, 2, "kind=google");
    let at = answer.header("location").unwrap();
    assert!(at.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
    assert_eq!(param(at, "access_type").as_deref(), Some("offline"));
    assert_eq!(
        param(at, "scope").unwrap(),
        "openid email https://www.googleapis.com/auth/tasks"
    );
    assert_ne!(
        param(at, "state").unwrap(),
        state,
        "a new state every Connect"
    );
}

#[test]
fn one_sign_in_for_both_rows_asks_for_both_permissions() {
    let fake = with_ids();
    let answer = connect(&fake, 2, "kind=google&both=1");
    let scope = param(answer.header("location").unwrap(), "scope").unwrap();
    assert!(
        scope.contains("calendar.events") && scope.contains("auth/tasks"),
        "{scope}"
    );
    assert_eq!(
        fake.conn_ops(),
        [ConnOp::Connect(Connect {
            slot: Slot::Task,
            kind: Kind::Google,
            both: true
        })]
    );
}

#[test]
fn both_is_ignored_when_the_other_row_is_connected() {
    let fake = with_ids();
    fake.set_connection(
        Slot::Cal,
        card(Slot::Cal, Kind::CalDav, read(0)),
        settings(Kind::CalDav, "anna"),
        FirstSync::Closed,
    );
    connect(&fake, 2, "kind=microsoft&both=1");
    assert_eq!(
        fake.conn_ops(),
        [ConnOp::Connect(Connect {
            slot: Slot::Task,
            kind: Kind::Microsoft,
            both: false
        })]
    );
}

#[test]
fn connect_is_refused_in_each_case_it_cannot_work() {
    let fake = with_ids();
    fake.set_connection(
        Slot::Task,
        card(Slot::Task, Kind::CalDav, read(0)),
        settings(Kind::CalDav, "anna"),
        FirstSync::Closed,
    );
    let answer = connect(&fake, 2, "kind=google");
    assert_redirect(&answer, &notice("conn-not-now"));
    fake.set_sign_refuses(true);
    assert_redirect(&connect(&fake, 1, "kind=google"), &notice("conn-not-now"));
    fake.set_sign_refuses(false);
    assert_eq!(connect(&fake, 1, "kind=google").code, 303);
    let answer = post(&fake, "/settings/conn/1/connect", CROSS, "kind=google");
    assert_eq!(answer.code, 403);
    on_hotspot(&fake);
    assert_redirect(&connect(&fake, 1, "kind=google"), &notice("conn-not-now"));
}

#[test]
fn the_group_shows_the_provider_buttons_a_switch_for_both_and_the_waiting() {
    let fake = with_ids();
    let shown = group(&fake);
    assert_eq!(shown.matches("name=\"both\"").count(), 2);
    assert!(
        !shown.contains("name=\"address\""),
        "no paste before a Connect"
    );
    connect(&fake, 1, "kind=google");
    let shown = group(&fake);
    assert!(shown.contains(strings::SIGN_WAITING));
    assert!(shown.contains("action=\"/connect/paste\""));
    assert!(shown.contains("name=\"address\""));
}

// --- the back page ----------------------------------------------------------------------------------------------

#[test]
fn the_back_page_is_one_fixed_page_that_never_holds_what_the_address_carries() {
    let fake = with_ids();
    let plain = get(&fake, "/connect/back");
    let with_query = get(
        &fake,
        &format!("/connect/back?code={}&state=S.nota.local", encoded(CODE)),
    );
    assert_eq!(plain.code, 200);
    assert_eq!(
        plain.body, with_query.body,
        "the same bytes whatever the query"
    );
    let text = with_query.text();
    assert!(!text.contains("MARKCODE") && !text.contains("S.nota.local"));
    assert!(text.contains("action=\"/connect/finish\""));
    assert!(
        text.contains("history.replaceState"),
        "the query leaves the address bar"
    );
    assert_eq!(with_query.header("cache-control"), Some("no-store"));
    assert_eq!(with_query.header("referrer-policy"), Some("no-referrer"));
    assert_eq!(post(&fake, "/connect/back", SAME, "").code, 405);
}

#[test]
fn the_back_page_shows_nothing_of_the_device() {
    let fake = with_ids();
    let text = get(&fake, "/connect/back").text();
    for private in [
        "battery",
        "Battery",
        "nota.local",
        "/settings",
        "<nav",
        "class=\"rail",
    ] {
        assert!(!text.contains(private), "{private}");
    }
}

// --- finish and paste -------------------------------------------------------------------------------------------

#[test]
fn a_state_is_accepted_once_and_the_code_goes_to_the_redeem() {
    let fake = with_ids();
    let state = started(&fake, "google");
    let body = format!("state={}&code={}", encoded(&state), encoded(CODE));
    let answer = finish(&fake, &body);
    assert_redirect(&answer, &notice("conn-sign-back"));
    let redeems = fake.conn_redeems();
    assert_eq!(redeems.len(), 1);
    assert_eq!(redeems[0].1, CODE);
    assert!(matches!(fake.sign_view(), SignView::Redeeming(_)));
    let again = finish(&fake, &body);
    assert_redirect(&again, &notice("conn-sign-expired"));
    assert_eq!(fake.conn_redeems().len(), 1, "used once");
}

#[test]
fn a_state_that_was_not_made_is_refused_and_does_not_cancel_the_sign_in() {
    let fake = with_ids();
    let state = started(&fake, "microsoft");
    let forged = format!(
        "state=AAAAAAAAAAAAAAAAAAAAAA.nota.local&code={}",
        encoded(CODE)
    );
    assert_redirect(&finish(&fake, &forged), &notice("conn-sign-expired"));
    assert!(fake.conn_redeems().is_empty());
    assert!(
        matches!(fake.sign_view(), SignView::Waiting(_)),
        "the user's sign-in still waits"
    );
    let right = format!("state={}&code={}", encoded(&state), encoded(CODE));
    assert_redirect(&finish(&fake, &right), &notice("conn-sign-back"));
}

#[test]
fn a_state_older_than_the_wait_is_refused() {
    let fake = with_ids();
    let state = started(&fake, "google");
    let body = format!("state={}&code={}", encoded(&state), encoded(CODE));
    fake.advance_sign(P_SIGN_WAIT);
    fake.advance_sign(nota_core::time::Millis::new(1));
    assert_redirect(&finish(&fake, &body), &notice("conn-sign-expired"));
    assert!(fake.conn_redeems().is_empty());
    assert_eq!(fake.sign_view(), SignView::Idle);
}

#[test]
fn the_providers_error_is_shown_in_plain_words_and_connect_is_offered_again() {
    let fake = with_ids();
    let state = started(&fake, "google");
    let answer = finish(
        &fake,
        &format!("state={}&error=access_denied", encoded(&state)),
    );
    assert_redirect(&answer, "/settings/connections#conn");
    assert!(matches!(
        fake.sign_view(),
        SignView::Refused {
            why: SignRefusal::Consent,
            ..
        }
    ));
    let shown = group(&fake);
    assert!(shown.contains(strings::SIGN_CONSENT));
    assert!(
        shown.contains("action=\"/settings/conn/1/connect\""),
        "Connect again"
    );
    let state = started(&fake, "google");
    finish(
        &fake,
        &format!("state={}&error=odd_provider_word", encoded(&state)),
    );
    let shown = group(&fake);
    assert!(shown.contains(strings::SIGN_OTHER) && shown.contains("odd_provider_word"));
}

#[test]
fn a_post_without_a_state_or_with_both_answers_is_not_a_sign_in() {
    let fake = with_ids();
    let state = started(&fake, "google");
    for body in [
        "code=x".to_owned(),
        format!("state={}", encoded(&state)),
        format!("state={}&code=x&error=y", encoded(&state)),
        "state=&code=x".to_owned(),
    ] {
        assert_redirect(&finish(&fake, &body), &notice("conn-paste-bad"));
    }
    assert!(fake.conn_redeems().is_empty());
    assert!(
        matches!(fake.sign_view(), SignView::Waiting(_)),
        "nothing was used"
    );
    assert_eq!(
        post(&fake, "/connect/finish", CROSS, "state=a&code=b").code,
        403
    );
    assert_eq!(get(&fake, "/connect/finish").code, 405);
}

#[test]
fn a_pasted_address_is_read_the_same_way() {
    let fake = with_ids();
    let state = started(&fake, "microsoft");
    let address = format!(
        "https://micronota.io/connect/?code={}&state={}",
        encoded(CODE),
        encoded(&state)
    );
    let answer = post(
        &fake,
        "/connect/paste",
        SAME,
        &format!("address={}", encoded(&address)),
    );
    assert_redirect(&answer, &notice("conn-sign-back"));
    assert_eq!(fake.conn_redeems()[0].1, CODE);
}

#[test]
fn a_pasted_address_of_an_old_connect_or_another_device_is_refused() {
    let fake = with_ids();
    let state = started(&fake, "google");
    let paste = |address: &str| {
        post(
            &fake,
            "/connect/paste",
            SAME,
            &format!("address={}", encoded(address)),
        )
    };
    let other = format!(
        "http://nota.local/connect/back?code={}&state=ZZZZZZZZZZZZZZZZZZZZZZ.nota.local",
        encoded(CODE)
    );
    assert_redirect(&paste(&other), &notice("conn-sign-expired"));
    let mine = format!(
        "http://nota.local/connect/back?code={}&state={}",
        encoded(CODE),
        encoded(&state)
    );
    fake.advance_sign(P_SIGN_WAIT);
    fake.advance_sign(nota_core::time::Millis::new(1));
    assert_redirect(&paste(&mine), &notice("conn-sign-expired"));
    assert!(fake.conn_redeems().is_empty());
    for text in [
        "",
        "hello",
        "https://micronota.io/connect/",
        "https://x/?code=a",
    ] {
        assert_redirect(&paste(text), &notice("conn-paste-bad"));
    }
    assert_eq!(post(&fake, "/connect/paste", CROSS, "address=x").code, 403);
}

#[test]
fn no_answer_holds_a_code_a_state_or_a_secret() {
    let fake = with_ids();
    post(
        &fake,
        "/settings/conn/google",
        SAME,
        &format!("client={GOOGLE_ID}&secret={SECRET}"),
    );
    let state = started(&fake, "google");
    let (random, _) = state.split_once('.').unwrap();
    let answers = [
        finish(
            &fake,
            &format!("state={}&code={}", encoded(&state), encoded(CODE)),
        ),
        finish(
            &fake,
            &format!("state={}&code={}", encoded(&state), encoded(CODE)),
        ),
        post(
            &fake,
            "/connect/paste",
            SAME,
            &format!("address={}", encoded(CODE)),
        ),
        get(&fake, "/connect/back"),
    ];
    for answer in answers {
        let all = format!("{}{}", answer.head, answer.text());
        for secret in [CODE, "MARKCODE", random, SECRET, "MARKSECRET"] {
            assert!(!all.contains(secret), "{secret} in {all}");
        }
    }
    let page = get(&fake, "/settings/connections").text();
    for secret in [CODE, "MARKCODE", random, SECRET] {
        assert!(!page.contains(secret), "{secret}");
    }
}

#[test]
fn a_signed_in_row_with_nothing_chosen_says_choose_and_the_same_route_leads_to_the_offer() {
    use nota_core::connect::{Offer, SetupStage, SetupView};
    let fake = with_ids();
    fake.set_connection(
        Slot::Cal,
        card(Slot::Cal, Kind::Microsoft, read(2)),
        settings(Kind::Microsoft, "alice@example.test"),
        FirstSync::Open(None),
    );
    let shown = group(&fake);
    assert!(
        shown.contains(strings::CONN_CHOOSE_CAL),
        "nothing chosen yet"
    );
    assert!(shown.contains(strings::CONN_CHOOSE_HINT));
    assert!(!shown.contains(strings::CONN_CHANGE_CAL));
    let answer = post(&fake, "/settings/conn/1/choose", CROSS, "step=change");
    assert_eq!(
        answer.code, 403,
        "a cross-site post is refused as for every change"
    );
    let answer = post(&fake, "/settings/conn/1/choose", SAME, "step=change");
    assert_redirect(&answer, "/settings/conn/1/caldav");
    assert_eq!(fake.conn_ops().last(), Some(&ConnOp::Change(Slot::Cal)));

    // the account's calendars are the offer, and the pick is stored through the same route
    fake.set_conn_setup(Some(SetupView {
        slot: Slot::Cal,
        address: String::new(),
        user: String::new(),
        change: false,
        stage: SetupStage::Offered(Offer {
            names: vec!["Calendar".to_owned(), "Family".to_owned()],
            chosen: None,
            others: Vec::new(),
        }),
    }));
    let html = get(&fake, "/settings/conn/1/choose").text();
    assert!(html.contains("name=\"chosen\" value=\"1\""));
    assert!(
        html.contains("name=\"first\""),
        "the first-sync question comes with the first choice"
    );
    let answer = post(&fake, "/settings/conn/1/choose", SAME, "chosen=1&first=new");
    assert_eq!(answer.code, 303);
    assert!(matches!(
        fake.conn_ops().last(),
        Some(ConnOp::Pick(Slot::Cal, pick)) if pick.chosen == 1
    ));

    // a row that has something chosen says Change
    fake.set_conn_picked(Slot::Cal, &["Family"]);
    let shown = group(&fake);
    assert!(shown.contains(strings::CONN_CHANGE_CAL) && shown.contains("Syncs: Family"));
}

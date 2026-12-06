// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Password and API group through the routes.

use std::net::Ipv4Addr;

use nota_core::params::P_API_TOKENS;
use nota_core::settings::{Networks, Secret};
use nota_core::time::{Millis, UnixSecs};
use nota_core::web::ApInfo;

use crate::backend::WebBackend;
use crate::fake::FakeBackend;
use crate::http::percent_encode;
use crate::pages::strings;
use crate::routes::test_http::{get, post, Answer};

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const CROSS: &str = "Sec-Fetch-Site: cross-site\r\n";
const PASSWORD: &str = "correct horse battery";
const OTHER: &str = "another long passphrase";
/// 2026-10-21 12:00 UTC.
const NOW: i64 = 1_792_584_000;

fn device() -> FakeBackend {
    let fake = FakeBackend::new(3);
    fake.set_clock_state(Some(UnixSecs::new(NOW)));
    fake
}

fn protected() -> FakeBackend {
    let fake = device();
    fake.set_password(PASSWORD).expect("password set");
    fake
}

fn fields(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(name, value)| format!("{name}={}", percent_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn set_form(current: Option<&str>, new: &str, again: &str) -> String {
    let mut pairs = Vec::new();
    if let Some(current) = current {
        pairs.push((strings::F_PW_CURRENT, current));
    }
    pairs.push((strings::F_PW_NEW, new));
    pairs.push((strings::F_PW_AGAIN, again));
    fields(&pairs)
}

fn post_set(fake: &FakeBackend, body: &str) -> Answer {
    post(fake, "/settings/password", SAME, body)
}

fn make(fake: &FakeBackend, name: &str) -> Answer {
    post(
        fake,
        "/settings/tokens",
        SAME,
        &fields(&[(strings::F_TOKEN_NAME, name)]),
    )
}

fn revoke(fake: &FakeBackend, name: &str) -> Answer {
    post(
        fake,
        "/settings/tokens/revoke",
        SAME,
        &fields(&[(strings::F_TOKEN_NAME, name)]),
    )
}

fn assert_redirect(answer: &Answer, location: &str) {
    assert_eq!(answer.code, 303, "{}", answer.head);
    assert_eq!(answer.header("location"), Some(location));
}

/// The token text of the answer page that shows it.
fn token_of(answer: &Answer) -> String {
    assert_eq!(answer.code, 200, "{}", answer.head);
    let html = answer.text();
    let start = html.find("id=\"new-token\">").expect("the token") + "id=\"new-token\">".len();
    html[start..start + html[start..].find("</code>").expect("end")].to_string()
}

fn group_of(html: &str) -> String {
    let start = html
        .find("<section class=\"card\" id=\"password\">")
        .expect("the password group");
    let end = start + html[start..].find("</section>").expect("end of group");
    html[start..end].to_string()
}

fn group(fake: &FakeBackend) -> String {
    group_of(&get(fake, "/settings/access").text())
}

fn ap() -> ApInfo {
    ApInfo {
        ssid: "NOTA-3F2A".to_string(),
        pass: Secret::new("k7m2p9x4qa".to_string()),
        addr: Ipv4Addr::new(192, 168, 4, 1),
    }
}

#[test]
fn the_group_says_what_the_password_protects_and_what_not() {
    let html = group(&device());
    assert!(html.contains("<h2>Password and API</h2>"));
    // Plain HTTP, what it protects, what it does not
    assert!(html.contains("plain HTTP"));
    assert!(html.contains("unencrypted"));
    assert!(html.contains("keeps out other people on the network who do not listen"));
    assert!(html.contains("does not protect against someone who reads the network"));
    assert!(html.contains("someone who has the device in hand"));
}

#[test]
fn without_a_password_the_group_offers_to_set_one_and_no_token() {
    let fake = device();
    let page = get(&fake, "/settings/access").text();
    assert!(page.contains(strings::NO_LOGIN));
    assert!(!page.contains(strings::LOGIN_SET));
    let html = group_of(&page);
    assert!(html.contains(strings::PW_NOT_SET));
    assert!(html.contains("action=\"/settings/password\""));
    assert!(!html.contains(strings::F_PW_CURRENT), "nothing to confirm");
    assert!(html.contains(strings::PW_SAVE));
    assert!(html.contains(strings::TOKENS_NEED_PASSWORD));
    assert!(!html.contains("action=\"/settings/tokens\""));
    assert!(!html.contains("action=\"/logout\""));
    assert!(!html.contains("/settings/password/remove"));
}

#[test]
fn a_password_is_set_with_the_new_one_twice() {
    let fake = device();
    let answer = post_set(&fake, &set_form(None, PASSWORD, PASSWORD));
    assert_redirect(&answer, "/settings/access?msg=password-saved");
    assert!(fake.password_set());
    assert!(fake.check_password(PASSWORD));
    assert!(!fake.check_password(OTHER));
    assert_eq!(fake.auth_writes(), 1);
}

#[test]
fn a_password_under_the_rule_or_not_repeated_is_refused() {
    let fake = device();
    let short = post_set(&fake, &set_form(None, "short", "short"));
    assert_eq!(short.code, 400, "{}", short.head);
    assert!(short
        .text()
        .contains("the password needs at least 8 characters"));
    let differ = post_set(&fake, &set_form(None, PASSWORD, OTHER));
    assert_eq!(differ.code, 400);
    assert!(differ.text().contains(strings::PW_MISMATCH));
    let missing = post_set(&fake, &fields(&[(strings::F_PW_NEW, PASSWORD)]));
    assert_eq!(missing.code, 400, "no repeat is a mismatch");
    assert!(!fake.password_set());
    assert_eq!(fake.auth_writes(), 0);
    // what was typed is not echoed
    for answer in [&short, &differ, &missing] {
        assert!(!answer.text().contains(PASSWORD));
        assert!(!answer.text().contains(OTHER));
    }
}

#[test]
fn eight_characters_count_as_characters_not_bytes() {
    let fake = device();
    let six_wide = "äöüäöü";
    assert!(six_wide.len() >= 8 && six_wide.chars().count() < 8);
    let answer = post_set(&fake, &set_form(None, six_wide, six_wide));
    assert_eq!(answer.code, 400);
    let eight = "äöüäöüäö";
    let answer = post_set(&fake, &set_form(None, eight, eight));
    assert_redirect(&answer, "/settings/access?msg=password-saved");
}

#[test]
fn a_change_needs_the_current_password() {
    let fake = protected();
    for current in [None, Some(""), Some(OTHER)] {
        let answer = post_set(&fake, &set_form(current, OTHER, OTHER));
        assert_eq!(answer.code, 400, "{current:?}: {}", answer.head);
        assert!(answer.text().contains(strings::PW_WRONG_CURRENT));
        assert!(fake.check_password(PASSWORD), "unchanged: {current:?}");
        assert!(!fake.check_password(OTHER));
    }
    assert_eq!(fake.auth_writes(), 1, "only the set of the fixture");
    let answer = post_set(&fake, &set_form(Some(PASSWORD), OTHER, OTHER));
    assert_redirect(&answer, "/settings/access?msg=password-saved");
    assert!(fake.check_password(OTHER));
    assert!(!fake.check_password(PASSWORD));
}

#[test]
fn a_change_ends_every_login_and_keeps_the_tokens() {
    let fake = protected();
    let token = fake.add_token("laptop").expect("token");
    let cookie = fake.open_session(Millis::new(5)).expect("session");
    assert!(fake.session_open(&cookie));
    post_set(&fake, &set_form(Some(PASSWORD), OTHER, OTHER));
    assert!(!fake.session_open(&cookie), "sessions end with the change");
    assert!(fake.check_token(&token), "a change is not a removal");
}

#[test]
fn a_write_token_is_made_only_after_the_confirmation_and_keeps_its_scope() {
    let fake = protected();
    let asked = post(&fake, "/settings/tokens", SAME, "name=agent&scope=write");
    assert_eq!(asked.code, 200);
    assert!(asked.text().contains(strings::TOKEN_WRITE_NOTE));
    assert!(
        fake.api_tokens().is_empty(),
        "nothing is made before the yes"
    );
    let made = post(
        &fake,
        "/settings/tokens",
        SAME,
        "name=agent&scope=write&confirm=1",
    );
    assert_eq!(made.code, 200);
    let tokens = fake.api_tokens();
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].scope(), nota_core::auth::Scope::Write);
    let plain = post(&fake, "/settings/tokens", SAME, "name=reader&scope=read");
    assert_eq!(plain.code, 200);
    assert_eq!(fake.api_tokens()[1].scope(), nota_core::auth::Scope::Read);
    let bad = post(&fake, "/settings/tokens", SAME, "name=x&scope=admin");
    assert_eq!(bad.code, 303);
    assert_eq!(fake.api_tokens().len(), 2);
}

#[test]
fn a_page_with_a_password_offers_the_change_log_out_and_remove() {
    let fake = protected();
    let page = get(&fake, "/settings/access").text();
    assert!(page.contains(strings::LOGIN_SET));
    assert!(!page.contains(strings::NO_LOGIN));
    let html = group_of(&page);
    assert!(html.contains(strings::PW_IS_SET));
    assert!(html
        .contains("name=\"current\" type=\"password\" required autocomplete=\"current-password\""));
    assert!(html.contains("autocomplete=\"new-password\""));
    assert!(
        html.contains(strings::PW_CHANGE_NOTE),
        "a change ends all logins"
    );
    assert!(html.contains(strings::PW_CHANGE));
    assert!(html.contains(
        "<form method=\"post\" action=\"/logout\"><button type=\"submit\">Log out</button></form>"
    ));
    assert!(html.contains("href=\"/settings/password/remove\""));
}

#[test]
fn the_removal_names_how_many_tokens_it_revokes() {
    let fake = protected();
    let none = get(&fake, "/settings/password/remove").text();
    assert!(none.contains(strings::PW_REMOVE_TITLE));
    assert!(!none.contains("also revokes"));
    fake.add_token("one").expect("token");
    fake.add_token("two").expect("token");
    let two = get(&fake, "/settings/password/remove");
    assert_eq!(two.code, 200);
    assert_eq!(two.header("cache-control"), Some("no-store"));
    assert!(two
        .text()
        .contains("Removing the password also revokes 2 API tokens."));
    assert!(two.text().contains("action=\"/settings/password/remove\""));
    // nothing changed by asking
    assert!(fake.password_set());
    assert_eq!(fake.api_tokens().len(), 2);
}

#[test]
fn removing_the_password_revokes_every_token() {
    let fake = protected();
    let one = fake.add_token("one").expect("token");
    let two = fake.add_token("two").expect("token");
    assert!(fake.check_token(&one));
    let answer = post(&fake, "/settings/password/remove", SAME, "");
    assert_redirect(&answer, "/settings/access?msg=password-removed");
    assert!(!fake.password_set());
    assert!(fake.api_tokens().is_empty());
    assert!(
        !fake.check_token(&one) && !fake.check_token(&two),
        "refused at once"
    );
    let page = get(&fake, "/settings/access?msg=password-removed").text();
    assert!(page.contains(strings::NOTICE_PASSWORD_REMOVED));
    assert!(group_of(&page).contains(strings::TOKENS_NEED_PASSWORD));
}

#[test]
fn with_no_password_there_is_nothing_to_remove() {
    let fake = device();
    assert_redirect(&get(&fake, "/settings/password/remove"), "/settings/access");
    assert_redirect(
        &post(&fake, "/settings/password/remove", SAME, ""),
        "/settings/access",
    );
    assert_eq!(fake.auth_writes(), 0);
}

#[test]
fn a_token_is_made_only_while_a_password_is_set() {
    let fake = device();
    let answer = make(&fake, "laptop");
    assert_eq!(answer.code, 400, "{}", answer.head);
    assert!(answer
        .text()
        .contains("a token can be made only while a page password is set"));
    assert!(fake.api_tokens().is_empty());
    assert_eq!(fake.auth_writes(), 0);
}

#[test]
fn a_new_token_is_shown_once_and_works() {
    let fake = protected();
    let answer = make(&fake, "laptop");
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    let token = token_of(&answer);
    assert!(token.starts_with("nota_"), "{token}");
    assert!(fake.check_token(&token));
    let html = answer.text();
    assert!(html.contains(strings::TOKEN_MADE_NOTE));
    assert!(html.contains("data-copy=\"new-token\""));
    assert!(
        html.contains("src=\"/a/more.js?v="),
        "the copy button's script"
    );
    assert_eq!(html.matches(&token).count(), 1);
    // never again: not on the settings page, not on the notice, not on a refusal
    for page in [
        get(&fake, "/settings/access").text(),
        get(&fake, "/settings/access?msg=token-revoked").text(),
        get(&fake, "/settings/password/remove").text(),
        make(&fake, "laptop").text(),
    ] {
        assert!(!page.contains(&token));
    }
}

#[test]
fn the_list_shows_names_with_made_and_last_used() {
    let fake = protected();
    let token = token_of(&make(&fake, "laptop"));
    let html = group(&fake);
    assert!(html.contains("<strong>laptop</strong>"));
    assert!(
        html.contains("Made Wed 21 Oct 14:00, last used never"),
        "{html}"
    );
    assert!(html.contains("action=\"/settings/tokens/revoke\""));
    assert!(html.contains("name=\"name\" value=\"laptop\""));
    fake.set_clock_state(Some(UnixSecs::new(NOW + 3 * 3600)));
    assert!(fake.check_token(&token));
    let html = group(&fake);
    assert!(html.contains("last used Wed 21 Oct 17:00"), "{html}");
}

#[test]
fn at_most_the_parameter_many_tokens_can_exist() {
    let fake = protected();
    for n in 0..P_API_TOKENS {
        token_of(&make(&fake, &format!("t{n}")));
    }
    let full = group(&fake);
    assert!(full.contains(strings::TOKENS_FULL));
    assert!(
        !full.contains("action=\"/settings/tokens\""),
        "no form when full"
    );
    let answer = make(&fake, "one more");
    assert_eq!(answer.code, 400);
    assert!(answer
        .text()
        .contains("at most 3 tokens can exist, revoke one first"));
    assert_eq!(fake.api_tokens().len(), P_API_TOKENS);
    // revoking one makes room
    assert_redirect(&revoke(&fake, "t0"), "/settings/access?msg=token-revoked");
    assert!(group(&fake).contains("action=\"/settings/tokens\""));
    token_of(&make(&fake, "one more"));
}

#[test]
fn a_bad_name_is_refused_with_the_name_as_typed() {
    let fake = protected();
    token_of(&make(&fake, "laptop"));
    let empty = make(&fake, "   ");
    assert_eq!(empty.code, 400);
    assert!(empty.text().contains("the token needs a name"));
    let taken = make(&fake, "laptop");
    assert_eq!(taken.code, 400);
    assert!(taken.text().contains("a token of that name exists"));
    assert!(
        taken.text().contains("value=\"laptop\""),
        "the name is kept"
    );
    let long = make(&fake, &"x".repeat(25));
    assert_eq!(long.code, 400);
    assert_eq!(fake.api_tokens().len(), 1);
}

#[test]
fn a_hostile_name_is_escaped_everywhere() {
    let fake = protected();
    let name = "<script>x()</script>\"'&";
    token_of(&make(&fake, name));
    let escaped = crate::html::Html::new().text(name).as_str().to_string();
    let page = get(&fake, "/settings/access").text();
    assert!(!page.contains("<script>x()"));
    assert!(group_of(&page).contains(&format!("<strong>{escaped}</strong>")));
    assert!(group_of(&page).contains(&format!("name=\"name\" value=\"{escaped}\"")));
    // and in the refusal that gives it back
    let again = make(&fake, name);
    assert_eq!(again.code, 400);
    assert!(!again.text().contains("<script>x()"));
}

#[test]
fn a_revoked_token_is_refused_at_once() {
    let fake = protected();
    let keep = token_of(&make(&fake, "keep"));
    let gone = token_of(&make(&fake, "gone"));
    assert!(fake.check_token(&gone));
    assert_redirect(&revoke(&fake, "gone"), "/settings/access?msg=token-revoked");
    assert!(!fake.check_token(&gone));
    assert!(fake.check_token(&keep));
    assert_redirect(&revoke(&fake, "gone"), "/settings/access?msg=token-gone");
    assert_redirect(&revoke(&fake, ""), "/settings/access?msg=token-gone");
    let page = get(&fake, "/settings/access?msg=token-gone").text();
    assert!(page.contains(strings::NOTICE_TOKEN_GONE));
    assert!(!group_of(&page).contains("<strong>gone</strong>"));
}

#[test]
fn the_group_is_not_offered_in_setup_mode() {
    let fake = device();
    fake.set_networks(Networks::new());
    fake.set_hotspot(ap(), true);
    let page = get(&fake, "/settings/access").text();
    assert!(!page.contains("id=\"password\""));
    assert!(!page.contains("action=\"/settings/password\""));
}

#[test]
fn every_post_takes_the_cross_site_rule_first() {
    let fake = protected();
    fake.add_token("laptop").expect("token");
    let cases = [
        ("/settings/password", set_form(Some(PASSWORD), OTHER, OTHER)),
        ("/settings/password/remove", String::new()),
        (
            "/settings/tokens",
            fields(&[(strings::F_TOKEN_NAME, "new")]),
        ),
        (
            "/settings/tokens/revoke",
            fields(&[(strings::F_TOKEN_NAME, "laptop")]),
        ),
    ];
    for (target, body) in cases {
        let answer = post(&fake, target, CROSS, &body);
        assert_eq!(answer.code, 403, "{target}: {}", answer.head);
    }
    assert!(fake.check_password(PASSWORD), "nothing changed");
    assert_eq!(fake.api_tokens().len(), 1);
    assert_eq!(
        fake.auth_writes(),
        2,
        "the fixture's password and token only"
    );
}

#[test]
fn the_routes_take_only_their_methods() {
    let fake = protected();
    for target in [
        "/settings/password",
        "/settings/tokens",
        "/settings/tokens/revoke",
    ] {
        let answer = get(&fake, target);
        assert_eq!(answer.code, 405, "{target}");
        assert_eq!(answer.header("allow"), Some("POST"));
    }
    let answer = get(&fake, "/settings/password/remove");
    assert_eq!(answer.code, 200, "the question is a GET");
}

#[test]
fn no_page_holds_a_password_or_a_token_after_the_answer_page() {
    let fake = device();
    let mut pages = vec![
        post_set(&fake, &set_form(None, "short", "short")),
        post_set(&fake, &set_form(None, PASSWORD, OTHER)),
        post_set(&fake, &set_form(None, PASSWORD, PASSWORD)),
        post_set(&fake, &set_form(Some(OTHER), OTHER, OTHER)),
        post_set(&fake, &set_form(Some(PASSWORD), OTHER, OTHER)),
    ];
    let token = token_of(&make(&fake, "laptop"));
    pages.extend([
        make(&fake, "laptop"),
        revoke(&fake, "nope"),
        get(&fake, "/settings/access"),
        get(&fake, "/settings/access?msg=password-saved"),
        get(&fake, "/settings/password/remove"),
        get(&fake, "/status"),
        get(&fake, "/"),
    ]);
    for answer in pages {
        let (head, text) = (answer.head.clone(), answer.text());
        for secret in [PASSWORD, OTHER, token.as_str()] {
            assert!(!text.contains(secret), "{secret} in a page");
            assert!(!head.contains(secret), "{secret} in a head");
        }
        assert!(!text.contains("pwh") && !text.contains("apitok"));
    }
}

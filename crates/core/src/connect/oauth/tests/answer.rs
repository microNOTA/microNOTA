// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::connect::conv::{Answer, Flow, Head};
use crate::connect::oauth::{
    label_from_id_token, ErrorWord, Grant, Granted, TokenAnswer, TokenReader,
};
use crate::text::b64url;

fn id_token(claims: &str) -> String {
    format!("e30.{}.c2ln", b64url::encode(claims.as_bytes()))
}

fn word(answer: TokenAnswer) -> String {
    match answer {
        TokenAnswer::Other(word) => word.to_string(),
        other => panic!("not Other: {other:?}"),
    }
}

fn granted(answer: TokenAnswer) -> Granted {
    match answer {
        TokenAnswer::Ok(granted) => granted,
        other => panic!("not Ok: {other:?}"),
    }
}

fn parse(grant: Grant, status: u16, body: &str) -> TokenAnswer {
    TokenAnswer::parse(grant, status, body.as_bytes())
}

#[test]
fn a_code_answer_holds_both_tokens_and_the_label() {
    let body = format!(
        r#"{{"token_type":"Bearer","expires_in":3599,"access_token":"AT","refresh_token":"RT","id_token":"{}"}}"#,
        id_token(r#"{"email":"me@example.com","sub":"1"}"#)
    );
    let granted = granted(parse(Grant::Code, 200, &body));
    assert_eq!(granted.access.expose(), "AT");
    assert_eq!(granted.refresh.unwrap().expose(), "RT");
    assert_eq!(granted.label.as_deref(), Some("me@example.com"));
}

#[test]
fn a_refresh_answer_may_leave_the_refresh_token_as_it_is() {
    let granted = granted(parse(
        Grant::Refresh,
        200,
        r#"{"access_token":"AT2","expires_in":"3600"}"#,
    ));
    assert_eq!(granted.access.expose(), "AT2");
    assert!(granted.refresh.is_none());
    assert!(granted.label.is_none());
}

#[test]
fn a_rotated_refresh_token_comes_with_a_refresh() {
    let granted = granted(parse(
        Grant::Refresh,
        200,
        r#"{"access_token":"A","refresh_token":"R2"}"#,
    ));
    assert_eq!(granted.refresh.unwrap().expose(), "R2");
}

#[test]
fn a_code_answer_without_a_refresh_token_is_a_failure() {
    for body in [
        r#"{"access_token":"A"}"#,
        r#"{"access_token":"A","refresh_token":""}"#,
        r#"{"access_token":"A","refresh_token":null}"#,
    ] {
        assert_eq!(
            word(parse(Grant::Code, 200, body)),
            "no_refresh_token",
            "{body}"
        );
    }
}

#[test]
fn a_token_over_its_limit_is_a_failure() {
    let long = "x".repeat(4_097);
    let access = format!(r#"{{"access_token":"{long}","refresh_token":"R"}}"#);
    assert_eq!(word(parse(Grant::Code, 200, &access)), "too_long");
    let refresh = format!(r#"{{"access_token":"A","refresh_token":"{long}"}}"#);
    assert_eq!(word(parse(Grant::Code, 200, &refresh)), "too_long");
    let edge = "x".repeat(4_096);
    let body = format!(r#"{{"access_token":"{edge}","refresh_token":"{edge}"}}"#);
    assert!(matches!(parse(Grant::Code, 200, &body), TokenAnswer::Ok(_)));
}

#[test]
fn an_answer_that_is_no_token_is_malformed() {
    for body in [
        "",
        "not json",
        "[]",
        "{}",
        r#"{"access_token":""}"#,
        r#"{"access_token":5}"#,
        r#"{"access_token":"a\u0007b","refresh_token":"R"}"#,
    ] {
        assert_eq!(word(parse(Grant::Code, 200, body)), "malformed", "{body:?}");
    }
}

#[test]
fn the_error_words_are_classes() {
    let class =
        |word: &str, description: Option<&str>| match TokenAnswer::of_error(word, description) {
            TokenAnswer::Consent => "consent".to_owned(),
            TokenAnswer::Admin => "admin".to_owned(),
            TokenAnswer::InvalidClient => "invalid_client".to_owned(),
            TokenAnswer::InvalidGrant => "invalid_grant".to_owned(),
            TokenAnswer::Other(word) => format!("other:{word}"),
            TokenAnswer::Ok(_) => "ok".to_owned(),
        };
    for (word, expected) in [
        ("access_denied", "consent"),
        ("consent_required", "consent"),
        ("interaction_required", "consent"),
        ("login_required", "consent"),
        ("admin_policy_enforced", "admin"),
        ("invalid_client", "invalid_client"),
        ("unauthorized_client", "invalid_client"),
        ("invalid_grant", "invalid_grant"),
        ("invalid_scope", "other:invalid_scope"),
        ("temporarily_unavailable", "other:temporarily_unavailable"),
        ("", "other:unknown"),
        ("two words", "other:unknown"),
        ("<script>", "other:unknown"),
    ] {
        assert_eq!(class(word, None), expected, "{word:?}");
    }
    assert_eq!(
        class(
            "invalid_grant",
            Some("AADSTS65001: The user has not consented")
        ),
        "consent"
    );
    assert_eq!(
        class(
            "consent_required",
            Some("AADSTS90094: admin consent is required")
        ),
        "admin"
    );
    assert_eq!(
        class(
            "invalid_grant",
            Some("AADSTS70008: The provided authorization code has expired")
        ),
        "invalid_grant"
    );
    assert_eq!(
        class(
            "invalid_client",
            Some("AADSTS7000215: Invalid client secret")
        ),
        "invalid_client"
    );
}

#[test]
fn an_error_word_is_cut_to_a_safe_alphabet_and_length() {
    assert_eq!(ErrorWord::of("invalid_request").as_str(), "invalid_request");
    assert_eq!(ErrorWord::of("a-b.c_d").as_str(), "a-b.c_d");
    assert_eq!(ErrorWord::of(&"a".repeat(64)).as_str().len(), 64);
    assert_eq!(ErrorWord::of(&"a".repeat(65)).as_str(), "unknown");
    assert_eq!(ErrorWord::of("é").as_str(), "unknown");
}

#[test]
fn an_error_answer_is_classified_by_its_body_before_its_status() {
    let body =
        r#"{"error":"invalid_grant","error_description":"AADSTS70008: expired\r\nTrace ID: x"}"#;
    assert!(matches!(
        parse(Grant::Code, 400, body),
        TokenAnswer::InvalidGrant
    ));
    assert!(matches!(
        parse(Grant::Refresh, 400, body),
        TokenAnswer::InvalidGrant
    ));
    assert!(matches!(
        parse(Grant::Code, 401, r#"{"error":"invalid_client"}"#),
        TokenAnswer::InvalidClient
    ));
    assert!(matches!(
        parse(Grant::Code, 400, r#"{"error":"admin_policy_enforced"}"#),
        TokenAnswer::Admin
    ));
    assert_eq!(
        word(parse(Grant::Code, 400, r#"{"error":"invalid_request"}"#)),
        "invalid_request"
    );
}

#[test]
fn an_error_with_a_success_status_is_still_an_error() {
    assert!(matches!(
        parse(Grant::Code, 200, r#"{"error":"access_denied"}"#),
        TokenAnswer::Consent
    ));
}

#[test]
fn a_failure_without_an_error_body_is_its_status() {
    assert_eq!(
        word(parse(Grant::Code, 502, "<html>bad gateway</html>")),
        "http_502"
    );
    assert_eq!(word(parse(Grant::Code, 503, "")), "http_503");
    assert_eq!(word(parse(Grant::Refresh, 400, "{}")), "http_400");
}

#[test]
fn the_label_is_the_address_then_the_user_name_then_the_name() {
    let label = |claims: &str| label_from_id_token(&id_token(claims));
    assert_eq!(
        label(r#"{"email":"a@b.c","preferred_username":"p","name":"N"}"#).as_deref(),
        Some("a@b.c")
    );
    assert_eq!(
        label(r#"{"preferred_username":"p@x.y","name":"N"}"#).as_deref(),
        Some("p@x.y")
    );
    assert_eq!(
        label(r#"{"name":"Ada Lovelace"}"#).as_deref(),
        Some("Ada Lovelace")
    );
    assert_eq!(
        label(r#"{"email":"  ","preferred_username":"p"}"#).as_deref(),
        Some("p")
    );
    assert_eq!(
        label(r#"{"email":"a\nb","preferred_username":"p"}"#).as_deref(),
        Some("p")
    );
    assert_eq!(label(r#"{"sub":"1"}"#), None);
    assert_eq!(label(r#"{"email":5}"#), None);
}

#[test]
fn a_token_that_is_not_a_jwt_has_no_label() {
    assert_eq!(label_from_id_token(""), None);
    assert_eq!(label_from_id_token("abc"), None);
    assert_eq!(label_from_id_token("a.!!!.c"), None);
    assert_eq!(
        label_from_id_token(&format!("a.{}.c", b64url::encode(b"not json"))),
        None
    );
    let big = format!(r#"{{"email":"a@b.c","pad":"{}"}}"#, "x".repeat(9_000));
    assert_eq!(
        label_from_id_token(&id_token(&big)),
        None,
        "claims over their bound"
    );
}

#[test]
fn a_long_label_is_cut_at_a_character() {
    let long = format!("{}é", "a".repeat(127));
    let cut = label_from_id_token(&id_token(&format!(r#"{{"email":"{long}"}}"#))).unwrap();
    assert_eq!(cut, "a".repeat(127));
    let exact = "a".repeat(128);
    let kept = label_from_id_token(&id_token(&format!(r#"{{"email":"{exact}"}}"#))).unwrap();
    assert_eq!(kept.len(), 128);
}

fn read(pieces: &[&[u8]], status: u16) -> TokenReader {
    let mut reader = TokenReader::new();
    assert_eq!(reader.head(&Head::status(status)), Flow::Read);
    for piece in pieces {
        reader.piece(piece);
    }
    reader
}

#[test]
fn a_reader_joins_the_pieces_of_a_body() {
    let reader = read(
        &[br#"{"access_to"#, br#"ken":"A","refresh_token":"R"}"#],
        200,
    );
    assert_eq!(reader.answered().map(|h| h.status), Some(200));
    let granted = granted(reader.finish(Grant::Code));
    assert_eq!(granted.access.expose(), "A");
}

#[test]
fn a_reader_stops_a_body_over_its_bound() {
    let mut reader = TokenReader::new();
    reader.head(&Head::status(200));
    let piece = [b'x'; 2_048];
    let mut stopped = false;
    for _ in 0..13 {
        stopped |= reader.piece(&piece) == Flow::Stop;
    }
    assert!(stopped);
    assert_eq!(word(reader.finish(Grant::Code)), "too_large");
}

#[test]
fn a_reader_with_no_head_has_no_answer() {
    assert_eq!(word(TokenReader::new().finish(Grant::Code)), "no_answer");
    assert!(TokenReader::new().answered().is_none());
}

#[test]
fn a_reader_classifies_an_error_status() {
    let reader = read(&[br#"{"error":"invalid_grant"}"#], 400);
    assert!(matches!(
        reader.finish(Grant::Refresh),
        TokenAnswer::InvalidGrant
    ));
}

#[test]
fn no_token_is_printed() {
    let answer = parse(
        Grant::Code,
        200,
        r#"{"access_token":"AT-secret","refresh_token":"RT-secret"}"#,
    );
    let shown = format!("{answer:?}");
    assert!(!shown.contains("secret"), "{shown}");
}

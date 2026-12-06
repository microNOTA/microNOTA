// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The answer: one test per row of the answer table against the fixtures, and the JSON reader.

use proptest::prelude::*;

use crate::params::{K_TX_ANSWER_MAX, P_TX_RETRY_WAIT};
use crate::time::Millis;
use crate::transcribe::answer::{
    classify, classify_key, extract_json_number, extract_json_object, extract_json_string, Headers,
    KeyOutcome, NetKind, Outcome, Problem, Reach, Transient,
};
use crate::transcribe::state::Reason;

/// A fixture file: status line, headers, a blank line, the body (`fixtures/README.md`).
fn load(raw: &str) -> (u16, Headers, Vec<u8>) {
    let (head, body) = raw
        .split_once("\n\n")
        .expect("a blank line after the headers");
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|line| line.strip_prefix("HTTP/1.1 "))
        .and_then(|code| code.parse().ok())
        .expect("a status line");
    let mut headers = Headers::default();
    for line in lines {
        if let Some(value) = line.strip_prefix("Retry-After: ") {
            headers.retry_after = Some(value.parse().expect("seconds"));
        }
    }
    let body = body.strip_suffix('\n').unwrap_or(body);
    (status, headers, body.as_bytes().to_vec())
}

fn classify_fixture(raw: &str) -> Outcome {
    let (status, headers, body) = load(raw);
    classify(status, &headers, &body)
}

fn text(s: &str) -> Outcome {
    Outcome::Text(s.to_string())
}

fn transient(status: u16, retry_after_secs: Option<u64>) -> Outcome {
    Outcome::Transient(Transient::http(
        status,
        retry_after_secs.map(Millis::from_secs),
    ))
}

fn failed(reason: Reason) -> Outcome {
    Outcome::MemoPermanent(reason)
}

/// The `txprob` values: 0 none, 1 key rejected, 2 no credit.
#[test]
fn a_problem_has_the_stored_code_and_unknown_codes_read_as_none() {
    assert_eq!(Problem::KeyRejected.code(), 1);
    assert_eq!(Problem::NoCredit.code(), 2);
    for problem in [Problem::KeyRejected, Problem::NoCredit] {
        assert_eq!(Problem::from_code(problem.code()), Some(problem));
    }
    assert_eq!(Problem::from_code(0), None);
    for code in 3..=u8::MAX {
        assert_eq!(Problem::from_code(code), None, "{code}");
    }
}

macro_rules! row {
    ($name:ident, $file:literal, $want:expr) => {
        #[test]
        fn $name() {
            let raw = include_str!(concat!("fixtures/", $file, ".http"));
            assert_eq!(classify_fixture(raw), $want, $file);
        }
    };
}

// --- 2xx: done, no speech, bad answer ------------------------------------------------------

row!(
    ok_text_fr,
    "ok_text_fr",
    text("Bonjour, vous m'entendez bien ?")
);
row!(
    ok_usage_duration,
    "ok_usage_duration",
    text(
        "Reminder for Thursday, call the dentist before ten thirty and move the appointment to the \
         fourteenth of November. Then order two hundred and fifty grams of coffee, pick up the parcel \
         at the post office on Cedar Street, and send Lena the invoice for four hundred twelve euros."
    )
);
row!(
    ok_text_de_keeps_the_umlauts,
    "ok_text_de",
    text(
        "Erinnerung für Donnerstag, vor halb elf beim Zahnarzt anrufen und den Termin auf 14. \
         November verschieben. Danach 250 Gramm Kaffee bestellen, das Paket bei der Post in der \
         Gartenstraße abholen und Lena die Rechnung über 412 Euro schicken."
    )
);
row!(
    ok_usage_tokens_ignores_the_nested_text_tokens,
    "ok_usage_tokens",
    text("Remember to buy bread on the way home.")
);
row!(ok_languages_empty, "ok_languages_empty", text("Hmm."));
row!(
    ok_languages_two,
    "ok_languages_two",
    text("Das Meeting ist at three o'clock.")
);
row!(
    ok_escapes_decodes_the_pair_and_the_escapes,
    "ok_escapes",
    text("Line one.\nLine \"two\" with a tab\t, café, naïve, a smiley 😀 and a slash / and a backslash \\.")
);
row!(
    ok_text_key_later,
    "ok_text_key_later",
    text("The text key is not first.")
);
row!(
    ok_text_in_nested_takes_the_top_level_key,
    "ok_text_in_nested",
    text("Only the top-level key counts.")
);
row!(
    ok_empty_text_is_no_speech,
    "ok_empty_text",
    Outcome::NoSpeech
);
row!(
    ok_whitespace_text_is_no_speech,
    "ok_whitespace_text",
    Outcome::NoSpeech
);
row!(
    bad_answer_not_json,
    "bad_answer_not_json",
    failed(Reason::BadAnswer)
);
row!(
    bad_answer_no_text,
    "bad_answer_no_text",
    failed(Reason::BadAnswer)
);
row!(
    bad_answer_text_not_string,
    "bad_answer_text_not_string",
    failed(Reason::BadAnswer)
);

// --- 4xx: the service rejects this audio ---------------------------------------------------

row!(
    err_400_invalid_request,
    "err_400_invalid_request",
    failed(Reason::RejectedAudio)
);
row!(
    err_400_languages,
    "err_400_languages",
    failed(Reason::RejectedAudio)
);
row!(
    err_413_too_large,
    "err_413_too_large",
    failed(Reason::TooLarge)
);
row!(err_413_html, "err_413_html", failed(Reason::TooLarge));
row!(err_415, "err_415", failed(Reason::RejectedAudio));
row!(err_422, "err_422", failed(Reason::RejectedAudio));
row!(
    err_4xx_unknown,
    "err_4xx_unknown",
    failed(Reason::BadAnswer)
);

// --- 401, 403: the key ---------------------------------------------------------------------

const KEY_REJECTED: Outcome = Outcome::ServiceProblem(Problem::KeyRejected);
row!(err_401_incorrect_key, "err_401_incorrect_key", KEY_REJECTED);
row!(err_401_no_permission, "err_401_no_permission", KEY_REJECTED);
row!(err_401_no_org, "err_401_no_org", KEY_REJECTED);
row!(err_401_ip, "err_401_ip", KEY_REJECTED);
row!(err_403_region, "err_403_region", KEY_REJECTED);

// --- 429: credit, or a rate limit ----------------------------------------------------------

const NO_CREDIT: Outcome = Outcome::ServiceProblem(Problem::NoCredit);
row!(
    err_429_credit_balance_exhausted,
    "err_429_credit_balance_exhausted",
    NO_CREDIT
);
row!(
    err_429_org_spend_limit,
    "err_429_org_spend_limit",
    NO_CREDIT
);
row!(
    err_429_project_spend_limit,
    "err_429_project_spend_limit",
    NO_CREDIT
);
row!(
    err_429_org_usage_limit,
    "err_429_org_usage_limit",
    NO_CREDIT
);
row!(
    err_429_insufficient_quota,
    "err_429_insufficient_quota",
    NO_CREDIT
);
row!(err_429_type_only, "err_429_type_only", NO_CREDIT);
row!(
    err_429_rate_limit_honours_retry_after,
    "err_429_rate_limit",
    transient(429, Some(20))
);
row!(
    err_429_slow_down_honours_retry_after,
    "err_429_slow_down",
    transient(429, Some(5))
);
row!(
    err_429_rate_limit_no_header,
    "err_429_rate_limit_no_header",
    transient(429, None)
);
row!(
    err_429_retry_after_long_is_not_honoured,
    "err_429_retry_after_long",
    transient(429, None)
);
row!(
    err_429_unknown,
    "err_429_unknown",
    failed(Reason::BadAnswer)
);

// --- 408, 409, 425, 5xx: transient ---------------------------------------------------------

row!(err_408, "err_408", transient(408, None));
row!(err_409, "err_409", transient(409, None));
row!(err_425, "err_425", transient(425, None));
row!(err_500, "err_500", transient(500, None));
row!(err_502, "err_502", transient(502, None));
row!(
    err_503_overloaded_honours_retry_after,
    "err_503_overloaded",
    transient(503, Some(7))
);
row!(err_503_no_header, "err_503_no_header", transient(503, None));
row!(err_504, "err_504", transient(504, None));
row!(err_5xx_unknown, "err_5xx_unknown", transient(507, None));

// --- Around the rows -----------------------------------------------------------------------

fn answer(status: u16, body: &str) -> Outcome {
    classify(status, &Headers::default(), body.as_bytes())
}

#[test]
fn any_2xx_with_text_is_done_and_the_text_is_trimmed() {
    assert_eq!(answer(201, r#"{"text": "  Hello.\n"}"#), text("Hello."));
    assert_eq!(answer(200, "{\"text\": \"Hi\"}\n\n"), text("Hi"));
}

#[test]
fn an_answer_over_the_limit_or_cut_by_the_client_is_a_bad_answer() {
    let filler = "a".repeat(K_TX_ANSWER_MAX.get() as usize);
    let big = format!(r#"{{"text": "{filler}"}}"#);
    assert!(big.len() as u64 > K_TX_ANSWER_MAX.get());
    assert_eq!(answer(200, &big), failed(Reason::BadAnswer));
    let exact = format!(r#"{{"text": "{}"}}"#, &filler[..filler.len() - 12]);
    assert_eq!(exact.len() as u64, K_TX_ANSWER_MAX.get());
    assert!(matches!(answer(200, &exact), Outcome::Text(_)));
    let cut = Headers {
        truncated: true,
        ..Headers::default()
    };
    assert_eq!(
        classify(200, &cut, br#"{"text": "x"}"#),
        failed(Reason::BadAnswer)
    );
    assert_eq!(
        classify(429, &cut, br#"{"error": {"type": "rate_limit_error"}}"#),
        failed(Reason::BadAnswer)
    );
}

#[test]
fn an_answer_that_is_not_utf8_is_a_bad_answer() {
    let mut body = br#"{"text": "caf"#.to_vec();
    body.extend_from_slice(&[0xC3, 0x28]);
    body.extend_from_slice(br#""}"#);
    assert_eq!(
        classify(200, &Headers::default(), &body),
        failed(Reason::BadAnswer)
    );
    assert_eq!(
        classify(429, &Headers::default(), &body),
        failed(Reason::BadAnswer)
    );
}

#[test]
fn the_status_alone_decides_where_the_docs_name_no_body() {
    for (status, want) in [
        (401, KEY_REJECTED),
        (403, KEY_REJECTED),
        (400, failed(Reason::RejectedAudio)),
        (413, failed(Reason::TooLarge)),
        (500, transient(500, None)),
        (504, transient(504, None)),
    ] {
        for body in ["", "not json", "{", "\u{0}"] {
            assert_eq!(answer(status, body), want, "{status} {body:?}");
        }
    }
}

#[test]
fn a_rate_limit_without_a_readable_body_is_unknown() {
    assert_eq!(answer(429, ""), failed(Reason::BadAnswer));
    assert_eq!(answer(429, "{}"), failed(Reason::BadAnswer));
    assert_eq!(
        answer(429, r#"{"error": "slow"}"#),
        failed(Reason::BadAnswer)
    );
}

#[test]
fn credit_wins_over_a_rate_limit_word_in_the_same_error() {
    let body = r#"{"error": {"type": "rate_limit_error", "code": "credit_balance_exhausted"}}"#;
    assert_eq!(answer(429, body), NO_CREDIT);
    let body = r#"{"error": {"type": "insufficient_quota", "code": "rate_limit_exceeded"}}"#;
    assert_eq!(answer(429, body), NO_CREDIT);
}

#[test]
fn a_rate_limit_by_code_alone_is_transient() {
    for code in ["rate_limit_exceeded", "slow_down"] {
        let body = format!(r#"{{"error": {{"code": "{code}"}}}}"#);
        assert_eq!(answer(429, &body), transient(429, None), "{code}");
    }
}

#[test]
fn the_error_object_must_be_the_top_level_one() {
    let body = r#"{"detail": {"error": {"type": "insufficient_quota"}}}"#;
    assert_eq!(answer(429, body), failed(Reason::BadAnswer));
}

#[test]
fn retry_after_is_honoured_from_one_second_to_four_waits() {
    let limit = (P_TX_RETRY_WAIT.get() * 4 / 1000) as u32;
    for (secs, want) in [
        (0, None),
        (1, Some(1)),
        (limit, Some(u64::from(limit))),
        (limit + 1, None),
        (u32::MAX, None),
    ] {
        let headers = Headers {
            retry_after: Some(secs),
            ..Headers::default()
        };
        assert_eq!(
            classify(503, &headers, b""),
            transient(503, want),
            "{secs} s"
        );
    }
}

#[test]
fn redirects_and_informational_answers_are_the_network_not_the_memo() {
    for status in [100, 199, 300, 302, 399, 600, 999] {
        assert_eq!(answer(status, ""), transient(status, None), "{status}");
    }
}

proptest! {
    #[test]
    fn classify_never_panics(status in 0u16..1_000, body in proptest::collection::vec(any::<u8>(), 0..300)) {
        let _ = classify(status, &Headers::default(), &body);
    }

    #[test]
    fn every_status_has_a_class_and_only_a_success_has_text(status in 0u16..1_000) {
        let body = br#"{"text": "x", "error": {"type": "rate_limit_error"}}"#;
        let got = classify(status, &Headers::default(), body);
        prop_assert_eq!(matches!(got, Outcome::Text(_)), (200..300).contains(&status));
    }
}

// --- The JSON reader -----------------------------------------------------------------------

#[test]
fn only_top_level_keys_count() {
    assert_eq!(
        extract_json_string(r#"{"usage": {"text": "inner"}, "text": "outer"}"#, "text"),
        Some("outer".to_string())
    );
    assert_eq!(
        extract_json_string(r#"{"usage": {"text": "inner"}}"#, "text"),
        None
    );
    assert_eq!(
        extract_json_string(
            r#"{"a": [{"text": "x"}, "text", {"b": {"text": "y"}}]}"#,
            "text"
        ),
        None
    );
    assert_eq!(
        extract_json_string(r#"{"a": "{\"text\": \"in a string\"}"}"#, "text"),
        None
    );
}

#[test]
fn a_number_is_read_only_at_the_top_level_and_only_when_whole() {
    let json = r#"{"usage": {"n": 7}, "n": 12, "s": "5", "f": 1.5, "neg": -3}"#;
    assert_eq!(extract_json_number(json, "n"), Some(12));
    assert_eq!(extract_json_number(json, "s"), None);
    assert_eq!(extract_json_number(json, "f"), None);
    assert_eq!(extract_json_number(json, "neg"), None);
    assert_eq!(extract_json_number(json, "missing"), None);
    assert_eq!(extract_json_number(r#"{"usage": {"n": 7}}"#, "n"), None);
}

#[test]
fn values_of_every_kind_are_skipped() {
    let json = r#" { "n": -1.5e+3, "t": true, "f": false, "z": null, "a": [1, [2, {"x": "]"}], "}"],
        "o": {"k": {"k": {}}}, "s": "a\"b\\", "text" : "found" } "#;
    assert_eq!(extract_json_string(json, "text"), Some("found".to_string()));
}

#[test]
fn a_value_that_is_not_a_string_gives_none() {
    for json in [
        r#"{"text": 42}"#,
        r#"{"text": null}"#,
        r#"{"text": ["a"]}"#,
        r#"{"text": {"a": "b"}}"#,
        r#"{"text": true}"#,
    ] {
        assert_eq!(extract_json_string(json, "text"), None, "{json}");
    }
}

#[test]
fn the_first_of_two_equal_keys_wins() {
    assert_eq!(
        extract_json_string(r#"{"text": "one", "text": "two"}"#, "text"),
        Some("one".to_string())
    );
}

#[test]
fn a_key_may_be_written_with_escapes() {
    assert_eq!(
        extract_json_string(r#"{"te\u0078t": "x", "t\/": "y"}"#, "text"),
        Some("x".to_string())
    );
}

#[test]
fn what_is_not_an_object_or_is_cut_gives_none() {
    for json in [
        "",
        " ",
        "[]",
        r#""text""#,
        "42",
        "{",
        r#"{"text""#,
        r#"{"text":"#,
        r#"{"text": "open"#,
        r#"{"a": [1, 2"#,
        r#"{"a": {"b": 1}"#,
        r#"{"a": }"#,
        r#"{"a": , "text": "x"}"#,
        r#"{"a" "text": "x"}"#,
        r#"{a: 1, "text": "x"}"#,
        r#"{"text": "bad \x escape"}"#,
        r#"{"text": "bad \u12G4"}"#,
        r#"{"text": "short \u12"}"#,
        r#"{"a": 1 "text": "x"}"#,
    ] {
        assert_eq!(extract_json_string(json, "text"), None, "{json:?}");
    }
}

#[test]
fn the_first_value_is_enough_the_rest_is_not_checked() {
    assert_eq!(
        extract_json_string(r#"{"text": "x" garbage"#, "text"),
        Some("x".to_string())
    );
}

#[test]
fn escapes_decode() {
    let json = r#"{"text": "\" \\ \/ \b \f \n \r \t \u0041 \u00e9 \u20ac"}"#;
    assert_eq!(
        extract_json_string(json, "text"),
        Some("\" \\ / \u{8} \u{c} \n \r \t A é €".to_string())
    );
}

#[test]
fn surrogate_pairs_make_one_character_and_a_lone_surrogate_is_a_replacement() {
    let get = |s: &str| extract_json_string(&format!(r#"{{"text": "{s}"}}"#), "text");
    assert_eq!(get(r"\ud83d\ude00"), Some("😀".to_string()));
    assert_eq!(get(r"\uD83D\uDE00!"), Some("😀!".to_string()));
    assert_eq!(get(r"\ud83d"), Some("\u{fffd}".to_string()));
    assert_eq!(get(r"\ud83dx"), Some("\u{fffd}x".to_string()));
    assert_eq!(get(r"\ude00"), Some("\u{fffd}".to_string()));
    assert_eq!(get(r"\ud83d\u0041"), Some("\u{fffd}A".to_string()));
    assert_eq!(get(r"\ud83d\ud83d\ude00"), Some("\u{fffd}😀".to_string()));
    assert_eq!(get(r"\ude00\ud83d"), Some("\u{fffd}\u{fffd}".to_string()));
}

#[test]
fn raw_utf8_and_raw_controls_pass_through() {
    assert_eq!(
        extract_json_string("{\"text\": \"Grüße 日本 😀\ttab\"}", "text"),
        Some("Grüße 日本 😀\ttab".to_string())
    );
}

#[test]
fn an_object_is_found_by_its_key_with_its_braces() {
    let json = r#"{"a": 1, "error": {"type": "x", "n": {"type": "y"}}, "z": 2}"#;
    assert_eq!(
        extract_json_object(json, "error"),
        Some(r#"{"type": "x", "n": {"type": "y"}}"#)
    );
    assert_eq!(extract_json_object(json, "a"), None);
    assert_eq!(extract_json_object(json, "type"), None);
    assert_eq!(extract_json_object(r#"{"error": "x"}"#, "error"), None);
}

#[test]
fn very_deep_nesting_costs_no_stack() {
    let depth = 60_000;
    let json = format!(
        r#"{{"a": {}{}, "text": "after"}}"#,
        "[".repeat(depth),
        "]".repeat(depth)
    );
    assert_eq!(
        extract_json_string(&json, "text"),
        Some("after".to_string())
    );
    let open = format!(r#"{{"a": {}"#, "[".repeat(depth));
    assert_eq!(extract_json_string(&open, "text"), None);
}

/// The reference encoder of the property test: every character in one of three styles.
fn encode_json_string(text: &str, styles: &[u8]) -> String {
    let mut out = String::from("\"");
    for (i, c) in text.chars().enumerate() {
        let style = styles.get(i % styles.len().max(1)).copied().unwrap_or(0) % 3;
        let short = match c {
            '"' => Some("\\\""),
            '\\' => Some("\\\\"),
            '/' => Some("\\/"),
            '\u{8}' => Some("\\b"),
            '\u{c}' => Some("\\f"),
            '\n' => Some("\\n"),
            '\r' => Some("\\r"),
            '\t' => Some("\\t"),
            _ => None,
        };
        let must_escape = c < ' ' || c == '"' || c == '\\';
        match (style, short) {
            (2, Some(short)) => out.push_str(short),
            (0, _) if !must_escape => out.push(c),
            _ => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
    out
}

fn any_text() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        prop_oneof![
            any::<char>(),
            Just('"'),
            Just('\\'),
            Just('/'),
            Just('{'),
            Just('}'),
            Just('\n'),
            Just('\u{1}'),
            Just('é'),
            Just('😀'),
            Just('\u{ffff}'),
            Just(' '),
        ],
        0..60,
    )
    .prop_map(|chars| chars.into_iter().collect())
}

proptest! {
    /// The reader returns what the reference encoder encoded, whatever stands around it.
    #[test]
    fn a_string_survives_the_reference_encoder_between_decoys(
        wanted in any_text(),
        decoy in any_text(),
        styles in proptest::collection::vec(any::<u8>(), 1..6),
        decoy_styles in proptest::collection::vec(any::<u8>(), 1..6),
    ) {
        let d = encode_json_string(&decoy, &decoy_styles);
        let w = encode_json_string(&wanted, &styles);
        let json = format!(
            r#"{{"a": {{"text": {d}}}, "b": [{{"text": {d}}}, {d}, 1.5e3, true, null], "c": {d}, "text": {w}, "d": {{"text": {d}}}}}"#
        );
        prop_assert_eq!(extract_json_string(&json, "text"), Some(wanted));
        let without = format!(r#"{{"a": {{"text": {d}}}, "b": [{d}, {{"text": {d}}}], "c": {d}}}"#);
        prop_assert_eq!(extract_json_string(&without, "text"), None);
    }

    #[test]
    fn the_reader_never_panics_on_any_text(json in ".{0,200}") {
        let _ = extract_json_string(&json, "text");
        let _ = extract_json_object(&json, "error");
    }
}

// --- The key check -------------------------------------------------------------------------

#[test]
fn the_key_check_reads_the_status_only() {
    let status = |raw: &str| load(raw).0;
    assert_eq!(
        classify_key(status(include_str!("fixtures/models_200.http"))),
        KeyOutcome::Accepted
    );
    for raw in [
        include_str!("fixtures/models_401.http"),
        include_str!("fixtures/models_403_region.http"),
    ] {
        assert_eq!(classify_key(status(raw)), KeyOutcome::Rejected);
    }
    assert_eq!(
        classify_key(status(include_str!("fixtures/models_429_credit.http"))),
        KeyOutcome::Unavailable { status: 429 }
    );
    assert_eq!(classify_key(503), KeyOutcome::Unavailable { status: 503 });
    assert_eq!(classify_key(302), KeyOutcome::Unavailable { status: 302 });
}

#[test]
fn every_class_has_a_fixed_word_without_the_text() {
    let words = [
        (text("secret words"), "text"),
        (Outcome::NoSpeech, "no-speech"),
        (transient(503, None), "transient"),
        (failed(Reason::TooLarge), "memo"),
        (Outcome::ServiceProblem(Problem::NoCredit), "service"),
    ];
    for (outcome, word) in words {
        assert_eq!(outcome.class(), word);
    }
}

// --- What a request cost -------------------------

use crate::transcribe::answer::{reported_seconds, request_usage, unanswered_usage};
use crate::usage::Usage;

fn body(usage: &str) -> Vec<u8> {
    format!(r#"{{"text":"hello","usage":{usage}}}"#).into_bytes()
}

#[test]
fn the_seconds_of_a_duration_usage_are_read() {
    let none = Headers::default();
    for (usage, seconds) in [
        (r#"{"type":"duration","seconds":12}"#, Some(12)),
        (r#"{"seconds":12,"type":"duration"}"#, Some(12)),
        // fractions round up: the service bills what it heard
        (r#"{"type":"duration","seconds":11.2}"#, Some(12)),
        (r#"{"type":"duration","seconds":3.0}"#, Some(3)),
        (r#"{"type":"duration","seconds":0}"#, Some(0)),
        // tokens, or no type, or a bad number, are not a duration
        (
            r#"{"type":"tokens","input_tokens":40,"output_tokens":9,"seconds":12}"#,
            None,
        ),
        (r#"{"seconds":12}"#, None),
        (r#"{"type":"duration"}"#, None),
        (r#"{"type":"duration","seconds":-4}"#, None),
        (r#"{"type":"duration","seconds":"12"}"#, None),
        (r#"{"type":"duration","seconds":null}"#, None),
    ] {
        assert_eq!(
            reported_seconds(&none, &body(usage)),
            seconds,
            "usage {usage}"
        );
    }
}

#[test]
fn only_the_top_level_usage_counts_and_a_text_cannot_fake_it() {
    let none = Headers::default();
    let nested = br#"{"text":"x","extra":{"usage":{"type":"duration","seconds":9}}}"#;
    assert_eq!(reported_seconds(&none, nested), None);
    let said = br#"{"text":"\"usage\": {\"type\":\"duration\",\"seconds\":9}"}"#;
    assert_eq!(reported_seconds(&none, said), None);
    assert_eq!(reported_seconds(&none, b"{\"text\":\"x\"}"), None);
    assert_eq!(reported_seconds(&none, b"not json"), None);
    let cut = Headers {
        retry_after: None,
        truncated: true,
    };
    assert_eq!(
        reported_seconds(&cut, &body(r#"{"type":"duration","seconds":12}"#)),
        None
    );
}

#[test]
fn a_served_request_costs_what_it_reports_else_the_length_of_the_part() {
    let none = Headers::default();
    let reported = body(r#"{"type":"duration","seconds":12}"#);
    assert_eq!(
        request_usage(200, &none, &reported, 30),
        Usage::transcribed(12)
    );
    // no usage block, or one in tokens: the part's length, apart from the reported seconds
    assert_eq!(
        request_usage(200, &none, b"{\"text\":\"hi\"}", 30),
        Usage::transcribed_est(30)
    );
    let tokens = body(r#"{"type":"tokens","input_tokens":3,"output_tokens":4}"#);
    assert_eq!(
        request_usage(200, &none, &tokens, 30),
        Usage::transcribed_est(30)
    );
    // a silent memo is served too
    assert_eq!(
        request_usage(200, &none, b"{\"text\":\"\"}", 7),
        Usage::transcribed_est(7)
    );
}

#[test]
fn a_request_the_service_did_not_serve_costs_nothing() {
    let none = Headers::default();
    let reported = body(r#"{"type":"duration","seconds":12}"#);
    for status in [100, 301, 400, 401, 413, 429, 500, 503] {
        assert_eq!(request_usage(status, &none, &reported, 30), Usage::ZERO);
    }
}

#[test]
fn a_request_that_timed_out_after_sending_is_estimated_and_before_that_is_not() {
    assert_eq!(unanswered_usage(45, true), Usage::transcribed_est(45));
    assert_eq!(unanswered_usage(45, false), Usage::ZERO);
}

// --- A failure's reach ------------------------------------------

fn reach_of(outcome: Outcome) -> Reach {
    match outcome {
        Outcome::Transient(t) => t.reach,
        other => panic!("not a transient failure: {other:?}"),
    }
}

#[test]
fn the_kinds_that_never_reached_the_service_are_unreached() {
    for (kind, name) in [
        (NetKind::Dns, "dns"),
        (NetKind::Connect, "connect"),
        (NetKind::Tls, "tls"),
        (NetKind::CertTime, "cert-time"),
        (NetKind::CertVerify, "cert-verify"),
        (NetKind::NoMemory, "no-memory"),
    ] {
        let t = Transient::net(kind);
        assert_eq!(
            (t.reach, t.net, t.status),
            (Reach::Unreached, Some(kind), 0),
            "{name}"
        );
        assert_eq!(kind.name(), name);
    }
}

#[test]
fn a_timeout_is_timed_out() {
    let t = Transient::net(NetKind::Timeout);
    assert_eq!(
        (t.reach, t.net, t.status),
        (Reach::TimedOut, Some(NetKind::Timeout), 0)
    );
    assert_eq!(NetKind::Timeout.name(), "timeout");
}

#[test]
fn a_lost_connection_and_a_failed_body_are_answered() {
    for (kind, name) in [(NetKind::Lost, "lost"), (NetKind::Source, "source")] {
        let t = Transient::net(kind);
        assert_eq!((t.reach, t.net), (Reach::Answered, Some(kind)), "{name}");
        assert_eq!(kind.name(), name);
    }
}

#[test]
fn the_http_failures_that_are_retried_are_answered_with_no_net_kind() {
    for fixture in [
        include_str!("fixtures/err_408.http"),
        include_str!("fixtures/err_409.http"),
        include_str!("fixtures/err_425.http"),
        include_str!("fixtures/err_500.http"),
        include_str!("fixtures/err_502.http"),
        include_str!("fixtures/err_503_no_header.http"),
        include_str!("fixtures/err_504.http"),
        include_str!("fixtures/err_5xx_unknown.http"),
        include_str!("fixtures/err_429_rate_limit.http"),
        include_str!("fixtures/err_429_slow_down.http"),
    ] {
        let Outcome::Transient(t) = classify_fixture(fixture) else {
            panic!("a transient failure: {fixture}");
        };
        assert_eq!((t.reach, t.net), (Reach::Answered, None), "{}", t.status);
    }
}

#[test]
fn a_credit_429_is_a_service_problem_and_has_no_reach() {
    let outcome = classify_fixture(include_str!("fixtures/err_429_insufficient_quota.http"));
    assert_eq!(outcome, Outcome::ServiceProblem(Problem::NoCredit));
}

#[test]
fn an_answer_the_network_around_the_device_made_is_unreached() {
    assert_eq!(reach_of(answer(302, "")), Reach::Unreached);
    assert_eq!(reach_of(answer(100, "")), Reach::Unreached);
}

#[test]
fn the_reach_has_fixed_words() {
    assert_eq!(Reach::Unreached.name(), "unreached");
    assert_eq!(Reach::TimedOut.name(), "timed-out");
    assert_eq!(Reach::Answered.name(), "answered");
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One test per row of the answer table against hand-written fixtures of the Responses API
//! (`crates/core/tests/fixtures/org/`): the envelope, the failure classes, and that no
//! answer text reaches a `Debug` print.

use std::collections::BTreeSet;
use std::fs;

use crate::organise::answer::{classify, usage, OrgOutcome, OrgReason, Usage};
use crate::organise::schema::{AnswerRound, FollowUp, Resolution, Round1};
use crate::params::{K_ORG_ANSWER_MAX, K_ORG_REASON_MAX};
use crate::time::Millis;
use crate::transcribe::answer::{Headers, Problem, Transient};

fn dir() -> String {
    format!("{}/tests/fixtures/org", env!("CARGO_MANIFEST_DIR"))
}

/// A fixture file: status line, headers, a blank line, the body.
fn load(name: &str) -> (u16, Headers, Vec<u8>) {
    let raw = fs::read_to_string(format!("{}/{name}", dir())).expect("a fixture");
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

fn round1(name: &str) -> OrgOutcome<Round1> {
    let (status, headers, body) = load(name);
    classify(status, &headers, &body)
}

fn transient(status: u16, retry_after_secs: Option<u64>) -> OrgOutcome<Round1> {
    OrgOutcome::Transient(Transient::http(
        status,
        retry_after_secs.map(Millis::from_secs),
    ))
}

fn failed(reason: OrgReason) -> OrgOutcome<Round1> {
    OrgOutcome::MemoPermanent(reason)
}

// --- A whole answer --------------------------------------------------------------------------

#[test]
fn a_completed_envelope_gives_the_rounds_type() {
    let OrgOutcome::Answer(answer) = round1("ok_round1.http") else {
        panic!("not an answer");
    };
    assert_eq!(answer.language, "en");
    assert_eq!(answer.title, "Send the invoice");
    assert_eq!(answer.tasks[0].due_date.as_deref(), Some("2026-10-23"));
    assert_eq!(answer.tasks[0].due_time.as_deref(), Some("15:00"));

    let (status, headers, body) = load("ok_follow_up.http");
    let OrgOutcome::Answer(follow_up) = classify::<FollowUp>(status, &headers, &body) else {
        panic!("not an answer");
    };
    assert_eq!(follow_up.changes[0].matches, [1]);

    let (status, headers, body) = load("ok_answer_round.http");
    let OrgOutcome::Answer(answer) = classify::<AnswerRound>(status, &headers, &body) else {
        panic!("not an answer");
    };
    assert_eq!(answer.resolution, Resolution::Resolve);
    assert_eq!(answer.matches, [2]);
}

#[test]
fn a_reasoning_item_before_the_message_is_skipped_and_its_absence_is_fine() {
    assert!(matches!(
        round1("ok_reasoning_item_round1.http"),
        OrgOutcome::Answer(_)
    ));
    let (status, headers, body) = load("ok_no_reasoning_item.http");
    assert!(matches!(
        classify::<FollowUp>(status, &headers, &body),
        OrgOutcome::Answer(_)
    ));
}

#[test]
fn the_text_is_read_whole_across_output_text_parts() {
    let body = r#"{"status":"completed","output":[{"type":"message","content":[
        {"type":"output_text","text":"{\"changes\":"},{"type":"output_text","text":"[]}"}]}]}"#;
    let outcome = classify::<FollowUp>(200, &Headers::default(), body.as_bytes());
    assert!(matches!(outcome, OrgOutcome::Answer(f) if f.changes.is_empty()));
}

// --- The usage of the log line ---------------------------------------------------------------

#[test]
fn the_usage_is_the_top_level_object_not_the_tool_usage() {
    let (status, headers, body) = load("ok_round1.http");
    assert_eq!(status, 200);
    assert_eq!(
        usage(&headers, &body),
        Usage {
            input: 2706,
            output: 114
        }
    );
    let (_, headers, body) = load("ok_follow_up.http");
    let counted = usage(&headers, &body);
    assert!(counted.input > 0 && counted.output > 0, "{counted:?}");
}

#[test]
fn an_answer_without_usage_or_not_whole_counts_nothing() {
    for name in ["not_envelope.http", "err_500.http", "broken_json.http"] {
        let (_, headers, body) = load(name);
        assert_eq!(usage(&headers, &body), Usage::default(), "{name}");
    }
    let (_, mut headers, body) = load("ok_round1.http");
    headers.truncated = true;
    assert_eq!(usage(&headers, &body), Usage::default());
    let huge = br#"{"usage":{"input_tokens":99999999999,"output_tokens":-1}}"#;
    assert_eq!(
        usage(&Headers::default(), huge),
        Usage {
            input: u32::MAX,
            output: 0
        }
    );
}

// --- The rows of the answer table -------------------------------------------------------------------

#[test]
fn an_answer_cut_at_the_output_limit_is_its_own_outcome_even_when_the_text_so_far_is_valid() {
    let outcome = round1("incomplete_max_tokens.http");
    assert_eq!(outcome, OrgOutcome::Incomplete);
    assert_eq!(outcome.class(), "incomplete");
    assert_eq!(
        outcome.reason(),
        None,
        "a counted failure, not a failed memo"
    );
    let body = r#"{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},
        "output":[{"type":"message","content":[{"type":"output_text","text":"{\"changes\":[]}"}]}]}"#;
    let outcome = classify::<FollowUp>(200, &Headers::default(), body.as_bytes());
    assert_eq!(outcome, OrgOutcome::Incomplete);
}

#[test]
fn an_incomplete_answer_for_any_other_reason_is_still_a_transient_bad_answer() {
    let body = r#"{"status":"incomplete","incomplete_details":{"reason":"content_filter"},
        "output":[{"type":"message","content":[{"type":"output_text","text":"{\"changes\":[]}"}]}]}"#;
    let outcome = classify::<FollowUp>(200, &Headers::default(), body.as_bytes());
    assert_eq!(outcome, OrgOutcome::Transient(Transient::http(200, None)));
    let body = r#"{"status":"incomplete","output":[{"type":"message","content":
        [{"type":"output_text","text":"{\"changes\":[]}"}]}]}"#;
    let outcome = classify::<FollowUp>(200, &Headers::default(), body.as_bytes());
    assert_eq!(outcome, OrgOutcome::Transient(Transient::http(200, None)));
}

#[test]
fn a_status_that_is_not_completed_is_transient() {
    assert_eq!(round1("failed_status.http"), transient(200, None));
    for status in ["queued", "in_progress", "cancelled", "", "COMPLETED"] {
        let body = format!(
            r#"{{"status":"{status}","output":[{{"content":[{{"type":"output_text","text":"{{\"changes\":[]}}"}}]}}]}}"#
        );
        let outcome = classify::<FollowUp>(200, &Headers::default(), body.as_bytes());
        assert!(matches!(outcome, OrgOutcome::Transient(_)), "{status}");
    }
    let no_status =
        r#"{"output":[{"content":[{"type":"output_text","text":"{\"changes\":[]}"}]}]}"#;
    let outcome = classify::<FollowUp>(200, &Headers::default(), no_status.as_bytes());
    assert!(matches!(outcome, OrgOutcome::Transient(_)));
}

#[test]
fn a_body_that_is_not_the_envelope_or_not_json_is_transient() {
    for name in [
        "not_envelope.http",
        "broken_json.http",
        "no_output_text.http",
        "empty_output_text.http",
    ] {
        assert_eq!(round1(name), transient(200, None), "{name}");
    }
    for body in ["", "[]", "null", "\"completed\"", "{", "\u{0}"] {
        let outcome = classify::<Round1>(200, &Headers::default(), body.as_bytes());
        assert!(matches!(outcome, OrgOutcome::Transient(_)), "{body:?}");
    }
    let outcome = classify::<Round1>(200, &Headers::default(), &[0xff, 0xfe, b'{']);
    assert!(matches!(outcome, OrgOutcome::Transient(_)), "not UTF-8");
}

#[test]
fn an_output_text_that_fails_the_schemas_type_is_transient() {
    for name in [
        "output_text_not_json.http",
        "output_text_wrong_shape.http",
        "ok_follow_up.http",
    ] {
        assert_eq!(round1(name), transient(200, None), "{name}");
    }
    let (status, headers, body) = load("output_text_unknown_enum.http");
    let outcome = classify::<AnswerRound>(status, &headers, &body);
    assert!(matches!(outcome, OrgOutcome::Transient(_)));
}

#[test]
fn a_body_over_the_answer_limit_or_cut_by_the_client_is_transient() {
    let (status, _, body) = load("ok_round1.http");
    let mut padded = body.clone();
    let spaces = K_ORG_ANSWER_MAX.get() as usize - padded.len();
    padded.extend(std::iter::repeat_n(b' ', spaces));
    assert_eq!(padded.len() as u64, K_ORG_ANSWER_MAX.get());
    let at_limit = classify::<Round1>(status, &Headers::default(), &padded);
    assert!(
        matches!(at_limit, OrgOutcome::Answer(_)),
        "the limit itself is allowed"
    );
    padded.push(b' ');
    let over = classify::<Round1>(status, &Headers::default(), &padded);
    assert_eq!(over, transient(200, None));
    let cut = Headers {
        truncated: true,
        ..Headers::default()
    };
    assert_eq!(
        classify::<Round1>(status, &cut, &body),
        transient(200, None)
    );
}

#[test]
fn a_refusal_is_memo_permanent_refused() {
    assert_eq!(round1("refusal.http"), failed(OrgReason::Refused));
    let both = r#"{"status":"completed","output":[{"content":[
        {"type":"output_text","text":"{\"changes\":[]}"},{"type":"refusal","refusal":"no"}]}]}"#;
    let outcome = classify::<FollowUp>(200, &Headers::default(), both.as_bytes());
    assert_eq!(outcome.reason(), Some(OrgReason::Refused));
}

#[test]
fn a_400_that_names_the_schema_is_a_schema_fault_with_the_reason_bad_answer() {
    let outcome = round1("err_400_invalid_json_schema.http");
    assert_eq!(outcome, OrgOutcome::SchemaRejected);
    assert_eq!(outcome.reason(), Some(OrgReason::BadAnswer));
    assert_eq!(outcome.class(), "schema");
}

#[test]
fn any_other_400_is_memo_permanent_bad_answer_and_a_413_is_too_long() {
    assert_eq!(
        round1("err_400_context_length.http"),
        failed(OrgReason::BadAnswer)
    );
    assert_eq!(round1("err_413.http"), failed(OrgReason::TooLong));
    let cut = Headers {
        truncated: true,
        ..Headers::default()
    };
    let (status, _, body) = load("err_400_invalid_json_schema.http");
    let outcome = classify::<Round1>(status, &cut, &body);
    assert_eq!(
        outcome,
        failed(OrgReason::BadAnswer),
        "a cut body proves nothing"
    );
}

#[test]
fn the_http_rows_of_the_transcription_table_apply_unchanged() {
    assert_eq!(
        round1("err_401_incorrect_key.http"),
        OrgOutcome::ServiceProblem(Problem::KeyRejected)
    );
    assert_eq!(
        round1("err_429_insufficient_quota.http"),
        OrgOutcome::ServiceProblem(Problem::NoCredit)
    );
    assert_eq!(round1("err_429_rate_limit.http"), transient(429, Some(7)));
    assert_eq!(round1("err_503_overloaded.http"), transient(503, None));
    assert_eq!(round1("err_500.http"), transient(500, None));
    for status in [408, 409, 425, 502, 504, 100, 302] {
        let outcome = classify::<Round1>(status, &Headers::default(), b"");
        assert_eq!(outcome, transient(status, None), "{status}");
    }
    let outcome = classify::<Round1>(404, &Headers::default(), b"");
    assert_eq!(outcome, failed(OrgReason::BadAnswer));
}

// --- Reasons and logs ------------------------------------------------------------------------

#[test]
fn the_reasons_are_the_words_of_the_plan_and_fit_the_reason_limit() {
    let all = OrgReason::ALL.map(OrgReason::as_str);
    let words: Vec<&str> = all.iter().map(|w| &**w).collect();
    assert_eq!(
        words,
        [
            "Refused",
            "Too long",
            "No transcript",
            "Bad answer",
            "Agenda full"
        ]
    );
    assert!(words
        .iter()
        .all(|w| w.len() <= K_ORG_REASON_MAX && w.is_ascii()));
    assert_eq!(OrgReason::NoTranscript.to_string(), "No transcript");
}

#[test]
fn nothing_the_model_wrote_reaches_a_debug_print() {
    let outcome = round1("ok_round1.http");
    let shown = format!("{outcome:?}");
    assert_eq!(shown, "Answer(<answer>)");
    assert!(!shown.contains("Zahnarzt"));
    assert_eq!(outcome.class(), "answer");
    for name in [
        "refusal.http",
        "output_text_not_json.http",
        "err_400_invalid_json_schema.http",
        "incomplete_max_tokens.http",
    ] {
        let shown = format!("{:?}", round1(name));
        for secret in [
            "Zahnarzt",
            "can't help",
            "Sure!",
            "memo_round1",
            "Invalid schema",
        ] {
            assert!(!shown.contains(secret), "{name}: {shown}");
        }
    }
}

// --- Every fixture has a row -----------------------------------------------------------------

#[test]
fn every_fixture_is_classified_by_a_test_here() {
    let used: BTreeSet<&str> = [
        "ok_round1.http",
        "ok_reasoning_item_round1.http",
        "ok_follow_up.http",
        "ok_answer_round.http",
        "ok_no_reasoning_item.http",
        "incomplete_max_tokens.http",
        "refusal.http",
        "failed_status.http",
        "not_envelope.http",
        "broken_json.http",
        "output_text_not_json.http",
        "output_text_wrong_shape.http",
        "output_text_unknown_enum.http",
        "no_output_text.http",
        "empty_output_text.http",
        "err_400_invalid_json_schema.http",
        "err_400_context_length.http",
        "err_413.http",
        "err_401_incorrect_key.http",
        "err_429_insufficient_quota.http",
        "err_429_rate_limit.http",
        "err_503_overloaded.http",
        "err_500.http",
    ]
    .into_iter()
    .collect();
    let on_disk: BTreeSet<String> = fs::read_dir(dir())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".http"))
        .collect();
    let on_disk: BTreeSet<&str> = on_disk.iter().map(String::as_str).collect();
    assert_eq!(on_disk, used);
}

// --- What a request cost -------------------------

use crate::organise::answer::{request_usage, unanswered_usage};
use crate::usage::{estimate_tokens, Usage as Cost};

#[test]
fn a_served_answer_costs_the_tokens_it_reports() {
    let (status, headers, body) = load("ok_round1.http");
    assert_eq!(
        request_usage(status, &headers, b"{\"input\":[]}", &body),
        Cost::tokens(2706, 114)
    );
}

#[test]
fn a_served_answer_without_a_usage_block_costs_the_estimate_of_both_texts() {
    let sent = "x".repeat(401);
    let received = br#"{"status":"completed","output":[]}"#;
    let cost = request_usage(200, &Headers::default(), sent.as_bytes(), received);
    assert_eq!(
        cost,
        Cost::tokens_est(estimate_tokens(401), estimate_tokens(33))
    );
    // rounded up: 401 characters at four per token is 101 tokens, 33 is 9
    assert_eq!(
        (cost.tok_in_est, cost.tok_out_est, cost.tok_in, cost.tok_out),
        (101, 9, 0, 0)
    );
    assert!(cost.org_estimated());
    // a cut answer reports nothing either, even with a block in what was kept
    let (_, mut headers, body) = load("ok_round1.http");
    headers.truncated = true;
    assert!(request_usage(200, &headers, b"abcd", &body).org_estimated());
}

#[test]
fn a_failed_request_costs_nothing_unless_it_was_served() {
    let (_, headers, body) = load("err_500.http");
    for status in [400, 401, 413, 429, 500, 503] {
        assert_eq!(request_usage(status, &headers, b"abcd", &body), Cost::ZERO);
    }
    // a 2xx the check will refuse (a refusal, an incomplete answer) was billed all the same
    let (status, headers, body) = load("incomplete_max_tokens.http");
    assert_eq!(status, 200);
    assert_ne!(request_usage(status, &headers, b"abcd", &body), Cost::ZERO);
}

#[test]
fn a_request_that_timed_out_after_sending_costs_the_estimate_of_what_it_sent() {
    let sent = "y".repeat(80);
    assert_eq!(
        unanswered_usage(sent.as_bytes(), true),
        Cost::tokens_est(20, 0)
    );
    assert_eq!(unanswered_usage(sent.as_bytes(), false), Cost::ZERO);
}

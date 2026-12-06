// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The classes of an answer, the commands only of a success, and the log line.

use super::*;

const NONE: Headers = Headers {
    retry_after: None,
    truncated: false,
};

const ACK: &[u8] = br#"{"ok":true}"#;

const BATCH: &[u8] = br#"{"format":1,"commands":{"batch":"b-19","items":[]}}"#;

fn delivered() -> Class {
    Class::Delivered
}

fn problem(p: Problem) -> Class {
    Class::Problem(p)
}

fn again(status: u16, retry: Option<u64>) -> Answer {
    Answer::TryAgain(TryAgain {
        why: Why::Status(status),
        retry_after: retry.map(Millis::from_secs),
    })
}

#[test]
fn every_status_has_its_class() {
    use Problem::*;
    let table: [(u16, Class); 31] = [
        (200, delivered()),
        (201, delivered()),
        (202, delivered()),
        (204, delivered()),
        (299, delivered()),
        (401, problem(Token)),
        (403, problem(Token)),
        (404, problem(NotFound)),
        (410, problem(NotFound)),
        (405, problem(NotFound)),
        (301, problem(NotFound)),
        (302, problem(NotFound)),
        (307, problem(NotFound)),
        (308, problem(NotFound)),
        (413, problem(TooLarge)),
        (400, problem(Unreadable)),
        (415, problem(Unreadable)),
        (422, problem(Unreadable)),
        (451, problem(Unreadable)),
        (408, Class::TryAgain),
        (409, Class::TryAgain),
        (425, Class::TryAgain),
        (429, Class::TryAgain),
        (500, Class::TryAgain),
        (502, Class::TryAgain),
        (503, Class::TryAgain),
        (504, Class::TryAgain),
        (599, Class::TryAgain),
        (100, Class::TryAgain),
        (0, Class::TryAgain),
        (600, Class::TryAgain),
    ];
    for (status, class) in table {
        assert_eq!(
            classify(status, &NONE, ACK).class(),
            class,
            "status {status}"
        );
        let audio = classify_audio(status, &NONE).class();
        assert_eq!(audio, class, "audio, status {status}");
    }
}

#[test]
fn a_try_again_names_its_status_and_the_wait_asked_for() {
    let headers = |secs| Headers {
        retry_after: Some(secs),
        truncated: false,
    };
    assert_eq!(classify(503, &NONE, b""), again(503, None));
    assert_eq!(classify(429, &headers(90), b""), again(429, Some(90)));
    assert_eq!(classify(503, &headers(0), b""), again(503, None));
    // a wait larger than any session is still reported: the session decides
    assert_eq!(
        classify(429, &headers(86_400), b""),
        again(429, Some(86_400))
    );
    // a Retry-After on a problem is no wait
    assert_eq!(
        classify(401, &headers(30), b""),
        Answer::Problem(Problem::Token)
    );
}

#[test]
fn a_failure_without_an_answer_is_sorted_like_the_status() {
    use Transport::*;
    let class = |t| classify_failure(t).class();
    for retry in [Dns, Connect, CertTime, Timeout, Lost, NoMemory] {
        assert_eq!(class(retry), Class::TryAgain, "{retry:?}");
    }
    assert_eq!(
        class(Tls {
            verify_failed: false
        }),
        Class::TryAgain
    );
    assert_eq!(
        class(Tls {
            verify_failed: true
        }),
        problem(Problem::Certificate)
    );
    assert_eq!(
        classify_failure(Timeout),
        Answer::TryAgain(TryAgain {
            why: Why::Timeout,
            retry_after: None
        })
    );
}

#[test]
fn a_plain_acknowledgement_delivers_no_commands() {
    for body in [
        &b""[..],
        b"Accepted",
        ACK,
        b"[1,2]",
        br#"{"format":1}"#,
        b"\xff\xfe",
        br#"{"commandz":{}}"#,
    ] {
        assert_eq!(
            classify(200, &NONE, body),
            Answer::Delivered(None),
            "{body:?}"
        );
    }
}

#[test]
fn a_batch_comes_only_from_a_success() {
    let answer = classify(200, &NONE, BATCH);
    let batch = answer.commands().expect("a batch");
    assert_eq!((batch.batch.as_str(), batch.items.len()), ("b-19", 0));
    // the same body in any other class never reaches a command
    for status in [401, 404, 413, 429, 500, 302, 400] {
        let answer = classify(status, &NONE, BATCH);
        assert!(answer.commands().is_none(), "status {status}");
        assert!(!matches!(answer, Answer::Delivered(_)), "status {status}");
    }
    // an audio request's body is not read
    assert_eq!(classify_audio(200, &NONE), Answer::Delivered(None));
}

#[test]
fn a_missing_format_reads_as_ours_and_a_newer_one_is_a_problem() {
    let no_format = br#"{"commands":{"batch":"b-1","items":[]}}"#;
    assert!(classify(200, &NONE, no_format).commands().is_some());
    let newer = format!(
        r#"{{"format":{},"commands":{{"batch":"b-1","items":[]}}}}"#,
        K_OUT_FORMAT + 1
    );
    assert_eq!(
        classify(200, &NONE, newer.as_bytes()),
        Answer::Problem(Problem::Unreadable)
    );
}

#[test]
fn commands_that_are_no_batch_are_a_problem_and_never_applied() {
    for body in [
        &br#"{"format":1,"commands":"not a batch"}"#[..],
        br#"{"format":1,"commands":[]}"#,
        br#"{"format":1,"commands":{"batch":7,"items":[]}}"#,
        br#"{"format":1,"commands":{"batch":"b","items":{}}}"#,
        br#"{"format":1,"commands":null}"#,
    ] {
        let answer = classify(200, &NONE, body);
        assert_eq!(answer, Answer::Problem(Problem::Unreadable), "{body:?}");
        assert!(answer.commands().is_none());
    }
}

#[test]
fn an_answer_over_the_limit_or_cut_is_a_problem_even_when_it_would_read() {
    let cap = usize::try_from(K_OUT_ANSWER_MAX.get()).unwrap();
    let pad = |len: usize| {
        let mut body = BATCH.to_vec();
        body.resize(len, b' ');
        body
    };
    // at the limit it reads, one byte over it does not
    assert!(classify(200, &NONE, &pad(cap)).commands().is_some());
    assert_eq!(
        classify(200, &NONE, &pad(cap + 1)),
        Answer::Problem(Problem::Unreadable)
    );
    let cut = Headers {
        truncated: true,
        ..NONE
    };
    assert_eq!(
        classify(200, &cut, BATCH),
        Answer::Problem(Problem::Unreadable)
    );
    // a plain acknowledgement that is cut is also unreadable: the size is the rule
    assert_eq!(
        classify(200, &cut, ACK),
        Answer::Problem(Problem::Unreadable)
    );
    // the audio request's body is never read, so its size does not matter
    assert_eq!(classify_audio(200, &cut), Answer::Delivered(None));
    // an error status does not read the body either
    assert_eq!(classify(503, &cut, BATCH).class(), Class::TryAgain);
}

#[test]
fn class_words_round_trip_and_are_distinct() {
    let classes: Vec<Class> = [Class::Delivered, Class::TryAgain]
        .into_iter()
        .chain(Problem::ALL.map(Class::Problem))
        .collect();
    let mut words: Vec<&str> = classes.iter().map(|c| c.name()).collect();
    for class in &classes {
        assert_eq!(Class::from_name(class.name()), Some(*class));
    }
    words.sort_unstable();
    words.dedup();
    assert_eq!(words.len(), classes.len());
    assert_eq!(Class::from_name("ok"), None);
    assert_eq!(Class::from_name(""), None);
}

#[test]
fn debug_never_shows_a_command() {
    let answer = classify(
        200,
        &NONE,
        br#"{"commands":{"batch":"b","items":[{"id":"x","op":"create","item":"task","fields":{"title":"SECRET"}}]}}"#,
    );
    assert!(answer.commands().is_some());
    assert!(!format!("{answer:?}").contains("SECRET"));
}

fn memo(n: u32) -> RecordingId {
    RecordingId::new(n).unwrap()
}

#[test]
fn the_log_lines_are_the_planned_ones() {
    let line = LogLine::Deliver {
        events: 20,
        bytes: 41_233,
        status: 200,
        class: Class::Delivered,
        took: Millis::new(1_450),
    };
    assert_eq!(
        line.to_string(),
        "Out k=deliver n=20 b=41233 st=200 cls=delivered t=1.4s"
    );
    assert_eq!(
        LogLine::Pull { commands: 3 }.to_string(),
        "Out k=pull cmds=3"
    );
    let audio = LogLine::Audio {
        memo: memo(123),
        bytes: 3_990_000,
        status: 413,
        class: problem(Problem::TooLarge),
        took: Millis::new(9_000),
    };
    assert_eq!(
        audio.to_string(),
        "Out k=audio id=123 b=3.8M st=413 cls=too-large t=9.0s"
    );
    let lost = LogLine::Deliver {
        events: 1,
        bytes: 900,
        status: 0,
        class: Class::TryAgain,
        took: Millis::new(20_000),
    };
    assert_eq!(
        lost.to_string(),
        "Out k=deliver n=1 b=900 st=0 cls=try-again t=20.0s"
    );
    let test = LogLine::Test {
        status: 401,
        class: problem(Problem::Token),
    };
    assert_eq!(test.to_string(), "Out k=test st=401 cls=token");
}

#[test]
fn sizes_are_cut_at_a_decimal() {
    let size = |bytes| {
        LogLine::Audio {
            memo: memo(1),
            bytes,
            status: 200,
            class: Class::Delivered,
            took: Millis::ZERO,
        }
        .to_string()
    };
    let b = |line: String| line.split(' ').nth(3).unwrap().to_owned();
    assert_eq!(b(size(0)), "b=0");
    assert_eq!(b(size(1023)), "b=1023");
    assert_eq!(b(size(1024)), "b=1.0K");
    assert_eq!(b(size(1_048_575)), "b=1023.9K");
    assert_eq!(b(size(1_048_576)), "b=1.0M");
    assert_eq!(b(size(u64::MAX)).chars().last(), Some('M'));
}

#[test]
fn a_log_line_is_made_of_words_numbers_and_nothing_else() {
    // the type holds numbers and enumerated words only; this checks what it writes for every class
    let classes = [Class::Delivered, Class::TryAgain]
        .into_iter()
        .chain(Problem::ALL.map(Class::Problem));
    for class in classes {
        let lines = [
            LogLine::Deliver {
                events: u32::MAX,
                bytes: u64::MAX,
                status: u16::MAX,
                class,
                took: Millis::new(u64::MAX),
            },
            LogLine::Audio {
                memo: memo(9_999_999),
                bytes: u64::MAX,
                status: 0,
                class,
                took: Millis::ZERO,
            },
            LogLine::Pull { commands: 7 },
            LogLine::Test { status: 200, class },
        ];
        for line in lines {
            let text = line.to_string();
            assert!(text.starts_with("Out k="), "{text}");
            assert!(
                text.chars()
                    .all(|c| c.is_ascii_alphanumeric() || " =.-".contains(c)),
                "{text}"
            );
            assert!(!text.contains("http") && !text.contains('/'), "{text}");
        }
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The device API's memos: the list with its
//! filters, the paging and the days, one memo with its whole transcript, its audio with `Range`,
//! the ids a path may carry, the token over real sockets and the times of one page and of a
//! 128 KiB transcript.

use std::io::Write;
use std::time::Instant;

use nota_core::date::{local_date, CivilDate};
use nota_core::outlet::wire::json::{from_slice, Value};
use nota_core::params::{P_API_PAGE, P_AUTH_LOCK, P_AUTH_TRIES, P_WEB_ACTION};
use nota_core::recording::RecordingId;
use nota_core::transcribe::state::MemoState;

use super::super::super::test_http::{dechunk, get, request, Answer};
use super::{fake_with, json_body, read, schema, send};
use crate::backend::{MemoResult, Transcript, WebBackend};
use crate::device::tests::{ts, world, NOW};
use crate::fake::FakeBackend;
use crate::service::tests::{connect, header, run};

fn rec(n: u32) -> RecordingId {
    RecordingId::new(n).expect("an id")
}

/// `count` recordings, the agenda of the device tests (memo 1 organised in the kitchen, memo 5 in
/// the garden) and the same results in the fake, which narrows the list by them.
fn memos(count: u32) -> FakeBackend {
    let fake = fake_with(world().agenda);
    let fake = if count == 3 { fake } else { grown(fake, count) };
    let first = MemoResult {
        summary: vec!["First line".to_owned(), "Second line".to_owned()],
        tags: vec!["Work".to_owned()],
        projects: vec!["Kitchen".to_owned()],
        people: vec!["Sam".to_owned()],
        ..MemoResult::titled("Kitchen plans")
    };
    let fifth = MemoResult {
        summary: vec!["First line".to_owned(), "Second line".to_owned()],
        tags: vec!["Home".to_owned(), "Work".to_owned()],
        projects: vec!["Garden".to_owned()],
        people: vec!["Sam".to_owned()],
        ..MemoResult::titled("Garden notes")
    };
    if count >= 5 {
        fake.set_result(rec(1), first);
        fake.set_result(rec(5), fifth);
    }
    fake
}

/// The same agenda with a longer list of recordings.
fn grown(_: FakeBackend, count: u32) -> FakeBackend {
    let fake = FakeBackend::new(count);
    fake.set_api_agenda(Some(world().agenda), Some(ts(NOW)));
    fake
}

fn said(text: &str) -> Transcript {
    Transcript {
        text: text.to_owned(),
        at: Some(ts(NOW)),
        model: "whisper-test".to_owned(),
    }
}

fn ids(list: &Value) -> Vec<u64> {
    list["memos"]
        .as_array()
        .expect("an array")
        .iter()
        .map(|m| m["id"].as_u64().expect("an id"))
        .collect()
}

fn api(fake: &FakeBackend, query: &str) -> Value {
    read(fake, &format!("/api/v1/memos{query}"))
}

fn is_json_error(a: &Answer, code: u16, word: &str) -> bool {
    a.code == code
        && a.header("content-type") == Some("application/json")
        && a.text() == format!(r#"{{"error":"{word}"}}"#)
}

// --- the list ---------------------------------------------------------------------------------

#[test]
fn the_list_is_newest_first_and_its_records_are_the_events_by_the_published_schema() {
    let fake = memos(5);
    fake.set_transcript(rec(1), said("Order the tiles."));
    fake.set_tx_state(rec(2), MemoState::Queued);
    let list = api(&fake, "");
    assert_eq!(list["format"], 1);
    assert_eq!(list["next"], Value::Null);
    assert_eq!(ids(&list), [5, 4, 3, 2, 1]);
    let schema_file = schema::load("memo.json");
    for record in list["memos"].as_array().unwrap() {
        schema::assert_valid("memo", &schema_file, record);
        assert!(record.get("text").is_none(), "no transcript in a list");
    }
    let first = &list["memos"][4];
    assert_eq!(first["file"], "R0000001");
    assert_eq!(first["title"], "Kitchen plans");
    assert_eq!(first["states"]["organise"], "organised");
    assert_eq!(first["states"]["transcribe"], "done");
    assert_eq!(first["projects"][0], "Kitchen");
    assert_eq!(first["started"], Value::Null, "memo 1 has no clock");
    let second = &list["memos"][3];
    assert_eq!(
        second["title"],
        Value::Null,
        "not organised: the recording alone"
    );
    assert_eq!(second["states"]["transcribe"], "queued");
    assert!(list["memos"][0]["started"].is_string());
}

#[test]
fn a_list_comes_in_pages_of_p_api_page_with_next_and_a_page_past_the_end_is_empty() {
    let fake = memos(120);
    let one = api(&fake, "");
    assert_eq!(ids(&one).len(), P_API_PAGE);
    assert_eq!(ids(&one)[0], 120);
    assert_eq!(one["next"], 2);
    let two = api(&fake, "?page=2");
    assert_eq!(ids(&two)[0], 70);
    assert_eq!(two["next"], 3);
    let three = api(&fake, "?page=3");
    assert_eq!(ids(&three), (1..=20).rev().collect::<Vec<u64>>());
    assert_eq!(three["next"], Value::Null);
    let beyond = api(&fake, "?page=4");
    assert!(ids(&beyond).is_empty());
    assert_eq!(beyond["next"], Value::Null);
    let exact = memos(100);
    assert_eq!(api(&exact, "?page=2")["next"], Value::Null);
    assert_eq!(api(&exact, "")["next"], 2);
}

#[test]
fn tag_and_project_narrow_the_list_by_key_and_combine() {
    let fake = memos(6);
    assert_eq!(ids(&api(&fake, "?tag=WORK")), [5, 1]);
    assert_eq!(ids(&api(&fake, "?tag=%20home%20")), [5]);
    assert_eq!(ids(&api(&fake, "?project=kitchen")), [1]);
    assert_eq!(ids(&api(&fake, "?tag=work&project=garden")), [5]);
    assert!(ids(&api(&fake, "?tag=work&project=nothing")).is_empty());
    assert_eq!(
        ids(&api(&fake, "?tag=&project=")).len(),
        6,
        "empty = no filter"
    );
}

#[test]
fn q_is_found_in_the_title_the_summary_and_the_tags_and_nowhere_else() {
    let fake = memos(6);
    fake.set_transcript(rec(2), said("A secret in the transcript only."));
    assert_eq!(ids(&api(&fake, "?q=garden")), [5], "the title");
    assert_eq!(ids(&api(&fake, "?q=GARDEN%20NOTES")), [5]);
    assert_eq!(ids(&api(&fake, "?q=second%20line")), [5, 1], "the summary");
    assert_eq!(ids(&api(&fake, "?q=hom")), [5], "a tag, a part of a word");
    assert!(
        ids(&api(&fake, "?q=secret")).is_empty(),
        "never the transcript"
    );
    assert!(ids(&api(&fake, "?q=sam")).is_empty(), "not the people");
    assert_eq!(
        ids(&api(&fake, "?q=line&tag=home")),
        [5],
        "with a filter it is an AND"
    );
    assert_eq!(
        ids(&api(&fake, "?q=%20")).len(),
        6,
        "a blank text is no filter"
    );
}

/// The local day of a fake recording.
fn day_of(fake: &FakeBackend, n: u32) -> Option<CivilDate> {
    let tz = fake.settings().tz();
    fake.recorded_at(rec(n)).and_then(|t| local_date(t, &tz))
}

#[test]
fn from_and_to_pick_the_local_days_both_ends_in_and_undated_memos_only_when_open() {
    let fake = memos(30);
    let middle = day_of(&fake, 15).expect("dated");
    let text = middle.to_string();
    let wanted: Vec<u64> = (3..=30)
        .rev()
        .filter(|&n| day_of(&fake, n) == Some(middle))
        .map(u64::from)
        .collect();
    assert!(!wanted.is_empty() && wanted.len() < 28, "{wanted:?}");
    assert_eq!(ids(&api(&fake, &format!("?from={text}&to={text}"))), wanted);

    let from_only: Vec<u64> = (3..=30)
        .rev()
        .filter(|&n| day_of(&fake, n) >= Some(middle))
        .map(u64::from)
        .collect();
    assert_eq!(ids(&api(&fake, &format!("?from={text}"))), from_only);
    let to_only: Vec<u64> = (3..=30)
        .rev()
        .filter(|&n| day_of(&fake, n) <= Some(middle))
        .map(u64::from)
        .collect();
    assert_eq!(ids(&api(&fake, &format!("?to={text}"))), to_only);
    assert!(!to_only.contains(&1) && !to_only.contains(&2), "undated");
    assert_eq!(
        ids(&api(&fake, "?from=&to=")).len(),
        30,
        "open ends keep every memo"
    );
    assert!(ids(&api(&fake, &format!("?from={text}&to=1999-01-01"))).is_empty());
    assert_eq!(
        ids(&api(&fake, "?from=2000-01-01&tag=work")),
        [5],
        "a range of days and a tag are an AND"
    );
}

#[test]
fn a_dated_list_pages_across_the_rounds_it_reads() {
    let fake = memos(450);
    let first = day_of(&fake, 3).expect("dated").to_string();
    let query = |page: u32| format!("?from={first}&page={page}");
    let one = api(&fake, &query(1));
    assert_eq!(ids(&one)[0], 450);
    assert_eq!(one["next"], 2);
    let eight = api(&fake, &query(8));
    assert_eq!(ids(&eight).len(), P_API_PAGE);
    assert_eq!(ids(&eight)[0], 450 - 350);
    assert_eq!(eight["next"], 9);
    let nine = api(&fake, &query(9));
    assert_eq!(ids(&nine), (3..=50).rev().collect::<Vec<u64>>());
    assert_eq!(nine["next"], Value::Null);
    assert!(ids(&api(&fake, &query(10))).is_empty());
}

#[test]
fn a_query_that_does_not_parse_is_400_in_json() {
    let fake = memos(5);
    let long = "x".repeat(201);
    let name_long = "n".repeat(500);
    for query in [
        "?page=0",
        "?page=x",
        "?page=1.5",
        "?from=2026-13-01",
        "?to=26-10-27",
        "?from=2026-10-27T10:00",
        "?q=a%01b",
        "?tag=a%0Ab",
    ] {
        let a = get(&fake, &format!("/api/v1/memos{query}"));
        assert!(
            is_json_error(&a, 400, "bad_request"),
            "{query}: {}",
            a.text()
        );
    }
    for query in [format!("?q={long}"), format!("?tag={name_long}")] {
        let a = get(&fake, &format!("/api/v1/memos{query}"));
        assert!(is_json_error(&a, 400, "bad_request"));
    }
}

#[test]
fn without_the_agenda_or_the_card_the_list_is_503_never_an_empty_list() {
    let fake = FakeBackend::new(5);
    for target in ["/api/v1/memos", "/api/v1/memos?q=a", "/api/v1/memos/1"] {
        assert!(
            is_json_error(&get(&fake, target), 503, "unavailable"),
            "{target}"
        );
    }
    let fake = memos(5);
    fake.set_card(false);
    for target in [
        "/api/v1/memos",
        "/api/v1/memos?from=2026-01-01",
        "/api/v1/memos?tag=work",
    ] {
        assert!(
            is_json_error(&get(&fake, target), 503, "unavailable"),
            "{target}"
        );
    }
}

// --- one memo ---------------------------------------------------------------------------------

fn one(fake: &FakeBackend, n: u32) -> Value {
    let a = get(fake, &format!("/api/v1/memos/{n}"));
    assert_eq!(a.code, 200, "{}", a.text());
    assert_eq!(a.header("transfer-encoding"), Some("chunked"));
    assert_eq!(a.header("content-type"), Some("application/json"));
    assert_eq!(a.header("cache-control"), Some("no-store"));
    assert_eq!(a.header("x-content-type-options"), Some("nosniff"));
    json_body(&a)
}

#[test]
fn one_memo_carries_its_result_and_its_whole_transcript() {
    let fake = memos(5);
    let long = "word é \"q\" \\ \n ".repeat(20_000);
    fake.set_transcript(rec(1), said(&long));
    fake.set_transcript(rec(2), said("Plain."));
    fake.set_tx_state(rec(3), MemoState::Queued);

    let v = one(&fake, 1);
    assert_eq!(v["format"], 1);
    let memo = &v["memo"];
    schema::assert_valid("memo", &schema::load("memo.json"), memo);
    assert_eq!(memo["title"], "Kitchen plans");
    assert_eq!(memo["states"]["organise"], "organised");
    assert_eq!(
        memo["text"].as_str(),
        Some(long.as_str()),
        "over the outlet's cut, whole"
    );
    assert_eq!(memo["text_len"], long.len());
    assert!(memo.get("text_cut").is_none());
    assert!(!memo["tasks"].as_array().unwrap().is_empty());

    let plain = one(&fake, 2);
    assert_eq!(plain["memo"]["title"], Value::Null);
    assert_eq!(plain["memo"]["text"], "Plain.");
    let queued = one(&fake, 3);
    assert!(queued["memo"].get("text").is_none());
    assert!(queued["memo"].get("text_len").is_none());
    assert_eq!(queued["memo"]["states"]["transcribe"], "queued");
}

#[test]
fn the_list_and_the_memo_agree_apart_from_the_text() {
    let fake = memos(5);
    fake.set_transcript(rec(1), said("Order the tiles."));
    let list = api(&fake, "");
    let mut listed = list["memos"][4].clone();
    let mut single = one(&fake, 1)["memo"].clone();
    for record in [&mut listed, &mut single] {
        let map = record.as_object_mut().unwrap();
        map.remove("text");
        map.remove("text_len");
    }
    assert_eq!(listed, single);
}

#[test]
fn a_hostile_title_and_transcript_come_back_whole() {
    const HOSTILE: &str = "a \"quoted\" \\ back\\slash\nline\r\ttab \u{8}\u{c}\u{1}\u{1f} </script><!-- \u{2028}\u{2029} é € 😀 {\"x\":1}";
    let fake = memos(5);
    fake.set_transcript(rec(2), said(HOSTILE));
    fake.set_result(rec(5), MemoResult::titled(HOSTILE));
    assert_eq!(one(&fake, 2)["memo"]["text"], HOSTILE);
    let a = get(&fake, "/api/v1/memos");
    assert!(
        dechunk(&a.body).iter().all(|&b| b >= 0x20),
        "a raw control character"
    );
}

#[test]
fn only_an_id_the_store_holds_as_a_memo_is_there() {
    let fake = memos(5);
    fake.set_answer_recording(rec(3));
    fake.device_delete(rec(4));
    for target in [
        "memos/3",
        "memos/3/audio",
        "memos/4",
        "memos/4/audio",
        "memos/9999999",
        "memos/9999999/audio",
        "memos/6",
        "memos/6/audio",
    ] {
        let a = get(&fake, &format!("/api/v1/{target}"));
        assert!(
            is_json_error(&a, 404, "not_found"),
            "{target}: {}",
            a.text()
        );
    }
    assert_eq!(get(&fake, "/api/v1/memos/2").code, 200);
    assert_eq!(get(&fake, "/api/v1/memos/2/audio").code, 200);
}

#[test]
fn a_path_that_is_not_a_plain_id_never_reaches_the_store() {
    let fake = memos(5);
    for target in [
        "memos/..",
        "memos/../tasks",
        "memos/../../r/1.wav",
        "memos/1/../2",
        "memos/1/../../tasks",
        "memos/%2e%2e",
        "memos/%2e%2e%2f%2e%2e%2fr%2f1.wav",
        "memos/1%2F..%2F2",
        "memos/0",
        "memos/01",
        "memos/1x",
        "memos/-1",
        "memos/+1",
        "memos/1.wav",
        "memos/1.txt",
        "memos/99999999",
        "memos/",
        "memos//audio",
        "memos/1/",
        "memos/1/audio/",
        "memos/1/audio/x",
        "memos/1/AUDIO",
        "memos/1/audio.wav",
        "memos/1/transcript",
        "memos/1/delete",
    ] {
        let a = request(
            &fake,
            &format!("GET /api/v1/{target} HTTP/1.1\r\nHost: nota.local\r\n\r\n"),
        );
        assert!(
            is_json_error(&a, 404, "not_found") || a.code == 400,
            "{target}: {} {}",
            a.code,
            a.text()
        );
    }
    assert_eq!(fake.open_readers(), 0, "none of them opened a file");
}

#[test]
fn memos_answer_no_method_but_get() {
    let fake = memos(5);
    for target in ["memos", "memos/1", "memos/1/audio", "memos/999"] {
        for method in ["POST", "PUT", "DELETE", "HEAD"] {
            let a = request(
                &fake,
                &format!(
                    "{method} /api/v1/{target} HTTP/1.1\r\nHost: nota.local\r\nContent-Length: 0\r\n\r\n"
                ),
            );
            assert!(
                is_json_error(&a, 405, "method_not_allowed"),
                "{method} {target}"
            );
            assert_eq!(a.header("allow"), Some("GET"));
        }
    }
    assert_eq!(fake.ids().len(), 5, "nothing was deleted");
}

// --- the audio --------------------------------------------------------------------------------

fn ranged(fake: &FakeBackend, n: u32, range: Option<&str>) -> Answer {
    let extra = range.map_or(String::new(), |r| format!("Range: {r}\r\n"));
    request(
        fake,
        &format!("GET /api/v1/memos/{n}/audio HTTP/1.1\r\nHost: nota.local\r\n{extra}\r\n"),
    )
}

#[test]
fn the_audio_is_the_file_as_stored_with_the_pages_headers_and_the_api_cache_rule() {
    let fake = memos(5);
    let whole = fake.file(rec(2)).expect("a file");
    let a = ranged(&fake, 2, None);
    assert_eq!(a.code, 200);
    assert_eq!(a.body, whole);
    assert_eq!(a.header("content-type"), Some("audio/wav"));
    assert_eq!(a.header("accept-ranges"), Some("bytes"));
    assert_eq!(a.header("cache-control"), Some("no-store"));
    assert_eq!(a.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(
        a.header("content-length"),
        Some(whole.len().to_string().as_str())
    );
    let page = get(&fake, "/r/2.wav");
    assert_eq!(page.body, a.body, "the page's code, the same bytes");
}

#[test]
fn range_gives_the_bytes_asked_for_a_suffix_and_a_416() {
    let fake = memos(5);
    let whole = fake.file(rec(2)).expect("a file");
    let size = whole.len();
    let part = ranged(&fake, 2, Some("bytes=100-299"));
    assert_eq!(part.code, 206);
    assert_eq!(
        part.header("content-range"),
        Some(format!("bytes 100-299/{size}").as_str())
    );
    assert_eq!(part.body, whole[100..300]);
    let tail = ranged(&fake, 2, Some("bytes=-64"));
    assert_eq!(tail.code, 206);
    assert_eq!(tail.body, whole[size - 64..]);
    let open = ranged(&fake, 2, Some(&format!("bytes={}-", size - 10)));
    assert_eq!(open.body, whole[size - 10..]);
    let past = ranged(&fake, 2, Some(&format!("bytes={size}-")));
    assert_eq!(past.code, 416);
    assert_eq!(
        past.header("content-range"),
        Some(format!("bytes */{size}").as_str())
    );
    assert!(past.body.is_empty());
}

// --- the token, the lockout, the visitors -----------------------------------------------------

#[test]
fn a_token_reads_a_page_none_is_unauthorised_a_wrong_one_six_times_waits() {
    let fake = memos(5);
    fake.set_password("correct horse battery").unwrap();
    let token = fake.add_token("laptop").unwrap();
    let before = (fake.ids(), fake.edit_count());
    let running = run(fake, |service| service);
    let host = running.host();
    running.activity.take_requests();
    let ask = |bearer: Option<&str>| {
        let auth = bearer.map_or(String::new(), |t| format!("Authorization: Bearer {t}\r\n"));
        let mut stream = connect(
            running.addr(),
            format!("GET /api/v1/memos HTTP/1.1\r\nHost: {host}\r\n{auth}\r\n").as_bytes(),
        );
        stream.flush().expect("flushed");
        crate::service::tests::answer(stream)
    };

    let (code, head, body) = ask(Some(&token));
    assert_eq!(code, 200);
    assert_eq!(header(&head, "transfer-encoding"), Some("chunked"));
    let list: Value = from_slice(&dechunk(&body)).expect("JSON");
    assert_eq!(ids(&list), [5, 4, 3, 2, 1]);
    assert_eq!(running.activity.take_requests(), 1);

    let (code, head, body) = ask(None);
    assert_eq!(code, 401);
    assert!(header(&head, "www-authenticate").is_some_and(|c| c.starts_with("Bearer")));
    assert_eq!(body, br#"{"error":"unauthorised"}"#);

    for n in 1..=P_AUTH_TRIES {
        let (code, _, _) = ask(Some("nota_wrong"));
        assert_eq!(code, if n < P_AUTH_TRIES { 401 } else { 429 }, "try {n}");
    }
    let (code, head, _) = ask(Some("nota_wrong"));
    assert_eq!(code, 429);
    assert_eq!(
        header(&head, "retry-after"),
        Some(P_AUTH_LOCK.get().div_ceil(1000).to_string().as_str())
    );
    assert_eq!(
        ask(Some(&token)).0,
        429,
        "not even the right token while the wait lasts"
    );
    assert_eq!(
        (running.fake.ids(), running.fake.edit_count()),
        before,
        "nothing changed"
    );
}

// --- times ------------------------------------------------------------------------------------

#[test]
fn one_page_of_50_and_one_memo_with_a_128_kib_transcript_answer_within_p_web_action() {
    let fake = memos(120);
    let transcript = "The quick brown fox, \"quoted\" and \\ escaped,\njumps. ".repeat(3_000);
    assert!(transcript.len() > 128 * 1024);
    fake.set_transcript(rec(1), said(&transcript));
    let limit = std::time::Duration::from_millis(P_WEB_ACTION.get());

    let started = Instant::now();
    let a = get(&fake, "/api/v1/memos");
    let page = started.elapsed();
    assert_eq!(a.code, 200);
    assert_eq!(ids(&json_body(&a)).len(), P_API_PAGE);

    let started = Instant::now();
    let b = get(&fake, "/api/v1/memos/1");
    let memo = started.elapsed();
    assert_eq!(b.code, 200);
    assert_eq!(
        json_body(&b)["memo"]["text"].as_str(),
        Some(transcript.as_str())
    );

    println!(
        "host timing: page of {P_API_PAGE} memos {page:?} ({} B), one memo with {} B of transcript {memo:?} ({} B)",
        a.body.len(),
        transcript.len(),
        b.body.len()
    );
    assert!(
        page < limit && memo < limit,
        "{page:?} {memo:?} against {limit:?}"
    );
}

#[test]
fn a_memo_and_a_full_page_cross_a_64_byte_buffer_whole() {
    let fake = memos(60);
    let text = "a \"b\" \\ c\n é ".repeat(300);
    fake.set_transcript(rec(1), said(&text));
    fake.set_password("correct horse battery").unwrap();
    let token = fake.add_token("laptop").unwrap();
    let running = run(fake, |service| {
        service.with_chunks(|| Some(Box::new(vec![0u8; 64])))
    });
    let host = running.host();
    let fetch = |target: &str| {
        let (code, _, body) = send(
            &running,
            &format!(
                "GET {target} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\n\r\n"
            ),
        );
        assert_eq!(code, 200);
        from_slice::<Value>(&dechunk(&body)).expect("JSON")
    };
    assert_eq!(
        fetch("/api/v1/memos/1")["memo"]["text"].as_str(),
        Some(text.as_str())
    );
    let page = fetch("/api/v1/memos");
    assert_eq!(ids(&page).len(), P_API_PAGE);
    assert_eq!(page["next"], 2);
}

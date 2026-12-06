// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The body's writer: the envelope, the lines without their bookkeeping, the transcript.

use serde_json::{json, Value};

use crate::outlet::batch::body::{
    escaped_len, fill_size, put_text_ref, read_limit, BodyWriter, Malformed, Prepared, Text,
};
use crate::outlet::line::{self, Entry, Fact, Src};
use crate::outlet::tests::schema::published;
use crate::outlet::tests::validate::assert_valid;
use crate::outlet::wire::tests::fixture::{agenda, task};
use crate::outlet::wire::{
    event_id, Data, Envelope, Event, EventKind, Gap, Head, MemoFacts, MemoRecord, MemoStates,
    Operation, OrganiseState, Outgoing, PullAsk, RequestKind, Source, TaskRecord, TranscribeState,
};
use crate::params::{K_OUT_BODY_MAX, P_OUT_TEXT_MAX};
use crate::time::UnixSecs;

const T: UnixSecs = UnixSecs::new(1_793_541_731);
const EPOCH: u32 = 0x3f9a_1c22;
const MAX: usize = P_OUT_TEXT_MAX.get() as usize;

fn head() -> Head<'static> {
    Head {
        id: "",
        at: T,
        zone: "Europe/Berlin",
        east_secs: 3600,
        device: "nota-1a2b",
        source: Source::Device,
    }
}

fn facts() -> MemoFacts {
    MemoFacts {
        started: Some(T),
        length_s: Some(95),
        states: MemoStates {
            transcribe: TranscribeState::Done,
            organise: OrganiseState::NotOrganised,
        },
    }
}

/// A line as the store reads it back: through the file's codec, so nothing but the event stays.
fn read_back(n: u32, entry: &Entry) -> Entry {
    let text = line::encode(n, entry).expect("a line");
    line::decode(&text).expect("reads back").1
}

fn task_line(n: u32) -> Entry {
    let a = agenda();
    let record = TaskRecord::of(&a, &task(&a, 1));
    let event =
        Event::new(head(), EventKind::TaskChanged, Data::Task(record)).with_op(Operation::Created);
    let json = serde_json::to_string(&event).expect("json");
    read_back(
        n,
        &Entry::event(EventKind::TaskChanged, Src::Journal(5), T, None, json),
    )
}

/// `memo.transcribed` of memo 7 whose words are a reference.
fn transcribed_line(n: u32, with_ref: bool) -> Entry {
    let mut record = MemoRecord::bare(7, facts());
    record.text_len = Some(1234);
    let event = Event::new(head(), EventKind::MemoTranscribed, Data::Memo(record));
    let mut value = serde_json::to_value(&event).expect("value");
    if with_ref {
        assert!(put_text_ref(&mut value, 7, 1234));
    }
    read_back(
        n,
        &Entry::event(
            EventKind::MemoTranscribed,
            Src::Memo(7, Fact::Transcribed),
            T,
            Some(7),
            value.to_string(),
        ),
    )
}

fn results_line() -> Entry {
    let json = json!({"kind": "command.result", "format": 1, "batch": "b-18", "results": []});
    Entry::results(T, json.to_string())
}

fn writer(pull: Option<&str>) -> BodyWriter {
    let pull = pull.map(|after| PullAsk {
        after: Some(after.to_owned()),
    });
    BodyWriter::new(RequestKind::Delivery, "nota-1a2b", T, pull)
}

fn put(w: &mut BodyWriter, n: u32, entry: &Entry, text: Option<Text>) {
    let prepared = Prepared::of(entry).expect("prepared");
    w.event(&event_id(EPOCH, u64::from(n)), prepared, text);
}

fn valid(body: &[u8]) -> Value {
    let value: Value = serde_json::from_slice(body).expect("the body is JSON");
    assert_valid("request.json", &published("request.json"), &value);
    value
}

fn words(n: usize) -> Text {
    Text {
        words: "word ".repeat(n / 5),
        cut: false,
    }
}

#[test]
fn a_pull_alone_and_a_test_are_envelopes_with_no_events() {
    for (kind, pull) in [
        (RequestKind::Pull, Some(PullAsk { after: None })),
        (RequestKind::Test, None),
        (RequestKind::Delivery, None),
    ] {
        let body = BodyWriter::new(kind, "nota-1a2b", T, pull).finish();
        let value = valid(&body);
        assert_eq!(value["events"], json!([]));
        let envelope: Envelope = serde_json::from_slice(&body).expect("reads");
        assert_eq!(envelope.kind, kind);
    }
}

#[test]
fn a_delivery_has_the_gap_the_results_and_the_events_in_that_order() {
    let mut w = writer(Some("b-17"));
    w.gap(&Gap::new(3, UnixSecs::new(10), UnixSecs::new(20)));
    w.results(&results_line()).expect("results");
    put(&mut w, 7, &task_line(7), None);
    put(&mut w, 8, &transcribed_line(8, false), None);
    assert_eq!(w.entries(), 4);
    let body = w.finish();
    let value = valid(&body);
    assert_eq!(value["pull"], json!({"after": "b-17"}));
    let kinds: Vec<&str> = value["events"]
        .as_array()
        .expect("events")
        .iter()
        .map(|e| e["kind"].as_str().expect("kind"))
        .collect();
    assert_eq!(
        kinds,
        ["gap", "command.result", "task.changed", "memo.transcribed"]
    );
    let envelope: Envelope = serde_json::from_slice(&body).expect("reads back typed");
    let ids: Vec<&str> = envelope
        .events
        .iter()
        .filter_map(|o| match o {
            Outgoing::Event(e) => Some(e.id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(ids, ["3f9a1c22-7", "3f9a1c22-8"]);
}

#[test]
fn the_body_carries_none_of_the_lines_bookkeeping() {
    let entry = task_line(7);
    let mut w = writer(None);
    put(&mut w, 7, &entry, None);
    let body = w.finish();
    let value = valid(&body);
    let event = value["events"][0].as_object().expect("an event");
    for key in ["n", "src", "crc", "memo"] {
        assert!(!event.contains_key(key), "{key}");
    }
    assert_eq!(event["id"], "3f9a1c22-7");
    let text = String::from_utf8(body).expect("utf8");
    assert!(!text.contains("$text") && !text.contains("\"j\":"));
    // What the event held, nothing else: the line's own JSON plus the id.
    let mut held: Value = serde_json::from_str(&entry.json).expect("json");
    held["id"] = json!("3f9a1c22-7");
    assert_eq!(value["events"][0], held);
}

#[test]
fn a_transcript_replaces_its_reference_and_text_len_stays() {
    let entry = transcribed_line(8, true);
    let prepared = Prepared::of(&entry).expect("prepared");
    assert_eq!(prepared.wants_text(), Some(7));
    let mut w = writer(None);
    w.event("3f9a1c22-8", prepared, Some(words(1_000)));
    let value = valid(&w.finish());
    let data = &value["events"][0]["data"];
    assert_eq!(data["text"].as_str().map(str::len), Some(1_000));
    assert_eq!(data["text_len"], 1234);
    assert!(data.get("text_cut").is_none());
}

#[test]
fn a_reference_without_its_file_goes_without_text() {
    let mut w = writer(None);
    w.event(
        "3f9a1c22-8",
        Prepared::of(&transcribed_line(8, true)).expect("p"),
        None,
    );
    let value = valid(&w.finish());
    assert!(value["events"][0]["data"].get("text").is_none());
}

#[test]
fn a_line_with_no_reference_wants_no_text() {
    let prepared = Prepared::of(&transcribed_line(8, false)).expect("prepared");
    assert_eq!(prepared.wants_text(), None);
}

#[test]
fn a_200_kib_transcript_is_cut_at_128_kib_and_marked() {
    let file = "word ".repeat(40_000).into_bytes();
    assert_eq!(file.len(), 200_000);
    let limit = usize::try_from(read_limit()).expect("fits");
    let text = Text::of_file(&file[..limit]);
    assert!(text.cut && text.words.len() == MAX);
    let mut w = writer(None);
    w.event(
        "3f9a1c22-8",
        Prepared::of(&transcribed_line(8, true)).expect("p"),
        Some(text),
    );
    let body = w.finish();
    assert!(body.len() < K_OUT_BODY_MAX.get() as usize);
    let value = valid(&body);
    let data = &value["events"][0]["data"];
    assert_eq!(data["text"].as_str().map(str::len), Some(MAX));
    assert_eq!(data["text_cut"], true);
}

#[test]
fn a_transcript_of_exactly_the_limit_is_not_cut() {
    let file = vec![b'a'; MAX];
    let text = Text::of_file(&file);
    assert!(!text.cut && text.words.len() == MAX);
    let text = Text::of_file(&vec![b'a'; MAX + 1]);
    assert!(text.cut && text.words.len() == MAX);
}

#[test]
fn the_cut_falls_on_a_character_boundary() {
    for (ch, size) in [("ä", 2), ("€", 3), ("😀", 4)] {
        for pad in 0..size {
            let mut file = "a".repeat(pad);
            file.push_str(&ch.repeat(MAX / size + 2));
            let bytes = file.as_bytes();
            let text = Text::of_file(&bytes[..MAX + 1]);
            assert!(text.cut, "{ch} after {pad}");
            assert!(file.starts_with(&text.words), "a prefix of the file");
            let kept = text.words.len();
            assert!(
                kept <= MAX && MAX - kept < size,
                "{ch} after {pad}: kept {kept}"
            );
            assert!(!text.words.contains('\u{fffd}'));
            assert!(file.is_char_boundary(kept));
        }
    }
}

#[test]
fn a_body_never_passes_the_body_limit_whatever_the_escaping() {
    // 128 KiB of control characters: 6 bytes each once escaped, 768 KiB.
    let text = Text {
        words: "\u{1}".repeat(MAX),
        cut: false,
    };
    assert_eq!(text.escaped(), 6 * MAX);
    let mut w = writer(None);
    w.event(
        "3f9a1c22-8",
        Prepared::of(&transcribed_line(8, true)).expect("p"),
        Some(text),
    );
    let body = w.finish();
    assert!(
        body.len() <= K_OUT_BODY_MAX.get() as usize,
        "{}",
        body.len()
    );
    let value = valid(&body);
    let data = &value["events"][0]["data"];
    assert_eq!(data["text_cut"], true);
    assert!(data["text"].as_str().is_some_and(|t| !t.is_empty()));
}

#[test]
fn quotes_and_newlines_are_counted_at_their_escaped_size() {
    assert_eq!(
        escaped_len("a\"b\\c\nd\u{2}é"),
        1 + 2 + 1 + 2 + 1 + 2 + 1 + 6 + 2
    );
    let file = "say \"hi\"\n".repeat(100);
    assert_eq!(
        fill_size(file.as_bytes()) as usize,
        serde_json::to_string(&file).expect("j").len() - 2
    );
}

#[test]
fn only_event_lines_with_an_object_and_a_good_reference_are_prepared() {
    assert_eq!(Prepared::of(&Entry::audio(7, None, 100, T)), Err(Malformed));
    assert_eq!(Prepared::of(&results_line()), Err(Malformed));
    let mut bad = transcribed_line(8, false);
    bad.json = "[1]".to_owned();
    assert_eq!(Prepared::of(&bad), Err(Malformed));
    let mut bad = transcribed_line(8, false);
    bad.json = r#"{"data":{"text":{"$text":"seven"}}}"#.to_owned();
    assert_eq!(Prepared::of(&bad), Err(Malformed));
    let mut w = writer(None);
    assert_eq!(w.results(&task_line(1)), Err(Malformed));
    assert!(w.is_empty());
}

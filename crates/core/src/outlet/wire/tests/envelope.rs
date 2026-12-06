// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The request envelope, the events and the gap.

use serde_json::{json, Value};

use super::fixture::{agenda, event, task};
use crate::agenda::model::QuestionId;
use crate::outlet::wire::{
    change_id, event_id, AudioMeta, CommandOutcome, CommandResult, CommandResults, Data, Envelope,
    Event, EventKind, EventRecord, Gap, Head, MemoFacts, MemoRecord, MemoStates, Operation,
    OrganiseState, Outgoing, PullAsk, QuestionRecord, RequestKind, Source, TaskRecord,
    TranscribeState,
};
use crate::params::K_OUT_FORMAT;
use crate::time::UnixSecs;

const T: UnixSecs = UnixSecs::new(1_793_541_731); // 2026-11-01T14:02:11Z

fn value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).expect("serializes")
}

fn head(id: &str) -> Head<'_> {
    Head {
        id,
        at: T,
        zone: "Europe/Berlin",
        east_secs: 3600,
        device: "nota-1a2b",
        source: Source::Page,
    }
}

fn data_of(kind: EventKind) -> Data {
    let a = agenda();
    match kind {
        EventKind::TaskChanged => Data::Task(TaskRecord::of(&a, &task(&a, 1))),
        EventKind::EventChanged => Data::Event(EventRecord::of(&a, &event(&a, 1))),
        EventKind::QuestionSettled => Data::Question(QuestionRecord::of(
            &a,
            a.question(QuestionId::new(1).expect("an id"))
                .expect("question 1"),
        )),
        _ => Data::Memo(MemoRecord::bare(
            7,
            MemoFacts {
                started: Some(T),
                length_s: Some(12),
                states: MemoStates {
                    transcribe: TranscribeState::NotQueued,
                    organise: OrganiseState::NotOrganised,
                },
            },
        )),
    }
}

fn event_of(kind: EventKind) -> Event {
    Event::new(head("3f9a1c22-124"), kind, data_of(kind))
}

#[test]
fn an_event_carries_what_the_format_lists() {
    let e = event_of(EventKind::TaskChanged)
        .with_op(Operation::Done)
        .with_change(&change_id(12))
        .with_command("b-18/2");
    let v = value(&e);
    assert_eq!(v["id"], "3f9a1c22-124");
    assert_eq!(v["kind"], "task.changed");
    assert_eq!(v["format"], 1);
    assert_eq!(v["at"], "2026-11-01T14:02:11Z");
    assert_eq!(v["zone"], "Europe/Berlin");
    assert_eq!(v["local"], "2026-11-01T15:02:11+01:00");
    assert_eq!(v["device"], "nota-1a2b");
    assert_eq!(v["source"], "page");
    assert_eq!(v["command"], "b-18/2");
    assert_eq!(v["change"], "ch-12");
    assert_eq!(v["op"], "done");
    assert_eq!(v["data"]["id"], 1);
    assert_eq!(v["data"]["title"], "Send the invoice");
    let keys: Vec<_> = v.as_object().expect("an object").keys().cloned().collect();
    assert_eq!(keys.len(), 12, "{keys:?}");
}

#[test]
fn command_change_and_op_are_left_out_where_they_do_not_apply() {
    let v = value(&event_of(EventKind::MemoRecorded));
    for key in ["command", "change", "op"] {
        assert!(v.get(key).is_none(), "{key}");
    }
    assert_eq!(v["data"]["file"], "R0000007");
}

#[test]
fn every_kind_and_operation_reads_back_as_it_was_written() {
    for kind in EventKind::ALL {
        for op in Operation::ALL {
            let e = event_of(kind)
                .with_op(op)
                .with_change("ch-3")
                .with_command("b-1/0");
            let back: Event =
                serde_json::from_value(value(&e)).unwrap_or_else(|err| panic!("{kind}: {err}"));
            assert!(back == e, "{kind} {op:?}");
        }
        let plain = event_of(kind);
        let back: Event = serde_json::from_value(value(&plain)).expect("reads back");
        assert!(back == plain);
    }
}

#[test]
fn data_that_is_not_its_kinds_is_refused() {
    let mut v = value(&event_of(EventKind::TaskChanged));
    v["kind"] = json!("memo.deleted");
    assert!(serde_json::from_value::<Event>(v).is_err());
    let mut v = value(&event_of(EventKind::EventChanged));
    v["data"] = json!({"id": 1});
    assert!(serde_json::from_value::<Event>(v).is_err());
    let mut v = value(&event_of(EventKind::EventChanged));
    v["kind"] = json!("memo.sent");
    assert!(serde_json::from_value::<Event>(v).is_err());
}

#[test]
fn the_wire_strings_of_the_enums_are_the_documented_ones() {
    fn strings<T: serde::Serialize + Copy>(all: &[T], names: impl Fn(T) -> &'static str) {
        for x in all {
            assert_eq!(value(x), json!(names(*x)));
        }
    }
    strings(&EventKind::ALL, EventKind::as_str);
    strings(&Operation::ALL, Operation::as_str);
    strings(&Source::ALL, Source::as_str);
    strings(&RequestKind::ALL, RequestKind::as_str);
    let kinds: Vec<_> = EventKind::ALL.iter().map(|k| k.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "memo.recorded",
            "memo.transcribed",
            "memo.organised",
            "memo.deleted",
            "task.changed",
            "event.changed",
            "question.settled"
        ]
    );
    let ops: Vec<_> = Operation::ALL.iter().map(|o| o.as_str()).collect();
    assert_eq!(
        ops,
        ["created", "changed", "done", "reopened", "deleted", "undone", "snapshot"]
    );
    assert_eq!(EventKind::TaskChanged.to_string(), "task.changed");
}

#[test]
fn an_event_id_is_the_epoch_in_hex_and_the_counter() {
    assert_eq!(event_id(0x3f9a_1c22, 124), "3f9a1c22-124");
    assert_eq!(event_id(7, 0), "00000007-0");
    assert_eq!(change_id(12), "ch-12");
}

#[test]
fn the_gap_is_a_record_of_its_own() {
    let g = Gap::new(
        40,
        UnixSecs::new(1_793_500_000),
        UnixSecs::new(1_793_541_731),
    );
    assert_eq!(
        value(&g),
        json!({
            "kind": "gap",
            "format": 1,
            "dropped": 40,
            "from": "2026-11-01T02:26:40Z",
            "to": "2026-11-01T14:02:11Z"
        })
    );
    let back: Gap = serde_json::from_value(value(&g)).expect("reads back");
    assert!(back == g);
}

#[test]
fn a_delivery_holds_the_gap_the_results_and_events_in_order() {
    let results = CommandResults::new(
        "b-18",
        vec![CommandResult {
            cmd: "b-18/0".to_owned(),
            outcome: CommandOutcome::Applied,
            class: None,
        }],
    );
    let envelope = Envelope::new(
        RequestKind::Delivery,
        "nota-1a2b",
        T,
        Some(PullAsk {
            after: Some("b-18".to_owned()),
        }),
        vec![
            Outgoing::Gap(Gap::new(2, UnixSecs::new(1), UnixSecs::new(2))),
            Outgoing::Results(results),
            Outgoing::Event(Box::new(event_of(EventKind::QuestionSettled))),
            Outgoing::Event(Box::new(event_of(EventKind::MemoDeleted))),
        ],
    );
    let v = value(&envelope);
    assert_eq!(v["format"], 1);
    assert_eq!(v["type"], "delivery");
    assert_eq!(v["device"], "nota-1a2b");
    assert_eq!(v["sent"], "2026-11-01T14:02:11Z");
    assert_eq!(v["pull"], json!({"after": "b-18"}));
    let kinds: Vec<_> = v["events"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|e| e["kind"].as_str().expect("a kind"))
        .collect();
    assert_eq!(
        kinds,
        ["gap", "command.result", "question.settled", "memo.deleted"]
    );
    let back: Envelope = serde_json::from_value(v).expect("reads back");
    assert!(back == envelope);
    assert!(matches!(back.events[0], Outgoing::Gap(_)));
    assert!(matches!(back.events[1], Outgoing::Results(_)));
    assert!(matches!(back.events[2], Outgoing::Event(_)));
}

#[test]
fn a_pull_alone_and_a_test_have_no_events() {
    let pull = Envelope::new(
        RequestKind::Pull,
        "nota-1a2b",
        T,
        Some(PullAsk { after: None }),
        Vec::new(),
    );
    let v = value(&pull);
    assert_eq!(v["type"], "pull");
    assert_eq!(v["pull"], json!({"after": null}));
    assert_eq!(v["events"], json!([]));
    let test = Envelope::new(RequestKind::Test, "nota-1a2b", T, None, Vec::new());
    let v = value(&test);
    assert_eq!(v["type"], "test");
    assert_eq!(v["pull"], Value::Null);
    let back: Envelope = serde_json::from_value(v).expect("reads back");
    assert!(back == test);
}

#[test]
fn every_top_level_shape_carries_the_format() {
    let envelope = Envelope::new(RequestKind::Test, "d", T, None, Vec::new());
    let shapes = [
        value(&envelope),
        value(&event_of(EventKind::MemoRecorded)),
        value(&Gap::new(1, T, T)),
        value(&CommandResults::new("b", Vec::new())),
        value(&AudioMeta::new("d", 1, "e-1", 2)),
    ];
    for v in shapes {
        assert_eq!(v["format"], json!(K_OUT_FORMAT), "{v}");
    }
    assert_eq!(K_OUT_FORMAT, 1);
}

#[test]
fn debug_prints_the_type_only() {
    let e = event_of(EventKind::TaskChanged);
    assert_eq!(format!("{e:?}"), "Event");
    let envelope = Envelope::new(
        RequestKind::Test,
        "d",
        T,
        None,
        vec![Outgoing::Event(Box::new(e))],
    );
    assert_eq!(format!("{envelope:?}"), "Envelope");
}

#[test]
fn the_audio_request_names_its_memo_and_event() {
    let meta = AudioMeta::new("nota-1a2b", 123, "3f9a1c22-124", 95);
    assert_eq!(
        value(&meta),
        json!({
            "format": 1,
            "type": "audio",
            "device": "nota-1a2b",
            "memo": "R0000123",
            "event": "3f9a1c22-124",
            "length_s": 95
        })
    );
    let back: AudioMeta = serde_json::from_value(value(&meta)).expect("reads back");
    assert!(back == meta);
}

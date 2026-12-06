// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The request bodies: the plan's lines read back from the card, the transcripts from
//! their `.TXT` files, the order across requests, a withdrawn memo and the limits of a body.

use serde_json::{json, Value};

use nota_core::outlet::batch::body::{fill_size, put_text_ref};
use nota_core::outlet::line::{Entry, Fact, Kind, Src};
use nota_core::outlet::state::Epoch;
use nota_core::outlet::wire::{Envelope, EventKind, Outgoing, RequestKind};
use nota_core::params::{K_OUT_BODY_MAX, P_OUT_BATCH, P_OUT_TEXT_MAX};
use nota_core::{RecordingId, UnixSecs};

use super::*;
use crate::memvfs::MemVfs;
use crate::outbox::{LoadCtx, Loaded, Marks};

const T: i64 = 1_793_541_731;
const EPOCH: Epoch = Epoch(0x3f9a_1c22);
const MAX: usize = P_OUT_TEXT_MAX.get() as usize;

fn ctx(epoch: Epoch) -> LoadCtx {
    LoadCtx {
        journal_seq: 456,
        rec: 123,
        now: UnixSecs::new(T + 10_000),
        epoch,
    }
}

fn open(card: &mut MemVfs, epoch: Epoch) -> Outbox {
    let Loaded { outbox, .. } = Outbox::load(card, &ctx(epoch), &mut || {}).expect("loads");
    outbox
}

fn example(name: &str) -> Value {
    let text = match name {
        "task" => include_str!("../../../../../docs/outlet/examples/event.task-changed.json"),
        "transcribed" => {
            include_str!("../../../../../docs/outlet/examples/event.memo-transcribed.json")
        }
        "recorded" => include_str!("../../../../../docs/outlet/examples/event.memo-recorded.json"),
        _ => include_str!("../../../../../docs/outlet/examples/event.memo-deleted.json"),
    };
    serde_json::from_str(text).expect("an example")
}

fn task(j: u64) -> Entry {
    let mut event = example("task");
    event["id"] = json!("");
    Entry::event(
        EventKind::TaskChanged,
        Src::Journal(j),
        UnixSecs::new(T + j as i64),
        None,
        event.to_string(),
    )
}

fn memo_event(kind: EventKind, example_name: &str, memo: u32, fact: Fact) -> Entry {
    let mut event = example(example_name);
    event["id"] = json!("");
    event["data"]["id"] = json!(memo);
    event["data"]["file"] = json!(format!("R{memo:07}"));
    if let Some(data) = event["data"].as_object_mut() {
        data.remove("text");
    }
    Entry::event(
        kind,
        Src::Memo(memo, fact),
        UnixSecs::new(T),
        Some(memo),
        event.to_string(),
    )
}

fn recorded(memo: u32) -> Entry {
    memo_event(EventKind::MemoRecorded, "recorded", memo, Fact::Recorded)
}

fn deleted(memo: u32) -> Entry {
    memo_event(EventKind::MemoDeleted, "deleted", memo, Fact::Deleted)
}

/// A `memo.transcribed` that holds the reference, sized as the batch counts it.
fn transcribed(memo: u32, file: &[u8]) -> Entry {
    let mut entry = memo_event(
        EventKind::MemoTranscribed,
        "transcribed",
        memo,
        Fact::Transcribed,
    );
    let mut event: Value = serde_json::from_str(&entry.json).expect("json");
    event["data"]["text_len"] = json!(file.len());
    assert!(put_text_ref(&mut event, memo, file.len() as u32));
    entry.json = event.to_string();
    entry.size = fill_size(file);
    entry
}

fn results() -> Entry {
    let json = json!({"kind": "command.result", "format": 1, "batch": "b-18", "results": []});
    Entry::results(UnixSecs::new(T), json.to_string())
}

fn transcript(card: &mut MemVfs, memo: u32, bytes: &[u8]) {
    let id = RecordingId::new(memo).expect("an id");
    card.put(&transcript_path(id), bytes);
}

fn add(card: &mut MemVfs, outbox: &mut Outbox, entries: &[Entry]) -> Vec<u32> {
    let marks = Marks {
        jseq: Some(1_000),
        rec: None,
    };
    outbox.append(card, entries, marks, EPOCH).expect("appends")
}

fn request(pull: bool) -> Delivery<'static> {
    Delivery {
        device: "nota-1a2b",
        sent: UnixSecs::new(T + 20_000),
        pull,
        epoch: Epoch(0x1111_2222),
    }
}

fn build(card: &mut MemVfs, outbox: &mut Outbox, pull: bool) -> Option<Built> {
    outbox
        .build_next(card, &request(pull))
        .expect("a body builds")
}

fn envelope(built: &Built) -> Envelope {
    assert!(built.body.len() <= K_OUT_BODY_MAX.get() as usize);
    serde_json::from_slice(&built.body).expect("the body reads back as an envelope")
}

fn ids(env: &Envelope) -> Vec<String> {
    env.events
        .iter()
        .filter_map(|o| match o {
            Outgoing::Event(e) => Some(e.id.clone()),
            _ => None,
        })
        .collect()
}

fn text_of(built: &Built, at: usize) -> Value {
    let value: Value = serde_json::from_slice(&built.body).expect("json");
    value["events"][at]["data"].clone()
}

fn mark_delivered(card: &mut MemVfs, outbox: &mut Outbox, built: &Built) {
    let mut ns = built.carried.clone();
    ns.extend(&built.left_out);
    outbox
        .delivered(card, &ns, UnixSecs::new(T + 30_000), built.gap)
        .expect("delivered");
}

#[test]
fn nothing_waiting_builds_nothing() {
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, EPOCH);
    assert!(build(&mut card, &mut outbox, true).is_none());
    assert!(outbox.plan().is_empty());
}

#[test]
fn a_body_holds_the_events_with_their_ids_and_reads_back_as_an_envelope() {
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, EPOCH);
    add(&mut card, &mut outbox, &[task(1), recorded(7), task(2)]);
    let built = build(&mut card, &mut outbox, false).expect("a body");
    assert_eq!(built.carried, vec![1, 2, 3]);
    assert!(built.left_out.is_empty() && !built.gap && !built.pull && built.last);
    assert_eq!(built.events(), 3);
    let env = envelope(&built);
    assert_eq!(
        (env.kind, env.device.as_str()),
        (RequestKind::Delivery, "nota-1a2b")
    );
    assert!(env.pull.is_none());
    assert_eq!(ids(&env), ["3f9a1c22-1", "3f9a1c22-2", "3f9a1c22-3"]);
    let text = String::from_utf8(built.body).expect("utf8");
    assert!(!text.contains("$text") && !text.contains("\"src\""));
}

#[test]
fn building_changes_nothing_on_the_card() {
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, EPOCH);
    add(&mut card, &mut outbox, &[task(1), task(2)]);
    let before = (
        outbox.state().clone(),
        outbox.index().clone(),
        card.snapshot(),
    );
    build(&mut card, &mut outbox, true).expect("a body");
    assert_eq!(before.0, *outbox.state());
    assert_eq!(before.1, *outbox.index());
    assert_eq!(before.2, card.snapshot());
}

#[test]
fn the_gap_heads_the_body_and_the_results_follow() {
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, EPOCH);
    add(&mut card, &mut outbox, &[task(1), results(), task(2)]);
    outbox
        .update_state(&mut card, |s| {
            s.add_gap(3, UnixSecs::new(T), UnixSecs::new(T + 5))
        })
        .expect("state");
    let built = build(&mut card, &mut outbox, false).expect("a body");
    assert!(built.gap);
    assert_eq!(built.carried, vec![2, 1, 3]);
    let value: Value = serde_json::from_slice(&built.body).expect("json");
    let kinds: Vec<&str> = value["events"]
        .as_array()
        .expect("events")
        .iter()
        .map(|e| e["kind"].as_str().expect("kind"))
        .collect();
    assert_eq!(
        kinds,
        ["gap", "command.result", "task.changed", "task.changed"]
    );
    assert_eq!(value["events"][0]["dropped"], 3);
    mark_delivered(&mut card, &mut outbox, &built);
    assert!(outbox.state().gap.is_none());
    assert!(outbox.plan().is_empty());
}

#[test]
fn a_gap_alone_is_a_body() {
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, EPOCH);
    outbox
        .update_state(&mut card, |s| {
            s.add_gap(1, UnixSecs::new(T), UnixSecs::new(T))
        })
        .expect("state");
    let built = build(&mut card, &mut outbox, false).expect("a body");
    assert!(built.gap && built.carried.is_empty() && !built.is_empty());
    assert_eq!(envelope(&built).events.len(), 1);
}

#[test]
fn the_order_is_kept_across_requests_and_only_the_last_carries_the_pull() {
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, EPOCH);
    let lines: Vec<Entry> = (1..=45).map(task).collect();
    add(&mut card, &mut outbox, &lines);
    outbox
        .update_state(&mut card, |s| s.done_batch = Some("b-17".to_owned()))
        .expect("state");
    let mut all = Vec::new();
    let mut pulls = Vec::new();
    while let Some(built) = build(&mut card, &mut outbox, true) {
        let env = envelope(&built);
        assert!(env.events.len() <= P_OUT_BATCH.events as usize);
        all.extend(ids(&env));
        pulls.push((built.pull, built.last, env.pull.map(|p| p.after)));
        mark_delivered(&mut card, &mut outbox, &built);
    }
    let want: Vec<String> = (1..=45).map(|n| format!("3f9a1c22-{n}")).collect();
    assert_eq!(all, want);
    assert_eq!(pulls.len(), 3);
    assert_eq!(pulls[0], (false, false, None));
    assert_eq!(pulls[1], (false, false, None));
    assert_eq!(pulls[2], (true, true, Some(Some("b-17".to_owned()))));
}

#[test]
fn a_pull_that_is_not_due_is_not_marked() {
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, EPOCH);
    add(&mut card, &mut outbox, &[task(1)]);
    let built = build(&mut card, &mut outbox, false).expect("a body");
    assert!(built.last && !built.pull && envelope(&built).pull.is_none());
}

#[test]
fn a_pull_alone_names_the_last_batch() {
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, EPOCH);
    let env: Envelope = serde_json::from_slice(&outbox.pull_request("nota-1a2b", UnixSecs::new(T)))
        .expect("an envelope");
    assert_eq!(env.kind, RequestKind::Pull);
    assert_eq!(env.pull.map(|p| p.after), Some(None));
    assert!(env.events.is_empty());
    outbox
        .update_state(&mut card, |s| s.done_batch = Some("b-18".to_owned()))
        .expect("state");
    let env: Envelope = serde_json::from_slice(&outbox.pull_request("nota-1a2b", UnixSecs::new(T)))
        .expect("an envelope");
    assert_eq!(env.pull.map(|p| p.after), Some(Some("b-18".to_owned())));
}

#[test]
fn a_zero_epoch_is_drawn_before_the_first_body_and_never_replaced_after() {
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, Epoch(0));
    let marks = Marks::default();
    outbox
        .append(&mut card, &[task(1), task(2)], marks, Epoch(0))
        .expect("appends");
    assert!(outbox.state().epoch.is_zero());
    let none = Delivery {
        epoch: Epoch(0),
        ..request(false)
    };
    let err = outbox.build_next(&mut card, &none).expect_err("no epoch");
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    let built = build(&mut card, &mut outbox, false).expect("a body");
    assert_eq!(ids(&envelope(&built)), ["11112222-1", "11112222-2"]);
    assert_eq!(outbox.state().epoch, Epoch(0x1111_2222));
    mark_delivered(&mut card, &mut outbox, &built);
    add(&mut card, &mut outbox, &[task(3)]);
    let later = Delivery {
        epoch: Epoch(0x9999_9999),
        ..request(false)
    };
    let built = outbox
        .build_next(&mut card, &later)
        .expect("ok")
        .expect("body");
    assert_eq!(ids(&envelope(&built)), ["11112222-3"]);
}

#[test]
fn a_200_kib_transcript_goes_alone_cut_at_128_kib() {
    let file = "word ".repeat(40_000).into_bytes();
    assert_eq!(file.len(), 200_000);
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, EPOCH);
    transcript(&mut card, 7, &file);
    add(
        &mut card,
        &mut outbox,
        &[task(1), transcribed(7, &file), task(2)],
    );
    let first = build(&mut card, &mut outbox, false).expect("a body");
    assert_eq!(
        first.carried,
        vec![1],
        "the big line starts the next request"
    );
    mark_delivered(&mut card, &mut outbox, &first);
    let alone = build(&mut card, &mut outbox, false).expect("a body");
    assert_eq!(alone.carried, vec![2], "and goes alone");
    assert!(!alone.last);
    let data = text_of(&alone, 0);
    assert_eq!(data["text"].as_str().map(str::len), Some(MAX));
    assert_eq!(data["text_cut"], true);
    assert_eq!(data["text_len"], 200_000);
    assert!(alone.body.len() <= K_OUT_BODY_MAX.get() as usize);
    mark_delivered(&mut card, &mut outbox, &alone);
    let rest = build(&mut card, &mut outbox, false).expect("a body");
    assert_eq!(rest.carried, vec![3]);
}

#[test]
fn a_short_transcript_is_whole_and_not_marked_cut() {
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, EPOCH);
    let file = b"buy milk \"tomorrow\"\nand eggs";
    transcript(&mut card, 7, file);
    add(&mut card, &mut outbox, &[transcribed(7, file)]);
    let built = build(&mut card, &mut outbox, false).expect("a body");
    let data = text_of(&built, 0);
    assert_eq!(data["text"], "buy milk \"tomorrow\"\nand eggs");
    assert!(data.get("text_cut").is_none());
}

#[test]
fn the_cut_never_splits_a_multibyte_character() {
    for (ch, size) in [("ä", 2), ("€", 3), ("😀", 4)] {
        for pad in 0..size {
            let mut file = "a".repeat(pad);
            file.push_str(&ch.repeat(MAX / size + 2));
            let mut card = MemVfs::new();
            let mut outbox = open(&mut card, EPOCH);
            transcript(&mut card, 7, file.as_bytes());
            add(&mut card, &mut outbox, &[transcribed(7, file.as_bytes())]);
            let built = build(&mut card, &mut outbox, false).expect("a body");
            let data = text_of(&built, 0);
            let kept = data["text"].as_str().expect("text");
            assert!(file.starts_with(kept) && kept.len() <= MAX && MAX - kept.len() < size);
            assert!(
                !kept.contains('\u{fffd}') && data["text_cut"] == true,
                "{ch} {pad}"
            );
        }
    }
}

#[test]
fn a_transcript_of_control_characters_is_cut_to_fit_the_body() {
    let file = vec![1u8; MAX];
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, EPOCH);
    transcript(&mut card, 7, &file);
    add(&mut card, &mut outbox, &[transcribed(7, &file)]);
    let built = build(&mut card, &mut outbox, false).expect("a body");
    assert!(built.body.len() <= K_OUT_BODY_MAX.get() as usize);
    let data = text_of(&built, 0);
    assert_eq!(data["text_cut"], true);
    assert!(data["text"]
        .as_str()
        .is_some_and(|t| t.len() > 40_000 && t.len() < MAX));
}

#[test]
fn a_reference_whose_file_is_gone_goes_without_text() {
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, EPOCH);
    add(&mut card, &mut outbox, &[transcribed(7, b"words")]);
    let built = build(&mut card, &mut outbox, false).expect("a body");
    assert_eq!(built.carried, vec![1]);
    assert!(text_of(&built, 0).get("text").is_none());
}

#[test]
fn a_withdrawn_memo_is_never_in_a_body_and_its_deletion_is() {
    let secret = "the secret words of memo seven";
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, EPOCH);
    transcript(&mut card, 7, secret.as_bytes());
    transcript(&mut card, 8, b"memo eight");
    add(
        &mut card,
        &mut outbox,
        &[
            recorded(7),
            transcribed(7, secret.as_bytes()),
            Entry::audio(7, None, 1_000, UnixSecs::new(T)),
            recorded(8),
            task(1),
        ],
    );
    assert_eq!(outbox.withdraw(&mut card, 7).expect("withdraws"), 3);
    add(&mut card, &mut outbox, &[deleted(7)]);
    let built = build(&mut card, &mut outbox, false).expect("a body");
    let text = String::from_utf8(built.body.clone()).expect("utf8");
    assert!(!text.contains(secret), "the words of a deleted memo");
    let env = envelope(&built);
    let kinds: Vec<EventKind> = env
        .events
        .iter()
        .filter_map(|o| match o {
            Outgoing::Event(e) => Some(e.kind),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        [
            EventKind::MemoRecorded,
            EventKind::TaskChanged,
            EventKind::MemoDeleted
        ]
    );
    assert_eq!(built.carried, vec![4, 5, 6]);
}

#[test]
fn a_line_of_a_withdrawn_memo_that_is_still_indexed_is_left_out() {
    let secret = "words nobody may see";
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, EPOCH);
    transcript(&mut card, 7, secret.as_bytes());
    add(
        &mut card,
        &mut outbox,
        &[transcribed(7, secret.as_bytes()), task(1)],
    );
    // The state says gone while the index still holds the line: the second guard.
    outbox.state.withdraw(7);
    let plan = outbox.plan();
    assert_eq!(plan.ns(), vec![2], "the plan leaves it out");
    let stale = Plan {
        lines: outbox.index().items().to_vec(),
        ..plan
    };
    let built = outbox
        .build(&mut card, &stale, &request(false))
        .expect("builds");
    assert_eq!(
        (built.carried.clone(), built.left_out.clone()),
        (vec![2], vec![1])
    );
    assert!(!String::from_utf8(built.body)
        .expect("utf8")
        .contains(secret));
}

#[test]
fn a_line_that_holds_no_event_is_left_out_and_does_not_stop_the_rest() {
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, EPOCH);
    let mut odd = task(1);
    odd.json = "[1,2]".to_owned();
    add(&mut card, &mut outbox, &[odd, task(2)]);
    let built = build(&mut card, &mut outbox, false).expect("a body");
    assert_eq!(
        (built.carried.clone(), built.left_out.clone()),
        (vec![2], vec![1])
    );
    mark_delivered(&mut card, &mut outbox, &built);
    assert!(outbox.plan().is_empty());
}

#[test]
fn every_line_left_out_leaves_nothing_to_send() {
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, EPOCH);
    let mut odd = task(1);
    odd.json = "[]".to_owned();
    add(&mut card, &mut outbox, &[odd]);
    let built = build(&mut card, &mut outbox, true).expect("a plan");
    assert!(built.is_empty() && built.left_out == vec![1]);
}

#[test]
fn audio_entries_are_not_in_a_delivery() {
    let mut card = MemVfs::new();
    let mut outbox = open(&mut card, EPOCH);
    add(
        &mut card,
        &mut outbox,
        &[
            recorded(7),
            Entry::audio(7, Some(1), 9_000, UnixSecs::new(T)),
        ],
    );
    let built = build(&mut card, &mut outbox, false).expect("a body");
    assert_eq!(built.carried, vec![1]);
    mark_delivered(&mut card, &mut outbox, &built);
    assert!(
        build(&mut card, &mut outbox, false).is_none(),
        "only the audio waits"
    );
    assert_eq!(outbox.waiting(), 1);
    assert_eq!(outbox.index().count_kind(Kind::Audio), 1);
}

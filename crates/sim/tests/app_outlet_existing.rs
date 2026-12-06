// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! **Send existing data** in the whole device: the real `App`, the sim's store on
//! `nota_storage::outbox` and an in-memory card. The counts the page names are exactly the lines
//! that follow (kinds switched off included), the lines go to the outbox in slices of 50 with one
//! `Append` each, memos outside the list's cached rows get their start and length from the card,
//! audio entries exist only when the box is ticked and **send audio** is on, and the outbox's cap
//! applies with a gap reported.

mod common;

use common::org::{event_op, memo_op, seed, task_op};
use common::outlet::{form, kinds, outlet_device_with, started, web_on_home};
use common::{id, recording_bytes};
use nota_core::app::{Effect, OutletStore, StoreCmd};
use nota_core::outlet::derive::Switches;
use nota_core::outlet::existing::{Counts, SLICE};
use nota_core::outlet::line::{self, Kind};
use nota_core::outlet::settings::OutletForm;
use nota_core::outlet::state::{Note, OutletState};
use nota_core::outlet::wire::{EventKind, Operation};
use nota_core::params::P_OUT_MAX;
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_sim::{card_with, ms, World};
use nota_storage::outbox::{OUTBOX_PATH, STATE_PATH};
use nota_storage::{transcript, MemVfs};
use serde_json::Value;

/// Memo 1 is organised (it made task 1 and event 1), memo 2 is transcribed, the rest are only
/// recorded; task 2 is open too. `memos` recordings of 3 seconds in all.
fn card(memos: u32) -> MemVfs {
    let recordings: Vec<(u32, u64)> = (1..=memos).map(|n| (n, recording_bytes(3))).collect();
    let mut card = card_with(&recordings);
    seed(
        &mut card,
        [
            memo_op(1, &[(1, "Call the dentist")], &[(1, "Standup")]),
            task_op(2, "Pay rent", None),
        ],
    );
    transcript::write_transcript(&mut card, id(2), "Buy stamps on the way home")
        .expect("a transcript");
    card
}

fn device(card: MemVfs, outlet: &OutletForm) -> World {
    started(outlet_device_with(card, false, false, outlet))
}

fn audio_form() -> OutletForm {
    OutletForm {
        audio: true,
        ..form()
    }
}

/// One line of the outbox file.
struct Line {
    n: u32,
    kind: Kind,
    memo: Option<u32>,
    size: u32,
    json: Value,
}

fn lines(world: &World) -> Vec<Line> {
    let Some(bytes) = world.card().contents(OUTBOX_PATH) else {
        return Vec::new();
    };
    String::from_utf8(bytes)
        .expect("text")
        .split_inclusive('\n')
        .map(|text| {
            let (n, entry) = line::decode(text).expect("a whole line");
            Line {
                n,
                kind: entry.kind,
                memo: entry.memo,
                size: entry.size,
                json: serde_json::from_str(&entry.json).expect("JSON"),
            }
        })
        .collect()
}

fn events(world: &World) -> Vec<Line> {
    lines(world)
        .into_iter()
        .filter(|l| l.kind != Kind::Audio)
        .collect()
}

fn audio(world: &World) -> Vec<Line> {
    lines(world)
        .into_iter()
        .filter(|l| l.kind == Kind::Audio)
        .collect()
}

fn state(world: &World) -> OutletState {
    OutletState::decode(&world.card().contents(STATE_PATH).expect("a state")).expect("a state")
}

/// The page's confirmation, then its post, and the device's answer.
fn send(world: &mut World, n: u32, lines: u32, audio: bool) -> WebReply {
    world.request(WebEvent::OutletExisting {
        ticket: Ticket::new(n),
        lines,
        audio,
    });
    world.run_for(ms(60_000));
    world
        .replies
        .items()
        .into_iter()
        .rev()
        .find(|(ticket, _)| *ticket == Ticket::new(n))
        .map(|(_, reply)| reply)
        .expect("an answer")
}

/// The sizes of the `Append`s the `app` sent while lines were being put in.
fn appends(world: &World) -> Vec<usize> {
    world
        .asked()
        .iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Outlet(OutletStore::Append { lines, .. })) => Some(lines.len()),
            _ => None,
        })
        .collect()
}

fn waiting_events(world: &World) -> usize {
    events(world).len()
}

// --- the counts and the lines -----------------------------------------------------------------

#[test]
fn the_counts_name_the_lines_that_follow_in_the_order_of_the_plan() {
    let mut world = device(card(5), &form());
    let view = world.app.outlet_existing();
    assert!(view.on && view.ready && !view.running);
    assert_eq!(
        view.counts,
        Counts {
            organised: 1,
            transcribed: 1,
            recorded: 3,
            tasks: 2,
            events: 1
        }
    );
    assert_eq!(waiting_events(&world), 0, "asking sends nothing");

    assert_eq!(
        send(&mut world, 1, view.counts.lines(), false),
        WebReply::Saved
    );
    let got = events(&world);
    assert_eq!(got.len(), view.counts.lines() as usize);
    let shape: Vec<(Kind, Option<u32>)> = got.iter().map(|l| (l.kind, l.memo)).collect();
    assert_eq!(
        shape,
        [
            (Kind::MemoOrganised, Some(1)),
            (Kind::MemoTranscribed, Some(2)),
            (Kind::MemoRecorded, Some(3)),
            (Kind::MemoRecorded, Some(4)),
            (Kind::MemoRecorded, Some(5)),
            (Kind::TaskChanged, None),
            (Kind::TaskChanged, None),
            (Kind::EventChanged, None),
        ],
        "memos oldest first, one event each, then the open tasks, then the events"
    );
    for line in &got[5..] {
        assert_eq!(line.json["op"], "snapshot");
    }
    assert!(audio(&world).is_empty(), "no audio unless ticked");
    assert!(!world.app.outlet_existing().running, "the run is over");
    // memo 2's transcript: its size from the card's file, the words as a reference
    assert_eq!(got[1].json["data"]["text_len"], 26);
    assert_eq!(got[1].json["data"]["text"]["$text"], 2);
}

#[test]
fn a_memo_outside_the_cached_rows_has_its_start_and_length_from_the_card() {
    let mut world = device(card(60), &form());
    let view = world.app.outlet_existing();
    assert_eq!(view.counts.recorded, 58);
    assert_eq!(
        send(&mut world, 1, view.counts.lines(), false),
        WebReply::Saved
    );
    let recorded: Vec<Line> = events(&world)
        .into_iter()
        .filter(|l| l.kind == Kind::MemoRecorded)
        .collect();
    assert_eq!(recorded.len(), 58);
    for line in &recorded {
        let memo = &line.json["data"];
        assert_eq!(memo["length_s"], 3, "memo {:?}: its length", line.memo);
    }
    // the oldest memos are far from the selection: the list holds no facts of them
    assert_eq!(recorded[0].memo, Some(3));
}

#[test]
fn a_kind_switched_off_is_neither_counted_nor_sent() {
    let off = OutletForm {
        switches: Switches::ALL
            .with(EventKind::MemoOrganised, false)
            .with(EventKind::EventChanged, false),
        ..form()
    };
    let mut world = device(card(5), &off);
    let view = world.app.outlet_existing();
    assert_eq!(
        view.counts,
        Counts {
            organised: 0,
            transcribed: 1,
            recorded: 3,
            tasks: 2,
            events: 0
        },
        "an organised memo whose kind is off sends nothing, not a smaller event"
    );
    assert_eq!(
        send(&mut world, 1, view.counts.lines(), false),
        WebReply::Saved
    );
    let got = events(&world);
    assert_eq!(got.len(), view.counts.lines() as usize);
    assert!(got
        .iter()
        .all(|l| !matches!(l.kind, Kind::MemoOrganised | Kind::EventChanged)));
}

#[test]
fn a_count_that_is_not_the_count_starts_nothing() {
    let mut world = device(card(5), &form());
    let lines = world.app.outlet_existing().counts.lines();
    assert_eq!(
        send(&mut world, 1, lines + 1, false),
        WebReply::ChangedSince
    );
    assert_eq!(
        send(&mut world, 2, lines - 1, false),
        WebReply::ChangedSince
    );
    assert_eq!(waiting_events(&world), 0);
    assert!(appends(&world).is_empty());
}

#[test]
fn it_cannot_start_with_the_outlet_off_or_before_the_agenda_is_loaded() {
    let mut off = form();
    off.on = false;
    let mut world = device(card(5), &off);
    assert!(!world.app.outlet_existing().ready);
    assert_eq!(send(&mut world, 1, 8, false), WebReply::Failed);
    assert!(world.card().contents(OUTBOX_PATH).is_none());
    assert!(world.card().contents(STATE_PATH).is_none());
}

// --- slices ----------------------------------------------------------------------------------

#[test]
fn the_lines_go_in_slices_of_fifty_one_append_each() {
    let mut world = device(card(120), &form());
    let view = world.app.outlet_existing();
    assert_eq!(
        view.counts.lines(),
        120 + 2 + 1,
        "memos, open tasks, events"
    );
    let before = appends(&world).len();
    assert_eq!(
        send(&mut world, 1, view.counts.lines(), false),
        WebReply::Saved
    );
    let sent: Vec<usize> = appends(&world)[before..].to_vec();
    assert_eq!(
        sent,
        [SLICE, SLICE, 120 - 2 * SLICE, 3],
        "three slices of memos, one of items"
    );
    assert_eq!(events(&world).len(), 123);
    let numbers: Vec<u32> = lines(&world).iter().map(|l| l.n).collect();
    assert!(numbers.windows(2).all(|w| w[1] == w[0] + 1), "in order");
}

#[test]
fn the_items_are_sliced_too() {
    // 130 open tasks and no memos
    let mut card = card_with(&[]);
    seed(
        &mut card,
        (1..=130)
            .map(|n| task_op(n, &format!("Task {n}"), None))
            .chain([
                event_op(1, "Standup", "2025-10-20", "10:00", 30),
                event_op(2, "Dentist", "2025-10-21", "11:00", 30),
            ]),
    );
    let mut world = device(card, &form());
    let view = world.app.outlet_existing();
    assert_eq!((view.counts.tasks, view.counts.events), (130, 2));
    let before = appends(&world).len();
    assert_eq!(
        send(&mut world, 1, view.counts.lines(), false),
        WebReply::Saved
    );
    assert_eq!(
        appends(&world)[before..],
        [SLICE, SLICE, 132 - 2 * SLICE],
        "tasks then events in one list of 50s"
    );
    let ops: Vec<Value> = events(&world)
        .iter()
        .map(|l| l.json["op"].clone())
        .collect();
    assert!(ops.iter().all(|op| op == "snapshot"));
}

// --- the audio box ---------------------------------------------------------------------------

#[test]
fn the_audio_is_sent_only_when_the_box_is_ticked() {
    let mut world = device(card(5), &audio_form());
    let view = world.app.outlet_existing();
    assert!(view.audio_on);
    let lines_named = view.counts.lines();
    assert_eq!(send(&mut world, 1, lines_named, false), WebReply::Saved);
    assert!(audio(&world).is_empty(), "the box was not ticked");

    // the same again with the box ticked: an entry for every memo, the file's size
    assert_eq!(send(&mut world, 2, lines_named, true), WebReply::Saved);
    let entries = audio(&world);
    assert_eq!(entries.len(), 5, "one for each memo");
    let size = 44 + recording_bytes(3) as u32;
    assert!(entries.iter().all(|e| e.size == size));
    assert_eq!(
        entries.iter().filter_map(|e| e.memo).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5]
    );
    // a memo whose event is memo.recorded has its entry tied to that line, the others name none
    let recorded: Vec<(u32, u32)> = lines(&world)
        .iter()
        .filter(|l| l.kind == Kind::MemoRecorded)
        .filter_map(|l| l.memo.map(|m| (m, l.n)))
        .collect();
    for (memo, n) in recorded.iter().rev().take(3) {
        let entry = entries.iter().find(|e| e.memo == Some(*memo)).unwrap();
        assert_eq!(entry.json, *n, "memo {memo} is tied to its memo.recorded");
    }
    for memo in [1, 2] {
        let entry = entries.iter().find(|e| e.memo == Some(memo)).unwrap();
        assert!(entry.json.is_null(), "memo {memo}: no memo.recorded line");
    }
}

#[test]
fn without_send_audio_the_box_cannot_send_audio() {
    let mut world = device(card(5), &form());
    let view = world.app.outlet_existing();
    assert!(!view.audio_on);
    assert_eq!(
        send(&mut world, 1, view.counts.lines(), true),
        WebReply::Saved
    );
    assert!(audio(&world).is_empty(), "never with the switch off");
}

#[test]
fn a_recording_over_the_limit_says_so_and_has_no_entry() {
    let long = nota_core::params::P_OUT_AUDIO_MAX.get() / 1000 + 2;
    let mut card = card_with(&[(1, recording_bytes(3)), (2, recording_bytes(long))]);
    seed(&mut card, [task_op(1, "Pay rent", None)]);
    let mut world = device(card, &audio_form());
    let view = world.app.outlet_existing();
    assert_eq!(
        send(&mut world, 1, view.counts.lines(), true),
        WebReply::Saved
    );
    let entries = audio(&world);
    assert_eq!(
        entries.iter().filter_map(|e| e.memo).collect::<Vec<_>>(),
        [1]
    );
    let long_memo = events(&world)
        .into_iter()
        .find(|l| l.kind == Kind::MemoRecorded && l.memo == Some(2))
        .unwrap();
    assert_eq!(long_memo.json["data"]["audio"], "too_long");
}

// --- the cap ---------------------------------------------------------------------------------

#[test]
fn over_the_cap_the_oldest_lines_go_into_a_gap() {
    let over = P_OUT_MAX.events + 100;
    let recordings: Vec<(u32, u64)> = (1..=over).map(|n| (n, 2)).collect();
    let mut world = device(card_with(&recordings), &form());
    let view = world.app.outlet_existing();
    assert_eq!(view.counts.recorded, over);
    assert_eq!(
        send(&mut world, 1, view.counts.lines(), false),
        WebReply::Saved
    );
    let sent = state(&world).sent;
    let kept: Vec<Line> = events(&world).into_iter().filter(|l| l.n > sent).collect();
    assert_eq!(kept.len(), P_OUT_MAX.events as usize);
    assert_eq!(world.app.outlet_waiting(), P_OUT_MAX.events);
    assert_eq!(kept[0].memo, Some(101), "the oldest hundred were dropped");
    let gap = state(&world).gap.expect("a gap is kept");
    assert_eq!(gap.dropped, Some(100));
    assert!(matches!(world.app.outlet_status().note, Note::Gap(_)));
}

// --- delivery --------------------------------------------------------------------------------

#[test]
fn the_lines_are_delivered_like_any_other_in_web_mode() {
    let mut world = device(card(5), &form());
    web_on_home(&mut world);
    let view = world.app.outlet_existing();
    assert_eq!(
        send(&mut world, 1, view.counts.lines(), false),
        WebReply::Saved
    );
    let got = kinds(&world);
    assert_eq!(got.len(), view.counts.lines() as usize);
    assert_eq!(got[0], (EventKind::MemoOrganised, None));
    assert_eq!(
        got.iter()
            .filter(|(kind, op)| *kind == EventKind::TaskChanged
                && *op == Some(Operation::Snapshot))
            .count(),
        2
    );
    assert_eq!(world.app.outlet_waiting(), 0, "all delivered");
}

#[test]
fn the_audio_of_existing_recordings_follows_the_events_whole() {
    let mut world = device(card(3), &audio_form());
    web_on_home(&mut world);
    let view = world.app.outlet_existing();
    assert_eq!(
        send(&mut world, 1, view.counts.lines(), true),
        WebReply::Saved
    );
    world.run_for(ms(120_000));
    let seen = world.outlet.audio();
    assert_eq!(
        seen.iter().map(|a| a.memo).collect::<Vec<_>>(),
        [id(1), id(2), id(3)]
    );
    let size = 44 + recording_bytes(3);
    assert!(seen.iter().all(|a| a.bytes == size && a.length_s == 3));
    assert!(
        seen[0].event.is_empty() && seen[1].event.is_empty(),
        "an organised or transcribed memo has no memo.recorded event to name"
    );
    assert_eq!(seen[2].event, world.outlet.event_ids()[2], "memo.recorded");
    assert_eq!(world.app.outlet_waiting(), 0);
}

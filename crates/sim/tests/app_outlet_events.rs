// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Events reach the outbox with their change, end to end in virtual time: the real `App`, the sim's
//! store on `nota_storage::outbox` and an in-memory card that can lose power at every write. A task
//! done, a transcript stored, a recording kept and a memo deleted each leave the change and its
//! event together or neither, whatever write the power dies at.

mod common;

use common::org::{
    agenda_of, project_op, record_and_organise, seed, sub_project_op, task_named, task_op,
    unstarted_org_device, MONDAY,
};
use common::{ask_delete, id, open_detail, queue_on, record, recording_bytes, short};
use nota_core::agenda::edit::Edit;
use nota_core::app::{Effect, StoreCmd};
use nota_core::organise::schema::{Round1, TaskDraft};
use nota_core::outlet::derive::Switches;
use nota_core::outlet::line::{self, Kind};
use nota_core::outlet::settings::{OutletForm, OutletUrl};
use nota_core::outlet::state::OutletState;
use nota_core::settings::SettingsChange;
use nota_core::web::{Ticket, WebEvent};
use nota_core::Button;
use nota_sim::model::draft;
use nota_sim::{card_with, ms, World};
use nota_storage::outbox::{OUTBOX_PATH, STATE_PATH};
use nota_storage::{agenda, Library, MemVfs, Persistence};
use serde_json::Value;

const URL: &str = "https://n8n.example.com/webhook/0123-secret-path";

fn form(transcripts: bool) -> OutletForm {
    OutletForm {
        on: true,
        url: Some(OutletUrl::parse(URL).unwrap()),
        switches: Switches::ALL,
        transcripts,
        audio: false,
        pull: true,
    }
}

/// A device with `card`, the outlet on (or off), `TRANSCRIBE` as asked and the home network in
/// reach when `net`; not started.
fn device(card: MemVfs, outlet: Option<OutletForm>, transcribe: bool, net: bool) -> World {
    let world = unstarted_org_device(card, MONDAY, false, net);
    let settings = world.settings.clone().with_transcribe(transcribe);
    if let Some(form) = &outlet {
        settings.with_outlet(form);
    }
    world
}

fn started(mut world: World) -> World {
    world.start();
    world.run_for(ms(2_000));
    world
}

/// Three recordings and an open task.
fn card() -> MemVfs {
    let mut card = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(&mut card, [task_op(1, "Call the dentist", None)]);
    card
}

/// The lines waiting in the outbox on `card`: number, kind, memo and the event.
fn lines(card: &MemVfs) -> Vec<(u32, Kind, Option<u32>, Value)> {
    let Some(bytes) = card.contents(OUTBOX_PATH) else {
        return Vec::new();
    };
    String::from_utf8(bytes)
        .expect("text")
        .split_inclusive('\n')
        .map(|text| {
            let (n, entry) = line::decode(text).expect("a whole line");
            (
                n,
                entry.kind,
                entry.memo,
                serde_json::from_str(&entry.json).expect("JSON"),
            )
        })
        .collect()
}

fn of_kind(card: &MemVfs, kind: Kind) -> Vec<(u32, Option<u32>, Value)> {
    lines(card)
        .into_iter()
        .filter(|(_, k, ..)| *k == kind)
        .map(|(n, _, memo, event)| (n, memo, event))
        .collect()
}

fn memo_lines(card: &MemVfs, kind: Kind, memo: u32) -> usize {
    of_kind(card, kind)
        .iter()
        .filter(|(_, m, _)| *m == Some(memo))
        .count()
}

fn state(card: &MemVfs) -> Option<OutletState> {
    let bytes = card.contents(STATE_PATH)?;
    Some(OutletState::decode(&bytes).expect("a state"))
}

fn edit(world: &mut World, n: u32, edit: Edit) {
    world.request(WebEvent::Edit {
        ticket: Ticket::new(n),
        edit: Box::new(edit),
    });
    world.run_for(ms(3_000));
}

fn done_edit(world: &World, title: &str, done: bool) -> Edit {
    let task = task_named(world, title).expect("the task");
    Edit::TaskDone {
        id: task.id,
        seen: task.changed,
        done,
    }
}

fn asked_outlet(world: &World) -> usize {
    world
        .asked()
        .iter()
        .filter(|e| matches!(e, Effect::Store(StoreCmd::Outlet(_))))
        .count()
}

// --- OUTLET off, turning it on --------------------------------------------------------------------

#[test]
fn with_the_outlet_off_nothing_is_derived_and_nothing_is_written() {
    let mut world = started(device(card(), None, false, false));
    let e = done_edit(&world, "Call the dentist", true);
    edit(&mut world, 1, e);
    record(&mut world, 3);
    world.run_for(ms(3_000));
    assert!(task_named(&world, "Call the dentist").unwrap().done);
    assert_eq!(asked_outlet(&world), 0, "no order to the store");
    assert!(world.card().contents(OUTBOX_PATH).is_none());
    assert!(world.card().contents(STATE_PATH).is_none());
}

#[test]
fn turning_the_outlet_on_sets_the_marks_to_now_and_sends_nothing_of_the_past() {
    let mut seeded = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(
        &mut seeded,
        [
            task_op(1, "Call the dentist", None),
            task_op(2, "Pay rent", None),
        ],
    );
    let mut world = started(device(seeded, None, false, false));
    let seq = world.app.agenda_seq();
    assert_eq!(seq, 2);
    world.request(WebEvent::Settings {
        ticket: Ticket::new(1),
        change: SettingsChange::Outlet(form(true)),
    });
    world.run_for(ms(3_000));
    let marks = state(world.card()).expect("the outbox now exists");
    assert_eq!(
        (marks.jseq, marks.rec),
        (2, 3),
        "now: the journal and the library"
    );
    assert!(lines(world.card()).is_empty(), "the past is not sent");

    // a change after it is
    let e = done_edit(&world, "Pay rent", true);
    edit(&mut world, 2, e);
    let events = of_kind(world.card(), Kind::TaskChanged);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].2["op"], "done");
    assert_eq!(state(world.card()).unwrap().jseq, 3);
}

#[test]
fn a_device_that_boots_with_the_outlet_on_and_no_outbox_starts_one_at_now() {
    let world = started(device(card(), Some(form(true)), false, false));
    let marks = state(world.card()).expect("started once the agenda was loaded");
    assert_eq!((marks.jseq, marks.rec), (1, 3));
    assert!(lines(world.card()).is_empty());
}

// --- the journal ----------------------------------------------------------------------------------

#[test]
fn a_task_done_reaches_the_outbox_with_its_record() {
    let mut world = started(device(card(), Some(form(true)), false, false));
    let e = done_edit(&world, "Call the dentist", true);
    edit(&mut world, 1, e);
    let events = of_kind(world.card(), Kind::TaskChanged);
    assert_eq!(events.len(), 1);
    let (n, memo, event) = &events[0];
    assert_eq!((*n, *memo), (1, None));
    assert_eq!(event["kind"], "task.changed");
    assert_eq!(event["op"], "done");
    assert_eq!(event["source"], "page", "the page made the record");
    assert_eq!(event["id"], "", "the body builder gives the id");
    assert_eq!(event["data"]["title"], "Call the dentist");
    assert_eq!(state(world.card()).unwrap().jseq, 2, "the record's mark");
    // the second change comes after the first
    let e = done_edit(&world, "Call the dentist", false);
    edit(&mut world, 2, e);
    let ops: Vec<_> = of_kind(world.card(), Kind::TaskChanged)
        .iter()
        .map(|(_, _, e)| e["op"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ops, ["done", "reopened"]);
}

#[test]
fn a_deleted_task_is_reported_with_the_row_it_had() {
    let mut world = started(device(card(), Some(form(true)), false, false));
    let task = task_named(&world, "Call the dentist").unwrap();
    let delete = Edit::TaskDelete {
        id: task.id,
        seen: task.changed,
    };
    edit(&mut world, 1, delete);
    let events = of_kind(world.card(), Kind::TaskChanged);
    assert_eq!(events[0].2["op"], "deleted");
    assert_eq!(events[0].2["data"]["title"], "Call the dentist");
}

#[test]
fn a_switched_off_kind_gives_no_line_but_the_mark_still_moves() {
    let mut off = form(true);
    off.switches = Switches::ALL.with(nota_core::outlet::wire::EventKind::TaskChanged, false);
    let mut world = started(device(card(), Some(off), false, false));
    let e = done_edit(&world, "Call the dentist", true);
    edit(&mut world, 1, e);
    assert!(lines(world.card()).is_empty());
    // the next record with a line carries the mark; the journal is not held back from compaction
    assert!(world.app.agenda_seq() == 2);
}

// --- recordings -----------------------------------------------------------------------------------

#[test]
fn a_recording_kept_is_reported_with_rec() {
    let mut world = started(device(card(), Some(form(true)), false, false));
    record(&mut world, 3);
    world.run_for(ms(3_000));
    let recorded = of_kind(world.card(), Kind::MemoRecorded);
    assert_eq!(recorded.len(), 1);
    let (_, memo, event) = &recorded[0];
    assert_eq!(*memo, Some(4));
    assert_eq!(event["source"], "device");
    assert_eq!(event["data"]["id"], 4);
    assert_eq!(event["data"]["file"], "R0000004");
    assert_eq!(event["data"]["length_s"], 3);
    assert_eq!(state(world.card()).unwrap().rec, 4);
}

#[test]
fn a_deleted_memo_withdraws_its_lines_and_reports_the_delete() {
    let mut world = started(device(card(), Some(form(true)), false, false));
    record(&mut world, 3);
    world.run_for(ms(2_000));
    assert_eq!(memo_lines(world.card(), Kind::MemoRecorded, 4), 1);
    delete_selected(&mut world);
    assert!(world
        .card()
        .contents(nota_core::card_path!("R0000004.WAV"))
        .is_none());
    assert_eq!(
        memo_lines(world.card(), Kind::MemoRecorded, 4),
        0,
        "never sent after the delete"
    );
    let deleted = of_kind(world.card(), Kind::MemoDeleted);
    assert_eq!(deleted.len(), 1);
    assert_eq!(deleted[0].2["data"]["id"], 4);
    assert_eq!(deleted[0].2["source"], "device");
    assert_eq!(
        state(world.card()).unwrap().rec,
        3,
        "the next recording is 4 again"
    );
}

fn delete_selected(world: &mut World) {
    open_detail(world);
    ask_delete(world);
    short(world, Button::A);
    world.run_for(ms(2_000));
}

// --- transcripts ----------------------------------------------------------------------------------

fn queued_memo() -> MemVfs {
    let mut card = card_with(&[(1, recording_bytes(5))]);
    queue_on(&mut card, &[1]);
    card
}

#[test]
fn a_transcript_is_reported_with_a_reference_to_its_words_and_its_length() {
    let mut world = started(device(queued_memo(), Some(form(true)), true, true));
    world.run_for(ms(60_000));
    assert_eq!(
        common::transcript_of(&world, 1).as_deref(),
        Some("Transcript of memo 1.")
    );
    let events = of_kind(world.card(), Kind::MemoTranscribed);
    assert_eq!(events.len(), 1);
    let data = &events[0].2["data"];
    assert_eq!(data["states"]["transcribe"], "done");
    assert_eq!(data["text_len"], 21);
    assert_eq!(
        data["text"],
        serde_json::json!({"$text": 1, "len": 21}),
        "the words are filled in when the body is built"
    );
}

#[test]
fn without_transcripts_the_event_has_only_the_length() {
    let mut world = started(device(queued_memo(), Some(form(false)), true, true));
    world.run_for(ms(60_000));
    let events = of_kind(world.card(), Kind::MemoTranscribed);
    assert_eq!(events.len(), 1);
    let data = events[0].2["data"].as_object().unwrap();
    assert_eq!(data["text_len"], 21, "the size, not the words");
    assert!(!data.contains_key("text"));
}

// --- sub-projects -----------------------------------------------------------------------------------

/// A memo for Alpha files its task into Alpha, and the task's event names the project and, beside it,
/// Alpha's parent; a task of a top-level project has no `project_parent` key at all.
#[test]
fn the_event_of_a_task_in_a_sub_project_names_the_parent() {
    let mut card = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(
        &mut card,
        [
            project_op(2, "Work"),
            sub_project_op(3, "Alpha", 2),
            task_op(1, "Call the dentist", None),
        ],
    );
    let world = device(card, Some(form(false)), true, true);
    world.settings.clone().with_organise(true);
    let mut world = started(world);
    let said_project = TaskDraft {
        project: Some("Work › Alpha".into()),
        ..draft::task("Write the spec")
    };
    world.model.script(
        id(4),
        1,
        [Round1 {
            projects: vec!["Work › Alpha".into()],
            tasks: vec![said_project],
            ..draft::round1("The spec")
        }],
    );
    record_and_organise(&mut world, 4, "Write the spec for Alpha at work");
    let task = task_named(&world, "Write the spec").expect("the task is kept");
    assert_eq!(
        Some(task.body.project),
        agenda_of(&world).project_by_name("Alpha")
    );
    let made = of_kind(world.card(), Kind::TaskChanged)
        .into_iter()
        .map(|(_, _, event)| event["data"].clone())
        .find(|data| data["title"] == "Write the spec")
        .expect("the task's event");
    assert_eq!(made["project"], "Alpha");
    assert_eq!(made["project_parent"], "Work");
    let e = done_edit(&world, "Call the dentist", true);
    edit(&mut world, 1, e);
    let plain = of_kind(world.card(), Kind::TaskChanged)
        .into_iter()
        .map(|(_, _, event)| event["data"].clone())
        .find(|data| data["title"] == "Call the dentist")
        .expect("the dentist task's event");
    assert!(plain.as_object().unwrap().get("project_parent").is_none());
}

// --- a power cut at every write -----------------------------------------------------------

/// The write the power dies at, and whether that write is torn.
type Cut = (usize, bool);

fn arm(world: &World, (cut, torn): Cut) {
    world.card().cut_power_after(cut, torn);
}

/// Runs `act` on a fresh world, which arms the card to die after `cut` more writes, for every `cut`
/// until `act` runs to its end, and hands `check` the device that boots from what the card kept.
fn sweep(
    name: &str,
    setup: impl Fn() -> World,
    act: impl Fn(&mut World, Cut),
    check: impl Fn(&World, &str),
) {
    let mut cuts = 0;
    for torn in [false, true] {
        for cut in 0.. {
            assert!(cut < 400, "{name}: never finished");
            let mut world = setup();
            act(&mut world, (cut, torn));
            let finished = !world.card().is_dead();
            for keep in [Persistence::Synced, Persistence::Written] {
                let mut back = world.reboot(keep);
                back.start();
                back.run_for(ms(3_000));
                check(&back, &format!("{name}: cut {cut}, torn {torn}, {keep:?}"));
                cuts += 1;
            }
            if finished {
                break;
            }
        }
    }
    eprintln!("{name}: {cuts} reboots");
}

fn usable(card: &MemVfs) -> Vec<u32> {
    let mut lib = Library::new(card.clone());
    lib.scan().expect("a scan");
    lib.ids().iter().map(|i| i.number()).collect()
}

#[test]
fn a_task_done_and_its_event_exist_together_or_not_at_all() {
    sweep(
        "task done",
        || started(device(card(), Some(form(true)), false, false)),
        |world, cut| {
            arm(world, cut);
            let e = done_edit(world, "Call the dentist", true);
            edit(world, 1, e);
        },
        |back, at| {
            let card = back.card();
            let folded = agenda::load_folded(&mut card.clone()).unwrap().0.agenda;
            let done = folded.tasks().any(|t| t.done);
            let events = of_kind(card, Kind::TaskChanged);
            assert_eq!(events.len(), usize::from(done), "{at}");
            if done {
                assert_eq!(events[0].2["op"], "done", "{at}");
            }
        },
    );
}

#[test]
fn a_deleted_task_keeps_its_row_through_the_replay() {
    sweep(
        "task deleted",
        || started(device(card(), Some(form(true)), false, false)),
        |world, cut| {
            arm(world, cut);
            let task = task_named(world, "Call the dentist").unwrap();
            let delete = Edit::TaskDelete {
                id: task.id,
                seen: task.changed,
            };
            edit(world, 1, delete);
        },
        |back, at| {
            let card = back.card();
            let folded = agenda::load_folded(&mut card.clone()).unwrap().0.agenda;
            let gone = folded.tasks().next().is_none();
            let events = of_kind(card, Kind::TaskChanged);
            assert_eq!(events.len(), usize::from(gone), "{at}");
            if gone {
                assert_eq!(events[0].2["op"], "deleted", "{at}");
                assert_eq!(
                    events[0].2["data"]["title"], "Call the dentist",
                    "{at}: the replay read the row before it was applied"
                );
            }
        },
    );
}

#[test]
fn a_transcript_stored_and_its_event_exist_together_or_not_at_all() {
    sweep(
        "transcript",
        || device(queued_memo(), Some(form(true)), true, true),
        |world, cut| {
            arm(world, cut);
            world.start();
            world.run_for(ms(60_000));
        },
        |back, at| {
            let card = back.card();
            let stored = card
                .contents(nota_core::card_path!("R0000001.TXT"))
                .is_some();
            assert_eq!(
                memo_lines(card, Kind::MemoTranscribed, 1),
                usize::from(stored),
                "{at}"
            );
        },
    );
}

#[test]
fn a_recording_kept_and_its_event_exist_together_or_not_at_all() {
    sweep(
        "recording",
        || started(device(card(), Some(form(true)), false, false)),
        |world, cut| {
            common::start_recording(world);
            world.run_for(ms(3_000));
            arm(world, cut);
            common::stop_recording(world);
            world.run_for(ms(2_000));
        },
        |back, at| {
            let card = back.card();
            let kept = usable(card).contains(&4);
            assert_eq!(
                memo_lines(card, Kind::MemoRecorded, 4),
                usize::from(kept),
                "{at}"
            );
        },
    );
}

#[test]
fn a_memo_deleted_and_its_event_exist_together_or_not_at_all() {
    sweep(
        "memo deleted",
        || {
            let mut world = started(device(card(), Some(form(true)), false, false));
            record(&mut world, 3);
            world.run_for(ms(2_000));
            world
        },
        |world, cut| {
            arm(world, cut);
            delete_selected(world);
        },
        |back, at| {
            let card = back.card();
            let gone = !usable(card).contains(&4);
            assert_eq!(
                memo_lines(card, Kind::MemoDeleted, 4),
                usize::from(gone),
                "{at}"
            );
            assert_eq!(
                memo_lines(card, Kind::MemoRecorded, 4),
                usize::from(!gone),
                "{at}: withdrawn with the delete"
            );
        },
    );
}

#[test]
fn nothing_here_asks_for_a_wake_or_a_timer() {
    let mut world = started(device(card(), Some(form(true)), false, false));
    let e = done_edit(&world, "Call the dentist", true);
    edit(&mut world, 1, e);
    world.run_for(ms(10_000));
    assert!(world.alarm.is_none(), "no alarm for the outlet");
    assert!(agenda_of(&world).tasks().any(|t| t.done));
}

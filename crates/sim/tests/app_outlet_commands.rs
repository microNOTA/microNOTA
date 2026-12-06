// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The commands of a pull applied and reported, end to end in virtual time: the real `App`, the
//! sim's store on `nota_storage::outbox`, an in-memory card that can lose power at every write and
//! the fake n8n answering a delivery with a batch. A session pulls (the delivery carries the pull);
//! the commands are applied once the answer is in; their `command.result` line and the events they
//! made are in the next session's delivery.

mod common;

use common::org::{agenda_of, seed, task_named, task_op, tasks_named};
use common::outlet::{deliveries, form, outlet_device_with, started};
use common::{record, starts, toast_frames};
use nota_core::agenda::journal::Op;
use nota_core::outlet::line::{self, Kind};
use nota_core::outlet::state::{CmdMark, OutletState};
use nota_core::outlet::wire::{
    CommandBatch, CommandOutcome, CommandResult, CommandResults, Operation, Outgoing, RefusalClass,
    Source,
};
use nota_core::params::{K_TEXT_MAX, P_PULL_MAX, P_TX_JOIN_COOLDOWN};
use nota_core::view::ToastKind;
use nota_sim::{card_with, home, ms, OutletSaid, Slot, World};
use nota_storage::agenda::JOURNAL_PATH;
use nota_storage::outbox::{OUTBOX_PATH, STATE_PATH};
use nota_storage::{MemVfs, Persistence};
use serde_json::{json, Value};

/// An open task `title` that carries the external reference `reference`.
fn referenced(n: u32, title: &str, reference: &str) -> Op {
    let Op::TaskSet { mut task } = task_op(n, title, None) else {
        panic!("a task op");
    };
    task.remote_id = reference.to_owned();
    Op::TaskSet { task }
}

fn card(ops: impl IntoIterator<Item = Op>) -> MemVfs {
    let mut card = card_with(&[]);
    seed(&mut card, ops);
    card
}

/// The outlet on with the pull switch, no transcription, no organising.
fn pulling(card: MemVfs) -> World {
    let mut on = form();
    on.pull = true;
    started(outlet_device_with(card, false, false, &on))
}

fn batch(id: &str, items: Value) -> CommandBatch {
    serde_json::from_value(json!({ "batch": id, "items": items })).expect("a batch")
}

/// A session that pulls: the first delivery is answered with `batch`.
fn pull_session(world: &mut World, batch: CommandBatch) {
    world
        .outlet
        .script(Slot::Delivery, [OutletSaid::Commands(batch)]);
    record(world, 3);
    world.run_for(ms(120_000));
}

/// The next session (the join cooldown, another recording): it delivers what the commands left.
fn next_session(world: &mut World) {
    world.run_for(P_TX_JOIN_COOLDOWN);
    record(world, 3);
    world.run_for(ms(120_000));
}

/// The `command.result` records of the deliveries, in the order sent.
fn results_sent(world: &World) -> Vec<CommandResults> {
    deliveries(world)
        .into_iter()
        .flat_map(|seen| seen.envelope.iter().flat_map(|e| e.events.iter()))
        .filter_map(|o| match o {
            Outgoing::Results(r) => Some(r.clone()),
            _ => None,
        })
        .collect()
}

/// The results as JSON text (the types print no word in a failure).
fn plain(results: &[CommandResult]) -> Vec<String> {
    results
        .iter()
        .map(|r| serde_json::to_string(r).unwrap())
        .collect()
}

fn word(cmd: &str, outcome: CommandOutcome, class: Option<RefusalClass>) -> CommandResult {
    CommandResult {
        cmd: cmd.to_owned(),
        outcome,
        class,
    }
}

/// The `task.changed` and `event.changed` events of the deliveries: operation, source, command.
fn item_events(world: &World) -> Vec<(Operation, Source, Option<String>)> {
    deliveries(world)
        .into_iter()
        .flat_map(|seen| seen.envelope.iter().flat_map(|e| e.events.iter()))
        .filter_map(|o| match o {
            Outgoing::Event(e) if e.op.is_some() => {
                Some((e.op.unwrap(), e.source, e.command.clone()))
            }
            _ => None,
        })
        .collect()
}

fn state(world: &World) -> OutletState {
    let bytes = world.card().contents(STATE_PATH).expect("a state file");
    OutletState::decode(&bytes).expect("a state")
}

/// The journal's records as JSON, a torn tail skipped.
fn journal(card: &MemVfs) -> Vec<Value> {
    let Some(bytes) = card.contents(JOURNAL_PATH) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(|text| serde_json::from_str(text.rsplit_once(' ')?.0).ok())
        .collect()
}

/// The records a command made, by the command's id.
fn made_by(card: &MemVfs, cmd: &str) -> Vec<Value> {
    journal(card)
        .into_iter()
        .filter(|r| r["cmd"] == cmd)
        .collect()
}

/// The `command.result` lines waiting in the outbox on the card.
fn waiting_results(card: &MemVfs) -> Vec<CommandResults> {
    let Some(bytes) = card.contents(OUTBOX_PATH) else {
        return Vec::new();
    };
    String::from_utf8(bytes)
        .expect("text")
        .split_inclusive('\n')
        .filter_map(|text| line::decode(text).ok())
        .filter(|(_, entry)| entry.kind == Kind::CommandResult)
        .map(|(_, entry)| serde_json::from_str(&entry.json).expect("results"))
        .collect()
}

#[test]
fn a_done_command_by_reference_finishes_the_task_and_is_reported() {
    let mut world = pulling(card([
        referenced(1, "Call Anna", "vk:42"),
        task_op(2, "Water the plants", None),
    ]));
    pull_session(
        &mut world,
        batch(
            "b-7",
            json!([{ "op": "done", "item": "task", "target": { "ref": "vk:42" } }]),
        ),
    );
    assert!(task_named(&world, "Call Anna").unwrap().done, "on Tasks");
    assert!(!task_named(&world, "Water the plants").unwrap().done);

    // the record names its source and the command
    let made = made_by(world.card(), "b-7/0");
    assert_eq!(made.len(), 1);
    assert_eq!(made[0]["src"], "outlet");

    // STATE: the batch is done, the mark forgotten, the result waits at the head
    let kept = state(&world);
    assert_eq!(kept.pull_after(), Some("b-7"));
    assert!(kept.cmd.is_none());
    assert_eq!(waiting_results(world.card()).len(), 1);
    assert_eq!(
        starts(&world),
        1,
        "the commands made no session of their own"
    );

    // the next delivery: the result first, then the event with source outlet and the command
    next_session(&mut world);
    assert_eq!(
        results_sent(&world),
        [CommandResults::new(
            "b-7",
            vec![word("b-7/0", CommandOutcome::Applied, None)]
        )]
    );
    let events = item_events(&world);
    assert!(
        events.contains(&(Operation::Done, Source::Outlet, Some("b-7/0".to_owned()))),
        "{events:?}"
    );
    let second = deliveries(&world).pop().expect("a delivery");
    assert_eq!(second.pull_after(), Some("b-7"));
    let order: Vec<bool> = second
        .envelope
        .iter()
        .flat_map(|e| e.events.iter())
        .map(|o| matches!(o, Outgoing::Results(_)))
        .collect();
    assert_eq!(order.first(), Some(&true), "before any event");
    assert_eq!(world.app.outlet_waiting(), 0);
}

#[test]
fn a_create_sets_the_reference_and_a_second_create_with_it_changes_nothing() {
    let mut world = pulling(card([]));
    let create = json!([{
        "op": "create", "item": "task", "ref": "vk:9",
        "fields": { "title": "Book the dentist" }
    }]);
    pull_session(&mut world, batch("b-1", create.clone()));
    let made = tasks_named(&world, "Book the dentist");
    assert_eq!(made.len(), 1);
    assert_eq!(agenda_of(&world).text(made[0].remote_id), "vk:9");
    assert_eq!(made_by(world.card(), "b-1/0").len(), 1);

    world.run_for(P_TX_JOIN_COOLDOWN);
    pull_session(&mut world, batch("b-2", create));
    assert_eq!(tasks_named(&world, "Book the dentist").len(), 1);
    assert!(made_by(world.card(), "b-2/0").is_empty(), "no second task");
    let waiting = waiting_results(world.card());
    assert_eq!(
        waiting.last().map(|r| r.results.clone()),
        Some(vec![word("b-2/0", CommandOutcome::Unchanged, None)])
    );
}

#[test]
fn a_stale_command_changes_nothing_and_the_devices_version_is_sent_again() {
    let mut world = pulling(card([referenced(1, "Call Anna", "vk:42")]));
    let before = task_named(&world, "Call Anna").unwrap().changed;
    pull_session(
        &mut world,
        batch(
            "b-3",
            json!([{
                "op": "change", "item": "task", "target": { "id": 1 },
                "seen": "2025-09-01T00:00:00Z", "fields": { "title": "Phone Anna" }
            }]),
        ),
    );
    let task = task_named(&world, "Call Anna").expect("the title stayed");
    assert_eq!(task.changed, before, "nothing changed");
    assert!(task_named(&world, "Phone Anna").is_none());
    assert!(made_by(world.card(), "b-3/0").is_empty());
    assert!(
        world
            .card()
            .contents(OUTBOX_PATH)
            .is_some_and(|b| !b.is_empty()),
        "the answer waits in the outbox"
    );

    next_session(&mut world);
    assert_eq!(
        results_sent(&world),
        [CommandResults::new(
            "b-3",
            vec![word("b-3/0", CommandOutcome::Stale, None)]
        )]
    );
    let events = item_events(&world);
    assert!(
        events.contains(&(
            Operation::Snapshot,
            Source::Outlet,
            Some("b-3/0".to_owned())
        )),
        "the item as the device has it: {events:?}"
    );
    assert!(
        !events.iter().any(|(op, ..)| *op == Operation::Changed),
        "no change was made"
    );
    let data = deliveries(&world)
        .into_iter()
        .find(|s| s.contains("Call Anna") && s.contains("snapshot"))
        .is_some();
    assert!(data, "the snapshot holds the device's title");
}

// --- the other outcomes, in order --------------------------------------------------------------------

#[test]
fn every_outcome_is_reported_in_the_order_of_the_commands() {
    let long = "x".repeat(K_TEXT_MAX + 1);
    let mut world = pulling(card([
        referenced(1, "Call Anna", "vk:42"),
        referenced(2, "Twin one", "dup"),
        referenced(3, "Twin two", "dup"),
        task_op(4, "Same title", None),
    ]));
    pull_session(
        &mut world,
        batch(
            "b-5",
            json!([
                { "op": "done", "item": "task", "target": { "ref": "vk:42" } },
                { "op": "done", "item": "task", "target": { "ref": "nobody" } },
                { "op": "done", "item": "task", "target": { "ref": "dup" } },
                { "op": "change", "item": "task", "target": { "id": 4 }, "fields": { "title": long } },
                { "op": "change", "item": "task", "target": { "id": 4 }, "fields": { "title": "Same title" } },
                { "op": "change", "item": "task", "target": { "id": 4 }, "fields": { "place": "Rome" } },
                null,
                { "op": "create", "item": "event", "fields": { "title": "Standup" } }
            ]),
        ),
    );
    next_session(&mut world);
    let sent = results_sent(&world);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        plain(&sent[0].results),
        plain(&[
            word("b-5/0", CommandOutcome::Applied, None),
            word(
                "b-5/1",
                CommandOutcome::Refused,
                Some(RefusalClass::Unknown)
            ),
            word(
                "b-5/2",
                CommandOutcome::Refused,
                Some(RefusalClass::Ambiguous)
            ),
            word("b-5/3", CommandOutcome::Refused, Some(RefusalClass::Limit)),
            word("b-5/4", CommandOutcome::Unchanged, None),
            word(
                "b-5/5",
                CommandOutcome::Refused,
                Some(RefusalClass::Malformed)
            ),
            word(
                "b-5/6",
                CommandOutcome::Refused,
                Some(RefusalClass::Malformed)
            ),
            word("b-5/7", CommandOutcome::Applied, None),
        ])
    );
    assert!(common::org::event_named(&world, "Standup").is_some());
    assert_eq!(
        pulled_toasts(&world),
        [2],
        "two of the eight changed something"
    );
    assert_eq!(
        made_by(world.card(), "b-5/3").len() + made_by(world.card(), "b-5/4").len(),
        0,
        "a refused or unchanged command writes no record"
    );
}

#[test]
fn a_delete_command_removes_the_item_and_its_event_names_the_command() {
    let mut world = pulling(card([referenced(1, "Call Anna", "vk:42")]));
    pull_session(
        &mut world,
        batch(
            "b-6",
            json!([{ "op": "delete", "item": "task", "target": { "ref": "vk:42" } }]),
        ),
    );
    assert!(task_named(&world, "Call Anna").is_none());
    next_session(&mut world);
    assert!(item_events(&world).contains(&(
        Operation::Deleted,
        Source::Outlet,
        Some("b-6/0".to_owned())
    )));
    assert_eq!(made_by(world.card(), "b-6/0")[0]["src"], "outlet");
}

// --- a batch beyond P_PULL_MAX is not done -------------------------------------------------------------

#[test]
fn a_batch_beyond_the_cap_is_reported_but_not_marked_done() {
    let mut world = pulling(card([]));
    let items: Vec<Value> = (0..=P_PULL_MAX)
        .map(|n| {
            json!({ "op": "create", "item": "task", "fields": { "title": format!("Task {n}") } })
        })
        .collect();
    pull_session(&mut world, batch("b-8", Value::Array(items)));
    let kept = state(&world);
    assert_eq!(kept.pull_after(), None, "not done");
    let waiting = waiting_results(world.card());
    assert_eq!(waiting.len(), 1);
    assert_eq!(
        waiting[0].results.len(),
        P_PULL_MAX as usize,
        "the rest wait"
    );
    assert_eq!(
        agenda_of(&world).tasks().count(),
        P_PULL_MAX as usize,
        "only the first {P_PULL_MAX} were applied"
    );
}

// --- the toast -------------------------------------------------------------

/// The counts of the pull's toasts the screen showed, in order.
fn pulled_toasts(world: &World) -> Vec<u32> {
    toast_frames(world)
        .into_iter()
        .filter_map(|kind| match kind {
            ToastKind::Pulled(n) => Some(n),
            _ => None,
        })
        .collect()
}

#[test]
fn one_toast_names_the_count_of_the_changes_with_the_screen_on() {
    let mut world = pulling(card([
        referenced(1, "Call Anna", "vk:42"),
        referenced(2, "Water the plants", "vk:43"),
    ]));
    pull_session(
        &mut world,
        batch(
            "b-11",
            json!([
                { "op": "done", "item": "task", "target": { "ref": "vk:42" } },
                { "op": "done", "item": "task", "target": { "ref": "vk:43" } },
                { "op": "create", "item": "task", "fields": { "title": "Book flights" } }
            ]),
        ),
    );
    assert_eq!(pulled_toasts(&world), [3]);
    assert_eq!(world.alarm, None, "no wake is made for it");
}

#[test]
fn a_pull_that_changed_nothing_shows_no_toast() {
    let mut world = pulling(card([referenced(1, "Call Anna", "vk:42")]));
    pull_session(
        &mut world,
        batch(
            "b-12",
            json!([
                { "op": "done", "item": "task", "target": { "ref": "nobody" } },
                { "op": "change", "item": "task", "target": { "id": 1 }, "fields": { "title": "Call Anna" } },
                null
            ]),
        ),
    );
    assert_eq!(
        state(&world).pull_after(),
        Some("b-12"),
        "the batch was handled"
    );
    assert_eq!(pulled_toasts(&world), Vec::<u32>::new());
}

#[test]
fn the_toast_is_gone_when_its_time_has_passed() {
    let mut world = pulling(card([referenced(1, "Call Anna", "vk:42")]));
    pull_session(
        &mut world,
        batch(
            "b-13",
            json!([{ "op": "done", "item": "task", "target": { "ref": "vk:42" } }]),
        ),
    );
    assert_eq!(pulled_toasts(&world), [1]);
    assert!(world.app.toast().is_none(), "P_TOAST passed");
}

// --- a power cut between two commands ------------------------------------------------------------------

fn three_tasks() -> MemVfs {
    card([
        referenced(1, "One", "r:1"),
        referenced(2, "Two", "r:2"),
        referenced(3, "Three", "r:3"),
    ])
}

fn three_commands() -> CommandBatch {
    batch(
        "b-10",
        json!([
            { "op": "done", "item": "task", "target": { "ref": "r:1" } },
            { "op": "done", "item": "task", "target": { "ref": "r:2" } },
            { "op": "done", "item": "task", "target": { "ref": "r:3" } }
        ]),
    )
}

/// The first session up to the pull's request: the card dies after `cut` more writes.
fn first_session(cut: usize, torn: bool) -> World {
    let mut world = pulling(three_tasks());
    world
        .outlet
        .script(Slot::Delivery, [OutletSaid::Commands(three_commands())]);
    record(&mut world, 3);
    for _ in 0..2_000 {
        if !world.outlet.requests().is_empty() {
            break;
        }
        world.run_for(ms(500));
    }
    world.card().cut_power_after(cut, torn);
    world.run_for(ms(120_000));
    world
}

#[test]
fn a_power_cut_between_two_commands_resumes_without_applying_twice() {
    let mut cuts = 0;
    let mut resumed = 0;
    for torn in [false, true] {
        for cut in 0.. {
            assert!(cut < 400, "never finished");
            let world = first_session(cut, torn);
            let finished = !world.card().is_dead();
            for keep in [Persistence::Synced, Persistence::Written] {
                let mut back = world.reboot(keep);
                let mark = back
                    .card()
                    .contents(STATE_PATH)
                    .and_then(|b| OutletState::decode(&b).ok())
                    .and_then(|s| s.cmd);
                back.net.in_range = vec![home()];
                back.start();
                back.run_for(ms(2_000));
                back.outlet
                    .script(Slot::Delivery, [OutletSaid::Commands(three_commands())]);
                record(&mut back, 3);
                back.run_for(ms(120_000));
                let at = format!("cut {cut}, torn {torn}, {keep:?}");

                for (i, title) in ["One", "Two", "Three"].into_iter().enumerate() {
                    let cmd = format!("b-10/{i}");
                    assert!(made_by(back.card(), &cmd).len() <= 1, "{at}: {cmd} twice");
                    assert!(task_named(&back, title).unwrap().done, "{at}: {title}");
                }
                let mut all = results_sent(&back);
                all.extend(waiting_results(back.card()));
                let last = all.pop().expect("a result record");
                assert_eq!(last.batch, "b-10", "{at}");
                assert_eq!(last.results.len(), 3, "{at}");
                for (i, result) in last.results.iter().enumerate() {
                    assert!(
                        matches!(
                            result.outcome,
                            CommandOutcome::Applied | CommandOutcome::Unchanged
                        ),
                        "{at}: {result:?}"
                    );
                    let covered = mark.as_ref().is_some_and(|m: &CmdMark| {
                        m.batch == "b-10" && u32::try_from(i).unwrap() <= m.i
                    });
                    if covered {
                        assert_eq!(result.outcome, CommandOutcome::Applied, "{at}: resumed");
                        resumed += 1;
                    }
                }
                assert_eq!(state(&back).pull_after(), Some("b-10"), "{at}");
                let covered = mark
                    .as_ref()
                    .map_or(0, |m| if m.batch == "b-10" { m.i + 1 } else { 0 });
                let toasts = pulled_toasts(&back);
                assert!(toasts.len() <= 1, "{at}: one toast");
                assert!(
                    toasts.iter().all(|&n| n + covered <= 3),
                    "{at}: the resumed commands are not counted: {toasts:?}"
                );
                if covered == 3 {
                    assert!(toasts.is_empty(), "{at}: nothing applied this time");
                }
                cuts += 1;
            }
            if finished {
                break;
            }
        }
    }
    assert!(resumed > 0, "no cut left a mark to resume from");
    eprintln!("{cuts} reboots, {resumed} resumed commands");
}

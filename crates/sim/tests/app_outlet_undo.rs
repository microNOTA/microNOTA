// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The undo of command changes, end to end in virtual time: the real `App`, the sim's store on
//! `nota_storage::outbox`, an in-memory card that can lose power at every write and the fake n8n
//! answering a delivery with a batch. The page's Undo is the `WebEvent::OutletUndo` the firmware's
//! backend sends.

mod common;

use common::org::{agenda_of, seed, task_named, task_op, tasks_named};
use common::outlet::{form, outlet_device_with, started};
use common::{record, starts};
use nota_core::agenda::edit::{Edit, TaskForm};
use nota_core::agenda::journal::Op;
use nota_core::outlet::undo::{Head, Item, What};
use nota_core::outlet::wire::CommandBatch;
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_sim::{card_with, home, ms, OutletSaid, Slot, World};
use nota_storage::agenda::JOURNAL_PATH;
use nota_storage::outbox::undo::{self, UNDO_PATH};
use nota_storage::{MemVfs, Persistence};
use serde_json::{json, Value};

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

fn pulling(card: MemVfs) -> World {
    let mut on = form();
    on.pull = true;
    started(outlet_device_with(card, false, false, &on))
}

fn batch(id: &str, items: Value) -> CommandBatch {
    serde_json::from_value(json!({ "batch": id, "items": items })).expect("a batch")
}

fn pull_session(world: &mut World, batch: CommandBatch) {
    world
        .outlet
        .script(Slot::Delivery, [OutletSaid::Commands(batch)]);
    record(world, 3);
    world.run_for(ms(120_000));
}

/// Two tasks the commands change, one they finish, one they make.
fn card_and_batch() -> (MemVfs, CommandBatch) {
    let card = card([
        referenced(1, "Call Anna", "vk:42"),
        task_op(2, "Water the plants", None),
    ]);
    let commands = batch(
        "b-1",
        json!([
            { "op": "done", "item": "task", "target": { "ref": "vk:42" } },
            { "op": "change", "item": "task", "target": { "id": 2 }, "fields": { "title": "Water the garden" } },
            { "op": "create", "item": "task", "ref": "vk:9", "fields": { "title": "Book the dentist" } }
        ]),
    );
    (card, commands)
}

fn applied() -> World {
    let (card, commands) = card_and_batch();
    let mut world = pulling(card);
    pull_session(&mut world, commands);
    world
}

/// The page's Undo of change `n`, answered after a moment.
fn undo(world: &mut World, ticket: u32, n: u32, anyway: bool) -> WebReply {
    let ticket = Ticket::new(ticket);
    world.request(WebEvent::OutletUndo { ticket, n, anyway });
    world.run_for(ms(3_000));
    world.reply_to(ticket).expect("an answer")
}

fn change_of(world: &World, what: What, title: &str) -> Head {
    world
        .app
        .outlet_changes()
        .into_iter()
        .find(|head| head.what == what && head.title == title)
        .unwrap_or_else(|| panic!("no {what:?} {title:?} in {:?}", world.app.outlet_changes()))
}

fn card_heads(world: &World) -> Vec<Head> {
    undo::heads(&mut world.card().clone())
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

fn page_records(card: &MemVfs) -> usize {
    journal(card).iter().filter(|r| r["src"] == "page").count()
}

// --- what a command leaves ------------------------------------------------------------------------

#[test]
fn each_applied_create_change_done_and_reopen_leaves_a_line_newest_first() {
    let world = applied();
    let changes = world.app.outlet_changes();
    let seen: Vec<(What, &str, bool)> = changes
        .iter()
        .map(|h| (h.what, h.title.as_str(), h.undone))
        .collect();
    assert_eq!(
        seen,
        [
            (What::Created, "Book the dentist", false),
            (What::Changed, "Water the garden", false),
            (What::Done, "Call Anna", false),
        ],
        "newest first"
    );
    assert!(matches!(changes[0].item, Item::Task(_)));
    assert!(
        changes.iter().all(|h| h.at.get() > 0),
        "stamped with the time"
    );
    assert_eq!(card_heads(&world).len(), 3, "on the card too");
    assert_eq!(starts(&world), 1, "no session of its own");
}

#[test]
fn a_command_delete_and_a_refused_command_leave_no_line() {
    let mut world = pulling(card([referenced(1, "Call Anna", "vk:42")]));
    pull_session(
        &mut world,
        batch(
            "b-2",
            json!([
                { "op": "done", "item": "task", "target": { "ref": "nobody" } },
                { "op": "delete", "item": "task", "target": { "ref": "vk:42" } }
            ]),
        ),
    );
    assert!(task_named(&world, "Call Anna").is_none(), "deleted");
    assert!(world.app.outlet_changes().is_empty());
    assert!(world.card().contents(UNDO_PATH).is_none(), "no file either");
}

// --- the undo --------------------------------------------------------------------------------------

#[test]
fn undo_puts_the_old_row_back_as_a_page_edit_and_marks_the_line() {
    let mut world = applied();
    let before = page_records(world.card());
    let changed = change_of(&world, What::Changed, "Water the garden");
    assert_eq!(undo(&mut world, 1, changed.n, false), WebReply::Saved);
    assert!(task_named(&world, "Water the garden").is_none());
    assert!(
        task_named(&world, "Water the plants").is_some(),
        "the old row"
    );
    assert_eq!(page_records(world.card()), before + 1, "a page edit");
    assert!(change_of(&world, What::Changed, "Water the garden").undone);
    let on_card = card_heads(&world);
    assert_eq!(
        on_card.iter().filter(|h| h.undone).count(),
        1,
        "marked on the card"
    );
    // the same change twice
    assert_eq!(undo(&mut world, 2, changed.n, false), WebReply::AlreadyGone);
    assert_eq!(page_records(world.card()), before + 1, "no second record");
    // a number that was never listed
    assert_eq!(undo(&mut world, 3, 99, false), WebReply::AlreadyGone);
}

#[test]
fn undoing_a_done_reopens_the_task_and_undoing_a_create_deletes_the_item() {
    let mut world = applied();
    let done = change_of(&world, What::Done, "Call Anna");
    assert!(task_named(&world, "Call Anna").unwrap().done);
    assert_eq!(undo(&mut world, 1, done.n, false), WebReply::Saved);
    let task = task_named(&world, "Call Anna").unwrap();
    assert!(!task.done, "reopened");
    assert_eq!(agenda_of(&world).text(task.remote_id), "vk:42");

    let created = change_of(&world, What::Created, "Book the dentist");
    assert_eq!(tasks_named(&world, "Book the dentist").len(), 1);
    assert_eq!(undo(&mut world, 2, created.n, false), WebReply::Saved);
    assert!(
        tasks_named(&world, "Book the dentist").is_empty(),
        "deleted"
    );
    assert!(change_of(&world, What::Created, "Book the dentist").undone);
}

#[test]
fn an_item_edited_since_asks_and_only_anyway_undoes_it() {
    let mut world = applied();
    let created = change_of(&world, What::Created, "Book the dentist");
    let task = task_named(&world, "Book the dentist").unwrap();
    // the user changes it on the page after n8n made it
    let form = TaskForm {
        title: "Book the dentist at 9".to_owned(),
        description: String::new(),
        project: task.body.project.get(),
        tags: Vec::new(),
        priority: 0,
        due_date: None,
        due_time: None,
        reminders: Vec::new(),
        done: false,
    };
    world.request(WebEvent::Edit {
        ticket: Ticket::new(1),
        edit: Box::new(Edit::Task {
            id: task.id,
            seen: task.changed,
            form,
        }),
    });
    world.run_for(ms(3_000));
    assert_eq!(world.reply_to(Ticket::new(1)), Some(WebReply::Saved));
    let records = journal(world.card()).len();

    assert_eq!(
        undo(&mut world, 2, created.n, false),
        WebReply::ChangedSince,
        "Changed since. Undo anyway?"
    );
    assert_eq!(journal(world.card()).len(), records, "nothing was written");
    assert!(task_named(&world, "Book the dentist at 9").is_some());
    assert!(!change_of(&world, What::Created, "Book the dentist").undone);

    assert_eq!(undo(&mut world, 3, created.n, true), WebReply::Saved);
    assert!(task_named(&world, "Book the dentist at 9").is_none());
}

#[test]
fn an_item_that_is_gone_answers_already_gone_and_keeps_the_line() {
    let mut world = applied();
    let created = change_of(&world, What::Created, "Book the dentist");
    let task = task_named(&world, "Book the dentist").unwrap();
    world.request(WebEvent::Edit {
        ticket: Ticket::new(1),
        edit: Box::new(Edit::TaskDelete {
            id: task.id,
            seen: task.changed,
        }),
    });
    world.run_for(ms(3_000));
    assert_eq!(undo(&mut world, 2, created.n, true), WebReply::AlreadyGone);
    assert!(!change_of(&world, What::Created, "Book the dentist").undone);
}

#[test]
fn the_list_and_the_undo_survive_a_reboot() {
    let world = applied();
    let mut back = world.reboot(Persistence::Synced);
    back.net.in_range = vec![home()];
    back.start();
    back.run_for(ms(3_000));
    assert_eq!(back.app.outlet_changes().len(), 3, "loaded with the outbox");
    let changed = change_of(&back, What::Changed, "Water the garden");
    assert_eq!(undo(&mut back, 1, changed.n, false), WebReply::Saved);
    assert!(task_named(&back, "Water the plants").is_some());
    let again = back.reboot(Persistence::Synced);
    let marked = card_heads(&again).iter().filter(|h| h.undone).count();
    assert_eq!(marked, 1, "the mark is on the card");
}

// --- the line is written after the record --------------------------------------------------------

/// The first session up to the pull's request, then the card dies after `cut` more writes.
fn first_session(cut: usize, torn: bool) -> World {
    let (card, commands) = card_and_batch();
    let mut world = pulling(card);
    world
        .outlet
        .script(Slot::Delivery, [OutletSaid::Commands(commands)]);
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
fn a_power_cut_between_a_record_and_its_line_loses_the_line_never_the_other_way() {
    let mut lost = 0;
    let mut cuts = 0;
    for torn in [false, true] {
        for cut in 0.. {
            assert!(cut < 400, "never finished");
            let world = first_session(cut, torn);
            let finished = !world.card().is_dead();
            for keep in [Persistence::Synced, Persistence::Written] {
                let mut back = world.reboot(keep);
                let at = format!("cut {cut}, torn {torn}, {keep:?}");
                let records: Vec<String> = journal(back.card())
                    .iter()
                    .filter(|r| r["src"] == "outlet")
                    .filter_map(|r| r["cmd"].as_str().map(str::to_owned))
                    .collect();
                // every line on the card is for a record that is on the card
                let mut on_card = 0;
                for head in undo::heads(&mut back.card().clone()) {
                    let line = undo::read(&mut back.card().clone(), head.n)
                        .unwrap()
                        .expect("a line");
                    assert!(records.contains(&line.cmd), "{at}: a line for {}", line.cmd);
                    on_card += 1;
                }
                lost += records.len() - on_card;
                back.net.in_range = vec![home()];
                back.start();
                back.run_for(ms(3_000));
                assert_eq!(back.app.outlet_changes().len(), on_card, "{at}");
                cuts += 1;
            }
            if finished {
                break;
            }
        }
    }
    assert!(lost > 0, "no cut fell between a record and its line");
    eprintln!("{cuts} reboots, {lost} changes without a line");
}

#[test]
fn a_power_cut_between_the_undo_and_its_mark_leaves_an_undo_that_asks_before_it_repeats() {
    let mut unmarked = 0;
    for torn in [false, true] {
        for cut in 0.. {
            assert!(cut < 200, "never finished");
            let mut world = applied();
            let changed = change_of(&world, What::Changed, "Water the garden");
            world.card().cut_power_after(cut, torn);
            world.request(WebEvent::OutletUndo {
                ticket: Ticket::new(1),
                n: changed.n,
                anyway: false,
            });
            world.run_for(ms(10_000));
            let finished = !world.card().is_dead();
            for keep in [Persistence::Synced, Persistence::Written] {
                let mut back = world.reboot(keep);
                let at = format!("cut {cut}, torn {torn}, {keep:?}");
                back.net.in_range = vec![home()];
                back.start();
                back.run_for(ms(3_000));
                let head = change_of(&back, What::Changed, "Water the garden");
                let restored = task_named(&back, "Water the plants").is_some();
                if head.undone {
                    assert!(restored, "{at}: marked but not undone");
                } else if restored {
                    unmarked += 1;
                    assert_eq!(
                        undo(&mut back, 2, head.n, false),
                        WebReply::ChangedSince,
                        "{at}"
                    );
                    assert_eq!(undo(&mut back, 3, head.n, true), WebReply::Saved, "{at}");
                } else {
                    assert_eq!(undo(&mut back, 2, head.n, false), WebReply::Saved, "{at}");
                }
                assert!(task_named(&back, "Water the plants").is_some(), "{at}");
            }
            if finished {
                break;
            }
        }
    }
    assert!(unmarked > 0, "no cut fell between the record and the mark");
    eprintln!("{unmarked} undone changes without a mark");
}

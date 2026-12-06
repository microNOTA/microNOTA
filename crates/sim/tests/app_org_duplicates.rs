// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! No duplicate by organising: the real `App`, store and `nota_storage::agenda` on an in-memory
//! card, the transcription service and the language model scripted (`FakeModel`). A memo that names
//! a task or event the agenda holds already makes it no second time and says so in its result.

mod common;

use common::org::{
    agenda_of, event_op, org_device, record_and_organise, seed, task_op, tasks_named, MONDAY,
};
use common::{id, recording_bytes};
use nota_core::organise::schema::{DateOrigin, Round1};
use nota_sim::model::draft;
use nota_sim::{card_with, World};
use nota_storage::MemVfs;

fn card(ops: impl IntoIterator<Item = nota_core::agenda::journal::Op>) -> MemVfs {
    let mut card = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(&mut card, ops);
    card
}

fn organised(card: MemVfs, round1: Round1) -> World {
    let mut world = org_device(card, MONDAY, true, true);
    world.model.script(id(4), 1, [round1]);
    record_and_organise(&mut world, 4, "A memo");
    world
}

fn notes_of(world: &World, memo: u32) -> Vec<String> {
    let agenda = agenda_of(world);
    let record = agenda.memo(id(memo)).expect("the memo has a result");
    agenda.texts(record.notes).map(str::to_owned).collect()
}

fn made_by(world: &World, memo: u32) -> Vec<String> {
    let agenda = agenda_of(world);
    let record = agenda.memo(id(memo)).expect("the memo has a result");
    agenda
        .ids(record.tasks)
        .filter_map(|t| agenda.task(t))
        .map(|t| agenda.text(t.body.title).to_owned())
        .collect()
}

#[test]
fn a_memo_that_says_buy_milk_makes_no_second_task() {
    let world = organised(
        card([task_op(1, "Buy milk", None)]),
        Round1 {
            tasks: vec![draft::task("buy milk"), draft::task("Call the dentist")],
            ..draft::round1("Shopping")
        },
    );
    let agenda = agenda_of(&world);
    assert_eq!(agenda.tasks().count(), 2, "the milk once, the dentist new");
    assert_eq!(tasks_named(&world, "Buy milk").len(), 1);
    assert!(tasks_named(&world, "buy milk").is_empty());
    assert_eq!(made_by(&world, 4), ["Call the dentist"]);
    assert_eq!(notes_of(&world, 4), ["Already on the list: Buy milk"]);
}

#[test]
fn two_tasks_of_one_memo_with_one_name_are_one_task() {
    let world = organised(
        card([]),
        Round1 {
            tasks: vec![draft::task("Buy bread"), draft::task("buy  BREAD")],
            ..draft::round1("Bread twice")
        },
    );
    assert_eq!(agenda_of(&world).tasks().count(), 1);
    assert_eq!(made_by(&world, 4), ["Buy bread"]);
    assert_eq!(notes_of(&world, 4), ["Already on the list: Buy bread"]);
}

#[test]
fn the_same_name_on_another_day_is_another_task() {
    let world = organised(
        card([task_op(1, "Buy milk", Some(("2025-10-09", None)))]),
        Round1 {
            tasks: vec![draft::task_on(
                "Buy milk",
                "2025-10-10",
                None,
                DateOrigin::Explicit,
            )],
            ..draft::round1("Milk on Friday")
        },
    );
    assert_eq!(tasks_named(&world, "Buy milk").len(), 2);
    assert!(notes_of(&world, 4).is_empty());
}

#[test]
fn an_event_equal_in_name_and_start_is_not_made_again() {
    let world = organised(
        card([event_op(1, "Climbing", "2025-10-10", "18:00", 120)]),
        Round1 {
            events: vec![
                draft::event_on("climbing", "2025-10-10", "18:00", DateOrigin::Explicit),
                draft::event_on("Climbing", "2025-10-10", "19:00", DateOrigin::Explicit),
            ],
            ..draft::round1("Climbing")
        },
    );
    assert_eq!(
        agenda_of(&world).events().count(),
        2,
        "the 19:00 one is new"
    );
    assert_eq!(
        notes_of(&world, 4),
        ["Already on the list: Climbing"],
        "once, for the 18:00 one"
    );
}

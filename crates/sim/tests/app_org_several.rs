// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! One answer, several candidates, one change: the real `App`, store and `nota_storage::agenda` on
//! an in-memory card, the transcription service and the language model scripted (`FakeModel`).
//!
//! Two cases seen in the field are rebuilt from notes, as the original files were not on hand: two
//! tasks of one name and the answer "both", and two climbing appointments and a memo that says
//! both.

mod common;

use common::org::{
    agenda_of, answer_by_voice, changes_of, event_op, org_device, record_and_organise, seed,
    settle, task_op, tasks_named, woken_later, MONDAY,
};
use common::{id, recording_bytes};
use nota_core::agenda::model::{ChangeKind, QuestionId};
use nota_core::organise::schema::{ChangeKind as Draft, Round1};
use nota_sim::model::draft;
use nota_sim::{card_with, ms, World};
use nota_storage::MemVfs;

fn card(ops: impl IntoIterator<Item = nota_core::agenda::journal::Op>) -> MemVfs {
    let mut card = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(&mut card, ops);
    card
}

fn milk_twice() -> MemVfs {
    card([
        task_op(1, "Buy milk", None),
        task_op(2, "Buy milk", None),
        task_op(3, "Call the dentist", None),
    ])
}

fn climbing_twice() -> MemVfs {
    card([
        event_op(1, "Climbing", "2025-10-10", "18:00", 120),
        event_op(2, "Climbing", "2025-10-10", "18:00", 120),
        event_op(3, "Dinner with Ana", "2025-10-10", "20:00", 60),
    ])
}

fn round1(change: nota_core::organise::schema::ChangeDraft) -> Round1 {
    Round1 {
        changes: vec![change],
        ..draft::round1("Changes")
    }
}

fn open_milks(world: &World) -> usize {
    tasks_named(world, "Buy milk")
        .iter()
        .filter(|t| !t.done)
        .count()
}

/// R50: "the milk is done" with two identical tasks asks which; the answer "both" does both.
fn milk_question() -> (World, QuestionId) {
    let mut world = org_device(milk_twice(), MONDAY, true, true);
    world
        .model
        .script(id(4), 1, [round1(draft::change(Draft::Done, "the milk"))]);
    world.model.script(
        id(4),
        2,
        [draft::follow_up([draft::unsure(0, &[1, 2], "Which milk?")])],
    );
    record_and_organise(&mut world, 4, "The milk is done");
    let mut world = woken_later(&world, MONDAY);
    let question = agenda_of(&world).questions().next().expect("a question").id;
    world.run_for(ms(1_000));
    (world, question)
}

#[test]
fn r50_the_answer_both_marks_both_tasks_done_as_one_change_with_one_undo() {
    let (mut world, question) = milk_question();
    assert_eq!(open_milks(&world), 2, "nothing changed before the answer");
    assert!(changes_of(&world).is_empty());

    world.model.script(id(5), 1, [draft::resolve_all(&[1, 2])]);
    answer_by_voice(&mut world, question, 5, "Both", 3);
    world.run_for(ms(120_000));

    assert_eq!(open_milks(&world), 0, "both are done");
    assert!(!tasks_named(&world, "Call the dentist")[0].done);
    assert!(agenda_of(&world).question(question).is_none());
    assert_eq!(
        changes_of(&world),
        [(4, ChangeKind::Done, false)],
        "one change in the memo"
    );
    let change = agenda_of(&world).changes().next().unwrap().id;
    assert_eq!(agenda_of(&world).parts(change).len(), 1);

    world.app.undo_change(change, false).expect("one undo");
    settle(&mut world);
    assert_eq!(open_milks(&world), 2, "the one undo reopens both");
    assert_eq!(changes_of(&world), [(4, ChangeKind::Done, true)]);
}

#[test]
fn the_undo_of_both_survives_a_power_cut_and_a_reload() {
    let (mut world, question) = milk_question();
    world.model.script(id(5), 1, [draft::resolve_all(&[1, 2])]);
    answer_by_voice(&mut world, question, 5, "Both", 3);
    world.run_for(ms(120_000));
    let mut back = world.reboot(nota_storage::Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    assert_eq!(open_milks(&back), 0);
    let change = agenda_of(&back).changes().next().unwrap().id;
    assert_eq!(agenda_of(&back).parts(change).len(), 1, "from the card");
    back.app.undo_change(change, false).expect("undoable");
    settle(&mut back);
    assert_eq!(open_milks(&back), 2);
}

/// R66: "delete both climbing appointments": two events that are one item twice, the memo says all.
#[test]
fn r66_a_delete_that_says_both_removes_the_same_event_twice_without_a_question() {
    let mut world = org_device(climbing_twice(), MONDAY, true, true);
    world.model.script(
        id(4),
        1,
        [round1(draft::all_of(
            Draft::Delete,
            "both climbing appointments",
        ))],
    );
    world
        .model
        .script(id(4), 2, [draft::follow_up([draft::clear_all(0, &[1, 2])])]);
    record_and_organise(&mut world, 4, "Delete both climbing appointments");

    let follow_up = &world.model.requests()[1];
    assert!(
        follow_up.contains("both climbing appointments\\\" · all · open tasks and events"),
        "the model is told the change means all"
    );
    assert_eq!(agenda_of(&world).events().count(), 1, "both are gone");
    assert_eq!(agenda_of(&world).questions().count(), 0);
    assert_eq!(changes_of(&world), [(4, ChangeKind::Delete, false)]);

    let change = agenda_of(&world).changes().next().unwrap().id;
    world.app.undo_change(change, false).expect("one undo");
    settle(&mut world);
    assert_eq!(agenda_of(&world).events().count(), 3, "both are back");
}

#[test]
fn the_same_words_without_all_ask_even_for_the_same_item_twice() {
    let mut world = org_device(milk_twice(), MONDAY, true, true);
    world
        .model
        .script(id(4), 1, [round1(draft::change(Draft::Done, "the milk"))]);
    world
        .model
        .script(id(4), 2, [draft::follow_up([draft::clear_all(0, &[1, 2])])]);
    record_and_organise(&mut world, 4, "The milk is done");
    assert_eq!(open_milks(&world), 2, "nothing is changed");
    assert_eq!(agenda_of(&world).questions().count(), 1, "a question");
    assert!(changes_of(&world).is_empty());
}

#[test]
fn all_over_two_different_items_asks_instead_of_changing_both() {
    let mut world = org_device(milk_twice(), MONDAY, true, true);
    world.model.script(
        id(4),
        1,
        [round1(draft::all_of(Draft::Done, "milk and the dentist"))],
    );
    world
        .model
        .script(id(4), 2, [draft::follow_up([draft::clear_all(0, &[1, 3])])]);
    record_and_organise(&mut world, 4, "Milk and the dentist are done");
    assert_eq!(open_milks(&world), 2, "nothing is changed");
    assert_eq!(agenda_of(&world).questions().count(), 1);
    assert!(changes_of(&world).is_empty());
}

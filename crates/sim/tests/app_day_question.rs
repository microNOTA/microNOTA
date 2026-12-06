// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The small hours' question end to end in virtual time: a memo recorded at 00:10 on Fri 2025-10-10
//! that says "tomorrow" has its items on the day that has just begun and raises one question that
//! names both days; the voice answer (the model's `new_date`, `FakeModel`) moves every candidate
//! with its fixed reminders as one change, one undo takes it back. The real `App`, store and
//! `nota_storage::agenda` on an in-memory card.

mod common;

use common::org::{
    agenda_of, answer_by_voice, changes_of, due_of, event_named, org_device, record_and_organise,
    settle, start_of, task_named, woken_later, FRIDAY_EARLY,
};
use common::{id, recording_bytes};
use nota_core::agenda::model::{ChangeKind, Pending, ReminderSpec};
use nota_core::organise::schema::{DateOrigin, Round1};
use nota_sim::model::draft::{self, event_on, reminder_at, task_on};
use nota_sim::{card_with, ms, World};
use nota_storage::agenda::JOURNAL_PATH;

const CALL: &str = "Call Lambert";
const DENTIST: &str = "Dentist";

/// "Remind me tomorrow at 8:30 to call Lambert" and "dentist tomorrow at 15:00 with a reminder at
/// 14:00": the model resolves "tomorrow" against the recording, Sat 11 Oct.
fn tomorrow_memo() -> Round1 {
    let mut call = task_on(CALL, "2025-10-11", None, DateOrigin::Tomorrow);
    call.reminders = vec![reminder_at("2025-10-11", "08:30")];
    let mut dentist = event_on(DENTIST, "2025-10-11", "15:00", DateOrigin::Tomorrow);
    dentist.reminders = vec![reminder_at("2025-10-11", "14:00")];
    Round1 {
        tasks: vec![call],
        events: vec![dentist],
        ..draft::round1("Tomorrow")
    }
}

fn asked() -> World {
    let card = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    let mut world = org_device(card, FRIDAY_EARLY, true, true);
    world.model.script(id(4), 1, [tomorrow_memo()]);
    record_and_organise(&mut world, 4, "Tomorrow remind me at 8:30 to call Lambert");
    woken_later(&world, FRIDAY_EARLY)
}

fn reminder_dates(world: &World, title: &str) -> Vec<String> {
    let agenda = agenda_of(world);
    let list = match task_named(world, title) {
        Some(task) => task.body.reminders,
        None => event_named(world, title).expect("the item").reminders,
    };
    agenda
        .reminders(list)
        .iter()
        .filter_map(|r| match r.spec {
            ReminderSpec::At { date, clock, .. } => Some(format!("{date} {clock}")),
            ReminderSpec::Before(_) => None,
        })
        .collect()
}

fn on_the_day_that_has_begun(world: &World) {
    let task = task_named(world, CALL).expect("the task");
    assert_eq!(
        due_of(&task).map(|d| d.0.to_string()).as_deref(),
        Some("2025-10-10")
    );
    assert_eq!(reminder_dates(world, CALL), ["2025-10-10 08:30"]);
    let event = event_named(world, DENTIST).expect("the event");
    assert_eq!(
        start_of(&event),
        Some((
            nota_core::date::CivilDate::parse("2025-10-10").unwrap(),
            Some("15:00".into())
        ))
    );
    assert_eq!(reminder_dates(world, DENTIST), ["2025-10-10 14:00"]);
}

fn on_the_other_day(world: &World) {
    let task = task_named(world, CALL).expect("the task");
    assert_eq!(
        due_of(&task).map(|d| d.0.to_string()).as_deref(),
        Some("2025-10-11")
    );
    assert_eq!(reminder_dates(world, CALL), ["2025-10-11 08:30"]);
    assert_eq!(
        start_of(&event_named(world, DENTIST).unwrap())
            .map(|s| s.0.to_string())
            .as_deref(),
        Some("2025-10-11")
    );
    assert_eq!(reminder_dates(world, DENTIST), ["2025-10-11 14:00"]);
}

#[test]
fn the_items_are_on_the_day_that_has_begun_and_one_question_names_both_days() {
    let world = asked();
    on_the_day_that_has_begun(&world);
    let questions: Vec<_> = agenda_of(&world).questions().collect();
    assert_eq!(questions.len(), 1, "one question for the memo");
    let question = questions[0];
    assert_eq!(
        agenda_of(&world).text(question.text),
        "",
        "the device words it"
    );
    let Pending::Day { began, other, .. } = question.pending else {
        panic!("a day question");
    };
    assert_eq!(
        (began.to_string(), other.to_string()),
        ("2025-10-10".into(), "2025-10-11".into())
    );
    assert_eq!(agenda_of(&world).items(question.candidates).len(), 2);
    assert!(changes_of(&world).is_empty(), "nothing else changed");
}

#[test]
fn the_answer_the_other_day_moves_every_candidate_as_one_undoable_change() {
    let mut world = asked();
    let question = agenda_of(&world).questions().next().expect("asked").id;
    world
        .model
        .script(id(5), 1, [draft::resolve_when(Some("2025-10-11"), None)]);
    answer_by_voice(&mut world, question, 5, "Saturday", 3);
    world.run_for(ms(120_000));

    on_the_other_day(&world);
    assert!(
        agenda_of(&world).question(question).is_none(),
        "the question is gone"
    );
    assert_eq!(changes_of(&world).len(), 1, "one change");
    let change = agenda_of(&world).changes().next().unwrap().id;
    assert_eq!(agenda_of(&world).parts(change).len(), 1, "two legs");
    let journal = world.card().contents(JOURNAL_PATH).expect("the journal");
    assert!(String::from_utf8_lossy(&journal).contains(r#""op":"question.pick""#));

    world.app.undo_change(change, false).expect("one undo");
    settle(&mut world);
    on_the_day_that_has_begun(&world);
    assert_eq!(changes_of(&world), [(4, ChangeKind::RescheduleTask, true)]);
}

#[test]
fn the_answer_survives_a_power_cut_and_the_undo_comes_from_the_card() {
    let mut world = asked();
    let question = agenda_of(&world).questions().next().expect("asked").id;
    world
        .model
        .script(id(5), 1, [draft::resolve_when(Some("2025-10-11"), None)]);
    answer_by_voice(&mut world, question, 5, "Saturday", 3);
    world.run_for(ms(120_000));
    let mut back = world.reboot(nota_storage::Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    on_the_other_day(&back);
    let change = agenda_of(&back).changes().next().unwrap().id;
    back.app.undo_change(change, false).expect("undoable");
    settle(&mut back);
    on_the_day_that_has_begun(&back);
}

#[test]
fn the_answer_the_day_that_has_begun_only_ends_the_question() {
    let mut world = asked();
    let question = agenda_of(&world).questions().next().expect("asked").id;
    world
        .model
        .script(id(5), 1, [draft::resolve_when(Some("2025-10-10"), None)]);
    answer_by_voice(&mut world, question, 5, "Today", 3);
    world.run_for(ms(120_000));
    on_the_day_that_has_begun(&world);
    assert!(agenda_of(&world).question(question).is_none());
    assert!(
        changes_of(&world).is_empty(),
        "nothing moved, no change to undo"
    );
}

#[test]
fn an_answer_that_names_neither_day_closes_the_question_and_moves_nothing() {
    let mut world = asked();
    let question = agenda_of(&world).questions().next().expect("asked").id;
    world
        .model
        .script(id(5), 1, [draft::resolve_when(Some("2025-10-20"), None)]);
    answer_by_voice(&mut world, question, 5, "The twentieth", 3);
    world.run_for(ms(120_000));
    on_the_day_that_has_begun(&world);
    assert!(agenda_of(&world).question(question).is_none());
    assert!(changes_of(&world).is_empty());
}

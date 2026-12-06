// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Answer recordings end to end in virtual time: the real `App`, store and `nota_storage::agenda`
//! on an in-memory card; the model is the scripted `FakeModel` (its other answer variants are in
//! `app_org.rs`).

mod common;

use common::{boot, id, recording_bytes, KEY};
use nota_core::agenda::journal::{
    BodyRow, ChangeKindRow, ItemRow, MemoRow, Op, OriginRow, Outcome, PendingRow, QuestionRow,
    Record, SourceRow, TaskRow,
};
use nota_core::agenda::model::{QuestionId, TaskId};
use nota_core::app::{AnswerRefused, Effect, Event, Screen};
use nota_core::organise::rounds::{OrgCmd, Wire};
use nota_core::organise::schema::{AnswerRound, Resolution};
use nota_core::Button;
use nota_sim::{card_with, home, ms, World};
use nota_storage::{agenda, MemVfs, Persistence};

fn q() -> QuestionId {
    QuestionId::new(1).unwrap()
}

fn task_row(n: u32, title: &str) -> TaskRow {
    TaskRow {
        id: n,
        body: BodyRow {
            title: title.to_owned(),
            description: String::new(),
            project_id: 1,
            labels: vec![],
            priority: 0,
            due_date: None,
            due_time: None,
            zone: None,
            date_phrase: String::new(),
            date_origin: OriginRow::Unknown,
            reminders: vec![],
        },
        done: false,
        done_at: None,
        series: None,
        source: SourceRow::Memo(2),
        created: 100,
        changed: 100,
        remote_id: String::new(),
        link: None,
    }
}

/// Recordings 1 to 3; memo 2 is organised and left a question about two dentist tasks.
fn card() -> MemVfs {
    let mut card = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    let record = Record {
        src: None,
        cmd: None,
        seq: 1,
        at: 1_760_000_000,
        op: Op::Commit {
            memo: MemoRow {
                memo: 2,
                title: "Dentist".to_owned(),
                summary: vec![],
                labels: vec![],
                people: vec![],
                projects: vec![],
                tasks: vec![1, 2],
                events: vec![],
                changes: vec![],
                notes: vec![],
                model: "test-model".to_owned(),
                schema: 2,
                at: 200,
                usage: None,
            },
            outcome: Outcome {
                tasks: vec![
                    task_row(1, "Call the dentist"),
                    task_row(2, "Pay the dentist"),
                ],
                questions: vec![QuestionRow {
                    id: 1,
                    memo: 2,
                    text: "Which dentist task?".to_owned(),
                    pending: PendingRow::Change {
                        kind: ChangeKindRow::Done,
                        phrase: "the dentist task".to_owned(),
                        new_date: None,
                        new_clock: None,
                        origin: OriginRow::Unknown,
                    },
                    candidates: vec![ItemRow::Task(1), ItemRow::Task(2)],
                    answer: None,
                    asked: 300,
                    moment: None,
                }],
                ..Outcome::default()
            },
        },
    };
    agenda::append(&mut card, &record).expect("appended");
    card
}

fn device() -> World {
    let mut world = World::new(boot(true, true), Some(card()));
    world.store_latency = ms(100);
    world.start();
    world.run_for(ms(1_500));
    assert!(world.app.agenda().is_some(), "the agenda is in memory");
    assert_eq!(world.app.screen(), Screen::Home);
    world
}

fn on_card(world: &World, n: u32) -> bool {
    world
        .card()
        .contents(&format!("{}/R{n:07}.WAV", nota_core::card_root!()))
        .is_some()
}

fn answer_of(world: &World) -> Option<Option<u32>> {
    let agenda = world.app.agenda()?;
    Some(agenda.question(q())?.answer.map(|r| r.number()))
}

fn listed(world: &World) -> Vec<u32> {
    world.app.list().ids().iter().map(|i| i.number()).collect()
}

/// The answer recorded for `secs` seconds and stopped with a long A.
fn record_answer(world: &mut World, secs: u64) {
    world
        .answer_question(q())
        .expect("the question is answered");
    world.run_for(ms(1_500));
    assert_eq!(world.app.screen(), Screen::Recording, "the capture started");
    world.run_for(ms(secs * 1_000));
    world.press(Button::A, ms(700));
    world.run_for(ms(1_500));
}

#[test]
fn an_answer_is_tied_after_its_capture_hidden_from_the_list_and_survives_a_power_cut() {
    let mut world = device();
    let journal = |w: &World| w.card().contents(agenda::JOURNAL_PATH);
    let before = journal(&world);
    world
        .answer_question(q())
        .expect("the question is answered");
    world.run_for(ms(6_000));
    assert_eq!(world.app.screen(), Screen::Recording);
    assert_eq!(
        journal(&world),
        before,
        "nothing is written to the master copy while it records"
    );
    world.press(Button::A, ms(700));
    world.run_for(ms(1_500));

    assert_eq!(world.app.screen(), Screen::Home, "back where it started");
    assert!(on_card(&world, 4), "the answer is kept on the card");
    assert_eq!(answer_of(&world), Some(Some(4)));
    assert_eq!(listed(&world), [3, 2, 1], "not in the memo list");

    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    assert_eq!(answer_of(&back), Some(Some(4)), "the tie is on the card");
    assert_eq!(listed(&back), [3, 2, 1], "hidden after a boot as well");
    assert!(on_card(&back, 4));
}

#[test]
fn a_power_cut_during_the_capture_leaves_an_ordinary_memo_and_the_question_waiting() {
    for keep in [Persistence::Synced, Persistence::Written] {
        let mut world = device();
        world.answer_question(q()).expect("started");
        world.run_for(ms(8_000));
        assert_eq!(world.app.screen(), Screen::Recording);
        assert!(world.capture_written().is_some_and(|w| w > 0));

        let mut back = world.reboot(keep);
        back.start();
        back.run_for(ms(1_500));
        assert_eq!(
            answer_of(&back),
            Some(None),
            "the question is waiting, untied ({keep:?})"
        );
        assert_eq!(
            listed(&back),
            [4, 3, 2, 1],
            "the recording is a memo in the list ({keep:?})"
        );
        assert!(on_card(&back, 4), "never lost ({keep:?})");
    }
}

#[test]
fn a_dropped_question_takes_its_answer_recording_with_it() {
    let mut world = device();
    record_answer(&mut world, 3);
    assert!(on_card(&world, 4));
    world.app.drop_question(q()).expect("queued");
    // the job runs with the next event (the Questions screen calls it inside a press)
    world.schedule(world.now(), Event::Tick);
    world.run_for(ms(1_500));
    assert!(world.app.agenda().unwrap().question(q()).is_none());
    assert!(!on_card(&world, 4));
    assert!(on_card(&world, 3), "the memos are untouched");
    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    assert!(back.app.agenda().unwrap().question(q()).is_none());
    assert_eq!(listed(&back), [3, 2, 1]);
}

#[test]
fn a_second_answer_replaces_the_first_and_the_first_recording_is_deleted() {
    let mut world = device();
    record_answer(&mut world, 3);
    record_answer(&mut world, 3);
    assert_eq!(answer_of(&world), Some(Some(5)));
    assert!(!on_card(&world, 4), "the replaced answer is deleted");
    assert!(on_card(&world, 5));
    assert_eq!(listed(&world), [3, 2, 1]);
}

#[test]
fn the_answer_is_played_from_its_question_and_not_as_a_memo() {
    let mut world = device();
    record_answer(&mut world, 3);
    world.play_answer(q()).expect("the answer plays");
    world.run_for(ms(1_000));
    assert_eq!(world.app.screen(), Screen::Home, "no memo detail");
    assert!(
        !world.played_samples().is_empty(),
        "the speaker got the answer"
    );
    let mut world = device();
    assert_eq!(world.play_answer(q()), Err(AnswerRefused::NoAnswer));
}

// --- the answer to a question ------------------------------------------------------------------------

/// A device that transcribes and organises, with the question waiting.
fn online() -> World {
    let mut world = World::new(boot(true, true), Some(card()));
    world.net.in_range = vec![home()];
    world.store_latency = ms(100);
    world
        .settings
        .clone()
        .with_transcribe(true)
        .with_api_key(KEY)
        .with_organise(true);
    world.start();
    world.run_for(ms(1_500));
    world
}

fn org_sends(world: &World) -> Vec<(u32, Wire)> {
    world
        .asked()
        .into_iter()
        .filter_map(|e| match e {
            Effect::Org(OrgCmd::Send { job, wire, .. }) => Some((job.number(), wire)),
            _ => None,
        })
        .collect()
}

#[test]
fn the_answer_is_transcribed_organised_with_its_question_and_resolves_it() {
    let mut world = online();
    world.model.script(
        id(4),
        1,
        [AnswerRound {
            resolution: Resolution::Resolve,
            matches: vec![1],
            new_date: None,
            new_time: None,
            question: None,
        }],
    );
    record_answer(&mut world, 4);
    assert_eq!(answer_of(&world), Some(Some(4)));
    world.run_for(ms(60_000));
    assert!(
        world.model.requests()[0].contains("Transcript of memo 4."),
        "it went through the transcription queue like any memo, and its transcript went to the model"
    );
    assert_eq!(
        org_sends(&world),
        [(4, Wire::Answer)],
        "one request, for the answer, with its question"
    );
    assert_eq!(listed(&world), [3, 2, 1], "still not in the memo list");

    let agenda = world.app.agenda().unwrap();
    assert!(
        agenda.task(TaskId::new(1).unwrap()).unwrap().done,
        "Call the dentist is done"
    );
    assert!(!agenda.task(TaskId::new(2).unwrap()).unwrap().done);
    assert!(agenda.question(q()).is_none(), "the question is gone");
    assert!(!on_card(&world, 4), "and the answer recording with it");
    assert!(
        world
            .card()
            .contents(nota_core::card_path!("R0000004.TXT"))
            .is_none(),
        "transcript and state go with the recording"
    );
    assert_eq!(listed(&world), [3, 2, 1]);

    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    let agenda = back.app.agenda().unwrap();
    assert!(agenda.task(TaskId::new(1).unwrap()).unwrap().done);
    assert!(agenda.question(q()).is_none(), "after a power cut as well");
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Page edits and the delete of an organised memo, end to end in virtual time: the real `App` and
//! `nota_storage::agenda` on an in-memory card. "Saved" is the answer after the card has the record,
//! and a power cut afterwards finds it.

mod common;

use common::{boot, recording_bytes};
use nota_core::agenda::edit::{Edit, TaskForm};
use nota_core::agenda::journal::{
    BodyRow, MemoRow, Op, OriginRow, Outcome, Record, SourceRow, TaskRow,
};
use nota_core::agenda::model::{Source, TaskId};
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_core::{RecordingId, UnixSecs};
use nota_sim::{card_with, ms, World};
use nota_storage::agenda;
use nota_storage::recording_path;
use nota_storage::{MemVfs, Persistence};

fn task_row(n: u32, memo: u32) -> TaskRow {
    TaskRow {
        id: n,
        body: BodyRow {
            title: format!("Task {n}"),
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
        source: SourceRow::Memo(memo),
        created: 100,
        changed: 100,
        remote_id: String::new(),
        link: None,
    }
}

fn commit(seq: u64, n: u32) -> Record {
    Record {
        src: None,
        cmd: None,
        seq,
        at: 1_760_000_000 + seq as i64,
        op: Op::Commit {
            memo: MemoRow {
                memo: n,
                title: format!("Memo {n}"),
                summary: vec![],
                labels: vec![],
                people: vec![],
                projects: vec![],
                tasks: vec![n],
                events: vec![],
                changes: vec![],
                notes: vec![],
                model: "test-model".to_owned(),
                schema: 2,
                at: 200,
                usage: None,
            },
            outcome: Outcome {
                tasks: vec![task_row(n, n)],
                ..Outcome::default()
            },
        },
    }
}

/// Recordings 1 to 3; memos 1 and 2 are organised, each made one task.
fn card() -> MemVfs {
    let mut card = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    for (seq, n) in [(1, 1), (2, 2)] {
        agenda::append(&mut card, &commit(seq, n)).expect("appended");
    }
    card
}

fn device() -> World {
    let mut world = World::new(boot(true, true), Some(card()));
    world.store_latency = ms(150);
    world.start();
    world.run_for(ms(1_000));
    assert!(world.app.agenda().is_some(), "the agenda is in memory");
    world
}

fn ticket(n: u32) -> Ticket {
    Ticket::new(n)
}

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).unwrap()
}

fn form(title: &str) -> TaskForm {
    TaskForm {
        title: title.to_owned(),
        description: String::new(),
        project: 1,
        tags: vec![],
        priority: 3,
        due_date: None,
        due_time: None,
        reminders: vec![],
        done: false,
    }
}

fn request(world: &mut World, n: u32, event: WebEvent) -> Option<WebReply> {
    world.request(event);
    world.run_for(ms(600));
    world.reply_to(ticket(n))
}

fn on_card(world: &World, n: u32) -> bool {
    world.card().contents(&recording_path(id(n))).is_some()
}

#[test]
fn an_edit_is_saved_on_the_card_and_a_stale_second_one_is_refused() {
    let mut world = device();
    let task = TaskId::new(1).unwrap();
    let edit = |n: u32, seen: i64, title: &str| WebEvent::Edit {
        ticket: ticket(n),
        edit: Box::new(Edit::Task {
            id: task,
            seen: UnixSecs::new(seen),
            form: form(title),
        }),
    };
    let before = world.card().snapshot();
    let reply = request(&mut world, 1, edit(1, 100, "Renamed"));
    assert_eq!(reply, Some(WebReply::Saved));
    assert_ne!(world.card().snapshot(), before, "the journal grew");
    let agenda = world.app.agenda().unwrap();
    assert_eq!(
        agenda.text(agenda.task(task).unwrap().body.title),
        "Renamed"
    );

    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    let agenda = back.app.agenda().expect("loaded after the power cut");
    assert_eq!(
        agenda.text(agenda.task(task).unwrap().body.title),
        "Renamed"
    );

    // the other tab still shows the first stamp
    let reply = request(&mut world, 2, edit(2, 100, "Third"));
    assert_eq!(reply, Some(WebReply::ChangedSince));
    let agenda = world.app.agenda().unwrap();
    assert_eq!(
        agenda.text(agenda.task(task).unwrap().body.title),
        "Renamed"
    );
}

#[test]
fn a_memo_with_items_is_deleted_by_the_page_only_after_the_second_question() {
    let mut world = device();
    let reply = request(
        &mut world,
        1,
        WebEvent::DeleteRequested {
            ticket: ticket(1),
            id: id(2),
        },
    );
    assert_eq!(
        reply,
        Some(WebReply::HasItems {
            tasks: 1,
            events: 0
        })
    );
    assert!(on_card(&world, 2), "nothing was deleted yet");

    let reply = request(
        &mut world,
        2,
        WebEvent::DeleteMemo {
            ticket: ticket(2),
            id: id(2),
            keep_items: true,
        },
    );
    assert_eq!(reply, Some(WebReply::Deleted));
    assert!(!on_card(&world, 2) && on_card(&world, 1));
    let journal = world
        .card()
        .contents(nota_core::card_path!("DATA/LOG.JSL"))
        .expect("journal");
    assert!(
        String::from_utf8(journal)
            .unwrap()
            .contains(r#""src":"page","op":"memo.delete""#),
        "the page's delete says so"
    );

    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    let agenda = back.app.agenda().expect("loaded");
    assert!(agenda.memo(id(2)).is_none(), "the memo's result is gone");
    assert!(agenda.memo(id(1)).is_some());
    let kept = agenda.task(TaskId::new(2).unwrap()).expect("kept");
    assert_eq!(kept.source, Source::Deleted, "source deleted");
}

#[test]
fn deleting_the_items_with_the_memo_removes_them_from_the_card_too() {
    let mut world = device();
    let reply = request(
        &mut world,
        1,
        WebEvent::DeleteMemo {
            ticket: ticket(1),
            id: id(1),
            keep_items: false,
        },
    );
    assert_eq!(reply, Some(WebReply::Deleted));
    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    let agenda = back.app.agenda().expect("loaded");
    assert!(agenda.task(TaskId::new(1).unwrap()).is_none());
    assert!(agenda.task(TaskId::new(2).unwrap()).is_some());
}

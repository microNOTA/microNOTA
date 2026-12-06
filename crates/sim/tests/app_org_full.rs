// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! A full agenda ends the retries and shows a toast: the agenda holds `P_CAPACITY` tasks, two
//! recorded memos are transcribed and organised in one session, in the real `App`, store and card,
//! the service and the model scripted.

mod common;

use common::org::{
    agenda_of, memo_op, org_sends, project_op, seed, settle, task_named, unstarted_org_device,
    woken_later, MONDAY,
};
use common::{id, queue_on, recording_bytes, state_of, transcript_of};
use nota_core::agenda::edit::{Edit, ProjectEdit, TaskForm};
use nota_core::agenda::journal::Op;
use nota_core::organise::answer::OrgReason;
use nota_core::organise::queue::OrgState;
use nota_core::organise::rounds::Wire;
use nota_core::params::{P_CAPACITY, P_WEB_SYNC};
use nota_core::transcribe::state::MemoState;
use nota_core::view::{ToastView, ViewModel};
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_core::ToastKind;
use nota_sim::model::draft;
use nota_sim::{card_with, ms, World};
use nota_storage::MemVfs;

/// Memos 1 to 20 hold `P_CAPACITY` tasks between them (100 each); memos 21 and 22 wait for their
/// transcript.
const SEEDED: u32 = 20;

fn full_card() -> MemVfs {
    let per_memo = P_CAPACITY.tasks / SEEDED;
    let mut recordings: Vec<(u32, u64)> = (1..=SEEDED).map(|n| (n, 3_200)).collect();
    recordings.extend([(21, recording_bytes(5)), (22, recording_bytes(5))]);
    let mut card = card_with(&recordings);
    let projects = (2..=P_CAPACITY.projects + 1).map(|p| project_op(p, &format!("Project {p}")));
    let memos: Vec<Op> = (1..=SEEDED)
        .map(|memo| {
            let titles: Vec<(u32, String)> = (0..per_memo)
                .map(|k| {
                    let n = (memo - 1) * per_memo + k + 1;
                    (n, format!("Seeded task {n}"))
                })
                .collect();
            let tasks: Vec<(u32, &str)> = titles.iter().map(|(n, t)| (*n, t.as_str())).collect();
            memo_op(memo, &tasks, &[])
        })
        .collect();
    seed(&mut card, projects.chain(memos));
    queue_on(&mut card, &[21, 22]);
    card
}

fn full_world() -> World {
    let mut world = unstarted_org_device(full_card(), MONDAY, true, true);
    for (n, words) in [(21, "Buy stamps"), (22, "Buy envelopes")] {
        world
            .service
            .script(id(n), [nota_sim::Reply::Text(words.to_owned())]);
        script_task(&mut world, n, words);
    }
    world
}

fn script_task(world: &mut World, n: u32, title: &str) {
    world.model.script(
        id(n),
        1,
        [nota_sim::Said::Round1(
            nota_core::organise::schema::Round1 {
                tasks: vec![draft::task(title)],
                ..draft::round1(title)
            },
        )],
    );
}

fn full_session() -> World {
    let mut world = full_world();
    world.start();
    world.run_for(ms(600_000));
    world
}

fn ticket(n: u32) -> Ticket {
    Ticket::new(n)
}

fn request(world: &mut World, n: u32, event: WebEvent) -> WebReply {
    world.request(event);
    world.run_for(P_WEB_SYNC);
    let replies = world.replies.entries_snapshot();
    replies
        .iter()
        .find(|r| r.item.0 == ticket(n))
        .unwrap_or_else(|| panic!("no reply to ticket {n}"))
        .item
        .1
}

fn task_form(title: &str) -> TaskForm {
    TaskForm {
        title: title.to_owned(),
        description: String::new(),
        project: 1,
        tags: vec![],
        priority: 0,
        due_date: None,
        due_time: None,
        reminders: vec![],
        done: false,
    }
}

/// How many times the toast `kind` came up: the frames that show it with the countdown full (a
/// toast that replaces the same kind draws a full countdown again).
fn toasts_shown(world: &World, kind: &ToastKind) -> usize {
    world
        .frames
        .items()
        .iter()
        .filter(|frame| {
            matches!(frame, ViewModel::Toast { toast, .. }
                if toast.kind == *kind && toast.countdown == Some(ToastView::FULL))
        })
        .count()
}

fn sends_of(world: &World, n: u32) -> usize {
    org_sends(world).iter().filter(|s| s.0 == n).count()
}

#[test]
fn the_first_refusal_ends_the_memos_tries_and_nothing_is_lost_or_created() {
    let world = full_session();
    assert_eq!(state_of(&world, 21), MemoState::Done);
    assert_eq!(state_of(&world, 22), MemoState::Done);
    assert_eq!(
        transcript_of(&world, 21).as_deref(),
        Some("Buy stamps"),
        "the transcript stays"
    );
    assert_eq!(
        (sends_of(&world, 21), sends_of(&world, 22)),
        (1, 1),
        "one paid request each: the refused commit is not a try"
    );
    assert!(
        org_sends(&world).iter().all(|s| s.2 == Wire::Round1),
        "no follow-up either"
    );
    for n in [21, 22] {
        assert_eq!(
            world.app.org().state(id(n)),
            OrgState::Failed(OrgReason::AgendaFull),
            "memo {n}"
        );
    }
    let agenda = agenda_of(&world);
    assert_eq!(
        agenda.tasks().len(),
        P_CAPACITY.tasks as usize,
        "nothing created"
    );
    assert!(task_named(&world, "Buy stamps").is_none());
    assert!(
        task_named(&world, "Seeded task 1").is_some(),
        "nothing dropped"
    );
    assert_eq!(
        world
            .card()
            .contents(nota_core::card_path!("ORG/R0000021.OGS"))
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .and_then(|t| t.trim_end().rsplit('|').next().map(str::to_owned))
            .as_deref(),
        Some("Agenda full"),
        "persisted as the reason"
    );
}

#[test]
fn the_toast_shows_once_for_the_session_however_many_memos_are_refused() {
    let world = full_session();
    assert_eq!(
        toasts_shown(&world, &ToastKind::AgendaFull),
        1,
        "two memos refused, one toast"
    );
}

#[test]
fn the_next_wake_does_not_ask_the_model_again() {
    let world = full_session();
    let mut back = woken_later(&world, MONDAY);
    back.run_for(ms(300_000));
    assert!(
        org_sends(&back).is_empty(),
        "the failed memos are not queued: {:?}",
        org_sends(&back)
    );
    assert_eq!(
        back.app.org().state(id(21)),
        OrgState::Failed(OrgReason::AgendaFull)
    );
}

#[test]
fn the_page_is_told_the_agenda_is_full_and_a_freed_slot_takes_the_new_task() {
    let mut world = full_session();
    let refused = request(
        &mut world,
        1,
        edit(1, Edit::NewTask(task_form("One too many"))),
    );
    assert_eq!(refused, WebReply::Full, "not the bare failure");
    let first = task_named(&world, "Seeded task 1").unwrap();
    let deleted = request(
        &mut world,
        2,
        edit(
            2,
            Edit::TaskDelete {
                id: first.id,
                seen: first.changed,
            },
        ),
    );
    assert_eq!(deleted, WebReply::Saved);
    let taken = request(
        &mut world,
        3,
        edit(3, Edit::NewTask(task_form("One too many"))),
    );
    assert_eq!(taken, WebReply::SavedAs(2001), "a freed slot");
}

#[test]
fn a_new_project_beyond_the_limit_is_told_full_by_the_planner() {
    let mut world = full_session();
    let new = Edit::Project(ProjectEdit::New {
        title: "One too many".to_owned(),
        description: String::new(),
    });
    assert_eq!(request(&mut world, 1, edit(1, new)), WebReply::Full);
}

#[test]
fn a_freed_slot_lets_the_pages_organise_action_succeed() {
    let mut world = full_session();
    let first = task_named(&world, "Seeded task 1").unwrap();
    let deleted = request(
        &mut world,
        1,
        edit(
            1,
            Edit::TaskDelete {
                id: first.id,
                seen: first.changed,
            },
        ),
    );
    assert_eq!(deleted, WebReply::Saved);
    script_task(&mut world, 21, "Buy stamps");
    let reply = request(
        &mut world,
        2,
        WebEvent::ProcessAgain {
            ticket: ticket(2),
            id: id(21),
        },
    );
    assert_eq!(reply, WebReply::Saved);
    settle(&mut world);
    world.run_for(ms(300_000));
    assert_eq!(world.app.org().state(id(21)), OrgState::Organised);
    assert!(task_named(&world, "Buy stamps").is_some());
    assert_eq!(agenda_of(&world).tasks().len(), P_CAPACITY.tasks as usize);
    assert_eq!(
        world.app.org().state(id(22)),
        OrgState::Failed(OrgReason::AgendaFull),
        "the other memo waits for its own organise action"
    );
    assert_eq!(
        sends_of(&world, 21),
        2,
        "the page's action is one more paid request"
    );
}

#[test]
fn the_page_trying_again_while_still_full_fails_again_and_shows_the_toast_of_its_own_session() {
    let mut world = full_session();
    assert_eq!(toasts_shown(&world, &ToastKind::AgendaFull), 1);
    script_task(&mut world, 21, "Buy stamps");
    let reply = request(
        &mut world,
        1,
        WebEvent::ProcessAgain {
            ticket: ticket(1),
            id: id(21),
        },
    );
    assert_eq!(reply, WebReply::Saved);
    settle(&mut world);
    world.run_for(ms(300_000));
    assert_eq!(
        world.app.org().state(id(21)),
        OrgState::Failed(OrgReason::AgendaFull)
    );
    assert_eq!(sends_of(&world, 21), 2, "no retry loop inside the session");
    assert_eq!(
        toasts_shown(&world, &ToastKind::AgendaFull),
        2,
        "one per session"
    );
}

fn edit(n: u32, edit: Edit) -> WebEvent {
    WebEvent::Edit {
        ticket: ticket(n),
        edit: Box::new(edit),
    }
}

#[test]
fn the_status_keeps_the_class_and_time_of_the_refusal_through_a_reboot() {
    use nota_core::organise::answer::OrgFailureClass;
    let world = full_session();
    let failure = world.app.org_last_failure().expect("a kept failure");
    assert_eq!(failure.class, OrgFailureClass::Memo(OrgReason::AgendaFull));
    assert!(
        failure.at.is_some_and(|at| at.get() >= MONDAY),
        "{failure:?}"
    );
    let back = woken_later(&world, MONDAY);
    assert_eq!(
        back.app.org_last_failure(),
        Some(failure),
        "it survives the sleep"
    );
}

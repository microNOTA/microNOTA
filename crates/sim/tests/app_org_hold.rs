// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! A follow-up waits for the older memos of the session: two memos recorded offline and transcribed
//! newest first, in the real `App`, store and card, the service and the model scripted.

mod common;

use common::org::{agenda_of, changes_of, org_sends, task_named, MONDAY};
use common::{id, queue_on, recording_bytes, state_of, transcript_of};
use nota_core::agenda::journal::Op;
use nota_core::agenda::model::ChangeKind;
use nota_core::organise::queue::{OrgState, Stored};
use nota_core::organise::rounds::Wire;
use nota_core::organise::schema::{ChangeKind as Draft, ChangeMatch, Round1};
use nota_core::params::{P_ORG_TRIES, P_TX_AWAKE_MAX, P_TX_TRIES};
use nota_core::transcribe::state::{MemoState, Reason};
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_sim::model::draft;
use nota_sim::{card_with, ms, Radio, Reply, Said, World};
use nota_storage::{agenda, transcript, MemVfs};

/// Recordings 1 (long: its upload takes a while) and 2, both waiting for their transcript.
fn two_untranscribed() -> MemVfs {
    let mut card = card_with(&[(1, recording_bytes(120)), (2, recording_bytes(5))]);
    queue_on(&mut card, &[1, 2]);
    card
}

fn commit_order(world: &World) -> Vec<u32> {
    let mut card = world.card().clone();
    agenda::load(&mut card)
        .expect("the journal")
        .records
        .iter()
        .filter_map(|r| match &r.op {
            Op::Commit { memo, .. } => Some(memo.memo),
            _ => None,
        })
        .collect()
}

/// Memo 1 says "Call the dentist" (a task), memo 2 "The dentist call is done" (a change, the follow-up
/// names candidate 1). The transcription takes memo 2 first.
fn dentist_world(parallel: Option<u8>) -> World {
    dentist_world_where(
        parallel,
        Reply::Text("Call the dentist".to_owned()),
        draft::clear(0, 1),
    )
}

/// The same, memo 1 getting `reply` from the service and memo 2's follow-up answering `verdict`.
fn dentist_world_where(parallel: Option<u8>, reply: Reply, verdict: ChangeMatch) -> World {
    let mut world = org_device_unstarted(two_untranscribed());
    if let Some(n) = parallel {
        world.app.set_org_parallel(n);
    }
    world.service.script(id(1), [reply]);
    world
        .service
        .script(id(2), [Reply::Text("The dentist call is done".to_owned())]);
    world.model.script(
        id(1),
        1,
        [Said::Round1(Round1 {
            tasks: vec![draft::task("Call the dentist")],
            ..draft::round1("Dentist")
        })],
    );
    world.model.script(
        id(2),
        1,
        [Said::Round1(Round1 {
            changes: vec![draft::change(Draft::Done, "the dentist call")],
            ..draft::round1("Dentist done")
        })
        .after(ms(100))],
    );
    world.model.script(id(2), 2, [draft::follow_up([verdict])]);
    world
}

fn org_device_unstarted(card: MemVfs) -> World {
    common::org::unstarted_org_device(card, MONDAY, true, true)
}

fn the_dentist_call_is_done(world: &World) {
    let requests = world.model.requests();
    let follow_up = requests
        .iter()
        .find(|r| r.wire == Wire::FollowUp)
        .expect("memo 2's follow-up");
    assert_eq!(
        follow_up.number_of("Call the dentist"),
        Some(1),
        "memo 1's task was a candidate when the follow-up was built"
    );
    assert!(task_named(world, "Call the dentist").unwrap().done);
    assert_eq!(changes_of(world), [(2, ChangeKind::Done, false)]);
    assert_eq!(commit_order(world), [1, 2], "oldest first");
}

#[test]
fn a_later_memo_transcribed_first_waits_for_the_earlier_one_and_still_finds_its_task() {
    let mut world = dentist_world(None);
    world.start();
    world.run_for(ms(300_000));
    assert_eq!(state_of(&world, 1), MemoState::Done);
    assert_eq!(state_of(&world, 2), MemoState::Done);
    let sends = org_sends(&world);
    let first_of_1 = sends.iter().position(|s| *s == (1, 1, Wire::Round1));
    let follow_up_of_2 = sends.iter().position(|s| *s == (2, 2, Wire::FollowUp));
    assert!(
        first_of_1 < follow_up_of_2,
        "memo 1's first round goes out before memo 2's follow-up: {sends:?}"
    );
    the_dentist_call_is_done(&world);
    assert_eq!(world.app.org().state(id(1)), OrgState::Organised);
    assert_eq!(world.app.org().state(id(2)), OrgState::Organised);
}

#[test]
fn the_first_round_of_the_later_memo_is_never_held() {
    let mut world = dentist_world(None);
    world.start();
    world.run_for(ms(300_000));
    let requests = world.model.requests();
    let at = |job: u32, wire: Wire| {
        requests
            .iter()
            .find(|r| r.job == id(job) && r.wire == wire)
            .map(|r| r.at)
            .expect("the request")
    };
    assert!(
        at(2, Wire::Round1) < at(1, Wire::Round1),
        "memo 2 was transcribed first and its first round went out at once"
    );
    assert!(at(1, Wire::Round1) < at(2, Wire::FollowUp));
}

#[test]
fn with_two_slots_the_commits_still_go_oldest_first_and_the_follow_up_still_waits() {
    let mut world = dentist_world(Some(2));
    world.start();
    world.run_for(ms(300_000));
    the_dentist_call_is_done(&world);
}

#[test]
fn an_older_memo_whose_transcription_fails_for_good_releases_the_follow_up() {
    let mut world = dentist_world_where(
        None,
        Reply::Rejected(Reason::RejectedAudio),
        draft::not_found(0),
    );
    world.start();
    world.run_for(ms(300_000));
    assert!(matches!(state_of(&world, 1), MemoState::Failed(_)));
    assert_eq!(state_of(&world, 2), MemoState::Done);
    let follow_ups: Vec<_> = org_sends(&world)
        .into_iter()
        .filter(|s| s.2 == Wire::FollowUp)
        .collect();
    assert_eq!(
        follow_ups,
        [(2, 2, Wire::FollowUp)],
        "the follow-up was not lost"
    );
    assert_eq!(world.app.org().state(id(2)), OrgState::Organised);
    assert_eq!(
        changes_of(&world),
        [] as [(u32, ChangeKind, bool); 0],
        "no task of memo 1 exists, so the change finds nothing and is only a note"
    );
    assert!(transcript_of(&world, 1).is_none());
    assert!(agenda_of(&world).memo(id(2)).is_some());
}

fn ticket(n: u32) -> Ticket {
    Ticket::new(n)
}

#[test]
fn an_older_memo_whose_tries_are_used_up_releases_the_follow_up() {
    let transient = || Reply::Transient {
        status: 503,
        retry_after: None,
    };
    let mut world = dentist_world_where(None, transient(), draft::not_found(0));
    world
        .service
        .script(id(1), (1..P_TX_TRIES).map(|_| transient()));
    world.start();
    world.run_for(ms(600_000));
    assert_eq!(
        state_of(&world, 1),
        MemoState::Queued,
        "left for the next session"
    );
    assert_eq!(state_of(&world, 2), MemoState::Done);
    assert_eq!(world.app.org().state(id(2)), OrgState::Organised);
    assert_eq!(
        org_sends(&world)
            .iter()
            .filter(|s| s.2 == Wire::FollowUp)
            .count(),
        1,
        "memo 2 was not kept waiting for a memo that has no tries left"
    );
}

#[test]
fn a_delete_of_the_older_memo_while_the_follow_up_waits_releases_it() {
    let mut world = dentist_world_where(
        None,
        Reply::Text("Call the dentist".to_owned()),
        draft::not_found(0),
    );
    world.start();
    for _ in 0..60 {
        world.run_for(ms(1_000));
        if !org_sends(&world).is_empty() {
            break;
        }
    }
    world.run_for(ms(2_000));
    assert_eq!(
        org_sends(&world),
        [(2, 1, Wire::Round1)],
        "memo 2's first round is answered, memo 1 is still uploading"
    );
    assert!(transcript_of(&world, 1).is_none());
    world.request(WebEvent::DeleteRequested {
        ticket: ticket(1),
        id: id(1),
    });
    world.run_for(ms(120_000));
    assert_eq!(world.reply_to(ticket(1)), Some(WebReply::Deleted));
    assert!(
        org_sends(&world).contains(&(2, 2, Wire::FollowUp)),
        "the follow-up went out after the delete"
    );
    assert_eq!(world.app.org().state(id(2)), OrgState::Organised);
}

#[test]
fn a_wait_beyond_the_memos_budget_is_not_waited_and_the_follow_up_goes() {
    // 500 s of waiting does not fit the memo's 600 s with another try after it, so memo 1 is done
    // for the session at its first failure; nothing holds memo 2's follow-up.
    let slow = || Reply::Transient {
        status: 503,
        retry_after: Some(ms(500_000)),
    };
    let mut world = dentist_world_where(None, slow(), draft::not_found(0));
    world.service.script(id(1), [slow(), slow()]);
    world.start();
    world.run_for(P_TX_AWAKE_MAX.saturating_add(ms(60_000)));
    assert!(
        org_sends(&world).contains(&(2, 2, Wire::FollowUp)),
        "memo 2's follow-up went out: {:?}",
        org_sends(&world)
    );
    let tx = world.app.tx().queue();
    assert_eq!((tx.state(id(1)), tx.fails(id(1))), (MemoState::Queued, 1));
    assert_eq!(world.net.radio(), Radio::Off, "the session is over");
}

#[test]
fn an_older_memo_that_fails_in_organising_until_its_tries_are_used_up_releases_the_follow_up() {
    let mut card = card_with(&[1, 2].map(|n| (n, recording_bytes(5))));
    for (n, text) in [(1, "Call the dentist"), (2, "The dentist call is done")] {
        transcript::write_transcript(&mut card, id(n), text).expect("a transcript");
        let line = agenda::org_line(Stored::Queued, None);
        agenda::write_org_state(&mut card, id(n), &line).expect("a state line");
    }
    let mut world = org_device_unstarted(card);
    world
        .model
        .script(id(1), 1, (0..P_ORG_TRIES).map(|_| Said::Status(503)));
    world.model.script(
        id(2),
        1,
        [Said::Round1(Round1 {
            changes: vec![draft::change(Draft::Done, "the dentist call")],
            ..draft::round1("Dentist done")
        })],
    );
    world
        .model
        .script(id(2), 2, [draft::follow_up([draft::not_found(0)])]);
    world.start();
    world.run_for(ms(600_000));
    assert_eq!(world.app.org().state(id(1)), OrgState::Queued);
    assert_eq!(world.app.org().state(id(2)), OrgState::Organised);
    let sends = org_sends(&world);
    assert_eq!(
        sends.iter().filter(|s| **s == (1, 1, Wire::Round1)).count(),
        1,
        "memo 1 is not asked again in the session, memo 2 does not wait for it"
    );
    assert!(sends.contains(&(2, 2, Wire::FollowUp)), "{sends:?}");
}

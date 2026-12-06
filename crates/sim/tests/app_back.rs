// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! `RETRY`: a memo set aside is put back by hand on the device: the detail's row above `DELETE`, B
//! long, the toast `Queued`, the cursor on `PLAY`, the memo organised or transcribed in the next
//! session and, in web mode, at once; the same on an answer recording's question. The real `App`,
//! store and `STATS.JSN` on an in-memory card.

mod common;

use common::org::{memo_op, org_device, seed, unstarted_org_device, MONDAY};
use common::{
    id, last_frame, long, open_detail, queue_on, recording_bytes, short, state_of, toast_frames,
    transcript_of, tx_world, uploads,
};
use nota_core::agenda::journal::{ItemRow, Op, PendingRow, QuestionRow};
use nota_core::app::Screen;
use nota_core::nav::Label;
use nota_core::organise::answer::OrgReason;
use nota_core::organise::queue::{OrgState, Stored as OrgStored};
use nota_core::transcribe::answer::{Class, NetKind};
use nota_core::transcribe::state::{MemoState, Reason, Stored, StoredState};
use nota_core::view::{MemoDetailView, Preview, QuestionItem, ToastKind, ViewModel};
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_core::Button;
use nota_sim::model::draft;
use nota_sim::{card_with, ms, Said, World};
use nota_storage::{agenda, transcript, MemVfs, Persistence};

fn timeout() -> Class {
    Class::Net(NetKind::Timeout)
}

fn tx_aside() -> MemoState {
    MemoState::SetAside(Reason::Transient(timeout()))
}

/// Memo 1: five seconds of audio, set aside in transcription.
fn aside_card() -> MemVfs {
    let mut card = card_with(&[(1, recording_bytes(5))]);
    let line = Stored::new(
        StoredState::SetAside(Reason::Transient(timeout())),
        None,
        "",
    );
    transcript::write_state(&mut card, id(1), &line).expect("a state line");
    card
}

fn detail_of(world: &World) -> MemoDetailView {
    match last_frame(world) {
        ViewModel::MemoDetail(view) => view,
        ViewModel::Toast { under, .. } => match *under {
            ViewModel::MemoDetail(view) => view,
            other => panic!("no detail under the toast: {other:?}"),
        },
        other => panic!("no detail: {other:?}"),
    }
}

fn b_long(world: &World) -> Option<Label> {
    world.app.labels().b[1]
}

/// On the detail of the set-aside memo with the cursor on `RETRY`.
fn on_retry(world: &mut World) {
    open_detail(world);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    short(world, Button::B);
    assert_eq!(b_long(world), Some(Label::Retry));
}

#[test]
fn a_set_aside_memo_has_a_retry_stop_between_play_and_delete() {
    let mut world = tx_world(aside_card(), true);
    world.run_for(ms(3_000));
    assert_eq!(state_of(&world, 1), tx_aside());
    assert_eq!(
        uploads(&world),
        [],
        "a set-aside memo is never sent by itself"
    );
    open_detail(&mut world);
    let view = detail_of(&world);
    assert!(view.retry());
    assert_eq!(view.preview, Preview::State(tx_aside()));
    assert_eq!(b_long(&world), Some(Label::Play));
    short(&mut world, Button::B);
    assert_eq!(b_long(&world), Some(Label::Retry));
    short(&mut world, Button::B);
    assert_eq!(b_long(&world), Some(Label::Del));
    short(&mut world, Button::B);
    assert_eq!(b_long(&world), Some(Label::Play), "three stops, wrapping");
    short(&mut world, Button::A);
    assert_eq!(b_long(&world), Some(Label::Del));
}

#[test]
fn a_memo_that_is_not_set_aside_has_no_retry_stop() {
    let mut card = card_with(&[(1, recording_bytes(5))]);
    queue_on(&mut card, &[1]);
    let mut world = tx_world(card, false);
    world.run_for(ms(3_000));
    open_detail(&mut world);
    assert!(!detail_of(&world).retry());
    short(&mut world, Button::B);
    assert_eq!(b_long(&world), Some(Label::Del));
}

#[test]
fn retry_queues_the_memo_with_a_clean_count_and_the_next_session_sends_it() {
    let mut world = tx_world(aside_card(), true);
    world.run_for(ms(3_000));
    on_retry(&mut world);
    long(&mut world, Button::B);
    assert_eq!(toast_frames(&world), [ToastKind::Queued]);
    assert_eq!(
        state_of(&world, 1),
        MemoState::Queued,
        "the state line is written"
    );
    assert_eq!(world.app.tx().queue().fails(id(1)), 0);
    let view = detail_of(&world);
    assert!(!view.retry(), "no row once it is queued");
    assert_eq!(view.cursor, 0, "the cursor goes to PLAY, not to DELETE");
    assert_eq!(b_long(&world), Some(Label::Play));
    world.run_for(ms(10_000));
    assert_eq!(
        uploads(&world),
        [],
        "RETRY itself asks for no session outside web mode"
    );
    assert_eq!(world.net.radio(), nota_sim::Radio::Off);

    let mut next = world.wake(Persistence::Written);
    next.net.in_range = vec![nota_sim::home()];
    next.start();
    next.run_for(ms(60_000));
    assert_eq!(uploads(&next), [(1, 0)], "the next session sends it");
    assert_eq!(state_of(&next, 1), MemoState::Done);
    assert_eq!(
        transcript_of(&next, 1).as_deref(),
        Some("Transcript of memo 1.")
    );
}

#[test]
fn in_web_mode_on_the_home_network_the_memo_is_worked_at_once() {
    let mut world = World::new(common::boot(true, false), Some(aside_card()));
    world.net.in_range = vec![nota_sim::home()];
    world
        .settings
        .clone()
        .with_transcribe(true)
        .with_api_key(common::KEY)
        .with_organise(false);
    world.tx_cooldown = Some(nota_core::UnixSecs::new(1_760_000_000 + 900));
    world.start();
    world.run_for(ms(1_000));
    common::chord_short(&mut world);
    world.run_for(ms(10_000));
    assert_eq!(
        uploads(&world),
        [],
        "set aside: web mode does not send it either"
    );
    common::chord_short(&mut world);
    on_retry(&mut world);
    long(&mut world, Button::B);
    world.run_for(ms(30_000));
    assert_eq!(uploads(&world), [(1, 0)], "over web mode's open connection");
    assert_eq!(state_of(&world, 1), MemoState::Done);
    assert_eq!(common::starts(&world), 0, "no session of its own");
}

// --- the page's process again -----------------------

fn failed_card() -> MemVfs {
    let mut card = card_with(&[(1, recording_bytes(5))]);
    let line = Stored::new(StoredState::Failed(Reason::RejectedAudio), None, "");
    transcript::write_state(&mut card, id(1), &line).expect("a state line");
    card
}

/// Web mode on the home network with transcribing and organising on, and memo 1 in `card`.
fn web_world(card: MemVfs) -> World {
    let mut world = unstarted_org_device(card, MONDAY, true, true);
    world
        .model
        .script(id(1), 1, [Said::Round1(draft::round1("Dentist"))]);
    world.start();
    world.run_for(ms(1_500));
    common::chord_short(&mut world);
    world.run_for(ms(10_000));
    world
}

fn process_again(world: &mut World, n: u32) -> Option<WebReply> {
    world.request(WebEvent::ProcessAgain {
        ticket: Ticket::new(n),
        id: id(1),
    });
    world.run_for(ms(120_000));
    world.reply_to(Ticket::new(n))
}

#[test]
fn process_again_transcribes_and_organises_over_the_open_connection() {
    for card in [failed_card(), aside_card()] {
        let mut world = web_world(card);
        assert_eq!(
            uploads(&world),
            [],
            "failed or set aside: not sent by itself"
        );
        assert_ne!(state_of(&world, 1), MemoState::Done);
        assert_eq!(process_again(&mut world, 1), Some(WebReply::Saved));
        assert_eq!(uploads(&world), [(1, 0)], "over web mode's open connection");
        assert_eq!(state_of(&world, 1), MemoState::Done, "the first icon");
        assert_eq!(
            world.app.org().state(id(1)),
            OrgState::Organised,
            "the second icon: the chain goes on over the same connection"
        );
        assert_eq!(common::starts(&world), 0, "no session of its own");
        assert_eq!(process_again(&mut world, 2), Some(WebReply::Failed));
        assert_eq!(uploads(&world), [(1, 0)], "nothing is sent again");
    }
}

// --- organising -------------------------------------------------------------------------------

fn org_aside() -> OrgState {
    OrgState::SetAside(OrgReason::Transient(timeout()))
}

/// Memos 1 and 2 with a transcript each; memo 1 organise-set-aside, memo 2 queued.
fn org_aside_card() -> MemVfs {
    let mut card = MemVfs::new();
    for n in [1, 2] {
        let pcm = recording_bytes(30);
        let mut bytes = nota_core::wav::encode_header(pcm as u32).to_vec();
        bytes.resize(44 + pcm as usize, 0);
        card.put(
            &format!("{}/{}", nota_core::card_root!(), id(n).file_name()),
            &bytes,
        );
        transcript::write_transcript(&mut card, id(n), "Call the dentist").expect("a transcript");
    }
    agenda::write_org_state(
        &mut card,
        id(1),
        &agenda::org_line(OrgStored::SetAside(OrgReason::Transient(timeout())), None),
    )
    .expect("a state line");
    card
}

#[test]
fn an_organise_set_aside_memo_says_so_and_retry_puts_it_back_for_the_next_session() {
    let mut world = unstarted_org_device(org_aside_card(), MONDAY, true, true);
    world
        .model
        .script(id(1), 1, [Said::Round1(draft::round1("Dentist"))]);
    world.start();
    world.run_for(ms(60_000));
    assert_eq!(
        world.app.org().state(id(1)),
        org_aside(),
        "never tried by itself"
    );
    // the newest memo (2) is first in the list: step to memo 1 and open it
    common::open_memos(&mut world);
    short(&mut world, Button::B);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    let view = detail_of(&world);
    assert!(view.retry(), "the transcript gives way to the state line");
    assert_eq!(
        view.preview,
        Preview::OrganiseFailed(OrgReason::Transient(timeout()))
    );
    short(&mut world, Button::B);
    assert_eq!(b_long(&world), Some(Label::Retry));
    long(&mut world, Button::B);
    assert_eq!(toast_frames(&world).last(), Some(&ToastKind::Queued));
    assert_eq!(world.app.org().state(id(1)), OrgState::Queued);
    assert_eq!(world.app.org().fails(id(1)), 0);
    assert!(!detail_of(&world).retry());

    let mut next = world.wake(Persistence::Written);
    next.net.in_range = vec![nota_sim::home()];
    next.utc_at_boot = Some(nota_core::UnixSecs::new(MONDAY + 7_200));
    next.model
        .script(id(1), 1, [Said::Round1(draft::round1("Dentist"))]);
    next.start();
    next.run_for(ms(120_000));
    assert_eq!(
        next.app.org().state(id(1)),
        OrgState::Organised,
        "organised in the next session"
    );
}

// --- an answer recording --------------------------------------------------------------------------

/// Memo 2's question, whose answer is recording 4: set aside in transcription.
fn answered_question() -> World {
    let mut card = card_with(&[1, 2, 3, 4].map(|n| (n, recording_bytes(30))));
    let Op::Commit { memo, mut outcome } =
        memo_op(2, &[(5, "Call the dentist"), (6, "Pay the dentist")], &[])
    else {
        unreachable!("memo_op makes a commit")
    };
    outcome.questions.push(QuestionRow {
        id: 1,
        memo: 2,
        text: "Which dentist task?".to_owned(),
        pending: PendingRow::Change {
            kind: nota_core::agenda::journal::ChangeKindRow::Done,
            phrase: "the dentist task".to_owned(),
            new_date: None,
            new_clock: None,
            origin: nota_core::agenda::journal::OriginRow::Unknown,
        },
        candidates: vec![ItemRow::Task(5), ItemRow::Task(6)],
        answer: Some(4),
        asked: 300,
        moment: None,
    });
    seed(&mut card, vec![Op::Commit { memo, outcome }]);
    let line = Stored::new(
        StoredState::SetAside(Reason::Transient(timeout())),
        None,
        "",
    );
    transcript::write_state(&mut card, id(4), &line).expect("a state line");
    org_device(card, MONDAY, true, false)
}

fn question_view(world: &World) -> nota_core::view::QuestionView {
    match last_frame(world) {
        ViewModel::Question(view) => view,
        ViewModel::Toast { under, .. } => match *under {
            ViewModel::Question(view) => view,
            other => panic!("no question under the toast: {other:?}"),
        },
        other => panic!("no question: {other:?}"),
    }
}

#[test]
fn an_answer_recording_set_aside_has_retry_on_its_question_and_puts_it_back() {
    let mut world = answered_question();
    long(&mut world, Button::B); // the Menu
    for _ in 0..8 {
        let ViewModel::Menu(menu) = last_frame(&world) else {
            panic!("the Menu is on show");
        };
        if menu.rows[menu.cursor].entry == nota_core::view::MenuEntry::Questions {
            break;
        }
        short(&mut world, Button::B);
    }
    long(&mut world, Button::B);
    world.run_for(ms(1_000));
    long(&mut world, Button::B); // the question
    let Screen::Question(question) = world.app.screen() else {
        panic!("a question: {:?}", world.app.screen());
    };
    let view = question_view(&world);
    assert_eq!(view.answer, nota_core::view::AnswerState::SetAside);
    assert_eq!(view.items, [QuestionItem::Retry, QuestionItem::Drop]);
    assert_eq!(b_long(&world), Some(Label::Retry));
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Question(question));
    assert_eq!(toast_frames(&world).last(), Some(&ToastKind::Queued));
    assert_eq!(state_of(&world, 4), MemoState::Queued);
    let view = question_view(&world);
    assert_eq!(
        view.answer,
        nota_core::view::AnswerState::Waiting,
        "Answer waiting"
    );
    assert_eq!(view.items[0], QuestionItem::Play);
    assert_eq!(view.cursor, 0);
}

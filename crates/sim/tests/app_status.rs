// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The status view survives deep sleep: the real `App`, store and `STATS.JSN` on an in-memory card;
//! a "deep sleep" is the same card in a new `World`.

mod common;

use common::org::{unstarted_org_device, woken_later, MONDAY};
use common::{chord_short, id, open_detail, queue_on, recording_bytes, state_of};
use nota_core::format::StatusWord;
use nota_core::organise::answer::OrgFailureClass;
use nota_core::organise::queue::{OrgState, Stored};
use nota_core::params::{P_SET_ASIDE, P_TX_AWAKE_MAX};
use nota_core::transcribe::answer::{Class, NetKind};
use nota_core::transcribe::state::MemoState;
use nota_core::view::{CardBody, ViewModel};
use nota_core::UnixSecs;
use nota_sim::model::draft;
use nota_sim::{card_with, home, ms, Reply, Said};
use nota_storage::{agenda, transcript, MemVfs, Persistence};

/// A memo with a transcript and a queued organise state, as an earlier session left it.
fn ready(card: &mut MemVfs, n: u32) {
    let pcm = recording_bytes(30);
    let mut bytes = nota_core::wav::encode_header(pcm as u32).to_vec();
    bytes.resize(44 + pcm as usize, 0);
    card.put(
        &format!("{}/{}", nota_core::card_root!(), id(n).file_name()),
        &bytes,
    );
    transcript::write_transcript(card, id(n), "Call the dentist").expect("a transcript");
    let line = agenda::org_line(Stored::Queued, None);
    agenda::write_org_state(card, id(n), &line).expect("a state line");
}

#[test]
fn a_transcript_stored_and_a_deep_sleep_later_the_status_has_the_time() {
    // The time was in RAM and the status said `Never` after every sleep
    let mut card = card_with(&[(1, recording_bytes(5))]);
    queue_on(&mut card, &[1]);
    let mut world = unstarted_org_device(card, MONDAY, false, true);
    world.start();
    world.run_for(ms(60_000));
    assert_eq!(state_of(&world, 1), MemoState::Done);
    let done = world
        .app
        .tx_status()
        .last_done
        .expect("set when the transcript was stored");
    let back = woken_later(&world, MONDAY);
    assert_eq!(
        back.app.tx_status().last_done,
        Some(done),
        "the time survives the sleep"
    );
}

#[test]
fn a_memo_hanging_in_three_sessions_is_set_aside_and_the_status_names_the_failure_after_a_reboot() {
    let mut card = MemVfs::new();
    ready(&mut card, 1);
    ready(&mut card, 2);
    let mut world = unstarted_org_device(card, MONDAY + 600, true, true);
    world.model.script(id(1), 1, [Said::Hang]);
    world.start();
    world.run_for(ms(300_000));
    for session in 2..=P_SET_ASIDE {
        assert_eq!(world.app.org().state(id(2)), OrgState::Organised);
        world = world.wake(Persistence::Synced);
        world.utc_at_boot = Some(UnixSecs::new(MONDAY + 600 + 3_600 * i64::from(session)));
        world.net.in_range = vec![home()];
        world.store_latency = ms(100);
        let newer = 1 + session;
        ready(&mut world.card().clone(), newer);
        world.model.script(id(1), 1, [Said::Hang]);
        world
            .model
            .script(id(newer), 1, [Said::Round1(draft::round1("Done"))]);
        world.start();
        world.run_for(ms(300_000));
        assert_eq!(
            world.app.org().state(id(newer)),
            OrgState::Organised,
            "session {session}: the newer memo is organised"
        );
        assert!(
            world.now().get() < P_TX_AWAKE_MAX.get(),
            "session {session}"
        );
    }
    assert!(matches!(
        world.app.org().state(id(1)),
        OrgState::SetAside(_)
    ));
    let at_end = world.app.org_last_failure().expect("a failure in RAM");
    let back = woken_later(&world, MONDAY + 600);
    let kept = back.app.org_last_failure().expect("kept");
    assert_eq!(
        kept.class,
        OrgFailureClass::Retry(Class::Net(NetKind::Timeout)),
        "the hang is a timeout"
    );
    assert_eq!(
        kept.at, at_end.at,
        "the time of the failure, not the wake's"
    );
}

#[test]
fn a_memo_queued_after_a_cut_answer_says_it_will_retry_and_why_after_a_deep_sleep() {
    // The card named "Waiting for Wi-Fi" with the radio on; the class of the failure is the status
    // view's, kept on the card, so it is still there at the next wake
    let mut card = MemVfs::new();
    ready(&mut card, 1);
    let mut world = unstarted_org_device(card, MONDAY + 600, true, true);
    world.model.script(id(1), 1, [Said::Incomplete]);
    world.start();
    // long enough for the session to end by itself, however it ends (the status is written then)
    world.run_for(ms(1_000_000));
    assert_eq!(world.app.org().state(id(1)), OrgState::Queued);
    assert_eq!(world.app.org().fails(id(1)), 1, "one failed session");

    let mut back = woken_later(&world, MONDAY + 600);
    assert_eq!(back.app.org_retry_class(id(1)), Some(Class::Incomplete));
    open_detail(&mut back);
    chord_short(&mut back);
    chord_short(&mut back);
    let ViewModel::MemoCard(card) = back.app.view() else {
        panic!("the summary card");
    };
    assert_eq!(
        card.body,
        CardBody::State(StatusWord::WillRetry(Class::Incomplete)),
        "it will be retried, and why; not Waiting for Wi-Fi"
    );
}

#[test]
fn a_memo_not_tried_yet_waits_for_wifi() {
    let mut card = MemVfs::new();
    ready(&mut card, 1);
    let world = unstarted_org_device(card, MONDAY + 600, true, false);
    assert_eq!(world.app.org_retry_class(id(1)), None, "not tried yet");
    assert_eq!(StatusWord::queued(None), StatusWord::WaitingForWifi);
}

#[test]
fn a_memo_queued_after_a_service_error_says_it_will_retry_and_why_after_a_deep_sleep() {
    // the same for the transcription step: a 503 in every try of the session
    let mut card = card_with(&[(1, recording_bytes(5))]);
    queue_on(&mut card, &[1]);
    let mut world = unstarted_org_device(card, MONDAY, false, true);
    world.service.script(
        id(1),
        std::iter::repeat_with(|| Reply::Transient {
            status: 503,
            retry_after: None,
        })
        .take(8),
    );
    world.start();
    world.run_for(ms(1_000_000));
    assert_eq!(state_of(&world, 1), MemoState::Queued);

    let mut back = woken_later(&world, MONDAY);
    assert_eq!(back.app.tx_retry_class(id(1)), Some(Class::http(503)));
    open_detail(&mut back);
    chord_short(&mut back);
    let ViewModel::MemoCard(card) = back.app.view() else {
        panic!("the transcript card");
    };
    assert_eq!(
        card.body,
        CardBody::State(StatusWord::WillRetry(Class::http(503)))
    );
}

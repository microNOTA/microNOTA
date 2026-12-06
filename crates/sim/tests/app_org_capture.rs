// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! No organising request while a capture runs with web mode on: the memos stay queued, no try is
//! spent, no failure is shown, and organising goes on when the capture ends or web mode does. In
//! the real `App`, store and card, the service and the model scripted.

mod common;

use common::org::{org_ended, org_sends, unstarted_org_device, MONDAY};
use common::{
    chord_short, combo, id, queue_on, recording_bytes, start_recording, state_of, stop_recording,
    transcript_of,
};
use nota_core::app::Screen;
use nota_core::organise::queue::OrgState;
use nota_core::organise::rounds::Wire;
use nota_core::params::{P_WEB_IDLE, P_WEB_SYNC};
use nota_core::transcribe::state::MemoState;
use nota_core::web::{Ticket, WebEvent, WebReply, WebState};
use nota_sim::model::draft;
use nota_sim::{card_with, ms, Reply, Said, World};
use nota_storage::transcript;

fn script_memo(world: &mut World, n: u32, words: &str) {
    world.service.script(id(n), [Reply::Text(words.to_owned())]);
    world.model.script(
        id(n),
        1,
        [Said::Round1(nota_core::organise::schema::Round1 {
            tasks: vec![draft::task(words)],
            ..draft::round1(words)
        })],
    );
}

/// Memos 1 and 2 are transcribed and wait for the page's organise action; the device is on Home with web
/// mode running.
fn web_on_home() -> World {
    let mut card = card_with(&[(1, recording_bytes(5)), (2, recording_bytes(5))]);
    transcript::write_transcript(&mut card, id(1), "Call the dentist").expect("a transcript");
    transcript::write_transcript(&mut card, id(2), "Buy stamps").expect("a transcript");
    let mut world = unstarted_org_device(card, MONDAY, true, true);
    script_memo(&mut world, 1, "Call the dentist");
    script_memo(&mut world, 2, "Buy stamps");
    world.start();
    world.run_for(ms(1_500));
    combo(&mut world);
    world.run_for(ms(4_000));
    chord_short(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_ne!(world.app.web().state(), WebState::Off);
    world
}

fn sends_of(world: &World, n: u32) -> Vec<(u32, u8, Wire)> {
    org_sends(world).into_iter().filter(|s| s.0 == n).collect()
}

fn organise_from_the_page(world: &mut World, memo: u32) {
    world.request(WebEvent::ProcessAgain {
        ticket: Ticket::new(memo),
        id: id(memo),
    });
    world.run_for(P_WEB_SYNC);
    let replies = world.replies.entries_snapshot();
    let reply = replies
        .iter()
        .find(|r| r.item.0 == Ticket::new(memo))
        .expect("a reply")
        .item
        .1;
    assert_eq!(reply, WebReply::Saved);
}

#[test]
fn without_a_capture_the_page_s_organise_goes_out_with_web_mode_on() {
    let mut world = web_on_home();
    organise_from_the_page(&mut world, 1);
    world.run_for(ms(120_000));
    assert_eq!(org_sends(&world), [(1, 1, Wire::Round1)]);
    assert_eq!(world.app.org().state(id(1)), OrgState::Organised);
}

#[test]
fn a_capture_with_web_mode_on_holds_the_request_and_the_end_of_the_capture_lets_it_go() {
    let mut world = web_on_home();
    start_recording(&mut world);
    organise_from_the_page(&mut world, 1);
    world.run_for(ms(60_000));
    assert_eq!(world.app.screen(), Screen::Recording);
    assert!(
        org_sends(&world).is_empty(),
        "no request during the capture"
    );
    assert_eq!(world.app.org().state(id(1)), OrgState::Queued);
    assert!(world.app.org_last_failure().is_none(), "no failure shown");
    assert!(world.model.requests().is_empty());
    stop_recording(&mut world);
    world.run_for(ms(120_000));
    assert_eq!(sends_of(&world, 1), [(1, 1, Wire::Round1)]);
    assert_eq!(world.app.org().state(id(1)), OrgState::Organised);
    assert!(world.app.org_last_failure().is_none());
}

#[test]
fn web_mode_ending_during_the_capture_lets_the_request_go() {
    let mut world = web_on_home();
    start_recording(&mut world);
    organise_from_the_page(&mut world, 1);
    world.run_for(ms(30_000));
    assert!(org_sends(&world).is_empty());
    world.run_for(P_WEB_IDLE); // no visitor: web mode closes by itself, the capture goes on
    world.run_for(ms(60_000));
    assert_eq!(world.app.web().state(), WebState::Off);
    assert_eq!(world.app.screen(), Screen::Recording, "the capture goes on");
    assert_eq!(org_sends(&world), [(1, 1, Wire::Round1)]);
    assert_eq!(world.app.org().state(id(1)), OrgState::Organised);
}

#[test]
fn a_capture_without_web_mode_holds_nothing_back() {
    let mut card = card_with(&[(1, recording_bytes(5))]);
    queue_on(&mut card, &[1]);
    let mut world = unstarted_org_device(card, MONDAY, true, true);
    script_memo(&mut world, 1, "Call the dentist");
    world.start();
    world.run_for(ms(200));
    start_recording(&mut world);
    world.run_for(ms(120_000));
    assert_eq!(world.app.screen(), Screen::Recording);
    assert_eq!(
        transcript_of(&world, 1).as_deref(),
        Some("Call the dentist"),
        "the upload is not affected"
    );
    assert_eq!(state_of(&world, 1), MemoState::Done);
    assert_eq!(org_sends(&world), [(1, 1, Wire::Round1)]);
    assert_eq!(world.app.org().state(id(1)), OrgState::Organised);
    assert_eq!(org_ended(&world), 1, "one End, the session's own");
}

#[test]
fn a_request_in_flight_finishes_then_the_org_thread_ends_and_the_next_memo_waits_for_the_capture() {
    let mut world = web_on_home();
    world.model.script(
        id(1),
        1,
        [Said::Round1(nota_core::organise::schema::Round1 {
            tasks: vec![draft::task("Call the dentist")],
            ..draft::round1("Call the dentist")
        })
        .after(ms(20_000))],
    );
    organise_from_the_page(&mut world, 1);
    organise_from_the_page(&mut world, 2);
    start_recording(&mut world);
    world.run_for(ms(60_000));
    assert_eq!(world.app.screen(), Screen::Recording);
    assert_eq!(
        sends_of(&world, 1),
        [(1, 1, Wire::Round1)],
        "in flight before the capture"
    );
    assert!(
        sends_of(&world, 2).is_empty(),
        "memo 2 waits for the capture's end"
    );
    assert_eq!(world.app.org().state(id(1)), OrgState::Organised);
    assert_eq!(world.app.org().state(id(2)), OrgState::Queued);
    assert_eq!(
        org_ended(&world),
        1,
        "the thread and its connection went with the last answer"
    );
    assert!(
        world.app.org_last_failure().is_none(),
        "the parked thread's end is no failure"
    );
    stop_recording(&mut world);
    world.run_for(ms(120_000));
    assert_eq!(sends_of(&world, 2), [(2, 1, Wire::Round1)]);
    assert_eq!(world.app.org().state(id(2)), OrgState::Organised);
    assert!(world.app.org_last_failure().is_none());
}

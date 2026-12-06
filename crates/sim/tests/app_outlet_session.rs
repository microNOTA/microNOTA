// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The outlet in the session, end to end in virtual time: the real `App`, the sim's store on
//! `nota_storage::outbox`, the fake transcription service, the fake model and the fake n8n.

mod common;

use std::collections::BTreeSet;

use common::org::{agenda_of, org_sends, task_named};
use common::outlet::{
    deliveries, form, kinds, outlet_device, outlet_device_with, script_memo, started, state,
    web_on_home,
};
use common::{record, starts, state_of, uploads};
use nota_core::app::Effect;
use nota_core::organise::queue::OrgState;
use nota_core::outlet::answer::{Class, Problem};
use nota_core::outlet::sendtest::{SendTest, TestDone};
use nota_core::outlet::state::Note;
use nota_core::outlet::wire::{EventKind, Operation, RequestKind};
use nota_core::params::{P_OUT_TRIES, P_TX_AWAKE_MAX, P_TX_JOIN_COOLDOWN};
use nota_core::transcribe::session::TxCmd;
use nota_core::transcribe::state::MemoState;
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_sim::{card_with, home, ms, OutletSaid, Radio, Slot, World};
use nota_storage::Persistence;

/// The assertion every scenario ends on: the radio is off and the outlet's TLS client was never
/// open beside the transcription's or the organising one. The two of the session may be open
/// together (the session keeps both until it ends).
fn assert_alone_and_closed(world: &World) {
    assert_eq!(world.tls.beside_outlet(), 0);
    assert_eq!(world.tls.now(), 0, "every client is dropped");
    assert_eq!(world.net.radio(), Radio::Off);
}

/// The position of the first effect `pick` accepts, from `from` on.
fn at(effects: &[Effect], from: usize, pick: impl Fn(&Effect) -> bool) -> usize {
    from + effects[from..]
        .iter()
        .position(pick)
        .expect("the effect is there")
}

fn event_numbers(ids: &[&str]) -> Vec<u32> {
    ids.iter()
        .map(|id| id.rsplit('-').next().unwrap().parse().unwrap())
        .collect()
}

#[test]
fn one_session_transcribes_organises_and_then_delivers_in_order() {
    let mut world = started(outlet_device(card_with(&[]), true, true));
    script_memo(&mut world, 1, "Buy milk tomorrow");
    record(&mut world, 5);
    world.run_for(ms(120_000));

    assert_eq!(state_of(&world, 1), MemoState::Done);
    assert_eq!(world.app.org().state(common::id(1)), OrgState::Organised);
    assert!(task_named(&world, "Buy milk tomorrow").is_some());
    assert_eq!(
        kinds(&world),
        [
            (EventKind::MemoRecorded, None),
            (EventKind::MemoTranscribed, None),
            (EventKind::MemoOrganised, None),
            (EventKind::TaskChanged, Some(Operation::Created)),
        ],
        "the order of the events"
    );
    assert_eq!(starts(&world), 1, "one session");
    let ids = world.outlet.event_ids();
    assert_eq!(event_numbers(&ids), [1, 2, 3, 4], "in the outbox's order");
    assert!(
        ids.iter().all(|id| id.starts_with("5e1f0001-")),
        "the outbox's epoch"
    );

    // the order in the session: transcription, organising, then the outlet
    let fx = world.asked();
    let upload = at(&fx, 0, |e| matches!(e, Effect::Tx(TxCmd::Upload { .. })));
    let send = at(&fx, upload, |e| matches!(e, Effect::Org(_)));
    let close = at(&fx, send, |e| matches!(e, Effect::Tx(TxCmd::Close)));
    let deliver = at(&fx, close, |e| matches!(e, Effect::Tx(TxCmd::Deliver(_))));
    assert!(upload < send && send < close && close < deliver);
    assert_eq!(
        fx.iter()
            .filter(|e| matches!(e, Effect::Tx(TxCmd::Deliver(_))))
            .count(),
        1,
        "all four events in one request"
    );

    // the status shows the delivery
    let status = state(&world).status(true, world.app.outlet_waiting());
    assert_eq!(world.app.outlet_waiting(), 0);
    assert!(matches!(
        status.note,
        Note::Last {
            class: Class::Delivered,
            ..
        }
    ));
    assert_alone_and_closed(&world);
}

#[test]
fn with_transcribe_off_a_recording_still_starts_a_session_that_delivers_it() {
    let mut world = started(outlet_device(card_with(&[]), false, false));
    assert_eq!(starts(&world), 0, "nothing to send yet: no radio");
    record(&mut world, 3);
    world.run_for(ms(60_000));
    assert_eq!(starts(&world), 1, "the outbox starts a session");
    assert_eq!(kinds(&world), [(EventKind::MemoRecorded, None)]);
    assert!(uploads(&world).is_empty(), "TRANSCRIBE is off");
    assert_eq!(world.app.outlet_waiting(), 0);
    assert_alone_and_closed(&world);
}

#[test]
fn a_lost_answer_is_tried_again_in_the_session_with_the_same_ids() {
    let mut world = started(outlet_device(card_with(&[]), false, false));
    world.outlet.script(Slot::Delivery, [OutletSaid::Dropped]);
    record(&mut world, 3);
    world.run_for(ms(120_000));
    let ids = world.outlet.event_ids();
    assert_eq!(ids.len(), 2, "the server got it twice");
    assert_eq!(ids[0], ids[1], "the same id");
    assert_eq!(world.app.outlet_waiting(), 0, "and it is delivered now");
    assert_eq!(starts(&world), 1);
    assert_alone_and_closed(&world);
}

#[test]
fn a_session_that_loses_every_answer_leaves_the_events_for_the_next_one() {
    let mut world = started(outlet_device(card_with(&[]), false, false));
    world.outlet.script(
        Slot::Delivery,
        (0..P_OUT_TRIES).map(|_| OutletSaid::Dropped),
    );
    record(&mut world, 3);
    world.run_for(ms(300_000));
    let first = world.outlet.event_ids().into_iter().map(str::to_owned);
    let first: Vec<String> = first.collect();
    assert_eq!(first.len(), P_OUT_TRIES as usize, "P_OUT_TRIES requests");
    assert!(first.iter().all(|id| *id == first[0]));
    assert_eq!(world.app.outlet_waiting(), 1, "nothing was lost");
    assert_eq!(starts(&world), 1);
    assert_alone_and_closed(&world);

    // the next session: another recording, after the join cooldown
    world.run_for(P_TX_JOIN_COOLDOWN);
    record(&mut world, 3);
    world.run_for(ms(120_000));
    assert_eq!(starts(&world), 2);
    let last = deliveries(&world).pop().expect("a delivery");
    let sent = last.event_ids();
    assert_eq!(sent.len(), 2, "the old event and the new one");
    assert_eq!(sent[0], first[0], "the same id, sent again");
    assert_eq!(event_numbers(&sent), [1, 2]);
    assert_eq!(world.app.outlet_waiting(), 0);
    let delivered: BTreeSet<&str> = world.outlet.event_ids().into_iter().collect();
    assert_eq!(delivered.len(), 2, "two events, nothing else");
    assert_alone_and_closed(&world);
}

#[test]
fn a_refused_token_stops_the_deliveries_and_nothing_else() {
    let mut world = started(outlet_device(card_with(&[]), true, true));
    world
        .outlet
        .script(Slot::Delivery, [OutletSaid::Status(401)]);
    script_memo(&mut world, 1, "Buy milk tomorrow");
    record(&mut world, 5);
    world.run_for(ms(120_000));

    assert_eq!(
        state_of(&world, 1),
        MemoState::Done,
        "transcription finished"
    );
    assert_eq!(world.app.org().state(common::id(1)), OrgState::Organised);
    assert!(task_named(&world, "Buy milk tomorrow").is_some());
    assert_eq!(world.outlet.requests().len(), 1, "one try, no more");
    let status = state(&world).status(true, world.app.outlet_waiting());
    assert_eq!(status.note, Note::Problem(Problem::Token));
    assert!(world.app.outlet_waiting() > 0, "the events wait");
    assert_alone_and_closed(&world);

    // the next sessions do not deliver (the device keeps transcribing)
    script_memo(&mut world, 2, "Call the dentist");
    world.run_for(P_TX_JOIN_COOLDOWN);
    record(&mut world, 5);
    world.run_for(ms(120_000));
    assert_eq!(state_of(&world, 2), MemoState::Done);
    assert_eq!(org_sends(&world).len(), 2);
    assert_eq!(world.outlet.requests().len(), 1, "stopped");
    assert!(agenda_of(&world).tasks().count() >= 2);
    assert_alone_and_closed(&world);
}

#[test]
fn a_stopped_outlet_starts_no_session_of_its_own() {
    let mut world = started(outlet_device(card_with(&[]), false, false));
    world
        .outlet
        .script(Slot::Delivery, [OutletSaid::Status(401)]);
    record(&mut world, 3);
    world.run_for(ms(60_000));
    assert_eq!(starts(&world), 1);
    world.run_for(P_TX_JOIN_COOLDOWN);
    record(&mut world, 3);
    world.run_for(ms(120_000));
    assert_eq!(starts(&world), 1, "events wait, but a problem is no reason");
    assert_eq!(world.outlet.requests().len(), 1);
    assert_eq!(world.app.outlet_waiting(), 2);
}

// --- Send test ------------------------------------------

/// The outlet has a refused token (`401`) and one event waits; then web mode runs on the home
/// network.
fn stopped_on_home() -> World {
    let mut world = started(outlet_device(card_with(&[]), false, false));
    world
        .outlet
        .script(Slot::Delivery, [OutletSaid::Status(401)]);
    record(&mut world, 3);
    world.run_for(ms(60_000));
    assert_eq!(world.outlet.requests().len(), 1);
    assert_eq!(world.app.outlet_waiting(), 1);
    web_on_home(&mut world);
    assert_eq!(
        world.outlet.requests().len(),
        1,
        "a stopped outlet sends nothing"
    );
    world
}

fn send_test(world: &mut World, n: u32) -> WebReply {
    world.request(WebEvent::OutletTest {
        ticket: Ticket::new(n),
    });
    world.run_for(ms(15_000));
    world.reply_to(Ticket::new(n)).expect("an answer")
}

#[test]
fn a_test_with_the_right_token_clears_the_problem_and_the_waiting_events_go_with_their_old_ids() {
    let mut world = stopped_on_home();
    let before = world.outlet.requests()[0].event_ids().join(",");
    assert!(!before.is_empty());

    assert_eq!(send_test(&mut world, 1), WebReply::Saved);

    // the test went first, alone, as a request of type test with no event
    let seen = world.outlet.requests();
    let kinds: Vec<_> = seen.iter().map(|r| r.kind()).collect();
    assert_eq!(
        kinds,
        [
            Some(RequestKind::Delivery),
            Some(RequestKind::Test),
            Some(RequestKind::Delivery)
        ],
        "the test heads the request, then the deliveries resume"
    );
    assert!(seen[1].event_ids().is_empty(), "a test carries no event");
    assert_eq!(
        seen[2].event_ids().join(","),
        before,
        "the waiting events keep their ids"
    );
    // the result is kept for the page; the problem is gone; nothing waits
    assert_eq!(
        world.app.outlet_test(),
        SendTest::Done(TestDone::Answered {
            class: Class::Delivered,
            status: Some(200)
        })
    );
    let status = world.app.outlet_status();
    assert_eq!(
        status.note,
        state(&world).note(),
        "the page and the card agree"
    );
    assert!(
        !matches!(status.note, Note::Problem(_)),
        "the test cleared the problem"
    );
    assert_eq!(world.app.outlet_waiting(), 0);
    assert!(state(&world).problem.is_none());
    assert_eq!(world.tls.beside_outlet(), 0);
    // the test is no delivery: the outbox never held it and the counter of the first try stands
    assert_eq!(
        state(&world).last.delivery.map(|d| d.result.0),
        Some(Class::Delivered)
    );
}

#[test]
fn a_test_the_receiver_refuses_leaves_the_problem_and_sends_no_delivery() {
    let mut world = stopped_on_home();
    world.outlet.script(Slot::Test, [OutletSaid::Status(403)]);
    assert_eq!(send_test(&mut world, 1), WebReply::Saved);
    assert_eq!(world.outlet.requests().len(), 2, "the test alone");
    assert_eq!(
        world.app.outlet_test(),
        SendTest::Done(TestDone::Answered {
            class: Class::Problem(Problem::Token),
            status: Some(403)
        })
    );
    assert_eq!(
        world.app.outlet_status().note,
        Note::Problem(Problem::Token),
        "a failed test leaves the problem"
    );
    assert_eq!(world.app.outlet_waiting(), 1);

    // pressed again with the right token, it clears
    assert_eq!(send_test(&mut world, 2), WebReply::Saved);
    assert!(!matches!(world.app.outlet_status().note, Note::Problem(_)));
    assert_eq!(world.app.outlet_waiting(), 0);
}

#[test]
fn a_test_that_gets_no_answer_changes_nothing_and_is_reported() {
    let mut world = stopped_on_home();
    world.outlet.script(Slot::Test, [OutletSaid::Status(503)]);
    assert_eq!(send_test(&mut world, 1), WebReply::Saved);
    assert_eq!(
        world.app.outlet_test(),
        SendTest::Done(TestDone::Answered {
            class: Class::TryAgain,
            status: Some(503)
        })
    );
    assert_eq!(
        world.app.outlet_status().note,
        Note::Problem(Problem::Token),
        "a try again says nothing about the token"
    );
    assert_eq!(world.outlet.requests().len(), 2);
}

#[test]
fn a_test_with_the_outlet_off_sends_the_test_alone_and_never_the_waiting_events() {
    let mut world = started(outlet_device(card_with(&[]), false, false));
    record(&mut world, 3);
    world.run_for(ms(60_000));
    let sent = world.outlet.requests().len();
    // OUTLET off with events kept
    world.request(WebEvent::Settings {
        ticket: Ticket::new(90),
        change: nota_core::settings::SettingsChange::Outlet(
            nota_core::outlet::settings::OutletForm {
                on: false,
                ..form()
            },
        ),
    });
    world.run_for(ms(1_000));
    web_on_home(&mut world);
    assert_eq!(world.outlet.requests().len(), sent);
    assert_eq!(send_test(&mut world, 1), WebReply::Saved);
    let seen = world.outlet.requests();
    assert_eq!(seen.len(), sent + 1, "the test, no delivery");
    assert_eq!(seen[sent].kind(), Some(RequestKind::Test));
}

#[test]
fn the_test_is_refused_on_the_hotspot_and_without_a_url_or_while_one_runs() {
    // not on the home network: nothing is asked, nothing is sent
    let mut world = started(outlet_device(card_with(&[]), false, false));
    assert_eq!(send_test(&mut world, 1), WebReply::Failed);
    assert!(world.outlet.requests().is_empty());
    assert_eq!(world.app.outlet_test(), SendTest::Idle);
    assert_eq!(world.net.radio(), nota_sim::Radio::Off);

    // on the home network a second press while one runs is refused
    let mut world = stopped_on_home();
    world.request(WebEvent::OutletTest {
        ticket: Ticket::new(1),
    });
    world.request(WebEvent::OutletTest {
        ticket: Ticket::new(2),
    });
    world.run_for(ms(60_000));
    assert_eq!(world.reply_to(Ticket::new(1)), Some(WebReply::Saved));
    assert_eq!(world.reply_to(Ticket::new(2)), Some(WebReply::Failed));
    assert_eq!(world.outlet.requests_of(Slot::Test).len(), 1);
}

// --- more scenarios ------------------------------------------------------------------

#[test]
fn the_awake_limit_ends_the_phase_and_the_events_are_sent_again_next_time() {
    let mut world = started(outlet_device(card_with(&[]), false, false));
    let slow = OutletSaid::Ok.after(P_TX_AWAKE_MAX.saturating_add(ms(60_000)));
    world.outlet.script(Slot::Delivery, [slow]);
    record(&mut world, 3);
    world.run_for(P_TX_AWAKE_MAX.saturating_add(ms(120_000)));
    assert_eq!(world.net.radio(), Radio::Off, "the limit ended the session");
    assert_eq!(world.outlet.requests().len(), 1);
    assert_eq!(world.app.outlet_waiting(), 1, "no answer: not delivered");
    assert_alone_and_closed(&world);

    world.run_for(P_TX_JOIN_COOLDOWN);
    record(&mut world, 3);
    world.run_for(ms(120_000));
    let ids = world.outlet.event_ids();
    assert_eq!(ids.len(), 3, "the first again, with the second");
    assert_eq!(ids[0], ids[1]);
    assert_eq!(world.app.outlet_waiting(), 0);
    assert_alone_and_closed(&world);
}

/// Runs until the fake has seen `n` requests (or a quarter of an hour has passed).
fn run_until_requests(world: &mut World, n: usize) {
    for _ in 0..2_000 {
        if world.outlet.requests().len() >= n {
            return;
        }
        world.run_for(ms(500));
    }
    panic!("the outlet got no request {n}");
}

#[test]
fn a_memo_recorded_during_the_phase_is_transcribed_after_the_request_in_flight() {
    let mut world = started(outlet_device(card_with(&[]), true, false));
    world
        .outlet
        .script(Slot::Delivery, [OutletSaid::Ok.after(ms(40_000))]);
    record(&mut world, 3);
    run_until_requests(&mut world, 1);
    record(&mut world, 3);
    world.run_for(ms(240_000));

    assert_eq!(state_of(&world, 1), MemoState::Done);
    assert_eq!(
        state_of(&world, 2),
        MemoState::Done,
        "queued during the phase"
    );
    assert_eq!(starts(&world), 1, "the same session");
    let requests = deliveries(&world);
    assert_eq!(requests.len(), 2, "one request per batch");
    assert_eq!(
        requests[0].kinds(),
        [
            (EventKind::MemoRecorded, None),
            (EventKind::MemoTranscribed, None)
        ],
        "memo 1"
    );
    assert_eq!(
        requests[1].kinds(),
        [
            (EventKind::MemoRecorded, None),
            (EventKind::MemoTranscribed, None)
        ],
        "memo 2"
    );
    let fx = world.asked();
    let first = at(&fx, 0, |e| matches!(e, Effect::Tx(TxCmd::Deliver(_))));
    let again = at(
        &fx,
        first,
        |e| matches!(e, Effect::Tx(TxCmd::Upload { id, .. }) if id.number() == 2),
    );
    let last = at(&fx, again, |e| matches!(e, Effect::Tx(TxCmd::Deliver(_))));
    assert!(first < again && again < last);
    assert_eq!(world.app.outlet_waiting(), 0);
    assert_alone_and_closed(&world);
}

#[test]
fn a_wake_with_an_empty_outbox_does_not_start_the_radio() {
    let mut world = started(outlet_device(card_with(&[]), false, false));
    record(&mut world, 3);
    world.run_for(ms(60_000));
    assert_eq!(world.app.outlet_waiting(), 0);
    assert_eq!(starts(&world), 1);

    let mut woken = world.wake(Persistence::Written);
    woken.net.in_range = vec![home()];
    woken.start();
    woken.run_for(ms(600_000));
    assert_eq!(starts(&woken), 0, "nothing to send, no session");
    assert_eq!(woken.net.radio(), Radio::Off);
    assert!(woken.outlet.requests().is_empty());
}

#[test]
fn a_wake_with_a_waiting_event_delivers_it() {
    let mut world = started(outlet_device(card_with(&[]), false, false));
    world
        .outlet
        .script(Slot::Delivery, [OutletSaid::Status(503)]);
    world
        .outlet
        .script(Slot::Delivery, [OutletSaid::Status(503)]);
    world
        .outlet
        .script(Slot::Delivery, [OutletSaid::Status(503)]);
    record(&mut world, 3);
    world.run_for(ms(300_000));
    assert_eq!(world.app.outlet_waiting(), 1);
    world.run_for(P_TX_JOIN_COOLDOWN);

    let mut woken = world.wake(Persistence::Written);
    woken.net.in_range = vec![home()];
    woken.start();
    woken.run_for(ms(120_000));
    assert_eq!(starts(&woken), 1, "a wake with an event to send");
    assert_eq!(woken.outlet.event_ids().len(), 1);
    assert_eq!(woken.app.outlet_waiting(), 0);
    assert_alone_and_closed(&woken);
}

#[test]
fn a_pull_alone_is_no_reason_for_a_session() {
    let mut on = form();
    on.pull = true;
    let mut world = outlet_device_with(card_with(&[]), false, false, &on);
    world.start();
    world.run_for(ms(600_000));
    assert_eq!(starts(&world), 0, "no wake for a pull");
    assert!(world.outlet.requests().is_empty());
    assert_eq!(world.net.radio(), Radio::Off);
}

#[test]
fn a_session_that_runs_anyway_pulls_once_after_its_deliveries() {
    let mut on = form();
    on.pull = true;
    let mut world = started(outlet_device_with(card_with(&[]), false, false, &on));
    record(&mut world, 3);
    world.run_for(ms(120_000));
    let requests = world.outlet.requests();
    assert_eq!(requests.len(), 1, "the delivery carried the pull");
    assert!(requests[0].asks_pull());
    assert_eq!(starts(&world), 1);
    assert_alone_and_closed(&world);
}

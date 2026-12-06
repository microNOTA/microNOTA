// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The outlet while web mode runs, end to end in virtual time: the short delay before a delivery,
//! the pull at web mode's start and with every delivery, a capture that makes the outlet wait and
//! drops its request in flight, and the rule that the delay's timer exists only while web mode runs
//! on the home network. The real `App`, the sim's store on `nota_storage::outbox` and the fake n8n.

mod common;

use common::org::{seed, task_named, task_op};
use common::outlet::{deliveries, form, outlet_device_with, started, web_on_home};
use common::{start_recording, stop_recording, stop_web};
use nota_core::agenda::edit::Edit;
use nota_core::agenda::journal::Op;
use nota_core::app::Effect;
use nota_core::outlet::wire::{EventKind, Operation, RequestKind};
use nota_core::params::{K_OUT_WEB_DELAY, P_OUT_TRIES, P_TX_RETRY_WAIT};
use nota_core::transcribe::session::TxCmd;
use nota_core::web::{Ticket, WebEvent};
use nota_sim::{card_with, ms, OutletSaid, Radio, Slot, World};
use serde_json::json;

const TASKS: [&str; 4] = ["Call Anna", "Buy stamps", "Water plants", "Pay rent"];

/// A device with four open tasks and the outlet on (`pull` as asked), no transcription and no
/// organising, started.
fn device(pull: bool) -> World {
    let mut card = card_with(&[]);
    seed(
        &mut card,
        (1..).zip(TASKS).map(|(n, title)| task_op(n, title, None)),
    );
    let mut on = form();
    on.pull = pull;
    started(outlet_device_with(card, false, false, &on))
}

/// The page marks `title` done: one `task.changed` event.
fn finish(world: &mut World, n: u32, title: &str) {
    let task = task_named(world, title).expect("the task");
    world.request(WebEvent::Edit {
        ticket: Ticket::new(n),
        edit: Box::new(Edit::TaskDone {
            id: task.id,
            seen: task.changed,
            done: true,
        }),
    });
}

fn assert_alone(world: &World) {
    assert_eq!(world.tls.beside_outlet(), 0);
    assert_eq!(world.tls.now(), 0, "every client is dropped");
}

/// Runs until the fake has seen `n` requests (or a quarter of an hour has passed).
fn run_until_requests(world: &mut World, n: usize) {
    for _ in 0..2_000 {
        if world.outlet.requests().len() >= n {
            return;
        }
        world.run_for(ms(250));
    }
    panic!("the outlet got no request {n}");
}

// --- the short delay -------------------------------------------------------------------------------

#[test]
fn an_event_in_web_mode_waits_the_short_delay_and_a_web_mode_session_delivers_it() {
    let mut world = device(false);
    web_on_home(&mut world);
    assert!(world.outlet.requests().is_empty(), "the pull is off");
    assert_eq!(world.app.outlet_delay_deadline(), None, "nothing waits");
    let joins = common::starts(&world);

    finish(&mut world, 1, "Call Anna");
    world.run_for(ms(1_000));
    let due = world.app.outlet_delay_deadline().expect("armed");
    let appended = world.now();
    assert!(due > appended && due <= appended.saturating_add(K_OUT_WEB_DELAY));

    world.run_for(ms(due
        .saturating_since(world.now())
        .get()
        .saturating_sub(1)));
    assert!(world.outlet.requests().is_empty(), "not before the delay");
    world.run_for(ms(20_000));

    let seen = deliveries(&world);
    assert_eq!(seen.len(), 1);
    assert!(seen[0].at >= due, "at {:?}, due {due:?}", seen[0].at);
    assert_eq!(
        seen[0].kinds(),
        [(EventKind::TaskChanged, Some(Operation::Done))]
    );
    assert_eq!(world.app.outlet_waiting(), 0);
    assert_eq!(
        world.app.outlet_delay_deadline(),
        None,
        "and the timer is gone"
    );
    assert_eq!(common::starts(&world), joins, "web mode's own station");
    assert_eq!(
        world.net.radio(),
        Radio::Station,
        "web mode keeps the radio"
    );
    assert_alone(&world);
}

#[test]
fn further_events_re_arm_the_delay_but_never_past_twice_the_delay() {
    let mut world = device(false);
    web_on_home(&mut world);
    finish(&mut world, 1, "Call Anna");
    world.run_for(ms(500));
    let first = world.app.outlet_delay_deadline().expect("armed");

    world.run_for(ms(6_000));
    finish(&mut world, 2, "Buy stamps");
    world.run_for(ms(500));
    let second = world.app.outlet_delay_deadline().expect("armed");
    assert!(second > first, "a further event re-arms it");

    world.run_for(ms(5_500));
    finish(&mut world, 3, "Water plants");
    world.run_for(ms(500));
    let third = world.app.outlet_delay_deadline().expect("armed");
    assert_eq!(
        third,
        first.saturating_add(K_OUT_WEB_DELAY),
        "the cap: the first event's delay and the delay again"
    );
    assert!(world.outlet.requests().is_empty(), "still waiting");

    world.run_for(ms(1_000));
    finish(&mut world, 4, "Pay rent");
    world.run_for(ms(500));
    assert_eq!(
        world.app.outlet_delay_deadline(),
        Some(third),
        "it does not move"
    );
    world.run_for(ms(30_000));

    let seen = deliveries(&world);
    assert_eq!(seen.len(), 1, "several events of one action go together");
    assert!(seen[0].at >= third);
    assert_eq!(seen[0].kinds().len(), 4);
    assert_eq!(world.app.outlet_waiting(), 0);
}

#[test]
fn a_running_session_takes_the_events_that_come_while_it_delivers() {
    let mut world = device(false);
    web_on_home(&mut world);
    world
        .outlet
        .script(Slot::Delivery, [OutletSaid::Ok.after(ms(30_000))]);
    finish(&mut world, 1, "Call Anna");
    run_until_requests(&mut world, 1);

    world.run_for(ms(10_000));
    finish(&mut world, 2, "Buy stamps");
    world.run_for(ms(1_000));
    let due = world.app.outlet_delay_deadline().expect("armed");
    world.run_for(due.saturating_since(world.now()).saturating_add(ms(1_000)));
    assert_eq!(world.outlet.requests().len(), 1, "the session is busy");

    world.run_for(ms(60_000));
    let seen = deliveries(&world);
    assert_eq!(seen.len(), 2, "the same session builds the next batch");
    assert_eq!(
        seen[1].kinds(),
        [(EventKind::TaskChanged, Some(Operation::Done))]
    );
    assert_eq!(world.app.outlet_waiting(), 0);
    assert_eq!(
        world.outlet.requests().len(),
        2,
        "and the delay that ended meanwhile asks for nothing more"
    );
    assert_alone(&world);
}

#[test]
fn a_failed_session_is_not_asked_again_by_the_delay() {
    let mut world = device(false);
    web_on_home(&mut world);
    world.outlet.script(
        Slot::Delivery,
        (0..P_OUT_TRIES).map(|_| OutletSaid::Status(503)),
    );
    finish(&mut world, 1, "Call Anna");
    world.run_for(K_OUT_WEB_DELAY.saturating_add(ms(P_TX_RETRY_WAIT.get() * 4)));
    assert_eq!(world.outlet.requests().len(), P_OUT_TRIES as usize);
    assert_eq!(world.app.outlet_waiting(), 1, "nothing was lost");

    world.run_for(ms(120_000));
    assert_eq!(
        world.outlet.requests().len(),
        P_OUT_TRIES as usize,
        "no retry loop of its own, the next event or trigger tries"
    );
    assert_eq!(world.app.outlet_delay_deadline(), None);

    finish(&mut world, 2, "Buy stamps");
    world.run_for(ms(30_000));
    let last = deliveries(&world).pop().expect("a delivery");
    assert_eq!(last.event_ids().len(), 2, "the old event goes with the new");
    assert_eq!(world.app.outlet_waiting(), 0);
}

// --- the pull --------------------------------------------------------------------------------------

#[test]
fn web_mode_s_start_pulls_even_with_nothing_waiting() {
    let mut world = device(true);
    assert!(world.outlet.requests().is_empty(), "no wake for a pull");
    web_on_home(&mut world);
    world.run_for(ms(20_000));

    let seen = world.outlet.requests();
    assert_eq!(seen.len(), 1, "one pull at web mode's start");
    assert_eq!(seen[0].kind(), Some(RequestKind::Pull));
    assert!(seen[0].event_ids().is_empty());
    assert!(seen[0].asks_pull());
    assert_alone(&world);
}

#[test]
fn without_the_pull_switch_or_the_outlet_web_mode_s_start_sends_nothing() {
    let mut world = device(false);
    web_on_home(&mut world);
    world.run_for(ms(60_000));
    assert!(world.outlet.requests().is_empty(), "pull off");

    let mut off = form();
    off.on = false;
    off.pull = true;
    let mut world = started(outlet_device_with(card_with(&[]), false, false, &off));
    web_on_home(&mut world);
    world.run_for(ms(60_000));
    assert!(world.outlet.requests().is_empty(), "OUTLET off");
}

#[test]
fn each_delivery_in_web_mode_carries_the_pull() {
    let mut world = device(true);
    web_on_home(&mut world);
    world.run_for(ms(20_000));
    finish(&mut world, 1, "Call Anna");
    world.run_for(ms(30_000));
    finish(&mut world, 2, "Buy stamps");
    world.run_for(ms(30_000));

    let kinds: Vec<_> = world.outlet.requests().iter().map(|r| r.kind()).collect();
    assert_eq!(
        kinds,
        [
            Some(RequestKind::Pull),
            Some(RequestKind::Delivery),
            Some(RequestKind::Delivery)
        ],
        "the start's pull, then one delivery per group of events"
    );
    let seen = deliveries(&world);
    assert!(seen.iter().all(|r| r.asks_pull()));
    assert_eq!(world.app.outlet_waiting(), 0);
    assert_alone(&world);
}

// --- a capture -------------------------------------------------------------------------------------

#[test]
fn a_capture_drops_the_request_in_flight_and_the_retry_spends_no_try() {
    let mut world = device(false);
    web_on_home(&mut world);
    // the first answer would come in 20 s; then two failures and a success: with P_OUT_TRIES at 3
    // the success is reached only if the dropped request spent no try
    world.outlet.script(
        Slot::Delivery,
        [
            OutletSaid::Ok.after(ms(20_000)),
            OutletSaid::Status(503).into(),
            OutletSaid::Status(503).into(),
            OutletSaid::Ok.into(),
        ],
    );
    finish(&mut world, 1, "Call Anna");
    run_until_requests(&mut world, 1);
    let first_ids: Vec<String> = world.outlet.requests()[0]
        .event_ids()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let before = world.asked().len();

    start_recording(&mut world);
    let began = world.now();
    assert!(
        world.asked()[before..]
            .iter()
            .any(|e| matches!(e, Effect::Tx(TxCmd::Hold))),
        "the request is dropped, not waited for"
    );
    assert_eq!(world.tls.now(), 0, "and its connection with it");
    world.run_for(ms(40_000));
    assert_eq!(
        world.outlet.requests().len(),
        1,
        "nothing is sent during the capture, not even when the answer was due"
    );
    assert_eq!(world.app.outlet_waiting(), 1, "the event is not settled");

    stop_recording(&mut world);
    world.run_for(ms(120_000));

    let seen = world.outlet.requests();
    assert_eq!(seen.len(), 4, "the dropped one, two failures, the success");
    let held_until = began.saturating_add(ms(40_000));
    assert!(
        seen[1..].iter().all(|r| r.at >= held_until),
        "only after the capture ended"
    );
    for later in &seen[1..] {
        let ids = later.event_ids();
        assert!(
            first_ids.iter().all(|id| ids.contains(&id.as_str())),
            "the same event, the same id"
        );
    }
    assert_eq!(world.app.outlet_waiting(), 0, "delivered in the end");
    assert_alone(&world);
}

#[test]
fn a_delivery_the_delay_owes_waits_for_the_capture_to_end() {
    let mut world = device(false);
    web_on_home(&mut world);
    start_recording(&mut world);
    finish(&mut world, 1, "Call Anna");
    world.run_for(K_OUT_WEB_DELAY.saturating_add(ms(30_000)));
    assert!(
        world.outlet.requests().is_empty(),
        "the delay ended, the capture holds the outlet back"
    );
    assert_eq!(
        world.app.outlet_delay_deadline(),
        None,
        "owing sets no timer"
    );
    assert_eq!(world.app.outlet_waiting(), 1);

    // the capture is too short to keep: only the delay's debt starts the delivery
    stop_recording(&mut world);
    let ended = world.now();
    world.run_for(ms(30_000));
    let seen = deliveries(&world);
    assert_eq!(seen.len(), 1);
    assert!(seen[0].at >= ended);
    assert_eq!(world.app.outlet_waiting(), 0);
    assert_alone(&world);
}

#[test]
fn the_delay_s_timer_exists_only_while_web_mode_runs_on_the_home_network() {
    let mut world = device(true);
    finish(&mut world, 1, "Call Anna");
    world.run_for(ms(2_000));
    assert_eq!(world.app.outlet_waiting(), 1, "an event waits");
    assert_eq!(world.app.outlet_delay_deadline(), None, "web mode is off");
    common::record(&mut world, 3);
    assert_eq!(world.app.outlet_delay_deadline(), None);
    world.run_for(ms(600_000));
    assert_eq!(world.app.outlet_delay_deadline(), None);

    web_on_home(&mut world);
    world.run_for(ms(60_000));
    assert_eq!(
        world.app.outlet_waiting(),
        0,
        "web mode's start delivered it"
    );
    finish(&mut world, 2, "Buy stamps");
    world.run_for(ms(1_000));
    assert!(world.app.outlet_delay_deadline().is_some(), "web mode runs");

    stop_web(&mut world);
    assert_eq!(world.app.outlet_delay_deadline(), None, "web mode ended");
    let sent = world.outlet.requests().len();
    world.run_for(ms(300_000));
    assert_eq!(
        world.outlet.requests().len(),
        sent,
        "and nothing came of it"
    );
    assert_eq!(world.app.outlet_delay_deadline(), None);
    assert_eq!(world.net.radio(), Radio::Off);
}

#[test]
fn what_a_pull_made_is_delivered_by_the_delay_in_web_mode_with_its_results_first() {
    let Op::TaskSet { mut task } = task_op(1, "Call Anna", None) else {
        panic!("a task op");
    };
    task.remote_id = "vk:42".to_owned();
    let mut card = card_with(&[]);
    seed(&mut card, [Op::TaskSet { task }]);
    let mut on = form();
    on.pull = true;
    let mut world = outlet_device_with(card, false, false, &on);
    let batch = serde_json::from_value(json!({
        "batch": "b-7",
        "items": [{ "op": "done", "item": "task", "target": { "ref": "vk:42" } }]
    }))
    .expect("a batch");
    world
        .outlet
        .script(Slot::Pull, [OutletSaid::Commands(batch)]);
    world.start();
    world.run_for(ms(2_000));
    web_on_home(&mut world);
    world.run_for(ms(60_000));

    let kinds: Vec<_> = world.outlet.requests().iter().map(|r| r.kind()).collect();
    assert_eq!(
        kinds,
        [Some(RequestKind::Pull), Some(RequestKind::Delivery)],
        "the commands' events and the results go in the delay's session"
    );
    let delivery = deliveries(&world).pop().expect("a delivery");
    assert_eq!(delivery.result_batches(), ["b-7"]);
    assert!(delivery.asks_pull());
    assert_eq!(delivery.pull_after(), Some("b-7"));
    assert!(task_named(&world, "Call Anna").unwrap().done);
    assert_eq!(world.app.outlet_waiting(), 0);
}

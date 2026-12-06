// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The session's outlet phase in the application: the session that the outlet alone starts, what the store's answers
//! change, and the radio that is not started for nothing. The phase with organising in front is in
//! `org.rs`; the machine itself is `transcribe/tests/outlet.rs`.

use super::tx::joined;
use super::*;
use crate::app::{OutletEvent, OutletStore};
use crate::outlet::answer::{Answer, TryAgain, Why};
use crate::outlet::derive::Switches;
use crate::outlet::phase::{Ask, AudioRequest, Body, Reply, Request, Sent};
use crate::outlet::settings::{OutletForm, OutletSettings, OutletUrl};
use crate::settings::SettingsChange;
use crate::transcribe::session::{EndReason, SkipReason, TxCmd};
use crate::web::{NetCmd, NetEvent, Ticket, WebEvent};

const UTC: i64 = 1_790_000_000;

/// `OUTLET` on with the URL and the token set, all seven kinds, pull on.
pub(super) fn settings() -> OutletSettings {
    OutletSettings {
        form: OutletForm {
            on: true,
            url: Some(OutletUrl::parse("https://n8n.example.com/hook-9f3").unwrap()),
            switches: Switches::ALL,
            transcripts: true,
            audio: false,
            pull: true,
        },
        token_set: true,
    }
}

pub(super) fn loaded(waiting: u32) -> StoreEvent {
    StoreEvent::Outlet(OutletEvent::Loaded {
        jseq: 0,
        rec: 1,
        waiting,
        blocked: false,
        fresh: Vec::new(),
        cmd: None,
        undo: Vec::new(),
    })
}

pub(super) fn orders(fx: &[Effect]) -> Vec<OutletStore> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Outlet(order)) => Some(order.clone()),
            _ => None,
        })
        .collect()
}

fn tx_cmds(fx: &[Effect]) -> Vec<TxCmd> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Tx(cmd) => Some(cmd.clone()),
            _ => None,
        })
        .collect()
}

fn net_cmds(fx: &[Effect]) -> Vec<NetCmd> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Net(cmd) => Some(cmd.clone()),
            _ => None,
        })
        .collect()
}

/// A device that woke with memo 1 on the card, transcription off and the outlet as `store` says.
fn woke(store: StoreEvent) -> (Rig, Vec<Effect>) {
    let mut rig = Rig::new(boot());
    rig.app.set_organise(false);
    rig.app.set_outlet(settings());
    rig.app.set_utc(Some(UnixSecs::new(UTC)));
    rig.start(0);
    rig.store(400, StoreEvent::TxStates(Vec::new()));
    rig.store(450, store);
    let mut fx = rig.store(500, StoreEvent::ListLoaded { ids: vec![id(1)] });
    fx.extend(rig.deliver_meta(510));
    (rig, fx)
}

fn request() -> Request {
    Request {
        body: Body::new(b"{\"secret\":\"event words\"}".to_vec()),
        events: 3,
        pull: true,
    }
}

fn built(request: Option<Request>, waiting: u32) -> StoreEvent {
    StoreEvent::Outlet(OutletEvent::Built {
        request,
        waiting,
        blocked: false,
    })
}

fn online(rig: &mut Rig) -> Vec<Effect> {
    rig.send(3_500, Event::Net(joined()));
    rig.send(4_000, Event::Net(NetEvent::Sync(Ok(()))))
}

#[test]
fn lines_waiting_start_a_session_while_transcription_is_off() {
    let (mut rig, fx) = woke(loaded(2));
    assert_eq!(net_cmds(&fx).len(), 1, "the join starts");
    let fx = online(&mut rig);
    assert_eq!(
        tx_cmds(&fx),
        [TxCmd::Begin, super::product_hints()],
        "the phase starts the `tx` thread"
    );
    let orders = orders(&fx);
    let [OutletStore::Build { ask, device, .. }] = orders.as_slice() else {
        panic!("one build: {fx:?}");
    };
    assert_eq!(*ask, Ask::Delivery { pull: true });
    assert!(!device.is_empty());
    assert!(
        !format!("{fx:?}").contains("secret"),
        "the secret is not in a printed effect"
    );
}

#[test]
fn a_built_request_goes_to_the_tx_thread_and_its_answer_is_settled_in_the_store() {
    let (mut rig, _) = woke(loaded(2));
    online(&mut rig);
    let fx = rig.store(4_100, built(Some(request()), 2));
    assert_eq!(tx_cmds(&fx), [TxCmd::Deliver(request())]);
    assert_eq!(rig.app.outlet_waiting(), 2);
    let reply = Reply {
        sent: Sent::Delivery,
        answer: Answer::Delivered(None),
        status: Some(200),
    };
    let fx = rig.send(4_200, Event::Tx(TxEvent::Outlet(reply)));
    let orders = orders(&fx);
    let [OutletStore::Settle { settle, at }, OutletStore::Build { ask, .. }] = orders.as_slice()
    else {
        panic!("settle, then the next batch: {orders:?}");
    };
    assert_eq!(settle.status, Some(200));
    assert!(at.get() >= UTC, "the answer is stamped with the clock");
    assert_eq!(*ask, Ask::Delivery { pull: false });
    rig.store(
        4_250,
        StoreEvent::Outlet(OutletEvent::Settled {
            waiting: 0,
            blocked: false,
        }),
    );
    assert_eq!(rig.app.outlet_waiting(), 0, "the answer updates it");
}

#[test]
fn an_empty_outbox_with_nothing_queued_starts_no_radio() {
    let (_, fx) = woke(loaded(0));
    assert!(net_cmds(&fx).is_empty(), "{fx:?}");
}

#[test]
fn a_stopped_outlet_starts_no_session() {
    let blocked = StoreEvent::Outlet(OutletEvent::Loaded {
        jseq: 0,
        rec: 1,
        waiting: 5,
        blocked: true,
        fresh: Vec::new(),
        cmd: None,
        undo: Vec::new(),
    });
    let (_, fx) = woke(blocked);
    assert!(net_cmds(&fx).is_empty(), "a problem stops the deliveries");
}

#[test]
fn a_problem_found_stops_the_next_session_before_it_starts() {
    let (mut rig, _) = woke(loaded(2));
    online(&mut rig);
    rig.store(4_100, built(Some(request()), 2));
    let reply = Reply {
        sent: Sent::Delivery,
        answer: Answer::Problem(crate::outlet::answer::Problem::Token),
        status: Some(401),
    };
    rig.send(4_200, Event::Tx(TxEvent::Outlet(reply)));
    rig.store(
        4_250,
        StoreEvent::Outlet(OutletEvent::Settled {
            waiting: 2,
            blocked: true,
        }),
    );
    rig.send(4_300, Event::Tx(TxEvent::Ended));
    assert_eq!(rig.app.tx().last_end(), Some(EndReason::Empty));
    let mut fx = Vec::new();
    rig.app.tx_recording_trigger(at(9_000), &mut fx);
    assert!(net_cmds(&fx).is_empty());
    assert_eq!(rig.app.tx().last_skip(), Some(SkipReason::Off));
}

#[test]
fn a_card_error_building_the_body_ends_the_session_without_a_try() {
    let (mut rig, _) = woke(loaded(2));
    online(&mut rig);
    let fx = rig.store(4_100, StoreEvent::Outlet(OutletEvent::BuildFailed));
    assert_eq!(tx_cmds(&fx), [TxCmd::End]);
}

#[test]
fn the_failed_requests_end_the_phase_with_the_lines_still_waiting() {
    let (mut rig, _) = woke(loaded(2));
    online(&mut rig);
    let mut t = 4_100;
    for _ in 0..3 {
        rig.store(t, built(Some(request()), 2));
        let reply = Reply {
            sent: Sent::Delivery,
            answer: Answer::TryAgain(TryAgain {
                why: Why::Status(503),
                retry_after: None,
            }),
            status: Some(503),
        };
        rig.send(t + 100, Event::Tx(TxEvent::Outlet(reply)));
        t += 40_000;
        rig.send(t, Event::Tick);
    }
    assert_eq!(
        rig.app.tx().last_end(),
        None,
        "the end waits for the thread"
    );
    rig.send(t + 100, Event::Tx(TxEvent::Ended));
    assert_eq!(rig.app.tx().last_end(), Some(EndReason::OutletFailed));
    assert_eq!(rig.app.outlet_waiting(), 2);
}

// --- audio ------------------------------------------------

fn audio_request() -> AudioRequest {
    AudioRequest {
        id: id(1),
        meta: Body::new(b"{\"memo\":\"R0000001\"}".to_vec()),
    }
}

fn built_audio(audio: Option<AudioRequest>) -> StoreEvent {
    StoreEvent::Outlet(OutletEvent::BuiltAudio {
        audio,
        waiting: 1,
        blocked: false,
    })
}

/// A session with **send audio** `on`, at the point where the last delivery is built: nothing
/// is left, so the phase asks for the audio next.
fn at_the_audio(on: bool) -> (Rig, Vec<Effect>) {
    let (mut rig, _) = woke(loaded(2));
    let mut settings = settings();
    settings.form.audio = on;
    rig.app.set_outlet(settings);
    online(&mut rig);
    let fx = rig.store(4_100, built(None, 1));
    (rig, fx)
}

#[test]
fn with_send_audio_on_the_audio_is_asked_of_the_store_after_the_deliveries() {
    let (mut rig, fx) = at_the_audio(true);
    let orders = orders(&fx);
    let [OutletStore::Build { ask, .. }] = orders.as_slice() else {
        panic!("one build: {fx:?}");
    };
    assert_eq!(*ask, Ask::Audio);
    let fx = rig.store(4_200, built_audio(Some(audio_request())));
    assert_eq!(tx_cmds(&fx), [TxCmd::Audio(audio_request())]);
    assert_eq!(rig.app.outlet_waiting(), 1);
    assert!(
        !format!("{fx:?}").contains("R0000001"),
        "the id is not in a printed effect"
    );
}

#[test]
fn with_send_audio_off_the_phase_goes_to_the_pull_and_asks_the_store_for_no_audio() {
    let (_, fx) = at_the_audio(false);
    let orders = orders(&fx);
    let [OutletStore::Build { ask, .. }] = orders.as_slice() else {
        panic!("one build: {fx:?}");
    };
    assert_eq!(*ask, Ask::Pull, "the switch is off");
}

#[test]
fn the_audio_answer_is_settled_in_the_store_and_the_next_entry_is_asked_for() {
    let (mut rig, _) = at_the_audio(true);
    rig.store(4_200, built_audio(Some(audio_request())));
    let reply = Reply {
        sent: Sent::Audio(id(1)),
        answer: Answer::Delivered(None),
        status: Some(200),
    };
    let fx = rig.send(4_300, Event::Tx(TxEvent::Outlet(reply)));
    let orders = orders(&fx);
    let [OutletStore::Settle { settle, .. }, OutletStore::Build { ask, .. }] = orders.as_slice()
    else {
        panic!("settle, then the next entry: {orders:?}");
    };
    assert_eq!(settle.sent, Sent::Audio(id(1)));
    assert_eq!(*ask, Ask::Audio);
}

#[test]
fn turning_send_audio_off_tells_the_store_to_drop_what_waits() {
    let (mut rig, _) = woke(loaded(2));
    let mut on = settings();
    on.form.audio = true;
    rig.app.set_outlet(on.clone());
    let mut off = on.form;
    off.audio = false;
    let ticket = Ticket::new(1);
    rig.send(
        1_000,
        Event::Web(WebEvent::Settings {
            ticket,
            change: SettingsChange::Outlet(off),
        }),
    );
    let fx = rig.send(1_010, Event::SettingsWritten(Ok(())));
    assert!(orders(&fx).contains(&OutletStore::DropAudio), "{fx:?}");
}

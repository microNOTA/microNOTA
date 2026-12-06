// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The update look's phase of the session machine: the last step of a session that ends
//! clean, after the other connections are closed, once, never after a stop.

use core::net::Ipv4Addr;

use crate::connect::ConnWork;
use crate::outlet::phase::{Ask, Body, OutletOut, OutletWork, Request};
use crate::recording::RecordingId;
use crate::settings::Ssid;
use crate::time::{Millis, UnixSecs};
use crate::transcribe::answer::Outcome;
use crate::transcribe::session::{
    Conditions, EndReason, Now, Station, Sync, SyncOutput as Out, TriggerKind, TxCmd,
};
use crate::web::NetEvent;

const START: i64 = 1_790_000_000;

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("valid id")
}

fn at(ms: u64) -> Now {
    Now {
        mono: Millis::new(ms),
        utc: Some(UnixSecs::new(
            START + i64::try_from(ms / 1000).expect("small"),
        )),
        synced: true,
    }
}

fn conditions(outlet: OutletWork) -> Conditions {
    Conditions {
        transcribe: true,
        key_set: true,
        problem: None,
        networks_saved: true,
        organise: false,
        battery: Some(80),
        saver: false,
        station: Station::Down,
        outlet,
        conn: ConnWork::default(),
    }
}

fn joined() -> NetEvent {
    NetEvent::Joined {
        ip: Ipv4Addr::new(192, 168, 1, 20),
        ssid: Ssid::parse("Home").expect("ssid"),
    }
}

fn bare(out: Vec<Out>) -> Vec<Out> {
    out.into_iter()
        .filter(|o| !matches!(o, Out::Store(_)))
        .collect()
}

fn ended(out: &[Out]) -> Option<EndReason> {
    out.iter().find_map(|o| match o {
        Out::Ended(reason) => Some(*reason),
        _ => None,
    })
}

/// One memo sent and its transcript written: the session has no more work; the look is `due`.
fn transcribed(due: bool) -> (Sync, Vec<Out>) {
    let mut s = Sync::new();
    s.set_look(due);
    assert!(s.enqueue(id(1), &at(0)).is_some());
    s.trigger(
        TriggerKind::AfterRecording,
        &conditions(OutletWork::default()),
        &at(0),
    );
    s.net(&joined(), &at(1_000));
    s.answer(id(1), 0, 1, Outcome::Text("hello".into()), &at(2_000));
    let out = bare(s.transcript_written(id(1), true, &at(2_100)));
    (s, out)
}

/// The look's job is out: both connections are closed.
fn looking() -> Sync {
    let (mut s, out) = transcribed(true);
    assert_eq!(out, [Out::Tx(TxCmd::Close), Out::CloseOrg]);
    assert!(
        s.tx_closed(&at(2_200)).is_empty(),
        "the organiser is still to answer"
    );
    assert_eq!(s.org_closed(&at(2_210)), [Out::Look]);
    s
}

#[test]
fn a_clean_end_closes_both_connections_and_then_looks() {
    let (mut s, out) = transcribed(true);
    assert_eq!(
        out,
        [Out::Tx(TxCmd::Close), Out::CloseOrg],
        "the look's client is the only one"
    );
    assert!(s.in_look() && s.is_running());
    assert!(!s.is_online(), "organising does not start in the phase");
    assert!(s.tx_closed(&at(2_200)).is_empty());
    assert_eq!(s.org_closed(&at(2_210)), [Out::Look]);
    assert!(s.in_look());
    let out = s.look_done(&at(4_000));
    assert_eq!(out, [Out::Tx(TxCmd::End)], "the look is the last step");
    let out = s.tx_ended(&at(4_010));
    assert_eq!(ended(&out), Some(EndReason::Empty));
    assert!(!s.is_running() && !s.in_look());
}

#[test]
fn the_answer_of_the_organiser_may_come_first() {
    let (mut s, _) = transcribed(true);
    assert!(s.org_closed(&at(2_150)).is_empty());
    assert_eq!(s.tx_closed(&at(2_200)), [Out::Look]);
    assert!(
        s.org_closed(&at(2_300)).is_empty(),
        "a second answer is nothing"
    );
}

#[test]
fn without_a_due_look_the_session_ends_as_before() {
    let (s, out) = transcribed(false);
    assert_eq!(out, [Out::Tx(TxCmd::End)]);
    assert!(!s.in_look());
}

#[test]
fn the_look_runs_once_in_a_session() {
    let mut s = looking();
    let out = s.look_done(&at(4_000));
    assert_eq!(out, [Out::Tx(TxCmd::End)]);
    assert!(
        s.look_done(&at(4_001)).is_empty(),
        "an answer with no phase is nothing"
    );
}

#[test]
fn the_outlets_phase_goes_first_and_the_look_follows_its_end() {
    let work = OutletWork {
        ready: true,
        pending: true,
        pull: true,
        ..OutletWork::default()
    };
    let mut s = Sync::new();
    s.set_look(true);
    s.trigger(TriggerKind::AfterRecording, &conditions(work), &at(0));
    assert_eq!(s.net(&joined(), &at(1_000)), [Out::CloseOrg]);
    let out = s.org_closed(&at(1_010));
    assert_eq!(
        out,
        [
            Out::Tx(TxCmd::Begin),
            Out::Outlet(OutletOut::Build(Ask::Delivery { pull: true }))
        ]
    );
    assert!(s.in_outlet() && !s.in_look());
    let request = Request {
        body: Body::new(vec![b'{'; 8]),
        events: 3,
        pull: true,
    };
    s.built(Some(request), &at(1_100));
    let delivered = crate::outlet::phase::Reply {
        sent: crate::outlet::phase::Sent::Delivery,
        answer: crate::outlet::answer::Answer::Delivered(None),
        status: Some(200),
    };
    s.outlet_replied(delivered, &at(1_200));
    let out = s.built(None, &at(1_210));
    assert_eq!(
        out,
        [
            Out::Outlet(OutletOut::Tidy),
            Out::Tx(TxCmd::Close),
            Out::CloseOrg
        ],
        "the outlet's end is not the session's: its client closes before the look's opens"
    );
    assert!(s.in_look());
    assert!(s.org_closed(&at(1_220)).is_empty());
    assert_eq!(s.tx_closed(&at(1_230)), [Out::Look]);
}

#[test]
fn a_memo_queued_during_the_look_is_sent_when_it_ends() {
    let mut s = looking();
    assert!(s.enqueue(id(2), &at(3_000)).is_some());
    let out = bare(s.look_done(&at(4_000)));
    assert_eq!(out, [Out::Tx(TxCmd::Upload { id: id(2), part: 0 })]);
    assert!(!s.in_look() && s.is_running());
}

#[test]
fn a_stop_before_the_job_went_out_ends_the_session_without_a_look() {
    let (mut s, out) = transcribed(true);
    assert_eq!(out, [Out::Tx(TxCmd::Close), Out::CloseOrg]);
    let out = s.battery(3);
    assert_eq!(out, [Out::Tx(TxCmd::End)]);
    let out = s.tx_ended(&at(2_300));
    assert_eq!(ended(&out), Some(EndReason::BatteryLow));
    assert!(s.org_closed(&at(2_310)).is_empty(), "no look after it");
}

#[test]
fn a_stop_while_the_job_runs_ends_the_session_when_it_answers() {
    let mut s = looking();
    assert!(
        s.battery(3).is_empty(),
        "the radio and the job are not cut under the thread"
    );
    assert!(s.in_look());
    let out = s.look_done(&at(4_000));
    assert_eq!(out, [Out::Tx(TxCmd::End)]);
    let out = s.tx_ended(&at(4_010));
    assert_eq!(ended(&out), Some(EndReason::BatteryLow));
}

#[test]
fn turning_transcription_off_does_not_stop_the_look() {
    let mut s = looking();
    assert!(s.setting_off().is_empty());
    assert!(s.in_look());
}

#[test]
fn the_awake_limit_and_a_lost_network_end_the_session_in_the_phase() {
    let mut s = looking();
    let out = s.awake_max(&at(5_000));
    assert_eq!(out, [Out::Tx(TxCmd::End)]);
    let mut s = looking();
    let out = s.net(&NetEvent::Stopped, &at(5_000));
    assert_eq!(out, [Out::Tx(TxCmd::End)]);
}

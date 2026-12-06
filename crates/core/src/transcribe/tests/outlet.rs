// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The outlet's phase of the session machine: one test per transition.

use core::net::Ipv4Addr;

use crate::connect::ConnWork;
use crate::outlet::answer::{Answer, Class, Problem as OutProblem, TryAgain, Why};
use crate::outlet::phase::{
    Ask, AudioRequest, Body, OutletOut, OutletWork, Reply, Request, Sent, Settle,
};
use crate::outlet::wire::CommandBatch;
use crate::params::{P_OUT_TRIES, P_TX_AWAKE_MAX, P_TX_RETRY_WAIT};
use crate::recording::RecordingId;
use crate::settings::Ssid;
use crate::time::{Millis, UnixSecs};
use crate::transcribe::answer::{Outcome, Problem};
use crate::transcribe::session::{
    Conditions, EndReason, Now, SkipReason, Station, Sync, SyncOutput as Out, TriggerKind, TxCmd,
};
use crate::transcribe::state::MemoState;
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

fn work(pending: bool) -> OutletWork {
    OutletWork {
        ready: true,
        pending,
        pull: true,
        ..OutletWork::default()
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

fn request(events: u32, pull: bool) -> Request {
    Request {
        body: Body::new(vec![b'{'; 8]),
        events,
        pull,
    }
}

fn audio(n: u32) -> AudioRequest {
    AudioRequest {
        id: id(n),
        meta: Body::new(format!("meta {n}").into_bytes()),
    }
}

fn audio_on() -> OutletWork {
    OutletWork {
        audio: true,
        ..work(true)
    }
}

fn build_audio() -> Out {
    Out::Outlet(OutletOut::Build(Ask::Audio))
}

fn delivered(sent: Sent) -> Reply {
    Reply {
        sent,
        answer: Answer::Delivered(None),
        status: Some(200),
    }
}

fn again(sent: Sent, retry_after: Option<Millis>) -> Reply {
    Reply {
        sent,
        answer: Answer::TryAgain(TryAgain {
            why: Why::Status(503),
            retry_after,
        }),
        status: Some(503),
    }
}

fn problem(sent: Sent) -> Reply {
    Reply {
        sent,
        answer: Answer::Problem(OutProblem::Token),
        status: Some(401),
    }
}

fn settle(sent: Sent, class: Class, status: u16) -> Out {
    Out::Outlet(OutletOut::Settle(Settle {
        sent,
        class,
        status: Some(status),
    }))
}

fn build(pull: bool) -> Out {
    Out::Outlet(OutletOut::Build(Ask::Delivery { pull }))
}

fn tidy_and_end() -> [Out; 2] {
    [Out::Outlet(OutletOut::Tidy), Out::Tx(TxCmd::End)]
}

/// Without the store's state lines (the marks of memos are not what these tests are about).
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

/// A session of the outlet alone, joined, at the first delivery's `Build`: the `tx` thread was
/// started by the phase (nothing was transcribed).
fn delivering(outlet: OutletWork) -> Sync {
    let mut s = Sync::new();
    let out = s.trigger(TriggerKind::AfterRecording, &conditions(outlet), &at(0));
    assert_eq!(out, [Out::JoinHome]);
    assert_eq!(s.net(&joined(), &at(1_000)), [Out::CloseOrg]);
    assert!(s.in_outlet());
    let out = s.org_closed(&at(1_010));
    assert_eq!(out, [Out::Tx(TxCmd::Begin), build(outlet.pull)]);
    s
}

/// The delivery of `events` events was built and handed to the `tx` thread.
fn sent(s: &mut Sync, events: u32, pull: bool) {
    let out = s.built(Some(request(events, pull)), &at(1_100));
    assert_eq!(out, [Out::Tx(TxCmd::Deliver(request(events, pull)))]);
}

#[test]
fn the_outlet_alone_starts_a_session_while_transcription_is_held_back() {
    for c in [
        Conditions {
            transcribe: false,
            ..conditions(work(true))
        },
        Conditions {
            key_set: false,
            ..conditions(work(true))
        },
        Conditions {
            problem: Some(Problem::KeyRejected),
            ..conditions(work(true))
        },
    ] {
        let mut s = Sync::new();
        assert!(s.enqueue(id(1), &at(0)).is_some(), "a memo waits");
        let out = s.trigger(TriggerKind::AfterRecording, &c, &at(0));
        assert_eq!(out, [Out::JoinHome], "{c:?}");
        let out = s.net(&joined(), &at(1_000));
        assert_eq!(out, [Out::CloseOrg], "no upload and no `tx` thread yet");
        assert_eq!(s.queue().state(id(1)), MemoState::Queued);
    }
}

#[test]
fn the_other_conditions_and_an_empty_outbox_still_hold_a_session_back() {
    let mut s = Sync::new();
    let off = Conditions {
        transcribe: false,
        ..conditions(work(false))
    };
    let out = s.trigger(TriggerKind::AfterRecording, &off, &at(0));
    assert_eq!(
        out,
        [Out::Skipped(SkipReason::Off)],
        "nothing waits: as before"
    );
    let no_network = Conditions {
        networks_saved: false,
        ..conditions(work(true))
    };
    let out = s.trigger(TriggerKind::AfterRecording, &no_network, &at(0));
    assert_eq!(out, [Out::Skipped(SkipReason::NoNetwork)]);
    let flat = Conditions {
        battery: Some(1),
        ..conditions(work(true))
    };
    let out = s.trigger(TriggerKind::AfterRecording, &flat, &at(0));
    assert_eq!(out, [Out::Skipped(SkipReason::BatteryLow)]);
}

#[test]
fn an_empty_outbox_with_nothing_queued_never_starts_the_radio() {
    // a pull alone rides on sessions that run anyway
    let not_ready = OutletWork {
        ready: false,
        pending: true,
        pull: true,
        ..OutletWork::default()
    };
    for outlet in [work(false), not_ready] {
        let mut s = Sync::new();
        let out = s.trigger(TriggerKind::Wake, &conditions(outlet), &at(0));
        assert_eq!(out, [Out::Skipped(SkipReason::NothingQueued)], "{outlet:?}");
        assert!(!s.is_running());
    }
}

#[test]
fn where_the_session_would_end_both_connections_close_before_the_outlet_opens_its_own() {
    let mut s = Sync::new();
    assert!(s.enqueue(id(1), &at(0)).is_some());
    s.trigger(TriggerKind::AfterRecording, &conditions(work(true)), &at(0));
    let out = bare(s.net(&joined(), &at(1_000)));
    assert_eq!(
        out,
        [
            Out::Tx(TxCmd::Begin),
            Out::Tx(TxCmd::Upload { id: id(1), part: 0 })
        ]
    );
    let out = s.answer(id(1), 0, 1, Outcome::Text("hello".into()), &at(2_000));
    assert!(matches!(out.as_slice(), [Out::Store(_)]), "{out:?}");
    let out = bare(s.transcript_written(id(1), true, &at(2_100)));
    assert_eq!(
        out,
        [Out::Tx(TxCmd::Close), Out::CloseOrg],
        "one TLS client at a time"
    );
    assert!(s.in_outlet() && s.is_running());
    assert!(!s.is_online(), "organising does not start in the phase");
    assert!(
        s.tx_closed(&at(2_200)).is_empty(),
        "the organiser has not answered"
    );
    let out = s.org_closed(&at(2_210));
    assert_eq!(
        out,
        [build(true)],
        "the `tx` thread runs already: no second Begin"
    );
}

#[test]
fn the_answer_of_the_organiser_may_come_first() {
    let mut s = Sync::new();
    assert!(s.enqueue(id(1), &at(0)).is_some());
    s.trigger(TriggerKind::AfterRecording, &conditions(work(true)), &at(0));
    s.net(&joined(), &at(1_000));
    s.answer(id(1), 0, 1, Outcome::Text("hello".into()), &at(2_000));
    s.transcript_written(id(1), true, &at(2_100));
    assert!(s.org_closed(&at(2_150)).is_empty());
    assert_eq!(s.tx_closed(&at(2_200)), [build(true)]);
    assert!(
        s.org_closed(&at(2_300)).is_empty(),
        "a second answer is nothing"
    );
}

#[test]
fn the_phase_delivers_per_batch_and_the_last_carries_the_pull() {
    let mut s = delivering(work(true));
    sent(&mut s, 20, false);
    let out = s.outlet_replied(delivered(Sent::Delivery), &at(1_200));
    assert_eq!(
        out,
        [settle(Sent::Delivery, Class::Delivered, 200), build(true)],
        "the pull is still due: the next build may carry it"
    );
    sent(&mut s, 5, true);
    let out = s.outlet_replied(delivered(Sent::Delivery), &at(1_300));
    assert_eq!(
        out,
        [settle(Sent::Delivery, Class::Delivered, 200), build(false)],
        "the pull is done"
    );
    let out = s.built(None, &at(1_310));
    assert_eq!(
        out,
        tidy_and_end(),
        "no pull request of its own: a delivery carried it"
    );
    let out = s.tx_ended(&at(1_320));
    assert_eq!(ended(&out), Some(EndReason::Empty));
    assert!(!s.is_running());
}

#[test]
fn a_pull_alone_follows_when_no_delivery_carried_it_and_its_commands_are_handed_on() {
    let mut s = delivering(work(true));
    let out = s.built(None, &at(1_100));
    assert_eq!(out, [Out::Outlet(OutletOut::Build(Ask::Pull))]);
    let out = s.built(Some(request(0, true)), &at(1_110));
    assert_eq!(out, [Out::Tx(TxCmd::Pull(request(0, true)))]);
    let batch = CommandBatch {
        batch: "b1".into(),
        items: Vec::new(),
    };
    let reply = Reply {
        sent: Sent::Pull,
        answer: Answer::Delivered(Some(batch.clone())),
        status: Some(200),
    };
    let out = s.outlet_replied(reply, &at(1_200));
    let mut expected = vec![
        settle(Sent::Pull, Class::Delivered, 200),
        Out::Outlet(OutletOut::Commands(batch)),
    ];
    expected.extend(tidy_and_end());
    assert_eq!(out, expected);
}

#[test]
fn commands_only_count_in_the_answer_of_a_request_that_asked() {
    let mut s = delivering(work(true));
    sent(&mut s, 3, false);
    let batch = CommandBatch {
        batch: "b2".into(),
        items: Vec::new(),
    };
    let reply = Reply {
        sent: Sent::Delivery,
        answer: Answer::Delivered(Some(batch)),
        status: Some(200),
    };
    let out = s.outlet_replied(reply, &at(1_200));
    assert!(
        !out.iter()
            .any(|o| matches!(o, Out::Outlet(OutletOut::Commands(_)))),
        "nobody asked: {out:?}"
    );
    assert_eq!(out.last(), Some(&build(true)), "and the pull is still due");
}

#[test]
fn with_the_pull_switch_off_the_phase_ends_after_the_deliveries() {
    let outlet = OutletWork {
        pull: false,
        ..work(true)
    };
    let mut s = delivering(outlet);
    sent(&mut s, 2, false);
    let out = s.outlet_replied(delivered(Sent::Delivery), &at(1_200));
    assert_eq!(out.last(), Some(&build(false)));
    assert_eq!(s.built(None, &at(1_210)), tidy_and_end(), "no pull request");
}

#[test]
fn a_failed_request_is_made_again_after_the_wait_until_the_tries_are_used() {
    let mut s = delivering(work(true));
    let mut now = 1_100;
    for _ in 1..P_OUT_TRIES {
        sent(&mut s, 3, true);
        let out = s.outlet_replied(again(Sent::Delivery, None), &at(now));
        assert_eq!(
            out,
            [settle(Sent::Delivery, Class::TryAgain, 503)],
            "the outbox keeps the lines, the same request follows"
        );
        let due = Millis::new(now).saturating_add(P_TX_RETRY_WAIT);
        assert_eq!(s.next_deadline(), Some(due));
        assert!(s.deadline(&at(due.get() - 1)).is_empty(), "not yet");
        now = due.get();
        assert_eq!(
            s.deadline(&at(now)),
            [build(true)],
            "rebuilt, the pull still in it"
        );
    }
    sent(&mut s, 3, true);
    let out = s.outlet_replied(again(Sent::Delivery, None), &at(now));
    let mut expected = vec![settle(Sent::Delivery, Class::TryAgain, 503)];
    expected.extend(tidy_and_end());
    assert_eq!(out, expected, "P_OUT_TRIES failed requests end the phase");
    let out = s.tx_ended(&at(now + 10));
    assert_eq!(ended(&out), Some(EndReason::OutletFailed));
}

#[test]
fn a_new_session_has_its_tries_again() {
    let outlet = work(true);
    let mut s = delivering(outlet);
    sent(&mut s, 1, false);
    s.outlet_replied(again(Sent::Delivery, None), &at(1_200));
    let due = at(1_200 + P_TX_RETRY_WAIT.get());
    assert_eq!(s.deadline(&due), [build(true)]);
    sent(&mut s, 1, true);
    s.outlet_replied(delivered(Sent::Delivery), &at(40_000));
    assert_eq!(s.built(None, &at(40_010)), tidy_and_end());
    s.tx_ended(&at(40_020));
    let out = s.trigger(
        TriggerKind::AfterRecording,
        &conditions(outlet),
        &at(50_000),
    );
    assert_eq!(out, [Out::JoinHome], "a new session has its tries again");
}

#[test]
fn a_retry_after_is_waited_when_it_fits_and_ends_the_phase_when_it_does_not() {
    let mut s = delivering(work(true));
    sent(&mut s, 3, false);
    let five = Some(Millis::from_secs(5));
    s.outlet_replied(again(Sent::Delivery, five), &at(2_000));
    assert_eq!(s.next_deadline(), Some(Millis::new(7_000)));
    assert_eq!(s.deadline(&at(7_000)), [build(true)]);
    sent(&mut s, 3, false);
    let long = Some(Millis::new(P_TX_AWAKE_MAX.get() + 1_000));
    let out = s.outlet_replied(again(Sent::Delivery, long), &at(8_000));
    assert_eq!(out.len(), 3, "{out:?}");
    assert_eq!(&out[1..], tidy_and_end());
    let out = s.tx_ended(&at(8_010));
    assert_eq!(ended(&out), Some(EndReason::OutletFailed));
}

#[test]
fn a_problem_ends_the_phase_at_once_and_is_not_tried_again() {
    for sent_kind in [Sent::Delivery, Sent::Pull] {
        let mut s = delivering(work(true));
        if sent_kind == Sent::Pull {
            s.built(None, &at(1_050));
            s.built(Some(request(0, true)), &at(1_060));
        } else {
            sent(&mut s, 3, true);
        }
        let out = s.outlet_replied(problem(sent_kind), &at(1_200));
        let mut expected = vec![settle(sent_kind, Class::Problem(OutProblem::Token), 401)];
        expected.extend(tidy_and_end());
        assert_eq!(out, expected, "{sent_kind:?}");
        let out = s.tx_ended(&at(1_210));
        assert_eq!(
            ended(&out),
            Some(EndReason::Empty),
            "no failure of the session"
        );
    }
}

#[test]
fn a_card_error_building_a_body_is_no_failed_request() {
    let mut s = delivering(work(true));
    let out = s.build_failed();
    assert_eq!(out, tidy_and_end(), "nothing to settle, no try counted");
    assert_eq!(ended(&s.tx_ended(&at(1_200))), Some(EndReason::Empty));
    assert!(
        s.build_failed().is_empty(),
        "outside the phase it is nothing"
    );
}

#[test]
fn the_awake_limit_ends_the_phase_like_any_step() {
    let steps: [fn(&mut Sync); 4] = [
        |_| {},
        |s| {
            sent(s, 3, true);
        },
        |s| {
            sent(s, 3, true);
            s.outlet_replied(again(Sent::Delivery, None), &at(1_150));
        },
        |s| {
            s.built(None, &at(1_050));
        },
    ];
    for (i, step) in steps.into_iter().enumerate() {
        let mut s = delivering(work(true));
        step(&mut s);
        let out = s.awake_max(&at(2_000));
        assert_eq!(out, [Out::Tx(TxCmd::End)], "step {i}");
        assert_eq!(ended(&s.tx_ended(&at(2_010))), Some(EndReason::AwakeMax));
    }
}

#[test]
fn the_awake_limit_before_the_organiser_answered_ends_the_session() {
    let mut s = Sync::new();
    s.trigger(TriggerKind::AfterRecording, &conditions(work(true)), &at(0));
    s.net(&joined(), &at(1_000));
    let out = s.awake_max(&at(1_100));
    assert_eq!(
        ended(&out),
        Some(EndReason::AwakeMax),
        "no `tx` thread: idle at once"
    );
    assert!(!s.is_running());
}

#[test]
fn a_memo_queued_during_the_phase_goes_after_the_request_in_flight_and_the_phase_comes_again() {
    let mut s = delivering(work(true));
    sent(&mut s, 3, true);
    assert!(s.enqueue(id(5), &at(1_150)).is_some());
    let out = s.trigger(TriggerKind::WebMode, &conditions(work(true)), &at(1_150));
    assert!(out.is_empty(), "the request in flight is not interrupted");
    let out = bare(s.outlet_replied(delivered(Sent::Delivery), &at(1_200)));
    assert_eq!(
        out,
        [
            settle(Sent::Delivery, Class::Delivered, 200),
            Out::Tx(TxCmd::Upload { id: id(5), part: 0 })
        ],
        "back to transcription"
    );
    assert!(!s.in_outlet());
    s.answer(id(5), 0, 1, Outcome::Text("hello".into()), &at(2_000));
    let out = bare(s.transcript_written(id(5), true, &at(2_100)));
    assert_eq!(
        out,
        [Out::Tx(TxCmd::Close), Out::CloseOrg],
        "the outlet phase comes again before the end"
    );
    assert!(s.in_outlet());
}

#[test]
fn a_memo_queued_while_a_failed_request_waits_is_sent_when_the_wait_ends() {
    let mut s = delivering(work(true));
    sent(&mut s, 3, true);
    s.outlet_replied(again(Sent::Delivery, None), &at(1_200));
    assert!(s.enqueue(id(5), &at(2_000)).is_some());
    let due = at(1_200 + P_TX_RETRY_WAIT.get());
    let out = bare(s.deadline(&due));
    assert_eq!(out, [Out::Tx(TxCmd::Upload { id: id(5), part: 0 })]);
}

#[test]
fn a_stop_waits_for_the_request_in_flight_and_ends_any_other_step_at_once() {
    let mut s = delivering(work(true));
    sent(&mut s, 3, true);
    assert!(s.battery(5).is_empty(), "the request is answered first");
    let out = s.outlet_replied(delivered(Sent::Delivery), &at(1_200));
    assert_eq!(out[0], settle(Sent::Delivery, Class::Delivered, 200));
    assert_eq!(&out[1..], tidy_and_end());
    assert_eq!(ended(&s.tx_ended(&at(1_210))), Some(EndReason::BatteryLow));

    let mut s = delivering(work(true));
    let out = s.battery(5);
    assert_eq!(out, [Out::Tx(TxCmd::End)], "the store is only building");
    assert!(s
        .tx_ended(&at(1_200))
        .contains(&Out::Ended(EndReason::BatteryLow)));
    assert!(
        s.built(Some(request(1, false)), &at(1_210)).is_empty(),
        "late answer"
    );
}

#[test]
fn turning_transcription_off_does_not_end_the_outlet() {
    let mut s = delivering(work(true));
    assert!(s.setting_off().is_empty());
    assert!(s.in_outlet());
}

#[test]
fn a_report_for_another_request_is_dropped() {
    let mut s = delivering(work(true));
    assert!(
        s.outlet_replied(delivered(Sent::Delivery), &at(1_050))
            .is_empty(),
        "nothing is out yet"
    );
    sent(&mut s, 3, true);
    assert!(s
        .outlet_replied(delivered(Sent::Pull), &at(1_200))
        .is_empty());
    assert!(s
        .outlet_replied(delivered(Sent::Audio(id(1))), &at(1_200))
        .is_empty());
    assert_eq!(
        s.outlet_replied(delivered(Sent::Delivery), &at(1_300))
            .len(),
        2
    );
}

#[test]
fn the_network_going_down_ends_the_session() {
    let mut s = delivering(work(true));
    sent(&mut s, 3, true);
    assert_eq!(s.net(&NetEvent::Stopped, &at(1_200)), [Out::Tx(TxCmd::End)]);
    assert_eq!(ended(&s.tx_ended(&at(1_210))), Some(EndReason::NetDown));
    assert!(s
        .outlet_replied(delivered(Sent::Delivery), &at(1_220))
        .is_empty());
}

#[test]
fn a_certificate_that_fails_on_the_time_makes_the_next_session_sync_the_clock() {
    let mut s = delivering(work(true));
    sent(&mut s, 3, true);
    let reply = Reply {
        sent: Sent::Delivery,
        answer: Answer::TryAgain(TryAgain {
            why: Why::CertTime,
            retry_after: None,
        }),
        status: None,
    };
    s.outlet_replied(reply, &at(1_200));
    s.awake_max(&at(1_300));
    s.tx_ended(&at(1_310));
    let station = Conditions {
        station: Station::Joined,
        ..conditions(work(true))
    };
    let out = s.trigger(TriggerKind::WebMode, &station, &at(5_000));
    assert_eq!(out, [Out::SyncClock]);
}

#[test]
fn the_audio_entries_go_one_by_one_between_the_deliveries_and_the_pull() {
    let outlet = OutletWork {
        pull: false,
        audio: true,
        ..work(true)
    };
    let mut s = delivering(outlet);
    let out = s.built(None, &at(1_100));
    assert_eq!(out, [build_audio()], "the entry is asked of the store");
    let out = s.built_audio(Some(audio(7)), &at(1_110));
    assert_eq!(out, [Out::Tx(TxCmd::Audio(audio(7)))]);
    assert!(
        s.outlet_replied(delivered(Sent::Delivery), &at(1_150))
            .is_empty(),
        "the answer of another kind of request is dropped"
    );
    let out = s.outlet_replied(delivered(Sent::Audio(id(7))), &at(1_200));
    assert_eq!(
        out,
        [
            settle(Sent::Audio(id(7)), Class::Delivered, 200),
            build_audio()
        ],
        "the next entry is asked for"
    );
    s.built_audio(Some(audio(8)), &at(1_210));
    let out = s.outlet_replied(again(Sent::Audio(id(8)), None), &at(1_300));
    assert_eq!(out, [settle(Sent::Audio(id(8)), Class::TryAgain, 503)]);
    let due = at(1_300 + P_TX_RETRY_WAIT.get());
    assert_eq!(
        s.deadline(&due),
        [build_audio()],
        "built again, so the switch is looked at before the new try"
    );
    s.built_audio(Some(audio(8)), &due);
    let out = s.outlet_replied(delivered(Sent::Audio(id(8))), &at(40_000));
    assert_eq!(out[1], build_audio());
    let out = s.built_audio(None, &at(40_010));
    assert_eq!(out, tidy_and_end(), "no pull: the switch is off");
}

#[test]
fn audio_failures_count_against_the_tries_of_the_session() {
    let outlet = OutletWork {
        pull: false,
        audio: true,
        ..work(true)
    };
    let mut s = delivering(outlet);
    s.built(None, &at(1_100));
    let mut ms = 1_200;
    for _ in 1..P_OUT_TRIES {
        s.built_audio(Some(audio(7)), &at(ms));
        s.outlet_replied(again(Sent::Audio(id(7)), None), &at(ms + 10));
        ms += P_TX_RETRY_WAIT.get() + 100;
        assert_eq!(s.deadline(&at(ms)), [build_audio()]);
    }
    s.built_audio(Some(audio(7)), &at(ms));
    let out = s.outlet_replied(again(Sent::Audio(id(7)), None), &at(ms + 10));
    assert_eq!(
        &out[1..],
        tidy_and_end(),
        "P_OUT_TRIES failed audio requests end the phase"
    );
    let out = s.tx_ended(&at(ms + 20));
    assert_eq!(ended(&out), Some(EndReason::OutletFailed));
}

#[test]
fn with_send_audio_off_the_phase_does_not_ask_for_audio() {
    let mut s = delivering(work(true));
    let out = s.built(None, &at(1_100));
    assert_eq!(out, [Out::Outlet(OutletOut::Build(Ask::Pull))]);
}

#[test]
fn nothing_to_send_for_audio_goes_on_to_the_pull() {
    let mut s = delivering(audio_on());
    s.built(None, &at(1_100));
    let out = s.built_audio(None, &at(1_110));
    assert_eq!(out, [Out::Outlet(OutletOut::Build(Ask::Pull))]);
}

#[test]
fn audio_comes_before_the_pull() {
    let mut s = delivering(audio_on());
    s.built(None, &at(1_100));
    s.built_audio(Some(audio(7)), &at(1_110));
    let out = s.outlet_replied(delivered(Sent::Audio(id(7))), &at(1_200));
    assert_eq!(out[1], build_audio());
    let out = s.built_audio(None, &at(1_210));
    assert_eq!(out, [Out::Outlet(OutletOut::Build(Ask::Pull))]);
}

#[test]
fn the_phase_follows_what_the_application_says_of_the_outlet_when_it_is_reached() {
    // nothing is pending and the pull is off by then: the session ends as before
    let mut s = Sync::new();
    assert!(s.enqueue(id(1), &at(0)).is_some());
    s.trigger(TriggerKind::AfterRecording, &conditions(work(true)), &at(0));
    s.net(&joined(), &at(1_000));
    s.answer(id(1), 0, 1, Outcome::Text("hello".into()), &at(2_000));
    s.set_outlet(OutletWork::default());
    let out = bare(s.transcript_written(id(1), true, &at(2_100)));
    assert_eq!(out, [Out::Tx(TxCmd::End)]);
    assert_eq!(ended(&s.tx_ended(&at(2_200))), Some(EndReason::Empty));
}

#[test]
fn an_organiser_that_lets_go_of_the_session_leads_to_the_phase() {
    let mut s = Sync::new();
    s.hold(true, &at(0));
    s.trigger(TriggerKind::Wake, &conditions(work(true)), &at(0));
    assert!(s.net(&joined(), &at(1_000)).is_empty());
    assert!(s.is_organising());
    assert_eq!(s.hold(false, &at(2_000)), [Out::CloseOrg]);
    assert!(s.in_outlet());
}

#[test]
fn a_session_with_the_outlet_off_ends_exactly_as_before() {
    let mut s = Sync::new();
    assert!(s.enqueue(id(1), &at(0)).is_some());
    s.trigger(
        TriggerKind::AfterRecording,
        &conditions(OutletWork::default()),
        &at(0),
    );
    s.net(&joined(), &at(1_000));
    s.answer(id(1), 0, 1, Outcome::Text("hello".into()), &at(2_000));
    let out = bare(s.transcript_written(id(1), true, &at(2_100)));
    assert_eq!(out, [Out::Tx(TxCmd::End)]);
    assert!(!s.in_outlet());
}

fn testing(outlet: OutletWork) -> Sync {
    let mut s = Sync::new();
    let out = s.trigger(TriggerKind::WebMode, &conditions(outlet), &at(0));
    assert_eq!(out, [Out::JoinHome]);
    assert_eq!(s.net(&joined(), &at(1_000)), [Out::CloseOrg]);
    let out = s.org_closed(&at(1_010));
    assert_eq!(
        out,
        [
            Out::Tx(TxCmd::Begin),
            Out::Outlet(OutletOut::Build(Ask::Test))
        ],
        "the test heads the first request"
    );
    s
}

fn test_only() -> OutletWork {
    OutletWork {
        test: true,
        ..OutletWork::default()
    }
}

#[test]
fn a_test_starts_a_session_on_its_own_and_ends_it_when_the_outlet_is_off() {
    let mut s = testing(test_only());
    let out = s.built(Some(request(0, false)), &at(1_020));
    assert_eq!(out, [Out::Tx(TxCmd::Test(request(0, false)))]);
    let out = s.outlet_replied(delivered(Sent::Test), &at(1_200));
    let mut expected = vec![settle(Sent::Test, Class::Delivered, 200)];
    expected.extend(tidy_and_end());
    assert_eq!(out, expected, "OUTLET is off: a pass sends nothing more");
}

#[test]
fn a_test_that_passes_lifts_a_stop_and_the_deliveries_follow_in_the_same_phase() {
    // the problem stops the deliveries, the test with the right token resumes them
    let stopped = OutletWork {
        pending: true,
        pull: false,
        stopped: true,
        test: true,
        ready: false,
        ..OutletWork::default()
    };
    let mut s = testing(stopped);
    s.built(Some(request(0, false)), &at(1_020));
    let out = s.outlet_replied(delivered(Sent::Test), &at(1_200));
    assert_eq!(
        out,
        [settle(Sent::Test, Class::Delivered, 200), build(false),]
    );
    sent(&mut s, 2, false);
    let out = s.outlet_replied(delivered(Sent::Delivery), &at(1_300));
    assert_eq!(out.last(), Some(&build(false)), "the waiting events go");
}

#[test]
fn a_test_that_fails_ends_the_phase_without_a_try_and_is_not_made_again() {
    for reply in [problem(Sent::Test), again(Sent::Test, None)] {
        let mut s = testing(OutletWork {
            pending: true,
            stopped: true,
            ..test_only()
        });
        s.built(Some(request(0, false)), &at(1_020));
        let class = reply.answer.class();
        let out = s.outlet_replied(reply, &at(1_200));
        let mut expected = vec![Out::Outlet(OutletOut::Settle(Settle {
            sent: Sent::Test,
            class,
            status: out_status(&out),
        }))];
        expected.extend(tidy_and_end());
        assert_eq!(out, expected, "{class:?}");
        let out = s.tx_ended(&at(1_210));
        assert_eq!(
            ended(&out),
            Some(EndReason::Empty),
            "no failure of the session"
        );
    }
}

fn out_status(out: &[Out]) -> Option<u16> {
    match out.first() {
        Some(Out::Outlet(OutletOut::Settle(settle))) => settle.status,
        _ => None,
    }
}

#[test]
fn a_test_asked_while_the_phase_delivers_goes_before_the_next_batch() {
    let mut s = delivering(work(true));
    sent(&mut s, 2, false);
    s.set_outlet(OutletWork {
        test: true,
        ..work(true)
    });
    let out = s.outlet_replied(delivered(Sent::Delivery), &at(1_200));
    assert_eq!(
        out.last(),
        Some(&Out::Outlet(OutletOut::Build(Ask::Test))),
        "the test heads the next request"
    );
}

#[test]
fn a_report_for_the_test_when_none_is_out_is_dropped() {
    let mut s = delivering(work(true));
    assert!(s
        .outlet_replied(delivered(Sent::Test), &at(1_100))
        .is_empty());
}

// --- web mode: the start's pull and the capture -----------------

#[test]
fn web_mode_s_start_runs_a_session_for_the_pull_alone() {
    let pull_only = OutletWork {
        ready: true,
        pull: true,
        ..OutletWork::default()
    };
    let mut s = Sync::new();
    let out = s.trigger(TriggerKind::WebMode, &conditions(pull_only), &at(0));
    assert_eq!(
        out,
        [Out::Skipped(SkipReason::NothingQueued)],
        "no other trigger runs for a pull"
    );

    let start = OutletWork {
        web_start: true,
        ..pull_only
    };
    let out = s.trigger(TriggerKind::WebMode, &conditions(start), &at(0));
    assert_eq!(out, [Out::JoinHome]);
    assert_eq!(s.net(&joined(), &at(1_000)), [Out::CloseOrg]);
    let out = s.org_closed(&at(1_010));
    assert_eq!(out, [Out::Tx(TxCmd::Begin), build(true)]);
    let out = s.built(None, &at(1_020));
    assert_eq!(out, [Out::Outlet(OutletOut::Build(Ask::Pull))]);
    let out = s.built(Some(request(0, true)), &at(1_030));
    assert_eq!(out, [Out::Tx(TxCmd::Pull(request(0, true)))]);
    let out = s.outlet_replied(delivered(Sent::Pull), &at(1_200));
    let mut expected = vec![settle(Sent::Pull, Class::Delivered, 200)];
    expected.extend(tidy_and_end());
    assert_eq!(out, expected, "the pull done, the session ends");
}

#[test]
fn the_start_s_pull_is_none_with_the_pull_off_or_the_outlet_not_ready() {
    for start in [
        OutletWork {
            pull: false,
            ..work(false)
        },
        OutletWork {
            ready: false,
            ..work(false)
        },
    ] {
        let mut s = Sync::new();
        let c = conditions(OutletWork {
            web_start: true,
            ..start
        });
        let out = s.trigger(TriggerKind::WebMode, &c, &at(0));
        assert_eq!(out, [Out::Skipped(SkipReason::NothingQueued)], "{start:?}");
    }
}

fn captured(outlet: OutletWork) -> OutletWork {
    OutletWork {
        capture: true,
        ..outlet
    }
}

#[test]
fn a_capture_drops_the_request_in_flight_without_a_try_and_it_is_made_again_whole() {
    let mut s = delivering(work(true));
    sent(&mut s, 2, true);
    let out = s.outlet_gate(true, &at(1_200));
    assert_eq!(out, [Out::Tx(TxCmd::Hold)], "the request is dropped");
    assert!(s.in_outlet() && s.is_running(), "the session waits");

    // its answer, if one still comes, is nobody's
    let late = s.outlet_replied(delivered(Sent::Delivery), &at(1_300));
    assert!(
        late.is_empty(),
        "not settled: the events stay in the outbox"
    );
    assert!(
        s.outlet_gate(true, &at(1_400)).is_empty(),
        "nothing more while the capture runs"
    );

    // the capture ends: the same request is built again, pull and all
    let out = s.outlet_gate(false, &at(9_000));
    assert_eq!(out, [build(true)]);
    sent(&mut s, 2, true);
    // no try was spent: P_OUT_TRIES - 1 failures still leave tries for the phase
    for round in 1..P_OUT_TRIES {
        let out = s.outlet_replied(again(Sent::Delivery, None), &at(10_000 + u64::from(round)));
        assert!(
            !out.contains(&Out::Tx(TxCmd::End)),
            "failure {round} of {P_OUT_TRIES}: tries are left"
        );
        let wait = s.next_deadline().expect("a wait");
        let out = s.deadline(&Now {
            mono: wait,
            ..at(0)
        });
        assert_eq!(out, [build(true)]);
        sent(&mut s, 2, true);
    }
}

#[test]
fn a_try_that_failed_before_the_capture_stays_counted() {
    let mut s = delivering(work(true));
    sent(&mut s, 2, false);
    for _ in 1..P_OUT_TRIES {
        s.outlet_replied(again(Sent::Delivery, None), &at(1_200));
        let wait = s.next_deadline().expect("a wait");
        s.deadline(&Now {
            mono: wait,
            ..at(0)
        });
        sent(&mut s, 2, false);
    }
    s.outlet_gate(true, &at(9_000));
    let out = s.outlet_gate(false, &at(9_500));
    assert_eq!(out, [build(true)]);
    sent(&mut s, 2, false);
    let out = s.outlet_replied(again(Sent::Delivery, None), &at(9_600));
    assert!(
        out.contains(&Out::Tx(TxCmd::End)) && out.contains(&Out::Outlet(OutletOut::Tidy)),
        "the third failure ends the phase, as without the capture: {out:?}"
    );
}

#[test]
fn a_capture_during_the_retry_wait_holds_it_and_the_request_is_built_again_after() {
    let mut s = delivering(work(true));
    sent(&mut s, 1, false);
    s.outlet_replied(again(Sent::Delivery, None), &at(1_200));
    assert!(s.next_deadline().is_some());
    let out = s.outlet_gate(true, &at(2_000));
    assert!(
        out.is_empty(),
        "nothing is in flight: no order to the thread"
    );
    assert_eq!(
        s.next_deadline(),
        None,
        "the wait is over, the hold is not a timer"
    );
    let due = Now {
        mono: Millis::new(1_200 + P_TX_RETRY_WAIT.get()),
        ..at(0)
    };
    assert!(s.deadline(&due).is_empty());
    assert_eq!(s.outlet_gate(false, &at(20_000)), [build(true)]);
}

#[test]
fn a_request_built_during_a_capture_is_dropped_and_asked_for_again_after_it() {
    let mut s = delivering(work(true));
    let out = s.outlet_gate(true, &at(1_050));
    assert!(out.is_empty(), "the store builds it: nothing to drop yet");
    let out = s.built(Some(request(2, true)), &at(1_100));
    assert!(out.is_empty(), "it is not sent");
    assert_eq!(s.outlet_gate(false, &at(5_000)), [build(true)]);
    sent(&mut s, 2, true);
}

#[test]
fn a_session_that_reaches_the_outlet_during_a_capture_waits_before_closing_anything() {
    let mut s = Sync::new();
    let c = conditions(captured(work(true)));
    assert_eq!(s.trigger(TriggerKind::WebMode, &c, &at(0)), [Out::JoinHome]);
    let out = s.net(&joined(), &at(1_000));
    assert!(out.is_empty(), "no thread is started, nothing is closed");
    assert!(s.in_outlet());
    assert_eq!(s.outlet_gate(false, &at(7_000)), [Out::CloseOrg]);
}

#[test]
fn a_capture_that_starts_while_the_connections_close_holds_the_phase_before_its_first_request() {
    let mut s = Sync::new();
    s.trigger(TriggerKind::WebMode, &conditions(work(true)), &at(0));
    assert_eq!(s.net(&joined(), &at(1_000)), [Out::CloseOrg]);
    assert!(
        s.outlet_gate(true, &at(1_005)).is_empty(),
        "the closing runs on"
    );
    let out = s.org_closed(&at(1_010));
    assert_eq!(out, [Out::Tx(TxCmd::Begin)], "and then waits");
    assert_eq!(s.outlet_gate(false, &at(6_000)), [build(true)]);
}

#[test]
fn a_capture_at_the_checkpoint_after_the_deliveries_holds_the_pull() {
    let mut s = delivering(work(true));
    s.outlet_gate(true, &at(1_050));
    let out = s.built(None, &at(1_100));
    assert!(
        out.is_empty(),
        "no audio, no pull request while it runs: {out:?}"
    );
    assert_eq!(
        s.outlet_gate(false, &at(8_000)),
        [Out::Outlet(OutletOut::Build(Ask::Pull))]
    );
}

#[test]
fn a_pull_in_flight_is_dropped_and_asked_for_again() {
    let mut s = delivering(work(true));
    let out = s.built(None, &at(1_020));
    assert_eq!(out, [Out::Outlet(OutletOut::Build(Ask::Pull))]);
    s.built(Some(request(0, true)), &at(1_030));
    assert_eq!(s.outlet_gate(true, &at(1_100)), [Out::Tx(TxCmd::Hold)]);
    assert_eq!(
        s.outlet_gate(false, &at(3_000)),
        [Out::Outlet(OutletOut::Build(Ask::Pull))]
    );
}

#[test]
fn audio_in_flight_is_dropped_and_built_again_whole() {
    let mut s = delivering(audio_on());
    s.built(None, &at(1_020));
    s.built_audio(Some(audio(4)), &at(1_030));
    assert_eq!(s.outlet_gate(true, &at(1_100)), [Out::Tx(TxCmd::Hold)]);
    let out = s.outlet_gate(false, &at(3_000));
    assert_eq!(
        out,
        [build_audio()],
        "asked for again, the same entry whole"
    );
}

#[test]
fn audio_being_built_when_a_capture_starts_is_held_and_not_sent() {
    let mut s = delivering(audio_on());
    s.built(None, &at(1_020));
    assert!(s.outlet_gate(true, &at(1_030)).is_empty());
    assert!(s.built_audio(Some(audio(4)), &at(1_040)).is_empty());
    assert_eq!(s.outlet_gate(false, &at(3_000)), [build_audio()]);
}

#[test]
fn a_test_in_flight_waits_for_the_capture_and_is_sent_again() {
    let mut s = testing(test_only());
    s.built(Some(request(0, false)), &at(1_020));
    let out = s.outlet_gate(true, &at(1_100));
    assert_eq!(
        out,
        [Out::Outlet(OutletOut::TestWaits), Out::Tx(TxCmd::Hold)],
        "the page's test waits again"
    );
    let out = s.outlet_gate(false, &at(4_000));
    assert_eq!(out, [Out::Outlet(OutletOut::Build(Ask::Test))]);
}

#[test]
fn the_gate_does_nothing_outside_the_outlet_phase() {
    let mut s = Sync::new();
    assert!(s.outlet_gate(true, &at(0)).is_empty());
    assert!(s.outlet_gate(false, &at(0)).is_empty());
    let c = conditions(OutletWork::default());
    s.enqueue(id(1), &at(0));
    s.trigger(TriggerKind::WebMode, &c, &at(0));
    s.net(&joined(), &at(1_000));
    assert!(
        s.outlet_gate(true, &at(1_100)).is_empty(),
        "transcription is not affected by a capture"
    );
}

#[test]
fn a_battery_stop_or_the_awake_limit_ends_a_held_phase() {
    let mut s = delivering(work(true));
    s.outlet_gate(true, &at(1_050));
    s.built(Some(request(1, true)), &at(1_060));
    let out = s.awake_max(&at(1_100));
    assert_eq!(ended(&out), None, "the thread is stopped first");
    assert!(out.contains(&Out::Tx(TxCmd::End)));

    let mut s = delivering(work(true));
    s.outlet_gate(true, &at(1_050));
    s.built(Some(request(1, true)), &at(1_060));
    let out = s.battery(3);
    assert!(out.contains(&Out::Tx(TxCmd::End)), "{out:?}");
}

#[test]
fn a_memo_queued_during_a_capture_is_transcribed_before_the_phase_goes_on() {
    let mut s = delivering(work(true));
    sent(&mut s, 1, false);
    s.outlet_gate(true, &at(1_100));
    s.enqueue(id(2), &at(1_150));
    let out = s.outlet_gate(false, &at(2_000));
    assert!(
        matches!(out.as_slice(), [Out::Tx(TxCmd::Upload { .. })]),
        "uploads are not affected by a capture, the phase comes again: {out:?}"
    );
}

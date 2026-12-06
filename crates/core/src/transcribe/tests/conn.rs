// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The connectors' phase of the session machine: one test per transition.

use core::net::Ipv4Addr;

use crate::connect::conv::{Batch, Class, Pushed, Refusal, RemoteFields, RemoteItem, RemoteRef};
use crate::connect::phase::{
    Ask, Built, ConnOrder, ConnOut, ConnReply, Fail, Job, Put, Puts, ReadAsk, Settle, SlotWork,
    Store,
};
use crate::connect::{
    ConnWork, Outcome as ConnOutcome, Problem as ConnProblem, ReadCursor, Reason, Seen, Slot,
};
use crate::outlet::phase::{Ask as OutAsk, OutletOut, OutletWork};
use crate::params::{
    P_CONN_APPLY_MAX, P_CONN_BUDGET, P_CONN_TRIES, P_TX_AWAKE_MAX, P_TX_RETRY_WAIT,
};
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
const CAL: Slot = Slot::Cal;
const TASK: Slot = Slot::Task;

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

fn ready(waiting: u32) -> SlotWork {
    SlotWork {
        ready: true,
        waiting,
        read_due: false,
        oauth: false,
        first: false,
    }
}

fn oauth(waiting: u32) -> SlotWork {
    SlotWork {
        oauth: true,
        ..ready(waiting)
    }
}

fn work(cal: SlotWork, task: SlotWork) -> ConnWork {
    ConnWork {
        slots: [cal, task],
        jobs: [Job::Sync; 2],
        capture: false,
    }
}

fn conditions(conn: ConnWork) -> Conditions {
    Conditions {
        transcribe: true,
        key_set: true,
        problem: None,
        networks_saved: true,
        organise: false,
        battery: Some(80),
        saver: false,
        station: Station::Down,
        outlet: OutletWork::default(),
        conn,
    }
}

fn joined() -> NetEvent {
    NetEvent::Joined {
        ip: Ipv4Addr::new(192, 168, 1, 20),
        ssid: Ssid::parse("Home").expect("ssid"),
    }
}

fn fields(title: &str) -> RemoteFields {
    RemoteFields {
        title: title.to_owned(),
        ..RemoteFields::default()
    }
}

fn puts(n: u32) -> Puts {
    let list: Vec<Put> = (0..n)
        .map(|i| Put::Create {
            key: format!("k{i}"),
            fields: fields("t"),
        })
        .collect();
    Puts::from_slice(&list).expect("packs")
}

fn batch(n: usize) -> Batch {
    let items: Vec<RemoteItem> = (0..n)
        .map(|i| RemoteItem::new(RemoteRef::new(&format!("i{i}"), "v1"), fields("t")))
        .collect();
    Batch::from_slice(&items).expect("packs")
}

fn ask() -> ReadAsk {
    ReadAsk {
        cursor: None,
        list: None,
        spot: None,
    }
}

fn cursor(token: &str) -> ReadCursor {
    ReadCursor {
        token: Some(token.to_owned()),
        ..ReadCursor::default()
    }
}

fn confirmed(n: u32) -> Settle {
    Settle {
        confirmed: (0..n)
            .map(|i| Pushed {
                key: format!("k{i}"),
                remote: Some(RemoteRef::new(&format!("r{i}"), "v1")),
                occ: None,
            })
            .collect(),
        refused: Vec::new(),
    }
}

fn build(slot: Slot, ask: Ask) -> Out {
    Out::Conn(ConnOut::Build { slot, ask })
}

fn order(order: ConnOrder) -> Out {
    Out::Tx(TxCmd::Conn(order))
}

fn store_end(slot: Slot, read: bool, fail: Option<Fail>) -> Out {
    Out::Conn(ConnOut::Store {
        slot,
        store: Store::End { read, fail },
    })
}

fn failed(slot: Slot, class: Class, status: Option<u16>) -> ConnReply {
    ConnReply::Failed {
        slot,
        class,
        status,
    }
}

fn pushed_ok(slot: Slot, n: u32) -> ConnReply {
    ConnReply::Pushed {
        slot,
        settle: confirmed(n),
        end: Class::Ok,
        status: Some(207),
    }
}

fn read_done(slot: Slot) -> ConnReply {
    ConnReply::ReadDone {
        slot,
        cursor: Some(cursor("c1")),
        full: false,
        refused: Vec::new(),
        margin: None,
    }
}

fn ended(out: &[Out]) -> Option<EndReason> {
    out.iter().find_map(|o| match o {
        Out::Ended(reason) => Some(*reason),
        _ => None,
    })
}

/// A session of the connectors alone, joined, at the first connection's first step: the `tx` thread was started by
/// the phase (nothing was transcribed).
fn opened(conn: ConnWork) -> (Sync, Vec<Out>) {
    let mut s = Sync::new();
    let out = s.trigger(TriggerKind::AfterRecording, &conditions(conn), &at(0));
    assert_eq!(out, [Out::JoinHome]);
    assert_eq!(s.net(&joined(), &at(1_000)), [Out::CloseOrg]);
    assert!(s.in_conn());
    let out = s.org_closed(&at(1_010));
    (s, out)
}

/// The calendar alone (no OAuth), at its first `Build(Push)` at 1 010 ms.
fn pushing() -> Sync {
    let (s, out) = opened(work(ready(2), SlotWork::default()));
    assert_eq!(out, [Out::Tx(TxCmd::Begin), build(CAL, Ask::Push)]);
    s
}

/// A push of `n` changes was built at `ms` and answered `n` confirmed: the settle is out.
fn push_confirmed(s: &mut Sync, slot: Slot, n: u32, ms: u64) {
    let out = s.conn_built(slot, Some(Built::Push(puts(n))), &at(ms));
    assert_eq!(
        out,
        [order(ConnOrder::Push {
            slot,
            puts: puts(n)
        })]
    );
    let out = s.conn_replied(pushed_ok(slot, n), &at(ms + 100));
    assert_eq!(
        out,
        [Out::Conn(ConnOut::Settle {
            slot,
            settle: confirmed(n)
        })]
    );
}

/// Nothing (more) to push, one read that ends whole, nothing more to read, the turn's end stored and the connection
/// closed: ends in the step after `Closed`.
fn read_through(s: &mut Sync, slot: Slot, ms: u64) -> Vec<Out> {
    assert_eq!(s.conn_built(slot, None, &at(ms)), [build(slot, Ask::Read)]);
    assert_eq!(
        s.conn_built(slot, Some(Built::Read(ask())), &at(ms + 10)),
        [order(ConnOrder::Read { slot, ask: ask() })]
    );
    let out = s.conn_replied(read_done(slot), &at(ms + 20));
    assert_eq!(
        out,
        [Out::Conn(ConnOut::Store {
            slot,
            store: Store::Read {
                cursor: Some(cursor("c1")),
                full: false,
                refused: Vec::new(),
                margin: None,
            }
        })]
    );
    assert_eq!(s.conn_done(slot, &at(ms + 30)), [build(slot, Ask::Read)]);
    assert_eq!(
        s.conn_built(slot, None, &at(ms + 40)),
        [store_end(slot, true, None)]
    );
    assert_eq!(
        s.conn_done(slot, &at(ms + 50)),
        [order(ConnOrder::Close { slot })]
    );
    s.conn_replied(ConnReply::Closed(slot), &at(ms + 60))
}

fn end_out() -> Vec<Out> {
    vec![order_end()]
}

fn order_end() -> Out {
    Out::Tx(TxCmd::End)
}

// --- starting a session -------------------------------------------------------------------------------------

#[test]
fn a_connection_with_work_alone_starts_a_session_while_transcription_is_held_back() {
    for c in [
        Conditions {
            transcribe: false,
            ..conditions(work(ready(1), SlotWork::default()))
        },
        Conditions {
            key_set: false,
            ..conditions(work(ready(1), SlotWork::default()))
        },
        Conditions {
            problem: Some(Problem::KeyRejected),
            ..conditions(work(ready(1), SlotWork::default()))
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
fn a_read_due_alone_starts_a_session_a_ready_connection_alone_does_not() {
    let due = SlotWork {
        read_due: true,
        ..ready(0)
    };
    let mut s = Sync::new();
    let out = s.trigger(
        TriggerKind::Wake,
        &conditions(work(due, SlotWork::default())),
        &at(0),
    );
    assert_eq!(out, [Out::JoinHome]);

    let mut s = Sync::new();
    let out = s.trigger(
        TriggerKind::Wake,
        &conditions(work(ready(0), SlotWork::default())),
        &at(0),
    );
    assert_eq!(out, [Out::Skipped(SkipReason::NothingQueued)]);
}

#[test]
fn a_connection_that_is_not_ready_is_no_reason_and_the_other_conditions_still_hold_a_session_back()
{
    let stopped = SlotWork {
        ready: false,
        ..ready(3)
    };
    let mut s = Sync::new();
    let out = s.trigger(
        TriggerKind::Wake,
        &conditions(work(stopped, SlotWork::default())),
        &at(0),
    );
    assert_eq!(
        out,
        [Out::Skipped(SkipReason::NothingQueued)],
        "a connection that is not ready leaves nothing to do"
    );

    let c = work(ready(1), SlotWork::default());
    for (c, why) in [
        (
            Conditions {
                networks_saved: false,
                ..conditions(c)
            },
            SkipReason::NoNetwork,
        ),
        (
            Conditions {
                battery: Some(3),
                ..conditions(c)
            },
            SkipReason::BatteryLow,
        ),
        (
            Conditions {
                saver: true,
                ..conditions(c)
            },
            SkipReason::BatterySaver,
        ),
        (
            Conditions {
                station: Station::Hotspot,
                ..conditions(c)
            },
            SkipReason::Hotspot,
        ),
    ] {
        let mut s = Sync::new();
        let out = s.trigger(TriggerKind::Wake, &c, &at(0));
        assert_eq!(out, [Out::Skipped(why)]);
    }
}

#[test]
fn a_session_that_runs_for_a_memo_gives_every_ready_connection_its_turn() {
    let mut s = Sync::new();
    assert!(s.enqueue(id(1), &at(0)).is_some());
    let c = conditions(work(ready(0), SlotWork::default()));
    s.trigger(TriggerKind::AfterRecording, &c, &at(0));
    let out = s.net(&joined(), &at(1_000));
    assert_eq!(
        out,
        [
            Out::Tx(TxCmd::Begin),
            Out::Tx(TxCmd::Upload { id: id(1), part: 0 })
        ]
    );
    // the transcript is written; the memo is done; the connectors follow
    s.answer(id(1), 0, 1, Outcome::Text("hello".into()), &at(2_000));
    let out = s.transcript_written(id(1), true, &at(2_100));
    assert!(out.contains(&Out::Tx(TxCmd::Close)), "{out:?}");
    assert!(out.contains(&Out::CloseOrg), "{out:?}");
    assert!(s.in_conn());
    assert!(s.conn_slot().is_none());
    assert!(
        s.tx_closed(&at(2_200)).is_empty(),
        "the organiser still has to go"
    );
    let out = s.org_closed(&at(2_210));
    assert_eq!(out, [build(CAL, Ask::Push)], "the thread already runs");
    assert_eq!(s.conn_slot(), Some(CAL));
}

#[test]
fn nothing_ready_means_no_phase_and_the_session_ends_as_before() {
    let mut s = Sync::new();
    assert!(s.enqueue(id(1), &at(0)).is_some());
    s.trigger(
        TriggerKind::AfterRecording,
        &conditions(ConnWork::default()),
        &at(0),
    );
    s.net(&joined(), &at(1_000));
    s.answer(id(1), 0, 1, Outcome::Text("hello".into()), &at(2_000));
    let out = s.transcript_written(id(1), true, &at(2_100));
    assert!(!s.in_conn());
    assert!(out.contains(&order_end()), "{out:?}");
}

// --- one connection's turn ----------------------------------------------------------------------------------

#[test]
fn a_turn_pushes_reads_stores_and_closes_then_the_session_ends() {
    let mut s = pushing();
    push_confirmed(&mut s, CAL, 2, 1_100);
    assert_eq!(
        s.conn_done(CAL, &at(1_300)),
        [build(CAL, Ask::Push)],
        "the next push is built after the records are on the card"
    );
    let out = read_through(&mut s, CAL, 1_400);
    assert_eq!(out, end_out());
    let out = s.tx_ended(&at(1_600));
    assert_eq!(ended(&out), Some(EndReason::Empty));
    assert!(!s.is_running());
}

#[test]
fn an_oauth_connection_refreshes_first() {
    let (mut s, out) = opened(work(oauth(1), SlotWork::default()));
    assert_eq!(
        out,
        [
            Out::Tx(TxCmd::Begin),
            order(ConnOrder::Refresh { slot: CAL })
        ]
    );
    let out = s.conn_replied(ConnReply::Refreshed(CAL), &at(1_500));
    assert_eq!(out, [build(CAL, Ask::Push)]);
}

#[test]
fn the_calendar_goes_first_the_tasks_after_its_connection_is_closed_and_never_beside_it() {
    let (mut s, out) = opened(work(ready(1), ready(1)));
    assert_eq!(
        out,
        [Out::Tx(TxCmd::Begin), build(CAL, Ask::Push)],
        "the transcription connection opens and the calendar's push is built"
    );
    let out = read_through(&mut s, CAL, 1_100);
    assert_eq!(out, [build(TASK, Ask::Push)], "only after Closed");
    assert_eq!(s.conn_slot(), Some(TASK));
    let out = read_through(&mut s, TASK, 2_000);
    assert_eq!(out, end_out());
}

#[test]
fn an_unready_calendar_is_skipped_and_the_tasks_go_first() {
    let stopped = SlotWork {
        ready: false,
        ..ready(0)
    };
    let (_, out) = opened(work(stopped, ready(1)));
    assert_eq!(out, [Out::Tx(TxCmd::Begin), build(TASK, Ask::Push)]);
}

#[test]
fn a_push_that_confirms_nothing_goes_on_to_the_read_instead_of_building_the_same_push_again() {
    let mut s = pushing();
    s.conn_built(CAL, Some(Built::Push(puts(1))), &at(1_100));
    let refused = Settle {
        confirmed: Vec::new(),
        refused: vec![Refusal {
            id: "k0".into(),
            reason: Reason::TooLong,
        }],
    };
    let reply = ConnReply::Pushed {
        slot: CAL,
        settle: refused.clone(),
        end: Class::Ok,
        status: Some(207),
    };
    let out = s.conn_replied(reply, &at(1_200));
    assert_eq!(
        out,
        [Out::Conn(ConnOut::Settle {
            slot: CAL,
            settle: refused
        })]
    );
    assert_eq!(s.conn_done(CAL, &at(1_300)), [build(CAL, Ask::Read)]);
}

#[test]
fn a_push_with_nothing_to_record_does_not_wait_for_the_app() {
    let mut s = pushing();
    s.conn_built(CAL, Some(Built::Push(puts(1))), &at(1_100));
    let reply = ConnReply::Pushed {
        slot: CAL,
        settle: Settle::default(),
        end: Class::Ok,
        status: Some(207),
    };
    assert_eq!(s.conn_replied(reply, &at(1_200)), [build(CAL, Ask::Read)]);
}

#[test]
fn a_read_hands_its_batches_to_the_app_one_at_a_time() {
    let mut s = pushing();
    s.conn_built(CAL, None, &at(1_100));
    s.conn_built(CAL, Some(Built::Read(ask())), &at(1_110));
    let items = ConnReply::Items {
        slot: CAL,
        batch: batch(3),
        resume: Some(cursor("page2")),
    };
    let out = s.conn_replied(items, &at(1_200));
    assert_eq!(
        out,
        [Out::Conn(ConnOut::Apply {
            slot: CAL,
            batch: batch(3),
            resume: Some(cursor("page2"))
        })]
    );
    assert_eq!(
        s.conn_done(CAL, &at(1_300)),
        [order(ConnOrder::Next { slot: CAL })],
        "the next batch is asked for after the last record is on the card"
    );
    let lines = vec![Seen {
        href: "/a".into(),
        etag: "e".into(),
    }];
    let out = s.conn_replied(
        ConnReply::Listed {
            slot: CAL,
            lines: lines.clone(),
        },
        &at(1_400),
    );
    assert_eq!(out, [Out::Conn(ConnOut::Seen { slot: CAL, lines })]);
    assert_eq!(
        s.conn_done(CAL, &at(1_500)),
        [order(ConnOrder::Next { slot: CAL })]
    );
}

#[test]
fn the_read_time_is_recorded_with_nothing_new_and_not_for_a_read_that_did_not_end() {
    // a read with no items is a read
    let mut s = pushing();
    s.conn_built(CAL, None, &at(1_100));
    s.conn_built(CAL, Some(Built::Read(ask())), &at(1_110));
    let reply = ConnReply::ReadDone {
        slot: CAL,
        cursor: None,
        full: true,
        refused: Vec::new(),
        margin: None,
    };
    s.conn_replied(reply, &at(1_200));
    s.conn_done(CAL, &at(1_210));
    assert_eq!(
        s.conn_built(CAL, None, &at(1_220)),
        [store_end(CAL, true, None)]
    );

    // a read cut short by the turn's end is none
    let mut s = pushing();
    s.conn_built(CAL, None, &at(1_100));
    s.conn_built(CAL, Some(Built::Read(ask())), &at(1_110));
    let fail = Fail {
        outcome: ConnOutcome::Problem(ConnProblem::Gone),
        status: Some(404),
    };
    let out = s.conn_replied(
        failed(CAL, Class::Problem(ConnProblem::Gone), Some(404)),
        &at(1_200),
    );
    assert_eq!(out, [store_end(CAL, false, Some(fail))]);
}

#[test]
fn a_read_without_a_cursor_to_store_still_stores_the_refusals_it_met() {
    let mut s = pushing();
    s.conn_built(CAL, None, &at(1_100));
    s.conn_built(CAL, Some(Built::Read(ask())), &at(1_110));
    let refused = vec![Refusal {
        id: "x".into(),
        reason: Reason::Malformed,
    }];
    let reply = ConnReply::ReadDone {
        slot: CAL,
        cursor: None,
        full: true,
        refused: refused.clone(),
        margin: None,
    };
    assert_eq!(
        s.conn_replied(reply, &at(1_200)),
        [Out::Conn(ConnOut::Store {
            slot: CAL,
            store: Store::Read {
                cursor: None,
                full: true,
                refused,
                margin: None,
            }
        })]
    );
}

#[test]
fn several_reads_a_turn_run_one_after_the_other_and_the_read_time_follows_the_last() {
    let mut s = pushing();
    s.conn_built(CAL, None, &at(1_100));
    for n in 0..3 {
        let t = 1_200 + n * 100;
        let list = ReadAsk {
            cursor: None,
            list: Some(format!("l{n}")),
            spot: None,
        };
        assert_eq!(
            s.conn_built(CAL, Some(Built::Read(list.clone())), &at(t)),
            [order(ConnOrder::Read {
                slot: CAL,
                ask: list
            })]
        );
        s.conn_replied(read_done(CAL), &at(t + 10));
        assert_eq!(s.conn_done(CAL, &at(t + 20)), [build(CAL, Ask::Read)]);
    }
    assert_eq!(
        s.conn_built(CAL, None, &at(2_000)),
        [store_end(CAL, true, None)]
    );
}

// --- failures -----------------------------------------------------------------------------------------------

#[test]
fn a_try_again_waits_and_asks_for_the_same_request_again_and_a_second_that_cannot_wait_ends_the_turn(
) {
    let mut s = pushing();
    s.conn_built(CAL, Some(Built::Push(puts(1))), &at(1_100));
    // the first failure waits P_TX_RETRY_WAIT and asks for the push again
    let out = s.conn_replied(failed(CAL, Class::TRY_AGAIN, Some(503)), &at(2_000));
    assert!(out.is_empty());
    let due = Millis::new(2_000).saturating_add(P_TX_RETRY_WAIT);
    assert_eq!(s.next_deadline(), Some(due));
    assert!(s.deadline(&at(2_000 + 1)).is_empty(), "not before its time");
    let t = due.get();
    assert_eq!(s.deadline(&at(t)), [build(CAL, Ask::Push)]);
    assert_eq!(s.next_deadline(), None);
    s.conn_built(CAL, Some(Built::Push(puts(1))), &at(t + 10));

    // the second failure would have to wait 30 s more, which no longer fits in P_CONN_BUDGET
    let out = s.conn_replied(failed(CAL, Class::TRY_AGAIN, Some(503)), &at(t + 100));
    let fail = Fail {
        outcome: ConnOutcome::TryAgain,
        status: Some(503),
    };
    assert_eq!(out, [store_end(CAL, false, Some(fail))]);
}

#[test]
fn the_fast_tries_of_a_throttled_server_end_the_turn_at_p_conn_tries() {
    let mut s = pushing();
    let again = |secs| Class::TryAgain {
        retry_after: Some(secs),
    };
    for (n, t) in [(1, 1_100u64), (2, 4_000), (3, 8_000)] {
        s.conn_built(CAL, Some(Built::Push(puts(1))), &at(t));
        let out = s.conn_replied(failed(CAL, again(1), Some(429)), &at(t + 50));
        if n < 3 {
            assert!(out.is_empty(), "try {n}: waits");
            let due = s.next_deadline().expect("waits");
            assert_eq!(due.get(), t + 50 + 1_000, "Retry-After is raw seconds");
            let out = s.deadline(&at(due.get()));
            assert_eq!(out, [build(CAL, Ask::Push)]);
        } else {
            let fail = Fail {
                outcome: ConnOutcome::TryAgain,
                status: Some(429),
            };
            assert_eq!(
                out,
                [store_end(CAL, false, Some(fail))],
                "the third failed request ends the turn"
            );
            assert_eq!(s.next_deadline(), None);
        }
    }
}

#[test]
fn a_retry_after_that_does_not_fit_in_the_budget_ends_the_turn_at_once() {
    let mut s = pushing();
    s.conn_built(CAL, Some(Built::Push(puts(1))), &at(1_100));
    let class = Class::TryAgain {
        retry_after: Some(70),
    };
    let out = s.conn_replied(failed(CAL, class, Some(429)), &at(2_000));
    let fail = Fail {
        outcome: ConnOutcome::TryAgain,
        status: Some(429),
    };
    assert_eq!(
        out,
        [store_end(CAL, false, Some(fail))],
        "a Retry-After that does not fit the budget ends the turn"
    );
    assert!(s.next_deadline().is_none());
}

#[test]
fn a_wait_longer_than_the_awake_limit_ends_the_turn_whatever_the_budget() {
    let mut s = pushing();
    s.conn_built(CAL, Some(Built::Push(puts(1))), &at(1_100));
    let class = Class::TryAgain {
        retry_after: Some(u32::try_from(P_TX_AWAKE_MAX.get() / 1000).expect("small") + 1),
    };
    let out = s.conn_replied(failed(CAL, class, None), &at(1_200));
    assert!(
        matches!(out.as_slice(), [Out::Conn(ConnOut::Store { .. })]),
        "{out:?}"
    );
}

#[test]
fn a_problem_stops_the_turn_and_the_other_connection_and_the_session_carry_on() {
    let (mut s, _) = opened(work(ready(1), ready(1)));
    s.conn_built(CAL, Some(Built::Push(puts(1))), &at(1_100));
    let problem = Class::Problem(ConnProblem::Password);
    let out = s.conn_replied(failed(CAL, problem, Some(401)), &at(1_200));
    let fail = Fail {
        outcome: ConnOutcome::Problem(ConnProblem::Password),
        status: Some(401),
    };
    assert_eq!(
        out,
        [store_end(CAL, false, Some(fail))],
        "a problem ends the turn with its outcome"
    );
    assert_eq!(
        s.conn_done(CAL, &at(1_300)),
        [order(ConnOrder::Close { slot: CAL })]
    );
    let out = s.conn_replied(ConnReply::Closed(CAL), &at(1_400));
    assert_eq!(out, [build(TASK, Ask::Push)]);
    let out = read_through(&mut s, TASK, 2_000);
    assert_eq!(out, end_out());
    assert_eq!(ended(&s.tx_ended(&at(3_000))), Some(EndReason::Empty));
}

#[test]
fn a_refresh_that_is_refused_is_the_connections_problem() {
    let (mut s, _) = opened(work(oauth(1), SlotWork::default()));
    let problem = Class::Problem(ConnProblem::Revoked);
    let out = s.conn_replied(failed(CAL, problem, Some(400)), &at(1_200));
    let fail = Fail {
        outcome: ConnOutcome::Problem(ConnProblem::Revoked),
        status: Some(400),
    };
    assert_eq!(out, [store_end(CAL, false, Some(fail))]);
}

#[test]
fn what_a_failing_push_had_confirmed_is_recorded_before_the_wait() {
    let mut s = pushing();
    s.conn_built(CAL, Some(Built::Push(puts(3))), &at(1_100));
    let reply = ConnReply::Pushed {
        slot: CAL,
        settle: confirmed(2),
        end: Class::TRY_AGAIN,
        status: Some(503),
    };
    let out = s.conn_replied(reply, &at(1_200));
    assert_eq!(
        out,
        [Out::Conn(ConnOut::Settle {
            slot: CAL,
            settle: confirmed(2)
        })],
        "a change counts as sent once confirmed"
    );
    assert!(
        s.next_deadline().is_none(),
        "the wait starts after the records"
    );
    assert!(s.conn_done(CAL, &at(1_300)).is_empty());
    let due = s.next_deadline().expect("waits");
    assert_eq!(s.deadline(&at(due.get())), [build(CAL, Ask::Push)]);
}

#[test]
fn a_push_that_stops_at_a_problem_records_what_it_confirmed_and_ends_the_turn() {
    let mut s = pushing();
    s.conn_built(CAL, Some(Built::Push(puts(3))), &at(1_100));
    let reply = ConnReply::Pushed {
        slot: CAL,
        settle: confirmed(1),
        end: Class::Problem(ConnProblem::Permission),
        status: Some(403),
    };
    assert!(matches!(
        s.conn_replied(reply, &at(1_200)).as_slice(),
        [Out::Conn(ConnOut::Settle { .. })]
    ));
    let fail = Fail {
        outcome: ConnOutcome::Problem(ConnProblem::Permission),
        status: Some(403),
    };
    assert_eq!(
        s.conn_done(CAL, &at(1_300)),
        [store_end(CAL, false, Some(fail))]
    );
}

#[test]
fn a_read_that_fails_in_the_middle_is_asked_again_from_the_stored_position() {
    let mut s = pushing();
    s.conn_built(CAL, None, &at(1_100));
    s.conn_built(CAL, Some(Built::Read(ask())), &at(1_110));
    s.conn_replied(
        ConnReply::Items {
            slot: CAL,
            batch: batch(2),
            resume: Some(cursor("p2")),
        },
        &at(1_200),
    );
    s.conn_done(CAL, &at(1_300));
    let out = s.conn_replied(failed(CAL, Class::TRY_AGAIN, Some(500)), &at(1_400));
    assert!(out.is_empty());
    let due = s.next_deadline().expect("waits");
    assert_eq!(
        s.deadline(&at(due.get())),
        [build(CAL, Ask::Read)],
        "the app builds the read from what it stored"
    );
}

// --- budgets ------------------------------------------------------------------------------------------------

#[test]
fn the_budget_counts_from_the_first_request_and_ends_the_turn_at_a_boundary() {
    let mut s = pushing();
    // the first request goes out at 1 100 ms; the push takes the whole budget
    s.conn_built(CAL, Some(Built::Push(puts(1))), &at(1_100));
    let late = 1_100 + P_CONN_BUDGET.get();
    s.conn_replied(pushed_ok(CAL, 1), &at(late - 1));
    // just inside: the next push is built
    assert_eq!(s.conn_done(CAL, &at(late - 1)), [build(CAL, Ask::Push)]);
    s.conn_built(CAL, Some(Built::Push(puts(1))), &at(late - 1));
    s.conn_replied(pushed_ok(CAL, 1), &at(late));
    // the boundary: the turn ends, the remainder waits; no read counts as done
    assert_eq!(s.conn_done(CAL, &at(late)), [store_end(CAL, false, None)]);
}

#[test]
fn the_wait_before_the_first_request_is_not_the_turns_time() {
    let (mut s, _) = opened(work(ready(1), SlotWork::default()));
    let late = 10 * P_CONN_BUDGET.get();
    assert_eq!(
        s.conn_built(CAL, Some(Built::Push(puts(1))), &at(late)),
        [order(ConnOrder::Push {
            slot: CAL,
            puts: puts(1)
        })]
    );
}

#[test]
fn a_read_applies_at_most_p_conn_apply_max_items_and_the_next_session_goes_on() {
    let mut s = pushing();
    s.conn_built(CAL, None, &at(1_100));
    s.conn_built(CAL, Some(Built::Read(ask())), &at(1_110));
    let per = 20;
    let batches = P_CONN_APPLY_MAX / per;
    for n in 0..batches {
        let t = 1_200 + u64::try_from(n).expect("small") * 10;
        let reply = ConnReply::Items {
            slot: CAL,
            batch: batch(per),
            resume: None,
        };
        let out = s.conn_replied(reply, &at(t));
        assert!(
            matches!(out.as_slice(), [Out::Conn(ConnOut::Apply { .. })]),
            "batch {n}"
        );
        assert_eq!(
            s.conn_done(CAL, &at(t + 5)),
            [order(ConnOrder::Next { slot: CAL })]
        );
    }
    // one more would be over: it is not applied (it is read again by the next session)
    let reply = ConnReply::Items {
        slot: CAL,
        batch: batch(1),
        resume: None,
    };
    let out = s.conn_replied(reply, &at(5_000));
    assert_eq!(
        out,
        [store_end(CAL, false, None)],
        "a batch over the limit is not applied and the turn ends"
    );
}

// --- the first sync -------------------------------------------------------------------------------

fn first(waiting: u32) -> SlotWork {
    SlotWork {
        first: true,
        ..ready(waiting)
    }
}

/// The calendar alone on its first sync, at its first `Build(Read)` at 1 010 ms.
fn first_sync() -> Sync {
    let (s, out) = opened(work(first(2), SlotWork::default()));
    assert_eq!(
        out,
        [Out::Tx(TxCmd::Begin), build(CAL, Ask::Read)],
        "the first read comes before the first push"
    );
    s
}

#[test]
fn a_first_sync_reads_before_it_pushes_and_the_turn_ends_after_the_pushes() {
    let mut s = first_sync();
    assert_eq!(
        s.conn_built(CAL, Some(Built::Read(ask())), &at(1_100)),
        [order(ConnOrder::Read {
            slot: CAL,
            ask: ask()
        })]
    );
    let out = s.conn_replied(
        ConnReply::Items {
            slot: CAL,
            batch: batch(3),
            resume: None,
        },
        &at(1_200),
    );
    assert!(matches!(out.as_slice(), [Out::Conn(ConnOut::Apply { .. })]));
    assert_eq!(
        s.conn_done(CAL, &at(1_300)),
        [order(ConnOrder::Next { slot: CAL })]
    );
    let out = s.conn_replied(read_done(CAL), &at(1_400));
    assert!(matches!(out.as_slice(), [Out::Conn(ConnOut::Store { .. })]));
    assert_eq!(s.conn_done(CAL, &at(1_500)), [build(CAL, Ask::Read)]);
    // nothing more to read: now the pushes, the matched items waiting as updates among them
    assert_eq!(s.conn_built(CAL, None, &at(1_600)), [build(CAL, Ask::Push)]);
    push_confirmed(&mut s, CAL, 2, 1_700);
    assert_eq!(s.conn_done(CAL, &at(1_900)), [build(CAL, Ask::Push)]);
    assert_eq!(
        s.conn_built(CAL, None, &at(2_000)),
        [store_end(CAL, true, None)],
        "no second read after the pushes"
    );
    assert_eq!(
        s.conn_done(CAL, &at(2_100)),
        [order(ConnOrder::Close { slot: CAL })]
    );
}

#[test]
fn a_first_sync_with_nothing_to_push_ends_after_its_read() {
    let mut s = first_sync();
    s.conn_built(CAL, Some(Built::Read(ask())), &at(1_100));
    s.conn_replied(read_done(CAL), &at(1_200));
    assert_eq!(s.conn_done(CAL, &at(1_300)), [build(CAL, Ask::Read)]);
    assert_eq!(s.conn_built(CAL, None, &at(1_400)), [build(CAL, Ask::Push)]);
    assert_eq!(
        s.conn_built(CAL, None, &at(1_500)),
        [store_end(CAL, true, None)]
    );
}

#[test]
fn an_oauth_first_sync_refreshes_then_reads() {
    let first_oauth = SlotWork {
        oauth: true,
        ..first(1)
    };
    let (mut s, out) = opened(work(first_oauth, SlotWork::default()));
    assert_eq!(
        out,
        [
            Out::Tx(TxCmd::Begin),
            order(ConnOrder::Refresh { slot: CAL })
        ]
    );
    let out = s.conn_replied(ConnReply::Refreshed(CAL), &at(1_500));
    assert_eq!(out, [build(CAL, Ask::Read)]);
}

#[test]
fn a_first_read_that_does_not_end_pushes_nothing() {
    // the apply limit: the batch is read again by the next session, which is still a first sync
    let mut s = first_sync();
    s.conn_built(CAL, Some(Built::Read(ask())), &at(1_100));
    for n in 0..(P_CONN_APPLY_MAX / 20) {
        let t = 1_200 + u64::try_from(n).expect("small") * 10;
        let reply = ConnReply::Items {
            slot: CAL,
            batch: batch(20),
            resume: None,
        };
        s.conn_replied(reply, &at(t));
        s.conn_done(CAL, &at(t + 5));
    }
    let reply = ConnReply::Items {
        slot: CAL,
        batch: batch(1),
        resume: None,
    };
    let out = s.conn_replied(reply, &at(5_000));
    assert_eq!(out, [store_end(CAL, false, None)], "no push, no read time");

    // a problem in the read ends the turn the same way
    let mut s = first_sync();
    s.conn_built(CAL, Some(Built::Read(ask())), &at(1_100));
    let class = Class::Problem(ConnProblem::Password);
    let out = s.conn_replied(failed(CAL, class, Some(401)), &at(1_200));
    assert!(
        matches!(
            out.as_slice(),
            [Out::Conn(ConnOut::Store {
                store: Store::End { read: false, .. },
                ..
            })]
        ),
        "{out:?}"
    );
}

#[test]
fn only_a_first_sync_reads_first_the_next_turns_push_first() {
    let (_, out) = opened(work(ready(2), SlotWork::default()));
    assert_eq!(out, [Out::Tx(TxCmd::Begin), build(CAL, Ask::Push)]);
}

// --- the rest of the session ---------------------------------------------------------------------------------

#[test]
fn a_memo_queued_during_the_phase_goes_first_and_the_turn_goes_on_after_it() {
    let (mut s, _) = opened(work(ready(1), ready(1)));
    // the calendar's push is out when the memo is queued; the request in flight is answered first
    s.conn_built(CAL, Some(Built::Push(puts(1))), &at(1_100));
    assert!(s.enqueue(id(7), &at(1_150)).is_some());
    assert!(s
        .trigger(
            TriggerKind::AfterRecording,
            &conditions(work(ready(1), ready(1))),
            &at(1_150)
        )
        .is_empty());
    let out = s.conn_replied(pushed_ok(CAL, 1), &at(1_200));
    assert!(matches!(
        out.as_slice(),
        [Out::Conn(ConnOut::Settle { .. })]
    ));
    // the records are on the card: before the next request the memo is sent
    let out = s.conn_done(CAL, &at(1_300));
    assert!(
        out.contains(&Out::Tx(TxCmd::Upload { id: id(7), part: 0 })),
        "{out:?}"
    );
    assert!(!s.in_conn());
    s.answer(id(7), 0, 1, Outcome::Text("hi".into()), &at(2_000));
    let out = s.transcript_written(id(7), true, &at(2_100));
    assert!(s.in_conn(), "{out:?}");
    assert!(
        out.contains(&Out::Tx(TxCmd::Close)),
        "the connections close again first"
    );
    s.tx_closed(&at(2_200));
    let out = s.org_closed(&at(2_210));
    assert_eq!(
        out,
        [build(CAL, Ask::Push)],
        "the interrupted turn starts over, not the finished ones"
    );
}

#[test]
fn a_turn_that_is_over_is_not_repeated_after_a_memo_interrupted_the_next() {
    let (mut s, _) = opened(work(ready(1), ready(1)));
    let out = read_through(&mut s, CAL, 1_100);
    assert_eq!(out, [build(TASK, Ask::Push)]);
    assert!(s.enqueue(id(7), &at(1_300)).is_some());
    let out = s.conn_built(TASK, Some(Built::Push(puts(1))), &at(1_400));
    assert!(
        out.contains(&Out::Tx(TxCmd::Upload { id: id(7), part: 0 })),
        "{out:?}"
    );
    s.answer(id(7), 0, 1, Outcome::Text("hi".into()), &at(2_000));
    s.transcript_written(id(7), true, &at(2_100));
    s.tx_closed(&at(2_200));
    let out = s.org_closed(&at(2_210));
    assert_eq!(out, [build(TASK, Ask::Push)], "the calendar is done");
}

#[test]
fn a_capture_in_web_mode_holds_the_request_in_flight_and_it_is_made_again_whole() {
    let mut s = pushing();
    s.conn_built(CAL, Some(Built::Push(puts(1))), &at(1_100));
    // the request is dropped without an answer or a try
    assert_eq!(s.conn_gate(true, &at(1_200)), [Out::Tx(TxCmd::Hold)]);
    assert!(s.conn_gate(true, &at(1_250)).is_empty());
    assert!(s.in_conn());
    assert!(
        s.conn_replied(pushed_ok(CAL, 1), &at(1_300)).is_empty(),
        "a late answer is dropped"
    );
    assert_eq!(s.conn_gate(false, &at(5_000)), [build(CAL, Ask::Push)]);
    let out = s.conn_built(CAL, Some(Built::Push(puts(1))), &at(5_010));
    assert_eq!(out.len(), 1);
}

#[test]
fn a_capture_holds_the_read_and_the_next_batch_waits_for_it() {
    let mut s = pushing();
    s.conn_built(CAL, None, &at(1_100));
    s.conn_built(CAL, Some(Built::Read(ask())), &at(1_110));
    s.conn_replied(
        ConnReply::Items {
            slot: CAL,
            batch: batch(2),
            resume: None,
        },
        &at(1_200),
    );
    // the app is applying; the capture starts: nothing to drop
    assert!(s.conn_gate(true, &at(1_250)).is_empty());
    // the records are on the card, but the request for the next batch is held
    assert!(s.conn_done(CAL, &at(1_300)).is_empty());
    assert_eq!(s.conn_gate(false, &at(9_000)), [build(CAL, Ask::Read)]);
}

#[test]
fn a_capture_before_the_phase_opens_holds_it_and_the_connections_stay_as_they_are() {
    let mut s = Sync::new();
    assert!(s.enqueue(id(1), &at(0)).is_some());
    let c = conditions(work(ready(1), SlotWork::default()));
    s.trigger(TriggerKind::AfterRecording, &c, &at(0));
    s.net(&joined(), &at(1_000));
    s.conn_gate(true, &at(1_500));
    s.answer(id(1), 0, 1, Outcome::Text("hi".into()), &at(2_000));
    let out = s.transcript_written(id(1), true, &at(2_100));
    assert!(!out.contains(&Out::Tx(TxCmd::Close)), "{out:?}");
    assert!(!out.contains(&Out::CloseOrg), "{out:?}");
    let out = s.conn_gate(false, &at(4_000));
    assert!(
        out.contains(&Out::Tx(TxCmd::Close)) && out.contains(&Out::CloseOrg),
        "{out:?}"
    );
}

#[test]
fn a_capture_during_a_wait_holds_it_without_a_hold_command() {
    let mut s = pushing();
    s.conn_built(CAL, Some(Built::Push(puts(1))), &at(1_100));
    s.conn_replied(failed(CAL, Class::TRY_AGAIN, Some(500)), &at(1_200));
    assert!(s.next_deadline().is_some());
    assert!(s.conn_gate(true, &at(1_300)).is_empty());
    assert!(s.next_deadline().is_none());
    assert_eq!(s.conn_gate(false, &at(2_000)), [build(CAL, Ask::Push)]);
}

#[test]
fn the_awake_limit_ends_the_phase_like_any_step() {
    let mut s = pushing();
    s.conn_built(CAL, Some(Built::Push(puts(1))), &at(1_100));
    let out = s.awake_max(&at(900_000));
    assert_eq!(out, end_out());
    assert_eq!(ended(&s.tx_ended(&at(900_100))), Some(EndReason::AwakeMax));
}

#[test]
fn a_battery_stop_in_flight_is_answered_first_and_one_in_a_wait_ends_now() {
    let mut s = pushing();
    s.conn_built(CAL, Some(Built::Push(puts(1))), &at(1_100));
    assert!(
        s.battery(3).is_empty(),
        "the request in flight is answered first"
    );
    s.conn_replied(pushed_ok(CAL, 1), &at(1_200));
    let out = s.conn_done(CAL, &at(1_300));
    assert_eq!(out, end_out(), "no further request");
    assert_eq!(ended(&s.tx_ended(&at(1_400))), Some(EndReason::BatteryLow));

    let mut s = pushing();
    s.conn_built(CAL, Some(Built::Push(puts(1))), &at(1_100));
    s.conn_replied(failed(CAL, Class::TRY_AGAIN, None), &at(1_200));
    assert_eq!(s.battery(3), end_out());
}

#[test]
fn turning_transcription_off_does_not_end_the_connectors() {
    let mut s = pushing();
    assert!(s.setting_off().is_empty());
    assert!(s.in_conn());
}

#[test]
fn the_radio_going_down_ends_the_session() {
    let mut s = pushing();
    let out = s.net(&NetEvent::Stopped, &at(1_200));
    assert_eq!(out, end_out());
}

#[test]
fn a_reply_or_an_answer_for_another_slot_or_step_is_dropped() {
    let mut s = pushing();
    assert!(s.conn_replied(pushed_ok(TASK, 1), &at(1_100)).is_empty());
    assert!(
        s.conn_replied(pushed_ok(CAL, 1), &at(1_100)).is_empty(),
        "no push is out"
    );
    assert!(
        s.conn_done(CAL, &at(1_100)).is_empty(),
        "nothing was handed over"
    );
    assert!(s.conn_built(TASK, None, &at(1_100)).is_empty());
    s.conn_built(CAL, Some(Built::Push(puts(1))), &at(1_100));
    assert!(
        s.conn_built(CAL, None, &at(1_110)).is_empty(),
        "already built"
    );
    assert!(s
        .conn_replied(ConnReply::Closed(CAL), &at(1_120))
        .is_empty());
    assert!(s.in_conn());
}

#[test]
fn the_outlet_follows_the_connectors_in_the_same_session() {
    let outlet = OutletWork {
        ready: true,
        pending: true,
        pull: true,
        ..OutletWork::default()
    };
    let mut s = Sync::new();
    let c = Conditions {
        outlet,
        ..conditions(work(ready(1), SlotWork::default()))
    };
    s.trigger(TriggerKind::AfterRecording, &c, &at(0));
    s.net(&joined(), &at(1_000));
    s.org_closed(&at(1_010));
    let out = read_through(&mut s, CAL, 1_100);
    // the outlet reports what the connector changed in the same session
    assert_eq!(out, [Out::Tx(TxCmd::Close), Out::CloseOrg]);
    assert!(s.in_outlet());
    s.tx_closed(&at(1_300));
    let out = s.org_closed(&at(1_310));
    assert_eq!(
        out,
        [Out::Outlet(OutletOut::Build(OutAsk::Delivery {
            pull: true
        }))]
    );
}

#[test]
fn events_of_the_phase_outside_it_do_nothing() {
    let mut s = Sync::new();
    assert!(s
        .conn_built(CAL, Some(Built::Push(puts(1))), &at(0))
        .is_empty());
    assert!(s.conn_replied(ConnReply::Closed(CAL), &at(0)).is_empty());
    assert!(s.conn_done(CAL, &at(0)).is_empty());
    assert!(s.conn_gate(true, &at(0)).is_empty());
    assert!(s.conn_gate(false, &at(0)).is_empty());
}

#[test]
fn the_end_of_the_session_resets_the_phase_for_the_next_one() {
    let mut s = pushing();
    push_confirmed(&mut s, CAL, 1, 1_100);
    s.conn_done(CAL, &at(1_300));
    read_through(&mut s, CAL, 1_400);
    s.tx_ended(&at(1_700));
    let c = conditions(work(ready(1), SlotWork::default()));
    let out = s.trigger(TriggerKind::AfterRecording, &c, &at(100_000));
    assert_eq!(
        out,
        [Out::JoinHome],
        "a new session starts the turns afresh"
    );
    s.net(&joined(), &at(101_000));
    let out = s.org_closed(&at(101_010));
    assert_eq!(out, [Out::Tx(TxCmd::Begin), build(CAL, Ask::Push)]);
}

// --- random runs ----------------------------------------------------------------------------------------------

mod prop {
    use proptest::prelude::*;

    use super::*;

    const fn ix(slot: Slot) -> usize {
        slot.number() as usize - 1
    }

    /// A fake `app` and `tx` thread that answer whatever the machine asks, by dice, and check the rules of the
    /// phase on every output: one request at a time, a request only after the `app` has the last records on the
    /// card, the connections one after the other, the tries and the item limit, the turn's end stored once, and
    /// the session ending by itself.
    struct Rig {
        s: Sync,
        dice: Vec<u8>,
        pos: usize,
        ms: u64,
        order: Option<ConnOrder>,
        app: Option<ConnOut>,
        open: Option<Slot>,
        closed: [bool; 2],
        ends: [u32; 2],
        failures: [u32; 2],
        applied: [usize; 2],
        capture: bool,
        tx_ending: bool,
        ended: bool,
    }

    impl Rig {
        fn die(&mut self) -> u8 {
            // past the dice: answers that make progress and no capture
            let d = self.dice.get(self.pos).copied().unwrap_or(3);
            self.pos += 1;
            d
        }

        fn feed(&mut self, out: Vec<Out>) {
            for o in out {
                match &o {
                    Out::Tx(TxCmd::Conn(order)) => {
                        assert!(self.order.is_none(), "two requests at once: {o:?}");
                        assert!(
                            self.app.is_none(),
                            "a request before the app is done: {o:?}"
                        );
                        self.enter(order.slot());
                        self.order = Some(order.clone());
                    }
                    Out::Tx(TxCmd::Hold) => self.order = None,
                    Out::Tx(TxCmd::End) => self.tx_ending = true,
                    Out::Conn(step) => self.app_step(step, &o),
                    Out::Ended(_) => self.ended = true,
                    _ => {}
                }
            }
        }

        fn app_step(&mut self, step: &ConnOut, o: &Out) {
            let slot = match step {
                ConnOut::Build { slot, .. }
                | ConnOut::Settle { slot, .. }
                | ConnOut::Apply { slot, .. }
                | ConnOut::Seen { slot, .. }
                | ConnOut::Store { slot, .. }
                | ConnOut::Signed { slot, .. }
                | ConnOut::SignFailed { slot, .. }
                | ConnOut::Offered { slot, .. }
                | ConnOut::Revoked { slot } => *slot,
            };
            assert!(self.order.is_none(), "an app step beside a request: {o:?}");
            assert!(self.app.is_none(), "two app steps: {o:?}");
            self.enter(slot);
            match step {
                ConnOut::Store {
                    store: Store::End { .. },
                    ..
                } => self.ends[ix(slot)] += 1,
                ConnOut::Apply { batch, .. } => self.applied[ix(slot)] += batch.len(),
                _ => {}
            }
            self.app = Some(step.clone());
        }

        /// The first thing of a connection's turn: the other one is closed.
        fn enter(&mut self, slot: Slot) {
            if self.open != Some(slot) {
                if let Some(open) = self.open {
                    assert!(
                        self.closed[ix(open)],
                        "{open:?} is not closed before {slot:?}"
                    );
                }
                assert!(!self.closed[ix(slot)], "{slot:?} again after its close");
                self.open = Some(slot);
            }
        }

        fn answer_app(&mut self, step: ConnOut) -> Vec<Out> {
            let now = at(self.ms);
            match step {
                ConnOut::Build { slot, ask } => {
                    let d = self.die();
                    let built = match ask {
                        Ask::Push if d % 3 != 0 => Some(Built::Push(puts(1 + u32::from(d % 3)))),
                        Ask::Read if d % 3 != 0 => Some(Built::Read(ask_read())),
                        _ => None,
                    };
                    self.s.conn_built(slot, built, &now)
                }
                ConnOut::Settle { slot, .. }
                | ConnOut::Apply { slot, .. }
                | ConnOut::Seen { slot, .. }
                | ConnOut::Store { slot, .. }
                | ConnOut::Signed { slot, .. }
                | ConnOut::SignFailed { slot, .. }
                | ConnOut::Offered { slot, .. }
                | ConnOut::Revoked { slot } => self.s.conn_done(slot, &now),
            }
        }

        fn reply(&mut self, order: ConnOrder) -> Vec<Out> {
            let now = at(self.ms);
            let slot = order.slot();
            let d = self.die();
            let again = |d: u8| Class::TryAgain {
                retry_after: (d % 2 == 0).then_some(1 + u32::from(d) % 90),
            };
            let fail = |rig: &mut Rig, class: Class| {
                rig.failures[ix(slot)] += 1;
                failed(slot, class, Some(503))
            };
            let reply = match order {
                ConnOrder::Close { .. } => {
                    self.closed[ix(slot)] = true;
                    ConnReply::Closed(slot)
                }
                ConnOrder::Fetch { .. }
                | ConnOrder::List { .. }
                | ConnOrder::Revoke { .. }
                | ConnOrder::Redeem { .. } => order.not_run(),
                ConnOrder::Refresh { .. } => match d % 10 {
                    0..=6 => ConnReply::Refreshed(slot),
                    7 => fail(self, Class::TRY_AGAIN),
                    8 => fail(self, Class::Problem(ConnProblem::Revoked)),
                    _ => fail(self, again(d)),
                },
                ConnOrder::Push { puts, .. } => {
                    let n = u32::try_from(puts.len()).expect("small");
                    match d % 10 {
                        0..=5 => pushed_ok(slot, n),
                        6 => ConnReply::Pushed {
                            slot,
                            settle: Settle {
                                confirmed: Vec::new(),
                                refused: vec![Refusal {
                                    id: "k".into(),
                                    reason: Reason::Rejected,
                                }],
                            },
                            end: Class::Ok,
                            status: Some(207),
                        },
                        7 => {
                            self.failures[ix(slot)] += 1;
                            ConnReply::Pushed {
                                slot,
                                settle: confirmed(n / 2),
                                end: again(d),
                                status: Some(503),
                            }
                        }
                        8 => fail(self, Class::TRY_AGAIN),
                        _ => fail(self, Class::Problem(ConnProblem::Permission)),
                    }
                }
                ConnOrder::Read { .. } | ConnOrder::Next { .. } => match d % 10 {
                    0..=3 => ConnReply::Items {
                        slot,
                        batch: batch(1 + usize::from(d) % 20),
                        resume: None,
                    },
                    4 => ConnReply::Listed {
                        slot,
                        lines: vec![Seen {
                            href: "/a".into(),
                            etag: "e".into(),
                        }],
                    },
                    5 | 6 => read_done(slot),
                    7 => fail(self, again(d)),
                    8 => fail(self, Class::Problem(ConnProblem::Gone)),
                    _ => ConnReply::ReadDone {
                        slot,
                        cursor: None,
                        full: true,
                        refused: vec![Refusal {
                            id: "x".into(),
                            reason: Reason::Malformed,
                        }],
                        margin: None,
                    },
                },
            };
            self.s.conn_replied(reply, &now)
        }

        fn step(&mut self) {
            let d = self.die();
            self.ms += 1_000 * (1 + u64::from(d % 3));
            let now = at(self.ms);
            // a capture starts and ends now and then
            if d % 17 == 0 {
                self.capture = !self.capture;
                let out = self.s.conn_gate(self.capture, &now);
                return self.feed(out);
            }
            if self.tx_ending {
                self.tx_ending = false;
                let out = self.s.tx_ended(&now);
                return self.feed(out);
            }
            let out = if let Some(step) = self.app.take() {
                self.answer_app(step)
            } else if let Some(order) = self.order.take() {
                self.reply(order)
            } else if let Some(due) = self.s.next_deadline() {
                self.ms = self.ms.max(due.get());
                self.s.deadline(&at(self.ms))
            } else if self.capture {
                self.capture = false;
                self.s.conn_gate(false, &now)
            } else {
                panic!("the session stalled in {:?}", self.s);
            };
            self.feed(out);
        }
    }

    fn ask_read() -> ReadAsk {
        ask()
    }

    fn run(dice: Vec<u8>, conn: ConnWork) {
        let mut rig = Rig {
            s: Sync::new(),
            dice,
            pos: 0,
            ms: 0,
            order: None,
            app: None,
            open: None,
            closed: [false; 2],
            ends: [0; 2],
            failures: [0; 2],
            applied: [0; 2],
            capture: false,
            tx_ending: false,
            ended: false,
        };
        let out = rig
            .s
            .trigger(TriggerKind::AfterRecording, &conditions(conn), &at(0));
        assert_eq!(out, [Out::JoinHome]);
        let out = rig.s.net(&joined(), &at(1_000));
        assert_eq!(out, [Out::CloseOrg]);
        rig.ms = 1_010;
        let out = rig.s.org_closed(&at(rig.ms));
        rig.feed(out);
        for _ in 0..4_000 {
            if rig.ended {
                break;
            }
            rig.step();
        }
        assert!(rig.ended, "the session never ended: {:?}", rig.s);
        for slot in Slot::ALL {
            let i = ix(slot);
            let expected = u32::from(conn.slot(slot).ready);
            assert_eq!(rig.ends[i], expected, "{slot:?}: one stored end per turn");
            assert_eq!(rig.closed[i], conn.slot(slot).ready, "{slot:?}: closed");
            assert!(
                rig.failures[i] <= P_CONN_TRIES,
                "{slot:?}: {} failures",
                rig.failures[i]
            );
            assert!(
                rig.applied[i] <= P_CONN_APPLY_MAX,
                "{slot:?}: {} items",
                rig.applied[i]
            );
        }
    }

    fn conn_of(kind: u8) -> ConnWork {
        let stopped = SlotWork::default();
        match kind % 5 {
            0 => work(ready(1), stopped),
            1 => work(oauth(2), ready(0)),
            2 => work(stopped, oauth(1)),
            3 => work(ready(0), ready(1)),
            _ => work(oauth(1), oauth(1)),
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn whatever_the_answers_the_phase_keeps_its_rules_and_the_session_ends(
            dice in proptest::collection::vec(any::<u8>(), 0..600),
            kind in any::<u8>(),
        ) {
            run(dice, conn_of(kind));
        }
    }
}

// --- the jobs of a turn --------------------------------------------------------------------------------------

fn with_job(job: Job, slot: SlotWork) -> ConnWork {
    let mut w = work(slot, SlotWork::default());
    w.set_job(CAL, job);
    w
}

fn signed(slot: Slot) -> ConnReply {
    ConnReply::Redeemed {
        slot,
        connect: crate::connect::oauth::Connect {
            slot,
            kind: crate::connect::Kind::Microsoft,
            both: false,
        },
        refresh: crate::settings::Secret::new("r".to_owned()),
        label: None,
    }
}

#[test]
fn a_sign_in_to_redeem_is_a_reason_for_a_turn_of_a_row_that_does_not_exist_and_asks_no_refresh() {
    let (mut s, out) = opened(with_job(Job::Redeem, SlotWork::default()));
    assert_eq!(
        out,
        [
            Out::Tx(TxCmd::Begin),
            order(ConnOrder::Redeem { slot: CAL })
        ]
    );
    let out = s.conn_replied(signed(CAL), &at(1_500));
    assert!(matches!(
        out.as_slice(),
        [Out::Conn(ConnOut::Signed { slot: CAL, .. })]
    ));
    assert_eq!(
        s.conn_done(CAL, &at(1_600)),
        [order(ConnOrder::Close { slot: CAL })],
        "the app made the row; the connection is closed, nothing is pushed or read"
    );
}

#[test]
fn a_refused_code_is_told_to_the_app_and_a_busy_endpoint_is_asked_again_with_the_same_order() {
    let (mut s, _) = opened(with_job(Job::Redeem, SlotWork::default()));
    let out = s.conn_replied(
        ConnReply::SignRefused {
            slot: CAL,
            why: crate::connect::SignRefusal::Admin,
        },
        &at(1_500),
    );
    assert!(matches!(
        out.as_slice(),
        [Out::Conn(ConnOut::SignFailed { slot: CAL, .. })]
    ));
    let (mut s, _) = opened(with_job(Job::Redeem, SlotWork::default()));
    assert!(s
        .conn_replied(failed(CAL, Class::TRY_AGAIN, Some(503)), &at(1_500))
        .is_empty());
    let due = Millis::new(1_500).saturating_add(P_TX_RETRY_WAIT);
    assert_eq!(s.next_deadline(), Some(due));
    assert_eq!(
        s.deadline(&at(due.get())),
        [order(ConnOrder::Redeem { slot: CAL })],
        "the same code is sent again"
    );
}

#[test]
fn the_lists_of_an_oauth_row_are_asked_after_the_refresh_and_offered_to_the_app() {
    let (mut s, out) = opened(with_job(Job::List, oauth(0)));
    assert_eq!(
        out,
        [
            Out::Tx(TxCmd::Begin),
            order(ConnOrder::Refresh { slot: CAL })
        ]
    );
    let out = s.conn_replied(ConnReply::Refreshed(CAL), &at(1_500));
    assert_eq!(out, [order(ConnOrder::List { slot: CAL })]);
    let out = s.conn_replied(
        ConnReply::Lists {
            slot: CAL,
            lists: Vec::new(),
        },
        &at(1_600),
    );
    assert!(matches!(
        out.as_slice(),
        [Out::Conn(ConnOut::Offered { slot: CAL, .. })]
    ));
    assert_eq!(
        s.conn_done(CAL, &at(1_700)),
        [order(ConnOrder::Close { slot: CAL })]
    );
}

#[test]
fn a_take_back_is_asked_once_with_no_refresh_and_never_again_and_a_failure_does_not_hold_it_back() {
    let (mut s, out) = opened(with_job(Job::Revoke, oauth(0)));
    assert_eq!(
        out,
        [
            Out::Tx(TxCmd::Begin),
            order(ConnOrder::Revoke { slot: CAL })
        ]
    );
    let out = s.conn_replied(failed(CAL, Class::TRY_AGAIN, None), &at(1_500));
    assert!(
        matches!(out.as_slice(), [Out::Conn(ConnOut::Revoked { slot: CAL })]),
        "{out:?}"
    );
    assert_eq!(
        s.conn_done(CAL, &at(1_600)),
        [order(ConnOrder::Close { slot: CAL })]
    );
}

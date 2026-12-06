// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A memo's failed sessions, set aside and the session budget: what each outcome and reach is
//! worth, the wait per memo, the count written once.

use crate::params::{K_TX_MEMO_SESSION, P_SET_ASIDE, P_TX_RETRY_WAIT, P_TX_TIMEOUT, P_TX_TRIES};
use crate::time::Millis;
use crate::transcribe::answer::{Class, NetKind, Outcome, Reach, Transient};
use crate::transcribe::queue::Entry;
use crate::transcribe::session::{
    Conditions, EndReason, Station, Sync, SyncOutput as Out, TriggerKind, TxCmd, TxStore,
};
use crate::transcribe::state::{MemoState, Reason, StateFile, Stored, StoredState};
use crate::tries::{Failure, Next, Tries};

use super::session::{at, conditions, id, joined, marks, text, upload, working};

fn net(kind: NetKind) -> Outcome {
    Outcome::Transient(Transient::net(kind))
}

fn http(status: u16) -> Outcome {
    Outcome::Transient(Transient::http(status, None))
}

/// The state lines written for memo `n`.
fn lines(out: &[Out], n: u32) -> Vec<Stored> {
    out.iter()
        .filter_map(|o| match o {
            Out::Store(TxStore::Mark(i, stored)) if i.number() == n => Some(stored.clone()),
            _ => None,
        })
        .collect()
}

/// Memo `n` is queued on the card after `fails` failed sessions.
fn after_sessions(s: &mut Sync, n: u32, fails: u8) {
    let stored = Stored::new(StoredState::queued(fails), None, "m");
    s.rebuild([Entry {
        id: id(n),
        state_file: StateFile::Present(stored),
        has_transcript: false,
    }]);
}

/// A session with memo 1 queued after `fails` failed sessions, joined and sending it.
fn working_after(fails: u8) -> Sync {
    let mut s = Sync::new();
    after_sessions(&mut s, 1, fails);
    s.trigger(TriggerKind::AfterRecording, &conditions(), &at(0));
    s.net(&joined(), &at(1_000));
    s
}

/// Fails memo 1 once: the session does not wait for a retry, so it ends here,
/// whatever the failure's wait: the outputs of the answer and of the end, and the attempts made.
fn fail_until_done(s: &mut Sync, outcome: impl Fn() -> Outcome) -> (Vec<Out>, u8) {
    let mut out = s.answer(id(1), 0, 1, outcome(), &at(2_000));
    assert!(
        out.iter().any(|o| matches!(o, Out::Tx(TxCmd::End))),
        "the session ends at the failure: {out:?}"
    );
    out.extend(s.tx_ended(&at(2_100)));
    (out, 1)
}

#[test]
fn a_timed_out_attempt_counts_and_is_the_memos_last_of_the_session() {
    let mut s = working(&[1, 2]);
    let out = s.answer(id(2), 0, 1, net(NetKind::Timeout), &at(300_000));
    assert_eq!(out.len(), 1 + 1, "its count, then memo 1 goes: {out:?}");
    let written = lines(&out, 2);
    assert_eq!(written.len(), 1);
    assert_eq!(
        (written[0].state(), written[0].fails()),
        (StoredState::queued(1), 1)
    );
    assert_eq!(out.last(), Some(&upload(1, 0)), "the others go on");
    assert_eq!(s.queue().fails(id(2)), 1);
    let out = s.answer(id(1), 0, 1, Outcome::NoSpeech, &at(301_000));
    assert_eq!(
        out.last(),
        Some(&Out::Tx(TxCmd::End)),
        "memo 2 is not tried again"
    );
}

#[test]
fn an_answered_failure_ends_the_session_and_the_count_is_written_once() {
    let mut s = working_after(0);
    let (out, attempts) = fail_until_done(&mut s, || http(503));
    assert_eq!(lines(&out, 1).len(), 1);
    assert_eq!((s.queue().fails(id(1)), attempts), (1, 1));
    assert!(s.next_deadline().is_none(), "no retry timer");
}

#[test]
fn an_unreached_attempt_counts_for_nothing_and_ends_the_session() {
    for outcome in [
        net(NetKind::Dns),
        net(NetKind::Connect),
        net(NetKind::Tls),
        http(302),
    ] {
        let mut s = working_after(1);
        let (out, _) = fail_until_done(&mut s, || outcome.clone());
        assert!(lines(&out, 1).is_empty(), "{outcome:?}: nothing is written");
        assert_eq!(
            s.queue().fails(id(1)),
            1,
            "{outcome:?}: neither counted nor reset"
        );
    }
}

#[test]
fn the_third_failed_session_sets_the_memo_aside_with_the_last_reason() {
    assert_eq!(P_SET_ASIDE, 3);
    let mut s = working_after(2);
    let out = s.answer(id(1), 0, 1, net(NetKind::Timeout), &at(300_000));
    let reason = Reason::Transient(Class::Net(NetKind::Timeout));
    assert_eq!(marks(&out), [(1, MemoState::SetAside(reason))]);
    assert_eq!(s.queue().state(id(1)), MemoState::SetAside(reason));
    assert!(!s.queue().workable(), "a set-aside memo is no work");
    assert_eq!(
        out.last(),
        Some(&Out::Tx(TxCmd::End)),
        "and holds nothing back"
    );
    assert_eq!(s.counts().set_aside, 1);
}

#[test]
fn an_http_reason_is_the_status() {
    let mut s = working_after(2);
    let (out, _) = fail_until_done(&mut s, || http(503));
    let reason = Reason::Transient(Class::http(503));
    assert_eq!(marks(&out), [(1, MemoState::SetAside(reason))]);
}

#[test]
fn a_memo_set_aside_is_skipped_and_the_newer_memos_are_sent() {
    let queued = |n: u32, state: StoredState| Entry {
        id: id(n),
        state_file: StateFile::Present(Stored::new(state, None, "m")),
        has_transcript: false,
    };
    let aside = StoredState::SetAside(Reason::Transient(Class::http(503)));
    let mut s = Sync::new();
    s.rebuild([
        queued(1, StoredState::queued(2)),
        queued(2, aside),
        queued(3, StoredState::Queued),
    ]);
    let c = Conditions {
        station: Station::Joined,
        ..conditions()
    };
    let out = s.trigger(TriggerKind::WebMode, &c, &at(0));
    assert_eq!(out, [Out::Tx(TxCmd::Begin), upload(3, 0)]);
    s.answer(id(3), 0, 1, text("three"), &at(1_000));
    let out = s.transcript_written(id(3), true, &at(1_100));
    assert_eq!(out.last(), Some(&upload(1, 0)), "memo 2 is passed over");
    let out = s.answer(id(1), 0, 1, Outcome::NoSpeech, &at(2_000));
    assert_eq!(out.last(), Some(&Out::Tx(TxCmd::End)), "and never sent");
}

#[test]
fn a_success_clears_the_count() {
    let mut s = working_after(2);
    s.answer(id(1), 0, 1, text("hello"), &at(2_000));
    let out = s.transcript_written(id(1), true, &at(2_100));
    assert_eq!(marks(&out), [(1, MemoState::Done)]);
    assert_eq!(s.queue().fails(id(1)), 0);
}

#[test]
fn a_session_that_does_not_try_the_memo_neither_counts_nor_resets() {
    // a service problem on the newer memo ends the session before memo 1 is tried
    let mut s = Sync::new();
    after_sessions(&mut s, 1, 2);
    s.enqueue(id(2), &at(0));
    s.trigger(TriggerKind::AfterRecording, &conditions(), &at(0));
    s.net(&joined(), &at(1_000));
    let problem = crate::transcribe::answer::Problem::NoCredit;
    let out = s.answer(id(2), 0, 1, Outcome::ServiceProblem(problem), &at(2_000));
    s.tx_ended(&at(2_100));
    assert!(lines(&out, 1).is_empty());
    assert_eq!(s.queue().fails(id(1)), 2);
    assert_eq!(
        s.queue().fails(id(2)),
        0,
        "a service problem counts for no memo"
    );
}

#[test]
fn a_memo_that_failed_is_settled_when_the_session_ends() {
    let mut s = working_after(0);
    let out = s.answer(id(1), 0, 1, http(503), &at(2_000));
    assert_eq!(out.last(), Some(&Out::Tx(TxCmd::End)));
    assert!(s.next_deadline().is_none());
    let out = s.tx_ended(&at(2_100));
    let written = lines(&out, 1);
    assert_eq!(written.len(), 1, "{out:?}");
    assert_eq!(written[0].fails(), 1);
    assert_eq!(out.last(), Some(&Out::Ended(EndReason::Empty)));
}

#[test]
fn a_memo_that_failed_in_its_third_session_is_set_aside_at_the_end() {
    let mut s = working_after(2);
    s.answer(id(1), 0, 1, http(503), &at(2_000));
    let out = s.tx_ended(&at(2_100));
    let reason = Reason::Transient(Class::http(503));
    assert_eq!(marks(&out), [(1, MemoState::SetAside(reason))]);
}

#[test]
fn a_late_answered_failure_leaves_no_time_for_another_attempt() {
    let mut s = working_after(0);
    // the attempt ran 290 s: 290 + 30 + 300 is over the memo's 600 s
    let late = 1_000 + 290_000;
    assert!(290_000 + P_TX_RETRY_WAIT.get() + P_TX_TIMEOUT.get() > K_TX_MEMO_SESSION.get());
    let out = s.answer(id(1), 0, 1, http(503), &at(late));
    assert_eq!(lines(&out, 1).len(), 1, "done for the session at once");
    assert_eq!(out.last(), Some(&Out::Tx(TxCmd::End)));
}

#[test]
fn a_session_with_one_slow_memo_fits_the_awake_limit() {
    // memo 3 times out, memos 2 and 1 are transcribed
    let mut s = working(&[1, 2, 3]);
    let out = s.answer(id(3), 0, 1, net(NetKind::Timeout), &at(301_000));
    assert_eq!(out.last(), Some(&upload(2, 0)));
    s.answer(id(2), 0, 1, text("two"), &at(302_000));
    s.transcript_written(id(2), true, &at(302_100));
    s.answer(id(1), 0, 1, text("one"), &at(303_000));
    let out = s.transcript_written(id(1), true, &at(303_100));
    assert_eq!(out.last(), Some(&Out::Tx(TxCmd::End)));
    assert!(303_100 < crate::params::P_TX_AWAKE_MAX.get());
}

// --- Tries ---------------------------------------------------------------------------------

fn failure(reach: Reach, wait: u64) -> Failure {
    Failure {
        class: Class::Net(NetKind::Lost),
        reach,
        wait: Millis::new(wait),
    }
}

fn tries() -> Tries {
    Tries::new(P_TX_TRIES, P_TX_TIMEOUT)
}

#[test]
fn tries_classify_each_reach() {
    let m = id(1);
    let mut t = tries();
    t.begin(m, Millis::new(0));
    let next = t.failed(
        m,
        failure(Reach::TimedOut, 30_000),
        Millis::new(300_000),
        None,
    );
    assert_eq!(next, Next::Done);
    assert!(t.settle(m, 0).is_some_and(|s| s.fails == 1));
    assert!(t.settle(m, 0).is_none(), "once");

    let mut t = tries();
    t.begin(m, Millis::new(0));
    let next = t.failed(m, failure(Reach::Unreached, 30_000), Millis::new(10), None);
    assert_eq!(
        next,
        Next::Again {
            due: Millis::new(30_010)
        }
    );
    assert!(t.settle(m, 0).is_none(), "not counted");

    let mut t = tries();
    t.begin(m, Millis::new(0));
    let next = t.failed(m, failure(Reach::Answered, 30_000), Millis::new(10), None);
    assert_eq!(
        next,
        Next::Again {
            due: Millis::new(30_010)
        }
    );
    assert!(!t.ready(m, Millis::new(30_009)));
    assert!(t.ready(m, Millis::new(30_010)));
    assert!(t.settle(m, 1).is_some_and(|s| s.fails == 2 && !s.aside()));
    t.begin(m, Millis::new(30_010));
    t.failed(
        m,
        failure(Reach::Answered, 30_000),
        Millis::new(30_020),
        None,
    );
    t.begin(m, Millis::new(60_020));
    let next = t.failed(
        m,
        failure(Reach::Answered, 30_000),
        Millis::new(60_030),
        None,
    );
    assert_eq!(
        (next, t.count(m), t.used_up(m)),
        (Next::Done, P_TX_TRIES, true)
    );
    assert!(t.settle(m, 2).is_some_and(|s| s.aside()));
}

#[test]
fn the_budget_is_attempts_and_waits_not_the_time_others_use() {
    let m = id(1);
    let mut t = tries();
    t.begin(m, Millis::new(0));
    // 270 s + 30 s + 300 s is over; 269 s is not
    let over = t.failed(
        m,
        failure(Reach::Answered, 30_000),
        Millis::new(271_000),
        None,
    );
    assert_eq!(over, Next::Done);
    let mut t = tries();
    t.begin(m, Millis::new(0));
    let fits = t.failed(
        m,
        failure(Reach::Answered, 30_000),
        Millis::new(270_000),
        None,
    );
    assert!(matches!(fits, Next::Again { .. }));
    // other memos' time in between is not this memo's: it began again at 500 s
    t.begin(m, Millis::new(500_000));
    let next = t.failed(
        m,
        failure(Reach::Answered, 30_000),
        Millis::new(500_010),
        None,
    );
    assert_eq!(next, Next::Done, "the third attempt: the cap");
}

#[test]
fn the_next_wait_over_is_the_earliest() {
    let (a, b) = (id(1), id(2));
    let mut t = tries();
    t.begin(a, Millis::new(0));
    t.failed(a, failure(Reach::Answered, 30_000), Millis::new(0), None);
    t.begin(b, Millis::new(0));
    t.failed(b, failure(Reach::Answered, 10_000), Millis::new(0), None);
    assert_eq!(t.next_due(), Some(Millis::new(10_000)));
    t.begin(b, Millis::new(10_000));
    assert_eq!(t.next_due(), Some(Millis::new(30_000)));
    t.forget(a);
    assert_eq!(t.next_due(), None);
}

#[test]
fn the_time_of_finished_parts_is_not_charged_to_the_memos_session_budget() {
    // a long memo's finished parts are useful work; only the time of the
    // failed request and the waits count against K_TX_MEMO_SESSION
    let m = id(1);
    let mut t = tries();
    t.begin(m, Millis::new(0));
    for k in 1..=4 {
        t.part_done(m, Millis::new(k * 100_000));
    }
    let next = t.failed(
        m,
        failure(Reach::Answered, 30_000),
        Millis::new(420_000),
        None,
    );
    assert_eq!(
        next,
        Next::Again {
            due: Millis::new(450_000)
        },
        "400 s of finished parts, 20 s of the failed one"
    );
    // the same failure with no part finished: 420 s + the wait + a request's timeout is over the budget
    let mut t = tries();
    t.begin(m, Millis::new(0));
    let next = t.failed(
        m,
        failure(Reach::Answered, 30_000),
        Millis::new(420_000),
        None,
    );
    assert_eq!(next, Next::Done);
    assert!(K_TX_MEMO_SESSION.get() < 420_000 + 30_000 + P_TX_TIMEOUT.get());
}

#[test]
fn a_long_memo_whose_finished_parts_took_longer_than_the_budget_still_gets_its_retry() {
    // through the session, not only `Tries`: two parts took 10 minutes in all,
    // the third fails after 20 s, and the retry (that part alone) is still allowed in this session
    // when other work keeps it past the wait (a wait alone holds nothing)
    let mut s = working(&[1, 2]);
    s.answer(id(2), 0, 3, text("one"), &at(300_000));
    s.answer(id(2), 1, 3, text("two"), &at(600_000));
    let out = s.answer(id(2), 2, 3, http(503), &at(620_000));
    assert_eq!(out, [upload(1, 0)], "memo 1 goes meanwhile");
    let after = 620_000 + P_TX_RETRY_WAIT.get();
    s.answer(id(1), 0, 1, text("x"), &at(after));
    let out = s.transcript_written(id(1), true, &at(after + 100));
    assert_eq!(out.last(), Some(&upload(2, 2)));
}

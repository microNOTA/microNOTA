// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The organiser's tries by outcome and reach, the memo's session budget, the wait per memo and the
//! count settled once.

use crate::organise::answer::OrgOutcome;
use crate::organise::queue::OrgState;
use crate::organise::rounds::Organiser;
use crate::organise::schema::Round1;
use crate::params::{K_TX_MEMO_SESSION, P_ORG_TIMEOUT, P_ORG_TRIES, P_SET_ASIDE, P_TX_RETRY_WAIT};
use crate::time::{Millis, UnixSecs};
use crate::transcribe::answer::{Class, NetKind, Transient};
use crate::tries::Settled;

use super::rounds::{id, marks, plain, sends, Fx};

fn ms(n: u64) -> Millis {
    Millis::new(n)
}

fn failing(failure: Transient) -> OrgOutcome<Round1> {
    OrgOutcome::Transient(failure)
}

/// Memo 1 is started and answered with `failure` at `now`; returns whether it may be asked again.
fn fail_at(org: &mut Organiser, fx: &Fx, start: u64, now: u64, failure: Transient) {
    org.at(ms(start), None);
    fx.start(org, 1);
    org.at(ms(now), Some(UnixSecs::new(1_000)));
    fx.outcome(org, 1, failing(failure));
}

fn ready(org: &Organiser, now: u64) -> bool {
    org.tries().ready(id(1), ms(now))
}

#[test]
fn an_unreached_failure_counts_for_nothing_but_the_cap_ends_the_sessions_tries() {
    let fx = Fx::new();
    for kind in [NetKind::Dns, NetKind::Connect, NetKind::Tls] {
        let mut org = Organiser::new(1);
        for _ in 0..P_ORG_TRIES {
            fail_at(&mut org, &fx, 0, 1_000, Transient::net(kind));
        }
        assert!(
            org.tries().unsettled().is_empty(),
            "{kind:?}: nothing counts"
        );
        assert!(
            org.tries().used_up(id(1)),
            "{kind:?}: the attempt cap ends it"
        );
        assert_eq!(org.settle_tries(id(1), 0), None, "{kind:?}");
    }
    let mut org = Organiser::new(1);
    fail_at(&mut org, &fx, 0, 1_000, Transient::http(302, None));
    assert!(org.tries().unsettled().is_empty(), "a captive portal's 302");
}

#[test]
fn a_timeout_counts_and_is_the_memos_last_request_of_the_session() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fail_at(
        &mut org,
        &fx,
        0,
        P_ORG_TIMEOUT.get(),
        Transient::net(NetKind::Timeout),
    );
    assert!(org.tries().used_up(id(1)));
    assert!(!ready(&org, 10_000_000));
    let settled = org.settle_tries(id(1), 0).expect("a counted failure");
    assert_eq!(settled.fails, 1);
    assert_eq!(settled.class, Class::Net(NetKind::Timeout));
    assert_eq!(settled.at, Some(UnixSecs::new(1_000)));
    assert_eq!(org.settle_tries(id(1), 0), None, "settled once");
}

#[test]
fn an_answered_failure_goes_again_after_its_own_wait_within_the_cap() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fail_at(&mut org, &fx, 0, 2_000, Transient::http(503, None));
    assert!(!org.tries().used_up(id(1)));
    assert!(!ready(&org, 2_000 + P_TX_RETRY_WAIT.get() - 1), "its wait");
    assert!(ready(&org, 2_000 + P_TX_RETRY_WAIT.get()));
    assert_eq!(
        org.tries().next_due(),
        Some(ms(2_000 + P_TX_RETRY_WAIT.get()))
    );
    assert_eq!(org.tries().unsettled(), [id(1)]);
}

#[test]
fn the_wait_a_service_asked_for_is_the_memos() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fail_at(
        &mut org,
        &fx,
        0,
        1_000,
        Transient::http(429, Some(ms(7_000))),
    );
    assert_eq!(org.tries().next_due(), Some(ms(8_000)));
}

#[test]
fn the_cap_ends_the_memos_session_at_the_last_attempt() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    for n in 1..=P_ORG_TRIES {
        assert!(!org.tries().used_up(id(1)), "attempt {n} may start");
        fail_at(&mut org, &fx, 0, 1_000, Transient::http(500, None));
    }
    assert!(org.tries().used_up(id(1)));
    assert_eq!(org.tries().count(id(1)), P_ORG_TRIES);
}

#[test]
fn an_answer_the_budget_cannot_wait_for_ends_the_memos_session() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    let late = K_TX_MEMO_SESSION.get() - P_ORG_TIMEOUT.get() + 1;
    fail_at(&mut org, &fx, 0, 0, Transient::http(429, Some(ms(late))));
    assert!(org.tries().used_up(id(1)), "wait + a timeout do not fit");
    let mut org = Organiser::new(1);
    fail_at(
        &mut org,
        &fx,
        0,
        0,
        Transient::http(429, Some(ms(late - 1))),
    );
    assert!(!org.tries().used_up(id(1)), "one millisecond less fits");
}

#[test]
fn a_failure_settles_to_one_more_failed_session_and_set_aside_at_the_limit() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fail_at(&mut org, &fx, 0, 1_000, Transient::http(503, None));
    let settled = org.settle_tries(id(1), 1).expect("counted");
    assert_eq!(settled.fails, 2);
    assert!(!settled.aside());
    fail_at(&mut org, &fx, 0, 1_000, Transient::http(503, None));
    let settled = org
        .settle_tries(id(1), P_SET_ASIDE as u8 - 1)
        .expect("counted");
    assert!(
        settled.aside(),
        "the last session of the run that sets it aside"
    );
    assert_eq!(settled.class, Class::http(503));
}

#[test]
fn a_refused_commit_counts_as_answered_and_has_its_wait() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    org.at(ms(0), None);
    fx.start(&mut org, 1);
    org.at(ms(2_000), Some(UnixSecs::new(5)));
    let out = fx.answer(&mut org, 1, plain("Milk"));
    assert!(!super::rounds::commits(&out).is_empty());
    let out = org.commit_failed(id(1));
    assert_eq!(marks(&out), [(1, OrgState::Queued)]);
    let settled = org.settle_tries(id(1), 0).expect("counted");
    assert_eq!(settled.class, Class::Net(NetKind::Source));
    assert!(!ready(&org, 2_000 + P_TX_RETRY_WAIT.get() - 1));
    assert!(ready(&org, 2_000 + P_TX_RETRY_WAIT.get()));
}

#[test]
fn a_thread_that_ended_counts_each_open_job_but_not_one_never_sent() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    org.at(ms(0), None);
    assert_eq!(sends(&fx.start(&mut org, 1)), [id(1)]);
    assert!(sends(&fx.start(&mut org, 2)).is_empty(), "no slot: waiting");
    org.at(ms(3_000), None);
    let out = org.lost();
    assert_eq!(marks(&out), [(1, OrgState::Queued), (2, OrgState::Queued)]);
    assert_eq!(org.tries().unsettled(), [id(1)], "memo 2 was never asked");
    assert_eq!(org.tries().count(id(2)), 0);
    let settled = org.settle_tries(id(1), 0).expect("counted");
    assert_eq!(settled.class, Class::Net(NetKind::Source));
    assert!(!org.busy());
}

#[test]
fn a_service_problem_and_an_ended_session_count_nothing() {
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    fx.start(&mut org, 1);
    fx.start(&mut org, 2);
    fx.outcome(
        &mut org,
        1,
        OrgOutcome::ServiceProblem(crate::transcribe::answer::Problem::KeyRejected),
    );
    assert!(org.tries().unsettled().is_empty());
    assert_eq!(org.tries().count(id(1)), 0);
    org.abort();
    assert_eq!(org.tries().count(id(2)), 0);
    assert_eq!(org.settle_tries(id(2), 0), None);
}

#[test]
fn a_memo_waiting_for_its_retry_does_not_hold_back_another() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fail_at(&mut org, &fx, 0, 1_000, Transient::http(503, None));
    assert!(!ready(&org, 2_000));
    assert!(org.tries().ready(id(2), ms(2_000)), "memo 2 has its own");
}

#[test]
fn a_cancelled_memo_leaves_no_wait_behind() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fail_at(&mut org, &fx, 0, 1_000, Transient::http(503, None));
    assert!(org.tries().next_due().is_some());
    org.cancel(id(1));
    assert_eq!(org.tries().next_due(), None);
}

#[test]
fn an_answer_cut_at_the_limit_counts_and_is_the_memos_last_request_of_the_session() {
    // the same request is cut again, so no retry; it settles like any answered failure
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    org.at(ms(0), None);
    fx.start(&mut org, 1);
    org.at(ms(1_000), Some(UnixSecs::new(1_000)));
    fx.outcome(&mut org, 1, OrgOutcome::<Round1>::Incomplete);
    assert!(org.tries().used_up(id(1)));
    assert!(!ready(&org, 10_000_000));
    let settled = org.settle_tries(id(1), 0).expect("a counted failure");
    assert_eq!(settled.class, Class::Incomplete);
    assert!(!settled.aside());
    let again = Settled {
        fails: P_SET_ASIDE as u8,
        ..settled
    };
    assert!(
        again.aside(),
        "as many sessions in a row as the limit sets it aside"
    );
}

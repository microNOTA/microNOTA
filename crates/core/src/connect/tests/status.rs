// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the page and `SENDING ›` show.

use super::super::{ConnState, Epoch, Kind, Kinds, Line, Outcome, Problem, Reason, Status};
use super::{caldav, epoch};
use crate::time::UnixSecs;

const T: UnixSecs = UnixSecs::new(1_793_541_731);

fn state() -> ConnState {
    ConnState::new(Kind::CalDav, epoch(), T)
}

#[test]
fn no_settings_is_not_connected_whatever_the_card_says() {
    assert_eq!(Status::of(None, None, 0), Status::NOT_CONNECTED);
    assert_eq!(Status::of(None, Some(&state()), 4), Status::NOT_CONNECTED);
}

#[test]
fn connected_before_the_first_read() {
    let want = Status {
        line: Line::Connected {
            last_read: None,
            waiting: 2,
        },
        full: 0,
        not_synced: 0,
    };
    assert_eq!(Status::of(Some(&caldav()), None, 2), want);
    assert_eq!(Status::of(Some(&caldav()), Some(&state()), 2), want);
}

#[test]
fn connected_shows_the_last_read_the_waiting_changes_and_the_counts() {
    let mut s = state();
    s.read_done(UnixSecs::new(T.get() + 90));
    s.full = 5;
    s.refuse("t1", Reason::TooLong);
    s.refuse("t2", Reason::Rejected);
    assert_eq!(
        Status::of(Some(&caldav()), Some(&s), 7),
        Status {
            line: Line::Connected {
                last_read: Some(UnixSecs::new(T.get() + 90)),
                waiting: 7,
            },
            full: 5,
            not_synced: 2,
        }
    );
}

#[test]
fn a_problem_shows_its_cause_and_still_counts_the_rest() {
    for problem in Problem::ALL {
        let mut s = state();
        s.read_done(T);
        s.failed(Outcome::Problem(problem), None, T);
        s.full = 1;
        let status = Status::of(Some(&caldav()), Some(&s), 3);
        assert_eq!(
            status.line,
            Line::Problem {
                cause: problem,
                waiting: 3
            },
            "the card still says `3 WAITING` beside FIX ON THE PAGE"
        );
        assert_eq!(status.full, 1);
    }
}

#[test]
fn a_problem_with_nothing_waiting_says_so() {
    let mut s = state();
    s.failed(Outcome::Problem(Problem::Revoked), None, T);
    assert_eq!(
        Status::of(Some(&caldav()), Some(&s), 0).line,
        Line::Problem {
            cause: Problem::Revoked,
            waiting: 0
        }
    );
}

#[test]
fn the_toasts_providers_are_one_or_two_and_a_provider_once() {
    let names = |k: Kinds| k.iter().map(Kind::word).collect::<Vec<_>>();
    assert_eq!(names(Kinds::one(Kind::Google)), ["google"]);
    assert_eq!(
        names(Kinds::two(Kind::Google, Kind::Microsoft)),
        ["google", "microsoft"]
    );
    assert_eq!(names(Kinds::two(Kind::CalDav, Kind::CalDav)), ["caldav"]);
    assert_eq!(
        Kinds::two(Kind::Google, Kind::Google),
        Kinds::one(Kind::Google)
    );
}

#[test]
fn a_try_again_is_not_a_problem() {
    let mut s = state();
    s.failed(Outcome::TryAgain, None, T);
    assert!(matches!(
        Status::of(Some(&caldav()), Some(&s), 0).line,
        Line::Connected { .. }
    ));
}

#[test]
fn the_state_of_another_connection_is_a_first_sync() {
    let mut s = state();
    s.epoch = Epoch::new(99).unwrap();
    s.read_done(T);
    s.failed(Outcome::Problem(Problem::Password), None, T);
    s.full = 9;
    assert_eq!(
        Status::of(Some(&caldav()), Some(&s), 1),
        Status {
            line: Line::Connected {
                last_read: None,
                waiting: 1,
            },
            full: 0,
            not_synced: 0,
        }
    );
}

#[test]
fn the_words_round_trip_and_are_distinct() {
    let mut seen = Vec::new();
    for problem in Problem::ALL {
        assert_eq!(Problem::from_name(problem.name()), Some(problem));
        assert_eq!(
            Outcome::from_name(problem.name()),
            Some(Outcome::Problem(problem))
        );
        seen.push(problem.name());
    }
    for outcome in [Outcome::Ok, Outcome::TryAgain] {
        assert_eq!(Outcome::from_name(outcome.name()), Some(outcome));
        seen.push(outcome.name());
    }
    for reason in Reason::ALL {
        assert_eq!(Reason::from_name(reason.name()), Some(reason));
        seen.push(reason.name());
    }
    let count = seen.len();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), count);
    assert_eq!(Problem::from_name("ok"), None);
    assert_eq!(Outcome::from_name("OK"), None);
    assert_eq!(Reason::from_name(""), None);
}

#[test]
fn the_log_class_of_a_revoked_sign_in_is_the_plans_word() {
    assert_eq!(Outcome::Problem(Problem::Revoked).name(), "revoked");
    assert_eq!(Outcome::Ok.name(), "ok");
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Every path that stores a transcript or records a failure sets the status view's last time or
//! last failure: the walk over `Sync`.

use crate::time::UnixSecs;
use crate::transcribe::answer::{Class, Outcome, Problem};
use crate::transcribe::session::{FailureClass, TriggerKind};
use crate::transcribe::state::Reason;

use super::session::{at, conditions, id, text, transient, working};

fn failure_class(s: &crate::transcribe::session::Sync) -> Option<FailureClass> {
    s.last_failure().map(|f| f.class)
}

#[test]
fn a_transcript_stored_while_the_session_drains_is_the_last_transcription() {
    // the memo was deleted while its transcript was being written: the session drains
    let mut s = working(&[1]);
    s.answer(id(1), 0, 1, text("Hello."), &at(2_000));
    s.deleted(id(1), &at(2_050));
    s.transcript_written(id(1), true, &at(2_100));
    assert_eq!(s.last_done(), Some(UnixSecs::new(1_790_000_002)));
}

#[test]
fn a_transcript_the_card_did_not_take_is_a_failure_while_writing_and_while_draining() {
    let mut s = working(&[1]);
    s.answer(id(1), 0, 1, text("Hello."), &at(2_000));
    s.transcript_written(id(1), false, &at(2_100));
    assert_eq!(failure_class(&s), Some(FailureClass::Transient));
    assert_eq!(s.last_done(), None, "nothing was stored");

    let mut s = working(&[1]);
    s.answer(id(1), 0, 1, text("Hello."), &at(2_000));
    s.deleted(id(1), &at(2_050));
    s.transcript_written(id(1), false, &at(2_100));
    assert_eq!(failure_class(&s), Some(FailureClass::Transient));
}

#[test]
fn the_tx_thread_dying_under_the_session_is_a_failure() {
    let mut s = working(&[1]);
    assert_eq!(failure_class(&s), None);
    s.tx_ended(&at(2_000));
    assert_eq!(failure_class(&s), Some(FailureClass::Transient));

    let mut s = crate::transcribe::session::Sync::new();
    s.enqueue(id(1), &at(0));
    s.trigger(TriggerKind::AfterRecording, &conditions(), &at(0));
    s.tx_ended(&at(500));
    assert_eq!(
        failure_class(&s),
        Some(FailureClass::Transient),
        "not yet joined"
    );
}

#[test]
fn each_answer_that_fails_sets_the_failure() {
    let cases: [(Outcome, FailureClass); 3] = [
        (transient(), FailureClass::Retry(Class::http(503))),
        (
            Outcome::MemoPermanent(Reason::TooLarge),
            FailureClass::Memo(Reason::TooLarge),
        ),
        (
            Outcome::ServiceProblem(Problem::KeyRejected),
            FailureClass::Service(Problem::KeyRejected),
        ),
    ];
    for (outcome, class) in cases {
        let mut s = working(&[1]);
        s.answer(id(1), 0, 1, outcome, &at(2_000));
        assert_eq!(failure_class(&s), Some(class));
    }
    let mut s = working(&[1]);
    s.org_problem(Problem::NoCredit, &at(2_000));
    assert_eq!(
        failure_class(&s),
        Some(FailureClass::Service(Problem::NoCredit))
    );
}

#[test]
fn what_an_earlier_boot_kept_fills_only_what_this_boot_has_not_set() {
    use crate::transcribe::session::LastFailure;
    let old = LastFailure {
        class: FailureClass::Transient,
        at: Some(UnixSecs::new(5)),
    };
    let mut s = working(&[1]);
    s.restore_last(Some(UnixSecs::new(7)), Some(old));
    assert_eq!(
        (s.last_done(), s.last_failure()),
        (Some(UnixSecs::new(7)), Some(old))
    );
    s.answer(
        id(1),
        0,
        1,
        Outcome::MemoPermanent(Reason::TooLarge),
        &at(2_000),
    );
    s.restore_last(Some(UnixSecs::new(9)), Some(old));
    assert_eq!(
        s.last_done(),
        Some(UnixSecs::new(7)),
        "this boot's own wins"
    );
    assert_eq!(
        failure_class(&s),
        Some(FailureClass::Memo(Reason::TooLarge))
    );
}

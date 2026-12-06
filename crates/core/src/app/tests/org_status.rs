// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The status page's last organising failure: the application keeps the class and the time of the newest failure in RAM,
//! and no word of the memo is in it.

use super::org::{loaded, memo_read, online, woke_with, UTC_NOW};
use super::*;
use crate::agenda::model::Agenda;
use crate::app::types::{AgendaFailure, OrgEvent, OrgReply, StatsStore, StoreCmd, StoreEvent};
use crate::organise::answer::{OrgFailure, OrgFailureClass, OrgOutcome, OrgReason};
use crate::organise::schema::Round1;
use crate::stats::LastStatus;
use crate::time::UnixSecs;
use crate::transcribe::answer::{Class, Problem, Transient};

const SAID: &str = "water the zebra cactus on Friday";

/// A session for organising memo 2 with the agenda in memory and the first request out.
fn requested() -> Rig {
    let (mut rig, _) = woke_with(&[2]);
    online(&mut rig);
    rig.store(4_100, loaded(Agenda::new()));
    rig.store(4_200, memo_read(2, Some(SAID)));
    rig
}

/// The same with memos 2 and 3 queued: memo 3 is asked after memo 2 failed (memo 2 waits for its own
/// retry and holds nothing).
fn requested_two() -> Rig {
    let (mut rig, _) = woke_with(&[2, 3]);
    online(&mut rig);
    rig.store(4_100, loaded(Agenda::new()));
    rig.store(4_200, memo_read(2, Some(SAID)));
    rig
}

fn round1(outcome: OrgOutcome<Round1>) -> Event {
    round1_of(2, outcome)
}

fn round1_of(job: u32, outcome: OrgOutcome<Round1>) -> Event {
    Event::Org(OrgEvent::Answer {
        job: id(job),
        round: 1,
        reply: Box::new(OrgReply::Round1(outcome)),
        usage: crate::usage::Usage::ZERO,
    })
}

fn kept(rig: &Rig) -> OrgFailure {
    rig.app.org_last_failure().expect("a kept failure")
}

fn transient() -> OrgOutcome<Round1> {
    OrgOutcome::Transient(Transient::http(503, None))
}

#[test]
fn nothing_has_failed_at_a_power_on() {
    let (rig, _) = woke_with(&[2]);
    assert_eq!(rig.app.org_last_failure(), None);
}

#[test]
fn a_transient_answer_is_the_class_transient_with_the_time_of_the_clock() {
    let mut rig = requested();
    assert_eq!(rig.app.org_last_failure(), None, "a request alone is none");
    rig.send(6_000, round1(transient()));
    let failure = kept(&rig);
    assert_eq!(failure.class, OrgFailureClass::Retry(Class::http(503)));
    let at = failure.at.expect("the clock is set").get();
    assert!((UTC_NOW..UTC_NOW + 60).contains(&at), "{at}");
}

#[test]
fn a_memo_the_service_refuses_is_a_failure_for_good_with_its_reason() {
    let mut rig = requested();
    rig.send(6_000, round1(OrgOutcome::MemoPermanent(OrgReason::TooLong)));
    assert_eq!(kept(&rig).class, OrgFailureClass::Memo(OrgReason::TooLong));
}

#[test]
fn a_rejected_schema_is_a_memo_failure_bad_answer() {
    let mut rig = requested();
    rig.send(6_000, round1(OrgOutcome::SchemaRejected));
    assert_eq!(
        kept(&rig).class,
        OrgFailureClass::Memo(OrgReason::BadAnswer)
    );
}

#[test]
fn a_service_problem_is_the_class_service() {
    let mut rig = requested();
    rig.send(
        6_000,
        round1(OrgOutcome::ServiceProblem(Problem::KeyRejected)),
    );
    assert_eq!(
        kept(&rig).class,
        OrgFailureClass::Service(Problem::KeyRejected)
    );
}

#[test]
fn a_card_that_does_not_take_the_record_is_transient() {
    let mut rig = requested();
    rig.send(
        6_000,
        round1(OrgOutcome::Answer(crate::organise::schema::Round1 {
            language: "en".into(),
            title: "Cactus".into(),
            summary: vec![],
            tags: vec![],
            people: vec![],
            projects: vec![],
            events: vec![],
            tasks: vec![],
            changes: vec![],
        })),
    );
    assert_eq!(rig.app.org_last_failure(), None, "an answer is no failure");
    rig.store(6_100, StoreEvent::AgendaFailed(AgendaFailure::Append));
    assert_eq!(kept(&rig).class, OrgFailureClass::Transient);
}

#[test]
fn a_card_that_goes_while_the_record_is_on_its_way_is_transient() {
    let mut rig = requested();
    rig.send(
        6_000,
        round1(OrgOutcome::Answer(crate::organise::schema::Round1 {
            language: "en".into(),
            title: "Cactus".into(),
            summary: vec![],
            tags: vec![],
            people: vec![],
            projects: vec![],
            events: vec![],
            tasks: vec![],
            changes: vec![],
        })),
    );
    assert_eq!(rig.app.org_last_failure(), None);
    rig.store(6_100, StoreEvent::CardLost);
    assert_eq!(
        kept(&rig).class,
        OrgFailureClass::Transient,
        "a lost card is a transient failure"
    );
}

#[test]
fn the_newest_failure_replaces_the_older_one_and_outlives_the_session() {
    let mut rig = requested_two();
    rig.send(6_000, round1(transient()));
    let first = kept(&rig);
    assert_eq!(first.class, OrgFailureClass::Retry(Class::http(503)));
    rig.store(6_100, memo_read(3, Some(SAID)));
    let later = 6_000 + 5_000;
    rig.send(
        later,
        round1_of(3, OrgOutcome::MemoPermanent(OrgReason::Refused)),
    );
    let failure = kept(&rig);
    assert_eq!(failure.class, OrgFailureClass::Memo(OrgReason::Refused));
    let elapsed = (later - 6_000) / 1_000;
    assert_eq!(
        failure.at.map(|t| t.get()),
        first
            .at
            .map(|t| t.get() + i64::try_from(elapsed).unwrap_or(0)),
        "the time moves with the clock"
    );
    assert!(!rig.app.tx().is_running(), "the session is over");
    assert_eq!(kept(&rig), failure, "kept after the session");
}

#[test]
fn the_thread_dying_under_a_running_session_is_transient() {
    let mut rig = requested();
    rig.send(6_000, Event::Org(OrgEvent::Ended));
    assert_eq!(kept(&rig).class, OrgFailureClass::Transient);
}

#[test]
fn the_kept_failure_prints_a_class_and_a_time_and_no_word() {
    let mut rig = requested();
    rig.send(6_000, round1(OrgOutcome::MemoPermanent(OrgReason::Refused)));
    let text = format!("{:?}", rig.app.org_last_failure());
    for word in [SAID, "zebra", "cactus"] {
        assert!(!text.contains(word), "{word}: {text}");
    }
    assert!(text.contains("Refused"), "{text}");
}

fn last_writes(rig: &Rig) -> Vec<LastStatus> {
    rig.effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Store(StoreCmd::Stats(StatsStore::Last(status))) => Some(*status),
            _ => None,
        })
        .collect()
}

#[test]
fn the_session_end_writes_the_status_once_and_nothing_without_news() {
    // one small write per session, never per memo
    let mut rig = requested_two();
    rig.send(6_000, round1(transient()));
    assert!(last_writes(&rig).is_empty(), "not before the session ends");
    rig.store(6_100, memo_read(3, Some(SAID)));
    rig.send(
        7_000,
        round1_of(3, OrgOutcome::MemoPermanent(OrgReason::Refused)),
    );
    assert!(!rig.app.tx().is_running());
    let written = last_writes(&rig);
    assert_eq!(written.len(), 1, "{written:?}");
    assert_eq!(written[0].org_failure, rig.app.org_last_failure());
    assert_eq!(
        written[0].org_failure.map(|f| f.class),
        Some(OrgFailureClass::Memo(OrgReason::Refused))
    );
    rig.advance_to(120_000);
    assert_eq!(last_writes(&rig).len(), 1, "nothing new, nothing written");
}

#[test]
fn what_the_card_kept_is_shown_until_this_boot_has_its_own() {
    let kept_on_card = LastStatus {
        tx_done: Some(UnixSecs::new(1_000)),
        tx_failure: None,
        org_failure: Some(OrgFailure {
            class: OrgFailureClass::Transient,
            at: Some(UnixSecs::new(900)),
        }),
    };
    let (mut rig, _) = woke_with(&[2]);
    assert_eq!(rig.app.org_last_failure(), None);
    rig.store(5_000, StoreEvent::Last(kept_on_card));
    assert_eq!(rig.app.org_last_failure(), kept_on_card.org_failure);
    assert_eq!(rig.app.tx_status().last_done, kept_on_card.tx_done);
    assert!(last_writes(&rig).is_empty(), "reading writes nothing");

    let mut rig = requested();
    rig.send(6_000, round1(OrgOutcome::MemoPermanent(OrgReason::Refused)));
    let own = kept(&rig);
    rig.store(7_000, StoreEvent::Last(kept_on_card));
    assert_eq!(kept(&rig), own, "this boot's failure is newer");
}

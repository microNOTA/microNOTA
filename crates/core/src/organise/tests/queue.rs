// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The organise queue: the arrows between the states, the order, the tries, the rebuild from the card and
//! the agenda, answers as entries.

use proptest::prelude::*;

use crate::agenda::arena::TextRef;
use crate::agenda::model::{Agenda, ChangeKind, MemoRecord, Origin, Pending, Question, QuestionId};
use crate::organise::answer::OrgReason;
use crate::organise::queue::{
    Entry, MarkError, OrgKind, OrgQueue, OrgState, PerState, StateFile, Stored,
};
use crate::params::{P_ORG_TIMEOUT, P_ORG_TRIES};
use crate::recording::RecordingId;
use crate::time::{Millis, UnixSecs};
use crate::transcribe::answer::{Class, Reach};
use crate::tries::{Failure, Tries};

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("valid id")
}

const NOW: Millis = Millis::ZERO;

fn tries() -> Tries {
    Tries::new(P_ORG_TRIES, P_ORG_TIMEOUT)
}

/// An attempt of the memo that the service answered with a failure, retried at once.
fn attempt(tries: &mut Tries, n: u32) {
    tries.begin(id(n), NOW);
    let failure = Failure {
        class: Class::http(503),
        reach: Reach::Answered,
        wait: Millis::ZERO,
    };
    tries.failed(id(n), failure, NOW, None);
}

fn queue_of(numbers: &[u32]) -> OrgQueue {
    let mut q = OrgQueue::new();
    for &n in numbers {
        assert_eq!(q.enqueue(id(n), OrgKind::Memo), Some(Stored::Queued));
    }
    q
}

fn working(q: &mut OrgQueue, n: u32) {
    q.mark(id(n), OrgState::Working).expect("queued to working");
}

fn entry(n: u32, file: StateFile, has_transcript: bool) -> Entry {
    Entry {
        id: id(n),
        file,
        has_transcript,
    }
}

/// An agenda with a result for each memo in `organised` and a question tied to each answer
/// recording in `answers`.
fn agenda(organised: &[u32], answers: &[u32]) -> (Agenda, Vec<QuestionId>) {
    let mut a = Agenda::new();
    let model = a.intern_model("gpt-test").unwrap();
    for &n in organised {
        let record = MemoRecord {
            memo: id(n),
            title: a.add_text("A memo").unwrap(),
            summary: Default::default(),
            tags: Default::default(),
            people: Default::default(),
            projects: Default::default(),
            tasks: Default::default(),
            events: Default::default(),
            changes: Default::default(),
            notes: Default::default(),
            model,
            schema: 2,
            at: UnixSecs::new(1_000),
            usage: None,
        };
        a.add_memo(record).unwrap();
    }
    let mut questions = Vec::new();
    for &n in answers {
        let q = a
            .add_question(|qid| Question {
                id: qid,
                memo: id(1),
                text: TextRef::EMPTY,
                pending: Pending::Change {
                    kind: ChangeKind::Done,
                    phrase: TextRef::EMPTY,
                    new_date: None,
                    new_clock: None,
                    origin: Origin::Unknown,
                },
                candidates: Default::default(),
                answer: Some(id(n)),
                asked: UnixSecs::new(100),
                moment: None,
            })
            .unwrap();
        questions.push(q);
    }
    (a, questions)
}

fn rebuilt(entries: &[Entry], organised: &[u32]) -> OrgQueue {
    let mut q = OrgQueue::new();
    q.rebuild(entries.iter().copied(), &agenda(organised, &[]).0);
    q
}

fn all_states() -> Vec<OrgState> {
    let mut v = vec![
        OrgState::NotOrganised,
        OrgState::Queued,
        OrgState::Working,
        OrgState::Organised,
    ];
    v.extend(OrgReason::ALL.into_iter().map(OrgState::Failed));
    v
}

#[test]
fn a_new_queue_knows_nothing() {
    let q = OrgQueue::new();
    assert_eq!(q.state(id(1)), OrgState::NotOrganised);
    assert_eq!(q.kind(id(1)), OrgKind::Memo);
    assert_eq!(q.next(&tries(), NOW), None);
    assert!(!q.workable());
    assert_eq!(q.working().count(), 0);
    assert_eq!(q.counts(), PerState::default());
}

#[test]
fn the_arrows_are_exactly_those_of_plan_6_1() {
    use OrgState::{Failed, NotOrganised, Organised, Queued, Working};
    let mut arrows = vec![
        (NotOrganised, Queued),
        (Queued, Working),
        (Working, Queued),
        (Working, Organised),
    ];
    for reason in OrgReason::ALL {
        arrows.push((Failed(reason), Queued));
        arrows.push((Working, Failed(reason)));
    }
    for from in all_states() {
        for to in all_states() {
            assert_eq!(
                from.can_become(to),
                arrows.contains(&(from, to)),
                "{from:?} to {to:?}"
            );
        }
    }
}

#[test]
fn organised_is_never_left() {
    for to in all_states() {
        assert!(!OrgState::Organised.can_become(to), "{to:?}");
    }
    let mut q = queue_of(&[1]);
    working(&mut q, 1);
    q.mark(id(1), OrgState::Organised).expect("committed");
    for to in all_states() {
        assert_eq!(
            q.mark(id(1), to),
            Err(MarkError::Illegal {
                from: OrgState::Organised,
                to
            })
        );
    }
    assert_eq!(q.enqueue(id(1), OrgKind::Memo), None);
    assert_eq!(q.state(id(1)), OrgState::Organised);
}

#[test]
fn each_arrow_writes_the_line_the_plan_says() {
    let mut q = OrgQueue::new();
    assert_eq!(q.enqueue(id(1), OrgKind::Memo), Some(Stored::Queued));
    assert_eq!(q.mark(id(1), OrgState::Working), Ok(None));
    assert_eq!(q.mark(id(1), OrgState::Queued), Ok(Some(Stored::Queued)));
    q.mark(id(1), OrgState::Working).unwrap();
    assert_eq!(
        q.mark(id(1), OrgState::Failed(OrgReason::Refused)),
        Ok(Some(Stored::Failed(OrgReason::Refused)))
    );
    assert_eq!(q.enqueue(id(1), OrgKind::Memo), Some(Stored::Queued));
    q.mark(id(1), OrgState::Working).unwrap();
    assert_eq!(q.mark(id(1), OrgState::Organised), Ok(None));
}

#[test]
fn a_refused_arrow_changes_nothing() {
    let mut q = queue_of(&[1]);
    assert_eq!(
        q.mark(id(1), OrgState::Organised),
        Err(MarkError::Illegal {
            from: OrgState::Queued,
            to: OrgState::Organised
        })
    );
    assert_eq!(
        q.mark(id(2), OrgState::Working),
        Err(MarkError::Illegal {
            from: OrgState::NotOrganised,
            to: OrgState::Working
        })
    );
    assert_eq!(q.state(id(1)), OrgState::Queued);
    assert_eq!(q.state(id(2)), OrgState::NotOrganised);
}

#[test]
fn enqueue_changes_only_not_organised_and_failed() {
    let mut q = queue_of(&[1, 2, 3]);
    working(&mut q, 2);
    assert_eq!(q.enqueue(id(1), OrgKind::Memo), None, "queued");
    assert_eq!(q.enqueue(id(2), OrgKind::Memo), None, "working");
    q.mark(id(2), OrgState::Failed(OrgReason::BadAnswer))
        .unwrap();
    assert_eq!(q.enqueue(id(2), OrgKind::Memo), Some(Stored::Queued));
    assert_eq!(q.state(id(2)), OrgState::Queued);
}

#[test]
fn the_next_memo_is_the_oldest_queued_one_whatever_the_order_it_was_queued_in() {
    let q = queue_of(&[7, 3, 9, 5]);
    assert_eq!(q.next(&tries(), NOW), Some(id(3)));
    assert_eq!(q.working().count(), 0);
}

#[test]
fn working_failed_and_organised_memos_are_not_next() {
    let mut q = queue_of(&[1, 2, 3, 4]);
    working(&mut q, 1);
    q.mark(id(1), OrgState::Organised).unwrap();
    working(&mut q, 2);
    q.mark(id(2), OrgState::Failed(OrgReason::Refused)).unwrap();
    working(&mut q, 3);
    assert_eq!(q.next(&tries(), NOW), Some(id(4)), "3 is working");
    assert_eq!(q.working().collect::<Vec<_>>(), [id(3)]);
    q.mark(id(3), OrgState::Queued).unwrap();
    assert_eq!(q.next(&tries(), NOW), Some(id(3)), "back in line, oldest");
}

#[test]
fn a_memo_whose_tries_are_used_up_is_skipped_for_the_session() {
    let mut q = queue_of(&[1, 2]);
    let mut tries = tries();
    for _ in 0..P_ORG_TRIES - 1 {
        attempt(&mut tries, 1);
    }
    assert!(!tries.used_up(id(1)));
    assert_eq!(q.next(&tries, NOW), Some(id(1)));
    attempt(&mut tries, 1);
    assert!(tries.used_up(id(1)));
    assert_eq!(tries.count(id(1)), P_ORG_TRIES);
    assert_eq!(q.next(&tries, NOW), Some(id(2)));
    attempt(&mut tries, 2);
    for _ in 1..P_ORG_TRIES {
        attempt(&mut tries, 2);
    }
    assert_eq!(q.next(&tries, NOW), None);
    assert!(q.workable(), "still queued: the next session tries again");
    tries.clear();
    assert_eq!(q.next(&tries, NOW), Some(id(1)));
    q.remove(id(1));
    assert_eq!(q.next(&tries, NOW), Some(id(2)));
}

#[test]
fn counts_and_workable() {
    let mut q = queue_of(&[1, 2, 3, 4, 5]);
    working(&mut q, 1);
    q.mark(id(1), OrgState::Organised).unwrap();
    working(&mut q, 2);
    q.mark(id(2), OrgState::Failed(OrgReason::TooLong)).unwrap();
    working(&mut q, 3);
    let counts = q.counts();
    assert_eq!(
        counts,
        PerState {
            queued: 2,
            working: 1,
            organised: 1,
            failed: 1,
            set_aside: 0
        }
    );
    assert_eq!(counts.pending(), 3);
    assert!(q.workable());
    q.remove(id(4));
    q.remove(id(5));
    assert!(!q.workable(), "working is not queued");
}

#[test]
fn a_delete_forgets_the_memo_whatever_it_was() {
    let mut q = queue_of(&[1, 2]);
    working(&mut q, 1);
    q.mark(id(1), OrgState::Organised).unwrap();
    assert!(q.remove(id(1)));
    assert!(!q.remove(id(1)));
    assert!(q.remove(id(2)));
    assert_eq!(q.counts(), PerState::default());
    assert_eq!(q.state(id(1)), OrgState::NotOrganised);
}

#[test]
fn the_rebuild_derives_each_state_from_the_card_and_the_agenda() {
    let q = rebuilt(
        &[
            entry(1, StateFile::Absent, true),
            entry(2, StateFile::Queued, true),
            entry(3, StateFile::Failed(OrgReason::Refused), true),
            entry(4, StateFile::Damaged, true),
            entry(5, StateFile::Absent, true),
        ],
        &[5],
    );
    assert_eq!(q.state(id(1)), OrgState::NotOrganised);
    assert_eq!(q.state(id(2)), OrgState::Queued);
    assert_eq!(q.state(id(3)), OrgState::Failed(OrgReason::Refused));
    assert_eq!(q.state(id(4)), OrgState::Queued, "an unreadable file");
    assert_eq!(q.state(id(5)), OrgState::Organised, "a result, no file");
    assert_eq!(q.states().count(), 4, "not organised is no entry");
}

#[test]
fn a_result_in_the_agenda_beats_a_stale_state_file() {
    for file in [
        StateFile::Queued,
        StateFile::Damaged,
        StateFile::Failed(OrgReason::BadAnswer),
    ] {
        let q = rebuilt(&[entry(1, file, true)], &[1]);
        assert_eq!(q.state(id(1)), OrgState::Organised, "{file:?}");
    }
}

#[test]
fn a_queued_memo_without_a_transcript_fails_with_no_transcript() {
    let q = rebuilt(
        &[
            entry(1, StateFile::Queued, false),
            entry(2, StateFile::Damaged, false),
            entry(3, StateFile::Failed(OrgReason::Refused), false),
            entry(4, StateFile::Absent, false),
        ],
        &[],
    );
    assert_eq!(q.state(id(1)), OrgState::Failed(OrgReason::NoTranscript));
    assert_eq!(q.state(id(2)), OrgState::Failed(OrgReason::NoTranscript));
    assert_eq!(
        q.state(id(3)),
        OrgState::Failed(OrgReason::Refused),
        "a failure keeps its own reason"
    );
    assert_eq!(q.state(id(4)), OrgState::NotOrganised);
    assert_eq!(q.next(&tries(), NOW), None);
    assert!(!q.workable());
}

#[test]
fn after_a_restart_nothing_is_working() {
    let mut before = queue_of(&[1, 2]);
    working(&mut before, 1);
    let restarted = rebuilt(
        &[
            entry(1, StateFile::Queued, true),
            entry(2, StateFile::Queued, true),
        ],
        &[],
    );
    assert_eq!(restarted.state(id(1)), OrgState::Queued);
    assert_eq!(restarted.next(&tries(), NOW), Some(id(1)));
    assert_eq!(restarted.working().count(), 0);
}

#[test]
fn a_reload_during_a_session_keeps_the_working_memo_working() {
    let mut q = queue_of(&[1, 2, 3]);
    working(&mut q, 1);
    working(&mut q, 2);
    let (a, _) = agenda(&[], &[]);
    q.rebuild(
        [
            entry(1, StateFile::Queued, true),
            entry(2, StateFile::Queued, true),
            entry(3, StateFile::Queued, true),
        ],
        &a,
    );
    assert_eq!(q.working().collect::<Vec<_>>(), [id(1), id(2)]);
    assert_eq!(q.next(&tries(), NOW), Some(id(3)));
    let (a, _) = agenda(&[2], &[]);
    q.rebuild(
        [
            entry(1, StateFile::Queued, true),
            entry(2, StateFile::Queued, true),
        ],
        &a,
    );
    assert_eq!(q.state(id(2)), OrgState::Organised, "its commit landed");
    assert_eq!(q.state(id(1)), OrgState::Working);
    assert_eq!(q.state(id(3)), OrgState::NotOrganised, "deleted: gone");
}

#[test]
fn a_rebuild_forgets_recordings_that_are_not_listed() {
    let mut q = queue_of(&[1, 2]);
    q.rebuild([entry(2, StateFile::Queued, true)], &agenda(&[1], &[]).0);
    assert_eq!(q.state(id(1)), OrgState::NotOrganised);
    assert_eq!(q.state(id(2)), OrgState::Queued);
}

#[test]
fn an_answer_is_an_entry_of_the_same_queue_in_recording_order() {
    let (a, questions) = agenda(&[1], &[4]);
    let mut q = OrgQueue::new();
    q.rebuild(
        [
            entry(1, StateFile::Queued, true),
            entry(3, StateFile::Queued, true),
            entry(4, StateFile::Queued, true),
        ],
        &a,
    );
    assert_eq!(q.kind(id(4)), OrgKind::Answer(questions[0]));
    assert_eq!(q.kind(id(3)), OrgKind::Memo);
    assert_eq!(q.state(id(1)), OrgState::Organised);
    assert_eq!(q.next(&tries(), NOW), Some(id(3)));
    working(&mut q, 3);
    assert_eq!(q.next(&tries(), NOW), Some(id(4)), "after the older memo");
    assert_eq!(q.counts().queued, 1);
    assert_eq!(q.counts().working, 1);
    assert_eq!(q.counts().organised, 1);
}

#[test]
fn every_answer_recording_of_a_long_list_is_tied_to_its_own_question() {
    let numbers: Vec<u32> = (1..=25).collect();
    let (a, questions) = agenda(&[], &numbers);
    let mut q = OrgQueue::new();
    q.rebuild(
        numbers.iter().map(|&n| entry(n, StateFile::Queued, true)),
        &a,
    );
    for (&n, &question) in numbers.iter().zip(&questions) {
        assert_eq!(q.kind(id(n)), OrgKind::Answer(question), "recording {n}");
    }
}

#[test]
fn an_answer_is_enqueued_with_its_kind_and_keeps_it() {
    let (_, questions) = agenda(&[], &[4]);
    let kind = OrgKind::Answer(questions[0]);
    let mut q = OrgQueue::new();
    assert_eq!(q.enqueue(id(4), kind), Some(Stored::Queued));
    assert_eq!(q.kind(id(4)), kind);
    working(&mut q, 4);
    assert_eq!(q.kind(id(4)), kind);
    q.mark(id(4), OrgState::Failed(OrgReason::BadAnswer))
        .unwrap();
    assert_eq!(q.enqueue(id(4), OrgKind::Memo), Some(Stored::Queued));
    assert_eq!(q.kind(id(4)), kind, "a retry keeps the question");
}

#[test]
fn an_answer_is_never_organised_its_question_ends_it() {
    let (_, questions) = agenda(&[], &[4]);
    let mut q = OrgQueue::new();
    q.enqueue(id(4), OrgKind::Answer(questions[0]));
    working(&mut q, 4);
    assert_eq!(q.mark(id(4), OrgState::Organised), Err(MarkError::Answer));
    assert_eq!(q.state(id(4)), OrgState::Working);
    assert!(q.remove(id(4)));
    assert_eq!(q.kind(id(4)), OrgKind::Memo);
}

#[test]
fn an_answer_recording_with_a_result_in_the_agenda_is_not_organised() {
    let (a, _) = agenda(&[4], &[4]);
    let mut q = OrgQueue::new();
    q.rebuild([entry(4, StateFile::Absent, true)], &a);
    assert_eq!(q.state(id(4)), OrgState::NotOrganised);
}

// --- the boot repair ---------------------------------------------

fn at(secs: i64) -> Option<UnixSecs> {
    Some(UnixSecs::new(secs))
}

fn lost(n: u32, secs: i64) -> (RecordingId, UnixSecs) {
    (id(n), UnixSecs::new(secs))
}

#[test]
fn a_transcript_no_step_mentions_is_queued_when_it_is_not_older_than_orgsince() {
    let (a, _) = agenda(&[], &[]);
    let mut q = OrgQueue::new();
    let repaired = q.rebuild_repairing(
        (1..=3).rev().map(|n| entry(n, StateFile::Absent, true)),
        &a,
        at(1_000),
        &[lost(3, 2_000), lost(2, 1_000), lost(1, 999)],
    );
    assert_eq!(repaired, [id(3), id(2)], "the order of the entries");
    assert_eq!(q.state(id(3)), OrgState::Queued);
    assert_eq!(q.state(id(2)), OrgState::Queued, "the very second counts");
    assert_eq!(
        q.state(id(1)),
        OrgState::NotOrganised,
        "before ORGANISE went on"
    );
    assert_eq!(q.next(&tries(), NOW), Some(id(2)), "the oldest first");
}

#[test]
fn the_repair_queues_nothing_without_orgsince_a_time_a_transcript_or_a_free_slot() {
    let (a, _) = agenda(&[4], &[]);
    let entries = [
        entry(1, StateFile::Absent, true),
        entry(2, StateFile::Absent, false),
        entry(3, StateFile::Failed(OrgReason::Refused), true),
        entry(4, StateFile::Absent, true),
    ];
    let times = [lost(2, 5_000), lost(3, 5_000), lost(4, 5_000)];
    let mut q = OrgQueue::new();
    assert!(
        q.rebuild_repairing(entries, &a, None, &times).is_empty(),
        "no orgsince"
    );
    assert_eq!(q.counts().queued, 0);
    let repaired = q.rebuild_repairing(entries, &a, at(1_000), &times);
    assert!(
        repaired.is_empty(),
        "no time for memo 1, no transcript for 2: {repaired:?}"
    );
    assert_eq!(
        q.state(id(3)),
        OrgState::Failed(OrgReason::Refused),
        "a failed memo stays failed"
    );
    assert_eq!(
        q.state(id(4)),
        OrgState::Organised,
        "a committed memo is organised"
    );
}

#[test]
fn an_answer_recording_is_never_repaired() {
    let (a, _) = agenda(&[], &[4]);
    let mut q = OrgQueue::new();
    let repaired = q.rebuild_repairing(
        [entry(4, StateFile::Absent, true)],
        &a,
        at(1_000),
        &[lost(4, 5_000)],
    );
    assert!(repaired.is_empty());
    assert_eq!(q.state(id(4)), OrgState::NotOrganised);
}

#[test]
fn a_plain_rebuild_does_not_repair_and_a_repaired_memo_is_stable_once_its_line_is_written() {
    let (a, _) = agenda(&[], &[]);
    let mut q = OrgQueue::new();
    q.rebuild([entry(2, StateFile::Absent, true)], &a);
    assert_eq!(q.state(id(2)), OrgState::NotOrganised);

    let times = [lost(2, 5_000)];
    let repaired = q.rebuild_repairing([entry(2, StateFile::Absent, true)], &a, at(1), &times);
    assert_eq!(repaired, [id(2)]);
    // the caller wrote the line: the card now says queued, and nothing is repaired again
    let written = [entry(2, StateFile::Queued, true)];
    assert!(q.rebuild_repairing(written, &a, at(1), &times).is_empty());
    assert_eq!(q.state(id(2)), OrgState::Queued);
}

// --- set aside and the failed-session count ------

fn set_aside() -> OrgReason {
    OrgReason::Transient(Class::http(503))
}

fn retry(n: u8) -> StateFile {
    StateFile::from(Stored::queued(n))
}

#[test]
fn a_queued_file_with_a_count_is_rebuilt_with_its_count() {
    let (a, _) = agenda(&[], &[]);
    let mut q = OrgQueue::new();
    let entries = [
        entry(1, retry(2), true),
        entry(2, StateFile::Queued, true),
        entry(3, StateFile::SetAside(set_aside()), true),
        entry(4, retry(2), false),
        entry(5, StateFile::SetAside(OrgReason::Refused), false),
    ];
    assert_eq!(entries[0].fails(), 2);
    assert_eq!(entries[2].fails(), 0);
    q.rebuild(entries, &a);
    let seen: Vec<(OrgState, u8)> = (1..=5).map(|n| (q.state(id(n)), q.fails(id(n)))).collect();
    assert_eq!(
        seen,
        [
            (OrgState::Queued, 2),
            (OrgState::Queued, 0),
            (OrgState::SetAside(set_aside()), 0),
            (OrgState::Failed(OrgReason::NoTranscript), 0),
            (OrgState::SetAside(OrgReason::Refused), 0),
        ],
        "a set-aside memo stays set aside, with a transcript or without"
    );
}

#[test]
fn a_committed_memo_is_organised_whatever_its_file_says() {
    let (a, _) = agenda(&[1, 2], &[]);
    let mut q = OrgQueue::new();
    q.rebuild(
        [
            entry(1, StateFile::SetAside(set_aside()), true),
            entry(2, retry(3), true),
        ],
        &a,
    );
    assert_eq!(q.state(id(1)), OrgState::Organised);
    assert_eq!(q.state(id(2)), OrgState::Organised);
    assert_eq!((q.fails(id(1)), q.fails(id(2))), (0, 0));
}

#[test]
fn the_boot_repair_leaves_a_set_aside_memo_alone() {
    let (a, _) = agenda(&[], &[]);
    let mut q = OrgQueue::new();
    let repaired = q.rebuild_repairing(
        [
            entry(1, StateFile::SetAside(set_aside()), true),
            entry(2, retry(2), true),
            entry(3, StateFile::Absent, true),
        ],
        &a,
        at(1_000),
        &[lost(1, 5_000), lost(2, 5_000), lost(3, 5_000)],
    );
    assert_eq!(repaired, [id(3)], "only the memo no step mentions");
    assert_eq!(q.state(id(1)), OrgState::SetAside(set_aside()));
    assert_eq!((q.state(id(2)), q.fails(id(2))), (OrgState::Queued, 2));
}

#[test]
fn a_count_is_written_with_the_queued_line_and_kept_through_a_try() {
    let mut q = queue_of(&[1]);
    q.set_fails(id(1), 2);
    working(&mut q, 1);
    assert_eq!(q.fails(id(1)), 2, "working keeps it");
    let line = q.mark(id(1), OrgState::Queued).expect("an arrow");
    assert_eq!(line, Some(Stored::queued(2)));
    assert_eq!(q.fails(id(1)), 2);
}

#[test]
fn the_count_goes_when_the_memo_leaves_queued_for_good_and_a_set_aside_memo_is_put_back_clean() {
    for to in [
        OrgState::Organised,
        OrgState::Failed(OrgReason::Refused),
        OrgState::SetAside(set_aside()),
    ] {
        let mut q = queue_of(&[1]);
        q.set_fails(id(1), 2);
        working(&mut q, 1);
        let line = q.mark(id(1), to).expect("an arrow");
        assert_eq!(q.fails(id(1)), 0, "{to:?}");
        if let Some(Stored::Retry(_)) = line {
            panic!("a count on {to:?}");
        }
    }
    let mut q = queue_of(&[1, 2]);
    working(&mut q, 1);
    assert_eq!(
        q.mark(id(1), OrgState::SetAside(set_aside())),
        Ok(Some(Stored::SetAside(set_aside())))
    );
    assert_eq!(q.next(&tries(), NOW), Some(id(2)));
    assert_eq!(q.counts().set_aside, 1);
    assert_eq!(q.counts().pending(), 1);
    q.remove(id(2));
    assert!(!q.workable(), "a set-aside memo is no work");
    assert_eq!(
        q.enqueue(id(1), OrgKind::Memo),
        Some(Stored::Queued),
        "RETRY"
    );
    assert_eq!(q.fails(id(1)), 0);
}

#[test]
fn only_a_queued_or_working_memo_is_set_aside_and_a_count_is_kept_for_those_only() {
    let mut q = OrgQueue::new();
    let (a, _) = agenda(&[], &[]);
    q.rebuild([entry(1, StateFile::Failed(OrgReason::Refused), true)], &a);
    assert!(matches!(
        q.mark(id(1), OrgState::SetAside(set_aside())),
        Err(MarkError::Illegal { .. })
    ));
    q.set_fails(id(1), 2);
    q.set_fails(id(9), 2);
    assert_eq!((q.fails(id(1)), q.fails(id(9))), (0, 0));
}

#[derive(Debug, Clone)]
enum Op {
    Enqueue(u32),
    Mark(u32, usize),
    Remove(u32),
    Rebuild,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (1u32..6).prop_map(Op::Enqueue),
        (1u32..6, 0usize..8).prop_map(|(n, s)| Op::Mark(n, s)),
        (1u32..6).prop_map(Op::Remove),
        Just(Op::Rebuild),
    ]
}

proptest! {
    /// Whatever is done: `mark` accepts exactly the arrows, *organised* stays through a refused
    /// `mark`, and `next` is the lowest queued number with tries left.
    #[test]
    fn organised_stays_and_next_is_the_oldest(ops in proptest::collection::vec(op(), 1..60)) {
        let states = all_states();
        let mut q = OrgQueue::new();
        let mut tries = tries();
        for n in [2u32, 4] {
            attempt(&mut tries, n);
            attempt(&mut tries, n);
            attempt(&mut tries, n);
        }
        for op in ops {
            match op {
                Op::Enqueue(n) => {
                    q.enqueue(id(n), OrgKind::Memo);
                }
                Op::Mark(n, s) => {
                    let before = q.state(id(n));
                    let to = states[s % states.len()];
                    let done = q.mark(id(n), to).is_ok();
                    prop_assert_eq!(done, before.can_become(to));
                    if before == OrgState::Organised {
                        prop_assert_eq!(q.state(id(n)), OrgState::Organised);
                    }
                }
                Op::Remove(n) => {
                    q.remove(id(n));
                }
                Op::Rebuild => {
                    let entries: Vec<Entry> = (1u32..6)
                        .map(|n| entry(n, StateFile::Queued, true))
                        .collect();
                    q.rebuild(entries, &agenda(&[], &[]).0);
                }
            }
            let expected = q
                .states()
                .find(|(rec, state)| *state == OrgState::Queued && !tries.used_up(*rec))
                .map(|(rec, _)| rec);
            prop_assert_eq!(q.next(&tries, NOW), expected);
            prop_assert_eq!(q.workable(), q.counts().queued > 0);
        }
    }
}

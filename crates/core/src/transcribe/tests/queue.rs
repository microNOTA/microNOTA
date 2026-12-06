// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The queue: order, tries, one at a time, the arrows and the rebuild.

use std::collections::BTreeMap;

use proptest::prelude::*;

use crate::params::{P_TX_TIMEOUT, P_TX_TRIES};
use crate::recording::RecordingId;
use crate::time::{Millis, UnixSecs};
use crate::transcribe::answer::{Class, NetKind, Reach};
use crate::transcribe::queue::{Entry, MarkError, PerState, Queue};
use crate::transcribe::state::{MemoState, Reason, StateFile, Stored, StoredState};
use crate::tries::{Failure, Tries};

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("valid id")
}

fn tries() -> Tries {
    Tries::new(P_TX_TRIES, P_TX_TIMEOUT)
}

/// The memo has no attempt left in this session: its last one timed out.
fn use_up(tries: &mut Tries, id: RecordingId) {
    let failure = Failure {
        class: Class::Net(NetKind::Timeout),
        reach: Reach::TimedOut,
        wait: Millis::ZERO,
    };
    tries.begin(id, Millis::ZERO);
    tries.failed(id, failure, Millis::ZERO, None);
}

fn now() -> Option<UnixSecs> {
    Some(UnixSecs::new(1_790_000_000))
}

fn queue_of(numbers: &[u32]) -> Queue {
    let mut q = Queue::new();
    for &n in numbers {
        assert!(q.enqueue(id(n), now()).is_some());
    }
    q
}

fn mark(q: &mut Queue, n: u32, to: MemoState) -> Result<Option<Stored>, MarkError> {
    q.mark(id(n), to, now(), "gpt-transcribe")
}

#[test]
fn a_new_queue_knows_nothing() {
    let q = Queue::new();
    assert_eq!(q.state(id(1)), MemoState::NotQueued);
    assert_eq!(q.next(&tries(), Millis::ZERO), None);
    assert!(!q.workable());
    assert_eq!(q.counts(), PerState::default());
}

#[test]
fn enqueue_returns_the_queued_line_once() {
    let mut q = Queue::new();
    let line = q.enqueue(id(4), now()).expect("a line to write");
    assert_eq!(line.state(), StoredState::Queued);
    assert_eq!(line.at(), now());
    assert_eq!(q.state(id(4)), MemoState::Queued);
    assert_eq!(q.enqueue(id(4), now()), None);
    assert_eq!(q.counts().queued, 1);
}

#[test]
fn the_newest_memo_is_next() {
    let q = queue_of(&[3, 9, 5]);
    assert_eq!(q.next(&tries(), Millis::ZERO), Some(id(9)));
}

#[test]
fn a_memo_with_its_tries_used_up_is_skipped() {
    let q = queue_of(&[3, 9, 5]);
    let mut tries = tries();
    assert_eq!(q.next(&tries, Millis::ZERO), Some(id(9)));
    use_up(&mut tries, id(9));
    assert!(tries.used_up(id(9)));
    assert_eq!(q.next(&tries, Millis::ZERO), Some(id(5)));
    for n in [5, 3] {
        use_up(&mut tries, id(n));
    }
    assert_eq!(q.next(&tries, Millis::ZERO), None);
    assert!(q.workable(), "still queued: the next session tries them");
    tries.clear();
    assert_eq!(q.next(&tries, Millis::ZERO), Some(id(9)));
}

#[test]
fn one_memo_at_a_time() {
    let mut q = queue_of(&[1, 2]);
    assert_eq!(mark(&mut q, 2, MemoState::Working), Ok(None));
    assert_eq!(q.working(), Some(id(2)));
    assert_eq!(q.next(&tries(), Millis::ZERO), None);
    assert_eq!(
        mark(&mut q, 1, MemoState::Working),
        Err(MarkError::Busy(id(2)))
    );
    assert_eq!(q.state(id(1)), MemoState::Queued);
    assert!(mark(&mut q, 2, MemoState::Done).is_ok());
    assert_eq!(q.next(&tries(), Millis::ZERO), Some(id(1)));
}

#[test]
fn the_results_of_a_working_memo() {
    let reason = Reason::RejectedAudio;
    for (to, stored) in [
        (MemoState::Done, Some(StoredState::Done)),
        (MemoState::NoSpeech, Some(StoredState::NoSpeech)),
        (MemoState::Failed(reason), Some(StoredState::Failed(reason))),
        (MemoState::Queued, Some(StoredState::Queued)),
    ] {
        let mut q = queue_of(&[1]);
        assert_eq!(mark(&mut q, 1, MemoState::Working), Ok(None));
        let line = mark(&mut q, 1, to).expect("legal").map(|s| s.state());
        assert_eq!(line, stored, "{to:?}");
        assert_eq!(q.state(id(1)), to);
    }
}

#[test]
fn the_line_carries_the_model_and_the_time() {
    let mut q = queue_of(&[1]);
    assert_eq!(mark(&mut q, 1, MemoState::Working), Ok(None));
    let line = mark(&mut q, 1, MemoState::Done)
        .expect("legal")
        .expect("stored");
    assert_eq!(line.model(), "gpt-transcribe");
    assert_eq!(line.at(), now());
}

#[test]
fn done_is_never_left_and_nothing_skips_working() {
    let mut q = queue_of(&[1]);
    let queued_to_done = Err(MarkError::Illegal {
        from: MemoState::Queued,
        to: MemoState::Done,
    });
    assert_eq!(mark(&mut q, 1, MemoState::Done), queued_to_done);
    assert_eq!(mark(&mut q, 1, MemoState::Working), Ok(None));
    assert!(mark(&mut q, 1, MemoState::Done).is_ok());
    for to in [MemoState::Queued, MemoState::Working, MemoState::NotQueued] {
        assert_eq!(
            mark(&mut q, 1, to),
            Err(MarkError::Illegal {
                from: MemoState::Done,
                to
            })
        );
    }
    assert_eq!(q.enqueue(id(1), now()), None);
    assert_eq!(q.state(id(1)), MemoState::Done);
    assert_eq!(
        mark(&mut q, 7, MemoState::Working),
        Err(MarkError::Illegal {
            from: MemoState::NotQueued,
            to: MemoState::Working
        })
    );
}

#[test]
fn failed_and_no_speech_return_only_when_asked() {
    let mut q = queue_of(&[1, 2]);
    for (n, end) in [
        (2, MemoState::Failed(Reason::FileMissing)),
        (1, MemoState::NoSpeech),
    ] {
        assert_eq!(mark(&mut q, n, MemoState::Working), Ok(None));
        assert!(mark(&mut q, n, end).is_ok());
    }
    assert_eq!(q.next(&tries(), Millis::ZERO), None);
    assert!(!q.workable());
    assert!(q.enqueue(id(2), now()).is_some());
    assert!(q.enqueue(id(1), now()).is_some());
    assert_eq!(q.next(&tries(), Millis::ZERO), Some(id(2)));
}

#[test]
fn a_transient_failure_puts_the_memo_back() {
    let mut q = queue_of(&[1]);
    assert_eq!(mark(&mut q, 1, MemoState::Working), Ok(None));
    assert!(mark(&mut q, 1, MemoState::Queued).is_ok());
    assert_eq!(q.next(&tries(), Millis::ZERO), Some(id(1)));
}

#[test]
fn counts_and_the_glyph_number() {
    let mut q = queue_of(&[1, 2, 3, 4, 5]);
    assert_eq!(mark(&mut q, 5, MemoState::Working), Ok(None));
    assert!(mark(&mut q, 5, MemoState::Done).is_ok());
    assert_eq!(mark(&mut q, 4, MemoState::Working), Ok(None));
    assert!(mark(&mut q, 4, MemoState::Failed(Reason::BadAnswer)).is_ok());
    assert_eq!(mark(&mut q, 3, MemoState::Working), Ok(None));
    let counts = q.counts();
    assert_eq!(
        counts,
        PerState {
            queued: 2,
            working: 1,
            done: 1,
            no_speech: 0,
            failed: 1,
            set_aside: 0
        }
    );
    assert_eq!(counts.pending(), 3);
}

#[test]
fn remove_forgets_a_memo_in_any_state() {
    let mut q = queue_of(&[1, 2]);
    assert_eq!(mark(&mut q, 2, MemoState::Working), Ok(None));
    assert!(q.remove(id(2)));
    assert_eq!(q.working(), None);
    assert_eq!(q.state(id(2)), MemoState::NotQueued);
    assert!(!q.remove(id(2)));
    assert_eq!(q.next(&tries(), Millis::ZERO), Some(id(1)));
}

fn entry(n: u32, state_file: StateFile, has_transcript: bool) -> Entry {
    Entry {
        id: id(n),
        state_file,
        has_transcript,
    }
}

fn line(state: StoredState) -> StateFile {
    StateFile::Present(Stored::new(state, now(), "gpt-transcribe"))
}

#[test]
fn rebuild_holds_the_memos_with_no_transcript_that_were_marked() {
    let mut q = Queue::new();
    q.rebuild([
        entry(1, StateFile::Absent, false),
        entry(2, line(StoredState::Queued), false),
        entry(3, line(StoredState::Done), true),
        entry(4, line(StoredState::Done), false),
        entry(5, StateFile::Damaged, false),
        entry(6, line(StoredState::NoSpeech), false),
        entry(7, line(StoredState::Failed(Reason::TooLarge)), false),
        entry(8, line(StoredState::Queued), true),
        entry(9, StateFile::Absent, true),
    ]);
    let states: Vec<MemoState> = (1..=9).map(|n| q.state(id(n))).collect();
    assert_eq!(
        states,
        [
            MemoState::NotQueued,
            MemoState::Queued,
            MemoState::Done,
            MemoState::Queued,
            MemoState::Queued,
            MemoState::NoSpeech,
            MemoState::Failed(Reason::TooLarge),
            MemoState::Done,
            MemoState::Done,
        ]
    );
}

#[test]
fn rebuild_drops_the_memos_that_are_gone() {
    let mut q = queue_of(&[1, 2]);
    q.rebuild([entry(2, line(StoredState::Queued), false)]);
    assert_eq!(q.state(id(1)), MemoState::NotQueued);
    assert_eq!(q.state(id(2)), MemoState::Queued);
}

#[test]
fn rebuild_during_a_session_keeps_the_working_memo() {
    let mut q = queue_of(&[1, 2]);
    assert_eq!(mark(&mut q, 2, MemoState::Working), Ok(None));
    q.rebuild([
        entry(1, line(StoredState::Queued), false),
        entry(2, line(StoredState::Queued), false),
        entry(3, StateFile::Absent, false),
    ]);
    assert_eq!(q.working(), Some(id(2)));
    assert_eq!(q.state(id(1)), MemoState::Queued);
    // Its transcript has been written meanwhile: done wins.
    q.rebuild([entry(2, line(StoredState::Queued), true)]);
    assert_eq!(q.state(id(2)), MemoState::Done);
    assert_eq!(q.working(), None);
}

#[test]
fn a_restart_makes_a_working_memo_queued() {
    let mut q = queue_of(&[1]);
    assert_eq!(mark(&mut q, 1, MemoState::Working), Ok(None));
    // The card still holds the `Q` line: *working* is never written.
    let mut restarted = Queue::new();
    restarted.rebuild([entry(1, line(StoredState::Queued), false)]);
    assert_eq!(restarted.state(id(1)), MemoState::Queued);
    assert_eq!(restarted.working(), None);
}

#[derive(Debug, Clone)]
enum Op {
    Enqueue(u32),
    Mark(u32, MemoState),
    Remove(u32),
    Try(u32),
    ClearTries,
}

fn memo_state() -> impl Strategy<Value = MemoState> {
    prop_oneof![
        Just(MemoState::NotQueued),
        Just(MemoState::Queued),
        Just(MemoState::Working),
        Just(MemoState::Done),
        Just(MemoState::NoSpeech),
        Just(MemoState::Failed(Reason::BadAnswer)),
    ]
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (1u32..7).prop_map(Op::Enqueue),
        (1u32..7, memo_state()).prop_map(|(n, s)| Op::Mark(n, s)),
        (1u32..7).prop_map(Op::Remove),
        (1u32..7).prop_map(Op::Try),
        Just(Op::ClearTries),
    ]
}

/// What the card holds: a state line and a transcript per memo, written the way the store does
/// (the `.TXT` first, then the `D` line).
#[derive(Default)]
struct Card {
    lines: BTreeMap<u32, Stored>,
    transcripts: Vec<u32>,
}

impl Card {
    fn entries(&self) -> Vec<Entry> {
        (1..7)
            .map(|n| {
                let file = self
                    .lines
                    .get(&n)
                    .map_or(StateFile::Absent, |s| StateFile::Present(s.clone()));
                entry(n, file, self.transcripts.contains(&n))
            })
            .collect()
    }
}

fn check_invariants(q: &Queue, tries: &Tries) -> Result<(), TestCaseError> {
    let working = (1..7)
        .filter(|&n| q.state(id(n)) == MemoState::Working)
        .count();
    prop_assert!(working <= 1);
    prop_assert_eq!(q.counts().working as usize, working);
    match q.next(tries, Millis::ZERO) {
        None => {
            let eligible =
                (1..7).any(|n| q.state(id(n)) == MemoState::Queued && !tries.used_up(id(n)));
            prop_assert!(working == 1 || !eligible);
        }
        Some(next) => {
            prop_assert_eq!(working, 0);
            prop_assert_eq!(q.state(next), MemoState::Queued);
            prop_assert!(!tries.used_up(next));
            for n in next.number() + 1..7 {
                let newer = id(n);
                prop_assert!(q.state(newer) != MemoState::Queued || tries.used_up(newer));
            }
        }
    }
    Ok(())
}

proptest! {
    #[test]
    fn random_operations_keep_the_rules_and_the_card_rebuilds_the_queue(
        ops in prop::collection::vec(op(), 0..80)
    ) {
        let mut q = Queue::new();
        let mut tries = tries();
        let mut card = Card::default();
        for op in ops {
            match op {
                Op::Enqueue(n) => {
                    let before = q.state(id(n));
                    let line = q.enqueue(id(n), now());
                    let expected = matches!(
                        before,
                        MemoState::NotQueued | MemoState::NoSpeech | MemoState::Failed(_)
                    );
                    prop_assert_eq!(line.is_some(), expected);
                    if let Some(line) = line {
                        prop_assert_eq!(line.state(), StoredState::Queued);
                        card.lines.insert(n, line);
                    }
                }
                Op::Mark(n, to) => {
                    let before = q.state(id(n));
                    match q.mark(id(n), to, now(), "m") {
                        Ok(line) => {
                            prop_assert!(before.can_become(to));
                            prop_assert_eq!(q.state(id(n)), to);
                            // *Working* is never stored; every other result is.
                            prop_assert_eq!(line.is_none(), to == MemoState::Working);
                            if to == MemoState::Done {
                                card.transcripts.push(n);
                            }
                            if let Some(line) = line {
                                card.lines.insert(n, line);
                            }
                        }
                        Err(_) => prop_assert_eq!(q.state(id(n)), before),
                    }
                }
                Op::Remove(n) => {
                    q.remove(id(n));
                    card.lines.remove(&n);
                    card.transcripts.retain(|&t| t != n);
                }
                Op::Try(n) => use_up(&mut tries, id(n)),
                Op::ClearTries => tries.clear(),
            }
            check_invariants(&q, &tries)?;
        }
        let mut restarted = Queue::new();
        restarted.rebuild(card.entries());
        for n in 1..7 {
            let expected = match q.state(id(n)) {
                MemoState::Working => MemoState::Queued,
                other => other,
            };
            prop_assert_eq!(restarted.state(id(n)), expected, "memo {}", n);
        }
        prop_assert_eq!(restarted.working(), None);
    }
}

#[test]
fn the_states_are_every_marked_memo_in_id_order() {
    let mut q = queue_of(&[3, 1]);
    mark(&mut q, 3, MemoState::Working).expect("working");
    let states: Vec<_> = q.states().collect();
    assert_eq!(
        states,
        [(id(1), MemoState::Queued), (id(3), MemoState::Working)]
    );
    assert_eq!(Queue::new().states().count(), 0);
}

// --- set aside and the failed-session count ------

fn set_aside() -> MemoState {
    MemoState::SetAside(Reason::Transient(Class::Net(NetKind::Timeout)))
}

#[test]
fn a_queued_line_with_a_count_is_rebuilt_with_its_count() {
    let mut q = Queue::new();
    q.rebuild([
        entry(1, line(StoredState::queued(2)), false),
        entry(2, line(StoredState::Queued), false),
        entry(3, line(StoredState::queued(2)), true),
        entry(4, line(StoredState::SetAside(Reason::BadAnswer)), false),
    ]);
    let seen: Vec<(MemoState, u8)> = (1..=4).map(|n| (q.state(id(n)), q.fails(id(n)))).collect();
    assert_eq!(
        seen,
        [
            (MemoState::Queued, 2),
            (MemoState::Queued, 0),
            (MemoState::Done, 0),
            (MemoState::SetAside(Reason::BadAnswer), 0),
        ]
    );
    assert_eq!(entry(1, line(StoredState::queued(2)), false).fails(), 2);
    assert_eq!(entry(2, StateFile::Damaged, false).fails(), 0);
}

#[test]
fn a_count_is_written_with_the_queued_line_and_kept_through_a_try() {
    let mut q = queue_of(&[1]);
    q.set_fails(id(1), 2);
    assert_eq!(mark(&mut q, 1, MemoState::Working), Ok(None));
    assert_eq!(q.fails(id(1)), 2, "working keeps it");
    let back = mark(&mut q, 1, MemoState::Queued)
        .expect("an arrow")
        .expect("a line");
    assert_eq!(back.state(), StoredState::queued(2));
    assert_eq!(back.print(), "1|Q|1790000000|gpt-transcribe||f2");
    assert_eq!(q.fails(id(1)), 2);
}

#[test]
fn the_count_goes_when_the_memo_leaves_queued_for_good() {
    for to in [
        MemoState::Done,
        MemoState::NoSpeech,
        MemoState::Failed(Reason::TooLarge),
        set_aside(),
    ] {
        let mut q = queue_of(&[1]);
        q.set_fails(id(1), 2);
        assert_eq!(mark(&mut q, 1, MemoState::Working), Ok(None));
        let line = mark(&mut q, 1, to).expect("an arrow").expect("a line");
        assert_eq!(line.fails(), 0, "{to:?}");
        assert_eq!(q.fails(id(1)), 0, "{to:?}");
    }
}

#[test]
fn a_set_aside_memo_waits_for_a_hand_and_has_its_count_cleared() {
    let mut q = queue_of(&[1, 2]);
    q.set_fails(id(1), 2);
    assert_eq!(mark(&mut q, 1, MemoState::Working), Ok(None));
    let line = mark(&mut q, 1, set_aside())
        .expect("an arrow")
        .expect("a line");
    assert_eq!(line.print(), "1|S|1790000000|gpt-transcribe|net-timeout");
    assert_eq!(q.state(id(1)), set_aside());
    assert_eq!(
        q.next(&tries(), Millis::ZERO),
        Some(id(2)),
        "the queue goes on"
    );
    assert_eq!(q.counts().set_aside, 1);
    assert_eq!(q.counts().pending(), 1);
    assert!(q.workable());
    assert!(mark(&mut q, 2, MemoState::Working).is_ok());
    assert!(mark(&mut q, 2, MemoState::Done).is_ok());
    assert!(!q.workable(), "a set-aside memo is no work");
    assert_eq!(q.next(&tries(), Millis::ZERO), None);
    // RETRY: back in the queue with a clean count.
    let again = q.enqueue(id(1), now()).expect("the plain queued line");
    assert_eq!(again.state(), StoredState::Queued);
    assert_eq!(q.state(id(1)), MemoState::Queued);
    assert_eq!(q.fails(id(1)), 0);
}

#[test]
fn only_a_working_or_queued_memo_is_set_aside_and_a_count_is_only_kept_for_queued_or_working() {
    // a queued memo whose session ended while it waited for its retry
    let mut q = queue_of(&[1]);
    assert!(mark(&mut q, 1, set_aside()).is_ok());
    let mut q = Queue::new();
    q.rebuild([entry(1, line(StoredState::Failed(Reason::TooLarge)), false)]);
    assert!(matches!(
        mark(&mut q, 1, set_aside()),
        Err(MarkError::Illegal { .. })
    ));
    let mut q = Queue::new();
    q.rebuild([entry(1, line(StoredState::Failed(Reason::TooLarge)), false)]);
    q.set_fails(id(1), 2);
    assert_eq!(q.fails(id(1)), 0);
    q.set_fails(id(9), 2);
    assert_eq!(q.fails(id(9)), 0);
}

#[test]
fn a_rebuild_during_a_session_keeps_the_working_memos_count() {
    let mut q = queue_of(&[1]);
    q.set_fails(id(1), 2);
    assert_eq!(mark(&mut q, 1, MemoState::Working), Ok(None));
    q.set_fails(id(1), 3);
    q.rebuild([entry(1, line(StoredState::queued(2)), false)]);
    assert_eq!((q.working(), q.fails(id(1))), (Some(id(1)), 3));
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sync session machine: one test per row of the session's tables, the start conditions, the
//! cooldown, the failure classes and a property over random event streams.

use core::net::Ipv4Addr;

use proptest::prelude::*;

use crate::connect::ConnWork;
use crate::outlet::phase::OutletWork;
use crate::params::{P_TX_BAT_MIN, P_TX_JOIN_COOLDOWN, P_TX_MODEL, P_TX_RETRY_WAIT, P_TX_TRIES};
use crate::ports::TimeSyncError;
use crate::recording::RecordingId;
use crate::settings::{SettingsChange, Ssid};
use crate::time::{Millis, UnixSecs};
use crate::transcribe::answer::{Outcome, Problem, Transient};
use crate::transcribe::queue::Entry;
use crate::transcribe::session::{
    Conditions, EndReason, Glyph, GlyphState, Now, SkipReason, Station, Sync, SyncOutput as Out,
    TriggerKind, TxCmd, TxStore,
};
use crate::transcribe::state::{MemoState, Reason, StateFile, Stored, StoredState};
use crate::web::{JoinError, NetEvent};

const START: i64 = 1_790_000_000;

pub(super) fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("valid id")
}

pub(super) fn at(ms: u64) -> Now {
    Now {
        mono: Millis::new(ms),
        utc: Some(UnixSecs::new(
            START + i64::try_from(ms / 1000).expect("small"),
        )),
        synced: true,
    }
}

pub(super) fn conditions() -> Conditions {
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
        conn: ConnWork::default(),
    }
}

pub(super) fn joined() -> NetEvent {
    NetEvent::Joined {
        ip: Ipv4Addr::new(192, 168, 1, 20),
        ssid: Ssid::parse("Home").expect("ssid"),
    }
}

pub(super) fn text(t: &str) -> Outcome {
    Outcome::Text(t.to_string())
}

pub(super) fn transient() -> Outcome {
    Outcome::Transient(Transient::http(503, None))
}

pub(super) fn sync_with(ids: &[u32]) -> Sync {
    let mut s = Sync::new();
    for &n in ids {
        assert!(s.enqueue(id(n), &at(0)).is_some());
    }
    s
}

pub(super) fn upload(n: u32, part: u32) -> Out {
    Out::Tx(TxCmd::Upload { id: id(n), part })
}

pub(super) fn begin_and(out: Out) -> Vec<Out> {
    vec![Out::Tx(TxCmd::Begin), out]
}

/// A session that joined at 0 and sent memo `n` (the only one, or the newest).
pub(super) fn working(ids: &[u32]) -> Sync {
    let mut s = sync_with(ids);
    s.trigger(TriggerKind::AfterRecording, &conditions(), &at(0));
    s.net(&joined(), &at(1_000));
    s
}

pub(super) fn marks(out: &[Out]) -> Vec<(u32, MemoState)> {
    out.iter()
        .filter_map(|o| match o {
            Out::Store(TxStore::Mark(i, stored)) => {
                let state = match stored.state() {
                    StoredState::Queued | StoredState::Retry(_) => MemoState::Queued,
                    StoredState::NoSpeech => MemoState::NoSpeech,
                    StoredState::Failed(reason) => MemoState::Failed(reason),
                    StoredState::Done => MemoState::Done,
                    StoredState::SetAside(reason) => MemoState::SetAside(reason),
                };
                Some((i.number(), state))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn the_conditions_are_checked_in_their_fixed_order() {
    let table = [
        (
            Conditions {
                transcribe: false,
                key_set: false,
                ..conditions()
            },
            SkipReason::Off,
        ),
        (
            Conditions {
                key_set: false,
                problem: Some(Problem::NoCredit),
                ..conditions()
            },
            SkipReason::NoKey,
        ),
        (
            Conditions {
                problem: Some(Problem::KeyRejected),
                networks_saved: false,
                ..conditions()
            },
            SkipReason::ServiceProblem(Problem::KeyRejected),
        ),
        (
            Conditions {
                networks_saved: false,
                battery: Some(1),
                ..conditions()
            },
            SkipReason::NoNetwork,
        ),
        (
            Conditions {
                battery: Some(P_TX_BAT_MIN - 1),
                station: Station::Hotspot,
                ..conditions()
            },
            SkipReason::BatteryLow,
        ),
        (
            Conditions {
                saver: true,
                station: Station::Hotspot,
                ..conditions()
            },
            SkipReason::BatterySaver,
        ),
        (
            Conditions {
                station: Station::Hotspot,
                ..conditions()
            },
            SkipReason::Hotspot,
        ),
    ];
    for (c, reason) in table {
        let mut s = sync_with(&[1]);
        let out = s.trigger(TriggerKind::AfterRecording, &c, &at(0));
        assert_eq!(out, [Out::Skipped(reason)], "{c:?}");
        assert!(!s.is_running());
        assert_eq!(s.last_skip(), Some(reason));
    }
}

#[test]
fn an_empty_queue_is_nothing_to_do_and_a_missing_reading_does_not_stop_a_session() {
    let mut s = Sync::new();
    let out = s.trigger(TriggerKind::Wake, &conditions(), &at(0));
    assert_eq!(out, [Out::Skipped(SkipReason::NothingQueued)]);
    let mut s = sync_with(&[1]);
    let c = Conditions {
        battery: None,
        ..conditions()
    };
    assert_eq!(
        s.trigger(TriggerKind::Wake, &c, &at(0)),
        [Out::JoinHome],
        "no reading yet is the original rule"
    );
    let mut s = sync_with(&[1]);
    let c = Conditions {
        battery: Some(P_TX_BAT_MIN),
        ..conditions()
    };
    assert_eq!(s.trigger(TriggerKind::Wake, &c, &at(0)), [Out::JoinHome]);
}

#[test]
fn a_started_trigger_clears_the_reason_of_the_last_skip() {
    let mut s = sync_with(&[1]);
    let off = Conditions {
        transcribe: false,
        ..conditions()
    };
    s.trigger(TriggerKind::Wake, &off, &at(0));
    assert_eq!(s.last_skip(), Some(SkipReason::Off));
    s.trigger(TriggerKind::Wake, &conditions(), &at(0));
    assert_eq!(s.last_skip(), None);
}

#[test]
fn the_cooldown_holds_back_a_wake_and_a_recording_but_not_web_mode() {
    let until = UnixSecs::new(START + 900);
    for kind in [TriggerKind::Wake, TriggerKind::AfterRecording] {
        let mut s = sync_with(&[1]);
        s.set_cooldown(Some(until));
        assert_eq!(
            s.trigger(kind, &conditions(), &at(899_000)),
            [Out::Skipped(SkipReason::Cooldown)]
        );
        assert_eq!(
            s.trigger(kind, &conditions(), &at(900_000)),
            [Out::JoinHome],
            "the stamp itself has passed"
        );
    }
    let mut s = sync_with(&[1]);
    s.set_cooldown(Some(until));
    assert_eq!(
        s.trigger(TriggerKind::WebMode, &conditions(), &at(10_000)),
        [Out::JoinHome],
        "web mode has none"
    );
}

/// a recording and a wake do not start a session in battery saver; web mode's does, also with a
/// cooldown pending and while organising holds work.
#[test]
fn battery_saver_holds_back_a_recording_and_a_wake_but_not_web_mode() {
    let saving = Conditions {
        saver: true,
        ..conditions()
    };
    for kind in [TriggerKind::AfterRecording, TriggerKind::Wake] {
        let mut s = sync_with(&[1]);
        assert_eq!(
            s.trigger(kind, &saving, &at(0)),
            [Out::Skipped(SkipReason::BatterySaver)],
            "{kind:?}"
        );
        assert!(!s.is_running());
        assert_eq!(s.last_skip(), Some(SkipReason::BatterySaver));
        assert_eq!(
            s.trigger(kind, &conditions(), &at(1_000)),
            [Out::JoinHome],
            "{kind:?}: the saver off, the same memo starts"
        );
    }
    let mut s = sync_with(&[1]);
    assert_eq!(
        s.trigger(TriggerKind::WebMode, &saving, &at(0)),
        [Out::JoinHome],
        "web mode still works"
    );
    assert_eq!(s.last_skip(), None);
}

/// the reasons `SENDING ›` lists are the session's own conditions, in its order: the
/// first of them is what a recording or a wake is skipped for, and every one that fails is listed.
#[test]
fn the_stops_are_the_sessions_conditions_in_its_order() {
    for bits in 0..64u32 {
        let on = |bit: u32| bits & (1 << bit) != 0;
        let c = Conditions {
            transcribe: on(0),
            key_set: on(1),
            problem: on(2).then_some(Problem::NoCredit),
            networks_saved: on(3),
            battery: Some(if on(4) { P_TX_BAT_MIN - 1 } else { 80 }),
            saver: on(5),
            ..conditions()
        };
        let mut want = Vec::new();
        for (failed, reason) in [
            (!c.transcribe, SkipReason::Off),
            (!c.key_set, SkipReason::NoKey),
            (on(2), SkipReason::ServiceProblem(Problem::NoCredit)),
            (!c.networks_saved, SkipReason::NoNetwork),
            (on(4), SkipReason::BatteryLow),
            (c.saver, SkipReason::BatterySaver),
        ] {
            if failed {
                want.push(reason);
            }
        }
        let s = sync_with(&[1]);
        assert_eq!(s.stops(&c, &at(0)), want, "{bits:#08b}");
        let mut run = sync_with(&[1]);
        let out = run.trigger(TriggerKind::AfterRecording, &c, &at(0));
        match want.first() {
            Some(first) => assert_eq!(out, [Out::Skipped(*first)], "{bits:#08b}"),
            None => assert_eq!(out, [Out::JoinHome], "{bits:#08b}"),
        }
    }
}

#[test]
fn a_cooldown_is_the_last_stop_and_only_while_it_runs() {
    let mut s = sync_with(&[1]);
    let saving = Conditions {
        saver: true,
        ..conditions()
    };
    assert_eq!(s.stops(&conditions(), &at(0)), []);
    s.set_cooldown(Some(UnixSecs::new(START + 600)));
    assert_eq!(s.stops(&conditions(), &at(0)), [SkipReason::Cooldown]);
    assert_eq!(
        s.stops(&saving, &at(0)),
        [SkipReason::BatterySaver, SkipReason::Cooldown]
    );
    assert_eq!(s.stops(&conditions(), &at(599_000)), [SkipReason::Cooldown]);
    assert_eq!(
        s.stops(&conditions(), &at(600_000)),
        [],
        "ended at the stamp"
    );
}

#[test]
fn a_cooldown_cannot_be_compared_with_an_unset_clock_and_none_means_none() {
    let unset = Now {
        utc: None,
        synced: false,
        ..at(0)
    };
    let mut s = sync_with(&[1]);
    s.set_cooldown(Some(UnixSecs::new(START)));
    assert_eq!(
        s.trigger(TriggerKind::Wake, &conditions(), &unset),
        [Out::Skipped(SkipReason::Cooldown)]
    );
    let mut s = sync_with(&[1]);
    assert_eq!(
        s.trigger(TriggerKind::Wake, &conditions(), &unset),
        [Out::JoinHome],
        "no stamp: the session syncs the clock after the join"
    );
}

#[test]
fn idle_to_joining_when_the_station_is_down() {
    let mut s = sync_with(&[1]);
    assert_eq!(
        s.trigger(TriggerKind::AfterRecording, &conditions(), &at(0)),
        [Out::JoinHome]
    );
    assert!(s.is_running());
    assert_eq!(s.glyph(true, None).state, GlyphState::Working);
}

#[test]
fn idle_to_working_at_once_when_web_mode_holds_a_joined_station() {
    let mut s = sync_with(&[3, 8]);
    let c = Conditions {
        station: Station::Joined,
        ..conditions()
    };
    let out = s.trigger(TriggerKind::WebMode, &c, &at(0));
    assert_eq!(out, begin_and(upload(8, 0)), "newest first");
    assert_eq!(s.queue().state(id(8)), MemoState::Working);
    assert_eq!(s.sending(), Some(id(8)));
}

#[test]
fn a_clock_that_is_unset_or_not_synced_this_boot_is_synced_after_the_join() {
    let stale = [
        Now {
            utc: None,
            synced: false,
            ..at(0)
        },
        Now {
            synced: false,
            ..at(0)
        },
    ];
    for now in stale {
        let mut s = sync_with(&[1]);
        s.trigger(TriggerKind::AfterRecording, &conditions(), &now);
        assert_eq!(
            s.net(&joined(), &now),
            [Out::SyncClock],
            "a joined network with a stale clock syncs the clock"
        );
        let set = at(5_000);
        assert_eq!(
            s.net(&NetEvent::Sync(Ok(())), &set),
            begin_and(upload(1, 0))
        );
    }
}

#[test]
fn joining_to_working_with_a_synced_clock() {
    let mut s = sync_with(&[1]);
    s.trigger(TriggerKind::Wake, &conditions(), &at(0));
    assert_eq!(s.net(&joined(), &at(2_000)), begin_and(upload(1, 0)));
}

#[test]
fn a_failed_join_ends_the_session_and_sets_the_cooldown() {
    let mut s = sync_with(&[1]);
    s.trigger(TriggerKind::Wake, &conditions(), &at(0));
    let out = s.net(&NetEvent::JoinFailed(JoinError::Timeout), &at(15_000));
    let until = UnixSecs::new(START + 15 + i64::try_from(P_TX_JOIN_COOLDOWN.get() / 1000).unwrap());
    assert_eq!(
        out,
        [
            Out::SetCooldown(until),
            Out::ReleaseRadio,
            Out::Ended(EndReason::JoinFailed)
        ]
    );
    assert_eq!(s.cooldown_until(), Some(until));
    assert!(!s.is_running());
    assert_eq!(s.queue().state(id(1)), MemoState::Queued);
    assert_eq!(s.glyph(true, None).state, GlyphState::Waiting);
    assert_eq!(
        s.trigger(TriggerKind::Wake, &conditions(), &at(20_000)),
        [Out::Skipped(SkipReason::Cooldown)]
    );
}

#[test]
fn a_failed_join_with_an_unset_clock_sets_no_cooldown() {
    let unset = Now {
        utc: None,
        synced: false,
        ..at(0)
    };
    let mut s = sync_with(&[1]);
    s.trigger(TriggerKind::Wake, &conditions(), &unset);
    let out = s.net(&NetEvent::JoinFailed(JoinError::NotFound), &unset);
    assert_eq!(out, [Out::ReleaseRadio, Out::Ended(EndReason::JoinFailed)]);
    assert_eq!(s.cooldown_until(), None);
}

#[test]
fn a_clock_sync_error_with_the_clock_still_unset_ends_without_a_cooldown() {
    let unset = Now {
        utc: None,
        synced: false,
        ..at(0)
    };
    let mut s = sync_with(&[1]);
    s.trigger(TriggerKind::Wake, &conditions(), &unset);
    s.net(&joined(), &unset);
    let out = s.net(&NetEvent::Sync(Err(TimeSyncError::Ntp)), &unset);
    assert_eq!(out, [Out::ReleaseRadio, Out::Ended(EndReason::ClockUnset)]);
    assert_eq!(s.cooldown_until(), None, "the network was there");
}

#[test]
fn a_clock_sync_error_with_a_valid_clock_goes_on() {
    let stale = Now {
        synced: false,
        ..at(0)
    };
    let mut s = sync_with(&[1]);
    s.trigger(TriggerKind::Wake, &conditions(), &stale);
    s.net(&joined(), &stale);
    let out = s.net(&NetEvent::Sync(Err(TimeSyncError::Timeout)), &stale);
    assert_eq!(out, begin_and(upload(1, 0)));
}

#[test]
fn text_of_one_part_is_written_then_marked_done_then_the_next_memo_goes() {
    let mut s = working(&[1, 2]);
    assert_eq!(s.sending(), Some(id(2)));
    let out = s.answer(id(2), 0, 1, text("Hello."), &at(5_000));
    assert_eq!(
        out,
        [Out::Store(TxStore::WriteTranscript(id(2), "Hello.".into()))]
    );
    assert_eq!(s.queue().state(id(2)), MemoState::Working, "until written");
    let out = s.transcript_written(id(2), true, &at(5_100));
    assert_eq!(marks(&out), [(2, MemoState::Done)]);
    assert_eq!(out.last(), Some(&upload(1, 0)));
    let Out::Store(TxStore::Mark(_, line)) = &out[0] else {
        panic!("{out:?}");
    };
    assert_eq!(line.model(), P_TX_MODEL);
    assert_eq!(line.state(), StoredState::Done);
    assert_eq!(line.at(), Some(UnixSecs::new(START + 5)));
}

#[test]
fn the_parts_go_one_after_the_other_and_their_texts_are_joined_by_a_blank_line() {
    let mut s = working(&[1]);
    assert_eq!(
        s.answer(id(1), 0, 3, text("one"), &at(3_000)),
        [upload(1, 1)]
    );
    assert_eq!(
        s.answer(id(1), 1, 3, text("two"), &at(4_000)),
        [upload(1, 2)]
    );
    let out = s.answer(id(1), 2, 3, text("three"), &at(5_000));
    assert_eq!(
        out,
        [Out::Store(TxStore::WriteTranscript(
            id(1),
            "one\n\ntwo\n\nthree".into()
        ))]
    );
}

#[test]
fn the_last_memo_done_ends_the_session_with_the_thread_first_then_the_radio() {
    let mut s = working(&[1]);
    s.answer(id(1), 0, 1, text("x"), &at(3_000));
    let out = s.transcript_written(id(1), true, &at(3_100));
    assert_eq!(marks(&out), [(1, MemoState::Done)]);
    assert_eq!(out.last(), Some(&Out::Tx(TxCmd::End)));
    assert!(s.is_running(), "until the thread is gone");
    assert_eq!(
        s.tx_ended(&at(3_200)),
        [Out::ReleaseRadio, Out::Ended(EndReason::Empty)]
    );
    assert!(!s.is_running());
    assert_eq!(s.last_end(), Some(EndReason::Empty));
}

#[test]
fn no_speech_and_a_rejected_memo_are_marked_and_the_next_memo_goes() {
    let mut s = working(&[1, 2, 3]);
    let out = s.answer(id(3), 0, 1, Outcome::NoSpeech, &at(2_000));
    assert_eq!(marks(&out), [(3, MemoState::NoSpeech)]);
    assert_eq!(out.last(), Some(&upload(2, 0)));
    let reason = Reason::RejectedAudio;
    let out = s.answer(id(2), 0, 1, Outcome::MemoPermanent(reason), &at(3_000));
    assert_eq!(marks(&out), [(2, MemoState::Failed(reason))]);
    assert_eq!(out.last(), Some(&upload(1, 0)));
}

#[test]
fn a_failed_memo_does_not_hold_the_session_and_the_texts_of_its_parts_go_with_it() {
    // nothing else is due, so the session ends; the memo is tried again in the next one
    let mut s = working(&[2]);
    s.answer(id(2), 0, 3, text("part one"), &at(2_000));
    s.answer(id(2), 1, 3, text("part two"), &at(3_000));
    let out = s.answer(id(2), 2, 3, transient(), &at(4_000));
    assert_eq!(out, [Out::Tx(TxCmd::End)], "no state line, no wait kept");
    assert_eq!(s.queue().state(id(2)), MemoState::Queued);
    assert_eq!(s.next_deadline(), None, "no timer for a retry");
    let out = s.tx_ended(&at(4_100));
    assert_eq!(
        marks(&out).iter().filter(|(n, _)| *n == 2).count(),
        1,
        "the count is written once, at the end"
    );
    assert_eq!(out.last(), Some(&Out::Ended(EndReason::Empty)));
}

#[test]
fn a_memo_that_waits_is_tried_again_in_the_session_once_other_work_has_kept_it_past_the_wait() {
    // the finished parts' texts are kept for a retry in the same session
    let mut s = working(&[1, 2]);
    s.answer(id(2), 0, 3, text("part one"), &at(2_000));
    s.answer(id(2), 1, 3, text("part two"), &at(3_000));
    let out = s.answer(id(2), 2, 3, transient(), &at(4_000));
    assert_eq!(out, [upload(1, 0)], "memo 1 goes, memo 2 holds nothing");
    let after = 4_000 + P_TX_RETRY_WAIT.get() + 1_000;
    s.answer(id(1), 0, 1, text("one"), &at(after));
    let out = s.transcript_written(id(1), true, &at(after + 100));
    assert_eq!(out.last(), Some(&upload(2, 2)), "the third part again");
    let out = s.answer(id(2), 2, 3, text("part three"), &at(after + 1_000));
    assert_eq!(
        out,
        [Out::Store(TxStore::WriteTranscript(
            id(2),
            "part one\n\npart two\n\npart three".into()
        ))]
    );
}

#[test]
fn a_memo_that_waits_is_not_waited_for_when_the_other_work_ends_before_its_wait() {
    let mut s = working(&[1, 2]);
    s.answer(id(2), 0, 1, transient(), &at(2_000));
    s.answer(id(1), 0, 1, text("one"), &at(3_000));
    let out = s.transcript_written(id(1), true, &at(3_100));
    assert_eq!(
        out.last(),
        Some(&Out::Tx(TxCmd::End)),
        "nothing is due: the session ends"
    );
    assert_eq!(s.next_deadline(), None);
}

#[test]
fn a_retry_after_is_the_memos_wait_instead_of_the_fixed_pause() {
    let retry = || Outcome::Transient(Transient::http(429, Some(Millis::from_secs(90))));
    let mut s = working(&[1, 2]);
    s.answer(id(2), 0, 1, retry(), &at(1_000));
    let mut early = s.clone();
    early.answer(id(1), 0, 1, text("one"), &at(60_000));
    let out = early.transcript_written(id(1), true, &at(60_100));
    assert_eq!(out.last(), Some(&Out::Tx(TxCmd::End)), "90 s are not over");
    s.answer(id(1), 0, 1, text("one"), &at(92_000));
    let out = s.transcript_written(id(1), true, &at(92_100));
    assert_eq!(out.last(), Some(&upload(2, 0)), "over: it goes again");
}

#[test]
fn a_memo_that_failed_is_skipped_and_the_session_goes_on_with_the_next_one() {
    let mut s = working(&[1, 2]);
    let out = s.answer(id(2), 0, 1, transient(), &at(2_000));
    assert_eq!(out, [upload(1, 0)], "memo 2 waits: the next memo goes");
    let out = s.answer(id(1), 0, 1, Outcome::NoSpeech, &at(3_000));
    assert_eq!(marks(&out), [(1, MemoState::NoSpeech)]);
    assert_eq!(
        out.last(),
        Some(&Out::Tx(TxCmd::End)),
        "nothing is due: the session does not wait for memo 2"
    );
    assert_eq!(s.queue().state(id(2)), MemoState::Queued, "next session");
}

#[test]
fn the_tries_are_new_in_the_next_session() {
    let mut s = working(&[1]);
    let mut now = 2_000;
    for _ in 0..P_TX_TRIES {
        s.answer(id(1), 0, 1, transient(), &at(now));
        now += P_TX_RETRY_WAIT.get();
        s.deadline(&at(now));
    }
    s.tx_ended(&at(now));
    let c = Conditions {
        station: Station::Joined,
        ..conditions()
    };
    assert_eq!(
        s.trigger(TriggerKind::WebMode, &c, &at(now + 1_000)),
        begin_and(upload(1, 0))
    );
}

#[test]
fn a_service_problem_ends_the_session_keeps_the_memo_queued_and_asks_for_one_toast() {
    for problem in [Problem::KeyRejected, Problem::NoCredit] {
        let mut s = working(&[1, 2]);
        let out = s.answer(id(2), 0, 1, Outcome::ServiceProblem(problem), &at(2_000));
        assert_eq!(
            out,
            [
                Out::Persist(SettingsChange::TxProblem(Some(problem))),
                Out::Toast(problem),
                Out::Tx(TxCmd::End),
            ]
        );
        assert_eq!(
            s.queue().state(id(2)),
            MemoState::Queued,
            "a service problem keeps the memo queued"
        );
        assert_eq!(
            s.tx_ended(&at(2_100)),
            [
                Out::ReleaseRadio,
                Out::Ended(EndReason::ServiceProblem(problem))
            ]
        );
        assert_eq!(s.glyph(true, Some(problem)).state, GlyphState::Attention);
    }
}

#[test]
fn a_lost_radio_cancels_the_request_and_ends_the_session() {
    let mut s = working(&[1]);
    let out = s.net(&NetEvent::Stopped, &at(2_000));
    assert_eq!(out, [Out::Tx(TxCmd::Cancel(id(1))), Out::Tx(TxCmd::End)]);
    assert_eq!(s.queue().state(id(1)), MemoState::Queued);
    assert!(s.answer(id(1), 0, 1, text("late"), &at(2_100)).is_empty());
    assert_eq!(
        s.tx_ended(&at(2_200)),
        [Out::ReleaseRadio, Out::Ended(EndReason::NetDown)]
    );
}

#[test]
fn a_radio_that_stops_while_joining_or_waiting_ends_the_session_at_once() {
    let mut s = sync_with(&[1]);
    s.trigger(TriggerKind::Wake, &conditions(), &at(0));
    let out = s.net(&NetEvent::Stopped, &at(500));
    assert_eq!(out, [Out::ReleaseRadio, Out::Ended(EndReason::NetDown)]);
    assert_eq!(s.cooldown_until(), None);
}

#[test]
fn a_link_that_is_lost_leaves_the_request_to_fail_by_itself() {
    let mut s = working(&[1]);
    assert!(s.net(&NetEvent::Lost, &at(2_000)).is_empty());
    assert!(s.net(&NetEvent::Rejoined, &at(3_000)).is_empty());
    assert_eq!(s.sending(), Some(id(1)));
}

#[test]
fn a_low_battery_ends_the_session_after_the_current_memo() {
    let mut s = working(&[1, 2]);
    assert!(s.battery(P_TX_BAT_MIN).is_empty());
    assert!(
        s.battery(P_TX_BAT_MIN - 1).is_empty(),
        "the request goes on"
    );
    let out = s.answer(id(2), 0, 1, text("kept"), &at(2_000));
    assert_eq!(
        out,
        [Out::Store(TxStore::WriteTranscript(id(2), "kept".into()))],
        "its answer is still stored"
    );
    let out = s.transcript_written(id(2), true, &at(2_100));
    assert_eq!(marks(&out), [(2, MemoState::Done)]);
    assert_eq!(out.last(), Some(&Out::Tx(TxCmd::End)), "memo 1 waits");
    assert_eq!(
        s.tx_ended(&at(2_200)),
        [Out::ReleaseRadio, Out::Ended(EndReason::BatteryLow)]
    );
    assert_eq!(s.queue().state(id(1)), MemoState::Queued);
}

#[test]
fn a_low_battery_while_joining_ends_it_at_once() {
    let mut s = sync_with(&[1]);
    s.trigger(TriggerKind::Wake, &conditions(), &at(0));
    assert_eq!(
        s.battery(5),
        [Out::ReleaseRadio, Out::Ended(EndReason::BatteryLow)]
    );
}

#[test]
fn turning_transcribe_off_stores_the_answer_in_flight_and_sends_nothing_more() {
    let mut s = working(&[1, 2]);
    assert!(s.setting_off().is_empty());
    let out = s.answer(id(2), 0, 1, Outcome::NoSpeech, &at(2_000));
    assert_eq!(
        marks(&out),
        [(2, MemoState::NoSpeech)],
        "the answer in flight is stored as no speech"
    );
    assert_eq!(out.last(), Some(&Out::Tx(TxCmd::End)));
    s.tx_ended(&at(2_100));
    assert_eq!(s.last_end(), Some(EndReason::SettingOff));
    assert_eq!(s.queue().state(id(1)), MemoState::Queued, "stays queued");
}

#[test]
fn the_awake_limit_cancels_the_request_and_ends() {
    let mut s = working(&[1]);
    let out = s.awake_max(&at(2_000));
    assert_eq!(out, [Out::Tx(TxCmd::Cancel(id(1))), Out::Tx(TxCmd::End)]);
    assert_eq!(s.queue().state(id(1)), MemoState::Queued);
    s.tx_ended(&at(2_100));
    assert_eq!(s.last_end(), Some(EndReason::AwakeMax));
}

#[test]
fn the_awake_limit_while_a_transcript_is_written_lets_the_write_finish() {
    let mut s = working(&[1]);
    s.answer(id(1), 0, 1, text("x"), &at(2_000));
    assert!(s.awake_max(&at(2_100)).is_empty());
    let out = s.transcript_written(id(1), true, &at(2_200));
    assert_eq!(marks(&out), [(1, MemoState::Done)]);
    assert_eq!(out.last(), Some(&Out::Tx(TxCmd::End)));
}

#[test]
fn deleting_the_memo_that_is_sent_cancels_it_and_drops_its_answer() {
    let mut s = working(&[1, 2]);
    let out = s.deleted(id(2), &at(2_000));
    assert_eq!(out, [Out::Tx(TxCmd::Cancel(id(2)))]);
    assert_eq!(s.queue().state(id(2)), MemoState::NotQueued);
    let out = s.answer(id(2), 0, 1, text("never stored"), &at(2_100));
    assert_eq!(
        out,
        [upload(1, 0)],
        "the next memo goes, nothing is written"
    );
    assert!(marks(&out).is_empty());
}

#[test]
fn the_cancelled_event_also_moves_a_deleted_memos_session_on() {
    let mut s = working(&[1, 2]);
    s.deleted(id(2), &at(2_000));
    assert_eq!(s.cancelled(&at(2_050)), [upload(1, 0)]);
    assert!(s.cancelled(&at(2_060)).is_empty());
}

#[test]
fn deleting_the_memo_whose_transcript_is_written_drops_the_result() {
    let mut s = working(&[1, 2]);
    s.answer(id(2), 0, 1, text("x"), &at(2_000));
    assert!(s.deleted(id(2), &at(2_050)).is_empty());
    let out = s.transcript_written(id(2), true, &at(2_100));
    assert_eq!(out, [upload(1, 0)]);
}

#[test]
fn deleting_the_memo_that_waits_for_its_retry_changes_nothing_for_the_one_that_is_sent() {
    let mut s = working(&[1, 2]);
    s.answer(id(2), 0, 1, transient(), &at(2_000));
    assert_eq!(s.sending(), Some(id(1)));
    let out = s.deleted(id(2), &at(2_100));
    assert!(out.is_empty(), "no cancel, no failure written: {out:?}");
    s.answer(id(1), 0, 1, text("one"), &at(60_000));
    let out = s.transcript_written(id(1), true, &at(60_100));
    assert_eq!(out.last(), Some(&Out::Tx(TxCmd::End)), "memo 2 is gone");
}

#[test]
fn deleting_the_only_memo_in_flight_ends_the_session() {
    let mut s = working(&[1]);
    s.deleted(id(1), &at(2_000));
    let out = s.cancelled(&at(2_100));
    assert_eq!(out, [Out::Tx(TxCmd::End)]);
}

#[test]
fn deleting_a_memo_that_is_not_sent_changes_nothing_else() {
    let mut s = working(&[1, 2]);
    assert!(s.deleted(id(1), &at(2_000)).is_empty());
    assert_eq!(s.sending(), Some(id(2)));
    let mut idle = sync_with(&[1]);
    assert!(idle.deleted(id(1), &at(0)).is_empty());
    assert!(!idle.queue().workable());
}

#[test]
fn an_answer_for_another_memo_or_an_old_part_is_dropped() {
    let mut s = working(&[1, 2]);
    assert!(s.answer(id(1), 0, 1, text("x"), &at(2_000)).is_empty());
    s.answer(id(2), 0, 2, text("p0"), &at(2_100));
    assert!(s.answer(id(2), 0, 2, text("again"), &at(2_200)).is_empty());
    assert_eq!(s.sending(), Some(id(2)));
}

#[test]
fn a_transcript_that_could_not_be_written_counts_as_a_try_and_ends_the_session() {
    let mut s = working(&[1]);
    s.answer(id(1), 0, 1, text("x"), &at(2_000));
    let out = s.transcript_written(id(1), false, &at(2_100));
    assert_eq!(out, [Out::Tx(TxCmd::End)]);
    assert_eq!(s.queue().state(id(1)), MemoState::Queued);
    assert_eq!(s.next_deadline(), None);
}

#[test]
fn a_certificate_time_error_makes_the_next_session_sync_the_clock() {
    let mut s = working(&[1]);
    s.cert_time_error();
    s.answer(id(1), 0, 1, transient(), &at(2_000));
    s.tx_ended(&at(2_100));
    s.setting_off();
    s.tx_ended(&at(2_100));
    let mut s2 = s.clone();
    s2.trigger(TriggerKind::Wake, &conditions(), &at(10_000));
    assert_eq!(
        s2.net(&joined(), &at(11_000)),
        [Out::SyncClock],
        "even though the clock reads as synced"
    );
    assert_eq!(
        s2.net(&NetEvent::Sync(Ok(())), &at(12_000)),
        begin_and(upload(1, 0))
    );
    s2.tx_ended(&at(13_000));
    s2.trigger(TriggerKind::Wake, &conditions(), &at(20_000));
    assert_eq!(
        s2.net(&joined(), &at(21_000)),
        begin_and(upload(1, 0)),
        "the fault was cleared by the sync"
    );
}

#[test]
fn a_trigger_during_a_session_joins_it_and_during_its_end_waits() {
    let mut s = working(&[1]);
    s.enqueue(id(5), &at(2_000));
    assert!(s
        .trigger(TriggerKind::AfterRecording, &conditions(), &at(2_000))
        .is_empty());
    assert_eq!(s.last_skip(), None);
    s.answer(id(1), 0, 1, Outcome::NoSpeech, &at(3_000));
    assert_eq!(
        s.sending(),
        Some(id(5)),
        "the new memo went next, newest first"
    );
    s.answer(id(5), 0, 1, Outcome::NoSpeech, &at(4_000));
    assert_eq!(
        s.trigger(TriggerKind::AfterRecording, &conditions(), &at(4_001)),
        [Out::Skipped(SkipReason::Ending)]
    );
}

#[test]
fn the_glyph_has_four_states() {
    let mut s = Sync::new();
    let glyph = |s: &Sync, on, problem| s.glyph(on, problem);
    assert_eq!(
        glyph(&s, true, None),
        Glyph {
            state: GlyphState::Absent,
            count: 0
        }
    );
    s.enqueue(id(1), &at(0));
    s.enqueue(id(2), &at(0));
    assert_eq!(
        glyph(&s, true, None),
        Glyph {
            state: GlyphState::Waiting,
            count: 2
        }
    );
    let hidden = |state| Glyph { state, count: 0 };
    assert_eq!(
        glyph(&s, false, None),
        hidden(GlyphState::Absent),
        "no count where nothing is drawn"
    );
    assert_eq!(
        glyph(&s, true, Some(Problem::NoCredit)),
        hidden(GlyphState::Attention),
        "attention has no count either"
    );
    s.trigger(TriggerKind::Wake, &conditions(), &at(0));
    assert_eq!(
        glyph(&s, true, None),
        Glyph {
            state: GlyphState::Working,
            count: 2
        }
    );
    let mut idle = Sync::new();
    assert_eq!(
        glyph(&idle, true, Some(Problem::KeyRejected)).state,
        GlyphState::Attention,
        "also with nothing queued"
    );
    idle.rebuild([Entry {
        id: id(9),
        state_file: StateFile::Present(Stored::new(
            StoredState::Failed(Reason::TooLarge),
            None,
            "",
        )),
        has_transcript: false,
    }]);
    assert_eq!(
        glyph(&idle, true, None).state,
        GlyphState::Absent,
        "failed does not light it"
    );
}

#[test]
fn a_thread_that_vanishes_puts_the_memo_back_and_ends() {
    let mut s = working(&[1]);
    let out = s.tx_ended(&at(2_000));
    assert_eq!(out, [Out::ReleaseRadio, Out::Ended(EndReason::TxLost)]);
    assert_eq!(s.queue().state(id(1)), MemoState::Queued);
    assert!(!s.is_running());
}

#[test]
fn a_rebuild_during_a_session_keeps_the_memo_in_flight() {
    let mut s = working(&[1, 2]);
    s.rebuild([
        Entry {
            id: id(1),
            state_file: StateFile::Present(Stored::new(StoredState::Queued, None, "")),
            has_transcript: false,
        },
        Entry {
            id: id(2),
            state_file: StateFile::Present(Stored::new(StoredState::Queued, None, "")),
            has_transcript: false,
        },
    ]);
    assert_eq!(s.queue().state(id(2)), MemoState::Working);
    assert_eq!(s.sending(), Some(id(2)));
}

#[test]
fn nothing_sends_with_transcribe_off_even_with_a_running_machine_idle() {
    let mut s = sync_with(&[1]);
    let off = Conditions {
        transcribe: false,
        ..conditions()
    };
    for kind in [
        TriggerKind::AfterRecording,
        TriggerKind::Wake,
        TriggerKind::WebMode,
    ] {
        assert_eq!(
            s.trigger(kind, &off, &at(0)),
            [Out::Skipped(SkipReason::Off)],
            "transcribe off skips the session"
        );
    }
}

#[derive(Debug, Clone)]
enum Step {
    Trigger(u8),
    Joined,
    JoinFailed,
    ClockOk,
    ClockErr,
    Stopped,
    Lost,
    Answer(u8),
    Written(bool),
    TxEnded,
    Cancelled,
    Delete(u8),
    Enqueue(u8),
    Battery(u8),
    Off,
    Awake,
    Deadline,
    Wait(u16),
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    prop::collection::vec(
        prop_oneof![
            (0u8..3).prop_map(Step::Trigger),
            Just(Step::Joined),
            Just(Step::JoinFailed),
            Just(Step::ClockOk),
            Just(Step::ClockErr),
            Just(Step::Stopped),
            Just(Step::Lost),
            (0u8..8).prop_map(Step::Answer),
            any::<bool>().prop_map(Step::Written),
            Just(Step::TxEnded),
            Just(Step::Cancelled),
            (1u8..5).prop_map(Step::Delete),
            (1u8..5).prop_map(Step::Enqueue),
            (0u8..40).prop_map(Step::Battery),
            Just(Step::Off),
            Just(Step::Awake),
            Just(Step::Deadline),
            (1u16..2000).prop_map(Step::Wait),
        ],
        0..80,
    )
}

fn outcome_of(k: u8) -> Outcome {
    match k {
        0..=2 => text("t"),
        3 => Outcome::NoSpeech,
        4 => transient(),
        5 => Outcome::MemoPermanent(Reason::RejectedAudio),
        6 => Outcome::ServiceProblem(Problem::KeyRejected),
        _ => Outcome::ServiceProblem(Problem::NoCredit),
    }
}

proptest! {
    /// Whatever the events, one memo at a time is *working*, a session that is over has none,
    /// every `Upload` is for the memo that is then *working*, and a session ends once.
    #[test]
    fn random_events_keep_the_session_consistent(steps in steps()) {
        let mut s = sync_with(&[1, 2, 3]);
        let mut now = 0u64;
        for step in steps {
            let a = at(now);
            let was_running = s.is_running();
            let out = match step {
                Step::Trigger(k) => {
                    let kind = [TriggerKind::AfterRecording, TriggerKind::Wake, TriggerKind::WebMode][usize::from(k)];
                    let c = Conditions { station: if k == 2 { Station::Joined } else { Station::Down }, ..conditions() };
                    s.trigger(kind, &c, &a)
                }
                Step::Joined => s.net(&joined(), &a),
                Step::JoinFailed => s.net(&NetEvent::JoinFailed(JoinError::Failed), &a),
                Step::ClockOk => s.net(&NetEvent::Sync(Ok(())), &a),
                Step::ClockErr => s.net(&NetEvent::Sync(Err(TimeSyncError::Ntp)), &a),
                Step::Stopped => s.net(&NetEvent::Stopped, &a),
                Step::Lost => s.net(&NetEvent::Lost, &a),
                Step::Answer(k) => match s.sending() {
                    Some(i) => s.answer(i, 0, 1, outcome_of(k), &a),
                    None => Vec::new(),
                },
                Step::Written(ok) => match s.sending() {
                    Some(i) => s.transcript_written(i, ok, &a),
                    None => Vec::new(),
                },
                Step::TxEnded => s.tx_ended(&a),
                Step::Cancelled => s.cancelled(&a),
                Step::Delete(n) => s.deleted(id(u32::from(n)), &a),
                Step::Enqueue(n) => {
                    let _ = s.enqueue(id(u32::from(n)), &a);
                    Vec::new()
                }
                Step::Battery(p) => s.battery(p),
                Step::Off => s.setting_off(),
                Step::Awake => s.awake_max(&a),
                Step::Deadline => s.deadline(&a),
                Step::Wait(ms) => {
                    now += u64::from(ms) * 100;
                    Vec::new()
                }
            };
            let counts = s.counts();
            prop_assert!(counts.working <= 1);
            for o in &out {
                match o {
                    Out::Tx(TxCmd::Upload { id: i, .. }) => {
                        prop_assert_eq!(s.queue().state(*i), MemoState::Working);
                    }
                    Out::Ended(_) => prop_assert!(was_running, "ended without a session"),
                    _ => {}
                }
            }
            let ended = out.iter().filter(|o| matches!(o, Out::Ended(_))).count();
            prop_assert!(ended <= 1);
            if !s.is_running() {
                prop_assert_eq!(counts.working, 0);
                prop_assert_eq!(s.next_deadline(), None);
            }
        }
    }
}

#[test]
fn the_status_remembers_the_last_transcript_and_the_last_failure() {
    use crate::transcribe::answer::Class;
    use crate::transcribe::session::{FailureClass, LastFailure};
    let mut s = working(&[1, 2]);
    assert_eq!((s.last_done(), s.last_failure()), (None, None));

    s.answer(id(2), 0, 1, transient(), &at(5_000));
    assert_eq!(
        s.last_failure(),
        Some(LastFailure {
            class: FailureClass::Retry(Class::http(503)),
            at: Some(UnixSecs::new(START + 5)),
        })
    );
    assert_eq!(s.last_done(), None, "a failure is not a success");

    // memo 1 goes while memo 2 waits
    s.answer(
        id(1),
        0,
        1,
        Outcome::MemoPermanent(Reason::RejectedAudio),
        &at(6_000),
    );
    assert_eq!(
        s.last_failure(),
        Some(LastFailure {
            class: FailureClass::Memo(Reason::RejectedAudio),
            at: Some(UnixSecs::new(START + 6)),
        })
    );
    assert_eq!(s.last_done(), None);

    // memo 2 was not due: the session ended, the next one sends it
    s.tx_ended(&at(6_100));
    s.trigger(TriggerKind::AfterRecording, &conditions(), &at(30_000));
    s.net(&joined(), &at(31_000));
    s.answer(id(2), 0, 1, text("Hello."), &at(40_000));
    s.transcript_written(id(2), true, &at(40_100));
    assert_eq!(s.last_done(), Some(UnixSecs::new(START + 40)));
    assert_eq!(
        s.last_failure().map(|f| f.class),
        Some(FailureClass::Memo(Reason::RejectedAudio)),
        "the failure stays until a newer one"
    );
}

#[test]
fn a_service_problem_is_the_last_failure_and_a_clock_never_set_has_no_time() {
    use crate::transcribe::session::FailureClass;
    let mut s = working(&[1]);
    let unset = Now {
        utc: None,
        ..at(5_000)
    };
    s.answer(
        id(1),
        0,
        1,
        Outcome::ServiceProblem(Problem::NoCredit),
        &unset,
    );
    let failure = s.last_failure().expect("a failure");
    assert_eq!(failure.class, FailureClass::Service(Problem::NoCredit));
    assert_eq!(failure.at, None);
}

// --- organising shares the session --------------

fn organising_only() -> Conditions {
    Conditions {
        organise: true,
        ..conditions()
    }
}

/// A session with nothing to transcribe that organising holds: joined, clock good, `Organising`.
fn held() -> Sync {
    let mut s = Sync::new();
    s.hold(true, &at(0));
    assert_eq!(
        s.trigger(TriggerKind::AfterRecording, &organising_only(), &at(0)),
        [Out::JoinHome]
    );
    assert_eq!(s.net(&joined(), &at(1_000)), [], "joined: nothing to send");
    assert!(s.is_organising() && s.is_running() && s.is_online());
    s
}

#[test]
fn organise_work_alone_is_work_for_a_session() {
    let mut s = Sync::new();
    assert_eq!(
        s.trigger(TriggerKind::Wake, &conditions(), &at(0)),
        [Out::Skipped(SkipReason::NothingQueued)]
    );
    assert_eq!(
        s.trigger(TriggerKind::Wake, &organising_only(), &at(0)),
        [Out::JoinHome],
        "the work condition counts the organise queue"
    );
}

#[test]
fn the_other_conditions_still_apply_to_organise_work() {
    let mut s = Sync::new();
    for (c, reason) in [
        (
            Conditions {
                key_set: false,
                ..organising_only()
            },
            SkipReason::NoKey,
        ),
        (
            Conditions {
                transcribe: false,
                ..organising_only()
            },
            SkipReason::Off,
        ),
        (
            Conditions {
                problem: Some(Problem::NoCredit),
                ..organising_only()
            },
            SkipReason::ServiceProblem(Problem::NoCredit),
        ),
        (
            Conditions {
                battery: Some(P_TX_BAT_MIN - 1),
                ..organising_only()
            },
            SkipReason::BatteryLow,
        ),
    ] {
        assert_eq!(
            s.trigger(TriggerKind::Wake, &c, &at(0)),
            [Out::Skipped(reason)]
        );
    }
}

#[test]
fn a_session_with_no_transcription_work_waits_while_organising_holds_it() {
    let mut s = held();
    assert_eq!(s.glyph(true, None).state, GlyphState::Working);
    assert_eq!(
        s.net(&NetEvent::Lost, &at(2_000)),
        [],
        "a lost link alone ends nothing"
    );
    let out = s.hold(false, &at(3_000));
    assert_eq!(
        out,
        [Out::ReleaseRadio, Out::Ended(EndReason::Empty)],
        "the hold let go: the session ends"
    );
    assert!(!s.is_running());
}

#[test]
fn a_transcript_that_ends_the_queue_goes_to_organising_not_to_the_end() {
    let mut s = working(&[1]);
    s.hold(true, &at(1_100));
    s.answer(id(1), 0, 1, text("hello"), &at(2_000));
    let out = s.transcript_written(id(1), true, &at(2_100));
    assert_eq!(marks(&out), [(1, MemoState::Done)]);
    assert!(
        !out.contains(&Out::Tx(TxCmd::End)),
        "only when neither queue has work left"
    );
    assert!(s.is_organising());
    let out = s.hold(false, &at(9_000));
    assert_eq!(out, [Out::Tx(TxCmd::End)], "then the thread stops");
    assert_eq!(
        s.tx_ended(&at(9_100)),
        [Out::ReleaseRadio, Out::Ended(EndReason::Empty)]
    );
}

#[test]
fn a_memo_queued_for_transcription_resumes_an_organising_session() {
    let mut s = held();
    assert!(s.enqueue(id(4), &at(2_000)).is_some());
    let out = s.trigger(TriggerKind::WebMode, &conditions(), &at(2_000));
    assert_eq!(out, begin_and(upload(4, 0)));
    assert!(!s.is_organising());
}

#[test]
fn the_awake_limit_and_the_other_ends_cover_organising() {
    let mut s = held();
    assert_eq!(
        s.awake_max(&at(5_000)),
        [Out::ReleaseRadio, Out::Ended(EndReason::AwakeMax)]
    );
    let mut s = held();
    assert_eq!(
        s.net(&NetEvent::Stopped, &at(5_000)),
        [Out::ReleaseRadio, Out::Ended(EndReason::NetDown)]
    );
    let mut s = held();
    assert_eq!(
        s.battery(P_TX_BAT_MIN - 1),
        [Out::ReleaseRadio, Out::Ended(EndReason::BatteryLow)]
    );
    let mut s = held();
    assert_eq!(
        s.setting_off(),
        [Out::ReleaseRadio, Out::Ended(EndReason::SettingOff)]
    );
}

#[test]
fn a_service_problem_found_by_organising_persists_toasts_and_ends_the_session() {
    let mut s = held();
    let out = s.org_problem(Problem::KeyRejected, &at(5_000));
    assert_eq!(
        out,
        [
            Out::Persist(SettingsChange::TxProblem(Some(Problem::KeyRejected))),
            Out::Toast(Problem::KeyRejected),
            Out::ReleaseRadio,
            Out::Ended(EndReason::ServiceProblem(Problem::KeyRejected)),
        ],
        "both queues pause like after a transcription's"
    );
    assert_eq!(
        s.last_failure().map(|f| f.class),
        Some(crate::transcribe::session::FailureClass::Service(
            Problem::KeyRejected
        ))
    );
}

#[test]
fn a_service_problem_from_organising_cancels_the_upload_in_flight_and_queues_it_again() {
    let mut s = working(&[2]);
    let out = s.org_problem(Problem::NoCredit, &at(5_000));
    assert_eq!(s.queue().state(id(2)), MemoState::Queued);
    assert!(out.contains(&Out::Tx(TxCmd::Cancel(id(2)))));
    assert!(out.contains(&Out::Tx(TxCmd::End)));
}

#[test]
fn the_hold_is_ignored_while_nothing_waits_for_it() {
    let mut s = Sync::new();
    assert_eq!(s.hold(true, &at(0)), []);
    assert_eq!(s.hold(false, &at(0)), []);
    assert!(!s.is_running());
}

// --- The audio seconds of a done memo -------------------------

fn done_line(out: &[Out]) -> Stored {
    out.iter()
        .find_map(|o| match o {
            Out::Store(TxStore::Mark(_, stored)) if stored.state() == StoredState::Done => {
                Some(stored.clone())
            }
            _ => None,
        })
        .expect("a done line")
}

#[test]
fn the_done_line_keeps_the_seconds_of_every_part_and_marks_an_estimate() {
    use crate::usage::{Audio, Usage};
    let mut s = working(&[1]);
    s.counted(id(1), &Usage::transcribed(600));
    s.answer(id(1), 0, 2, text("one"), &at(3_000));
    s.counted(id(1), &Usage::transcribed(95));
    s.answer(id(1), 1, 2, text("two"), &at(4_000));
    let out = s.transcript_written(id(1), true, &at(4_100));
    assert_eq!(
        done_line(&out).audio(),
        Some(Audio {
            secs: 695,
            estimated: false
        })
    );

    // one estimated part marks the whole figure
    let mut s = working(&[1]);
    s.counted(id(1), &Usage::transcribed(600));
    s.answer(id(1), 0, 2, text("one"), &at(3_000));
    s.counted(id(1), &Usage::transcribed_est(95));
    s.answer(id(1), 1, 2, text("two"), &at(4_000));
    let out = s.transcript_written(id(1), true, &at(4_100));
    assert_eq!(
        done_line(&out).print(),
        format!("2|D|{}|{P_TX_MODEL}||695e", START + 4)
    );
}

#[test]
fn a_done_memo_without_a_counted_request_stays_a_version_one_line() {
    let mut s = working(&[1]);
    s.answer(id(1), 0, 1, text("x"), &at(3_000));
    let out = s.transcript_written(id(1), true, &at(3_100));
    assert_eq!(done_line(&out).audio(), None);
    assert!(done_line(&out).print().starts_with("1|D|"));
}

#[test]
fn what_another_memo_cost_is_not_added_and_the_next_memo_starts_from_zero() {
    use crate::usage::{Audio, Usage};
    let mut s = working(&[1, 2]);
    // memo 2 is the newest and goes first
    s.counted(id(1), &Usage::transcribed(999));
    s.counted(id(2), &Usage::transcribed(30));
    s.answer(id(2), 0, 1, text("two"), &at(3_000));
    let out = s.transcript_written(id(2), true, &at(3_100));
    assert_eq!(
        done_line(&out).audio(),
        Some(Audio {
            secs: 30,
            estimated: false
        })
    );
    s.counted(id(1), &Usage::transcribed(12));
    s.answer(id(1), 0, 1, text("one"), &at(4_000));
    let out = s.transcript_written(id(1), true, &at(4_100));
    assert_eq!(
        done_line(&out).audio(),
        Some(Audio {
            secs: 12,
            estimated: false
        })
    );
}

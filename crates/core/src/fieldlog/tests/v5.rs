// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Field log v5 (feature `fieldlog`): the golden lines of an attempt (tx and org, the
//! failed ones too), a refused commit, a thread that ended under a session and the queue line;
//! the alarm, off and date lines and the hint counts of the upload line; the
//! poll line and the timer wake's keys.

use super::*;
use crate::app::{OrgEvent, OrgReply, TxEvent};
use crate::fieldlog::{
    skip_word, standby_keys, AlarmEv, Drops, Note, PollReading, QueueEv, StandbyFacts, Step,
    JOIN_FAILED,
};
use crate::organise::answer::check::{DateKind, DateRes};
use crate::organise::answer::OrgOutcome;
use crate::organise::rounds::{OrgCmd, Wire};
use crate::transcribe::answer::{NetKind, Outcome, Problem, Transient};
use crate::transcribe::session::{HintKinds, Hints, SkipReason, TxCmd};
use crate::usage::Usage;

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("a valid number")
}

fn lines_of(block: &str, kind: &str) -> Vec<String> {
    let needle = format!(",k={kind},");
    block
        .lines()
        .filter(|l| l.contains(&needle))
        // the content switch's field ends a line (`v5_content`)
        .map(|l| l.split(",ttl=\"").next().unwrap_or(l).to_string())
        .collect()
}

fn upload(s: &mut Session, now: u64, memo: u32) {
    s.effect(
        at(now),
        &Effect::Tx(TxCmd::Upload {
            id: id(memo),
            part: 0,
        }),
    );
}

fn answer(s: &mut Session, now: u64, memo: u32, outcome: Outcome) {
    s.event(
        at(now),
        &Event::Tx(TxEvent::Answer {
            id: id(memo),
            part: 0,
            parts: 1,
            outcome,
            usage: Usage::default(),
        }),
    );
}

fn send(s: &mut Session, now: u64, memo: u32, round: u8, bytes: usize) {
    s.effect(
        at(now),
        &Effect::Org(OrgCmd::Send {
            job: id(memo),
            round,
            wire: Wire::Round1,
            body: vec![0; bytes],
        }),
    );
}

#[test]
fn every_tx_attempt_is_a_line_the_failed_ones_too() {
    let mut s = session(WakeReason::ButtonA, start());
    let fails = Note::Fails {
        step: Step::Tx,
        memo: 7,
        fs: 2,
    };
    upload(&mut s, 1_000, 7);
    s.notes(at(1_000), &[fails]);
    answer(
        &mut s,
        2_200,
        7,
        Outcome::Transient(Transient::net(NetKind::Timeout)),
    );
    upload(&mut s, 3_000, 7);
    s.notes(at(3_000), &[fails]);
    answer(
        &mut s,
        3_400,
        7,
        Outcome::Transient(Transient::http(503, None)),
    );
    upload(&mut s, 5_000, 7);
    answer(&mut s, 7_500, 7, Outcome::Text("hello there".to_string()));
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(
        lines_of(&block, "tx"),
        [
            "E,boot=4,up=2295,k=tx,m=7,r=1,cl=transient,st=0,nk=timeout,rc=timed-out,ms=1200,tx=na,rx=na,n=1,fs=2,hp=0,hv=0,hj=0,ha=0",
            "E,boot=4,up=3495,k=tx,m=7,r=1,cl=transient,st=503,nk=na,rc=answered,ms=400,tx=na,rx=na,n=2,fs=2,hp=0,hv=0,hj=0,ha=0",
            "E,boot=4,up=7595,k=tx,m=7,r=1,cl=text,st=na,nk=na,rc=na,ms=2500,tx=na,rx=11,n=3,fs=na,hp=0,hv=0,hj=0,ha=0",
        ]
    );
}

#[test]
fn an_org_attempt_has_its_round_and_the_bytes_it_sent() {
    let mut s = session(WakeReason::ButtonA, start());
    send(&mut s, 1_000, 9, 2, 1_480);
    s.event(
        at(1_900),
        &Event::Org(OrgEvent::Answer {
            job: id(9),
            round: 2,
            reply: Box::new(OrgReply::Round1(OrgOutcome::Transient(Transient::net(
                NetKind::Dns,
            )))),
            usage: Usage::default(),
        }),
    );
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(
        lines_of(&block, "org"),
        ["E,boot=4,up=1995,k=org,m=9,r=2,cl=transient,st=0,nk=dns,rc=unreached,ms=900,tx=1480,rx=na,n=1,fs=na"]
    );
}

#[test]
fn an_answer_cut_at_the_output_limit_is_an_attempt_line_of_class_incomplete() {
    let mut s = session(WakeReason::ButtonA, start());
    send(&mut s, 1_000, 9, 1, 19_000);
    s.event(
        at(22_000),
        &Event::Org(OrgEvent::Answer {
            job: id(9),
            round: 1,
            reply: Box::new(OrgReply::Round1(OrgOutcome::Incomplete)),
            usage: Usage::default(),
        }),
    );
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(
        lines_of(&block, "org"),
        ["E,boot=4,up=22095,k=org,m=9,r=1,cl=incomplete,st=na,nk=na,rc=na,ms=21000,tx=19000,rx=na,n=1,fs=na"]
    );
}

#[test]
fn a_refused_commit_is_an_org_line_and_a_queue_change_is_a_q_line() {
    let mut s = session(WakeReason::ButtonA, start());
    s.notes(
        at(500),
        &[
            Note::Queue {
                step: Step::Org,
                memo: 9,
                ev: QueueEv::Taken,
            },
            Note::CommitFailed { memo: 9 },
            Note::Queue {
                step: Step::Tx,
                memo: 4,
                ev: QueueEv::Skipped,
            },
        ],
    );
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(
        lines_of(&block, "q"),
        [
            "E,boot=4,up=595,k=q,s=org,m=9,ev=taken",
            "E,boot=4,up=595,k=q,s=tx,m=4,ev=skipped",
        ]
    );
    assert_eq!(
        lines_of(&block, "org"),
        ["E,boot=4,up=595,k=org,m=9,cl=commit,n=0"]
    );
}

#[test]
fn a_thread_that_ends_under_a_session_is_a_line_and_an_ordered_end_is_not() {
    let mut s = session(WakeReason::ButtonA, start());
    upload(&mut s, 1_000, 7);
    s.event(at(1_500), &Event::Tx(TxEvent::Ended));
    s.effect(at(2_000), &Effect::Org(OrgCmd::End));
    s.event(at(2_100), &Event::Org(OrgEvent::Ended));
    s.event(at(2_200), &Event::Org(OrgEvent::Ended));
    s.effect(at(3_000), &Effect::Tx(TxCmd::End));
    s.event(at(3_100), &Event::Tx(TxEvent::Ended));
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(
        lines_of(&block, "tx"),
        ["E,boot=4,up=1595,k=tx,m=7,cl=ended,n=0"]
    );
    assert_eq!(
        lines_of(&block, "org"),
        ["E,boot=4,up=2295,k=org,m=na,cl=ended,n=0"]
    );
}

#[test]
fn the_words_of_the_queue_line_are_fixed() {
    let all = [
        (QueueEv::Queued, "queued"),
        (QueueEv::Taken, "taken"),
        (QueueEv::Skipped, "skipped"),
        (QueueEv::SetAside, "aside"),
        (QueueEv::Back, "back"),
        (QueueEv::Done, "done"),
        (QueueEv::Failed, "failed"),
    ];
    for (ev, word) in all {
        assert_eq!(ev.word(), word);
    }
    assert_eq!((Step::Tx.word(), Step::Org.word()), ("tx", "org"));
}

#[test]
fn the_tx_queue_logs_its_changes() {
    use crate::transcribe::queue::Queue;
    use crate::transcribe::state::MemoState;
    let mut queue = Queue::new();
    queue.enqueue(id(3), None);
    queue.mark(id(3), MemoState::Working, None, "").unwrap();
    queue.mark(id(3), MemoState::Queued, None, "").unwrap();
    queue.mark(id(3), MemoState::Working, None, "").unwrap();
    queue.mark(id(3), MemoState::Done, None, "m").unwrap();
    let words: Vec<_> = queue.take_log().iter().map(|(_, e)| e.word()).collect();
    assert_eq!(words, ["queued", "taken", "skipped", "taken", "done"]);
    assert!(queue.take_log().is_empty(), "taken once");
}

#[test]
fn the_org_queue_logs_its_changes() {
    use crate::organise::queue::{OrgKind, OrgQueue, OrgState};
    let mut queue = OrgQueue::new();
    queue.enqueue(id(5), OrgKind::Memo);
    queue.mark(id(5), OrgState::Working).unwrap();
    queue.mark(id(5), OrgState::Queued).unwrap();
    queue.mark(id(5), OrgState::Working).unwrap();
    queue.mark(id(5), OrgState::Organised).unwrap();
    let words: Vec<_> = queue.take_log().iter().map(|(_, e)| e.word()).collect();
    assert_eq!(words, ["queued", "taken", "skipped", "taken", "done"]);
}

#[test]
fn a_set_aside_memo_put_back_by_hand_logs_back_in_both_queues() {
    use crate::organise::answer::OrgReason;
    use crate::organise::queue::{OrgKind, OrgQueue, OrgState};
    use crate::transcribe::answer::Class;
    use crate::transcribe::queue::Queue;
    use crate::transcribe::state::{MemoState, Reason};
    let mut tx = Queue::new();
    tx.enqueue(id(3), None);
    tx.mark(id(3), MemoState::Working, None, "").unwrap();
    let aside = MemoState::SetAside(Reason::Transient(Class::Net(NetKind::Timeout)));
    tx.mark(id(3), aside, None, "").unwrap();
    tx.enqueue(id(3), None);
    let words: Vec<_> = tx.take_log().iter().map(|(_, e)| e.word()).collect();
    assert_eq!(
        words,
        ["queued", "taken", "aside", "back"],
        "the lifecycle words"
    );
    let mut org = OrgQueue::new();
    org.enqueue(id(5), OrgKind::Memo);
    org.mark(id(5), OrgState::Working).unwrap();
    let aside = OrgState::SetAside(OrgReason::Transient(Class::Net(NetKind::Timeout)));
    org.mark(id(5), aside).unwrap();
    org.enqueue(id(5), OrgKind::Memo);
    let words: Vec<_> = org.take_log().iter().map(|(_, e)| e.word()).collect();
    assert_eq!(
        words,
        ["queued", "taken", "aside", "back"],
        "the lifecycle words"
    );
}

/// A line of the size a `k=poll` line has (heap, the threads' stacks, battery, clock: 150 bytes).
const POLL: &str = "heap=104512,lg=69632,min=41500,s_app=4200,s_ui=5100,s_store=6000,s_net=2500,\
                    s_tx=6800,s_org=6500,mv=3950,mhz=80";

fn poll_hour(s: &mut Session, every_ms: u64, lines: u64, flush: bool) -> (String, u32) {
    let mut handed = String::new();
    let mut blocks = 0;
    for i in 0..lines {
        let field = s.field_mut().expect("a field log");
        field.line(95 + i * every_ms, "poll", POLL);
        if let Some(block) = flush.then(|| field.take_flush()).flatten() {
            handed.push_str(block.text());
            blocks += 1;
        }
    }
    (handed, blocks)
}

/// Fills the buffer to its line cap with short lines, nothing handed on.
fn fill(s: &mut Session) {
    let field = s.field_mut().expect("a field log");
    for i in 0..LINES_MAX as u64 {
        field.line(i, "fill", "a=1");
    }
}

#[test]
fn a_web_hour_of_polls_at_five_seconds_loses_nothing() {
    let mut s = session(WakeReason::ButtonA, start());
    let (mut text, blocks) = poll_hour(&mut s, 5_000, 720, true);
    let (tail, block) = tail_of(&mut s, &Probes::default());
    text.push_str(&block);
    let polls = lines_of(&text, "poll");
    assert_eq!(polls.len(), 720);
    assert!(
        polls
            .windows(2)
            .all(|w| w[0] < w[1] || w[0].len() != w[1].len()),
        "in order"
    );
    assert_eq!(tail.get("drop"), None, "{tail}");
    assert_eq!(tail.get("flush"), Some(blocks.to_string().as_str()));
    assert!(
        blocks >= 5,
        "the hour went through the store in {blocks} blocks"
    );
    assert_eq!(tail.get("fl_ev"), Some("720"), "the lines kept in all");
    assert_eq!(tail.get("fl_drop"), Some("0"));
}

#[test]
fn the_flushed_blocks_are_whole_lines_and_the_session_block_follows() {
    let mut s = session(WakeReason::ButtonA, start());
    let field = s.field_mut().expect("a field log");
    field.line(1, "poll", POLL);
    assert!(
        field.take_flush().is_none(),
        "one line is not worth a write"
    );
    let (handed, blocks) = poll_hour(&mut s, 1, 400, true);
    assert!(blocks >= 1);
    assert!(handed.ends_with('\n') && handed.lines().all(|l| l.starts_with("E,boot=4,up=")));
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert!(block.starts_with("S,boot=4,"), "{block}");
    assert_eq!(handed.lines().count() + lines_of(&block, "poll").len(), 401);
}

#[test]
fn a_full_buffer_counts_what_it_dropped_by_kind() {
    let mut s = session(WakeReason::ButtonA, start());
    fill(&mut s);
    poll_hour(&mut s, 5, 7, false);
    let (tail, _) = tail_of(&mut s, &Probes::default());
    assert_eq!(tail.get("drop"), Some("poll:7"));
    assert_eq!(tail.get("flush"), Some("0"));
}

#[test]
fn the_records_beyond_the_table_are_counted_with_the_buffers_drops() {
    use crate::fieldlog::keep_record;
    let mut records = Vec::new();
    let mut dropped = Drops::default();
    let sync = || Record::ClockSync {
        offset_ms: None,
        up_ms: 1,
    };
    let tx = || Record::Tx {
        bytes: 1,
        ms: 1,
        class: "ok",
        #[cfg(feature = "fieldlog-content")]
        err: None,
        up_ms: 1,
    };
    for i in 0..crate::params::K_FLD_RECORDS + 5 {
        keep_record(
            &mut records,
            &mut dropped,
            crate::params::K_FLD_RECORDS,
            if i % 5 == 4 { tx() } else { sync() },
        );
    }
    assert_eq!(records.len(), crate::params::K_FLD_RECORDS);
    assert_eq!(dropped.text(), "sync:4;tx:1");
    let mut s = session(WakeReason::ButtonA, start());
    fill(&mut s);
    poll_hour(&mut s, 5, 2, false);
    let probes = Probes {
        records_dropped: dropped,
        ..Probes::default()
    };
    let (tail, _) = tail_of(&mut s, &probes);
    assert_eq!(tail.get("drop"), Some("poll:2;sync:4;tx:1"));
}

#[test]
fn an_alarm_is_planned_fired_or_missed_with_the_moment_it_is_about() {
    let mut s = session(WakeReason::Alarm, start());
    let utc = |secs| Some(UnixSecs::new(secs));
    s.notes(
        at(100),
        &[
            Note::Alarm {
                ev: AlarmEv::Planned,
                plan: utc(1_792_003_600),
                at: utc(1_792_000_000),
            },
            Note::Alarm {
                ev: AlarmEv::Planned,
                plan: None,
                at: None,
            },
            Note::Alarm {
                ev: AlarmEv::Fired,
                plan: utc(1_792_000_060),
                at: utc(1_792_000_061),
            },
            Note::Alarm {
                ev: AlarmEv::Missed,
                plan: utc(1_791_900_000),
                at: utc(1_792_000_061),
            },
        ],
    );
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(
        lines_of(&block, "alm"),
        [
            "E,boot=4,up=195,k=alm,ev=planned,for=1792003600,at=1792000000",
            "E,boot=4,up=195,k=alm,ev=planned,for=none,at=na",
            "E,boot=4,up=195,k=alm,ev=fired,for=1792000060,at=1792000061",
            "E,boot=4,up=195,k=alm,ev=missed,for=1791900000,at=1792000061",
        ]
    );
}

#[test]
fn every_reason_for_staying_offline_has_its_word() {
    let all = [
        (SkipReason::Off, "off"),
        (SkipReason::NoKey, "nokey"),
        (SkipReason::ServiceProblem(Problem::NoCredit), "problem"),
        (SkipReason::NoNetwork, "nonet"),
        (SkipReason::BatteryLow, "battery"),
        (SkipReason::BatterySaver, "saver"),
        (SkipReason::NothingQueued, "nothing"),
        (SkipReason::Cooldown, "cooldown"),
        (SkipReason::Hotspot, "hotspot"),
        (SkipReason::Ending, "ending"),
    ];
    let mut s = session(WakeReason::ButtonA, start());
    let notes: Vec<Note> = all
        .iter()
        .map(|(reason, _)| Note::Off {
            why: skip_word(*reason),
        })
        .chain([Note::Off { why: JOIN_FAILED }])
        .collect();
    s.notes(at(100), &notes);
    let (_, block) = tail_of(&mut s, &Probes::default());
    let words: Vec<&str> = all.iter().map(|(_, w)| *w).chain(["join"]).collect();
    let lines: Vec<String> = words
        .iter()
        .map(|w| format!("E,boot=4,up=195,k=off,why={w}"))
        .collect();
    assert_eq!(lines_of(&block, "off"), lines);
}

#[test]
fn a_date_resolution_has_its_kind_and_the_days_from_the_recording() {
    let mut s = session(WakeReason::ButtonA, start());
    let res = |kind, off| Note::Date {
        memo: 7,
        res: DateRes {
            kind,
            off,
            shifted: false,
            asked: false,
        },
    };
    s.notes(
        at(100),
        &[
            res(DateKind::Explicit, Some(12)),
            res(DateKind::Relative, Some(1)),
            res(DateKind::Time, Some(0)),
            res(DateKind::Dropped, None),
            Note::Date {
                memo: 7,
                res: DateRes {
                    kind: DateKind::Tomorrow,
                    off: Some(0),
                    shifted: true,
                    asked: true,
                },
            },
            Note::Date {
                memo: 7,
                res: DateRes {
                    kind: DateKind::DayAfter,
                    off: Some(2),
                    shifted: false,
                    asked: false,
                },
            },
        ],
    );
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(
        lines_of(&block, "date"),
        [
            "E,boot=4,up=195,k=date,m=7,kind=explicit,off=12",
            "E,boot=4,up=195,k=date,m=7,kind=rel,off=1",
            "E,boot=4,up=195,k=date,m=7,kind=time,off=0",
            "E,boot=4,up=195,k=date,m=7,kind=dropped,off=na",
            "E,boot=4,up=195,k=date,m=7,kind=tomorrow,off=0,sh=1,q=1",
            "E,boot=4,up=195,k=date,m=7,kind=day_after,off=2",
        ]
    );
}

#[test]
fn a_tx_attempt_counts_the_hints_the_thread_held_when_it_was_sent() {
    let mut s = session(WakeReason::ButtonA, start());
    s.effect(at(500), &Effect::Tx(TxCmd::Begin));
    s.effect(
        at(600),
        &Effect::Tx(TxCmd::Hints(Hints(
            [
                "microNOTA",
                "Nota",
                "Vikunja",
                "Home",
                "Work",
                "Nota project",
            ]
            .map(String::from)
            .to_vec(),
            HintKinds {
                product: 2,
                vocab: 1,
                projects: 2,
                aliases: 1,
            },
        ))),
    );
    upload(&mut s, 1_000, 7);
    s.effect(
        at(1_100),
        &Effect::Tx(TxCmd::Hints(Hints(
            ["microNOTA", "Nota", "Home"].map(String::from).to_vec(),
            HintKinds {
                product: 2,
                vocab: 0,
                projects: 1,
                aliases: 0,
            },
        ))),
    );
    answer(&mut s, 2_000, 7, Outcome::Text("x".to_string()));
    s.effect(at(3_000), &Effect::Tx(TxCmd::Begin));
    upload(&mut s, 3_500, 8);
    answer(&mut s, 4_000, 8, Outcome::Text("y".to_string()));
    let (_, block) = tail_of(&mut s, &Probes::default());
    let tx = lines_of(&block, "tx");
    assert_eq!(tx.len(), 2, "{tx:?}");
    assert!(tx[0].ends_with(",n=1,fs=na,hp=2,hv=1,hj=2,ha=1"), "{tx:?}");
    assert!(
        tx[1].ends_with(",n=2,fs=na,hp=0,hv=0,hj=0,ha=0"),
        "a new thread has none: {tx:?}"
    );
}

fn reading() -> PollReading {
    PollReading {
        heap: HeapReading {
            free: 91_000,
            largest: 48_000,
            min: 70_000,
        },
        stacks: vec![(Thread::App, 1_500), (Thread::Ui, 2_048)],
        mv: Some(3_912),
        mhz: Some(80),
        us: None,
    }
}

#[test]
fn a_poll_line_has_the_heap_the_stacks_the_battery_and_the_clock() {
    let mut s = session(WakeReason::ButtonA, start());
    s.poll(5_100, &reading());
    s.poll(
        10_100,
        &PollReading {
            mv: None,
            mhz: None,
            stacks: vec![],
            ..reading()
        },
    );
    let (tail, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(
        lines_of(&block, "poll"),
        [
            "E,boot=4,up=5100,k=poll,free=91000,largest=48000,min=70000,mv=3912,mhz=80,st=app:1500/ui:2048",
            "E,boot=4,up=10100,k=poll,free=91000,largest=48000,min=70000,mv=na,mhz=na,st=na",
        ]
    );
    assert_eq!(tail.get("poll_n"), Some("2"));
}

#[test]
fn a_poll_line_ends_with_the_cost_of_its_reading_when_it_was_measured() {
    let mut s = session(WakeReason::ButtonA, start());
    s.poll(
        5_100,
        &PollReading {
            us: Some(1_840),
            ..reading()
        },
    );
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(
        lines_of(&block, "poll"),
        ["E,boot=4,up=5100,k=poll,free=91000,largest=48000,min=70000,mv=3912,mhz=80,st=app:1500/ui:2048,us=1840"]
    );
}

#[test]
fn an_hour_of_polls_at_the_awake_period_loses_nothing() {
    let mut s = session(WakeReason::ButtonA, start());
    let polls = 3_600_000 / crate::params::P_FLD_POLL_AWAKE.get();
    let mut flushed = 0;
    for i in 1..=polls {
        s.poll(i * crate::params::P_FLD_POLL_AWAKE.get(), &reading());
        if let Some(block) = s.field_mut().and_then(|f| f.take_flush()) {
            flushed += block.text().lines().count();
        }
    }
    let (tail, block) = tail_of(&mut s, &Probes::default());
    let kept = flushed + lines_of(&block, "poll").len();
    assert_eq!(kept as u64, polls);
    assert_eq!(tail.get("poll_n"), Some(polls.to_string().as_str()));
    assert_eq!(tail.get("drop"), None, "{tail:?}");
}

fn facts(alarm: Option<i64>, next: Option<i64>, utc: i64) -> StandbyFacts {
    StandbyFacts {
        drift_ms: Some(-1_250),
        alarm: alarm.map(UnixSecs::new),
        next: next.map(UnixSecs::new),
        utc: Some(UnixSecs::new(utc)),
    }
}

fn keys(f: &StandbyFacts) -> String {
    standby_keys(f)
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(",")
}

#[test]
fn a_timer_wake_line_has_the_drift_and_the_alarm() {
    assert_eq!(
        keys(&facts(None, None, 1_000)),
        "drift=-1250,alm=0,for=none"
    );
    assert_eq!(
        keys(&facts(Some(5_000), Some(5_000), 1_000)),
        "drift=-1250,alm=1,for=5000"
    );
    let f = StandbyFacts {
        drift_ms: None,
        ..facts(None, None, 1_000)
    };
    assert_eq!(keys(&f), "drift=na,alm=0,for=none");
}

#[test]
fn a_reminder_passed_without_an_alarm_wake_is_uncovered() {
    // not yet due, due a moment ago (the alarm may be on its way), a minute and more past
    assert!(!facts(Some(5_000), Some(5_000), 4_999).uncovered());
    assert!(!facts(Some(5_000), Some(5_000), 5_060).uncovered());
    assert!(facts(Some(5_000), Some(5_000), 5_061).uncovered());
    assert!(keys(&facts(None, Some(5_000), 9_000)).ends_with(",uncov=1"));
    // no pending reminder, or the clock not set: never
    assert!(!facts(None, None, 9_000).uncovered());
    let unset = StandbyFacts {
        utc: None,
        ..facts(None, Some(5_000), 0)
    };
    assert!(!unset.uncovered());
    assert!(!keys(&facts(Some(9_000), Some(9_000), 8_000)).contains("uncov"));
}

fn conn_wire(
    slot: crate::connect::Slot,
    op: crate::connect::WireOp,
    status: Option<u16>,
    bytes: u64,
    ms: u64,
    class: crate::connect::conv::Class,
    heap: Option<u32>,
) -> Event {
    use crate::connect::Kind;
    Event::Tx(TxEvent::Conn(crate::connect::phase::ConnReply::Wire(
        crate::connect::Wire {
            slot,
            kind: Kind::CalDav,
            op,
            status,
            items: if op == crate::connect::WireOp::Read {
                6
            } else {
                0
            },
            bytes,
            took: Millis::new(ms),
            class,
            heap,
        },
    )))
}

/// A turn's requests, time, bytes, items and TLS heap are one `k=conn` line written at its close; a turn
/// with no request writes none; the two rows keep their own sums.
#[test]
fn a_connector_turn_is_one_line_with_its_sums() {
    use crate::connect::conv::Class;
    use crate::connect::phase::ConnReply;
    use crate::connect::{Slot, WireOp};
    let mut s = session(WakeReason::ButtonA, start());
    let rd = |s: &mut Session, now, slot, bytes, ms, class, heap| {
        s.event(
            at(now),
            &conn_wire(slot, WireOp::Read, Some(207), bytes, ms, class, heap),
        );
    };
    rd(
        &mut s,
        1_000,
        Slot::Cal,
        30_000,
        1_100,
        Class::Ok,
        Some(41_000),
    );
    rd(&mut s, 1_500, Slot::Task, 500, 300, Class::Ok, None);
    rd(
        &mut s,
        2_100,
        Slot::Cal,
        18_211,
        900,
        Class::TRY_AGAIN,
        None,
    );
    s.event(
        at(2_200),
        &Event::Tx(TxEvent::Conn(ConnReply::Closed(Slot::Cal))),
    );
    s.event(
        at(2_300),
        &Event::Tx(TxEvent::Conn(ConnReply::Closed(Slot::Task))),
    );
    s.event(
        at(2_400),
        &Event::Tx(TxEvent::Conn(ConnReply::Closed(Slot::Task))),
    );
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(
        lines_of(&block, "conn"),
        [
            "E,boot=4,up=2295,k=conn,s=1,kd=caldav,rq=2,fl=1,ms=2000,b=48211,n=12,tls=41000",
            "E,boot=4,up=2395,k=conn,s=2,kd=caldav,rq=1,fl=0,ms=300,b=500,n=6,tls=na",
        ]
    );
}

/// A session's `Begin` drops the sums of a turn that was never closed (a capture cut it).
#[test]
fn a_turn_cut_by_a_capture_does_not_leak_into_the_next_session() {
    use crate::connect::conv::Class;
    use crate::connect::phase::ConnReply;
    use crate::connect::{Slot, WireOp};
    let mut s = session(WakeReason::ButtonA, start());
    s.event(
        at(1_000),
        &conn_wire(Slot::Cal, WireOp::Read, Some(200), 10, 10, Class::Ok, None),
    );
    s.effect(at(1_500), &Effect::Tx(TxCmd::Begin));
    s.event(
        at(2_000),
        &Event::Tx(TxEvent::Conn(ConnReply::Closed(Slot::Cal))),
    );
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert!(lines_of(&block, "conn").is_empty(), "{block}");
}

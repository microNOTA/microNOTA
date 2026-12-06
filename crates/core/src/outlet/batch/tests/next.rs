// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `next`: what goes in one request.

use crate::outlet::batch::{next, Plan, GAP_BYTES};
use crate::outlet::index::{Index, Item, FILL_MAX};
use crate::outlet::line::{Fact, Head, Kind, Src};
use crate::outlet::state::{Epoch, OutletState};
use crate::params::P_OUT_BATCH;
use crate::time::UnixSecs;

const EVENTS: u32 = P_OUT_BATCH.events;
const BYTES: u64 = P_OUT_BATCH.bytes.get();

struct Line {
    kind: Kind,
    memo: Option<u32>,
    jseq: u64,
    len: u64,
    size: u32,
}

fn task(jseq: u64) -> Line {
    Line {
        kind: Kind::TaskChanged,
        memo: None,
        jseq,
        len: 100,
        size: 0,
    }
}

impl Line {
    fn len(mut self, len: u64) -> Line {
        self.len = len;
        self
    }

    fn size(mut self, size: u32) -> Line {
        self.size = size;
        self
    }
}

fn kind(kind: Kind, memo: Option<u32>) -> Line {
    Line {
        kind,
        memo,
        jseq: 0,
        len: 100,
        size: 0,
    }
}

/// Lines numbered from 1 in the order given.
fn index(lines: &[Line]) -> Index {
    let mut index = Index::new();
    let mut offset = 0;
    for (at, line) in lines.iter().enumerate() {
        let src = match (line.jseq, line.memo) {
            (0, Some(memo)) => Src::Memo(memo, Fact::Recorded),
            (0, None) => Src::None,
            (j, _) => Src::Journal(j),
        };
        let head = Head {
            n: at as u32 + 1,
            src,
            kind: line.kind,
            at: UnixSecs::new(1_000 + at as i64),
            memo: line.memo,
            size: line.size,
        };
        index.push(Item::new(&head, offset, line.len).expect("an item"));
        offset += line.len;
    }
    index
}

fn state() -> OutletState {
    OutletState::new(Epoch(0x3f9a_1c22), 0, 0)
}

fn with_gap() -> OutletState {
    let mut state = state();
    state.add_gap(3, UnixSecs::new(10), UnixSecs::new(20));
    state
}

fn ns(plan: &Plan) -> Vec<u32> {
    plan.ns()
}

fn tasks(count: u32) -> Vec<Line> {
    (1..=count).map(|j| task(u64::from(j))).collect()
}

#[test]
fn nothing_waiting_is_an_empty_last_plan() {
    let plan = next(&Index::new(), &state());
    assert!(plan.is_empty() && plan.is_last() && plan.events() == 0);
}

#[test]
fn twenty_events_fit_and_the_twenty_first_waits() {
    let plan = next(&index(&tasks(EVENTS)), &state());
    assert_eq!((plan.lines.len(), plan.more), (EVENTS as usize, false));
    let plan = next(&index(&tasks(EVENTS + 1)), &state());
    assert_eq!((plan.lines.len(), plan.more), (EVENTS as usize, true));
    assert_eq!(ns(&plan), (1..=EVENTS).collect::<Vec<_>>());
}

#[test]
fn the_gap_is_one_of_the_twenty_and_comes_first() {
    let plan = next(&index(&tasks(EVENTS)), &with_gap());
    assert!(plan.gap);
    assert_eq!((plan.lines.len(), plan.events(), plan.more), (19, 20, true));
    let plan = next(&index(&tasks(EVENTS - 1)), &with_gap());
    assert_eq!(
        (plan.lines.len(), plan.events(), plan.more),
        (19, 20, false)
    );
}

#[test]
fn a_gap_alone_is_a_plan() {
    let plan = next(&Index::new(), &with_gap());
    assert!(plan.gap && plan.lines.is_empty() && !plan.is_empty() && plan.is_last());
}

#[test]
fn sixty_four_kib_fit_and_one_more_byte_waits() {
    let half = BYTES / 2;
    let fits = [task(1).len(half), task(2).len(half)];
    assert_eq!(next(&index(&fits), &state()).lines.len(), 2);
    let over = [task(1).len(half), task(2).len(half + 1)];
    let plan = next(&index(&over), &state());
    assert_eq!((ns(&plan), plan.more), (vec![1], true));
}

#[test]
fn the_gap_counts_for_its_bytes() {
    let room = BYTES - GAP_BYTES;
    let fits = [task(1).len(room)];
    let plan = next(&index(&fits), &with_gap());
    assert_eq!((plan.gap, ns(&plan), plan.more), (true, vec![1], false));
    let over = [task(1).len(room + 1)];
    let plan = next(&index(&over), &with_gap());
    assert_eq!((plan.gap, ns(&plan), plan.more), (true, vec![], true));
}

#[test]
fn a_transcript_counts_at_its_escaped_size() {
    // 512-byte steps: 31 KiB each, so two fit in 64 KiB with their lines, a third does not.
    let big = |j| task(j).len(100).size(31 * 1024);
    let plan = next(&index(&[big(1), big(2), big(3)]), &state());
    assert_eq!((ns(&plan), plan.more), (vec![1, 2], true));
    // The same lines without the transcript all fit.
    let lines = [task(1).len(100), task(2).len(100), task(3).len(100)];
    assert_eq!(next(&index(&lines), &state()).lines.len(), 3);
    // An audio entry's size is the recording, not a transcript.
    let audio = kind(Kind::Audio, Some(7)).size(5_000_000);
    assert_eq!(index(&[audio]).items()[0].fill(), 0);
}

#[test]
fn a_fill_is_rounded_up_and_saturates_above_a_batch() {
    let fill = |size| index(&[task(1).size(size)]).items()[0].fill();
    assert_eq!(
        (fill(0), fill(1), fill(512), fill(513)),
        (0, 512, 512, 1024)
    );
    assert_eq!(fill(u32::MAX), FILL_MAX);
}

#[test]
fn a_journal_record_is_never_split() {
    // Three records of eight events: two fit (16), the third (24) waits whole.
    let mut lines = Vec::new();
    for record in 1..=3 {
        lines.extend((0..8).map(|_| task(record)));
    }
    let plan = next(&index(&lines), &state());
    assert_eq!((plan.lines.len(), plan.more), (16, true));
    assert_eq!(plan.lines.last().map(Item::jseq), Some(2));
    // Records of 11 and 11: the second does not fit after the first.
    let mut lines: Vec<Line> = (0..11).map(|_| task(1)).collect();
    lines.extend((0..11).map(|_| task(2)));
    let plan = next(&index(&lines), &state());
    assert_eq!((plan.lines.len(), plan.more), (11, true));
}

#[test]
fn memo_facts_are_each_their_own_record() {
    let lines: Vec<Line> = (1..=25)
        .map(|m| kind(Kind::MemoRecorded, Some(m)))
        .collect();
    let plan = next(&index(&lines), &state());
    assert_eq!((plan.lines.len(), plan.more), (20, true));
}

#[test]
fn a_record_larger_than_a_batch_goes_alone() {
    let mut lines: Vec<Line> = (0..25).map(|_| task(1)).collect();
    lines.push(task(2));
    let plan = next(&index(&lines), &state());
    assert_eq!((plan.lines.len(), plan.more), (25, true));
    // With a gap owed it waits for the next request: the gap goes alone.
    let plan = next(&index(&lines), &with_gap());
    assert_eq!((plan.gap, plan.lines.len(), plan.more), (true, 0, true));
}

#[test]
fn one_large_line_goes_alone_and_nothing_jumps_ahead_of_it() {
    let lines = [task(1).len(10), task(2).len(BYTES + 1), task(3).len(10)];
    let plan = next(&index(&lines), &state());
    assert_eq!((ns(&plan), plan.more), (vec![1], true));
    let rest = index(&lines[1..]);
    let plan = next(&rest, &state());
    assert_eq!((plan.lines.len(), plan.more), (1, true));
    assert_eq!(plan.lines[0].len(), BYTES + 1);
}

#[test]
fn the_command_results_come_first_whatever_their_number() {
    let lines = [
        task(1),
        task(2),
        kind(Kind::CommandResult, None),
        task(3),
        kind(Kind::CommandResult, None),
    ];
    let plan = next(&index(&lines), &with_gap());
    assert!(plan.gap);
    assert_eq!(ns(&plan), vec![3, 5, 1, 2, 4]);
}

#[test]
fn priority_lines_that_do_not_fit_keep_the_events_behind_them() {
    let results = |n| kind(Kind::CommandResult, None).len(n);
    let lines = [task(1), results(BYTES / 2), results(BYTES / 2 + 1)];
    let plan = next(&index(&lines), &state());
    assert_eq!((ns(&plan), plan.more), (vec![2], true));
}

#[test]
fn audio_entries_are_not_events() {
    let lines = [
        kind(Kind::MemoRecorded, Some(7)),
        kind(Kind::Audio, Some(7)),
        task(4),
    ];
    let plan = next(&index(&lines), &state());
    assert_eq!((ns(&plan), plan.more), (vec![1, 3], false));
    let only = next(&index(&lines[1..2]), &state());
    assert!(only.is_empty());
}

#[test]
fn a_withdrawn_memos_lines_are_never_in_a_plan_but_its_deletion_is() {
    let lines = [
        kind(Kind::MemoRecorded, Some(7)),
        kind(Kind::MemoTranscribed, Some(7)),
        kind(Kind::MemoRecorded, Some(8)),
        kind(Kind::MemoDeleted, Some(7)),
        kind(Kind::Audio, Some(7)),
        task(4),
    ];
    let mut state = state();
    state.withdraw(7);
    let plan = next(&index(&lines), &state);
    assert_eq!(ns(&plan), vec![3, 4, 6]);
}

#[test]
fn the_order_is_kept_across_requests() {
    let mut lines = Vec::new();
    for record in 1..=10 {
        lines.extend((0..(record % 4 + 1)).map(|_| task(record)));
    }
    lines.extend((1..=15).map(|m| kind(Kind::MemoRecorded, Some(m))));
    let total = lines.len() as u32;
    let mut index = index(&lines);
    let state = state();
    let mut sent: Vec<u32> = Vec::new();
    let mut requests = 0;
    loop {
        let plan = next(&index, &state);
        if plan.is_empty() {
            break;
        }
        requests += 1;
        assert!(plan.lines.len() <= EVENTS as usize);
        let done = ns(&plan);
        let last = plan.is_last();
        sent.extend(&done);
        index.remove(|i| done.contains(&i.n()));
        assert_eq!(last, index.is_empty(), "only the last plan leaves nothing");
    }
    assert_eq!(sent, (1..=total).collect::<Vec<_>>());
    assert!(requests >= 2 && requests <= total as usize / 10 + 1);
}

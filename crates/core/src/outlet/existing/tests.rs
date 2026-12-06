// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The rules of **Send existing data**: the event a memo gets, the counts, the
//! audio box and the slices.

use super::*;
use crate::params::P_OUT_AUDIO_MAX;
use crate::recording::{PCM_BYTES_PER_SEC, WAV_HEADER_LEN};

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("a number")
}

fn meta(n: u32, secs: u64) -> Meta {
    Meta::new(id(n), WAV_HEADER_LEN + secs * PCM_BYTES_PER_SEC, None).expect("a recording")
}

#[test]
fn a_memo_gets_its_furthest_event() {
    assert_eq!(memo_kind(true, true), EventKind::MemoOrganised);
    assert_eq!(memo_kind(true, false), EventKind::MemoOrganised);
    assert_eq!(memo_kind(false, true), EventKind::MemoTranscribed);
    assert_eq!(memo_kind(false, false), EventKind::MemoRecorded);
}

#[test]
fn the_counts_follow_the_kinds_that_are_on() {
    let memos = [(true, true), (true, false), (false, true), (false, false)];
    let all = Counts::tally(Switches::ALL, memos, 3, 2);
    assert_eq!(
        all,
        Counts {
            organised: 2,
            transcribed: 1,
            recorded: 1,
            tasks: 3,
            events: 2
        }
    );
    assert_eq!((all.memos(), all.lines()), (4, 9));
    let no_organised = Switches::ALL.with(EventKind::MemoOrganised, false);
    let counts = Counts::tally(no_organised, memos, 3, 2);
    assert_eq!(
        (counts.organised, counts.transcribed, counts.recorded),
        (0, 1, 1),
        "an organised memo whose kind is off sends nothing, not a smaller event"
    );
    let no_items = Switches::ALL
        .with(EventKind::TaskChanged, false)
        .with(EventKind::EventChanged, false);
    let counts = Counts::tally(no_items, memos, 3, 2);
    assert_eq!((counts.tasks, counts.events, counts.lines()), (0, 0, 4));
    assert_eq!(Counts::tally(Switches::NONE, memos, 3, 2).lines(), 0);
}

#[test]
fn the_audio_box_leaves_out_what_is_over_the_limit() {
    let limit = P_OUT_AUDIO_MAX.get() / 1000;
    let metas = [meta(1, 60), meta(2, limit), meta(3, limit + 1)];
    let total = AudioTotal::of(&metas);
    assert_eq!(total.count, 2, "the limit itself is sent");
    assert_eq!(total.too_long, 1);
    assert_eq!(total.bytes, metas[0].size_bytes() + metas[1].size_bytes());
}

#[test]
fn slices_are_fifty_oldest_first_and_skip_the_answers() {
    let ids: Vec<RecordingId> = (1..=120).rev().map(id).collect();
    let hidden = [id(3), id(60)];
    let first = next_slice(&ids, 0, &hidden);
    assert_eq!(first.len(), SLICE);
    assert_eq!(first[0], id(1));
    assert!(!first.contains(&id(3)));
    let last = first.last().expect("a slice").number();
    let second = next_slice(&ids, last, &hidden);
    assert_eq!(second.len(), SLICE);
    assert_eq!(second[0].number(), last + 1);
    assert!(!second.contains(&id(60)));
    let third = next_slice(&ids, second.last().expect("a slice").number(), &hidden);
    assert_eq!(third.len(), 120 - 2 - 2 * SLICE);
    assert!(next_slice(&ids, 120, &hidden).is_empty());
    assert!(next_slice(&[], 0, &[]).is_empty());
}

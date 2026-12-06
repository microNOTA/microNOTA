// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The outbox's index.

use super::*;
use crate::outlet::line::{Fact, Head, Kind, Src};

fn head(n: u32, kind: Kind, memo: Option<u32>, j: u64, at: i64) -> Head {
    Head {
        n,
        src: if j == 0 { Src::None } else { Src::Journal(j) },
        kind,
        at: UnixSecs::new(at),
        memo,
        size: 0,
    }
}

fn item(n: u32, len: u64) -> Item {
    Item::new(
        &head(
            n,
            Kind::TaskChanged,
            None,
            u64::from(n),
            1_000 + i64::from(n),
        ),
        u64::from(n) * 100,
        len,
    )
    .unwrap()
}

fn index(count: u32, len: u64) -> Index {
    let mut index = Index::new();
    for n in 1..=count {
        index.push(item(n, len));
    }
    index
}

#[test]
fn a_record_is_at_most_24_bytes() {
    assert!(std::mem::size_of::<Item>() <= ITEM_BYTES);
    assert_eq!(ITEM_BYTES, 24);
}

#[test]
fn an_item_keeps_what_the_batch_needs() {
    let h = head(7, Kind::MemoRecorded, Some(9_999_999), 0, 1_793_541_731);
    let it = Item::new(&h, 4_000_000, 321).unwrap();
    assert_eq!((it.n(), it.offset(), it.len()), (7, 4_000_000, 321));
    assert_eq!(
        (it.kind(), it.memo(), it.jseq()),
        (Kind::MemoRecorded, Some(9_999_999), 0)
    );
    assert_eq!(it.at(), UnixSecs::new(1_793_541_731));
    let t = Item::new(&head(8, Kind::TaskChanged, None, 5_000_000_000, 5), 0, 1).unwrap();
    assert_eq!((t.memo(), t.jseq()), (None, u32::MAX));
    assert!(Item::new(&h, 1 << 32, 1).is_none() && Item::new(&h, 0, 1 << 32).is_none());
    let memo_head = Head {
        src: Src::Memo(3, Fact::Deleted),
        ..head(1, Kind::MemoDeleted, Some(3), 0, 5)
    };
    assert_eq!(Item::new(&memo_head, 0, 1).unwrap().jseq(), 0);
}

#[test]
fn bytes_follow_every_change() {
    let mut idx = index(5, 10);
    assert_eq!((idx.len(), idx.bytes()), (5, 50));
    idx.truncate(4);
    assert_eq!(idx.bytes(), 40);
    idx.drop_oldest(1);
    assert_eq!(
        (idx.first_n(), idx.last_n(), idx.bytes()),
        (Some(2), Some(4), 30)
    );
    let removed = idx.remove(|i| i.n() == 3);
    assert_eq!((removed.count, removed.prefix, idx.bytes()), (1, false, 20));
    idx.clear();
    assert_eq!((idx.len(), idx.bytes(), idx.first_n()), (0, 0, None));
}

#[test]
fn a_removal_says_whether_it_took_the_head() {
    let mut idx = index(5, 10);
    let r = idx.remove(|i| i.n() <= 2);
    assert_eq!((r.count, r.prefix), (2, true));
    let r = idx.remove(|i| i.n() == 5);
    assert_eq!((r.count, r.prefix), (1, false));
    let r = idx.remove(|i| i.n() == 3);
    assert_eq!((r.count, r.prefix), (1, true));
    let mut idx = index(5, 10);
    let r = idx.remove(|i| i.n() == 1 || i.n() == 4);
    assert_eq!((r.count, r.prefix), (2, false));
    assert_eq!(
        idx.remove(|_| false),
        Removed {
            count: 0,
            prefix: true
        }
    );
}

#[test]
fn the_done_mark_is_the_line_before_the_first_pending_one() {
    let mut idx = index(5, 10);
    assert_eq!(idx.done_mark(5), 0);
    idx.drop_oldest(2);
    assert_eq!(idx.done_mark(5), 2);
    idx.clear();
    assert_eq!(idx.done_mark(5), 5);
}

#[test]
fn the_cap_is_two_thousand_lines() {
    let events = P_OUT_MAX.events;
    assert_eq!(index(events, 10).over_cap(), 0);
    assert_eq!(index(events + 1, 10).over_cap(), 1);
    assert_eq!(index(events + 5, 10).over_cap(), 5);
}

#[test]
fn the_cap_is_four_mib() {
    let max = P_OUT_MAX.bytes.get();
    let one = max / 8;
    assert_eq!(index(8, one).over_cap(), 0);
    let mut idx = index(8, one);
    idx.push(item(9, 1));
    assert_eq!(idx.over_cap(), 1);
    let mut idx = index(8, one);
    idx.push(item(9, 2 * one));
    assert_eq!(idx.over_cap(), 2);
}

#[test]
fn a_gap_spans_the_times_of_the_skipped_lines() {
    let mut idx = Index::new();
    for (n, at) in [(1, 500), (2, 300), (3, 900), (4, 100)] {
        idx.push(Item::new(&head(n, Kind::TaskChanged, None, 0, at), 0, 10).unwrap());
    }
    assert_eq!(idx.span(3), Some((UnixSecs::new(300), UnixSecs::new(900))));
    assert_eq!(idx.span(0), None);
}

#[test]
fn memo_lines_are_found_by_memo_and_kind() {
    let mut idx = Index::new();
    idx.push(Item::new(&head(1, Kind::MemoRecorded, Some(4), 0, 1), 0, 10).unwrap());
    idx.push(Item::new(&head(2, Kind::Audio, Some(4), 0, 1), 10, 10).unwrap());
    idx.push(Item::new(&head(3, Kind::TaskChanged, None, 7, 1), 20, 10).unwrap());
    assert!(idx.has(4, Kind::MemoRecorded) && idx.has(4, Kind::Audio));
    assert!(!idx.has(5, Kind::MemoRecorded) && !idx.has(4, Kind::MemoDeleted));
    assert_eq!(
        (
            idx.count_kind(Kind::Audio),
            idx.count_kind(Kind::TaskChanged)
        ),
        (1, 1)
    );
}

#[test]
fn an_item_addresses_16_mib_and_keeps_its_fill_when_moved() {
    let mut h = head(1, Kind::MemoTranscribed, Some(7), 0, 5);
    h.size = 3_000;
    let last = (1u64 << 24) - 1;
    let mut it = Item::new(&h, last, 100).unwrap();
    assert_eq!((it.offset(), it.fill()), (last, 3_072));
    assert!(Item::new(&h, last + 1, 100).is_none());
    it.moved(12_345);
    assert_eq!((it.offset(), it.fill(), it.len()), (12_345, 3_072, 100));
    it.moved(u64::MAX);
    assert_eq!((it.offset(), it.fill()), (last, 3_072));
    let mut audio = head(2, Kind::Audio, Some(7), 0, 5);
    audio.size = 3_000;
    assert_eq!(Item::new(&audio, 0, 1).unwrap().fill(), 0);
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The limits that grow with the transcript's length.

use proptest::prelude::*;

use crate::organise::limits::Limits;
use crate::params::{
    K_BULLET_STEP_BYTES, K_ITEM_STEP_BYTES, K_LIMIT_BASE_BYTES, P_ITEMS_LONG, P_ITEMS_MAX,
    P_SUMMARY_LONG, P_SUMMARY_MAX,
};

fn at(bytes: usize) -> (usize, usize) {
    let l = Limits::of(bytes);
    (l.summary, l.items)
}

#[test]
fn a_short_memo_keeps_the_short_limits() {
    assert_eq!(at(0), (3, 10));
    assert_eq!(at(600), (3, 10));
    assert_eq!(at(K_LIMIT_BASE_BYTES), (3, 10));
    assert_eq!(Limits::of(600), Limits::SHORT);
}

#[test]
fn each_started_step_adds_one() {
    assert_eq!(at(K_LIMIT_BASE_BYTES + 1), (4, 11));
    assert_eq!(at(K_LIMIT_BASE_BYTES + K_ITEM_STEP_BYTES), (4, 11));
    assert_eq!(at(K_LIMIT_BASE_BYTES + K_ITEM_STEP_BYTES + 1), (4, 12));
    assert_eq!(at(K_LIMIT_BASE_BYTES + K_BULLET_STEP_BYTES), (4, 16));
    assert_eq!(at(K_LIMIT_BASE_BYTES + K_BULLET_STEP_BYTES + 1), (5, 17));
}

#[test]
fn the_field_memos_get_what_they_needed() {
    // memo 42: 579 words, 3.6 KB, a model answer of 13 tasks; memo 22: 18.9 KB
    assert_eq!(at(3_600), (4, 13));
    assert_eq!(at(18_900), (8, 25));
}

#[test]
fn a_long_memo_stops_at_the_long_limits() {
    let end = K_LIMIT_BASE_BYTES + 5 * K_BULLET_STEP_BYTES;
    assert_eq!(at(end - 1), (8, 25));
    assert_eq!(at(end), (8, 25));
    assert_eq!(at(1_000_000), (P_SUMMARY_LONG, P_ITEMS_LONG));
    assert_eq!(at(usize::MAX), (P_SUMMARY_LONG, P_ITEMS_LONG));
}

#[test]
fn the_line_tells_the_model_the_numbers_of_this_memo() {
    assert_eq!(
        Limits::of(18_000).line(),
        "Limits: summary 8, tasks 25, events 25, changes 25"
    );
    assert_eq!(
        Limits::of(600).line(),
        "Limits: summary 3, tasks 10, events 10, changes 10"
    );
}

proptest! {
    /// Longer never means fewer, and the limits stay between the short and the long ones.
    #[test]
    fn the_limits_grow_with_the_length_and_stay_between_the_two_sets(
        a in 0usize..40_000,
        b in 0usize..40_000,
    ) {
        let (short, long) = (a.min(b), a.max(b));
        let (s, l) = (Limits::of(short), Limits::of(long));
        prop_assert!(s.summary <= l.summary);
        prop_assert!(s.items <= l.items);
        for x in [s, l] {
            prop_assert!((P_SUMMARY_MAX..=P_SUMMARY_LONG).contains(&x.summary));
            prop_assert!((P_ITEMS_MAX..=P_ITEMS_LONG).contains(&x.items));
        }
    }

    /// One more byte adds at most one bullet and one item.
    #[test]
    fn a_byte_adds_at_most_one_step(n in 0usize..40_000) {
        let (a, b) = (Limits::of(n), Limits::of(n + 1));
        prop_assert!(b.summary - a.summary <= 1);
        prop_assert!(b.items - a.items <= 1);
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The helpers give exactly the stable order of the standard library's sorts, ties included.

use super::{by, by_cached_key, by_key, ordered};
use proptest::prelude::*;
use std::cell::Cell;
use std::cmp::Reverse;

/// Elements whose second field only tells equal keys apart: a stable sort keeps it ascending among equals.
fn tagged(keys: &[u8]) -> Vec<(u8, usize)> {
    keys.iter().copied().zip(0..).collect()
}

#[test]
fn nothing_and_one_element_stay() {
    let mut none: Vec<u8> = vec![];
    by_key(&mut none, |x| *x);
    by_cached_key(&mut none, |x| *x);
    by(&mut none, |a, b| a.cmp(b));
    assert!(none.is_empty());
    let mut one = vec![7u8];
    by_key(&mut one, |x| *x);
    assert_eq!(one, [7]);
}

#[test]
fn equal_keys_keep_their_places() {
    let mut list = tagged(&[2, 1, 2, 1, 0, 2]);
    by_key(&mut list, |e| e.0);
    assert_eq!(list, [(0, 4), (1, 1), (1, 3), (2, 0), (2, 2), (2, 5)]);
}

#[test]
fn a_reversed_key_keeps_ties_in_the_first_order() {
    let mut list = tagged(&[2, 1, 2, 1, 0, 2]);
    by_key(&mut list, |e| Reverse(e.0));
    assert_eq!(list, [(2, 0), (2, 2), (2, 5), (1, 1), (1, 3), (0, 4)]);
}

#[test]
fn a_cached_key_is_computed_once_per_element() {
    let calls = Cell::new(0usize);
    let mut list = tagged(&[5, 3, 9, 3, 1, 8, 2, 2]);
    by_cached_key(&mut list, |e| {
        calls.set(calls.get() + 1);
        e.0
    });
    assert_eq!(calls.get(), 8);
    assert!(list.windows(2).all(|w| w[0] <= w[1]));
}

#[test]
fn a_comparison_may_look_at_the_whole_element() {
    let mut words = vec!["pear", "fig", "apple", "kiwi", "plum"];
    by(&mut words, |a, b| a.len().cmp(&b.len()).then(b.cmp(a)));
    assert_eq!(words, ["fig", "plum", "pear", "kiwi", "apple"]);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn by_key_is_the_stable_sort(keys in prop::collection::vec(0u8..6, 0..200)) {
        let mut ours = tagged(&keys);
        let mut std = ours.clone();
        by_key(&mut ours, |e| e.0);
        std.sort_by_key(|e| e.0);
        prop_assert_eq!(ours, std);
    }

    #[test]
    fn by_cached_key_is_the_stable_sort(keys in prop::collection::vec(any::<i16>(), 0..200)) {
        let mut ours: Vec<(i16, usize)> = keys.iter().copied().zip(0..).collect();
        let mut std = ours.clone();
        by_cached_key(&mut ours, |e| Reverse(e.0 / 64));
        std.sort_by_cached_key(|e| Reverse(e.0 / 64));
        prop_assert_eq!(ours, std);
    }

    #[test]
    #[allow(clippy::unnecessary_sort_by)] // the reference is the standard `sort_by` with the same comparison
    fn by_is_the_stable_sort(keys in prop::collection::vec(0u8..4, 0..200)) {
        let mut ours = tagged(&keys);
        let mut std = ours.clone();
        by(&mut ours, |a, b| b.0.cmp(&a.0));
        std.sort_by(|a, b| b.0.cmp(&a.0));
        prop_assert_eq!(ours, std);
    }

    #[test]
    fn ordered_is_the_standard_order(items in prop::collection::vec((0u8..5, any::<i32>()), 0..200)) {
        let mut ours = items.clone();
        let mut std = items;
        ordered(&mut ours);
        std.sort();
        prop_assert_eq!(ours, std);
    }

    #[test]
    fn the_result_is_a_permutation(keys in prop::collection::vec(any::<u32>(), 0..200)) {
        let mut ours = tagged(&keys.iter().map(|k| *k as u8).collect::<Vec<_>>());
        by_key(&mut ours, |e| e.0);
        let mut places: Vec<usize> = ours.iter().map(|e| e.1).collect();
        places.sort_unstable();
        prop_assert!(places.iter().copied().eq(0..keys.len()));
    }
}

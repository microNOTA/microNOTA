// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sorting through one shared, non-generic index sort: `by_key`, `by_cached_key`, `by` and `ordered` order a slice stably.
//!
//! `slice::sort_*` is instantiated once per element type and closure, about 3 KB of flash each; these helpers sort a list of
//! indices with a `&dyn Fn` comparison (one instance for the whole image) and then move the elements into place. The result is
//! the stable order of `slice::sort_by_key` and friends: equal elements keep their places, because the index breaks every tie.
//! The sort is unstable inside, so it has no 4 KB stack frame and is safe on the `app` and `store` threads at any length.
//! `by_key` computes a key at every comparison (cheap projections); `by_cached_key` computes each key once (anything that
//! allocates or searches). A key cannot borrow from its element: use `by` with a comparison for those.

use std::cmp::Ordering;

/// Sorts `items` by `key`, stably; the key is computed at every comparison.
pub fn by_key<T, K: Ord>(items: &mut [T], key: impl Fn(&T) -> K) {
    let order = index_order(items.len(), &|a, b| key(&items[a]).cmp(&key(&items[b])));
    place(items, order);
}

/// Sorts `items` by `key`, stably; each key is computed once, before the sort.
pub fn by_cached_key<T, K: Ord>(items: &mut [T], key: impl Fn(&T) -> K) {
    let keys: Vec<K> = items.iter().map(key).collect();
    let order = index_order(items.len(), &|a, b| keys[a].cmp(&keys[b]));
    place(items, order);
}

/// Sorts `items` in their own order (equal ones are the same value, so the sort's stability shows nothing).
pub fn ordered<T: Ord>(items: &mut [T]) {
    by(items, T::cmp);
}

/// Sorts `items` by a comparison, stably.
pub fn by<T>(items: &mut [T], cmp: impl Fn(&T, &T) -> Ordering) {
    let order = index_order(items.len(), &|a, b| cmp(&items[a], &items[b]));
    place(items, order);
}

/// The indices `0..len` in the order `cmp` gives, equal ones by index: the one sort every helper above shares.
fn index_order(len: usize, cmp: &dyn Fn(usize, usize) -> Ordering) -> Vec<u32> {
    let mut order: Vec<u32> = (0..len as u32).collect();
    order.sort_unstable_by(|&a, &b| cmp(a as usize, b as usize).then(a.cmp(&b)));
    order
}

/// Moves the element at `order[i]` to place `i`, by swaps.
fn place<T>(items: &mut [T], mut order: Vec<u32>) {
    for i in 0..order.len() {
        let mut from = order[i] as usize;
        while from < i {
            from = order[from] as usize;
        }
        order[i] = from as u32;
        items.swap(i, from);
    }
}

#[cfg(test)]
mod tests;

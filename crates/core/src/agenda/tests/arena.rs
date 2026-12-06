// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The arena and the pools.

use crate::agenda::arena::{Arena, Pool, Span, TextRef, TooLong};

#[test]
fn a_text_comes_back_as_it_went_in() {
    let mut arena = Arena::new();
    let a = arena.push("Call the dentist").unwrap();
    let b = arena.push("Zahnärztin anrufen ✓").unwrap();
    assert_eq!(arena.get(a), "Call the dentist");
    assert_eq!(arena.get(b), "Zahnärztin anrufen ✓");
    assert_eq!(b.len(), "Zahnärztin anrufen ✓".len());
}

#[test]
fn the_empty_text_takes_no_room() {
    let mut arena = Arena::new();
    let r = arena.push("").unwrap();
    assert_eq!(r, TextRef::EMPTY);
    assert!(r.is_empty());
    assert!(arena.is_empty());
    assert_eq!(arena.get(r), "");
}

#[test]
fn a_text_over_the_reference_limit_is_refused_and_leaves_the_arena_as_it_was() {
    let mut arena = Arena::new();
    arena.push("kept").unwrap();
    let before = arena.len();
    let huge = "x".repeat(usize::from(u16::MAX) + 1);
    assert_eq!(arena.push(&huge), Err(TooLong));
    assert_eq!(arena.len(), before);
    let largest = "y".repeat(usize::from(u16::MAX));
    let r = arena.push(&largest).unwrap();
    assert_eq!(arena.get(r), largest);
}

#[test]
fn a_reference_from_another_arena_reads_as_empty_never_panics() {
    let mut big = Arena::new();
    big.push("0123456789").unwrap();
    let far = big.push("abcdef").unwrap();
    let small = Arena::new();
    assert_eq!(small.get(far), "");
    // The range 1..3 of "éa" starts inside the two bytes of `é`.
    let mut here = Arena::new();
    here.push("a").unwrap();
    let inside = here.push("é").unwrap();
    let mut there = Arena::new();
    there.push("éa").unwrap();
    assert_eq!(there.get(inside), "");
}

#[test]
fn debug_prints_the_size_and_never_the_words() {
    let mut arena = Arena::new();
    arena.push("a secret appointment").unwrap();
    let shown = format!("{arena:?}");
    assert!(!shown.contains("secret"));
    assert!(shown.contains("20 bytes"));
}

#[test]
fn copy_from_takes_only_what_is_asked_for() {
    let mut from = Arena::new();
    from.push("dropped").unwrap();
    let kept = from.push("kept").unwrap();
    let mut to = Arena::new();
    let moved = to.copy_from(&from, kept);
    assert_eq!(to.get(moved), "kept");
    assert_eq!(to.len(), 4);
    assert_eq!(to.copy_from(&from, TextRef::EMPTY), TextRef::EMPTY);
}

#[test]
fn a_list_comes_back_as_it_went_in() {
    let mut pool: Pool<u32> = Pool::new();
    let a = pool.push_list(&[1, 2, 3]).unwrap();
    let b = pool.push_list(&[9]).unwrap();
    assert_eq!(pool.get(a), &[1, 2, 3]);
    assert_eq!(pool.get(b), &[9]);
    pool.get_mut(a)[1] = 7;
    assert_eq!(pool.get(a), &[1, 7, 3]);
    assert_eq!(pool.get(b), &[9]);
}

#[test]
fn the_empty_list_takes_no_room_and_a_foreign_span_reads_as_empty() {
    let mut pool: Pool<u32> = Pool::new();
    let empty = pool.push_list(&[]).unwrap();
    assert_eq!(empty, Span::EMPTY);
    assert!(pool.is_empty());
    let mut other: Pool<u32> = Pool::new();
    let far = other.push_list(&[1, 2, 3, 4]).unwrap();
    assert!(pool.get(far).is_empty());
    assert!(pool.get_mut(far).is_empty());
}

#[test]
fn a_list_over_the_reference_limit_is_refused() {
    let mut pool: Pool<u8> = Pool::new();
    let huge = vec![0u8; usize::from(u16::MAX) + 1];
    assert_eq!(pool.push_list(&huge), Err(TooLong));
    assert!(pool.is_empty());
}

#[test]
fn growth_is_by_few_large_blocks() {
    let mut arena = Arena::new();
    let mut changes = 0;
    let mut capacity = arena.capacity();
    for i in 0..20_000 {
        arena.push(&format!("task number {i}")).unwrap();
        if arena.capacity() != capacity {
            changes += 1;
            capacity = arena.capacity();
        }
    }
    assert!(changes < 20, "{changes} allocations for 20 000 texts");
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file
#![allow(unsafe_code)] // the counting allocator below: a test-only `GlobalAlloc` that delegates to `System`

//! What one batch of remote items holds in the board's internal heap (the budget is the internal heap's, shared with the Wi-Fi driver).
//!
//! Every allocation of at most 2 048 bytes goes to the internal heap first on the board, and the Wi-Fi driver lives
//! there. These tests count the small blocks alive at once, by thread, while a conversation fills a `Batch` with
//! `K_CONN_BATCH` items (the cost of a block is its size rounded up to 4 plus 8 B, as in `import_memory.rs`), and
//! show that the same items as a `Vec<RemoteItem>` break it (11 840 B against a peak of 64 B).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use nota_core::connect::conv::{
    Batcher, RemoteFields, RemoteItem, RemoteRef, RemoteReminder, When,
};
use nota_core::date::{CivilDate, Clock};
use nota_core::params::K_CONN_BATCH;
use nota_core::time::UnixSecs;

/// Allocations up to this size land in the internal heap first on the board.
const SMALL: usize = 2_048;
/// What a batch may hold in small blocks at one time.
const BUDGET: isize = 8 * 1_024;

thread_local! {
    static LIVE: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

fn cost(size: usize) -> isize {
    ((size + 3) & !3) as isize + 8
}

fn add(size: usize) {
    if size <= SMALL {
        let _ = LIVE.try_with(|live| {
            live.set(live.get() + cost(size));
            let _ = PEAK.try_with(|peak| peak.set(peak.get().max(live.get())));
        });
    }
}

fn sub(size: usize) {
    if size <= SMALL {
        let _ = LIVE.try_with(|live| live.set(live.get() - cost(size)));
    }
}

struct Counting;

// SAFETY: every method calls the same method of `System` with the arguments it was given and only
// reads the layout and the result to keep two thread-local counters; no block is touched or kept.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract for `alloc` is passed on unchanged.
        let block = unsafe { System.alloc(layout) };
        if !block.is_null() {
            add(layout.size());
        }
        block
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract for `alloc_zeroed` is passed on unchanged.
        let block = unsafe { System.alloc_zeroed(layout) };
        if !block.is_null() {
            add(layout.size());
        }
        block
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        sub(layout.size());
        // SAFETY: `block` and `layout` are the ones the caller got from this allocator.
        unsafe { System.dealloc(block, layout) }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller's contract for `realloc` is passed on unchanged.
        let moved = unsafe { System.realloc(block, layout, new_size) };
        if !moved.is_null() {
            sub(layout.size());
            add(new_size);
        }
        moved
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// The most small-block bytes `work` held beyond what the thread held when it began, and what it still holds at the end.
fn peak_and_kept<T>(work: impl FnOnce() -> T) -> (T, isize, isize) {
    let base = LIVE.with(Cell::get);
    PEAK.with(|peak| peak.set(base));
    let out = work();
    (
        out,
        PEAK.with(Cell::get) - base,
        LIVE.with(Cell::get) - base,
    )
}

/// What a busy calendar's event looks like once the scanner has read it: a dozen strings.
fn item(n: usize) -> RemoteItem {
    let mut link = RemoteRef::new(
        &format!("{n:08x}-4f1c-49aa-9b21-0f6a3c1d{n:04x}"),
        &format!("\"{n:016x}\""),
    );
    link.href = Some(format!(
        "/remote.php/dav/calendars/greg/personal/{n:08x}-4f1c-49aa-9b21-0f6a3c1d{n:04x}.ics"
    ));
    let fields = RemoteFields {
        list: Some("personal".to_owned()),
        title: format!("Planning meeting with the team {n}"),
        notes: "Agenda: roadmap, hiring, the budget for next quarter and the open questions."
            .to_owned(),
        place: "Meeting room 4, second floor".to_owned(),
        start: Some(When {
            date: CivilDate::new(2027, 1 + (n % 12) as u8, 1 + (n % 28) as u8).unwrap(),
            time: Clock::new(8 + (n % 9) as u8, 0),
            zone: Some("Europe/Berlin".to_owned()),
        }),
        end: Some(When {
            date: CivilDate::new(2027, 1 + (n % 12) as u8, 1 + (n % 28) as u8).unwrap(),
            time: Clock::new(9 + (n % 9) as u8, 0),
            zone: Some("Europe/Berlin".to_owned()),
        }),
        tags: vec!["work".to_owned(), "team".to_owned()],
        reminders: vec![
            RemoteReminder::Before(15),
            RemoteReminder::At(UnixSecs::new(1_800_000_000)),
        ],
        ..RemoteFields::default()
    };
    RemoteItem::new(link, fields)
}

#[test]
fn a_packed_batch_holds_a_few_large_blocks_not_a_string_per_field() {
    let items: Vec<_> = (0..K_CONN_BATCH).map(item).collect();
    let (batch, peak, kept) = peak_and_kept(|| {
        let mut batcher = Batcher::new();
        let mut full = None;
        for item in &items {
            full = batcher.push(item).unwrap().or(full);
        }
        full.expect("the batch filled")
    });
    assert_eq!(batch.len(), K_CONN_BATCH);
    assert!(peak <= BUDGET, "peak {peak} B over the budget {BUDGET} B");
    assert!(kept <= BUDGET, "kept {kept} B over the budget {BUDGET} B");
    assert_eq!(batch.get(7).unwrap(), items[7]);
}

#[test]
fn the_same_items_as_a_list_of_strings_break_the_budget() {
    let (_, _, kept) =
        peak_and_kept(|| (0..K_CONN_BATCH).map(item).collect::<Vec<_>>().leak().len());
    assert!(kept > BUDGET, "control: {kept} B");
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file
#![allow(unsafe_code)] // the counting allocator below: a test-only `GlobalAlloc` that delegates to `System`

//! What the WebDAV answer scanner allocates: after `Scanner::new` nothing, whatever the answer holds.
//!
//! On the board a block of at most 2 048 bytes lands in the internal heap that the Wi-Fi driver and lwIP live in, so "no allocation per
//! element" is the property that matters: a listing of thousands of hrefs, a `calendar-data` of 64 KiB, hostile input and a failed scan all cost the scanner's
//! own buffers and no more. The test counts every allocation (calls and bytes, by thread) between the end of `new` and the end of the last `feed`; a control
//! shows that the counter sees a `String`.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use nota_core::text::pct;
use nota_core::text::xml::{Error, Event, Scanner};

thread_local! {
    static CALLS: Cell<usize> = const { Cell::new(0) };
    static BYTES: Cell<usize> = const { Cell::new(0) };
}

fn add(size: usize) {
    let _ = CALLS.try_with(|calls| calls.set(calls.get() + 1));
    let _ = BYTES.try_with(|bytes| bytes.set(bytes.get() + size));
}

struct Counting;

// SAFETY: every method calls the same method of `System` with the arguments it was given and only reads the layout and the result to keep two thread-local
// counters; no block is touched or kept.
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
        // SAFETY: `block` and `layout` are the ones the caller got from this allocator.
        unsafe { System.dealloc(block, layout) }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller's contract for `realloc` is passed on unchanged.
        let moved = unsafe { System.realloc(block, layout, new_size) };
        if !moved.is_null() {
            add(new_size);
        }
        moved
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// The allocations `work` made on this thread: calls and bytes.
fn allocations<T>(work: impl FnOnce() -> T) -> (T, usize, usize) {
    let (calls, bytes) = (CALLS.with(Cell::get), BYTES.with(Cell::get));
    let out = work();
    (
        out,
        CALLS.with(Cell::get) - calls,
        BYTES.with(Cell::get) - bytes,
    )
}

/// `K_CONN_PIECE`: what a read from the connection gives the scanner.
const PIECE: usize = 2_048;
const ITEM_MAX: usize = 64 * 1_024;

/// A `sync-collection` report of `hrefs` changed objects, `objects` of them with a `calendar-data` of about `size` bytes (a `multiget` answer), as a server sends it.
fn report(hrefs: usize, objects: usize, size: usize) -> Vec<u8> {
    let mut out = String::from("<?xml version='1.0'?><d:multistatus xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\"><d:sync-token>http://x.test/sync/1</d:sync-token>");
    for n in 0..hrefs {
        out.push_str(&format!(
            "<d:response><d:href>/user/calendar/item-{n}%20x.ics</d:href><d:propstat><d:prop><d:getetag>\"{n:064x}\"</d:getetag>"
        ));
        if n < objects {
            let line = "DESCRIPTION:a &amp; b &lt; c, a line of text that is folded or not\n";
            out.push_str("<c:calendar-data>BEGIN:VCALENDAR\nBEGIN:VEVENT\n");
            let start = out.len();
            while out.len() - start < size {
                out.push_str(line);
            }
            out.push_str("END:VEVENT\nEND:VCALENDAR\n</c:calendar-data>");
        }
        out.push_str("</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>");
    }
    out.push_str("</d:multistatus>");
    out.into_bytes()
}

fn count_events(
    scanner: &mut Scanner,
    bytes: &[u8],
    piece: usize,
) -> (Result<(), Error>, usize, usize) {
    let (mut events, mut data) = (0, 0);
    let sink = &mut |event: Event<'_>| {
        events += 1;
        if let Event::Data(text) = event {
            data += text.len();
        }
        Ok(())
    };
    let mut result = Ok(());
    for chunk in bytes.chunks(piece) {
        result = scanner.feed(chunk, sink);
        if result.is_err() {
            break;
        }
    }
    if result.is_ok() {
        result = scanner.finish();
    }
    (result, events, data)
}

#[test]
fn the_scanner_allocates_once_in_new_and_never_again() {
    let (mut scanner, calls, bytes) = allocations(|| Scanner::new(ITEM_MAX));
    assert!(calls <= 3, "{calls} allocations in new");
    assert!(bytes <= 2_304, "{bytes} B in new");

    let big = report(3_000, 0, 0);
    assert!(big.len() > 600_000, "{}", big.len());
    let ((result, events, _), calls, bytes) =
        allocations(|| count_events(&mut scanner, &big, PIECE));
    assert_eq!(result, Ok(()));
    assert!(events > 3_000 * 6, "{events}");
    assert_eq!((calls, bytes), (0, 0), "a listing of 3 000 hrefs");

    let objects = report(40, 40, 8_000);
    scanner.reset();
    let ((result, _, data), calls, bytes) =
        allocations(|| count_events(&mut scanner, &objects, PIECE));
    assert_eq!(result, Ok(()));
    assert!(data > 40 * 7_000, "{data}");
    assert_eq!((calls, bytes), (0, 0), "40 objects of about 8 KB");
}

#[test]
fn a_failed_or_hostile_answer_allocates_nothing_either() {
    let mut scanner = Scanner::new(1_000);
    let hostile: Vec<Vec<u8>> = vec![
        report(5, 5, 4_000),
        b"<!DOCTYPE x [<!ENTITY a 'b'>]><multistatus xmlns='DAV:'/>".to_vec(),
        format!(
            "<multistatus xmlns='DAV:'>{}</multistatus>",
            "<a>".repeat(100)
        )
        .into_bytes(),
        format!(
            "<multistatus xmlns='DAV:'><a b='{}'/></multistatus>",
            "j".repeat(5_000)
        )
        .into_bytes(),
        b"<multistatus xmlns='DAV:'>&bad;</multistatus>".to_vec(),
        vec![0xff; 5_000],
        b"<multistatus xmlns='DAV:'".to_vec(),
    ];
    for (n, bytes) in hostile.iter().enumerate() {
        scanner.reset();
        let ((result, _, _), calls, bytes) = allocations(|| count_events(&mut scanner, bytes, 97));
        assert_eq!((calls, bytes), (0, 0), "answer {n}: {result:?}");
        if n > 0 {
            assert!(result.is_err(), "answer {n}");
        }
    }
    // the first one is over the 1 000-byte allowance of a single object
    scanner.reset();
    assert_eq!(
        count_events(&mut scanner, &hostile[0], PIECE).0,
        Err(Error::DataTooLong)
    );
}

#[test]
fn the_counter_sees_what_it_should() {
    let (text, calls, bytes) = allocations(|| "x".repeat(100));
    assert_eq!(text.len(), 100);
    assert!(calls >= 1 && bytes >= 100);
}

#[test]
fn comparing_and_encoding_hrefs_allocates_only_the_output() {
    let (same, calls, bytes) = allocations(|| {
        pct::eq_decoded(
            "/user/calendar/caf%C3%A9%20x.ics",
            "/user/calendar/café x.ics",
        )
    });
    assert!(same);
    assert_eq!((calls, bytes), (0, 0));
    let mut out = String::with_capacity(256);
    let ((), calls, _) = allocations(|| pct::encode_path("/user/calendar/café x.ics", &mut out));
    assert_eq!(calls, 0);
    assert_eq!(out, "/user/calendar/caf%C3%A9%20x.ics");
}

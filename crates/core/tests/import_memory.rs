// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file
#![allow(unsafe_code)] // the counting allocator below: a test-only `GlobalAlloc` that delegates to `System`

//! What the import holds in the board's internal heap .
//!
//! On the board every allocation of at most 2 048 bytes goes to the internal heap first
//! (`CONFIG_SPIRAM_MALLOC_ALWAYSINTERNAL`), and the Wi-Fi driver and lwIP live in that heap. The
//! first board run of the import (2026-11-03) read a file of 1 000 tasks and 200 events into
//! `Vec<TaskRecord>` and friends, about ten small `String`s a record, and the internal heap fell from
//! 62 984 B to 1 524 B: the receive side stalled and the upload ended `400 The file ends too early`.
//!
//! These tests count the small blocks (size at most 2 048 B) alive at once, by thread, through reading
//! the file (`import::read`), planning it (`plan_merge`, a restore and a merge) and applying the
//! record (`validate` and `apply`), at the sizes the board was run with and at `P_CAPACITY`. The
//! count of a block is its size rounded up to 4 plus 8 B of bookkeeping, as the allocator of the
//! board spends it. The budget is below what the board can spare (the field log's floor of the
//! internal heap is 40 960 B and web mode starts at 62 984 B at best); the first test also shows
//! that the count does not grow with the number of items, and a control shows that the way the file
//! was read before (`Vec<TaskRecord>`) breaks the budget by a large factor.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io::Read;

use nota_core::agenda::journal::{apply, validate, Record, Src};
use nota_core::agenda::model::Agenda;
use nota_core::data::import::{plan_merge, read, Checked, MergeEnv, MergePlan, Mode};
use nota_core::outlet::wire::json::{json, to_vec, Value};
use nota_core::outlet::wire::TaskRecord;
use nota_core::params::P_CAPACITY;
use nota_core::time::UnixSecs;

/// Allocations up to this size land in the internal heap first on the board.
const SMALL: usize = 2_048;

/// What the whole path (read, check, plan, record) may hold in small blocks at one time, at
/// `P_CAPACITY`. The upload that failed on the board used the 22 000 B between its start and the
/// floor of the field log within the first 30 tasks.
const BUDGET: isize = 8 * 1_024;

thread_local! {
    static LIVE: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

/// The internal heap's cost of a block: its size to a multiple of 4 and 8 B of bookkeeping.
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

/// The most small-block bytes `work` held beyond what the thread held when it began.
fn peak_of<T>(work: impl FnOnce() -> T) -> (T, isize) {
    let base = LIVE.with(Cell::get);
    PEAK.with(|peak| peak.set(base));
    let out = work();
    (out, PEAK.with(Cell::get) - base)
}

// --- the files --------------------------------------------------------------------------------

const ZONE: &str = "Europe/Berlin";
const STAMP: &str = "2026-11-03T08:00:00Z";

fn task(n: usize, projects: usize, tags: usize) -> Value {
    json!({
        "changed": STAMP,
        "created": STAMP,
        "date_origin": if n % 3 == 0 { "unknown" } else { "explicit" },
        "date_phrase": "",
        "description": format!("Seed task {n} with a \"quote\", a Straße and a tab\t."),
        "done": n % 11 == 0,
        "done_at": if n % 11 == 0 { json!(STAMP) } else { Value::Null },
        "due": if n % 3 == 0 {
            Value::Null
        } else {
            json!({"date": format!("2026-{:02}-{:02}", 11 + n % 2, 1 + n % 28), "time": null, "zone": ZONE})
        },
        "id": n + 1,
        "priority": n % 5,
        "project": if n % 4 == 0 { "Inbox".to_owned() } else { format!("Project {}", n % projects) },
        "ref": format!("f7m4:t{n}"),
        "reminders": [],
        "series": null,
        "source": {"kind": "page"},
        "tags": if n % 2 == 0 { json!([]) } else { json!([format!("tag {}", n % tags)]) },
        "title": format!("Seed task {n:04}"),
    })
}

fn event(n: usize) -> Value {
    json!({
        "all_day": false,
        "changed": STAMP,
        "created": STAMP,
        "date_origin": "explicit",
        "date_phrase": "",
        "end": {"minutes": 30 + n % 4 * 15},
        "id": n + 1,
        "notes": "",
        "people": [],
        "place": format!("Room {}", n % 20),
        "ref": format!("f7m4:e{n}"),
        "reminders": if n % 5 == 0 { json!([{"before": 15, "state": "pending"}]) } else { json!([]) },
        "source": {"kind": "page"},
        "start": {"date": format!("2027-{:02}-{:02}", 1 + n % 12, 1 + n % 28), "time": format!("{:02}:00", 8 + n % 9), "zone": ZONE},
        "title": format!("Seed event {n:04}"),
    })
}

/// A data file of `tasks` tasks, `events` events, `projects` projects and `tags` tags, written as
/// the page's `more.js` sends it (and the conductor `f7_m4.py seed` writes it).
fn file(tasks: usize, events: usize, projects: usize, tags: usize) -> Vec<u8> {
    let doc = json!({
        "agenda": {
            "events": (0..events).map(event).collect::<Vec<_>>(),
            "projects": (0..projects)
                .map(|n| json!({"archived": false, "description": "", "name": format!("Project {n}")}))
                .collect::<Vec<_>>(),
            "questions": [],
            "tags": (0..tags).map(|n| json!({"name": format!("tag {n}")})).collect::<Vec<_>>(),
            "tasks": (0..tasks).map(|n| task(n, projects.max(1), tags.max(1))).collect::<Vec<_>>(),
        },
        "device": "f7m4-seed",
        "exported": STAMP,
        "format": 1,
        "kind": "nota-data",
        "memos": [],
        "settings": {"invert": true},
        "usage": {"months": []},
    });
    to_vec(&doc).expect("a file")
}

/// A reader that gives the bytes in pieces of `piece` at most, as a connection does.
struct Pieces<'a>(&'a [u8], usize);

impl Read for Pieces<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.len().min(buf.len()).min(self.1);
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

const NOW: UnixSecs = UnixSecs::new(1_793_541_731);

fn on_card(_: nota_core::RecordingId) -> bool {
    true
}

fn plan(agenda: &Agenda, checked: &Checked) -> MergePlan {
    let env = MergeEnv {
        device: "nota-aaaa",
        now: NOW,
        seq: 1,
        on_card: &on_card,
    };
    plan_merge(agenda, checked, &env).expect("a plan")
}

/// What reading the file costs, planning it onto an empty agenda (a restore) and then merging the
/// same file again onto the result (everything is on the list: all skipped).
struct Run {
    read: isize,
    restore: isize,
    apply: isize,
    merge: isize,
    skipped: usize,
}

fn run(bytes: &[u8], piece: usize) -> Run {
    let began = std::time::Instant::now();
    let (checked, read_peak) = peak_of(|| read(Pieces(bytes, piece)).expect("the file reads"));
    let read_time = began.elapsed();
    let began = std::time::Instant::now();
    let empty = Agenda::new();
    let (restore, restore_peak) = peak_of(|| plan(&empty, &checked));
    let plan_time = began.elapsed();
    let began = std::time::Instant::now();
    assert_eq!(restore.mode(), Mode::Restore);
    let record = Record::new(1, 1_793_541_800, Src::Page, restore.op().clone());
    let mut agenda = Agenda::new();
    let (applied, apply_peak) = peak_of(|| {
        validate(&agenda, &record).expect("the record is good");
        apply(&mut agenda, &record).expect("the record applies");
    });
    let () = applied;
    println!(
        "host time: read {read_time:?}, restore plan {plan_time:?}, validate and apply {:?}",
        began.elapsed()
    );
    let began = std::time::Instant::now();
    let (merge, merge_peak) = peak_of(|| plan(&agenda, &checked));
    println!("host time: merge plan {:?}", began.elapsed());
    assert_eq!(merge.mode(), Mode::Merge);
    Run {
        read: read_peak,
        restore: restore_peak,
        apply: apply_peak,
        merge: merge_peak,
        skipped: merge.skipped_len(),
    }
}

fn show(what: &str, items: (usize, usize), run: &Run) {
    println!(
        "{what}: {} tasks {} events: read {} B, restore plan {} B, apply {} B, merge plan {} B (skipped {})",
        items.0, items.1, run.read, run.restore, run.apply, run.merge, run.skipped
    );
}

fn within(what: &str, run: &Run) {
    for (name, peak) in [
        ("read", run.read),
        ("restore plan", run.restore),
        ("apply", run.apply),
        ("merge plan", run.merge),
    ] {
        assert!(
            peak <= BUDGET,
            "{what}: the {name} held {peak} B in small blocks at once, over the budget of {BUDGET} B"
        );
    }
}

// --- the tests --------------------------------------------------------------------------------

#[test]
fn the_file_the_board_was_run_with_stays_in_the_budget() {
    // `f7_m4.py seed`: 1 000 tasks, 200 events, 3 projects, 4 tags (527 KB)
    let bytes = file(1_000, 200, 3, 4);
    assert!(bytes.len() > 400_000, "{}", bytes.len());
    let result = run(&bytes, 2_048);
    show("seed", (1_000, 200), &result);
    within("the seed file", &result);
    assert_eq!(result.skipped, 1_200, "the same file again adds nothing");
}

#[test]
fn a_file_at_the_capacity_stays_in_the_budget() {
    let (tasks, events) = (P_CAPACITY.tasks as usize, P_CAPACITY.events as usize);
    let (projects, tags) = (P_CAPACITY.projects as usize, P_CAPACITY.tags as usize);
    let bytes = file(tasks, events, projects, tags);
    let result = run(&bytes, 2_048);
    show("capacity", (tasks, events), &result);
    within("the file at P_CAPACITY", &result);
    assert_eq!(result.skipped, tasks + events);
}

#[test]
fn what_is_held_in_small_blocks_does_not_grow_with_the_number_of_items() {
    let few = run(&file(100, 50, 3, 4), 2_048);
    let many = run(&file(2_000, 1_000, 3, 4), 2_048);
    show("few", (100, 50), &few);
    show("many", (2_000, 1_000), &many);
    for (name, few, many) in [
        ("read", few.read, many.read),
        ("restore plan", few.restore, many.restore),
        ("apply", few.apply, many.apply),
        ("merge plan", few.merge, many.merge),
    ] {
        assert!(
            many - few <= 1_024,
            "the {name} held {few} B for 150 items and {many} B for 3 000: it grows with the file"
        );
    }
}

#[test]
fn the_pieces_a_connection_gives_change_neither_the_result_nor_the_budget() {
    let bytes = file(300, 100, 3, 4);
    let whole = read(&bytes[..]).expect("it reads");
    for piece in [1, 7, 512, 2_048, bytes.len()] {
        let (got, peak) = peak_of(|| read(Pieces(&bytes, piece)).expect("it reads"));
        assert!(got == whole, "pieces of {piece} B changed the result");
        assert!(peak <= BUDGET, "pieces of {piece} B held {peak} B");
    }
}

/// The control: the way the file was held before (a `Vec` of records with their own `String`s)
/// breaks the budget by a large factor on the same input, so a pass above is not a blind counter.
#[test]
fn reading_the_tasks_into_a_vec_of_records_breaks_the_budget() {
    let tasks: Vec<Value> = (0..1_000).map(|n| task(n, 3, 4)).collect();
    let bytes = to_vec(&Value::Array(tasks)).expect("tasks");
    let (kept, peak) = peak_of(|| {
        nota_core::outlet::wire::json::from_slice::<Vec<TaskRecord>>(&bytes).expect("records")
    });
    println!("control: 1 000 records in a Vec held {peak} B in small blocks");
    assert_eq!(kept.len(), 1_000);
    assert!(
        peak > 10 * BUDGET,
        "the control held only {peak} B: the counter does not see the small blocks"
    );
}

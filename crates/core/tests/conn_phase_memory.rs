// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file
#![allow(unsafe_code)] // the counting allocator below: a test-only `GlobalAlloc` that delegates to `System`

//! What the App's work on one batch holds in the board's internal heap (the budget is the internal heap's, shared with the Wi-Fi driver).
//!
//! Every allocation of at most 2 048 bytes goes to the internal heap first on the board, and the Wi-Fi driver lives there.
//! These tests count the small blocks alive at once, by thread (a block costs its size rounded up to 4 plus 8 B, as in
//! `conv_memory.rs` and `import_memory.rs`), while the App plans the items of one batch of `K_CONN_BATCH` against an agenda
//! of 300 tasks, one item at a time and one record in flight, while it builds one push of `K_CONN_BATCH` creates from the
//! same agenda and while it settles the answer to it. The budget is 8 KiB each; a control shows that holding the batch as
//! a list of items breaks it.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use nota_core::agenda::journal::{
    apply, validate, BodyRow, LinkRow, Op, OriginRow, Record, SourceRow, Src, TaskRow,
};
use nota_core::agenda::model::Agenda;
use nota_core::connect::apply::{act, Act, Env};
use nota_core::connect::conv::{
    Batch, Batcher, Pushed, RemoteFields, RemoteItem, RemoteRef, RemoteReminder, When,
};
use nota_core::connect::phase::{Put, Settle};
use nota_core::connect::push::{self, Plan};
use nota_core::connect::{ConnSettings, ConnState, Epoch, Kind, ListChoice, Slot};
use nota_core::date::{CivilDate, Clock};
use nota_core::params::K_CONN_BATCH;
use nota_core::time::UnixSecs;

/// Allocations up to this size land in the internal heap first on the board.
const SMALL: usize = 2_048;
/// What a batch may hold in small blocks at one time.
const BUDGET: isize = 8 * 1_024;
const EPOCH: u32 = 0x3f9a_1c22;
const NOW: i64 = 1_790_000_000;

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

fn epoch() -> Epoch {
    Epoch::new(EPOCH).unwrap()
}

fn task(n: u32, linked: bool) -> TaskRow {
    TaskRow {
        id: n,
        body: BodyRow {
            title: format!("Planning meeting with the team {n}"),
            description: "Agenda: roadmap, hiring, the budget for next quarter.".to_owned(),
            project_id: 1,
            labels: vec![],
            priority: 0,
            due_date: None,
            due_time: None,
            zone: None,
            date_phrase: String::new(),
            date_origin: OriginRow::Unknown,
            reminders: vec![],
        },
        done: false,
        done_at: None,
        series: None,
        source: SourceRow::Page,
        created: 1_759_000_000,
        changed: 1_759_000_000,
        remote_id: String::new(),
        link: linked.then(|| LinkRow {
            c: Slot::Task.number(),
            e: epoch(),
            id: format!("{n:08x}-4f1c-49aa-9b21-0f6a3c1d{n:04x}"),
            v: format!("\"{n:016x}\""),
            ds: 1_759_000_000,
            h: String::new(),
            o: String::new(),
        }),
    }
}

/// 300 tasks: the first hundred linked, the rest waiting for a create.
fn agenda() -> Agenda {
    let mut agenda = Agenda::new();
    for n in 1..=300u32 {
        let record = Record::new(
            u64::from(n),
            1_759_000_000,
            Src::Page,
            Op::TaskSet {
                task: task(n, n <= 100),
            },
        );
        validate(&agenda, &record).expect("a good record");
        apply(&mut agenda, &record).expect("applies");
    }
    agenda
}

/// What a busy list's task looks like once the scanner has read it: a dozen strings.
fn remote(n: u32) -> RemoteItem {
    let mut link = RemoteRef::new(
        &format!("{n:08x}-4f1c-49aa-9b21-0f6a3c1d{n:04x}"),
        &format!("\"{:016x}\"", u64::from(n) + 1),
    );
    link.href = Some(format!(
        "/remote.php/dav/calendars/greg/tasks/{n:08x}-4f1c-49aa-9b21-0f6a3c1d{n:04x}.ics"
    ));
    let fields = RemoteFields {
        list: Some("L-default".to_owned()),
        title: format!("Planning meeting with the team {n} and more"),
        notes: "Agenda: roadmap, hiring, the budget for next quarter and the open questions."
            .to_owned(),
        due: Some(When {
            date: CivilDate::new(2027, 1 + (n % 12) as u8, 1 + (n % 28) as u8).unwrap(),
            time: Clock::new(9, 0),
            zone: Some("Europe/Berlin".to_owned()),
        }),
        tags: vec!["work".to_owned(), "team".to_owned()],
        reminders: vec![RemoteReminder::Before(15)],
        ..RemoteFields::default()
    };
    RemoteItem::new(link, fields)
}

fn env() -> Env<'static> {
    Env {
        slot: Slot::Task,
        kind: Kind::CalDav,
        epoch: epoch(),
        zone: "Europe/Berlin",
        now: UnixSecs::new(NOW),
        project: Some(1),
        first: false,
    }
}

/// What the App does with a batch: each item is decoded from the packed batch, planned against the agenda as it is, its
/// record encoded for the card, and let go before the next item.
fn plan_batch(agenda: &Agenda, batch: &Batch) -> usize {
    let mut records = 0;
    for (n, item) in batch.iter().enumerate() {
        let item = item.expect("an item");
        if let Act::Write(write) | Act::Tag(_, write) = act(agenda, &item, &env(), &[]) {
            let record = Record::new(n as u64 + 1, NOW, Src::Connector, write.op);
            records += nota_core::outlet::wire::json::to_vec(&record)
                .unwrap()
                .len();
        }
    }
    records
}

fn batch(first: u32) -> Batch {
    let mut batcher = Batcher::new();
    let mut full = None;
    for n in first..first + K_CONN_BATCH as u32 {
        full = batcher.push(&remote(n)).unwrap().or(full);
    }
    full.expect("the batch filled")
}

#[test]
fn planning_a_batch_item_by_item_holds_a_few_small_blocks() {
    let agenda = agenda();
    // half of them are changes of linked tasks, half new
    let batch = batch(91);
    let (bytes, peak, kept) = peak_and_kept(|| plan_batch(&agenda, &batch));
    assert!(bytes > 0);
    println!("plan: peak {peak} B");
    assert!(peak <= BUDGET, "peak {peak} B over the budget {BUDGET} B");
    assert!(kept <= 0, "nothing stays: {kept} B");
}

#[test]
fn the_same_batch_held_as_a_list_of_items_breaks_the_budget() {
    let (_, _, kept) = peak_and_kept(|| {
        (91..91 + K_CONN_BATCH as u32)
            .map(remote)
            .collect::<Vec<_>>()
            .leak()
            .len()
    });
    assert!(kept > BUDGET, "control: {kept} B");
}

fn plan_for(agenda: &Agenda) -> (ConnSettings, ConnState) {
    let settings = ConnSettings::new(Kind::Google, epoch());
    let mut state = ConnState::new(Kind::Google, epoch(), UnixSecs::new(NOW));
    state.lists.push(ListChoice {
        id: "L-default".to_owned(),
        name: "Tasks".to_owned(),
        project: 1,
        default: true,
        cursor: None,
    });
    let _ = agenda;
    (settings, state)
}

#[test]
fn building_a_push_and_settling_its_answer_hold_a_few_small_blocks() {
    let agenda = agenda();
    let (settings, state) = plan_for(&agenda);
    let plan = Plan {
        agenda: &agenda,
        state: &state,
        settings: &settings,
        slot: Slot::Task,
        now: Some(UnixSecs::new(NOW)),
        zone: "Europe/Berlin",
        skip: &[],
    };
    let (built, peak, _) = peak_and_kept(|| push::build(&plan).expect("a push"));
    assert_eq!(built.puts.len(), K_CONN_BATCH);
    println!("build: peak {peak} B");
    assert!(
        peak <= BUDGET,
        "build: peak {peak} B over the budget {BUDGET} B"
    );
    let confirmed: Vec<Pushed> = built
        .puts
        .iter()
        .map(|put| {
            let Put::Create { key, .. } = put.expect("a put") else {
                panic!("a create");
            };
            Pushed {
                key,
                remote: Some(RemoteRef::new("remote-id-0123456789abcdef", "\"v1\"")),
                occ: None,
            }
        })
        .collect();
    let answer = Settle {
        confirmed,
        refused: Vec::new(),
    };
    let (settled, peak, _) =
        peak_and_kept(|| push::settle(Slot::Task, epoch(), &built.notes, &answer));
    assert_eq!(settled.ops.len(), 1, "one link.set for the batch");
    println!("settle: peak {peak} B");
    assert!(
        peak <= BUDGET,
        "settle: peak {peak} B over the budget {BUDGET} B"
    );
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The outbox's files: appends, deliveries, the cap, withdrawals, the repairs of the
//! load, and a power cut at every write of each.

use nota_core::outlet::line::{Entry, Fact, Kind, Src};
use nota_core::outlet::state::Epoch;
use nota_core::outlet::wire::EventKind;
use nota_core::params::P_OUT_MAX;
use nota_core::UnixSecs;

use super::*;
use crate::memvfs::{MemVfs, Persistence};

const T: i64 = 1_793_541_731;
const EPOCH: Epoch = Epoch(0x3f9a_1c22);

fn ctx() -> LoadCtx {
    LoadCtx {
        journal_seq: 456,
        rec: 123,
        now: UnixSecs::new(T + 10_000),
        epoch: EPOCH,
    }
}

fn load(card: &mut MemVfs) -> Loaded {
    Outbox::load(card, &ctx(), &mut || {}).expect("an outbox loads")
}

fn task(j: u64, at: i64) -> Entry {
    Entry::event(
        EventKind::TaskChanged,
        Src::Journal(j),
        UnixSecs::new(T + at),
        None,
        format!(r#"{{"kind":"task.changed","data":{{"j":{j}}}}}"#),
    )
}

fn memo_line(kind: EventKind, memo: u32, at: i64) -> Entry {
    let fact = match kind {
        EventKind::MemoTranscribed => Fact::Transcribed,
        EventKind::MemoDeleted => Fact::Deleted,
        _ => Fact::Recorded,
    };
    Entry::event(
        kind,
        Src::Memo(memo, fact),
        UnixSecs::new(T + at),
        Some(memo),
        format!(r#"{{"memo":{memo}}}"#),
    )
}

fn audio(memo: u32) -> Entry {
    Entry::audio(memo, Some(1), 5_000, UnixSecs::new(T))
}

fn results(at: i64) -> Entry {
    Entry::results(UnixSecs::new(T + at), r#"{"batch":"b-1"}"#.to_owned())
}

fn tasks(count: u32) -> Vec<Entry> {
    (1..=count)
        .map(|j| task(u64::from(j), i64::from(j)))
        .collect()
}

fn marks(jseq: u64) -> Marks {
    Marks {
        jseq: Some(jseq),
        rec: None,
    }
}

fn add(card: &mut MemVfs, outbox: &mut Outbox, entries: &[Entry]) -> Vec<u32> {
    outbox
        .append(card, entries, marks(1_000), EPOCH)
        .expect("appends")
}

fn pending(outbox: &Outbox) -> Vec<u32> {
    outbox.index().iter().map(Item::n).collect()
}

/// A new outbox on an empty card holding `entries`.
fn holding(entries: &[Entry]) -> (MemVfs, Outbox) {
    let mut card = MemVfs::new();
    let mut outbox = load(&mut card).outbox;
    add(&mut card, &mut outbox, entries);
    (card, outbox)
}

fn file_len(card: &mut MemVfs) -> u64 {
    card.stat(OUTBOX_PATH).map_or(0, |s| s.size)
}

/// What every state of the card must satisfy: the index is what the file holds, the numbers rise
/// above `sent` up to `n`, and each pending line reads back.
fn coherent(card: &mut MemVfs, outbox: &Outbox, what: &str) {
    let state = outbox.state();
    let mut last = state.sent;
    for item in outbox.index().iter() {
        assert!(item.n() > last, "{what}: numbers rise above sent");
        last = item.n();
        let (n, _) = outbox
            .read_entry(card, item)
            .unwrap_or_else(|e| panic!("{what}: line {} reads: {e}", item.n()));
        assert_eq!(n, item.n(), "{what}");
    }
    assert!(last <= state.n, "{what}: no line past n");
    let size = file_len(card);
    assert!(
        outbox.index().bytes() <= size,
        "{what}: the file holds the index"
    );
}

/// The card cut after `cut` state changes, for every `cut`, with the card as the next start sees
/// it (what was synced, and everything written): `check(card, cut, finished)`.
fn sweep(
    before: &MemVfs,
    run: impl Fn(&mut MemVfs),
    mut check: impl FnMut(MemVfs, usize, bool),
) -> usize {
    let mut most = 0;
    for torn in [false, true] {
        for cut in 0.. {
            assert!(cut < 2_000, "the run never finished");
            let mut card = before.reboot(Persistence::Written);
            card.cut_power_after(cut, torn);
            run(&mut card);
            let finished = !card.is_dead();
            for keep in [Persistence::Synced, Persistence::Written] {
                check(card.reboot(keep), cut, finished);
            }
            if finished {
                most = most.max(cut);
                break;
            }
        }
    }
    most
}

// --- appending and loading ---------------------------------------------------------------------

#[test]
fn a_new_card_loads_an_empty_outbox_and_writes_nothing() {
    let mut card = MemVfs::new();
    let before = card.snapshot();
    let loaded = load(&mut card);
    assert_eq!(card.snapshot(), before);
    assert_eq!(loaded.notes, Notes::default());
    let state = loaded.outbox.state();
    assert_eq!(
        (state.n, state.sent, state.jseq, state.rec),
        (0, 0, 456, 123)
    );
    assert_eq!(state.epoch, EPOCH);
    assert_eq!(loaded.outbox.waiting(), 0);
}

#[test]
fn lines_are_numbered_from_the_state_and_survive_a_restart() {
    let (mut card, mut outbox) = holding(&[
        task(5, 1),
        memo_line(EventKind::MemoRecorded, 7, 2),
        audio(7),
    ]);
    assert_eq!(pending(&outbox), [1, 2, 3]);
    assert_eq!(add(&mut card, &mut outbox, &tasks(2)), [4, 5]);
    let kinds: Vec<Kind> = outbox.index().iter().map(Item::kind).collect();
    assert_eq!(
        &kinds[..3],
        [Kind::TaskChanged, Kind::MemoRecorded, Kind::Audio]
    );
    assert_eq!(outbox.state().jseq, 1_000);

    let mut reboot = card.reboot(Persistence::Synced);
    let loaded = load(&mut reboot);
    assert_eq!(loaded.notes, Notes::default());
    assert_eq!(loaded.outbox.index(), outbox.index());
    assert_eq!(loaded.outbox.state(), outbox.state());
    coherent(&mut reboot, &loaded.outbox, "restart");
    let item = loaded.outbox.index().items()[2];
    let (n, entry) = loaded.outbox.read_entry(&mut reboot, &item).unwrap();
    assert_eq!(
        (n, entry.kind, entry.memo, entry.size),
        (3, Kind::Audio, Some(7), 5_000)
    );
}

#[test]
fn an_append_is_one_write_and_one_sync() {
    let (mut card, mut outbox) = holding(&tasks(1));
    let before = card.events();
    add(&mut card, &mut outbox, &tasks(1));
    let one = card.events() - before;
    let before = card.events();
    add(&mut card, &mut outbox, &tasks(8));
    assert_eq!(
        card.events() - before,
        one,
        "eight lines cost what one costs"
    );
}

#[test]
fn the_marks_move_with_the_lines() {
    let (mut card, mut outbox) = holding(&tasks(1));
    let rec = Marks {
        jseq: Some(3),
        rec: Some(9),
    };
    outbox.append(&mut card, &[], rec, EPOCH).unwrap();
    // jseq is raised, never lowered; rec is set, it may go down.
    assert_eq!((outbox.state().jseq, outbox.state().rec), (1_000, 9));
    let rec = Marks {
        jseq: Some(2_000),
        rec: Some(4),
    };
    outbox.append(&mut card, &[], rec, EPOCH).unwrap();
    assert_eq!((outbox.state().jseq, outbox.state().rec), (2_000, 4));
    let loaded = load(&mut card.reboot(Persistence::Synced));
    assert_eq!(
        (loaded.outbox.state().jseq, loaded.outbox.state().rec),
        (2_000, 4)
    );
}

#[test]
fn an_entry_that_cannot_be_a_line_writes_nothing() {
    let (mut card, mut outbox) = holding(&tasks(1));
    let before = card.snapshot();
    let mut bad = task(9, 9);
    bad.json = "{oops".to_owned();
    let err = outbox
        .append(&mut card, &[task(8, 8), bad], marks(1_001), EPOCH)
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(card.snapshot(), before);
    assert_eq!((outbox.state().n, outbox.waiting()), (1, 1));
}

#[test]
fn a_power_cut_during_an_append_counts_all_its_lines_or_none() {
    let (before, _) = holding(&tasks(3));
    let mut seen = [false; 2];
    let cuts = sweep(
        &before,
        |card| {
            let mut outbox = load(card).outbox;
            let _ = outbox.append(card, &tasks(2), marks(1_001), EPOCH);
        },
        |mut card, cut, finished| {
            let loaded = load(&mut card);
            let mut outbox = loaded.outbox;
            assert!(
                !loaded.notes.state_lost && !loaded.notes.damaged,
                "cut {cut}"
            );
            coherent(&mut card, &outbox, &format!("cut {cut}"));
            let n = outbox.state().n;
            assert!(n == 3 || n == 5, "cut {cut}: {n} lines");
            assert_eq!(pending(&outbox).len() as u32, n, "cut {cut}");
            assert_eq!(
                outbox.state().jseq,
                if n == 5 { 1_001 } else { 1_000 },
                "cut {cut}"
            );
            assert!(
                !finished || n == 5,
                "cut {cut}: a finished append is counted"
            );
            seen[usize::from(n == 5)] = true;
            // Whatever the cut left, the outbox goes on and does not keep a line it did not count.
            let next = outbox
                .append(&mut card, &tasks(1), marks(1_002), EPOCH)
                .unwrap();
            assert_eq!(next, [n + 1], "cut {cut}");
            let mut again = card.reboot(Persistence::Synced);
            let again = load(&mut again);
            assert_eq!(again.outbox.index(), outbox.index(), "cut {cut}");
        },
    );
    assert!(seen[0] && seen[1], "both outcomes were seen");
    assert!(cuts >= 3, "the sweep cut {cuts} times");
}

#[test]
fn a_power_cut_in_the_very_first_append_leaves_an_empty_outbox_not_a_lost_state() {
    let before = MemVfs::new();
    sweep(
        &before,
        |card| {
            let mut outbox = load(card).outbox;
            let _ = outbox.append(card, &tasks(2), marks(1_001), EPOCH);
        },
        |mut card, cut, finished| {
            let loaded = load(&mut card);
            assert!(!loaded.notes.state_lost, "cut {cut}");
            let n = loaded.outbox.state().n;
            assert!(n == 0 || n == 2, "cut {cut}");
            assert!(!finished || n == 2, "cut {cut}");
            if n == 0 {
                assert!(
                    loaded.outbox.state().gap.is_none(),
                    "cut {cut}: nothing was lost"
                );
            }
        },
    );
}

// --- the repairs of the load ---------------------------------------------------------------

fn flip(card: &mut MemVfs, path: &str, at: usize) {
    let mut bytes = card.contents(path).expect("a file");
    bytes[at] ^= 0x01;
    card.put(path, &bytes);
}

fn line_start(card: &MemVfs, path: &str, line: usize) -> usize {
    let bytes = card.contents(path).expect("a file");
    let mut start = 0;
    for _ in 1..line {
        start += bytes[start..].iter().position(|&b| b == b'\n').unwrap() + 1;
    }
    start
}

#[test]
fn a_damaged_line_ends_the_outbox_there_and_the_gap_counts_the_loss() {
    let (mut card, outbox) = holding(&tasks(5));
    let at = line_start(&card, OUTBOX_PATH, 3) + 12;
    flip(&mut card, OUTBOX_PATH, at);
    drop(outbox);
    let loaded = load(&mut card);
    let outbox = loaded.outbox;
    assert!(loaded.notes.damaged);
    assert_eq!(pending(&outbox), [1, 2]);
    let gap = outbox.state().gap.expect("the loss is reported");
    assert_eq!(gap.dropped, Some(3), "lines 3, 4 and 5");
    assert!(!gap.lost);
    assert_eq!(outbox.state().n, 5, "numbers are not reused");
    assert_eq!(
        file_len(&mut card),
        outbox.index().bytes(),
        "the rest was rewritten"
    );
    coherent(&mut card, &outbox, "repaired");

    // The next start finds nothing more to repair and reports the loss once.
    let again = load(&mut card.reboot(Persistence::Synced));
    assert!(!again.notes.damaged);
    assert_eq!(again.outbox.state().gap, outbox.state().gap);
    assert_eq!(again.outbox.state().absent, 5);

    // Later lines go after the hole and are found too.
    let mut outbox = again.outbox;
    assert_eq!(add(&mut card, &mut outbox, &tasks(1)), [6]);
    let after = load(&mut card.reboot(Persistence::Synced));
    assert_eq!(pending(&after.outbox), [1, 2, 6]);
    assert_eq!(after.outbox.state().gap, outbox.state().gap);
}

#[test]
fn a_damaged_line_after_a_hole_says_unknown() {
    let (mut card, mut outbox) = holding(&[results(0), task(1, 1), task(2, 2), task(3, 3)]);
    // Line 1 is delivered out of order: the file is rewritten without it, numbers 2 to 4 remain.
    outbox
        .delivered(&mut card, &[1], UnixSecs::new(T), false)
        .unwrap();
    let mut outbox2 = outbox;
    outbox2
        .append(&mut card, &tasks(2), marks(1_001), EPOCH)
        .unwrap();
    // Lines 2, 3, 4, 5, 6 are in the file; hole it by removing 3 through the delivery of 3.
    outbox2
        .delivered(&mut card, &[3], UnixSecs::new(T), false)
        .unwrap();
    assert_eq!(pending(&outbox2), [2, 4, 5, 6]);
    let at = line_start(&card, OUTBOX_PATH, 3) + 12;
    flip(&mut card, OUTBOX_PATH, at);
    let loaded = load(&mut card.reboot(Persistence::Synced));
    assert_eq!(pending(&loaded.outbox), [2, 4]);
    let gap = loaded.outbox.state().gap.expect("a gap");
    assert_eq!(
        gap.dropped, None,
        "the numbers skipped make the count unknown"
    );
}

#[test]
fn an_unterminated_last_line_is_a_damaged_line() {
    let (mut card, outbox) = holding(&tasks(3));
    let bytes = card.contents(OUTBOX_PATH).unwrap();
    card.put(OUTBOX_PATH, &bytes[..bytes.len() - 1]);
    drop(outbox);
    let loaded = load(&mut card);
    assert_eq!(pending(&loaded.outbox), [1, 2]);
    assert_eq!(loaded.outbox.state().gap.unwrap().dropped, Some(1));
}

#[test]
fn a_lost_file_with_lines_counted_is_a_loss() {
    let (mut card, outbox) = holding(&tasks(4));
    drop(outbox);
    card.remove(OUTBOX_PATH).unwrap();
    let loaded = load(&mut card);
    assert!(loaded.notes.damaged);
    assert_eq!(loaded.outbox.waiting(), 0);
    assert_eq!(loaded.outbox.state().gap.unwrap().dropped, Some(4));
}

#[test]
fn a_lost_state_is_rebuilt_without_deriving_the_past_again() {
    let (mut card, mut outbox) = holding(&tasks(4));
    outbox
        .delivered(&mut card, &[1, 2, 3], UnixSecs::new(T), false)
        .unwrap();
    assert_eq!(outbox.state().sent, 3);
    drop(outbox);
    card.remove(STATE_PATH).unwrap();
    let mut late = ctx();
    late.journal_seq = 900;
    late.rec = 140;
    let loaded = Outbox::load(&mut card, &late, &mut || {}).unwrap();
    assert!(loaded.notes.state_lost);
    let mut outbox = loaded.outbox;
    let state = outbox.state();
    assert_eq!(
        (state.sent, state.jseq, state.rec, state.n),
        (0, 900, 140, 4)
    );
    let gap = state.gap.expect("a gap says why");
    assert!(gap.lost && gap.dropped.is_none());
    assert_eq!(pending(&outbox), [4], "the lines the file holds wait again");
    assert_eq!(add(&mut card, &mut outbox, &tasks(1)), [5], "numbers go on");

    let again = Outbox::load(&mut card.reboot(Persistence::Synced), &late, &mut || {}).unwrap();
    assert!(!again.notes.state_lost, "the rebuilt state was written");
    assert_eq!(again.outbox.state(), outbox.state());
}

#[test]
fn a_state_that_does_not_read_is_a_lost_state() {
    for junk in [
        &b"not json"[..],
        br#"{"v":2,"epoch":"1"}"#,
        b"",
        br#"{"v":1,"epoch":"zz"}"#,
    ] {
        let (mut card, outbox) = holding(&tasks(2));
        drop(outbox);
        card.put(STATE_PATH, junk);
        let loaded = load(&mut card);
        assert!(loaded.notes.state_lost, "{junk:?}");
        assert_eq!(pending(&loaded.outbox), [1, 2]);
    }
}

#[test]
fn a_state_without_any_lines_that_does_not_read_is_still_a_lost_state() {
    let mut card = MemVfs::new();
    card.create_dir(nota_core::card_root!()).unwrap();
    card.create_dir(OUT_DIR).unwrap();
    card.put(STATE_PATH, b"junk");
    let loaded = load(&mut card);
    assert!(loaded.notes.state_lost);
    assert_eq!(loaded.outbox.state().n, 0);
}

#[test]
fn lines_past_the_states_count_are_cut_off_quietly() {
    let (mut card, outbox) = holding(&tasks(3));
    drop(outbox);
    // An append that wrote its lines and not its state.
    let extra = nota_core::outlet::line::encode(4, &task(4, 4)).unwrap();
    let mut bytes = card.contents(OUTBOX_PATH).unwrap();
    bytes.extend_from_slice(extra.as_bytes());
    bytes.extend_from_slice(b"junk without a line end");
    card.put(OUTBOX_PATH, &bytes);
    let loaded = load(&mut card);
    assert!(loaded.notes.uncounted_cut && !loaded.notes.damaged);
    assert!(loaded.outbox.state().gap.is_none());
    assert_eq!(pending(&loaded.outbox), [1, 2, 3]);
    assert_eq!(file_len(&mut card), loaded.outbox.index().bytes());
}

#[test]
fn a_whole_temp_without_its_file_is_the_new_file() {
    let (mut card, outbox) = holding(&tasks(3));
    drop(outbox);
    let bytes = card.contents(OUTBOX_PATH).unwrap();
    card.remove(OUTBOX_PATH).unwrap();
    card.put(OUTBOX_TEMP_PATH, &bytes);
    let loaded = load(&mut card);
    assert_eq!(pending(&loaded.outbox), [1, 2, 3]);
    assert!(!loaded.notes.damaged);

    // A temp beside its file, or one that is cut, is removed.
    let mut card2 = card.reboot(Persistence::Synced);
    card2.put(OUTBOX_TEMP_PATH, &bytes[..bytes.len() / 2]);
    let loaded = load(&mut card2);
    assert_eq!(pending(&loaded.outbox), [1, 2, 3]);
    assert!(card2.stat(OUTBOX_TEMP_PATH).is_err());
}

#[test]
fn a_power_cut_during_the_repair_of_a_damaged_line_reports_the_loss_once() {
    let (mut before, outbox) = holding(&tasks(5));
    drop(outbox);
    let at = line_start(&before, OUTBOX_PATH, 3) + 12;
    flip(&mut before, OUTBOX_PATH, at);
    sweep(
        &before,
        |card| {
            let _ = Outbox::load(card, &ctx(), &mut || {});
        },
        |mut card, cut, _| {
            let mut loaded = load(&mut card);
            assert_eq!(pending(&loaded.outbox), [1, 2], "cut {cut}");
            let gap = loaded.outbox.state().gap.expect("the loss is reported");
            assert_eq!(gap.dropped, Some(3), "cut {cut}");
            coherent(&mut card, &loaded.outbox, &format!("cut {cut}"));
            // Another start finds the file clean and the loss counted once.
            let again = load(&mut card.reboot(Persistence::Synced));
            assert_eq!(
                again.outbox.state().gap,
                loaded.outbox.state().gap,
                "cut {cut}"
            );
            assert!(!again.notes.damaged, "cut {cut}");
            assert_eq!(
                add(&mut card, &mut loaded.outbox, &tasks(1)),
                [6],
                "cut {cut}"
            );
        },
    );
}

#[test]
fn a_power_cut_during_the_rebuild_of_a_lost_state_rebuilds_it_again_or_finished() {
    let (mut before, outbox) = holding(&tasks(3));
    drop(outbox);
    before.remove(STATE_PATH).unwrap();
    sweep(
        &before,
        |card| {
            let _ = Outbox::load(card, &ctx(), &mut || {});
        },
        |mut card, cut, finished| {
            let loaded = load(&mut card);
            assert_eq!(pending(&loaded.outbox), [1, 2, 3], "cut {cut}");
            let gap = loaded.outbox.state().gap.expect("a gap says why");
            assert!(gap.lost, "cut {cut}");
            assert!(!finished || !loaded.notes.state_lost, "cut {cut}");
        },
    );
}

// --- delivered -------------------------------------------------------------------------------

#[test]
fn a_delivery_moves_sent_and_records_the_result() {
    let (mut card, mut outbox) = holding(&tasks(10));
    let removed = outbox
        .delivered(&mut card, &[1, 2, 3], UnixSecs::new(T + 77), false)
        .unwrap();
    assert_eq!(removed, 3);
    assert_eq!(pending(&outbox), (4..=10).collect::<Vec<_>>());
    let state = outbox.state();
    assert_eq!(state.sent, 3);
    let last = state.last.delivery.expect("the last delivery");
    assert_eq!(last.at, T + 77);
    let reload = load(&mut card.reboot(Persistence::Synced)).outbox;
    assert_eq!(reload.state(), outbox.state());
    assert_eq!(reload.index().len(), 7);
}

#[test]
fn the_file_is_rewritten_when_delivered_lines_are_more_than_half_of_it() {
    let (mut card, mut outbox) = holding(&tasks(10));
    let full = file_len(&mut card);
    outbox
        .delivered(&mut card, &[1, 2, 3, 4], UnixSecs::new(T), false)
        .unwrap();
    assert_eq!(file_len(&mut card), full, "four of ten: the file stays");
    outbox
        .delivered(&mut card, &[5, 6], UnixSecs::new(T), false)
        .unwrap();
    assert!(file_len(&mut card) < full, "six of ten: rewritten");
    assert_eq!(file_len(&mut card), outbox.index().bytes());
    assert_eq!(pending(&outbox), [7, 8, 9, 10]);
    coherent(&mut card, &outbox, "rewritten");
    // The offsets in the index follow the rewrite.
    assert_eq!(outbox.index().items()[0].offset(), 0);
    let reload = load(&mut card.reboot(Persistence::Synced)).outbox;
    assert_eq!(reload.index(), outbox.index());
}

#[test]
fn the_file_is_removed_when_everything_is_delivered() {
    let (mut card, mut outbox) = holding(&tasks(4));
    outbox
        .delivered(&mut card, &[1, 2, 3, 4], UnixSecs::new(T), false)
        .unwrap();
    assert!(card.stat(OUTBOX_PATH).is_err());
    assert_eq!((outbox.state().sent, outbox.state().n), (4, 4));
    assert_eq!(outbox.waiting(), 0);
    let loaded = load(&mut card.reboot(Persistence::Synced));
    assert!(!loaded.notes.damaged, "delivered lines are not a loss");
    assert_eq!(loaded.outbox.state(), outbox.state());
    // The numbers go on, ids are not reused.
    let mut outbox = loaded.outbox;
    assert_eq!(add(&mut card, &mut outbox, &tasks(1)), [5]);
}

#[test]
fn a_priority_line_sent_ahead_of_older_ones_leaves_the_file_at_once() {
    let (mut card, mut outbox) = holding(&[task(1, 1), task(2, 2), results(3), task(3, 4)]);
    outbox
        .delivered(&mut card, &[3, 1], UnixSecs::new(T), false)
        .unwrap();
    assert_eq!(pending(&outbox), [2, 4]);
    assert_eq!(outbox.state().sent, 1, "line 2 still waits");
    assert_eq!(file_len(&mut card), outbox.index().bytes(), "rewritten");
    let reload = load(&mut card.reboot(Persistence::Synced));
    assert_eq!(
        pending(&reload.outbox),
        [2, 4],
        "the result is not sent again"
    );
    assert!(!reload.notes.damaged);
}

#[test]
fn a_gap_is_cleared_by_the_delivery_that_carried_it() {
    let (mut card, mut outbox) = holding(&tasks(3));
    outbox
        .update_state(&mut card, |s| {
            s.add_gap(40, UnixSecs::new(T), UnixSecs::new(T + 60));
        })
        .unwrap();
    outbox
        .delivered(&mut card, &[1], UnixSecs::new(T), false)
        .unwrap();
    assert!(outbox.state().gap.is_some(), "not carried");
    outbox
        .delivered(&mut card, &[2], UnixSecs::new(T), true)
        .unwrap();
    assert!(outbox.state().gap.is_none());
}

#[test]
fn a_power_cut_during_a_delivery_loses_no_line_and_resends_at_most_the_batch() {
    let (before, _) = holding(&tasks(6));
    let mut seen = [false; 2];
    sweep(
        &before,
        |card| {
            let mut outbox = load(card).outbox;
            let _ = outbox.delivered(card, &[1, 2, 3, 4], UnixSecs::new(T), false);
        },
        |mut card, cut, finished| {
            let loaded = load(&mut card);
            let outbox = loaded.outbox;
            assert!(
                !loaded.notes.state_lost && !loaded.notes.damaged,
                "cut {cut}"
            );
            coherent(&mut card, &outbox, &format!("cut {cut}"));
            let waiting = pending(&outbox);
            assert!(
                waiting == [1, 2, 3, 4, 5, 6] || waiting == [5, 6],
                "cut {cut}: {waiting:?}"
            );
            assert!(!finished || waiting == [5, 6], "cut {cut}");
            seen[usize::from(waiting.len() == 2)] = true;
            if waiting.len() == 2 {
                assert_eq!(outbox.state().sent, 4, "cut {cut}");
            }
        },
    );
    assert!(seen[0] && seen[1]);
}

#[test]
fn a_power_cut_during_the_rewrite_of_a_delivery_keeps_every_waiting_line() {
    let (before, _) = holding(&[task(1, 1), task(2, 2), results(3), task(3, 4)]);
    let mut seen = [false; 2];
    sweep(
        &before,
        |card| {
            let mut outbox = load(card).outbox;
            let _ = outbox.delivered(card, &[3, 1], UnixSecs::new(T), false);
        },
        |mut card, cut, finished| {
            let outbox = load(&mut card).outbox;
            coherent(&mut card, &outbox, &format!("cut {cut}"));
            let waiting = pending(&outbox);
            // Before the state was written all four wait; after, the two delivered are gone, and
            // a cut between the state and the rewrite sends the result once more (at-least-once).
            assert!(
                waiting == [1, 2, 3, 4] || waiting == [2, 4] || waiting == [2, 3, 4],
                "cut {cut}: {waiting:?}"
            );
            assert!(!finished || waiting == [2, 4], "cut {cut}");
            seen[usize::from(waiting.len() < 4)] = true;
        },
    );
    assert!(seen[0] && seen[1]);
}

// --- the cap ---------------------------------------------------------------------------------

#[test]
fn a_full_outbox_skips_the_oldest_into_the_gap() {
    let cap = P_OUT_MAX.events;
    let (mut card, mut outbox) = holding(&tasks(cap));
    assert_eq!(outbox.waiting(), cap);
    assert!(outbox.state().gap.is_none());
    let more: Vec<Entry> = (1..=5)
        .map(|k| task(u64::from(cap + k), 5_000 + i64::from(k)))
        .collect();
    add(&mut card, &mut outbox, &more);
    assert_eq!(outbox.waiting(), cap, "still at the cap");
    assert_eq!(
        outbox.index().first_n(),
        Some(6),
        "lines 1 to 5 were skipped"
    );
    let state = outbox.state();
    assert_eq!(state.sent, 5);
    let gap = state.gap.expect("the loss is reported");
    assert_eq!(gap.dropped, Some(5));
    // The span is the time of the skipped events.
    assert_eq!((gap.from, gap.to), (T + 1, T + 5));
    let record = state.gap_record().expect("heads the next delivery");
    assert_eq!(record.dropped, 5);
    coherent(&mut card, &outbox, "cap");

    // A second overflow adds to the gap that no delivery carried yet and widens it.
    add(&mut card, &mut outbox, &tasks(2));
    let gap = outbox.state().gap.unwrap();
    assert_eq!(gap.dropped, Some(7));
    assert_eq!((gap.from, gap.to), (T + 1, T + 7));

    let reload = load(&mut card.reboot(Persistence::Synced));
    assert_eq!(reload.outbox.state(), outbox.state());
    assert_eq!(reload.outbox.index(), outbox.index());
    assert!(!reload.notes.damaged);
    // The skipped lines are not a loss to the load: sent was moved past them.
    assert_eq!(reload.notes.dropped, 0);
}

#[test]
fn a_full_outbox_in_bytes_skips_the_oldest_too() {
    let big = |j: u64| {
        let mut entry = task(j, j as i64);
        entry.json = format!(r#"{{"text":"{}"}}"#, "x".repeat(200 * 1024));
        entry
    };
    let (mut card, mut outbox) = holding(&[]);
    let lines: Vec<Entry> = (1..=21).map(big).collect();
    add(&mut card, &mut outbox, &lines);
    // 4 MiB hold 20 lines of 200 KiB and a bit.
    assert_eq!(outbox.waiting(), 20);
    assert_eq!(outbox.state().gap.unwrap().dropped, Some(1));
    assert!(outbox.index().bytes() <= P_OUT_MAX.bytes.get());
    coherent(&mut card, &outbox, "bytes");
}

#[test]
fn a_file_found_over_the_cap_is_trimmed_at_the_load() {
    let cap = P_OUT_MAX.events;
    let (mut card, outbox) = holding(&[]);
    let mut state = outbox.state().clone();
    drop(outbox);
    // A file that holds more than the cap, as a start after an append cut in its trimming finds it.
    let mut bytes = Vec::new();
    for n in 1..=cap + 3 {
        let line = nota_core::outlet::line::encode(n, &task(u64::from(n), i64::from(n))).unwrap();
        bytes.extend_from_slice(line.as_bytes());
    }
    card.put(OUTBOX_PATH, &bytes);
    state.n = cap + 3;
    card.put(STATE_PATH, &state.encode());
    let loaded = load(&mut card);
    assert_eq!(loaded.notes.dropped, 3);
    assert_eq!(loaded.outbox.waiting(), cap);
    assert_eq!(loaded.outbox.state().gap.unwrap().dropped, Some(3));
    assert_eq!(loaded.outbox.state().sent, 3);
}

#[test]
fn a_power_cut_while_trimming_skips_the_oldest_or_none() {
    let cap = P_OUT_MAX.events;
    let (before, _) = holding(&tasks(cap - 1));
    let mut seen = [false; 2];
    sweep(
        &before,
        |card| {
            let mut outbox = load(card).outbox;
            let _ = outbox.append(card, &tasks(3), marks(1_001), EPOCH);
        },
        |mut card, cut, finished| {
            let loaded = load(&mut card);
            let outbox = loaded.outbox;
            coherent(&mut card, &outbox, &format!("cut {cut}"));
            let n = outbox.state().n;
            assert!(n == cap - 1 || n == cap + 2, "cut {cut}: {n}");
            if n == cap + 2 {
                assert_eq!(outbox.waiting(), cap, "cut {cut}");
                assert_eq!(outbox.state().gap.unwrap().dropped, Some(2), "cut {cut}");
            } else {
                assert!(outbox.state().gap.is_none(), "cut {cut}");
            }
            assert!(!finished || n == cap + 2);
            seen[usize::from(n == cap + 2)] = true;
        },
    );
    assert!(seen[0] && seen[1]);
}

// --- withdrawing, audio, clearing ---------------------------------------------------------

fn memo_outbox() -> (MemVfs, Outbox) {
    holding(&[
        task(1, 1),
        memo_line(EventKind::MemoRecorded, 7, 2),
        audio(7),
        memo_line(EventKind::MemoRecorded, 8, 3),
        memo_line(EventKind::MemoTranscribed, 7, 4),
        task(2, 5),
        memo_line(EventKind::MemoOrganised, 7, 6),
    ])
}

#[test]
fn a_withdrawn_memos_lines_and_audio_are_never_sent_but_its_tasks_are() {
    let (mut card, mut outbox) = memo_outbox();
    let removed = outbox.withdraw(&mut card, 7).unwrap();
    assert_eq!(removed, 4, "recorded, audio, transcribed, organised");
    assert_eq!(pending(&outbox), [1, 4, 6]);
    assert_eq!(outbox.state().sent, 0);
    assert!(
        outbox.state().gone.is_empty(),
        "forgotten once the file is rewritten"
    );
    assert_eq!(file_len(&mut card), outbox.index().bytes());
    let deleted = memo_line(EventKind::MemoDeleted, 7, 7);
    outbox
        .append(&mut card, &[deleted], marks(1_001), EPOCH)
        .unwrap();
    assert_eq!(pending(&outbox), [1, 4, 6, 8]);
    assert!(outbox.index().has(7, Kind::MemoDeleted));
    let reload = load(&mut card.reboot(Persistence::Synced)).outbox;
    assert_eq!(reload.index(), outbox.index());
    // A memo with nothing waiting is no change.
    let before = card.snapshot();
    assert_eq!(outbox.withdraw(&mut card, 99).unwrap(), 0);
    assert_eq!(outbox.withdraw(&mut card, 7).unwrap(), 0);
    assert_eq!(card.snapshot(), before);
}

#[test]
fn a_memo_number_used_again_is_not_withdrawn() {
    let (mut card, mut outbox) = memo_outbox();
    outbox.withdraw(&mut card, 7).unwrap();
    let again = memo_line(EventKind::MemoRecorded, 7, 20);
    outbox
        .append(&mut card, &[again], marks(1_001), EPOCH)
        .unwrap();
    assert!(outbox.index().has(7, Kind::MemoRecorded));
    let reload = load(&mut card.reboot(Persistence::Synced)).outbox;
    assert!(reload.index().has(7, Kind::MemoRecorded));
}

#[test]
fn a_withdrawal_that_empties_the_outbox_removes_the_file() {
    let (mut card, mut outbox) = holding(&[memo_line(EventKind::MemoRecorded, 7, 2), audio(7)]);
    assert_eq!(outbox.withdraw(&mut card, 7).unwrap(), 2);
    assert!(card.stat(OUTBOX_PATH).is_err());
    assert_eq!((outbox.state().sent, outbox.state().n), (2, 2));
}

#[test]
fn a_power_cut_during_a_withdrawal_removes_the_memos_lines_whole_or_not_at_all() {
    let (before, _) = memo_outbox();
    let mut seen = [false; 2];
    sweep(
        &before,
        |card| {
            let mut outbox = load(card).outbox;
            let _ = outbox.withdraw(card, 7);
        },
        |mut card, cut, finished| {
            let loaded = load(&mut card);
            let outbox = loaded.outbox;
            assert!(
                !loaded.notes.state_lost && !loaded.notes.damaged,
                "cut {cut}"
            );
            coherent(&mut card, &outbox, &format!("cut {cut}"));
            let waiting = pending(&outbox);
            assert!(
                waiting == [1, 2, 3, 4, 5, 6, 7] || waiting == [1, 4, 6],
                "cut {cut}: {waiting:?}"
            );
            assert!(!finished || waiting == [1, 4, 6], "cut {cut}");
            // The load finished what the cut left.
            assert!(outbox.state().gone.is_empty(), "cut {cut}");
            let on_card = card.contents(OUTBOX_PATH).unwrap_or_default();
            let text = String::from_utf8_lossy(&on_card);
            if waiting.len() == 3 {
                assert!(
                    !text.contains(r#""memo":7"#),
                    "cut {cut}: the memo's lines are gone"
                );
            }
            seen[usize::from(waiting.len() == 3)] = true;
        },
    );
    assert!(seen[0] && seen[1]);
}

#[test]
fn a_cut_withdrawal_is_finished_by_the_load_before_new_lines() {
    let (mut card, mut outbox) = memo_outbox();
    // The state said gone, the file was not rewritten yet.
    outbox.update_state(&mut card, |s| s.withdraw(7)).unwrap();
    drop(outbox);
    let loaded = load(&mut card);
    assert_eq!(pending(&loaded.outbox), [1, 4, 6]);
    assert!(loaded.outbox.state().gone.is_empty());
    let on_card = card.contents(OUTBOX_PATH).unwrap();
    assert!(!String::from_utf8_lossy(&on_card).contains(r#""memo":7"#));
}

#[test]
fn turning_send_audio_off_drops_the_waiting_audio_entries() {
    let (mut card, mut outbox) = holding(&[
        task(1, 1),
        memo_line(EventKind::MemoRecorded, 7, 2),
        audio(7),
        memo_line(EventKind::MemoRecorded, 8, 3),
        audio(8),
    ]);
    assert_eq!(outbox.drop_audio(&mut card).unwrap(), 2);
    assert_eq!(pending(&outbox), [1, 2, 4]);
    assert_eq!(file_len(&mut card), outbox.index().bytes());
    assert_eq!(outbox.drop_audio(&mut card).unwrap(), 0);
    let reload = load(&mut card.reboot(Persistence::Synced)).outbox;
    assert_eq!(reload.index(), outbox.index());
    assert_eq!(reload.index().count_kind(Kind::Audio), 0);
}

#[test]
fn clearing_leaves_nothing_waiting_and_no_gap() {
    let (mut card, mut outbox) = holding(&tasks(5));
    outbox
        .update_state(&mut card, |s| {
            s.add_gap(9, UnixSecs::new(T), UnixSecs::new(T));
            s.pulled(UnixSecs::new(T + 5));
        })
        .unwrap();
    outbox.clear(&mut card).unwrap();
    assert_eq!(outbox.waiting(), 0);
    assert!(card.stat(OUTBOX_PATH).is_err());
    let state = outbox.state();
    assert_eq!((state.sent, state.n), (5, 5));
    assert!(state.gap.is_none());
    assert!(state.last.pull.is_some(), "the rest of the state stays");
    let loaded = load(&mut card.reboot(Persistence::Synced));
    assert!(!loaded.notes.damaged);
    assert_eq!(loaded.outbox.state(), outbox.state());
}

#[test]
fn a_power_cut_while_clearing_clears_all_or_nothing() {
    let (before, _) = holding(&tasks(5));
    let mut seen = [false; 2];
    sweep(
        &before,
        |card| {
            let mut outbox = load(card).outbox;
            let _ = outbox.clear(card);
        },
        |mut card, cut, finished| {
            let loaded = load(&mut card);
            assert!(!loaded.notes.state_lost, "cut {cut}");
            coherent(&mut card, &loaded.outbox, &format!("cut {cut}"));
            let n = loaded.outbox.waiting();
            assert!(n == 5 || n == 0, "cut {cut}: {n}");
            assert!(!finished || n == 0, "cut {cut}");
            seen[usize::from(n == 0)] = true;
        },
    );
    assert!(seen[0] && seen[1]);
}

// --- the state --------------------------------------------------------------------------------

#[test]
fn a_zero_epoch_is_replaced_before_anything_was_sent() {
    let mut card = MemVfs::new();
    let mut zero = ctx();
    zero.epoch = Epoch(0);
    let mut outbox = Outbox::load(&mut card, &zero, &mut || {}).unwrap().outbox;
    outbox
        .append(&mut card, &tasks(2), marks(1_001), Epoch(0))
        .unwrap();
    assert!(outbox.state().epoch.is_zero());
    assert!(outbox.draw_epoch(&mut card, EPOCH).unwrap());
    assert_eq!(outbox.state().epoch, EPOCH);
    assert!(
        !outbox.draw_epoch(&mut card, Epoch(5)).unwrap(),
        "drawn once"
    );
    let loaded = load(&mut card.reboot(Persistence::Synced));
    assert_eq!(loaded.outbox.state().epoch, EPOCH);

    // After a delivery the epoch is the ids' and stays.
    let mut sent = Outbox::load(&mut MemVfs::new(), &zero, &mut || {})
        .unwrap()
        .outbox;
    let mut card = MemVfs::new();
    sent.append(&mut card, &tasks(1), marks(1), Epoch(0))
        .unwrap();
    sent.update_state(&mut card, |s| s.sent = 1).unwrap();
    assert!(!sent.draw_epoch(&mut card, EPOCH).unwrap());
    assert!(sent.state().epoch.is_zero());
}

#[test]
fn the_epoch_of_the_first_append_is_kept() {
    let mut card = MemVfs::new();
    let mut zero = ctx();
    zero.epoch = Epoch(0);
    let mut outbox = Outbox::load(&mut card, &zero, &mut || {}).unwrap().outbox;
    outbox
        .append(&mut card, &tasks(1), marks(1_001), EPOCH)
        .unwrap();
    assert_eq!(outbox.state().epoch, EPOCH);
    outbox
        .append(&mut card, &tasks(1), marks(1_002), Epoch(7))
        .unwrap();
    assert_eq!(outbox.state().epoch, EPOCH);
}

#[test]
fn the_other_state_changes_are_written_whole() {
    let (mut card, mut outbox) = holding(&tasks(2));
    outbox
        .update_state(&mut card, |s| {
            s.command_applied("b-18", 3);
            s.pulled(UnixSecs::new(T + 9));
            s.batch_done("b-17");
        })
        .unwrap();
    let before = card.snapshot();
    outbox.update_state(&mut card, |_| {}).unwrap();
    assert_eq!(card.snapshot(), before, "no change, no write");
    let reload = load(&mut card.reboot(Persistence::Synced)).outbox;
    assert_eq!(reload.state(), outbox.state());
    assert_eq!(reload.state().pull_after(), Some("b-17"));
}

#[test]
fn an_index_record_is_at_most_24_bytes_and_the_cap_costs_48_kb() {
    assert!(std::mem::size_of::<Item>() <= 24);
    assert!(P_OUT_MAX.events as usize * std::mem::size_of::<Item>() <= 48_000);
}

#[test]
fn a_lines_content_is_read_back_from_the_card() {
    let (mut card, outbox) = holding(&[task(5, 1), results(2)]);
    let items = outbox.index().items().to_vec();
    let (n, entry) = outbox.read_entry(&mut card, &items[1]).unwrap();
    assert_eq!((n, entry.kind), (2, Kind::CommandResult));
    assert_eq!(entry.json, r#"{"batch":"b-1"}"#);
    // The card does not hold what the index says.
    let at = line_start(&card, OUTBOX_PATH, 2) + 12;
    flip(&mut card, OUTBOX_PATH, at);
    let err = outbox.read_entry(&mut card, &items[1]).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn the_files_are_the_planned_ones() {
    let (mut card, _) = holding(&tasks(1));
    assert_eq!(card.list_names(OUT_DIR).unwrap().len(), 2);
    assert!(card.stat(OUTBOX_PATH).is_ok() && card.stat(STATE_PATH).is_ok());
    assert!(OUTBOX_PATH.ends_with("OUT/OUTBOX.JSL") && STATE_PATH.ends_with("OUT/STATE.JSN"));
    let state = card.contents(STATE_PATH).unwrap();
    assert!(state.starts_with(br#"{"v":1,"epoch":"3f9a1c22","n":1,"#));
}

#[test]
fn an_audio_entry_behind_its_recorded_line_in_one_append_names_that_lines_number() {
    let (mut card, mut outbox) = holding(&[task(5, 1)]);
    let batch = [
        memo_line(EventKind::MemoRecorded, 7, 2),
        Entry::audio(7, None, 5_000, UnixSecs::new(T)),
        memo_line(EventKind::MemoRecorded, 8, 3),
        Entry::audio(8, None, 5_000, UnixSecs::new(T)),
        // another memo's line is no tie, and an entry that names a number already keeps it
        Entry::audio(9, None, 5_000, UnixSecs::new(T)),
        Entry::audio(7, Some(1), 5_000, UnixSecs::new(T)),
    ];
    assert_eq!(add(&mut card, &mut outbox, &batch), [2, 3, 4, 5, 6, 7]);
    let json: Vec<(u32, String)> = outbox
        .index()
        .iter()
        .filter(|item| item.kind() == Kind::Audio)
        .map(|item| {
            let (n, entry) = outbox.read_entry(&mut card, item).unwrap();
            (n, entry.json)
        })
        .collect();
    assert_eq!(
        json,
        [
            (3, "2".to_owned()),
            (5, "4".to_owned()),
            (6, "null".to_owned()),
            (7, "1".to_owned())
        ]
    );
}

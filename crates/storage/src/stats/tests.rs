// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `STATS.JSN` on the card: the read, the order, the damaged file and the power cut.

use nota_core::app::Counted;
use nota_core::stats::SyncKind;
use nota_core::usage::{Month, Usage};
use nota_core::UnixSecs;

use super::*;
use crate::memvfs::{MemVfs, Persistence};

fn month() -> Month {
    Month::new(2026, 11).unwrap()
}

fn add(seconds: u64) -> StatsStore {
    StatsStore::Add(Counted {
        month: month(),
        usage: Usage::transcribed(seconds),
    })
}

fn stamp(kind: SyncKind, at: i64) -> StatsStore {
    StatsStore::Stamp(kind, UnixSecs::new(at))
}

#[test]
fn a_card_without_the_file_reads_empty_and_a_read_writes_nothing() {
    let mut card = MemVfs::new();
    let before = card.snapshot();
    let read = read(&mut card).unwrap();
    assert_eq!(
        read,
        Read {
            stats: Stats::new(),
            damaged: false
        }
    );
    assert_eq!(card.snapshot(), before);
}

#[test]
fn orders_add_up_and_survive_a_reboot() {
    let mut card = MemVfs::new();
    assert!(
        !run(&mut card, &add(60)).unwrap(),
        "the first order makes NOTA"
    );
    run(&mut card, &add(30)).unwrap();
    run(&mut card, &stamp(SyncKind::Clock, 1_800_000_000)).unwrap();
    run(&mut card, &stamp(SyncKind::Tx, 1_800_000_100)).unwrap();
    run(&mut card, &stamp(SyncKind::Clock, 1_800_000_200)).unwrap();
    let mut card = card.reboot(Persistence::Synced);
    let Read { stats, damaged } = read(&mut card).unwrap();
    assert!(!damaged);
    assert_eq!(stats.months.month(month()).tx_s, 90);
    assert_eq!(stats.clock(), Some(UnixSecs::new(1_800_000_200)));
    assert_eq!(stats.tx(), Some(UnixSecs::new(1_800_000_100)));
    assert!(
        card.contents(STATS_TEMP_PATH).is_none(),
        "no temp file stays"
    );
}

#[test]
fn a_damaged_file_starts_empty_is_said_so_and_is_replaced_by_the_next_order() {
    let damaged = [
        &b""[..],
        b"{",
        br#"{"v":1,"months":[{"m":"2026-13"}]}"#,
        br#"{"v":2}"#,
        br#"{"months":[]}"#,
        &[0xff, 0xfe, 0x00],
    ];
    for bytes in damaged {
        let mut card = MemVfs::new();
        card.put(STATS_PATH, bytes);
        let found = read(&mut card).unwrap();
        assert_eq!(
            found,
            Read {
                stats: Stats::new(),
                damaged: true
            },
            "{bytes:?}"
        );
        assert!(run(&mut card, &add(5)).unwrap(), "{bytes:?}");
        let found = read(&mut card).unwrap();
        assert!(!found.damaged);
        assert_eq!(found.stats.months.month(month()).tx_s, 5, "{bytes:?}");
    }
}

#[test]
fn the_read_order_changes_nothing_and_says_whether_the_file_is_damaged() {
    // The `COSTS ›` card's query; the store answers it with `read`
    let mut card = MemVfs::new();
    run(&mut card, &add(60)).unwrap();
    let before = card.snapshot();
    assert!(!run(&mut card, &StatsStore::Read).unwrap());
    assert_eq!(card.snapshot(), before, "nothing written");
    card.put(STATS_PATH, b"not json");
    let damaged = card.snapshot();
    assert!(run(&mut card, &StatsStore::Read).unwrap());
    assert_eq!(
        card.snapshot(),
        damaged,
        "a damaged file is left for the next write"
    );
}

#[test]
fn a_file_larger_than_ours_is_damaged() {
    let mut card = MemVfs::new();
    card.put(STATS_PATH, &vec![b' '; STATS_READ_MAX as usize + 1]);
    assert!(read(&mut card).unwrap().damaged);
}

#[test]
fn a_card_that_fails_is_an_error_not_an_empty_file() {
    let mut card = MemVfs::new();
    run(&mut card, &add(5)).unwrap();
    card.cut_power();
    assert!(read(&mut card).is_err());
    assert!(run(&mut card, &add(5)).is_err());
}

#[test]
fn a_whole_temp_without_its_file_is_promoted_and_any_other_temp_is_removed() {
    let mut stats = Stats::new();
    stats.add(month(), &Usage::transcribed(7));

    let mut card = MemVfs::new();
    card.put(STATS_TEMP_PATH, &stats.encode());
    assert_eq!(read(&mut card).unwrap().stats, stats);
    assert!(card.contents(STATS_TEMP_PATH).is_none());
    assert!(card.contents(STATS_PATH).is_some());

    // the old file is still there: the temp is a write that never finished
    let mut card = MemVfs::new();
    card.put(STATS_PATH, &Stats::new().encode());
    card.put(STATS_TEMP_PATH, &stats.encode());
    assert_eq!(read(&mut card).unwrap().stats, Stats::new());
    assert!(card.contents(STATS_TEMP_PATH).is_none());

    // a torn temp without a file is nothing
    let mut card = MemVfs::new();
    card.put(STATS_TEMP_PATH, &stats.encode()[..10]);
    assert_eq!(read(&mut card).unwrap().stats, Stats::new());
    assert!(card.contents(STATS_TEMP_PATH).is_none());
}

#[test]
fn a_power_cut_at_every_write_keeps_the_old_counts_or_has_the_new_ones() {
    let mut before = MemVfs::new();
    run(&mut before, &add(60)).unwrap();
    run(&mut before, &stamp(SyncKind::Clock, 1_800_000_000)).unwrap();
    for torn in [false, true] {
        for cut in 0.. {
            assert!(cut < 200, "the order never finished");
            let mut card = before.reboot(Persistence::Written);
            card.cut_power_after(cut, torn);
            let done = run(&mut card, &add(30)).is_ok();
            for keep in [Persistence::Synced, Persistence::Written] {
                let found = read(&mut card.reboot(keep)).unwrap();
                assert!(!found.damaged, "cut {cut}, torn {torn}");
                let seconds = found.stats.months.month(month()).tx_s;
                assert!(
                    seconds == 60 || seconds == 90,
                    "cut {cut}, torn {torn}: {seconds}"
                );
                assert_eq!(found.stats.clock(), Some(UnixSecs::new(1_800_000_000)));
                if done {
                    assert_eq!(seconds, 90);
                }
            }
            if done {
                break;
            }
        }
    }
}

#[test]
fn the_organise_time_is_set_replaced_and_kept_beside_the_rest() {
    let mut card = MemVfs::new();
    assert_eq!(read(&mut card).unwrap().stats.org_since(), None);
    run(&mut card, &add(60)).unwrap();
    run(
        &mut card,
        &StatsStore::OrgSince(UnixSecs::new(1_800_000_000)),
    )
    .unwrap();
    run(&mut card, &stamp(SyncKind::Tx, 5)).unwrap();
    let stats = read(&mut card).unwrap().stats;
    assert_eq!(stats.org_since(), Some(UnixSecs::new(1_800_000_000)));
    assert_eq!(stats.months.month(month()).tx_s, 60);
    run(
        &mut card,
        &StatsStore::OrgSince(UnixSecs::new(1_800_000_500)),
    )
    .unwrap();
    let stats = read(&mut card).unwrap().stats;
    assert_eq!(stats.org_since(), Some(UnixSecs::new(1_800_000_500)));
    assert_eq!(stats.tx(), Some(UnixSecs::new(5)));
}

#[test]
fn the_last_status_is_merged_and_kept_beside_the_rest() {
    use nota_core::stats::LastStatus;
    use nota_core::transcribe::session::{FailureClass, LastFailure};
    let mut card = MemVfs::new();
    assert!(read(&mut card).unwrap().stats.last_status().is_empty());
    run(&mut card, &add(60)).unwrap();
    let done = LastStatus {
        tx_done: Some(UnixSecs::new(1_800_000_000)),
        ..LastStatus::default()
    };
    run(&mut card, &StatsStore::Last(done)).unwrap();
    let failed = LastStatus {
        tx_failure: Some(LastFailure {
            class: FailureClass::Transient,
            at: Some(UnixSecs::new(1_800_000_100)),
        }),
        ..LastStatus::default()
    };
    run(&mut card, &StatsStore::Last(failed)).unwrap();
    let stats = read(&mut card).unwrap().stats;
    assert_eq!(stats.last_status(), done.over(failed));
    assert_eq!(stats.months.month(month()).tx_s, 60);
}

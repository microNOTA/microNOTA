// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The statistics' months: the local month,
//! the rows that hold what has no month, the fold of the months past `P_COST_MONTHS`.

use nota_core::params::P_COST_MONTHS;
use nota_core::recording::{Meta, RecordingId, PCM_BYTES_PER_SEC, WAV_HEADER_LEN};
use nota_core::settings::ZoneName;
use nota_core::time::{LocalTime, UnixSecs};
use nota_core::tz::{unix_from_civil, TzRule, UTC};
use nota_core::usage::{Month, Months, Prices, Usage};

use super::*;

fn at(y: u16, m: u8, d: u8, h: u8, min: u8) -> UnixSecs {
    unix_from_civil(&LocalTime::new(y, m, d, h, min, 0).expect("a date"))
}

fn month(y: u16, m: u8) -> Month {
    Month::new(y, m).expect("a month")
}

fn memo(n: u32, recorded: Option<UnixSecs>, secs: u64) -> Meta {
    Meta::new(
        RecordingId::new(n).expect("an id"),
        WAV_HEADER_LEN + secs * PCM_BYTES_PER_SEC,
        recorded,
    )
    .expect("a recording")
}

fn built(usage: &Months, tasks: &[TaskDate], memos: &[Meta], rule: &TzRule) -> Statistics {
    Statistics::build(usage, tasks, memos, rule, Prices::REFERENCE)
}

fn row(stats: &Statistics, m: Month) -> &Stat {
    &stats
        .months
        .iter()
        .find(|(month, _)| *month == m)
        .expect("a row")
        .1
}

fn task(created: UnixSecs, done: Done) -> TaskDate {
    TaskDate { created, done }
}

#[test]
fn a_device_with_nothing_counted_is_empty() {
    let stats = built(&Months::new(), &[], &[], &UTC);
    assert!(stats.is_empty());
    assert!(stats.months.is_empty());
    assert!(!stats.has_earlier() && !stats.has_undated());
}

#[test]
fn counts_fall_in_the_month_of_the_zone_not_of_utc() {
    let berlin = ZoneName::parse("Europe/Berlin").expect("a zone").rule();
    // 23:30 UTC on 30 September is 01:30 on 1 October in Berlin (UTC+2)
    let late = at(2026, 9, 30, 23, 30);
    let stats = built(
        &Months::new(),
        &[task(late, Done::At(late))],
        &[memo(3, Some(late), 90)],
        &berlin,
    );
    assert!(stats.months.iter().all(|(m, _)| *m == month(2026, 10)));
    let october = row(&stats, month(2026, 10));
    assert_eq!(
        (
            october.memos,
            october.recorded_s,
            october.created,
            october.done
        ),
        (1, 90, 1, 1)
    );
    let stats = built(&Months::new(), &[task(late, Done::Open)], &[], &UTC);
    assert_eq!(row(&stats, month(2026, 9)).created, 1);
}

#[test]
fn a_task_is_made_in_one_month_and_done_in_another() {
    let tasks = [
        task(at(2026, 9, 3, 9, 0), Done::At(at(2026, 10, 2, 9, 0))),
        task(at(2026, 10, 5, 9, 0), Done::Open),
    ];
    let stats = built(&Months::new(), &tasks, &[], &UTC);
    let (sep, oct) = (row(&stats, month(2026, 9)), row(&stats, month(2026, 10)));
    assert_eq!((sep.created, sep.done), (1, 0));
    assert_eq!((oct.created, oct.done), (1, 1));
    assert_eq!((stats.total.created, stats.total.done), (2, 1));
    // newest first
    assert_eq!(stats.months[0].0, month(2026, 10));
}

#[test]
fn what_has_no_date_is_one_row_and_still_in_the_total() {
    let tasks = [
        // made before the clock was set (the stamps step up from 0), done without one
        task(UnixSecs::new(7), Done::Undated),
        task(at(2026, 10, 5, 9, 0), Done::Open),
    ];
    let memos = [
        memo(1, None, 60),
        memo(2, Some(UnixSecs::new(315_532_800)), 30),
    ];
    let stats = built(&Months::new(), &tasks, &memos, &UTC);
    assert!(stats.has_undated());
    let undated = stats.undated;
    assert_eq!(
        (
            undated.memos,
            undated.recorded_s,
            undated.created,
            undated.done
        ),
        (2, 90, 1, 1)
    );
    assert_eq!(stats.months.len(), 1);
    assert_eq!(
        (stats.total.memos, stats.total.created, stats.total.done),
        (2, 2, 1)
    );
}

#[test]
fn money_is_kept_for_a_month_with_nothing_on_the_device() {
    // the memo of September was deleted: its month keeps the usage and has no counts
    let mut usage = Months::new();
    usage.add_to(month(2026, 9), &Usage::transcribed(600));
    let stats = built(&usage, &[], &[], &UTC);
    let sep = row(&stats, month(2026, 9));
    assert_eq!(sep.usage.tx_s, 600);
    assert_eq!((sep.memos, sep.recorded_s), (0, 0));
    assert!(!stats.is_empty());
    assert_eq!(stats.total.usage.tx_s, 600);
}

#[test]
fn months_past_the_limit_are_one_earlier_row_with_the_folded_usage() {
    let mut usage = Months::new();
    // 26 months of usage: STATS.JSN folds the two oldest into `older`
    for i in 0..26u16 {
        let (y, m) = (2024 + (i / 12), (i % 12) as u8 + 1);
        usage.add_to(month(y, m), &Usage::transcribed(60));
    }
    // a task of a month older than the kept ones, and one of the newest
    let tasks = [
        task(at(2024, 1, 5, 9, 0), Done::Open),
        task(at(2026, 2, 5, 9, 0), Done::Open),
    ];
    let stats = built(&usage, &tasks, &[], &UTC);
    assert_eq!(stats.months.len(), P_COST_MONTHS as usize);
    assert_eq!(stats.months[0].0, month(2026, 2));
    assert!(stats.has_earlier());
    // the two folded months and the old task
    assert_eq!(stats.earlier.usage.tx_s, 120);
    assert_eq!(stats.earlier.created, 1);
    assert_eq!(stats.total.usage.tx_s, 26 * 60);
    assert_eq!(stats.total.created, 2);
}

#[test]
fn a_row_with_an_estimate_says_which_part_holds_it() {
    let mut usage = Months::new();
    usage.add_to(month(2026, 10), &Usage::transcribed_est(120));
    usage.add_to(month(2026, 10), &Usage::tokens(1_000, 100));
    usage.add_to(month(2026, 9), &Usage::transcribed(120));
    let stats = built(&usage, &[], &[], &UTC);
    let oct = row(&stats, month(2026, 10)).cost(&stats.prices);
    assert!(oct.tx_estimated && !oct.org_estimated && oct.estimated());
    let sep = row(&stats, month(2026, 9)).cost(&stats.prices);
    assert!(!sep.estimated());
    assert!(stats.total.cost(&stats.prices).estimated());
}

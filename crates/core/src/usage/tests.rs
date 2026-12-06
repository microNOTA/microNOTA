// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::time::LocalTime;
use crate::tz::{self, unix_from_civil};

fn zone(name: &str) -> TzRule {
    tz::parse(crate::tzdb::rule_text(name).unwrap()).unwrap()
}

fn utc(year: u16, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> UnixSecs {
    unix_from_civil(&LocalTime::new(year, month, day, hour, minute, second).unwrap())
}

fn month(year: u16, month: u8) -> Month {
    Month::new(year, month).unwrap()
}

#[test]
fn a_cost_under_half_a_cent_is_small_and_nothing_is_not() {
    let small = cost(&Usage::tokens(1_000, 1_000), &Prices::REFERENCE);
    assert_eq!((small.tx_micro, small.org_micro), (0, 600));
    assert!(!small.tx_small() && small.org_small() && small.total_small());
    let none = cost(&Usage::ZERO, &Prices::REFERENCE);
    assert!(!none.tx_small() && !none.org_small() && !none.total_small());
    let mixed = cost(
        &{
            let mut u = Usage::transcribed(600);
            u.add(&Usage::tokens(1_000, 1_000));
            u
        },
        &Prices::REFERENCE,
    );
    assert!(mixed.org_small() && !mixed.total_small(), "0.05 in all");
}

fn secs(n: u64) -> Usage {
    Usage::transcribed(n)
}

#[test]
fn the_month_changes_at_local_midnight_not_at_utcs() {
    let berlin = zone("Europe/Berlin");
    // Berlin is on CET (UTC+1) at the end of October 2026: 22:59:59Z is 23:59:59 local.
    assert_eq!(
        Month::of(utc(2026, 10, 31, 22, 59, 59), &berlin),
        month(2026, 10)
    );
    assert_eq!(
        Month::of(utc(2026, 10, 31, 23, 0, 0), &berlin),
        month(2026, 11)
    );
    // And on CEST (UTC+2) at the end of March: the boundary moved an hour.
    assert_eq!(
        Month::of(utc(2026, 3, 31, 21, 59, 59), &berlin),
        month(2026, 3)
    );
    assert_eq!(
        Month::of(utc(2026, 3, 31, 22, 0, 0), &berlin),
        month(2026, 4)
    );
    // The same instant is two months in two zones.
    let la = zone("America/Los_Angeles");
    let t = utc(2026, 11, 1, 3, 0, 0);
    assert_eq!(Month::of(t, &berlin), month(2026, 11));
    assert_eq!(Month::of(t, &la), month(2026, 10));
}

#[test]
fn the_month_of_the_day_daylight_saving_ends_follows_the_wall_clock() {
    // New York's clocks go back on 2026-11-01 at 06:00Z (02:00 EDT -> 01:00 EST).
    let ny = zone("America/New_York");
    assert_eq!(Month::of(utc(2026, 11, 1, 3, 59, 59), &ny), month(2026, 10));
    assert_eq!(Month::of(utc(2026, 11, 1, 4, 0, 0), &ny), month(2026, 11));
    assert_eq!(Month::of(utc(2026, 11, 1, 6, 30, 0), &ny), month(2026, 11));
    // Two instants an hour apart that show the same wall-clock hour stay in one month.
    assert_eq!(Month::of(utc(2026, 11, 1, 5, 30, 0), &ny), month(2026, 11));
}

#[test]
fn usage_lands_in_the_local_month_of_its_instant() {
    let berlin = zone("Europe/Berlin");
    let mut months = Months::new();
    months.add(utc(2026, 10, 31, 22, 59, 59), &berlin, &secs(10));
    months.add(utc(2026, 10, 31, 23, 0, 0), &berlin, &secs(20));
    months.add(utc(2026, 11, 15, 12, 0, 0), &berlin, &secs(5));
    assert_eq!(months.month(month(2026, 10)).tx_s, 10);
    assert_eq!(months.month(month(2026, 11)).tx_s, 25);
    assert_eq!(
        months.this_month(utc(2026, 11, 2, 9, 0, 0), &berlin).tx_s,
        25
    );
    assert_eq!(months.total().tx_s, 35);
}

#[test]
fn zero_usage_makes_no_month() {
    let mut months = Months::new();
    months.add_to(month(2026, 11), &Usage::ZERO);
    assert!(months.is_empty());
}

#[test]
fn an_instant_outside_the_years_falls_back_to_the_first_month() {
    let ny = zone("America/New_York");
    // The clock was never set: 1970-01-01 00:00Z is still 1969 in New York.
    assert_eq!(Month::of(UnixSecs::new(0), &ny), Month::FIRST);
    let mut months = Months::new();
    months.add(UnixSecs::new(0), &ny, &secs(7));
    assert_eq!(months.total().tx_s, 7);
}

fn fill(months: &mut Months, count: u32) {
    // `count` consecutive months from 2024-01, 1 s in the first, 2 s in the second, ...
    for i in 0..count {
        let year = 2024 + (i / 12) as u16;
        let m = (i % 12) as u8 + 1;
        months.add_to(month(year, m), &secs(u64::from(i) + 1));
    }
}

#[test]
fn twenty_four_months_are_kept() {
    let mut months = Months::new();
    fill(&mut months, 24);
    assert_eq!(months.months().len(), 24);
    assert!(months.older().is_zero());
    assert_eq!(months.months()[0].m, month(2024, 1));
}

#[test]
fn month_25_folds_the_oldest_into_the_older_sum() {
    let mut months = Months::new();
    fill(&mut months, 25);
    assert_eq!(months.months().len(), 24);
    assert_eq!(months.months()[0].m, month(2024, 2));
    assert_eq!(months.older().tx_s, 1);
    assert_eq!(months.month(month(2024, 1)), Usage::ZERO);
    let all: u64 = (1..=25).sum();
    assert_eq!(months.total().tx_s, all);
    // The next one folds the next oldest into the same sum.
    months.add_to(month(2026, 2), &secs(100));
    assert_eq!(months.months().len(), 24);
    assert_eq!(months.older().tx_s, 1 + 2);
    assert_eq!(months.total().tx_s, all + 100);
}

#[test]
fn a_late_usage_for_a_month_older_than_all_kept_goes_straight_to_the_older_sum() {
    let mut months = Months::new();
    fill(&mut months, 24);
    months.add_to(month(2020, 5), &secs(1000));
    assert_eq!(months.months().len(), 24);
    assert_eq!(months.months()[0].m, month(2024, 1));
    assert_eq!(months.older().tx_s, 1000);
}

#[test]
fn a_kept_month_adds_without_folding() {
    let mut months = Months::new();
    fill(&mut months, 24);
    months.add_to(month(2024, 1), &secs(10));
    assert_eq!(months.months().len(), 24);
    assert!(months.older().is_zero());
    assert_eq!(months.month(month(2024, 1)).tx_s, 11);
}

#[test]
fn tokens_are_estimated_by_chars_per_token_rounded_up() {
    assert_eq!(P_COST_CHARS, 4);
    assert_eq!(estimate_tokens(0), 0);
    assert_eq!(estimate_tokens(1), 1);
    assert_eq!(estimate_tokens(4), 1);
    assert_eq!(estimate_tokens(5), 2);
    assert_eq!(estimate_tokens(4_000), 1_000);
    assert_eq!(estimate_tokens(4_001), 1_001);
}

#[test]
fn estimated_counts_stay_apart_and_flag_the_sum() {
    let mut month_sum = Usage::tokens(1_000, 200);
    assert!(!month_sum.has_estimate());
    month_sum.add(&Usage::tokens_est(500, 50));
    assert!(month_sum.has_estimate());
    assert!(month_sum.org_estimated());
    assert!(!month_sum.tx_estimated());
    assert_eq!((month_sum.tok_in, month_sum.tok_in_est), (1_000, 500));
    assert_eq!((month_sum.tok_out, month_sum.tok_out_est), (200, 50));
    assert_eq!(month_sum.input_tokens(), 1_500);
    assert_eq!(month_sum.output_tokens(), 250);
    let mut months = Months::new();
    months.add_to(month(2026, 11), &Usage::transcribed(60));
    months.add_to(month(2026, 12), &Usage::transcribed_est(60));
    assert!(!months.month(month(2026, 11)).has_estimate());
    assert!(months.month(month(2026, 12)).tx_estimated());
    assert!(months.total().has_estimate());
}

#[test]
fn money_is_computed_from_counts_and_prices() {
    // 42 audio minutes at USD 0.0045 a minute is 18.9 cents; 3.2 M input tokens at 0.10 and
    // 0.5 M output tokens at 0.50 per million.
    let usage = Usage {
        tx_s: 42 * 60,
        tok_in: 3_200_000,
        tok_out: 500_000,
        ..Usage::ZERO
    };
    let c = cost(&usage, &Prices::REFERENCE);
    assert_eq!(c.tx_micro, 189_000);
    assert_eq!(c.org_micro, 320_000 + 250_000);
    assert_eq!(
        (c.tx(), c.org(), c.total()),
        (Cents(19), Cents(57), Cents(76))
    );
    assert!(!c.estimated());
    assert_eq!(Cents(76).to_string(), "0.76");
    assert_eq!(Cents(1234).to_string(), "12.34");
    assert_eq!(Cents(5).to_string(), "0.05");
}

#[test]
fn a_part_with_an_estimate_flags_only_itself() {
    let c = cost(&Usage::tokens_est(1_000, 100), &Prices::REFERENCE);
    assert!(c.org_estimated && !c.tx_estimated && c.estimated());
    let c = cost(&Usage::transcribed_est(60), &Prices::REFERENCE);
    assert!(c.tx_estimated && !c.org_estimated && c.estimated());
    // Estimated counts are priced like reported ones.
    assert_eq!(c.tx_micro, 4_500);
}

#[test]
fn a_price_change_changes_every_month() {
    let mut months = Months::new();
    months.add_to(month(2026, 9), &Usage::transcribed(600));
    months.add_to(month(2026, 10), &Usage::transcribed(1_200));
    months.add_to(month(2026, 11), &Usage::tokens(2_000_000, 0));
    let ref_costs: Vec<u64> = months
        .months()
        .iter()
        .map(|m| cost(&m.usage, &Prices::REFERENCE).total().0)
        .collect();
    let doubled = Prices {
        tx: MicroUsd::new(P_PRICE_TX.get() * 2),
        input: MicroUsd::new(P_PRICE_IN.get() * 2),
        ..Prices::REFERENCE
    };
    let new_costs: Vec<u64> = months
        .months()
        .iter()
        .map(|m| cost(&m.usage, &doubled).total().0)
        .collect();
    // 10 min = 4.5 c, 20 min = 9 c, 2 M tokens in = 20 c; doubled: 9, 18, 40.
    assert_eq!(ref_costs, [5, 9, 20]);
    assert_eq!(new_costs, [9, 18, 40]);
    // A zero price costs nothing and does not touch the counts.
    let free = Prices {
        tx: MicroUsd::new(0),
        ..Prices::REFERENCE
    };
    assert_eq!(cost(&months.total(), &free).tx(), Cents(0));
    assert_eq!(months.total().tx_s, 1_800);
}

#[test]
fn money_rounds_half_up_to_a_millionth_and_then_to_a_cent() {
    let at = |s: u64| cost(&secs(s), &Prices::REFERENCE).tx_micro;
    // 75 millionths a second: whole numbers of seconds are exact; a price of 1 per minute is not.
    assert_eq!(at(1), 75);
    let one = Prices {
        tx: MicroUsd::new(1),
        ..Prices::REFERENCE
    };
    let at_one = |s: u64| cost(&secs(s), &one).tx_micro;
    assert_eq!(
        (at_one(29), at_one(30), at_one(89), at_one(90)),
        (0, 1, 1, 2)
    );
    // 4 999 millionths round down to 0 c, 5 000 up to 1 c.
    assert_eq!(Cents::of_micro(4_999), Cents(0));
    assert_eq!(Cents::of_micro(5_000), Cents(1));
    assert_eq!(Cents::of_micro(14_999), Cents(1));
    assert_eq!(Cents::of_micro(15_000), Cents(2));
    // The total is the two lines' cents added: 0.6 c and 0.6 c show as 1 + 1.
    let split = Cost {
        tx_micro: 6_000,
        org_micro: 6_000,
        ..Cost::default()
    };
    assert_eq!(split.total(), Cents(2));
}

#[test]
fn huge_counts_do_not_wrap() {
    let big = Usage {
        tx_s: u64::MAX,
        tok_in: u64::MAX,
        ..Usage::ZERO
    };
    let c = cost(&big, &Prices::REFERENCE);
    assert!(c.tx_micro > 0 && c.org_micro > 0);
    let mut sum = big;
    sum.add(&big);
    assert_eq!(sum.tx_s, u64::MAX);
    assert_eq!(sum.audio_seconds(), u64::MAX);
    let _ = c.total();
}

#[test]
fn the_file_shape_is_the_plans() {
    let mut months = Months::new();
    months.add_to(
        month(2026, 11),
        &Usage {
            tx_s: 90,
            tx_s_est: 30,
            tok_in: 1_000,
            tok_in_est: 400,
            tok_out: 200,
            tok_out_est: 40,
        },
    );
    months.add_to(month(2020, 1), &secs(5)); // kept: there is room, so not "older"
    let json = serde_json::to_string(&months).unwrap();
    assert_eq!(
        json,
        r#"{"months":[{"m":"2020-01","tx_s":5,"tx_s_est":0,"in":0,"in_est":0,"out":0,"out_est":0},{"m":"2026-11","tx_s":90,"tx_s_est":30,"in":1000,"in_est":400,"out":200,"out_est":40}],"older":{"tx_s":0,"tx_s_est":0,"in":0,"in_est":0,"out":0,"out_est":0}}"#
    );
    let back: Months = serde_json::from_str(&json).unwrap();
    assert_eq!(back, months);
}

#[test]
fn a_stats_object_can_carry_the_months_beside_other_fields() {
    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct File {
        v: u32,
        #[serde(flatten)]
        months: Months,
        sync: Option<u32>,
    }
    let text =
        r#"{"v":1,"months":[{"m":"2026-11","tx_s":60}],"older":{"in":7},"sync":null,"extra":1}"#;
    let file: File = serde_json::from_str(text).unwrap();
    assert_eq!(file.months.month(month(2026, 11)).tx_s, 60);
    assert_eq!(file.months.older().tok_in, 7);
    let again = serde_json::to_string(&file).unwrap();
    assert_eq!(serde_json::from_str::<File>(&again).unwrap(), file);
}

#[test]
fn a_file_read_is_normalised() {
    let mut rows = String::new();
    // 26 months written newest first, one of them twice, with 1 s each (the repeat 2).
    for i in (0..26u32).rev() {
        let year = 2024 + i / 12;
        let m = i % 12 + 1;
        rows.push_str(&format!(r#"{{"m":"{year}-{m:02}","tx_s":1}},"#));
    }
    rows.push_str(r#"{"m":"2026-02","tx_s":1}"#);
    let text = format!(r#"{{"months":[{rows}],"older":{{"tx_s":10}}}}"#);
    let months: Months = serde_json::from_str(&text).unwrap();
    assert_eq!(months.months().len(), 24);
    assert_eq!(months.months()[0].m, month(2024, 3));
    assert_eq!(months.older().tx_s, 12);
    assert_eq!(months.month(month(2026, 2)).tx_s, 2);
    assert_eq!(months.total().tx_s, 10 + 27);
}

#[test]
fn a_damaged_month_is_a_syntax_error() {
    for bad in [
        "2026-13", "2026-00", "26-11", "2026/11", "2026-1", "abcd-ef", "",
    ] {
        assert!(Month::parse(bad).is_none(), "{bad}");
        let text = format!(r#"{{"months":[{{"m":"{bad}"}}]}}"#);
        assert!(serde_json::from_str::<Months>(&text).is_err(), "{bad}");
    }
    assert!(serde_json::from_str::<Months>(r#"{"months":[{"tx_s":1}]}"#).is_err());
    assert_eq!(serde_json::from_str::<Months>("{}").unwrap(), Months::new());
    assert_eq!(Month::parse("2026-11"), Some(month(2026, 11)));
    assert_eq!(month(2026, 1).to_string(), "2026-01");
}

#[test]
fn months_order_chronologically() {
    assert!(month(2025, 12) < month(2026, 1));
    assert!(month(2026, 2) < month(2026, 11));
}

#[test]
fn audio_is_the_sum_of_both_columns_and_estimated_when_any_part_is() {
    assert_eq!(Audio::of(&Usage::ZERO), None);
    assert_eq!(
        Audio::of(&Usage::transcribed(95)),
        Some(Audio {
            secs: 95,
            estimated: false
        })
    );
    let mut mixed = Usage::transcribed(60);
    mixed.add(&Usage::transcribed_est(35));
    assert_eq!(
        Audio::of(&mixed),
        Some(Audio {
            secs: 95,
            estimated: true
        })
    );
}

#[test]
fn a_memos_usage_keeps_one_count_per_kind_and_marks_the_estimated_ones() {
    let audio = Some(Audio {
        secs: 95,
        estimated: false,
    });
    let mut org = Usage::tokens(1_000, 200);
    org.add(&Usage::tokens_est(300, 0));
    let memo = MemoUsage::new(audio, &org);
    assert_eq!(
        memo,
        MemoUsage {
            tx_s: Some(95),
            tok_in: 1_300,
            tok_out: 200,
            tx_est: false,
            in_est: true,
            out_est: false,
        }
    );
    // converted back, each count sits in its column; a mixed kind is estimated whole
    let usage = memo.to_usage();
    assert_eq!(
        (usage.tx_s, usage.tok_in, usage.tok_in_est, usage.tok_out),
        (95, 0, 1_300, 200)
    );
    assert!(usage.has_estimate() && usage.org_estimated() && !usage.tx_estimated());
}

#[test]
fn a_memo_without_seconds_has_none_and_adds_none() {
    let memo = MemoUsage::new(None, &Usage::tokens(10, 5));
    assert_eq!(memo.tx_s, None);
    assert_eq!(memo.to_usage(), Usage::tokens(10, 5));
    let huge = MemoUsage::new(None, &Usage::tokens(u64::MAX, 0));
    assert_eq!(huge.tok_in, u32::MAX);
}

#[test]
fn the_characters_of_a_body_are_counted_not_its_bytes() {
    assert_eq!(body_chars(b"abcd"), 4);
    assert_eq!(body_chars("äöü€".as_bytes()), 4);
    assert_eq!(body_chars(&[0xff, 0xfe, 0xfd]), 3);
    assert_eq!(estimate_tokens(body_chars("äöü€".as_bytes())), 1);
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Local time for fixed UTC instants equals the IANA tz database, around both
//! daylight-saving changes (including the repeated and the skipped hour) and for the three
//! rule families, and the calendar and rule invariants hold for arbitrary instants.

mod tz_vectors;

use nota_core::time::{LocalTime, UnixSecs};
use nota_core::tz::{self, civil_from_unix, unix_from_civil};
use proptest::prelude::*;
use tz_vectors::VECTORS;

fn local(rule: &str, utc: i64) -> Option<LocalTime> {
    tz::parse(rule).ok()?.local_from_utc(UnixSecs::new(utc))
}

fn civil((y, mo, d, h, mi, s): (u16, u8, u8, u8, u8, u8)) -> Option<LocalTime> {
    LocalTime::new(y, mo, d, h, mi, s)
}

#[test]
fn every_vector_matches_the_tz_database() {
    assert!(VECTORS.len() > 300);
    for &(rule, utc, expected) in VECTORS {
        assert_eq!(local(rule, utc), civil(expected), "{rule} at UTC {utc}");
    }
}

#[test]
fn europe_skipped_and_repeated_hour() {
    let rule = "CET-1CEST,M3.5.0,M10.5.0/3";
    // 2024-03-31: 01:59:59 CET is followed by 03:00:00 CEST (02:xx does not exist).
    assert_eq!(local(rule, 1_711_846_799), civil((2024, 3, 31, 1, 59, 59)));
    assert_eq!(local(rule, 1_711_846_800), civil((2024, 3, 31, 3, 0, 0)));
    // 2024-10-27: 02:30 happens twice, first as CEST, then as CET.
    assert_eq!(local(rule, 1_729_989_000), civil((2024, 10, 27, 2, 30, 0)));
    assert_eq!(local(rule, 1_729_992_600), civil((2024, 10, 27, 2, 30, 0)));
}

#[test]
fn rule_families_use_the_expected_offsets() {
    let ny = tz::parse("EST5EDT,M3.2.0,M11.1.0").unwrap();
    assert_eq!(
        ny.offset_at(UnixSecs::new(1_720_108_800)).east_secs,
        -4 * 3600
    );
    assert!(ny.offset_at(UnixSecs::new(1_720_108_800)).is_dst);
    assert_eq!(
        ny.offset_at(UnixSecs::new(1_704_067_200)).east_secs,
        -5 * 3600
    );
    let sydney = tz::parse("AEST-10AEDT,M10.1.0,M4.1.0/3").unwrap();
    assert!(sydney.offset_at(UnixSecs::new(1_704_067_200)).is_dst);
    assert!(!sydney.offset_at(UnixSecs::new(1_719_792_000)).is_dst);
}

#[test]
fn out_of_range_instants_have_no_local_time() {
    let rule = tz::parse("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
    assert_eq!(rule.local_from_utc(UnixSecs::new(i64::MAX)), None);
    assert_eq!(rule.local_from_utc(UnixSecs::new(i64::MIN)), None);
    assert_eq!(rule.local_from_utc(UnixSecs::new(-7200)), None);
}

/// Rule, standard offset east of UTC, daylight-saving offset east of UTC (seconds).
const RULES: [(&str, i32, i32); 5] = [
    ("CET-1CEST,M3.5.0,M10.5.0/3", 3600, 7200),
    ("EST5EDT,M3.2.0,M11.1.0", -18_000, -14_400),
    ("AEST-10AEDT,M10.1.0,M4.1.0/3", 36_000, 39_600),
    ("<+1030>-10:30<+11>-11,M10.1.0,M4.1.0", 37_800, 39_600),
    ("<-02>2<-01>,M3.5.0/-1,M10.5.0/0", -7200, -3600),
];

proptest! {
    #[test]
    fn utc_round_trips_through_civil_time(secs in 0i64..=4_102_444_799) {
        let t = UnixSecs::new(secs);
        let civil = civil_from_unix(t);
        prop_assert!(civil.is_some());
        prop_assert_eq!(civil.map(|c| unix_from_civil(&c)), Some(t));
    }

    #[test]
    fn local_time_uses_exactly_the_standard_or_the_daylight_offset(
        secs in 86_400i64..=4_102_444_799,
        rule in 0usize..RULES.len(),
    ) {
        let (text, std, dst) = RULES[rule];
        let parsed = tz::parse(text).unwrap();
        let t = UnixSecs::new(secs);
        let offset = parsed.offset_at(t);
        prop_assert_eq!(offset.east_secs, if offset.is_dst { dst } else { std });
        let local = parsed.local_from_utc(t).map(|l| unix_from_civil(&l).get());
        prop_assert_eq!(local, Some(secs + i64::from(offset.east_secs)));
    }

    #[test]
    fn offset_changes_between_adjacent_seconds_are_at_most_one_hour(
        secs in 86_400i64..=4_102_444_798,
        rule in 0usize..RULES.len(),
    ) {
        let parsed = tz::parse(RULES[rule].0).unwrap();
        let a = parsed.offset_at(UnixSecs::new(secs)).east_secs;
        let b = parsed.offset_at(UnixSecs::new(secs + 1)).east_secs;
        prop_assert!((a - b).abs() <= 3600);
    }

    #[test]
    fn parse_never_panics(text in "\\PC{0,40}") {
        let _ = tz::parse(&text);
    }
}

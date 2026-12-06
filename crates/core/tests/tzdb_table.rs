// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The generated time-zone table (`tools/tzdb.py` → `nota_core::tzdb`):
//! every rule parses, every name and alias is found, and a few zones with unusual rules give the
//! offsets of the tz database.

use nota_core::time::UnixSecs;
use nota_core::tz;
use nota_core::tzdb::{self, ALIASES, TZDATA_VERSION, ZONES};

/// 2026-01-15 12:00 and 2026-07-15 12:00 UTC.
const JANUARY: i64 = 1_768_478_400;
const JULY: i64 = 1_784_116_800;

fn east_minutes(name: &str, utc: i64) -> Option<(i32, bool)> {
    let offset = tzdb::lookup(name)?.offset_at(UnixSecs::new(utc));
    Some((offset.east_secs / 60, offset.is_dst))
}

#[test]
fn every_rule_of_the_table_parses() {
    let rejected: Vec<String> = ZONES
        .iter()
        .filter_map(|(name, rule)| {
            tz::parse(rule)
                .err()
                .map(|e| format!("{name} {rule:?}: {e}"))
        })
        .collect();
    assert!(rejected.is_empty(), "rejected footers: {rejected:#?}");
}

#[test]
fn every_zone_and_alias_is_found() {
    for (name, rule) in ZONES {
        assert_eq!(tzdb::canonical(name), Some(*name));
        assert_eq!(tzdb::rule_text(name), Some(*rule));
        assert!(tzdb::lookup(name).is_some(), "{name}");
    }
    for (alias, zone) in ALIASES {
        assert_eq!(tzdb::canonical(alias), Some(*zone), "{alias}");
        assert!(tzdb::lookup(alias).is_some(), "{alias}");
    }
}

#[test]
fn the_tables_are_sorted_unique_and_disjoint() {
    assert!(ZONES.windows(2).all(|w| w[0].0 < w[1].0));
    assert!(ALIASES.windows(2).all(|w| w[0].0 < w[1].0));
    for (alias, zone) in ALIASES {
        assert!(ZONES.binary_search_by(|(z, _)| z.cmp(alias)).is_err());
        assert!(ZONES.binary_search_by(|(z, _)| z.cmp(zone)).is_ok());
    }
    assert!(ZONES.len() >= 300, "{} zones", ZONES.len());
    assert!(!TZDATA_VERSION.is_empty());
}

#[test]
fn unknown_names_and_other_cases_are_not_found() {
    for name in [
        "",
        "Europe",
        "europe/berlin",
        "Europe/Berlin ",
        "Mars/Olympus",
        "GMT+3",
    ] {
        assert_eq!(tzdb::lookup(name), None, "{name:?}");
    }
}

#[test]
fn europe_berlin_has_the_central_european_rule() {
    assert_eq!(
        tzdb::rule_text("Europe/Berlin"),
        Some("CET-1CEST,M3.5.0,M10.5.0/3")
    );
    assert_eq!(east_minutes("Europe/Berlin", JANUARY), Some((60, false)));
    assert_eq!(east_minutes("Europe/Berlin", JULY), Some((120, true)));
}

#[test]
fn india_by_both_names() {
    assert_eq!(tzdb::canonical("Asia/Calcutta"), Some("Asia/Kolkata"));
    for name in ["Asia/Kolkata", "Asia/Calcutta"] {
        assert_eq!(east_minutes(name, JANUARY), Some((330, false)));
        assert_eq!(east_minutes(name, JULY), Some((330, false)));
    }
}

#[test]
fn newfoundland_is_half_an_hour_off() {
    assert_eq!(
        east_minutes("America/St_Johns", JANUARY),
        Some((-210, false))
    );
    assert_eq!(east_minutes("America/St_Johns", JULY), Some((-150, true)));
}

#[test]
fn lord_howe_moves_by_half_an_hour() {
    assert_eq!(
        east_minutes("Australia/Lord_Howe", JANUARY),
        Some((660, true))
    );
    assert_eq!(
        east_minutes("Australia/Lord_Howe", JULY),
        Some((630, false))
    );
}

#[test]
fn utc_can_be_chosen_by_its_usual_names() {
    for name in ["Etc/UTC", "UTC", "Etc/Zulu"] {
        assert_eq!(tzdb::lookup(name), Some(tz::UTC), "{name}");
    }
}

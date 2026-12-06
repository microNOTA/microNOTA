// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Zones across the clock change: the wall time of a series stays, a time in the gap moves forward, one in the overlap takes the earlier instant, UTC and floating series follow their own zones, and
//! the window is counted in the event's own dates.

use super::*;

const BERLIN: &str = "Europe/Berlin";

#[test]
fn a_nine_oclock_series_stays_at_nine_across_the_change_in_march() {
    let case = Case::new("20260316T090000")
        .tz(BERLIN)
        .rule("FREQ=WEEKLY;COUNT=5");
    let got = case.run("20260101", "20261231").unwrap();
    assert_eq!(
        ids(&got),
        [
            "20260316T090000",
            "20260323T090000",
            "20260330T090000",
            "20260406T090000",
            "20260413T090000"
        ]
    );
    let at: Vec<_> = got.occurrences.iter().map(|o| o.at).collect();
    assert_eq!(at[0], utc(2026, 3, 16, 8, 0), "CET is UTC+1");
    assert_eq!(at[1], utc(2026, 3, 23, 8, 0));
    assert_eq!(
        at[2],
        utc(2026, 3, 30, 7, 0),
        "CEST is UTC+2 after the 29th"
    );
    assert_eq!(at[4], utc(2026, 4, 13, 7, 0));
}

#[test]
fn the_same_series_in_october_goes_back_to_one_hour_of_difference() {
    let case = Case::new("20261019T090000")
        .tz(BERLIN)
        .rule("FREQ=WEEKLY;COUNT=3");
    let at: Vec<_> = case
        .run("20260101", "20261231")
        .unwrap()
        .occurrences
        .iter()
        .map(|o| o.at)
        .collect();
    assert_eq!(at[0], utc(2026, 10, 19, 7, 0));
    assert_eq!(at[1], utc(2026, 10, 26, 8, 0), "the 25th was the change");
    assert_eq!(at[2], utc(2026, 11, 2, 8, 0));
}

#[test]
fn a_time_in_the_spring_gap_moves_forward_and_keeps_its_name() {
    let case = Case::new("20260327T023000")
        .tz(BERLIN)
        .rule("FREQ=DAILY;COUNT=4");
    let got = case.run("20260101", "20261231").unwrap();
    assert_eq!(
        ids(&got),
        [
            "20260327T023000",
            "20260328T023000",
            "20260329T023000",
            "20260330T023000"
        ]
    );
    let at: Vec<_> = got.occurrences.iter().map(|o| o.at).collect();
    assert_eq!(at[1], utc(2026, 3, 28, 1, 30), "02:30 CET");
    assert_eq!(
        at[2],
        utc(2026, 3, 29, 1, 30),
        "02:30 does not exist on the 29th: 03:30 CEST"
    );
    assert_eq!(at[3], utc(2026, 3, 30, 0, 30), "02:30 CEST");
}

#[test]
fn a_time_in_the_autumn_overlap_takes_the_earlier_instant() {
    let case = Case::new("20261024T023000")
        .tz(BERLIN)
        .rule("FREQ=DAILY;COUNT=3");
    let at: Vec<_> = case
        .run("20260101", "20261231")
        .unwrap()
        .occurrences
        .iter()
        .map(|o| o.at)
        .collect();
    assert_eq!(at[0], utc(2026, 10, 24, 0, 30));
    assert_eq!(
        at[1],
        utc(2026, 10, 25, 0, 30),
        "02:30 CEST, the first of two"
    );
    assert_eq!(at[2], utc(2026, 10, 26, 1, 30), "02:30 CET");
}

#[test]
fn a_utc_series_ignores_the_devices_clock_change_and_a_floating_one_follows_it() {
    let berlin = zone(BERLIN);
    let z = Case::new("20260316T090000Z").rule("FREQ=WEEKLY;COUNT=3");
    let got = z.run_in(&berlin, "20260101", "20261231").unwrap();
    let at: Vec<_> = got.occurrences.iter().map(|o| o.at).collect();
    assert_eq!(
        at,
        [
            utc(2026, 3, 16, 9, 0),
            utc(2026, 3, 23, 9, 0),
            utc(2026, 3, 30, 9, 0)
        ]
    );
    assert!(got.occurrences[0].id.ends_with('Z'));

    let floating = Case::new("20260316T090000").rule("FREQ=WEEKLY;COUNT=3");
    let got = floating.run_in(&berlin, "20260101", "20261231").unwrap();
    let at: Vec<_> = got.occurrences.iter().map(|o| o.at).collect();
    assert_eq!(at[1], utc(2026, 3, 23, 8, 0));
    assert_eq!(at[2], utc(2026, 3, 30, 7, 0));
}

#[test]
fn a_night_across_the_change_lasts_its_exact_length() {
    // 22:00 CET on the 28th, eight hours later it is 07:00 CEST on the 29th
    let case = Case::new("20260328T220000")
        .tz(BERLIN)
        .len(Length::Secs(8 * 3600))
        .rule("FREQ=DAILY;COUNT=2");
    let got = case.run("20260101", "20261231").unwrap();
    assert_eq!(
        got.occurrences[0].end,
        when("20260329T070000", Some(BERLIN))
    );
    assert_eq!(
        got.occurrences[1].end,
        when("20260330T060000", Some(BERLIN))
    );
    assert_eq!(
        got.occurrences[0].start,
        when("20260328T220000", Some(BERLIN))
    );
}

#[test]
fn an_all_day_series_is_midnight_in_the_devices_zone_and_ends_the_next_day() {
    let berlin = zone(BERLIN);
    let case = Case::new("20260328").rule("FREQ=DAILY;COUNT=3");
    let got = case.run_in(&berlin, "20260101", "20261231").unwrap();
    let at: Vec<_> = got.occurrences.iter().map(|o| o.at).collect();
    assert_eq!(
        at,
        [
            utc(2026, 3, 27, 23, 0),
            utc(2026, 3, 28, 23, 0),
            utc(2026, 3, 29, 22, 0)
        ]
    );
    assert_eq!(got.occurrences[2].end, when("20260331", None));
    assert_eq!(got.occurrences[2].id, "20260330");
}

#[test]
fn the_window_counts_the_dates_of_the_event_in_its_own_zone() {
    // a night shift starting 23:00 on the 28th ends 07:00 on the 29th: it is in a window that starts on the 29th
    let case = Case::new("20260328T230000")
        .tz(BERLIN)
        .len(Length::Secs(8 * 3600))
        .rule("FREQ=DAILY;COUNT=5");
    let got = case.run("20260329", "20260330").unwrap();
    assert_eq!(
        ids(&got),
        ["20260328T230000", "20260329T230000", "20260330T230000"]
    );
    let got = case.run("20260330", "20260330").unwrap();
    assert_eq!(ids(&got), ["20260329T230000", "20260330T230000"]);
}

#[test]
fn an_event_that_ends_at_midnight_does_not_belong_to_the_next_day() {
    let case = Case::new("20260328T220000")
        .tz(BERLIN)
        .len(Length::Secs(2 * 3600))
        .rule("FREQ=DAILY;COUNT=3");
    let got = case.run("20260329", "20260330").unwrap();
    assert_eq!(
        ids(&got),
        ["20260329T220000", "20260330T220000"],
        "the one of the 28th ends at 00:00 on the 29th"
    );
}

#[test]
fn a_series_in_another_zone_than_the_device_is_placed_by_its_own() {
    let device = zone("Pacific/Auckland");
    let case = Case::new("20260105T090000")
        .tz("America/New_York")
        .rule("FREQ=WEEKLY;COUNT=2");
    let got = case.run_in(&device, "20260101", "20261231").unwrap();
    assert_eq!(got.occurrences[0].at, utc(2026, 1, 5, 14, 0), "EST");
    assert_eq!(got.occurrences[1].at, utc(2026, 1, 12, 14, 0));
}

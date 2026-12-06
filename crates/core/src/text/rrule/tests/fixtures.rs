// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! RFC 5545's examples (by hand) and the table made once with python-dateutil 2.9.0 (`text/tests/fixtures/rrule/`), run as timed zoned, UTC, floating and all-day series.

use super::*;
use crate::date::to_utc;

const RFC: &str = include_str!("../../tests/fixtures/rrule/rfc.txt");
const DATEUTIL: &str = include_str!("../../tests/fixtures/rrule/dateutil.txt");

fn rows(text: &str) -> Vec<Vec<&str>> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| l.split('|').collect())
        .collect()
}

fn expected(list: &str) -> Vec<String> {
    list.split_whitespace().map(str::to_owned).collect()
}

#[test]
fn the_rfc_5545_examples_give_the_dates_of_the_rfc_at_nine_in_new_york() {
    let rows = rows(RFC);
    assert_eq!(rows.len(), 29);
    let ny = zone("America/New_York");
    for row in rows {
        let (start, rule, ex, want) = (row[0], row[1], row[2], row[3]);
        let mut case = Case::new(&format!("{start}T090000"))
            .tz("America/New_York")
            .rule(rule);
        for d in ex.split(',').filter(|d| !d.is_empty()) {
            case = case.ex(&format!("{d}T090000"));
        }
        let got = case.run("19700101", "20371231").unwrap();
        assert_eq!(got.repeat, Repeat::Whole, "{rule}");
        assert_eq!(dates(&got), expected(want), "{rule}");
        for occ in &got.occurrences {
            assert!(occ.id.ends_with("T090000"), "{rule}: wall time stays 9:00");
            let date = day(&occ.id[..8]);
            let nine = Clock::new(9, 0);
            assert_eq!(occ.at, to_utc(date, nine, &ny), "{rule}: {}", occ.id);
        }
    }
}

#[test]
fn the_long_rfc_examples_count_as_the_rfc_says() {
    let ny = "America/New_York";
    let daily = Case::new("19970902T090000")
        .tz(ny)
        .rule("FREQ=DAILY;UNTIL=19971224T000000Z");
    let daily = daily.run("19700101", "20371231").unwrap();
    assert_eq!(daily.occurrences.len(), 113, "9/2 to 12/23");
    assert_eq!(daily.occurrences[112].id, "19971223T090000");

    let jan = |rule: &str| {
        let case = Case::new("19980101T090000").tz(ny).rule(rule);
        let got = case.run("19700101", "20371231").unwrap();
        dates(&got)
    };
    let yearly = jan("FREQ=YEARLY;UNTIL=20000131T140000Z;BYMONTH=1;BYDAY=SU,MO,TU,WE,TH,FR,SA");
    let daily = jan("FREQ=DAILY;UNTIL=20000131T140000Z;BYMONTH=1");
    assert_eq!(yearly.len(), 93, "every day of January, three years");
    assert_eq!(yearly, daily, "the two ways to say it agree");

    let weekly = Case::new("19970902T090000")
        .tz(ny)
        .rule("FREQ=WEEKLY;UNTIL=19971224T000000Z");
    let weekly = weekly.run("19700101", "20371231").unwrap();
    assert_eq!(weekly.occurrences.len(), 17, "9/2 and sixteen weeks after");
}

#[test]
fn the_dateutil_table_gives_the_same_dates_in_every_form_of_series() {
    let rows = rows(DATEUTIL);
    assert_eq!(rows.len(), 39);
    for row in rows {
        let (start, rule, to, want) = (row[0], row[1], row[2], expected(row[3]));
        let forms = [
            (format!("{start}T090000"), None, ""),
            (format!("{start}T090000"), Some("Europe/Berlin"), ""),
            (format!("{start}T090000Z"), None, "Z"),
            (start.to_owned(), None, ""),
        ];
        for (value, tzid, tail) in forms {
            let mut case = Case::new(&value).rule(rule);
            if let Some(id) = tzid {
                case = case.tz(id);
            }
            let got = case.run("19700101", to).unwrap();
            assert_eq!(got.repeat, Repeat::Whole, "{rule}");
            assert_eq!(dates(&got), want, "{rule} as {value} {tzid:?}");
            assert!(got
                .occurrences
                .iter()
                .all(|o| o.id.ends_with(tail) || tail.is_empty()));
        }
    }
}

#[test]
fn starting_the_window_later_leaves_the_same_dates_that_fall_inside_it() {
    for row in rows(DATEUTIL) {
        let (start, rule, to, want) = (row[0], row[1], row[2], expected(row[3]));
        let case = Case::new(&format!("{start}T090000")).rule(rule);
        for skip in [0, 1, want.len() / 2, want.len() - 1] {
            let from = &want[skip];
            let got = case.run(from, to).unwrap();
            assert_eq!(dates(&got), want[skip..].to_vec(), "{rule} from {from}");
        }
        let got = case.run("20991201", "20991231").unwrap();
        assert!(got.occurrences.is_empty(), "{rule}: nothing far after");
    }
}

#[test]
fn a_window_in_the_middle_of_a_long_series_skips_the_periods_before_it() {
    // every weekday since 2020 (no COUNT): the window of November 2026 is found without a walk of 2 500 days
    let case = Case::new("20200106T090000").rule("FREQ=DAILY;BYDAY=MO,TU,WE,TH,FR");
    let got = case.run("20261109", "20261113").unwrap();
    assert_eq!(
        dates(&got),
        ["20261109", "20261110", "20261111", "20261112", "20261113"]
    );
    let yearly = Case::new("20200229T090000").rule("FREQ=YEARLY");
    let got = yearly.run("20240101", "20450101").unwrap();
    assert_eq!(
        dates(&got),
        ["20240229", "20280229", "20320229", "20360229", "20400229", "20440229"]
    );
}

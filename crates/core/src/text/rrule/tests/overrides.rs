// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `EXDATE`, `RDATE` and overrides by `RECURRENCE-ID`, the bounds and the caps.

use super::*;

const BERLIN: &str = "Europe/Berlin";

fn weekly() -> Case {
    Case::new("20261102T180000")
        .tz(BERLIN)
        .rule("FREQ=WEEKLY;COUNT=10;BYDAY=MO")
}

#[test]
fn an_exdate_takes_the_instance_out_but_it_still_counts() {
    let case = weekly().ex("20261123T180000");
    let got = case.run("20261101", "20270131").unwrap();
    assert_eq!(got.occurrences.len(), 9, "ten counted, one excluded");
    assert!(!ids(&got).contains(&"20261123T180000"));
    assert_eq!(got.occurrences[8].id, "20270104T180000");
}

#[test]
fn an_exdate_in_another_form_names_the_same_instant() {
    // 18:00 in Berlin on the 23rd of November is 17:00 UTC
    let case = weekly().ex("20261123T170000Z");
    let got = case.run("20261101", "20270131").unwrap();
    assert_eq!(got.occurrences.len(), 9);
    let by_day = Case::new("20261102T180000")
        .tz(BERLIN)
        .rule("FREQ=WEEKLY;COUNT=10;BYDAY=MO")
        .ex("20261123");
    assert_eq!(
        by_day
            .run("20261101", "20270131")
            .unwrap()
            .occurrences
            .len(),
        9,
        "a date-valued EXDATE takes the instance of that day"
    );
}

#[test]
fn an_rdate_adds_an_instance_that_is_not_counted_and_marks_its_source() {
    let case = weekly().rd("20261125T090000").rd("20261102T180000");
    let got = case.run("20261101", "20270131").unwrap();
    assert_eq!(
        got.occurrences.len(),
        11,
        "ten and one more, the repeat of the first collapsed"
    );
    let extra = got
        .occurrences
        .iter()
        .find(|o| o.id == "20261125T090000")
        .unwrap();
    assert_eq!(extra.source, Source::Date);
    assert_eq!(
        extra.end,
        when("20261125T100000", Some(BERLIN)),
        "the series' length"
    );
    assert_eq!(got.occurrences[0].source, Source::Rule);
    let at: Vec<_> = got.occurrences.iter().map(|o| o.at).collect();
    assert!(at.windows(2).all(|w| w[0] < w[1]), "sorted");
}

#[test]
fn an_rdate_in_another_zone_is_the_same_instant_in_the_series_form() {
    // 08:00 UTC on the 25th of November is 09:00 in Berlin
    let case = weekly().rd("20261125T080000Z");
    let got = case.run("20261101", "20270131").unwrap();
    assert_eq!(got.repeat, Repeat::Whole);
    assert!(ids(&got).contains(&"20261125T090000"));
}

#[test]
fn a_series_without_a_rule_is_its_start_and_its_dates() {
    let case = Case::new("20261102T180000")
        .tz(BERLIN)
        .rd("20261109T180000");
    let got = case.run("20261101", "20261231").unwrap();
    assert_eq!(ids(&got), ["20261102T180000", "20261109T180000"]);
}

#[test]
fn an_override_replaces_its_instance_and_keeps_the_original_start_as_its_id() {
    let case = weekly().over(Ov::moved(
        "20261116T180000",
        "20261116T193000",
        Length::Secs(3600),
    ));
    let got = case.run("20261101", "20270131").unwrap();
    assert_eq!(got.occurrences.len(), 10);
    let moved = got
        .occurrences
        .iter()
        .find(|o| o.source == Source::Override(0))
        .unwrap();
    assert_eq!(moved.id, "20261116T180000");
    assert_eq!(moved.start, when("20261116T193000", Some(BERLIN)));
    assert_eq!(moved.end, when("20261116T203000", Some(BERLIN)));
    assert_eq!(moved.at, utc(2026, 11, 16, 18, 30));
    assert_eq!(
        got.occurrences
            .iter()
            .filter(|o| o.id == "20261116T180000")
            .count(),
        1,
        "the original is gone"
    );
}

#[test]
fn an_override_found_by_its_instant_in_another_form_keeps_the_series_form_for_its_id() {
    let case = weekly().over(Ov {
        id: "20261116T170000Z",
        ..Ov::moved("", "20261116T190000Z", Length::Secs(1800))
    });
    let got = case.run("20261101", "20270131").unwrap();
    let moved = got
        .occurrences
        .iter()
        .find(|o| o.source == Source::Override(0))
        .unwrap();
    assert_eq!(
        moved.id, "20261116T180000",
        "the text a RECURRENCE-ID of this series would carry"
    );
    assert_eq!(got.occurrences.len(), 10);
    assert_eq!(moved.start, when("20261116T190000Z", None), "its own form");
}

#[test]
fn a_cancelled_override_removes_its_instance() {
    let case = weekly().over(Ov::cancelled("20261116T180000"));
    let got = case.run("20261101", "20270131").unwrap();
    assert_eq!(got.occurrences.len(), 9);
    assert!(!ids(&got).contains(&"20261116T180000"));
}

#[test]
fn an_override_moved_into_the_bounds_comes_and_one_moved_out_goes() {
    let case = weekly()
        .over(Ov::moved(
            "20261207T180000",
            "20261117T180000",
            Length::Secs(3600),
        ))
        .over(Ov::moved(
            "20261109T180000",
            "20270105T180000",
            Length::Secs(3600),
        ));
    let got = case.run("20261110", "20261130").unwrap();
    assert_eq!(
        ids(&got),
        [
            "20261116T180000",
            "20261207T180000",
            "20261123T180000",
            "20261130T180000"
        ],
        "the 7th of December came forward to the 17th of November"
    );
    let got = case.run("20261201", "20261215").unwrap();
    assert_eq!(dates(&got), ["20261214"], "the 7th was moved away");
    let got = case.run("20261109", "20261109").unwrap();
    assert!(got.occurrences.is_empty(), "the 9th was moved to January");
    let got = case.run("20270105", "20270105").unwrap();
    assert_eq!(
        ids(&got),
        ["20261109T180000"],
        "and is found there, by its original start"
    );
}

#[test]
fn an_override_that_names_no_instance_still_stands_for_its_own_days() {
    let case = Case::new("20261102T180000")
        .tz(BERLIN)
        .rule("FREQ=WEEKLY;COUNT=2")
        .over(Ov::moved(
            "20261104T120000",
            "20261104T130000",
            Length::Secs(3600),
        ));
    let got = case.run("20261101", "20261130").unwrap();
    assert_eq!(
        ids(&got),
        ["20261102T180000", "20261104T120000", "20261109T180000"]
    );
}

#[test]
fn a_this_and_future_override_makes_the_series_outside_the_subset() {
    let case = weekly().over(Ov {
        future: true,
        ..Ov::moved("20261116T180000", "20261116T193000", Length::Secs(3600))
    });
    let got = case.run("20261101", "20270131").unwrap();
    assert_eq!(got.repeat, Repeat::Outside(Outside::Range));
    assert_eq!(ids(&got), ["20261102T180000"]);
}

#[test]
fn an_all_day_series_with_an_override_and_an_exdate() {
    let case = Case::new("20261102")
        .rule("FREQ=WEEKLY;COUNT=4")
        .ex("20261109")
        .over(Ov::moved("20261116", "20261117", Length::Days(2)));
    let got = case.run("20261101", "20261231").unwrap();
    assert_eq!(ids(&got), ["20261102", "20261116", "20261123"]);
    let moved = &got.occurrences[1];
    assert_eq!(moved.start, when("20261117", None));
    assert_eq!(moved.end, when("20261119", None));
}

#[test]
fn the_edges_of_the_bounds_belong_to_the_window() {
    let case = Case::new("20261102T180000").rule("FREQ=DAILY");
    let got = case.run("20261110", "20261112").unwrap();
    assert_eq!(dates(&got), ["20261110", "20261111", "20261112"]);
    // an event of three days that began two days before the window reaches into it
    let long = Case::new("20261107")
        .len(Length::Days(3))
        .rule("FREQ=WEEKLY;COUNT=3");
    let got = long.run("20261109", "20261110").unwrap();
    assert_eq!(ids(&got), ["20261107"], "7th to the 9th");
    let got = long.run("20261110", "20261110").unwrap();
    assert!(got.occurrences.is_empty(), "the 7th to the 9th has ended");
    let got = long.run("20261112", "20261116").unwrap();
    assert_eq!(ids(&got), ["20261114"], "the next begins on the 14th");
}

#[test]
fn a_long_event_that_began_long_before_the_window_is_found_by_the_skip() {
    let case = Case::new("20200101")
        .len(Length::Days(10))
        .rule("FREQ=YEARLY;BYMONTH=11;BYMONTHDAY=1");
    let got = case.run("20261105", "20261105").unwrap();
    assert_eq!(ids(&got), ["20261101"]);
}

#[test]
fn a_series_is_cut_at_the_occurrence_cap_and_the_cut_is_said() {
    let case = Case::new("20200101T090000").rule("FREQ=DAILY");
    let got = case.run("20200101", "20261231").unwrap();
    assert_eq!(got.occurrences.len(), MAX_OCCURRENCES);
    assert_eq!(got.repeat, Repeat::Cut);
    assert_eq!(
        got.occurrences[0].id, "20200101T090000",
        "the earlier ones are right"
    );
    let exact = case.run("20200101", "20210526").unwrap();
    assert_eq!(exact.occurrences.len(), MAX_OCCURRENCES, "512 days, no cut");
    assert_eq!(exact.repeat, Repeat::Whole);
    let one_more = case.run("20200101", "20210527").unwrap();
    assert_eq!(one_more.repeat, Repeat::Cut);
}

#[test]
fn a_rule_that_needs_more_periods_than_the_cap_is_cut() {
    let case = Case::new("19700101T090000").rule("FREQ=DAILY;COUNT=999999999");
    let got = case.run("99990101", "99991231").unwrap();
    assert_eq!(got.repeat, Repeat::Cut);
    assert!(got.occurrences.is_empty());
}

#[test]
fn a_rule_that_never_matches_ends_at_the_window() {
    let case = Case::new("20260105T090000").rule("FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30");
    let got = case.run("20260101", "99991231").unwrap();
    assert_eq!(
        ids(&got),
        ["20260105T090000"],
        "only DTSTART, which is always the first instance"
    );
    assert_eq!(got.repeat, Repeat::Whole);
}

#[test]
fn the_last_dates_of_the_calendar_end_the_series_and_do_not_wrap() {
    let case = Case::new("99991230T090000").rule("FREQ=DAILY;COUNT=10");
    let got = case.run("99991201", "99991231").unwrap();
    assert_eq!(ids(&got), ["99991230T090000", "99991231T090000"]);
    let year = Case::new("99990101T090000").rule("FREQ=YEARLY;COUNT=3");
    assert_eq!(
        ids(&year.run("99990101", "99991231").unwrap()),
        ["99990101T090000"]
    );
}

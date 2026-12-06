// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The series of whole objects: the seed's and the generator's, read by `text::ical` and expanded (what a CalDAV read does), and the objects that are damaged, odd or too big.

use super::*;
use crate::params::K_CONN_ITEM_MAX;
use crate::text::ical::{Event, Reader};
use crate::time::Weekday;

pub(super) fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/text/tests/fixtures/ical/seed_py")
        .join(format!("{name}.ics"));
    std::fs::read(path).unwrap()
}

fn read(bytes: &[u8]) -> (Series, Zones) {
    let mut reader = Reader::new(K_CONN_ITEM_MAX);
    let mut series = Series::new();
    let sink = &mut |e: Event<'_>| {
        series.event(&e);
        Ok(())
    };
    reader.feed(bytes, sink).unwrap();
    reader.finish(sink).unwrap();
    (series, reader.zones().clone())
}

fn ics(lines: &[&str]) -> Vec<u8> {
    let mut all = vec!["BEGIN:VCALENDAR"];
    all.extend_from_slice(lines);
    all.push("END:VCALENDAR");
    all.join("\r\n").into_bytes()
}

fn expand_in<'s>(
    series: &'s Series,
    zones: &Zones,
    from: &str,
    to: &str,
) -> Result<Expanded<'s>, Error> {
    let bounds = Bounds::new(day(from), day(to));
    series.expand(zones, &zone("Europe/Berlin"), bounds)
}

#[test]
fn a_weekly_series_with_an_exdate_and_a_moved_occurrence() {
    let (series, zones) = read(&fixture("gen-se-001"));
    assert!(series.repeats());
    let got = expand_in(&series, &zones, "20261109", "20261213").unwrap();
    assert_eq!(got.repeat, Repeat::Whole);
    assert_eq!(
        ids(&got),
        [
            "20261109T100000",
            "20261116T100000",
            "20261130T100000",
            "20261207T100000"
        ],
        "the 23rd is an EXDATE"
    );
    let moved = &got.occurrences[3];
    assert_eq!(moved.source, Source::Override(0));
    assert_eq!(moved.start, when("20261207T113000", Some("Europe/Berlin")));
    assert_eq!(moved.end, when("20261207T123000", Some("Europe/Berlin")));
    assert_eq!(
        got.occurrences[0].end,
        when("20261109T110000", Some("Europe/Berlin"))
    );
}

#[test]
fn the_texts_of_an_occurrence_come_from_its_own_event_or_the_series() {
    let (series, zones) = read(&fixture("gen-se-001"));
    let got = expand_in(&series, &zones, "20261201", "20261213").unwrap();
    let texts: Vec<_> = got
        .occurrences
        .iter()
        .map(|o| series.fields(o.source).summary)
        .collect();
    assert_eq!(
        texts,
        [Some("Café Zürich 1 (moved)")],
        "the 7th is the override"
    );
    let got = expand_in(&series, &zones, "20261109", "20261109").unwrap();
    let plain = series.fields(got.occurrences[0].source);
    assert_eq!(plain.summary, Some("Café Zürich 1"));
    assert_eq!(plain.location, None);

    let object = ics(&[
        "BEGIN:VEVENT",
        "DTSTART:20261102T090000Z",
        "RRULE:FREQ=DAILY;COUNT=2",
        "SUMMARY:Standup",
        "LOCATION:Room 1\\, floor 2",
        "SUMMARY:ignored second",
        "END:VEVENT",
        "BEGIN:VEVENT",
        "RECURRENCE-ID:20261103T090000Z",
        "DTSTART:20261103T100000Z",
        "SUMMARY:Standup (late)",
        "END:VEVENT",
    ]);
    let (series, zones) = read(&object);
    let got = expand_in(&series, &zones, "20261101", "20261231").unwrap();
    let late = series.fields(got.occurrences[1].source);
    assert_eq!(late.summary, Some("Standup (late)"));
    assert_eq!(
        late.location,
        Some("Room 1\\, floor 2"),
        "the master's, the override has none"
    );
    assert_eq!(
        series.fields(got.occurrences[0].source).summary,
        Some("Standup")
    );
    assert_eq!(
        series.fields(Source::Override(9)).summary,
        Some("Standup"),
        "no such override: the master's"
    );
}

#[test]
fn an_until_in_utc_ends_the_series_at_that_instant() {
    let (series, zones) = read(&fixture("gen-se-002"));
    let got = expand_in(&series, &zones, "20261115", "20261213").unwrap();
    assert_eq!(
        ids(&got),
        [
            "20261115T160000",
            "20261129T160000",
            "20261206T160000",
            "20261213T160000"
        ]
    );
    // UNTIL=20280305T215900Z: the Sunday 5 March 2028 at 16:00 CET (15:00Z) is the last one
    let got = expand_in(&series, &zones, "20280226", "20280331").unwrap();
    assert_eq!(ids(&got), ["20280227T160000", "20280305T160000"]);
}

#[test]
fn a_series_without_an_end_is_found_years_ahead() {
    let (series, zones) = read(&fixture("gen-se-003"));
    let got = expand_in(&series, &zones, "20301101", "20301130").unwrap();
    assert_eq!(got.occurrences.len(), 4, "the 3rd, 10th, 17th and 24th");
    for occ in &got.occurrences {
        assert_eq!(occ.start.local().date().unwrap().weekday(), Weekday::Sun);
        assert!(occ.id.ends_with("T190000"));
    }
}

#[test]
fn an_object_that_does_not_repeat_gives_its_one_event() {
    let (series, zones) = read(&fixture("gen-ev-00001"));
    assert!(!series.repeats());
    let got = expand_in(&series, &zones, "20260101", "20271231").unwrap();
    assert_eq!(got.repeat, Repeat::Whole);
    assert_eq!(got.occurrences.len(), 1);
}

#[test]
fn the_length_comes_from_dtend_or_duration_and_an_alarm_is_not_the_event() {
    let object = ics(&[
        "BEGIN:VEVENT",
        "DTSTART:20261102T090000Z",
        "DURATION:PT90M",
        "RRULE:FREQ=DAILY;COUNT=2",
        "BEGIN:VALARM",
        "DURATION:PT5M",
        "DTSTART:20250101T000000Z",
        "END:VALARM",
        "END:VEVENT",
    ]);
    let (series, zones) = read(&object);
    let got = expand_in(&series, &zones, "20261101", "20261231").unwrap();
    assert_eq!(got.occurrences[0].end, when("20261102T103000Z", None));
    let day = ics(&[
        "BEGIN:VEVENT",
        "DTSTART;VALUE=DATE:20261102",
        "DURATION:P2D",
        "RRULE:FREQ=WEEKLY;COUNT=2",
        "END:VEVENT",
    ]);
    let (series, zones) = read(&day);
    let got = expand_in(&series, &zones, "20261101", "20261231").unwrap();
    assert_eq!(got.occurrences[1].end, when("20261111", None));
    let open = ics(&["BEGIN:VEVENT", "DTSTART;VALUE=DATE:20261102", "END:VEVENT"]);
    let (series, zones) = read(&open);
    let got = expand_in(&series, &zones, "20261101", "20261231").unwrap();
    assert_eq!(
        got.occurrences[0].end,
        when("20261103", None),
        "an all-day event without an end is one day"
    );
}

#[test]
fn a_property_the_series_cannot_read_makes_it_outside_the_subset() {
    for line in [
        "RDATE;VALUE=PERIOD:20261110T090000Z/PT1H",
        "EXDATE:not-a-date",
        "DURATION:soon",
        "RRULE:FREQ=DAILY;COUNT=2",
        "DTSTART:20261102T090000Z",
    ] {
        let object = ics(&[
            "BEGIN:VEVENT",
            "DTSTART:20261102T090000Z",
            "RRULE:FREQ=DAILY;COUNT=3",
            line,
            "END:VEVENT",
        ]);
        let (series, zones) = read(&object);
        let got = expand_in(&series, &zones, "20261101", "20261231").unwrap();
        assert_eq!(got.repeat, Repeat::Outside(Outside::Syntax), "{line}");
        assert_eq!(got.occurrences.len(), 1, "{line}");
    }
}

#[test]
fn an_override_the_series_cannot_read_makes_it_outside_the_subset() {
    let object = ics(&[
        "BEGIN:VEVENT",
        "DTSTART:20261102T090000Z",
        "RRULE:FREQ=DAILY;COUNT=3",
        "END:VEVENT",
        "BEGIN:VEVENT",
        "RECURRENCE-ID:20261103T090000Z",
        "DTSTART:garbage",
        "END:VEVENT",
    ]);
    let (series, zones) = read(&object);
    let got = expand_in(&series, &zones, "20261101", "20261231").unwrap();
    assert_eq!(got.repeat, Repeat::Outside(Outside::Syntax));
}

#[test]
fn a_cancelled_or_future_override_is_read_from_status_and_range() {
    let object = ics(&[
        "BEGIN:VEVENT",
        "DTSTART:20261102T090000Z",
        "RRULE:FREQ=DAILY;COUNT=3",
        "END:VEVENT",
        "BEGIN:VEVENT",
        "RECURRENCE-ID:20261103T090000Z",
        "DTSTART:20261103T090000Z",
        "STATUS:CANCELLED",
        "END:VEVENT",
    ]);
    let (series, zones) = read(&object);
    let got = expand_in(&series, &zones, "20261101", "20261231").unwrap();
    assert_eq!(ids(&got), ["20261102T090000Z", "20261104T090000Z"]);
    let future = ics(&[
        "BEGIN:VEVENT",
        "DTSTART:20261102T090000Z",
        "RRULE:FREQ=DAILY;COUNT=3",
        "END:VEVENT",
        "BEGIN:VEVENT",
        "RECURRENCE-ID;RANGE=THISANDFUTURE:20261103T090000Z",
        "DTSTART:20261103T100000Z",
        "END:VEVENT",
    ]);
    let (series, zones) = read(&future);
    let got = expand_in(&series, &zones, "20261101", "20261231").unwrap();
    assert_eq!(got.repeat, Repeat::Outside(Outside::Range));
}

#[test]
fn an_object_with_overrides_only_or_no_start_cannot_be_expanded() {
    let only = ics(&[
        "BEGIN:VEVENT",
        "RECURRENCE-ID:20261103T090000Z",
        "DTSTART:20261103T090000Z",
        "END:VEVENT",
    ]);
    let (series, zones) = read(&only);
    assert_eq!(
        expand_in(&series, &zones, "20261101", "20261231").unwrap_err(),
        Error::NoMaster
    );
    let none = ics(&["BEGIN:VEVENT", "SUMMARY:x", "END:VEVENT"]);
    let (series, zones) = read(&none);
    assert_eq!(
        expand_in(&series, &zones, "20261101", "20261231").unwrap_err(),
        Error::Start
    );
    let empty = ics(&[]);
    let (series, zones) = read(&empty);
    assert!(!series.repeats());
    assert_eq!(
        expand_in(&series, &zones, "20261101", "20261231").unwrap_err(),
        Error::NoMaster
    );
}

#[test]
fn a_zone_the_object_defines_is_used() {
    let object = ics(&[
        "BEGIN:VTIMEZONE",
        "TZID:Custom/Fixed",
        "BEGIN:STANDARD",
        "DTSTART:19700101T000000",
        "TZOFFSETFROM:+0530",
        "TZOFFSETTO:+0530",
        "END:STANDARD",
        "END:VTIMEZONE",
        "BEGIN:VEVENT",
        "DTSTART;TZID=Custom/Fixed:20261102T090000",
        "RRULE:FREQ=DAILY;COUNT=2",
        "END:VEVENT",
    ]);
    let (series, zones) = read(&object);
    let got = expand_in(&series, &zones, "20261101", "20261231").unwrap();
    assert_eq!(got.occurrences[0].at, utc(2026, 11, 2, 3, 30));
    let unknown = ics(&[
        "BEGIN:VEVENT",
        "DTSTART;TZID=Nowhere/Land:20261102T090000",
        "END:VEVENT",
    ]);
    let (series, zones) = read(&unknown);
    assert_eq!(
        expand_in(&series, &zones, "20261101", "20261231").unwrap_err(),
        Error::Zone
    );
}

#[test]
fn the_bounds_of_what_a_series_keeps_make_it_outside_the_subset() {
    let mut lines = vec![
        "BEGIN:VEVENT",
        "DTSTART:20261102T090000Z",
        "RRULE:FREQ=DAILY;COUNT=3",
        "END:VEVENT",
    ];
    let overrides: Vec<String> = (0..MAX_PARTS)
        .flat_map(|i| {
            let at = format!("2026{:02}{:02}T090000Z", 1 + i % 12, 1 + i % 28);
            [
                "BEGIN:VEVENT".to_owned(),
                format!("RECURRENCE-ID:{at}"),
                format!("DTSTART:{at}"),
                "END:VEVENT".to_owned(),
            ]
        })
        .collect();
    lines.extend(overrides.iter().map(String::as_str));
    let (series, zones) = read(&ics(&lines));
    let got = expand_in(&series, &zones, "20261101", "20261231").unwrap();
    assert_eq!(
        got.repeat,
        Repeat::Outside(Outside::Syntax),
        "one part too many"
    );

    let many: Vec<String> = (0..=MAX_DATES / 100)
        .map(|n| {
            format!(
                "EXDATE:{}",
                (0..100)
                    .map(|i| format!("2027{:02}{:02}T090000Z", 1 + (n + i) % 12, 1 + i % 28))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        })
        .collect();
    let mut lines = vec![
        "BEGIN:VEVENT",
        "DTSTART:20261102T090000Z",
        "RRULE:FREQ=DAILY;COUNT=3",
    ];
    lines.extend(many.iter().map(String::as_str));
    lines.push("END:VEVENT");
    let (series, zones) = read(&ics(&lines));
    let got = expand_in(&series, &zones, "20261101", "20261231").unwrap();
    assert_eq!(
        got.repeat,
        Repeat::Outside(Outside::Syntax),
        "too many dates"
    );

    let long_rule = format!("RRULE:FREQ=DAILY;{}", "A".repeat(MAX_TEXT));
    let object = ics(&[
        "BEGIN:VEVENT",
        "DTSTART:20261102T090000Z",
        &long_rule,
        "END:VEVENT",
    ]);
    let (series, zones) = read(&object);
    let got = expand_in(&series, &zones, "20261101", "20261231").unwrap();
    assert_eq!(
        got.repeat,
        Repeat::Outside(Outside::Syntax),
        "a rule over the bound"
    );
}

#[test]
fn a_series_can_be_reset_and_used_again() {
    let (mut series, zones) = read(&fixture("gen-se-001"));
    series.reset();
    assert!(!series.repeats());
    assert_eq!(
        expand_in(&series, &zones, "20261101", "20261231").unwrap_err(),
        Error::NoMaster
    );
}

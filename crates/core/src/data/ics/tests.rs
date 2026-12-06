// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The event file: escaping, folding of multibyte
//! text, the `VTIMEZONE` of every zone of the table against the rule it comes from, a fixed
//! offset, an all-day event, the ends, the alarms, and a line-level reader of the whole file.

use super::*;
use crate::agenda::journal::{SourceRow, WhenRow};
use crate::time::UnixSecs;

const CHANGED: i64 = 1_793_541_731; // 2026-11-01T14:02:11Z
const CREATED: i64 = 1_790_000_000;

fn row(title: &str) -> EventRow {
    EventRow {
        id: 7,
        title: title.to_owned(),
        start_date: Some("2026-11-03".to_owned()),
        start_time: Some("14:30".to_owned()),
        zone: Some("Europe/Berlin".to_owned()),
        end: EndRow::Point,
        place: String::new(),
        people: Vec::new(),
        notes: String::new(),
        reminders: Vec::new(),
        date_phrase: String::new(),
        date_origin: Default::default(),
        source: SourceRow::Page,
        created: CREATED,
        changed: CHANGED,
        remote_id: String::new(),
        link: None,
    }
}

fn made(row: &EventRow) -> String {
    file(&Item::of_row(row), "nota-1a2b", None).expect("a dated event")
}

/// Content lines, unfolded; the file's own rules checked on the way.
fn lines(file: &str) -> Vec<String> {
    assert!(file.ends_with("\r\n"), "ends with CRLF");
    assert!(
        file.matches('\n').count() == file.matches("\r\n").count(),
        "no bare LF"
    );
    let physical: Vec<&str> = file.strip_suffix("\r\n").unwrap().split("\r\n").collect();
    let mut out: Vec<String> = Vec::new();
    for p in physical {
        assert!(p.len() <= 75, "{} octets: {p:?}", p.len());
        match p.strip_prefix(' ') {
            Some(more) => out.last_mut().expect("a line to continue").push_str(more),
            None => out.push(p.to_owned()),
        }
    }
    out
}

/// The nesting and the property names of a file, as a calendar reader needs them.
fn structure(file: &str) -> Vec<String> {
    let all = lines(file);
    let mut open: Vec<&str> = Vec::new();
    for l in &all {
        let (head, _) = l
            .split_once(':')
            .unwrap_or_else(|| panic!("no colon: {l:?}"));
        let name = head.split(';').next().unwrap();
        assert!(
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_uppercase() || b == b'-'),
            "property name {name:?}"
        );
        for param in head.split(';').skip(1) {
            assert!(param.contains('='), "parameter {param:?} of {l:?}");
        }
        match name {
            "BEGIN" => open.push(l.split_once(':').unwrap().1),
            "END" => assert_eq!(open.pop(), Some(l.split_once(':').unwrap().1), "{l}"),
            _ => assert!(!open.is_empty(), "{l} outside a component"),
        }
    }
    assert!(open.is_empty());
    assert_eq!(all[0], "BEGIN:VCALENDAR");
    assert_eq!(all[1], "VERSION:2.0");
    assert_eq!(all.last().unwrap(), "END:VCALENDAR");
    all
}

fn has(all: &[String], line: &str) -> bool {
    all.iter().any(|l| l == line)
}

// --- Escaping and folding ----------------------------------------------------------------------

#[test]
fn text_is_escaped_as_rfc_5545_says() {
    assert_eq!(text("a\\b;c,d"), "a\\\\b\\;c\\,d");
    assert_eq!(text("one\ntwo\r\nthree\rfour"), "one\\ntwo\\nthree\\nfour");
    assert_eq!(text("tab\there"), "tab\there");
    assert_eq!(text("x\u{0}\u{7}\u{8}\u{1b}\u{7f}y"), "xy");
    assert_eq!(text("é € 😀"), "é € 😀");
}

#[test]
fn a_hostile_title_cannot_start_a_property_or_close_the_event() {
    let mut r = row("x\r\nEND:VEVENT\r\nATTENDEE:mailto:a@b.c;CN=\"y\",z");
    r.place = "p\nBEGIN:VALARM".to_owned();
    r.notes = "n\r\nEND:VCALENDAR".to_owned();
    r.people = vec!["q\nX-EVIL:1".to_owned()];
    let all = structure(&made(&r));
    assert_eq!(
        all.iter().filter(|l| l.starts_with("END:VEVENT")).count(),
        1
    );
    assert_eq!(
        all.iter().filter(|l| l.starts_with("BEGIN:VALARM")).count(),
        0
    );
    assert!(all
        .iter()
        .all(|l| !l.starts_with("ATTENDEE") && !l.starts_with("X-EVIL")));
    assert!(has(
        &all,
        "SUMMARY:x\\nEND:VEVENT\\nATTENDEE:mailto:a@b.c\\;CN=\"y\"\\,z"
    ));
}

#[test]
fn a_line_folds_at_75_octets_and_never_inside_a_character() {
    for unit in ["a", "ü", "€", "😀"] {
        for n in [1, 17, 18, 24, 25, 37, 38, 74, 75, 76, 100, 300] {
            let long = unit.repeat(n);
            let mut out = String::new();
            line(&mut out, &format!("SUMMARY:{long}"));
            let physical: Vec<&str> = out.strip_suffix("\r\n").unwrap().split("\r\n").collect();
            assert!(physical.iter().all(|p| p.len() <= 75), "{unit} × {n}");
            assert!(physical[1..].iter().all(|p| p.starts_with(' ')));
            // Every piece is whole characters (a `str` slice would have panicked) and the pieces,
            // unfolded, are the line.
            let unfolded: String = physical
                .iter()
                .enumerate()
                .map(|(i, p)| if i == 0 { *p } else { &p[1..] })
                .collect();
            assert_eq!(unfolded, format!("SUMMARY:{long}"));
            // Full lines: a fold happens only when the next character would not fit.
            for p in &physical[..physical.len() - 1] {
                assert!(p.len() > 75 - 4, "a line folded early: {} octets", p.len());
            }
        }
    }
    let exact = format!("SUMMARY:{}", "x".repeat(75 - "SUMMARY:".len()));
    let mut out = String::new();
    line(&mut out, &exact);
    assert_eq!(out, format!("{exact}\r\n"), "75 octets stay on one line");
    let mut out = String::new();
    line(&mut out, &format!("{exact}y"));
    assert_eq!(out, format!("{exact}\r\n y\r\n"), "76 octets fold");
}

#[test]
fn a_long_multibyte_title_survives_the_whole_file() {
    let title = "Zahnärztin Müller – Kontrolle € 😀 ".repeat(8);
    let all = structure(&made(&row(&title)));
    assert!(has(&all, &format!("SUMMARY:{}", text(&title))));
}

// --- The event ---------------------------------------------------------------------------------

fn dentist() -> EventRow {
    let mut r = row("Dentist");
    r.end = EndRow::Length(45);
    r.place = "Praxis Dr. Müller, Hauptstr. 5".to_owned();
    r.people = vec!["Anna".to_owned(), "Ben".to_owned()];
    r.notes = "Bring the card; ask about X-ray\nSecond line".to_owned();
    r.reminders = vec![
        ReminderRow {
            spec: ReminderSpecRow::Before(15),
            state: Default::default(),
            o: false,
        },
        ReminderRow {
            spec: ReminderSpecRow::At(WhenRow {
                date: "2026-11-02".to_owned(),
                time: Some("18:00".to_owned()),
                zone: "Europe/Berlin".to_owned(),
            }),
            state: Default::default(),
            o: false,
        },
    ];
    r
}

#[test]
fn an_event_with_everything_is_the_file_a_calendar_reads() {
    let all = structure(&made(&dentist()));
    let uid = format!("UID:{:x}-e7@nota-1a2b", CREATED);
    let event: Vec<&str> = all
        .iter()
        .skip_while(|l| *l != "BEGIN:VEVENT")
        .map(String::as_str)
        .collect();
    assert_eq!(
        event,
        [
            "BEGIN:VEVENT",
            uid.as_str(),
            "DTSTAMP:20261101T140211Z",
            "DTSTART;TZID=Europe/Berlin:20261103T143000",
            "DTEND;TZID=Europe/Berlin:20261103T151500",
            "SUMMARY:Dentist",
            "LOCATION:Praxis Dr. Müller\\, Hauptstr. 5",
            "DESCRIPTION:Bring the card\\; ask about X-ray\\nSecond line\\n\\nPeople: Anna\\, Ben",
            "BEGIN:VALARM",
            "TRIGGER:-PT15M",
            "ACTION:DISPLAY",
            "DESCRIPTION:Dentist",
            "END:VALARM",
            "BEGIN:VALARM",
            "TRIGGER;VALUE=DATE-TIME:20261102T170000Z",
            "ACTION:DISPLAY",
            "DESCRIPTION:Dentist",
            "END:VALARM",
            "END:VEVENT",
            "END:VCALENDAR",
        ]
    );
    assert!(has(&all, "PRODID:-//microNOTA//NOTA//EN"));
    assert!(has(&all, "TZID:Europe/Berlin"));
}

#[test]
fn the_uid_is_stable_and_differs_after_a_reset() {
    let a = made(&row("A"));
    assert_eq!(a, made(&row("A")));
    let mut again = row("A");
    again.created += 1;
    let uid = |f: &str| {
        lines(f)
            .into_iter()
            .find(|l| l.starts_with("UID:"))
            .unwrap()
    };
    assert_ne!(uid(&a), uid(&made(&again)));
    let mut edited = row("A edited");
    edited.changed += 60;
    assert_eq!(uid(&a), uid(&made(&edited)), "an edit keeps the UID");
}

#[test]
fn the_ends() {
    let end = |end: EndRow, time: Option<&str>| {
        let mut r = row("E");
        r.end = end;
        r.start_time = time.map(str::to_owned);
        lines(&made(&r))
            .into_iter()
            .find(|l| l.starts_with("DTEND"))
    };
    let until = |d: &str, t: Option<&str>| EndRow::Until {
        date: d.to_owned(),
        time: t.map(str::to_owned),
    };
    assert_eq!(
        end(EndRow::Point, Some("14:30")),
        None,
        "a point has no end"
    );
    assert_eq!(
        end(EndRow::Length(45), Some("14:30")).unwrap(),
        "DTEND;TZID=Europe/Berlin:20261103T151500"
    );
    assert_eq!(
        end(EndRow::Length(60 * 10), Some("14:30")).unwrap(),
        "DTEND;TZID=Europe/Berlin:20261104T003000",
        "a length over midnight"
    );
    assert_eq!(
        end(until("2026-11-03", Some("16:00")), Some("14:30")).unwrap(),
        "DTEND;TZID=Europe/Berlin:20261103T160000"
    );
    assert_eq!(
        end(until("2026-11-04", None), Some("14:30")).unwrap(),
        "DTEND;TZID=Europe/Berlin:20261105T000000",
        "a date only ends the day, as the calendar draws it"
    );
    assert_eq!(
        end(until("2026-12-31", Some("23:00")), Some("14:30")).unwrap(),
        "DTEND;TZID=Europe/Berlin:20261231T230000"
    );
}

#[test]
fn an_all_day_event_is_a_date_with_no_zone_and_ends_the_morning_after() {
    let mut r = row("Holiday");
    r.start_time = None;
    let f = made(&r);
    let all = structure(&f);
    assert!(has(&all, "DTSTART;VALUE=DATE:20261103"));
    assert!(has(&all, "DTEND;VALUE=DATE:20261104"));
    assert!(!f.contains("VTIMEZONE") && !f.contains("TZID"), "{f}");

    r.end = EndRow::Until {
        date: "2026-11-06".to_owned(),
        time: None,
    };
    let all = structure(&made(&r));
    assert!(has(&all, "DTEND;VALUE=DATE:20261107"), "{all:?}");

    r.end = EndRow::Length(30);
    let all = structure(&made(&r));
    assert!(
        has(&all, "DTEND;VALUE=DATE:20261104"),
        "a length means nothing all day"
    );
}

#[test]
fn a_year_end_and_a_leap_day_roll_over() {
    let mut r = row("NYE");
    r.start_date = Some("2026-12-31".to_owned());
    r.start_time = None;
    assert!(has(&structure(&made(&r)), "DTEND;VALUE=DATE:20270101"));
    r.start_date = Some("2028-02-28".to_owned());
    r.end = EndRow::Until {
        date: "2028-02-29".to_owned(),
        time: None,
    };
    assert!(has(&structure(&made(&r)), "DTEND;VALUE=DATE:20280301"));
}

#[test]
fn an_undated_or_unreadable_event_has_no_file() {
    let mut r = row("Someday");
    r.start_date = None;
    r.start_time = None;
    assert_eq!(file(&Item::of_row(&r), "nota", None), None);
    let mut out = String::new();
    assert!(!event(&mut out, &Item::of_row(&r), "nota", Zone::Utc));
    assert!(out.is_empty(), "nothing written for an undated event");
    let mut bad = row("Bad");
    bad.start_date = Some("2026-02-30".to_owned());
    assert_eq!(file(&Item::of_row(&bad), "nota", None), None);
}

#[test]
fn a_time_with_no_zone_is_told_in_utc_and_the_device_zone_stands_in() {
    let mut r = row("Z");
    r.zone = None;
    let f = made(&r);
    assert!(has(&structure(&f), "DTSTART:20261103T143000Z"));
    assert!(!f.contains("VTIMEZONE"));
    r.zone = Some("UTC".to_owned());
    assert!(has(&structure(&made(&r)), "DTSTART:20261103T143000Z"));

    r.zone = None;
    let berlin = ZoneName::parse("Europe/Berlin").ok();
    let f = file(&Item::of_row(&r), "nota", berlin).unwrap();
    assert!(has(
        &structure(&f),
        "DTSTART;TZID=Europe/Berlin:20261103T143000"
    ));
    r.zone = Some("Not/AZone".to_owned());
    let f = file(&Item::of_row(&r), "nota", berlin).unwrap();
    assert!(has(
        &structure(&f),
        "DTSTART;TZID=Europe/Berlin:20261103T143000"
    ));
    r.zone = Some("Asia/Kolkata".to_owned());
    let f = file(&Item::of_row(&r), "nota", berlin).unwrap();
    assert!(
        has(&structure(&f), "DTSTART;TZID=Asia/Kolkata:20261103T143000"),
        "the event's own zone beats the device's"
    );
}

#[test]
fn an_alias_zone_is_written_by_its_canonical_name() {
    let mut r = row("A");
    r.zone = Some("Asia/Calcutta".to_owned());
    let all = structure(&made(&r));
    assert!(has(&all, "TZID:Asia/Kolkata"));
    assert!(has(&all, "DTSTART;TZID=Asia/Kolkata:20261103T143000"));
}

#[test]
fn the_alarms() {
    let alarm = |spec: ReminderSpecRow| {
        let mut r = row("Al");
        r.reminders = vec![ReminderRow {
            spec,
            state: Default::default(),
            o: false,
        }];
        lines(&made(&r))
            .into_iter()
            .find(|l| l.starts_with("TRIGGER"))
    };
    assert_eq!(alarm(ReminderSpecRow::Before(0)).unwrap(), "TRIGGER:PT0M");
    assert_eq!(
        alarm(ReminderSpecRow::Before(1440)).unwrap(),
        "TRIGGER:-PT1440M"
    );
    let at = |date: &str, time: Option<&str>, zone: &str| {
        alarm(ReminderSpecRow::At(WhenRow {
            date: date.to_owned(),
            time: time.map(str::to_owned),
            zone: zone.to_owned(),
        }))
    };
    // Berlin is on summer time in July (+2) and on winter time in January (+1).
    assert_eq!(
        at("2026-07-01", Some("09:00"), "Europe/Berlin").unwrap(),
        "TRIGGER;VALUE=DATE-TIME:20260701T070000Z"
    );
    assert_eq!(
        at("2026-01-15", Some("09:00"), "Europe/Berlin").unwrap(),
        "TRIGGER;VALUE=DATE-TIME:20260115T080000Z"
    );
    assert_eq!(
        at("2026-07-01", Some("09:00"), "UTC").unwrap(),
        "TRIGGER;VALUE=DATE-TIME:20260701T090000Z"
    );
    assert_eq!(
        at("2026-07-01", None, "UTC"),
        None,
        "an alarm needs a clock"
    );
    assert_eq!(at("2026-02-30", Some("09:00"), "UTC"), None);
}

// --- The time zone -----------------------------------------------------------------------------

fn zone_text(name: &'static str, years: RangeInclusive<i64>) -> String {
    let mut out = String::new();
    timezone(&mut out, Zone::Named(name), years);
    out
}

#[test]
fn berlin_is_the_two_observances_the_rule_says() {
    let f = zone_text("Europe/Berlin", 2025..=2027);
    assert_eq!(
        f.split("\r\n").collect::<Vec<_>>(),
        [
            "BEGIN:VTIMEZONE",
            "TZID:Europe/Berlin",
            "BEGIN:STANDARD",
            "DTSTART:19701025T030000",
            "TZOFFSETFROM:+0200",
            "TZOFFSETTO:+0100",
            "RRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU",
            "END:STANDARD",
            "BEGIN:DAYLIGHT",
            "DTSTART:19700329T020000",
            "TZOFFSETFROM:+0100",
            "TZOFFSETTO:+0200",
            "RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU",
            "END:DAYLIGHT",
            "END:VTIMEZONE",
            "",
        ]
    );
}

#[test]
fn a_fixed_offset_is_one_standard_with_no_rule() {
    let f = zone_text("Asia/Kolkata", 2025..=2027);
    assert_eq!(
        f.split("\r\n").collect::<Vec<_>>(),
        [
            "BEGIN:VTIMEZONE",
            "TZID:Asia/Kolkata",
            "BEGIN:STANDARD",
            "DTSTART:19700101T000000",
            "TZOFFSETFROM:+0530",
            "TZOFFSETTO:+0530",
            "END:STANDARD",
            "END:VTIMEZONE",
            "",
        ]
    );
    let f = zone_text("America/St_Johns", 2025..=2027);
    assert!(f.contains("-0330") && f.contains("-0230"), "{f}");
    assert!(!f.contains("TZOFFSETFROM:+"), "{f}");
}

#[test]
fn utc_has_no_timezone_component() {
    let mut out = String::new();
    timezone(&mut out, Zone::Utc, 2025..=2027);
    assert!(out.is_empty());
}

struct Observance {
    from: i32,
    to: i32,
    start: String,
    rule: Option<(u32, i64, i64)>,
    dates: Vec<String>,
}

fn east(text: &str) -> i32 {
    let sign = if text.starts_with('-') { -1 } else { 1 };
    let n: i32 = text[1..3].parse::<i32>().unwrap() * 3600
        + text[3..5].parse::<i32>().unwrap() * 60
        + text.get(5..7).map_or(0, |s| s.parse::<i32>().unwrap());
    sign * n
}

fn observances(file: &str) -> Vec<Observance> {
    let mut found = Vec::new();
    let mut now: Option<Observance> = None;
    for l in lines(file) {
        let (name, value) = l.split_once(':').unwrap();
        match name {
            "BEGIN" if value == "STANDARD" || value == "DAYLIGHT" => {
                now = Some(Observance {
                    from: 0,
                    to: 0,
                    start: String::new(),
                    rule: None,
                    dates: Vec::new(),
                });
            }
            "END" if value == "STANDARD" || value == "DAYLIGHT" => found.push(now.take().unwrap()),
            "DTSTART" => now.as_mut().unwrap().start = value.to_owned(),
            "TZOFFSETFROM" => now.as_mut().unwrap().from = east(value),
            "TZOFFSETTO" => now.as_mut().unwrap().to = east(value),
            "RRULE" => {
                let parts: std::collections::HashMap<&str, &str> =
                    value.split(';').filter_map(|p| p.split_once('=')).collect();
                assert_eq!(parts["FREQ"], "YEARLY");
                let by = parts["BYDAY"];
                let weekday = WEEKDAYS.iter().position(|d| by.ends_with(d)).unwrap();
                let nth: i64 = by[..by.len() - 2].parse().unwrap();
                now.as_mut().unwrap().rule = Some((
                    parts["BYMONTH"].parse().unwrap(),
                    nth,
                    i64::try_from(weekday).unwrap(),
                ));
            }
            "RDATE" => now
                .as_mut()
                .unwrap()
                .dates
                .extend(value.split(',').map(str::to_owned)),
            _ => {}
        }
    }
    found
}

fn wall_of(stamp: &str) -> i64 {
    let n = |r: std::ops::Range<usize>| stamp[r].parse::<i64>().unwrap();
    let date = CivilDate::new(
        u16::try_from(n(0..4)).unwrap(),
        n(4..6) as u8,
        n(6..8) as u8,
    )
    .unwrap();
    date.days() * DAY + n(9..11) * 3600 + n(11..13) * 60 + n(13..15)
}

/// The local date of the `nth` (or last, -1) weekday of a month.
fn nth_day(year: i64, month: u32, nth: i64, weekday: i64) -> i64 {
    let first = CivilDate::new(u16::try_from(year).unwrap(), month as u8, 1).unwrap();
    let on = |day: i64| (first.days() + day + 4).rem_euclid(7) == weekday;
    let length = i64::from(first.last_of_month().day());
    if nth > 0 {
        let day = (0..7).find(|d| on(*d)).unwrap();
        first.days() + day + 7 * (nth - 1)
    } else {
        let day = (0..length).rev().find(|d| on(*d)).unwrap();
        first.days() + day
    }
}

#[test]
fn every_zone_of_the_table_is_told_as_its_rule_changes_the_clock() {
    let mut zones = 0;
    let mut listed = 0;
    for (name, text) in tzdb::ZONES {
        let rule = tzdb::lookup(name).unwrap();
        let file = zone_text(name, 2025..=2027);
        let all = observances(&file);
        let Some(dst) = rule.daylight() else {
            assert_eq!(all.len(), 1, "{name}");
            assert_eq!(
                (all[0].from, all[0].to),
                (rule.std_east_secs(), rule.std_east_secs())
            );
            assert!(
                all[0].rule.is_none() && all[0].dates.is_empty(),
                "{name}: {file}"
            );
            continue;
        };
        zones += 1;
        assert_eq!(all.len(), 2, "{name} ({text})");
        for obs in &all {
            assert_ne!(obs.from, obs.to, "{name}");
            // The instants the file says the clock changes, against the rule's own offsets.
            let mut onsets = Vec::new();
            match obs.rule {
                Some((month, nth, weekday)) => {
                    assert!(obs.dates.is_empty(), "{name}");
                    let time = wall_of(&obs.start).rem_euclid(DAY);
                    for year in 2025..=2027 {
                        onsets.push(nth_day(year, month, nth, weekday) * DAY + time);
                    }
                }
                None => {
                    listed += 1;
                    assert_eq!(
                        obs.dates.len(),
                        2,
                        "{name}: three years, the first is DTSTART"
                    );
                    onsets.push(wall_of(&obs.start));
                    onsets.extend(obs.dates.iter().map(|d| wall_of(d)));
                }
            }
            assert_eq!(onsets.len(), 3, "{name}");
            for wall in onsets {
                let at = UnixSecs::new(wall - i64::from(obs.from));
                let before = rule.offset_at(UnixSecs::new(at.get() - 1)).east_secs;
                let after = rule.offset_at(at).east_secs;
                assert_eq!(
                    (before, after),
                    (obs.from, obs.to),
                    "{name} at {wall}: {file}"
                );
            }
        }
        let tos: Vec<i32> = all.iter().map(|o| o.to).collect();
        assert!(
            tos.contains(&rule.std_east_secs()) && tos.contains(&dst.east_secs),
            "{name}"
        );
    }
    assert!(
        zones > 80,
        "the table has many daylight-saving zones ({zones})"
    );
    assert!(
        (2..=24).contains(&listed),
        "only the zones with a transition time outside its day list dates ({listed})"
    );
}

#[test]
fn a_transition_outside_its_day_lists_its_dates() {
    // Egypt ends daylight saving at 24:00 on a Thursday: Friday's midnight, not a Thursday rule.
    let f = zone_text("Africa/Cairo", 2025..=2027);
    assert!(f.contains("RDATE:"), "{f}");
    assert!(f.contains("RRULE:FREQ=YEARLY;BYMONTH=4;BYDAY=-1FR"), "{f}");
    let f = zone_text("America/Nuuk", 2025..=2027);
    assert!(f.contains("RDATE:"), "{f}");
}

#[test]
fn the_years_are_the_events_and_one_each_side() {
    let r = row("Y");
    assert_eq!(years(&Item::of_row(&r)), 2025..=2027);
}

#[test]
fn an_event_far_from_now_is_still_a_whole_file() {
    let mut r = row("Far");
    r.start_date = Some("2099-07-01".to_owned());
    structure(&made(&r));
    r.start_date = Some("1970-01-01".to_owned());
    structure(&made(&r));
    r.zone = Some("Africa/Cairo".to_owned());
    r.start_date = Some("1970-01-01".to_owned());
    structure(&made(&r));
}

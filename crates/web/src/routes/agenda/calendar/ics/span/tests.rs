// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The week's and the month's calendar file through the routes: which events a span holds, one
//! `VTIMEZONE` for each zone, the file's order and
//! escaping, the span with no file, the headers, and the producer with a buffer of any size.

use nota_core::agenda::edit::EventForm;
use nota_core::agenda::journal::EndRow;
use nota_core::data::ics;
use nota_core::settings::ZoneName;

use super::SpanFile;
use crate::backend::WebBackend;
use crate::fake::FakeBackend;
use crate::http::Producer;
use crate::routes::test_http::{dechunk, get, post, request};

fn event(title: &str, date: &str, time: Option<&str>, end: EndRow) -> EventForm {
    EventForm {
        title: title.to_owned(),
        start_date: Some(date.to_owned()),
        start_time: time.map(str::to_owned),
        end,
        place: String::new(),
        people: Vec::new(),
        notes: String::new(),
        reminders: Vec::new(),
    }
}

fn at(title: &str, date: &str, time: &str) -> EventForm {
    event(title, date, Some(time), EndRow::Length(30))
}

fn all_day(title: &str, date: &str) -> EventForm {
    event(title, date, None, EndRow::Point)
}

fn file_of(fake: &FakeBackend, path: &str) -> String {
    let answer = get(fake, path);
    assert_eq!(answer.code, 200, "{path}: {}", answer.head);
    String::from_utf8(dechunk(&answer.body)).expect("text")
}

fn titles(file: &str) -> Vec<String> {
    file.replace("\r\n ", "")
        .split("\r\n")
        .filter_map(|line| line.strip_prefix("SUMMARY:"))
        .map(str::to_owned)
        .collect()
}

/// A week of 2026-W45 (Monday 2 November to Sunday 8 November), with events at both edges and
/// just outside them.
fn november() -> FakeBackend {
    let fake = FakeBackend::new(0);
    for form in [
        at("before", "2026-11-01", "23:30"),
        at("monday early", "2026-11-02", "00:00"),
        at("wednesday", "2026-11-04", "09:00"),
        all_day("sunday", "2026-11-08"),
        at("sunday late", "2026-11-08", "23:59"),
        at("after", "2026-11-09", "00:00"),
    ] {
        fake.add_event(form).expect("added");
    }
    fake
}

#[test]
fn a_week_holds_the_events_on_its_days_in_the_order_they_begin() {
    let fake = november();
    let file = file_of(&fake, "/calendar.ics?week=2026-W45");
    assert_eq!(
        titles(&file),
        ["monday early", "wednesday", "sunday", "sunday late"]
    );
    assert!(file.starts_with("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n"));
    assert!(file.ends_with("END:VEVENT\r\nEND:VCALENDAR\r\n"), "{file}");
    assert_eq!(file.matches("BEGIN:VEVENT").count(), 4);
    assert_eq!(file.matches("END:VEVENT").count(), 4);
}

#[test]
fn a_month_holds_the_events_of_its_own_days_not_the_grids_neighbours() {
    let fake = FakeBackend::new(0);
    for form in [
        at("october 31", "2026-10-31", "20:00"),
        all_day("november 1", "2026-11-01"),
        at("november 15", "2026-11-15", "10:00"),
        at("november 30", "2026-11-30", "23:30"),
        all_day("december 1", "2026-12-01"),
    ] {
        fake.add_event(form).expect("added");
    }
    let file = file_of(&fake, "/calendar.ics?month=2026-11");
    assert_eq!(titles(&file), ["november 1", "november 15", "november 30"]);
}

#[test]
fn a_trip_across_the_edge_of_the_span_is_in_it() {
    let fake = FakeBackend::new(0);
    let trip = event(
        "trip",
        "2026-10-30",
        None,
        EndRow::Until {
            date: "2026-11-03".to_owned(),
            time: None,
        },
    );
    fake.add_event(trip).expect("added");
    let week = file_of(&fake, "/calendar.ics?week=2026-W45");
    assert_eq!(titles(&week), ["trip"]);
    assert_eq!(get(&fake, "/calendar.ics?week=2026-W46").code, 404);
    assert_eq!(
        titles(&file_of(&fake, "/calendar.ics?month=2026-10")),
        ["trip"]
    );
}

#[test]
fn the_month_wins_over_the_week() {
    let fake = november();
    let both = file_of(&fake, "/calendar.ics?week=2026-W45&month=2026-11");
    assert_eq!(both, file_of(&fake, "/calendar.ics?month=2026-11"));
}

#[test]
fn a_span_with_no_event_has_no_file() {
    let fake = FakeBackend::new(0);
    let answer = get(&fake, "/calendar.ics?week=2026-W45");
    assert_eq!(answer.code, 404);
    assert!(
        answer.text().contains("no calendar file"),
        "{}",
        answer.text()
    );
    assert_eq!(
        answer.header("content-type"),
        Some("text/html; charset=utf-8")
    );

    fake.add_event(EventForm {
        start_date: None,
        ..all_day("loose", "2026-11-03")
    })
    .expect("added");
    assert_eq!(get(&fake, "/calendar.ics?month=2026-11").code, 404);
    fake.add_event(at("far", "2027-03-03", "09:00"))
        .expect("added");
    assert_eq!(get(&fake, "/calendar.ics?month=2026-11").code, 404);
    assert_eq!(get(&fake, "/calendar.ics?month=2027-03").code, 200);
}

#[test]
fn a_span_is_named_or_the_request_is_bad() {
    let fake = november();
    for path in [
        "/calendar.ics",
        "/calendar.ics?week=",
        "/calendar.ics?week=2026-W54",
        "/calendar.ics?week=2025-W53",
        "/calendar.ics?week=2026-45",
        "/calendar.ics?month=2026-13",
        "/calendar.ics?month=2026-1",
        "/calendar.ics?month=1970-01",
        "/calendar.ics?month=nonsense",
        "/calendar.ics?day=2026-11-02",
    ] {
        assert_eq!(get(&fake, path).code, 400, "{path}");
    }
    for path in ["/calendar.ICS", "/calendar.ics/", "/calendar.ics.ics"] {
        assert_eq!(get(&fake, path).code, 404, "{path}");
    }
}

#[test]
fn the_download_is_a_chunked_calendar_file_named_for_the_span() {
    let fake = november();
    let week = get(&fake, "/calendar.ics?week=2026-W45");
    assert_eq!(
        week.header("content-type"),
        Some("text/calendar; charset=utf-8")
    );
    assert_eq!(
        week.header("content-disposition"),
        Some("attachment; filename=\"NOTA week 2026-W45.ics\"")
    );
    assert_eq!(week.header("transfer-encoding"), Some("chunked"));
    assert_eq!(week.header("content-length"), None);
    assert_eq!(week.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(week.header("cache-control"), Some("no-store"));
    let month = get(&fake, "/calendar.ics?month=2026-11");
    assert_eq!(
        month.header("content-disposition"),
        Some("attachment; filename=\"NOTA month 2026-11.ics\"")
    );
}

#[test]
fn the_file_is_a_read_only_route() {
    let fake = november();
    let answer = post(
        &fake,
        "/calendar.ics?week=2026-W45",
        "Sec-Fetch-Site: same-origin\r\n",
        "",
    );
    assert_eq!(answer.code, 405);
    assert_eq!(answer.header("allow"), Some("GET, HEAD"));
    let head = request(
        &fake,
        "HEAD /calendar.ics?week=2026-W45 HTTP/1.1\r\nHost: nota.local\r\n\r\n",
    );
    assert_eq!(head.code, 200);
    assert_eq!(head.header("transfer-encoding"), Some("chunked"));
}

#[test]
fn a_week_of_one_zone_is_the_single_files_writer_around_one_timezone() {
    let fake = november();
    let file = file_of(&fake, "/calendar.ics?week=2026-W45");
    let zone = ZoneName::parse("Europe/Berlin").expect("zone");
    let mut expected = String::new();
    ics::begin(&mut expected);
    // The events' years are all 2026, so the union is 2025 to 2027, as for one event.
    ics::timezone(&mut expected, ics::Zone::Named(zone.as_str()), 2025..=2027);
    for title in ["monday early", "wednesday", "sunday", "sunday late"] {
        let id = fake
            .calendar_events(
                nota_core::date::CivilDate::new(2026, 11, 2).unwrap(),
                nota_core::date::CivilDate::new(2026, 11, 8).unwrap(),
            )
            .expect("events")
            .into_iter()
            .find(|detail| detail.form.title == title)
            .expect("event");
        let item = id.ics();
        assert!(ics::event(
            &mut expected,
            &item,
            "nota",
            ics::zone_of(&item, Some(zone))
        ));
    }
    ics::finish(&mut expected);
    assert_eq!(file, expected);
    assert_eq!(file.matches("BEGIN:VTIMEZONE").count(), 1);
}

#[test]
fn each_event_is_told_in_its_own_zone_with_one_timezone_for_each() {
    let fake = FakeBackend::new(0);
    fake.add_event(at("berlin one", "2026-11-03", "09:00"))
        .unwrap();
    fake.add_event(at("berlin two", "2026-11-04", "09:00"))
        .unwrap();
    fake.set_zone(ZoneName::parse("Africa/Cairo").ok());
    fake.add_event(at("cairo", "2026-11-05", "09:00")).unwrap();
    fake.add_event(all_day("cairo day", "2026-11-06")).unwrap();
    fake.set_zone(None);
    fake.add_event(at("utc", "2026-11-07", "09:00")).unwrap();
    let file = file_of(&fake, "/calendar.ics?week=2026-W45");
    assert_eq!(file.matches("BEGIN:VTIMEZONE").count(), 2, "{file}");
    assert_eq!(file.matches("TZID:Europe/Berlin\r\n").count(), 1);
    assert_eq!(file.matches("TZID:Africa/Cairo\r\n").count(), 1);
    // The zones come before the first event, and each event keeps its own.
    let first_event = file.find("BEGIN:VEVENT").expect("an event");
    assert!(file.rfind("END:VTIMEZONE").expect("zones") < first_event);
    assert_eq!(
        file.matches("DTSTART;TZID=Europe/Berlin:").count(),
        2,
        "{file}"
    );
    assert_eq!(file.matches("DTSTART;TZID=Africa/Cairo:").count(), 1);
    assert!(file.contains("DTSTART:20261107T090000Z\r\n"), "{file}");
    assert!(file.contains("DTSTART;VALUE=DATE:20261106\r\n"));
    assert_eq!(file.matches("BEGIN:VEVENT").count(), 5);
}

#[test]
fn all_day_events_alone_need_no_timezone() {
    let fake = FakeBackend::new(0);
    fake.add_event(all_day("holiday", "2026-11-03")).unwrap();
    let file = file_of(&fake, "/calendar.ics?week=2026-W45");
    assert!(!file.contains("VTIMEZONE"), "{file}");
    assert!(file.contains("DTSTART;VALUE=DATE:20261103\r\n"));
}

#[test]
fn escaping_and_folding_are_the_single_files_for_every_event() {
    let fake = FakeBackend::new(0);
    let hostile = ["Zahnärztin; Müller, \\ 😀"; 6].join(" ");
    fake.add_event(EventForm {
        notes: "line one\nline two\r\nEND:VCALENDAR".to_owned(),
        place: "Praxis, Hauptstr. 5".to_owned(),
        ..at(&hostile, "2026-11-03", "09:00")
    })
    .unwrap();
    fake.add_event(at("BEGIN:VEVENT\r\nX-Evil:1", "2026-11-04", "09:00"))
        .unwrap();
    let file = file_of(&fake, "/calendar.ics?week=2026-W45");
    assert!(
        !file.replace("\r\n", "").contains('\n'),
        "a bare line break"
    );
    for line in file.split("\r\n") {
        assert!(line.len() <= 75, "{line:?}");
    }
    let unfolded = file.replace("\r\n ", "");
    assert!(
        unfolded.contains(&format!("SUMMARY:{}", ics::text(&hostile))),
        "{unfolded}"
    );
    assert!(unfolded.contains("DESCRIPTION:line one\\nline two\\nEND:VCALENDAR\r\n"));
    let own_lines = |text: &str| file.split("\r\n").filter(|line| *line == text).count();
    assert_eq!(own_lines("BEGIN:VEVENT"), 2, "nothing was added");
    assert_eq!(
        own_lines("END:VCALENDAR"),
        1,
        "the notes' one is inside a value"
    );
    assert!(!unfolded.contains("\r\nX-Evil"));
    assert!(file.ends_with("END:VEVENT\r\nEND:VCALENDAR\r\n"));
}

#[test]
fn a_piece_of_any_size_gives_the_same_bytes() {
    let fake = november();
    let details = fake
        .calendar_events(
            nota_core::date::CivilDate::new(2026, 11, 2).unwrap(),
            nota_core::date::CivilDate::new(2026, 11, 8).unwrap(),
        )
        .expect("events");
    let whole = {
        let mut file = SpanFile::new(details.clone(), "nota".to_owned(), fake.settings().zone);
        let mut out = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = file.fill(&mut buf).expect("fill");
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        out
    };
    assert!(whole.len() > 1_000);
    for size in [1, 2, 3, 7, 75, 76, 100, 8192] {
        let mut file = SpanFile::new(details.clone(), "nota".to_owned(), fake.settings().zone);
        let mut out = Vec::new();
        let mut buf = vec![0u8; size];
        loop {
            let n = file.fill(&mut buf).expect("fill");
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        assert_eq!(out, whole, "buffer of {size}");
        assert_eq!(file.fill(&mut buf).unwrap(), 0, "and it stays ended");
    }
}

#[test]
fn the_calendar_pages_link_a_span_that_has_events_only() {
    let fake = november();
    let week = get(&fake, "/calendar?week=2026-W45").text();
    assert!(
        week.contains("<a href=\"/calendar.ics?week=2026-W45\">Week as .ics</a>"),
        "{week}"
    );
    let empty = get(&fake, "/calendar?week=2026-W20").text();
    assert!(!empty.contains(".ics"), "{empty}");
    let month = get(&fake, "/calendar?month=2026-11").text();
    assert!(
        month.contains("<a href=\"/calendar.ics?month=2026-11\">Month as .ics</a>"),
        "{month}"
    );
    let empty = get(&fake, "/calendar?month=2026-05").text();
    assert!(!empty.contains(".ics"), "{empty}");
}

#[test]
fn without_a_card_there_is_no_file() {
    let fake = november();
    fake.set_card(false);
    assert_eq!(get(&fake, "/calendar.ics?week=2026-W45").code, 503);
}

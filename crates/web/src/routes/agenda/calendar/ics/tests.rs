// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One event's `.ics` through the routes: the
//! headers, the body in chunks, an event that is gone or has no date, the other methods, the
//! link on the edit card, and the producer with a buffer of any size.

use nota_core::agenda::edit::EventForm;
use nota_core::agenda::journal::{EndRow, ReminderRow, ReminderSpecRow, ReminderStateRow};
use nota_core::agenda::model::EventId;

use super::Held;
use crate::backend::WebBackend;
use crate::fake::FakeBackend;
use crate::http::Producer;
use crate::routes::test_http::{dechunk, get, post, request};

fn dentist() -> EventForm {
    EventForm {
        title: "Dentist; Müller, \\ <b>".to_owned(),
        start_date: Some("2026-11-03".to_owned()),
        start_time: Some("14:30".to_owned()),
        end: EndRow::Length(45),
        place: "Praxis, Hauptstr. 5".to_owned(),
        people: vec!["Anna".to_owned(), "Ben".to_owned()],
        notes: "Bring the card".to_owned(),
        reminders: vec![ReminderRow {
            spec: ReminderSpecRow::Before(15),
            state: ReminderStateRow::Pending,
            o: false,
        }],
    }
}

fn undated() -> EventForm {
    EventForm {
        start_date: None,
        start_time: None,
        end: EndRow::Point,
        reminders: Vec::new(),
        ..dentist()
    }
}

fn id(n: u32) -> EventId {
    EventId::new(n).expect("event id")
}

#[test]
fn the_download_is_a_chunked_calendar_file_named_for_the_event() {
    let fake = FakeBackend::new(0);
    let n = fake.add_event(dentist()).expect("added").get();
    let answer = get(&fake, &format!("/e/{n}.ics"));
    assert_eq!(answer.code, 200, "{}", answer.head);
    assert_eq!(
        answer.header("content-type"),
        Some("text/calendar; charset=utf-8")
    );
    assert_eq!(
        answer.header("content-disposition"),
        Some(format!("attachment; filename=\"NOTA event {n}.ics\"").as_str())
    );
    assert_eq!(answer.header("transfer-encoding"), Some("chunked"));
    assert_eq!(answer.header("content-length"), None);
    assert_eq!(answer.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(answer.header("cache-control"), Some("no-store"));

    let file = String::from_utf8(dechunk(&answer.body)).expect("text");
    assert!(
        file.starts_with("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n"),
        "{file}"
    );
    assert!(file.ends_with("END:VEVENT\r\nEND:VCALENDAR\r\n"), "{file}");
    for line in file.split("\r\n") {
        assert!(line.len() <= 75, "{line:?}");
    }
    let unfolded = file.replace("\r\n ", "");
    assert!(
        unfolded.contains("\r\nSUMMARY:Dentist\\; Müller\\, \\\\ <b>\r\n"),
        "{unfolded}"
    );
    assert!(unfolded.contains("\r\nLOCATION:Praxis\\, Hauptstr. 5\r\n"));
    assert!(unfolded.contains("\r\nDESCRIPTION:Bring the card\\n\\nPeople: Anna\\, Ben\r\n"));
    assert!(unfolded.contains("\r\nDTSTART;TZID=Europe/Berlin:20261103T143000\r\n"));
    assert!(unfolded.contains("\r\nDTEND;TZID=Europe/Berlin:20261103T151500\r\n"));
    assert!(unfolded.contains("\r\nTRIGGER:-PT15M\r\n"));
    assert!(unfolded.contains(&format!("-e{n}@nota\r\n")), "{unfolded}");
    assert!(unfolded.contains("\r\nTZID:Europe/Berlin\r\nBEGIN:STANDARD\r\n"));
}

#[test]
fn the_body_is_the_core_writer_s_for_the_event_the_page_shows() {
    let fake = FakeBackend::new(0);
    let n = fake.add_event(dentist()).expect("added");
    let detail = fake.event_detail(n).expect("event");
    let expected = nota_core::data::ics::file(&detail.ics(), "nota", fake.settings().zone)
        .expect("a dated event");
    let answer = get(&fake, &format!("/e/{}.ics", n.get()));
    assert_eq!(String::from_utf8(dechunk(&answer.body)).unwrap(), expected);
}

#[test]
fn an_event_that_is_gone_or_has_no_date_has_no_file() {
    let fake = FakeBackend::new(0);
    let answer = get(&fake, "/e/9.ics");
    assert_eq!(answer.code, 404);
    assert!(answer.text().contains("not there any more"));

    let n = fake.add_event(undated()).expect("added").get();
    let answer = get(&fake, &format!("/e/{n}.ics"));
    assert_eq!(answer.code, 404);
    assert!(answer.text().contains("has no date"), "{}", answer.text());
    assert_eq!(
        answer.header("content-type"),
        Some("text/html; charset=utf-8")
    );
}

#[test]
fn only_a_number_before_dot_ics_is_an_event() {
    let fake = FakeBackend::new(0);
    fake.add_event(dentist()).expect("added");
    for path in [
        "/e/.ics",
        "/e/0.ics",
        "/e/1x.ics",
        "/e/-1.ics",
        "/e/1.ics/delete",
        "/e/1.ics.ics",
        "/e/1.ICS",
    ] {
        assert_eq!(get(&fake, path).code, 404, "{path}");
    }
    assert_eq!(get(&fake, "/e/1").code, 200, "the form is still there");
}

#[test]
fn the_file_is_a_read_only_route() {
    let fake = FakeBackend::new(0);
    let n = fake.add_event(dentist()).expect("added").get();
    let path = format!("/e/{n}.ics");
    let answer = post(&fake, &path, "Sec-Fetch-Site: same-origin\r\n", "");
    assert_eq!(answer.code, 405);
    assert_eq!(answer.header("allow"), Some("GET, HEAD"));
    let answer = request(
        &fake,
        &format!("PUT {path} HTTP/1.1\r\nHost: nota.local\r\nContent-Length: 0\r\n\r\n"),
    );
    assert_eq!(answer.code, 405);
    let head = request(
        &fake,
        &format!("HEAD {path} HTTP/1.1\r\nHost: nota.local\r\n\r\n"),
    );
    assert_eq!(head.code, 200);
    assert_eq!(head.header("transfer-encoding"), Some("chunked"));
}

#[test]
fn the_edit_card_offers_the_download_for_a_dated_event_only() {
    let fake = FakeBackend::new(0);
    let dated = fake.add_event(dentist()).expect("added").get();
    let page = get(&fake, &format!("/e/{dated}")).text();
    assert!(
        page.contains(&format!(
            "<a class=\"button\" href=\"/e/{dated}.ics\">Download .ics</a>"
        )),
        "{page}"
    );
    let loose = fake.add_event(undated()).expect("added").get();
    let page = get(&fake, &format!("/e/{loose}")).text();
    assert!(!page.contains(".ics"), "{page}");
    assert!(page.contains("Delete event"));
}

#[test]
fn a_piece_of_any_size_gives_the_same_bytes() {
    let text = "BEGIN:VCALENDAR\r\nSUMMARY:Zahnärztin 😀\r\nEND:VCALENDAR\r\n".repeat(40);
    for size in [1, 2, 3, 7, 64, 8192] {
        let mut held = Held::new(text.clone());
        let mut out = Vec::new();
        let mut buf = vec![0u8; size];
        loop {
            let n = held.fill(&mut buf).expect("fill");
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        assert_eq!(out, text.as_bytes(), "buffer of {size}");
        assert_eq!(held.fill(&mut buf).unwrap(), 0, "and it stays ended");
    }
}

#[test]
fn an_event_whose_id_is_not_one_the_agenda_holds_is_not_found() {
    let fake = FakeBackend::new(0);
    assert!(fake.event_detail(id(1)).is_none());
    assert_eq!(get(&fake, "/e/1.ics").code, 404);
}

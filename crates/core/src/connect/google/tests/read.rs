// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The calendar read: the window's query, the changes by `updatedMin`, the slice for the days that entered the window, the
//! cursor and the place a cut read goes on from, and what the errors do.

use super::*;
use crate::connect::conv::{RemoteReminder, When};
use crate::connect::{Problem, CURSOR_MAX};
use crate::date::Clock;

const FULL: &str = "singleEvents=true&maxResults=50&timeMin=2026-11-11T23:00:00Z&timeMax=2027-02-17T23:00:00Z&fields=nextPageToken,items(id,etag,status,updated,summary,description,location,start,end,reminders,eventType)";

fn d(y: u16, m: u8, day: u8) -> CivilDate {
    CivilDate::new(y, m, day).unwrap()
}

fn at(date: CivilDate, h: u8, m: u8, zone: &str) -> When {
    When {
        date,
        time: Clock::new(h, m),
        zone: Some(zone.to_owned()),
    }
}

fn events(n: usize, from: usize) -> Vec<Value> {
    (from..from + n)
        .map(|i| {
            event(
                &format!("e{i:03}"),
                &format!("Event {i}"),
                "2026-11-25T09:00:00+01:00",
                "2026-11-25T10:00:00+01:00",
            )
        })
        .collect()
}

#[test]
fn a_read_with_no_cursor_lists_the_window_as_single_events_and_asks_only_for_what_it_reads() {
    let mut net = Google::new().on(Verb::Get, CAL_PATH, page(&events(2, 0), None));
    let mut read = read(None);
    let got = drive(&mut read, &mut net);
    assert!(got.done && got.failed.is_empty());
    assert_eq!(net.sent.len(), 1);
    let sent = &net.sent[0];
    assert_eq!(sent.path, format!("{CAL_PATH}?{FULL}"));
    assert_eq!(sent.auth, Auth::Bearer);
    assert_eq!(sent.param("updatedMin"), None);
    assert_eq!(sent.param("showDeleted"), None);
    assert!(!FULL.contains("attendees"));
    assert_eq!(got.titles(), ["Event 0", "Event 1"]);
    assert_eq!(
        parts(&read.cursor()),
        Some((Some("2027-02-17".to_owned()), None, Some(NOW)))
    );
    assert!(!read.full());
}

#[test]
fn the_pages_own_answer_is_read_into_the_devices_terms() {
    let mut net = Google::new().on(
        Verb::Get,
        CAL_PATH,
        fixture(200, include_str!("fixtures/events_page.json")),
    );
    let got = drive(&mut read(None), &mut net);
    assert!(got.refused.is_empty());
    assert_eq!(got.items.len(), 4);

    let dentist = got.item("4eh8kd8tqbk2o9ml4d5sj3o92g");
    assert_eq!(dentist.link.version, "\"3181161784712000\"");
    assert_eq!(dentist.fields.title, "Dentist");
    assert_eq!(
        dentist.fields.notes,
        "Bring the insurance card\nand the x-rays"
    );
    assert_eq!(dentist.fields.place, "Hauptstrasse 5");
    assert_eq!(
        dentist.fields.start,
        Some(at(d(2026, 11, 20), 9, 0, "Europe/Berlin"))
    );
    assert_eq!(
        dentist.fields.end,
        Some(at(d(2026, 11, 20), 10, 0, "Europe/Berlin"))
    );
    // the popup, not the e-mail before it
    assert_eq!(dentist.fields.reminders, [RemoteReminder::Before(20)]);
    assert_eq!(dentist.modified.map(|m| m.get()), Some(1_795_030_912));
    assert_eq!(dentist.key, None);

    // a whole-day event: dates alone, the end the exclusive day after; the calendar's default reminder is not the event's
    let holiday = got.item("q9rn3d02uoj4f1g7a5b6c8h0k1");
    assert_eq!(holiday.fields.start, Some(When::day(d(2026, 12, 24))));
    assert_eq!(holiday.fields.end, Some(When::day(d(2026, 12, 27))));
    assert!(holiday.fields.reminders.is_empty());

    // an instant in UTC with no zone of its own is told in the device's zone: 14:00Z is 15:00 in Berlin
    let planning = got.item("meet5attendees0001");
    assert_eq!(
        planning.fields.start,
        Some(at(d(2026, 11, 23), 15, 0, "Europe/Berlin"))
    );

    let gone = got.gone();
    assert_eq!(gone.len(), 1);
    assert_eq!(gone[0].link.id, "deletedone0000001");
}

#[test]
fn a_zone_the_table_does_not_know_is_told_in_the_devices_zone_the_same_instant() {
    let mut odd = event(
        "x0001",
        "Odd",
        "2026-11-25T09:00:00-05:00",
        "2026-11-25T10:00:00-05:00",
    );
    odd["start"]["timeZone"] = json!("Mars/Olympus_Mons");
    odd["end"]["timeZone"] = json!("Mars/Olympus_Mons");
    let mut york = event(
        "x0002",
        "York",
        "2026-11-25T09:00:00-05:00",
        "2026-11-25T10:00:00-05:00",
    );
    york["start"]["timeZone"] = json!("America/New_York");
    york["end"]["timeZone"] = json!("America/New_York");
    let mut net = Google::new().on(Verb::Get, CAL_PATH, page(&[odd, york], None));
    let got = drive(&mut read(None), &mut net);
    assert_eq!(
        got.item("x0001").fields.start,
        Some(at(d(2026, 11, 25), 15, 0, "Europe/Berlin"))
    );
    assert_eq!(
        got.item("x0002").fields.start,
        Some(at(d(2026, 11, 25), 9, 0, "America/New_York"))
    );
}

#[test]
fn an_event_of_another_type_is_passed_by_and_one_without_a_version_or_a_start_is_that_items_refusal(
) {
    let mut birthday = event(
        "b0001",
        "Birthday",
        "2026-11-25T09:00:00+01:00",
        "2026-11-25T10:00:00+01:00",
    );
    birthday["eventType"] = json!("workingLocation");
    let mut bare = event(
        "b0002",
        "No etag",
        "2026-11-25T09:00:00+01:00",
        "2026-11-25T10:00:00+01:00",
    );
    bare.as_object_mut().unwrap().remove("etag");
    let mut startless = event(
        "b0003",
        "No start",
        "2026-11-25T09:00:00+01:00",
        "2026-11-25T10:00:00+01:00",
    );
    startless.as_object_mut().unwrap().remove("start");
    let ok_one = event(
        "b0004",
        "Fine",
        "2026-11-25T09:00:00+01:00",
        "2026-11-25T10:00:00+01:00",
    );
    let mut net = Google::new().on(
        Verb::Get,
        CAL_PATH,
        page(&[birthday, bare, startless, ok_one], None),
    );
    let got = drive(&mut read(None), &mut net);
    assert_eq!(got.titles(), ["Fine"]);
    assert_eq!(
        got.refused,
        [
            ("b0002".to_owned(), Reason::Malformed),
            ("b0003".to_owned(), Reason::Malformed)
        ]
    );
    assert!(got.done);
}

#[test]
fn an_id_that_is_this_devices_key_is_carried_so_the_read_links_it() {
    let mine = event(
        "n3f9a1c22e12",
        "Brunch",
        "2026-11-25T09:00:00+01:00",
        "2026-11-25T10:00:00+01:00",
    );
    let theirs = event(
        "n00000001e12",
        "Other device",
        "2026-11-25T09:00:00+01:00",
        "2026-11-25T10:00:00+01:00",
    );
    let mut net = Google::new().on(Verb::Get, CAL_PATH, page(&[mine, theirs], None));
    let got = drive(&mut read(None), &mut net);
    assert_eq!(
        got.item("n3f9a1c22e12").key.as_deref(),
        Some("n3f9a1c22e12")
    );
    assert_eq!(got.item("n00000001e12").key, None);
}

#[test]
fn pages_follow_by_their_token_and_items_come_in_batches() {
    let first = page(&events(45, 0), Some("CiAKGjBpNDd2Nmp2Zml2cXRwYjBpZA=="));
    let second = page(&events(5, 45), None);
    let mut net = Google::new()
        .on(Verb::Get, "pageToken=", second)
        .on(Verb::Get, CAL_PATH, first);
    let got = drive(&mut read(None), &mut net);
    assert_eq!(got.items.len(), 50);
    assert_eq!(got.batches, [20, 20, 5, 5]);
    assert_eq!(net.sent.len(), 2);
    // the token is escaped, the query is otherwise the first request's
    assert_eq!(
        net.sent[1].path,
        format!("{CAL_PATH}?{FULL}&pageToken=CiAKGjBpNDd2Nmp2Zml2cXRwYjBpZA%3D%3D")
    );
}

#[test]
fn a_read_with_a_cursor_asks_for_what_changed_since_five_minutes_before_the_last_read_deleted_events_included(
) {
    let since = NOW - 3600;
    let mut net = Google::new().on(
        Verb::Get,
        CAL_PATH,
        page(&[events(1, 0)[0].clone(), cancelled("dead0001")], None),
    );
    let mut read = read(cursor("2027-02-17", since));
    let got = drive(&mut read, &mut net);
    assert_eq!(net.sent.len(), 1);
    let sent = &net.sent[0];
    // 10:55 UTC: the last read's time less five minutes
    assert_eq!(
        sent.param("updatedMin").as_deref(),
        Some("2026-11-19T10:55:00Z")
    );
    assert_eq!(sent.param("showDeleted").as_deref(), Some("true"));
    assert_eq!(sent.param("singleEvents").as_deref(), Some("true"));
    assert_eq!(
        sent.param("timeMin").as_deref(),
        Some("2026-11-11T23:00:00Z")
    );
    assert_eq!(got.live().len(), 1);
    assert_eq!(got.gone().len(), 1);
    // the cursor moves to this read's time
    assert_eq!(
        parts(&read.cursor()),
        Some((Some("2027-02-17".to_owned()), None, Some(NOW)))
    );
}

#[test]
fn the_days_that_entered_the_window_are_read_without_updated_min_after_the_changes() {
    // the last read's window ended on 2027-02-10: 02-11 to 02-17 are new
    let mut net = Google::new().then(
        Verb::Get,
        CAL_PATH,
        vec![page(&events(1, 0), None), page(&events(2, 10), None)],
    );
    let mut read = read(cursor("2027-02-10", NOW - 600));
    let got = drive(&mut read, &mut net);
    assert!(got.done);
    assert_eq!(net.sent.len(), 2);
    let slice = &net.sent[1];
    assert_eq!(
        slice.param("timeMin").as_deref(),
        Some("2027-02-10T23:00:00Z")
    );
    assert_eq!(
        slice.param("timeMax").as_deref(),
        Some("2027-02-17T23:00:00Z")
    );
    assert_eq!(slice.param("updatedMin"), None);
    assert_eq!(slice.param("showDeleted"), None);
    assert_eq!(slice.param("singleEvents").as_deref(), Some("true"));
    assert_eq!(got.titles(), ["Event 0", "Event 10", "Event 11"]);
    assert_eq!(
        parts(&read.cursor()),
        Some((Some("2027-02-17".to_owned()), None, Some(NOW)))
    );
}

#[test]
fn the_slice_starts_at_the_window_when_the_last_read_is_older_than_the_window_and_follows_every_page_of_the_changes(
) {
    let mut net = Google::new()
        .on(Verb::Get, "pageToken=", page(&events(1, 1), None))
        .then(
            Verb::Get,
            "updatedMin=",
            vec![page(&events(1, 0), Some("tok1"))],
        )
        .on(Verb::Get, CAL_PATH, page(&events(1, 2), None));
    let got = drive(&mut read(cursor("2026-01-01", NOW - 86_400)), &mut net);
    assert!(got.done);
    let paths: Vec<_> = net.sent.iter().map(|s| s.param("pageToken")).collect();
    assert_eq!(paths, [None, Some("tok1".to_owned()), None]);
    // the third request is the slice: the whole window, no `updatedMin`
    assert_eq!(
        net.sent[2].param("timeMin").as_deref(),
        Some("2026-11-11T23:00:00Z")
    );
    assert_eq!(net.sent[2].param("updatedMin"), None);
    assert_eq!(got.titles(), ["Event 0", "Event 1", "Event 2"]);
}

#[test]
fn no_slice_is_read_when_the_window_did_not_reach_farther() {
    for to in ["2027-02-17", "2027-03-30"] {
        let mut net = Google::new().on(Verb::Get, CAL_PATH, page(&events(1, 0), None));
        let got = drive(&mut read(cursor(to, NOW - 600)), &mut net);
        assert!(got.done);
        assert_eq!(net.sent.len(), 1, "{to}");
    }
}

#[test]
fn a_cursor_that_does_not_read_starts_the_whole_window_over() {
    let bad = [
        cursor("someday", NOW),
        Some(ReadCursor {
            token: Some("2027-02-17".to_owned()),
            page: None,
            since: None,
        }),
        Some(ReadCursor {
            token: None,
            page: None,
            since: Some(NOW),
        }),
        Some(ReadCursor {
            token: Some("2027-02-17".to_owned()),
            page: Some("garbage".to_owned()),
            since: None,
        }),
    ];
    for cursor in bad {
        let mut net = Google::new().on(Verb::Get, CAL_PATH, page(&events(1, 0), None));
        let got = drive(&mut read(cursor), &mut net);
        assert!(got.done);
        assert_eq!(net.sent[0].path, format!("{CAL_PATH}?{FULL}"));
    }
}

#[test]
fn a_cut_read_says_where_it_goes_on_and_the_read_that_goes_on_asks_the_same_questions_a_day_later()
{
    let first = page(&events(3, 0), Some("tok1"));
    let second = page(&events(2, 3), None);
    let mut net = Google::new()
        .on(Verb::Get, "pageToken=tok1", second.clone())
        .on(Verb::Get, "updatedMin=", first)
        .on(Verb::Get, CAL_PATH, page(&[], None));
    let mut whole = read(cursor("2027-02-10", NOW - 600));
    let got = drive(&mut whole, &mut net);
    // one resume per batch: the place of the page the batch came from
    assert_eq!(got.resumes.len(), 2);
    let place_one = got.resumes[0].clone().unwrap();
    let place_two = got.resumes[1].clone().unwrap();
    assert_eq!(place_one.token.as_deref(), Some("2027-02-17"));
    assert_eq!(place_one.since, Some(NOW));
    assert!(place_one
        .page
        .as_deref()
        .unwrap()
        .starts_with("m 2027-02-11 - "));
    assert!(place_two
        .page
        .as_deref()
        .unwrap()
        .starts_with("m 2027-02-11 tok1 "));

    // a day later, with the other window and clock, from the second page's place
    let mut later = spec(Some(place_two));
    later.window = Window::around(d(2026, 11, 20)).unwrap();
    later.now = UnixSecs::new(NOW + 86_400);
    let mut again = Read::new(later).unwrap();
    let mut net = Google::new().on(Verb::Get, "pageToken=tok1", second).on(
        Verb::Get,
        CAL_PATH,
        page(&events(1, 20), None),
    );
    let got = drive(&mut again, &mut net);
    assert!(got.done);
    // the first request is the cut page again, with the questions of the read that was cut
    assert_eq!(net.sent[0].param("pageToken").as_deref(), Some("tok1"));
    assert_eq!(
        net.sent[0].param("timeMax").as_deref(),
        Some("2027-02-17T23:00:00Z")
    );
    assert!(net.sent[0].param("updatedMin").is_some());
    // then the slice that was still to read, to the day the cut read's window ended
    assert_eq!(
        net.sent[1].param("timeMin").as_deref(),
        Some("2027-02-10T23:00:00Z")
    );
    assert_eq!(
        net.sent[1].param("timeMax").as_deref(),
        Some("2027-02-17T23:00:00Z")
    );
    assert_eq!(net.sent[1].param("updatedMin"), None);
    assert_eq!(
        parts(&again.cursor()),
        Some((Some("2027-02-17".to_owned()), None, Some(NOW)))
    );
}

#[test]
fn a_place_too_long_for_the_state_is_no_place() {
    let long = "t".repeat(CURSOR_MAX);
    let mut net = Google::new()
        .on(Verb::Get, "pageToken=", page(&events(1, 1), None))
        .on(Verb::Get, CAL_PATH, page(&events(1, 0), Some(&long)));
    let got = drive(&mut read(None), &mut net);
    assert!(got.done);
    assert!(got.resumes[0].is_some());
    assert!(got.resumes[1].is_none());
}

#[test]
fn an_updated_min_google_no_longer_takes_starts_the_whole_window_once() {
    let mut net = Google::new()
        .then(
            Verb::Get,
            "updatedMin=",
            vec![fixture(
                410,
                include_str!("fixtures/error_updated_min.json"),
            )],
        )
        .on(Verb::Get, CAL_PATH, page(&events(2, 0), None));
    let mut read = read(cursor("2027-02-10", NOW - 90 * 86_400));
    let got = drive(&mut read, &mut net);
    assert!(got.done && got.failed.is_empty());
    assert_eq!(net.sent.len(), 2);
    // the second request lists the window: no `updatedMin`, no slice after it
    assert_eq!(net.sent[1].path, format!("{CAL_PATH}?{FULL}"));
    assert_eq!(got.titles(), ["Event 0", "Event 1"]);
    assert_eq!(
        parts(&read.cursor()),
        Some((Some("2027-02-17".to_owned()), None, Some(NOW)))
    );
}

#[test]
fn a_second_refusal_of_the_updated_min_is_the_problem_gone() {
    let mut net = Google::new().on(
        Verb::Get,
        CAL_PATH,
        fixture(410, include_str!("fixtures/error_full_sync.json")),
    );
    let mut read = read(cursor("2027-02-10", NOW - 600));
    let got = drive(&mut read, &mut net);
    assert_eq!(got.failed, [Class::Problem(Problem::Gone)]);
    assert!(!got.done);
    assert_eq!(net.sent.len(), 2);
    assert!(read.cursor().is_none());
}

#[test]
fn a_continuation_google_refuses_is_the_same_query_without_its_token_once() {
    for status in [400, 410] {
        let mut net = Google::new()
            .then(
                Verb::Get,
                "pageToken=",
                vec![Reply::Plain(status), page(&events(1, 5), None)],
            )
            .on(Verb::Get, CAL_PATH, page(&events(1, 0), Some("stale")));
        let got = drive(&mut read(None), &mut net);
        assert!(got.done, "{status}");
        assert_eq!(net.sent.len(), 4, "{status}");
        assert_eq!(net.sent[2].path, format!("{CAL_PATH}?{FULL}"));
        // what came before the refusal is told again, nothing is lost
        assert_eq!(got.titles(), ["Event 0", "Event 0", "Event 5"]);
    }
    // a second refusal is the table's
    let mut net = Google::new()
        .on(Verb::Get, "pageToken=", Reply::Plain(400))
        .on(Verb::Get, CAL_PATH, page(&events(1, 0), Some("stale")));
    let got = drive(&mut read(None), &mut net);
    assert_eq!(got.failed, [Class::Problem(Problem::Server)]);
}

#[test]
fn a_limit_that_clears_is_tried_again_with_the_servers_wait_and_other_answers_are_the_tables() {
    let mut net = Google::new().then(
        Verb::Get,
        CAL_PATH,
        vec![
            throttled(403, 12),
            throttled(429, 3),
            page(&events(1, 0), None),
        ],
    );
    let got = drive(&mut read(None), &mut net);
    assert!(got.done);
    assert_eq!(
        got.failed,
        [
            Class::TryAgain {
                retry_after: Some(12)
            },
            Class::TryAgain {
                retry_after: Some(3)
            }
        ]
    );
    // the same request every time
    assert_eq!(net.paths().windows(2).filter(|w| w[0] != w[1]).count(), 0);

    let cases = [
        (Reply::Plain(401), Class::Problem(Problem::Revoked)),
        (Reply::Plain(403), Class::Problem(Problem::Permission)),
        (Reply::Plain(404), Class::Problem(Problem::Gone)),
        (Reply::Plain(500), Class::TRY_AGAIN),
        (fixture(200, "nope"), Class::Problem(Problem::Server)),
        (Reply::Net(NetKind::Lost), Class::TRY_AGAIN),
    ];
    for (reply, class) in cases {
        let mut net = Google::new().on(Verb::Get, CAL_PATH, reply);
        let got = drive(&mut read(None), &mut net);
        assert_eq!(got.failed.first(), Some(&class), "{class:?}");
        assert!(!got.done);
    }
}

#[test]
fn a_connection_cut_in_the_middle_of_a_page_hands_nothing_on_and_the_page_is_asked_again() {
    let text = match page(&events(3, 0), None) {
        Reply::Json(_, text) => text,
        _ => unreachable!(),
    };
    let mut net = Google::new().then(
        Verb::Get,
        CAL_PATH,
        vec![
            Reply::Broken(text.clone(), text.len() / 2),
            ok(&serde_json::from_str(&text).unwrap()),
        ],
    );
    let got = drive(&mut read(None), &mut net);
    assert_eq!(got.failed, [Class::TRY_AGAIN]);
    assert!(got.done);
    assert_eq!(got.titles(), ["Event 0", "Event 1", "Event 2"]);
    assert_eq!(net.sent.len(), 2);
}

#[test]
fn an_answer_over_the_bound_is_the_problem_server_not_a_crash() {
    let big = "x".repeat(300 * 1024);
    let mut net = Google::new().on(Verb::Get, CAL_PATH, fixture(200, &big));
    let got = drive(&mut read(None), &mut net);
    assert_eq!(got.failed, [Class::Problem(Problem::Server)]);
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The calendar read: the window and its slack, paging, the cursor, the rebase, the margin, removed entries and the failures.

use serde_json::json;

use super::*;
use crate::connect::conv::{RemoteReminder, When};
use crate::connect::graph::{Wall, API_HOST};
use crate::connect::{Problem, CURSOR_MAX, ID_MAX, MARGIN_MAX};
use crate::date::Clock;
use crate::params::K_CONN_BODY_MAX;

const NEXT1: &str = "https://graph.microsoft.com/v1.0/me/calendars/AAMkAGI2TGuLAAA=/calendarView/delta?$skiptoken=s1";
const LINK2: &str = "https://graph.microsoft.com/v1.0/me/calendars/AAMkAGI2TGuLAAA=/calendarView/delta?$deltatoken=d2";

fn d(y: u16, m: u8, day: u8) -> CivilDate {
    CivilDate::new(y, m, day).unwrap()
}

fn fresh_path() -> &'static str {
    "calendarView/delta?startDateTime"
}

fn to_days() -> i64 {
    window().to.days()
}

fn view(events: &[Value]) -> Graph {
    Graph::new().on(Verb::Get, fresh_path(), delta(events, None, Some(LINK2)))
}

fn one(value: Value) -> Got {
    drive(&mut read(None, &[]), &mut view(&[value]))
}

#[test]
fn a_fresh_read_asks_for_the_window_and_its_slack_in_utc() {
    let mut net = view(&[]);
    let got = drive(&mut read(None, &[]), &mut net);
    assert!(got.done);
    let first = &net.sent[0];
    assert_eq!(first.verb, Verb::Get);
    assert_eq!(first.auth, Auth::Bearer);
    assert_eq!(first.prefer.as_deref(), Some(Api::prefer().as_str()));
    // Berlin midnight of the first day, and of the day after the last day plus the slack
    assert_eq!(
        first.path,
        "/v1.0/me/calendars/AAMkAGI2TGuLAAA%3D/calendarView/delta?startDateTime=2026-11-11T23:00:00Z&endDateTime=2027-02-24T23:00:00Z"
    );
    assert!(first.prefer.as_deref().unwrap().contains("ImmutableId"));
    assert!(first
        .prefer
        .as_deref()
        .unwrap()
        .contains("outlook.timezone=\"UTC\""));
    assert!(first
        .prefer
        .as_deref()
        .unwrap()
        .contains("odata.maxpagesize=50"));
}

#[test]
fn an_event_is_told_in_the_zone_it_was_made_in_and_linked_by_id_and_change_key() {
    let got = one(event(
        "e1",
        "Dentist",
        "2026-11-20T08:00:00",
        "2026-11-20T09:30:00",
    ));
    let item = got.item("e1");
    assert_eq!(item.link.version, "ck-e1");
    assert_eq!(item.link.href, None);
    assert_eq!(item.link.occ, None);
    assert_eq!(item.fields.title, "Dentist");
    let berlin = Some("Europe/Berlin".to_owned());
    assert_eq!(
        item.fields.start,
        Some(When {
            date: d(2026, 11, 20),
            time: Clock::new(9, 0),
            zone: berlin.clone()
        })
    );
    assert_eq!(
        item.fields.end,
        Some(When {
            date: d(2026, 11, 20),
            time: Clock::new(10, 30),
            zone: berlin
        })
    );
    assert_eq!(item.fields.reminders, vec![RemoteReminder::Before(15)]);
    let at = Wall::parse("2026-11-01T10:15:30Z").unwrap().secs;
    assert_eq!(item.modified.map(|m| m.get()), Some(at));
    assert!(!item.deleted);
}

#[test]
fn a_zone_other_than_the_devices_is_kept_and_an_unknown_one_is_told_in_utc() {
    let mut pacific = event("p1", "Call", "2026-11-20T17:00:00", "2026-11-20T18:00:00");
    pacific["originalStartTimeZone"] = json!("Pacific Standard Time");
    pacific["originalEndTimeZone"] = json!("Pacific Standard Time");
    let mut custom = event("c1", "Odd", "2026-11-20T08:00:00", "2026-11-20T09:00:00");
    custom["originalStartTimeZone"] = json!("tzone://Microsoft/Custom");
    custom["originalEndTimeZone"] = json!("tzone://Microsoft/Custom");
    let got = one_of(&[pacific, custom]);
    let p = got.item("p1");
    let start = p.fields.start.as_ref().unwrap();
    assert_eq!(start.zone.as_deref(), Some("America/Los_Angeles"));
    assert_eq!(
        (start.date, start.time),
        (d(2026, 11, 20), Clock::new(9, 0))
    );
    let c = got.item("c1").fields.start.as_ref().unwrap();
    assert_eq!(c.zone.as_deref(), Some("Etc/UTC"));
    assert_eq!((c.date, c.time), (d(2026, 11, 20), Clock::new(8, 0)));
}

fn one_of(events: &[Value]) -> Got {
    drive(&mut read(None, &[]), &mut view(events))
}

#[test]
fn a_time_graph_wrote_in_another_zone_than_utc_is_the_same_moment() {
    let mut e = event("z1", "Zoned", "2026-11-20T09:00:00", "2026-11-20T10:00:00");
    e["start"] =
        json!({"dateTime": "2026-11-20T09:00:00.0000000", "timeZone": "W. Europe Standard Time"});
    e["end"] =
        json!({"dateTime": "2026-11-20T10:00:00.0000000", "timeZone": "W. Europe Standard Time"});
    let got = one(e);
    let start = got.item("z1").fields.start.as_ref().unwrap();
    assert_eq!(
        (start.date, start.time),
        (d(2026, 11, 20), Clock::new(9, 0))
    );
    assert_eq!(start.zone.as_deref(), Some("Europe/Berlin"));
}

#[test]
fn a_whole_day_event_has_the_date_alone_and_the_exclusive_end() {
    let mut e = event(
        "a1",
        "Holiday",
        "2026-12-24T00:00:00",
        "2026-12-25T00:00:00",
    );
    e["isAllDay"] = json!(true);
    let got = one(e);
    let item = got.item("a1");
    assert_eq!(item.fields.start, Some(When::day(d(2026, 12, 24))));
    assert_eq!(item.fields.end, Some(When::day(d(2026, 12, 25))));
}

#[test]
fn a_whole_day_event_told_at_another_hour_is_the_day_it_was_made_for() {
    // Berlin midnight of the 24th is 23:00 UTC of the 23rd
    let mut e = event(
        "a2",
        "Holiday",
        "2026-12-23T23:00:00",
        "2026-12-24T23:00:00",
    );
    e["isAllDay"] = json!(true);
    let item = one(e).item("a2").clone();
    assert_eq!(item.fields.start, Some(When::day(d(2026, 12, 24))));
    assert_eq!(item.fields.end, Some(When::day(d(2026, 12, 25))));
}

#[test]
fn text_with_escapes_and_an_html_body_come_out_as_text() {
    let mut e = event(
        "t1",
        "Meet \"Anna\" \u{e4}\\",
        "2026-11-20T08:00:00",
        "2026-11-20T09:00:00",
    );
    e["body"] = json!({"contentType": "html", "content": "<html><head><title>x</title></head><body><p>Does late &amp; early</p><p>work?</p></body></html>"});
    e["location"] = json!({"displayName": "Harry's Bar", "locationType": "default"});
    let got = one(e);
    let item = got.item("t1");
    assert_eq!(item.fields.title, "Meet \"Anna\" \u{e4}\\");
    assert_eq!(item.fields.notes, "Does late & early\nwork?");
    assert_eq!(item.fields.place, "Harry's Bar");
}

#[test]
fn the_reminder_is_read_only_when_it_is_on() {
    let mut e = event(
        "r1",
        "No bell",
        "2026-11-20T08:00:00",
        "2026-11-20T09:00:00",
    );
    e["isReminderOn"] = json!(false);
    assert!(one(e).item("r1").fields.reminders.is_empty());
}

#[test]
fn a_series_master_is_skipped_an_occurrence_is_an_event_of_its_own_and_a_cancelled_one_is_deleted()
{
    let mut master = event("m1", "Weekly", "2026-11-20T08:00:00", "2026-11-20T09:00:00");
    master["type"] = json!("seriesMaster");
    let mut occ = event("o1", "Weekly", "2026-11-27T08:00:00", "2026-11-27T09:00:00");
    occ["type"] = json!("occurrence");
    occ["seriesMasterId"] = json!("m1");
    let mut cancelled = event("o2", "Weekly", "2026-12-04T08:00:00", "2026-12-04T09:00:00");
    cancelled["type"] = json!("occurrence");
    cancelled["isCancelled"] = json!(true);
    let got = one_of(&[master, occ, cancelled]);
    assert_eq!(got.titles(), ["Weekly"]);
    assert_eq!(got.item("o1").link.occ, None);
    assert_eq!(got.gone().len(), 1);
    assert_eq!(got.gone()[0].link.id, "o2");
}

#[test]
fn the_create_key_of_this_device_is_the_items_key_and_no_other_text_is() {
    let mut ours = event(
        "k1",
        "Made here",
        "2026-11-20T08:00:00",
        "2026-11-20T09:00:00",
    );
    ours["transactionId"] = json!("n3f9a1c22e12");
    let mut other = event(
        "k2",
        "Other device",
        "2026-11-20T08:00:00",
        "2026-11-20T09:00:00",
    );
    other["transactionId"] = json!("n00000001e12");
    let mut guid = event(
        "k3",
        "Outlook",
        "2026-11-20T08:00:00",
        "2026-11-20T09:00:00",
    );
    guid["transactionId"] = json!("7E163156-7762-4BEB-A1C6-729EA81755A7");
    let got = one_of(&[
        ours,
        other,
        guid,
        event("k4", "Plain", "2026-11-20T08:00:00", "2026-11-20T09:00:00"),
    ]);
    assert_eq!(got.item("k1").key.as_deref(), Some("n3f9a1c22e12"));
    assert_eq!(got.item("k2").key, None);
    assert_eq!(got.item("k3").key, None);
    assert_eq!(got.item("k4").key, None);
}

#[test]
fn the_pages_own_example_reads_and_its_removed_entry_is_looked_at() {
    let page = include_str!("fixtures/delta_page.json");
    let mut net = Graph::new()
        .on(Verb::Get, "skiptoken=", delta(&[], None, Some(LINK2)))
        .on(Verb::Get, fresh_path(), Reply::Json(200, page.to_owned()))
        .on(Verb::Get, "/events/", Reply::Plain(404));
    let got = drive(&mut read(None, &[]), &mut net);
    // the page's first entry has no id: nothing to name it by, so it is left; the removed one was asked for and is gone
    assert!(got.done, "{:?}", got.failed);
    assert_eq!(got.gone().len(), 1);
    assert_eq!(got.gone()[0].link.id, "AAMkAGI1AAAt9AHjAAA=");
}

#[test]
fn an_event_without_a_change_key_or_with_too_long_an_id_is_that_items_refusal() {
    let mut keyless = event("n1", "No key", "2026-11-20T08:00:00", "2026-11-20T09:00:00");
    keyless.as_object_mut().unwrap().remove("changeKey");
    let long = "L".repeat(ID_MAX + 1);
    let heavy = event(
        &long,
        "Long id",
        "2026-11-20T08:00:00",
        "2026-11-20T09:00:00",
    );
    let mut bad_time = event(
        "b1",
        "Bad time",
        "2026-11-20T08:00:00",
        "2026-11-20T09:00:00",
    );
    bad_time["start"] = json!({"dateTime": "tomorrow", "timeZone": "UTC"});
    let ok = event("g1", "Good", "2026-11-20T08:00:00", "2026-11-20T09:00:00");
    let got = one_of(&[keyless, heavy, bad_time, ok]);
    assert_eq!(got.titles(), ["Good"]);
    assert_eq!(got.refused.len(), 3);
    assert_eq!(got.refused[0], ("n1".to_owned(), Reason::Malformed));
    assert_eq!(got.refused[1].1, Reason::TooLong);
    assert_eq!(got.refused[2], ("b1".to_owned(), Reason::Malformed));
    assert!(got.done);
}

// ---- paging, the cursor and the page a cut read goes on from

#[test]
fn pages_go_on_by_next_link_and_the_last_gives_the_cursor() {
    let first: Vec<Value> = (0..3)
        .map(|n| {
            event(
                &format!("a{n}"),
                &format!("A{n}"),
                "2026-11-20T08:00:00",
                "2026-11-20T09:00:00",
            )
        })
        .collect();
    let second: Vec<Value> = (0..25)
        .map(|n| {
            event(
                &format!("b{n}"),
                &format!("B{n}"),
                "2026-11-21T08:00:00",
                "2026-11-21T09:00:00",
            )
        })
        .collect();
    let mut net = Graph::new()
        .on(Verb::Get, "skiptoken=s1", delta(&second, None, Some(LINK2)))
        .on(Verb::Get, fresh_path(), delta(&first, Some(NEXT1), None));
    let mut read = read(None, &[]);
    let got = drive(&mut read, &mut net);
    assert!(got.done);
    assert_eq!(got.batches, [3, 20, 5]);
    // the second request is the link as Graph gave it, with the preferences sent again
    assert_eq!(
        net.sent[1].path,
        NEXT1.strip_prefix("https://graph.microsoft.com").unwrap()
    );
    assert_eq!(net.sent[1].prefer.as_deref(), Some(Api::prefer().as_str()));
    // nothing to go on from during the first page; the page's link during the second
    let at = Some((None, Some(NEXT1.to_owned()), Some(to_days())));
    assert_eq!(parts_all(&got.resumes), [None, at.clone(), at]);
    assert_eq!(
        parts(&read.cursor()),
        Some((Some(LINK2.to_owned()), None, Some(to_days())))
    );
    assert!(!read.full());
}

#[test]
fn a_read_that_is_cut_goes_on_from_the_page_and_ends_with_a_cursor_that_starts_again() {
    let cut = page_cursor(Some(LINK), NEXT1, Some(to_days() - 2));
    let mut net = Graph::new().on(
        Verb::Get,
        "skiptoken=s1",
        delta(
            &[event(
                "b1",
                "B",
                "2026-11-21T08:00:00",
                "2026-11-21T09:00:00",
            )],
            None,
            Some(LINK2),
        ),
    );
    let mut read = read(cut, &[]);
    let got = drive(&mut read, &mut net);
    assert!(got.done);
    assert_eq!(net.paths().len(), 1);
    // the margin of the pages before is not known: the next read starts the delta again
    assert_eq!(
        parts(&read.cursor()),
        Some((Some(LINK2.to_owned()), None, None))
    );
}

#[test]
fn a_link_longer_than_the_state_keeps_is_no_cursor() {
    let long = format!("{LINK2}{}", "z".repeat(CURSOR_MAX));
    let mut net = Graph::new().on(Verb::Get, fresh_path(), delta(&[], None, Some(&long)));
    let mut read = read(None, &[]);
    assert!(drive(&mut read, &mut net).done);
    assert!(read.cursor().is_none());
}

#[test]
fn a_page_link_longer_than_the_state_keeps_is_no_place_to_go_on_from() {
    let long = format!("{NEXT1}{}", "z".repeat(CURSOR_MAX));
    let first = [event(
        "a1",
        "A",
        "2026-11-20T08:00:00",
        "2026-11-20T09:00:00",
    )];
    let second = [event(
        "b1",
        "B",
        "2026-11-21T08:00:00",
        "2026-11-21T09:00:00",
    )];
    let mut net = Graph::new()
        .on(Verb::Get, "skiptoken=s1", delta(&second, None, Some(LINK2)))
        .on(Verb::Get, fresh_path(), delta(&first, Some(&long), None));
    let got = drive(&mut read(None, &[]), &mut net);
    assert!(got.done);
    assert!(got.resumes.iter().all(Option::is_none));
}

// ---- the stored cursor and the rebase

#[test]
fn a_stored_link_is_asked_as_it_is_and_no_window_is_named() {
    let mut net = Graph::new().on(Verb::Get, "deltatoken=d1", delta(&[], None, Some(LINK2)));
    let mut read = read(token(LINK, Some(to_days() - 3)), &[]);
    assert!(drive(&mut read, &mut net).done);
    assert_eq!(net.sent.len(), 1);
    assert!(!net.sent[0].path.contains("startDateTime"));
    assert_eq!(net.sent[0].auth, Auth::Bearer);
    // the delta's day is kept: the window has slid three days since it started
    assert_eq!(read.cursor().unwrap().since, Some(to_days() - 3));
}

#[test]
fn the_delta_starts_again_when_the_window_has_slid_the_rebase_span() {
    let edge = |slid: i64| {
        let mut net = Graph::new()
            .on(Verb::Get, "deltatoken=d1", delta(&[], None, Some(LINK2)))
            .on(Verb::Get, fresh_path(), delta(&[], None, Some(LINK2)));
        let mut read = read(token(LINK, Some(to_days() - slid)), &[]);
        assert!(drive(&mut read, &mut net).done);
        (
            net.sent[0].path.contains("startDateTime"),
            read.cursor().unwrap().since,
        )
    };
    assert_eq!(edge(6), (false, Some(to_days() - 6)));
    assert_eq!(edge(7), (true, Some(to_days())));
    assert_eq!(edge(30), (true, Some(to_days())));
}

#[test]
fn a_stored_link_without_its_day_a_foreign_link_or_none_starts_the_delta_over() {
    for cursor in [
        token(LINK, None),
        token(
            "https://evil.example/v1.0/me/calendarView/delta?$deltatoken=x",
            Some(to_days()),
        ),
        token("not an address", Some(to_days())),
        None,
    ] {
        let mut net = view(&[]);
        assert!(drive(&mut read(cursor, &[]), &mut net).done);
        assert!(
            net.sent[0].path.contains("startDateTime"),
            "{}",
            net.sent[0].path
        );
        assert!(net.sent[0].path.starts_with("/v1.0/me/calendars/"));
    }
}

#[test]
fn a_delta_graph_no_longer_knows_starts_over_once_and_nothing_doubles() {
    let mut net = Graph::new()
        .on(Verb::Get, "deltatoken=d1", gone_error())
        .on(
            Verb::Get,
            fresh_path(),
            delta(
                &[event(
                    "e1",
                    "Again",
                    "2026-11-20T08:00:00",
                    "2026-11-20T09:00:00",
                )],
                None,
                Some(LINK2),
            ),
        );
    let mut read = read(token(LINK, Some(to_days() - 1)), &["2027-02-20 old"]);
    let got = drive(&mut read, &mut net);
    assert!(got.done);
    assert_eq!(got.titles(), ["Again"]);
    assert_eq!(net.sent.len(), 2);
    assert!(net.sent[1].path.contains("startDateTime"));
    let cursor = read.cursor().unwrap();
    assert_eq!(cursor.since, Some(to_days()));
    // the old margin went with the old delta
    assert!(read.margin().is_empty());
}

#[test]
fn a_bare_410_on_a_stored_link_is_the_same_and_a_410_on_the_first_request_is_a_problem() {
    let mut net = Graph::new()
        .on(Verb::Get, "deltatoken=d1", Reply::Plain(410))
        .on(Verb::Get, fresh_path(), delta(&[], None, Some(LINK2)));
    assert!(drive(&mut read(token(LINK, Some(to_days())), &[]), &mut net).done);

    let mut net = Graph::new().on(Verb::Get, fresh_path(), gone_error());
    let got = drive(&mut read(None, &[]), &mut net);
    assert!(!got.done);
    assert_eq!(got.failed, [Class::Problem(Problem::Gone)]);
    assert_eq!(net.sent.len(), 1);

    // starting over is tried once, not for ever
    let mut net = Graph::new()
        .on(Verb::Get, "deltatoken=d1", gone_error())
        .on(Verb::Get, fresh_path(), gone_error());
    let got = drive(&mut read(token(LINK, Some(to_days())), &[]), &mut net);
    assert_eq!(net.sent.len(), 2);
    assert_eq!(got.failed, [Class::Problem(Problem::Gone)]);
}

// ---- removed entries

#[test]
fn an_entry_told_as_removed_is_asked_for_and_only_a_404_is_a_deletion() {
    let entries = [removed("gone1"), removed("moved1")];
    let mut net = Graph::new()
        .on(
            Verb::Get,
            "deltatoken=d1",
            delta(&entries, None, Some(LINK2)),
        )
        .on(Verb::Get, "/events/gone1", Reply::Plain(404))
        .on(
            Verb::Get,
            "/events/moved1",
            ok(&event(
                "moved1",
                "Still here",
                "2026-11-20T08:00:00",
                "2026-11-20T09:00:00",
            )),
        );
    let got = drive(&mut read(token(LINK, Some(to_days())), &[]), &mut net);
    assert!(got.done, "{:?}", got.failed);
    assert_eq!(got.gone().len(), 1);
    assert_eq!(got.gone()[0].link.id, "gone1");
    assert_eq!(got.titles(), ["Still here"]);
    assert_eq!(net.sent[1].path, "/v1.0/me/events/gone1");
    assert_eq!(net.sent[1].auth, Auth::Bearer);
}

#[test]
fn a_removed_event_that_still_exists_beyond_every_window_is_handed_on_for_the_device_to_follow() {
    // 2027-04-01 is beyond the slack: a linked event that moved there is followed, a new one is passed by
    let far = event(
        "f1",
        "Far away",
        "2027-04-01T08:00:00",
        "2027-04-01T09:00:00",
    );
    let mut net = Graph::new()
        .on(
            Verb::Get,
            "deltatoken=d1",
            delta(&[removed("f1")], None, Some(LINK2)),
        )
        .on(Verb::Get, "/events/f1", ok(&far));
    let mut read = read(token(LINK, Some(to_days())), &[]);
    let got = drive(&mut read, &mut net);
    assert_eq!(got.titles(), ["Far away"]);
    assert!(read.margin().is_empty());
}

#[test]
fn only_a_batch_of_removed_entries_is_looked_at_and_the_rest_are_told_deleted() {
    let ids: Vec<String> = (0..25).map(|n| format!("r{n}")).collect();
    let entries: Vec<Value> = ids.iter().map(|id| removed(id)).collect();
    let mut net = Graph::new().on(
        Verb::Get,
        "deltatoken=d1",
        delta(&entries, None, Some(LINK2)),
    );
    let got = drive(&mut read(token(LINK, Some(to_days())), &[]), &mut net);
    assert!(got.done);
    // one delta request and twenty looks (each a 404 here)
    assert_eq!(net.sent.len(), 1 + 20);
    assert_eq!(got.gone().len(), 25);
}

// ---- the window and the margin

fn margin_scenario() -> (Got, Read) {
    let in_window = event("in1", "In", "2026-12-01T08:00:00", "2026-12-01T09:00:00");
    // 2027-02-20 is after the window (to 2027-02-17) and within the slack
    let near = event(
        "near1",
        "Near",
        "2027-02-20T08:00:00",
        "2027-02-20T09:00:00",
    );
    let beyond = event("far1", "Far", "2027-03-10T08:00:00", "2027-03-10T09:00:00");
    let ended = event("old1", "Old", "2026-11-01T08:00:00", "2026-11-01T09:00:00");
    let mut net = view(&[in_window, near, beyond, ended]);
    let mut read = read(None, &[]);
    let got = drive(&mut read, &mut net);
    (got, read)
}

#[test]
fn an_event_after_the_window_but_within_the_slack_is_not_applied_and_waits_in_the_margin() {
    let (got, read) = margin_scenario();
    assert!(got.done);
    let mut titles = got.titles();
    titles.sort();
    // beyond the slack and before the window are handed on: the device follows a linked one and passes a new one by
    assert_eq!(titles, ["Far", "In", "Old"]);
    assert_eq!(read.margin(), ["2027-02-20 near1"]);
}

#[test]
fn the_event_the_window_has_reached_is_fetched_by_id_and_leaves_the_margin() {
    let near = event(
        "m1",
        "Entered",
        "2027-02-17T08:00:00",
        "2027-02-17T09:00:00",
    );
    let mut net = Graph::new()
        .on(Verb::Get, "deltatoken=d1", delta(&[], None, Some(LINK2)))
        .on(Verb::Get, "/events/m1", ok(&near));
    // m1 starts on the window's last day (due), m2 the day after it (not yet)
    let mut read = read(
        token(LINK, Some(to_days() - 1)),
        &["2027-02-17 m1", "2027-02-18 m2"],
    );
    let got = drive(&mut read, &mut net);
    assert_eq!(got.titles(), ["Entered"]);
    assert_eq!(net.paths().len(), 2);
    assert_eq!(net.sent[1].path, "/v1.0/me/events/m1");
    assert_eq!(read.margin(), ["2027-02-18 m2"]);
}

#[test]
fn a_margin_event_that_has_gone_is_dropped_and_told_deleted_and_one_that_moved_on_is_kept_for_its_new_day(
) {
    let moved = event(
        "m2",
        "Moved on",
        "2027-02-23T08:00:00",
        "2027-02-23T09:00:00",
    );
    let mut net = Graph::new()
        .on(Verb::Get, "deltatoken=d1", delta(&[], None, Some(LINK2)))
        .on(Verb::Get, "/events/m1", Reply::Plain(404))
        .on(Verb::Get, "/events/m2", ok(&moved));
    let mut read = read(
        token(LINK, Some(to_days())),
        &["2027-02-10 m1", "2027-02-11 m2"],
    );
    let got = drive(&mut read, &mut net);
    assert_eq!(got.gone().len(), 1);
    assert_eq!(got.gone()[0].link.id, "m1");
    assert!(got.live().is_empty());
    assert_eq!(read.margin(), ["2027-02-23 m2"]);
}

#[test]
fn an_event_the_delta_changed_replaces_its_margin_entry_and_one_it_deleted_drops_it() {
    // the delta names m1 (now in the window) and removes m2
    let entered = event(
        "m1",
        "Came in",
        "2027-02-10T08:00:00",
        "2027-02-10T09:00:00",
    );
    let mut net = Graph::new()
        .on(
            Verb::Get,
            "deltatoken=d1",
            delta(&[entered, removed("m2")], None, Some(LINK2)),
        )
        .on(Verb::Get, "/events/m2", Reply::Plain(404));
    let mut read = read(
        token(LINK, Some(to_days())),
        &["2027-02-19 m1", "2027-02-20 m2", "2027-02-21 m3"],
    );
    let got = drive(&mut read, &mut net);
    assert_eq!(got.titles(), ["Came in"]);
    assert_eq!(got.gone().len(), 1);
    assert_eq!(read.margin(), ["2027-02-21 m3"]);
}

#[test]
fn a_margin_that_cannot_keep_everything_makes_the_next_read_start_again() {
    let many: Vec<Value> = (0..=MARGIN_MAX)
        .map(|n| {
            event(
                &format!("x{n:03}"),
                "Beyond",
                "2027-02-20T08:00:00",
                "2027-02-20T09:00:00",
            )
        })
        .collect();
    let mut read = read(None, &[]);
    let got = drive(&mut read, &mut view(&many));
    assert!(got.done);
    assert_eq!(read.margin().len(), MARGIN_MAX);
    assert_eq!(read.cursor().unwrap().since, None);

    // an id that does not fit its line is the same
    let long = "q".repeat(ID_MAX - 10);
    let read = read_one(&event(
        &long,
        "Long",
        "2027-02-20T08:00:00",
        "2027-02-20T09:00:00",
    ));
    assert!(read.margin().is_empty());
    assert_eq!(read.cursor().unwrap().since, None);
}

fn read_one(value: &Value) -> Read {
    let mut r = read(None, &[]);
    let got = drive(&mut r, &mut view(std::slice::from_ref(value)));
    assert!(got.done);
    r
}

#[test]
fn a_margin_line_that_does_not_read_makes_the_next_read_start_again() {
    let mut net = Graph::new().on(Verb::Get, "deltatoken=d1", delta(&[], None, Some(LINK2)));
    let mut read = read(token(LINK, Some(to_days())), &["garbage"]);
    assert!(drive(&mut read, &mut net).done);
    assert_eq!(read.cursor().unwrap().since, None);
}

// ---- failures

#[test]
fn throttling_is_tried_again_with_its_wait_and_the_same_request() {
    let mut net = Graph::new().then(
        Verb::Get,
        fresh_path(),
        vec![Reply::Throttled(429, 7), delta(&[], None, Some(LINK2))],
    );
    let got = drive(&mut read(None, &[]), &mut net);
    assert!(got.done);
    assert_eq!(
        got.failed,
        [Class::TryAgain {
            retry_after: Some(7)
        }]
    );
    assert_eq!(net.sent.len(), 2);
    assert_eq!(net.sent[0].path, net.sent[1].path);
}

#[test]
fn a_server_error_and_a_lost_connection_are_tried_again() {
    let mut net = Graph::new().then(
        Verb::Get,
        fresh_path(),
        vec![
            Reply::Plain(503),
            Reply::Net(NetKind::Lost),
            delta(&[], None, Some(LINK2)),
        ],
    );
    let got = drive(&mut read(None, &[]), &mut net);
    assert!(got.done);
    assert_eq!(got.failed.len(), 2);
    assert!(net.sent.windows(2).all(|w| w[0].path == w[1].path));
}

#[test]
fn an_answer_cut_in_the_middle_is_tried_again_and_nothing_of_it_is_kept() {
    let cut = Reply::Broken(r#"{"value":[{"id":"e1","subject":"Half"#.to_owned(), 30);
    let mut net = Graph::new().then(
        Verb::Get,
        fresh_path(),
        vec![cut, delta(&[], None, Some(LINK2))],
    );
    let got = drive(&mut read(None, &[]), &mut net);
    assert!(got.done);
    assert_eq!(got.failed.len(), 1);
    assert!(got.items.is_empty());
}

#[test]
fn a_sign_in_that_expired_a_forbidden_calendar_and_an_unknown_one_stop_the_connection() {
    for (status, problem) in [(401, Problem::Revoked), (403, Problem::Permission)] {
        let mut net = Graph::new().on(Verb::Get, fresh_path(), Reply::Plain(status));
        let got = drive(&mut read(None, &[]), &mut net);
        assert_eq!(got.failed, [Class::Problem(problem)], "{status}");
    }
    let mut net = Graph::new().on(Verb::Get, fresh_path(), Reply::Plain(404));
    let got = drive(&mut read(None, &[]), &mut net);
    assert_eq!(got.failed, [Class::Problem(Problem::Gone)]);
}

#[test]
fn an_answer_that_is_no_page_or_over_the_body_bound_is_a_problem_of_the_server() {
    for body in [
        Reply::Json(200, "not json".to_owned()),
        Reply::Json(200, r#"{"value": [{"id": "e1""#.to_owned()),
        Reply::Json(200, r#"{"value": []}"#.to_owned()),
        Reply::Json(
            200,
            format!(
                r#"{{"value": [], "pad": "{}"}}"#,
                "x".repeat(K_CONN_BODY_MAX)
            ),
        ),
        Reply::Json(
            200,
            r#"{"value": [{"id": 5}], "@odata.deltaLink": "https://graph.microsoft.com/x"}"#
                .to_owned(),
        ),
    ] {
        let mut net = Graph::new().on(Verb::Get, fresh_path(), body);
        let got = drive(&mut read(None, &[]), &mut net);
        assert_eq!(got.failed, [Class::Problem(Problem::Server)]);
        assert!(!got.done);
    }
}

#[test]
fn a_page_that_names_another_host_is_never_followed() {
    let first = [event(
        "a1",
        "A",
        "2026-11-20T08:00:00",
        "2026-11-20T09:00:00",
    )];
    let mut net = Graph::new().on(
        Verb::Get,
        fresh_path(),
        delta(
            &first,
            Some("https://evil.example/v1.0/me/calendarView/delta?$skiptoken=x"),
            None,
        ),
    );
    let got = drive(&mut read(None, &[]), &mut net);
    assert_eq!(net.sent.len(), 1);
    assert_eq!(got.failed, [Class::Problem(Problem::Server)]);
}

#[test]
fn the_host_is_the_one_graph_host() {
    let mut net = view(&[]);
    drive(&mut read(None, &[]), &mut net);
    assert!(net.sent.iter().all(|s| s.path.starts_with("/v1.0/")));
    assert_eq!(API_HOST, "graph.microsoft.com");
}

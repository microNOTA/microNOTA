// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The calendar writes: a create with its key, a change with the linked version, a delete, and what the answers say.

use serde_json::json;

use super::*;
use crate::connect::conv::{Pushed, RemoteFields, RemoteReminder, When};
use crate::connect::graph::calendar::Write;
use crate::connect::phase::{Put, Puts};
use crate::connect::{Problem, Reason};
use crate::date::Clock;

const KEY: &str = "n3f9a1c22e12";
const ID: &str = "AAMkAGI1AAAt9AHjAAA=";

fn d(y: u16, m: u8, day: u8) -> CivilDate {
    CivilDate::new(y, m, day).unwrap()
}

fn timed(date: CivilDate, h: u8, m: u8, zone: Option<&str>) -> When {
    When {
        date,
        time: Clock::new(h, m),
        zone: zone.map(str::to_owned),
    }
}

fn fields(title: &str) -> RemoteFields {
    RemoteFields {
        title: title.to_owned(),
        notes: "Bring the card".to_owned(),
        place: "Harry's Bar".to_owned(),
        start: Some(timed(d(2026, 11, 20), 9, 0, None)),
        end: Some(timed(d(2026, 11, 20), 10, 30, None)),
        reminders: vec![RemoteReminder::Before(30)],
        ..RemoteFields::default()
    }
}

fn create(title: &str) -> Put {
    Put::Create {
        key: KEY.to_owned(),
        fields: fields(title),
    }
}

fn update(version: Option<&str>, fields: RemoteFields) -> Put {
    Put::Update {
        id: ID.to_owned(),
        version: version.map(str::to_owned),
        occ: None,
        href: None,
        fields,
    }
}

fn delete(version: Option<&str>) -> Put {
    Put::Delete {
        id: ID.to_owned(),
        version: version.map(str::to_owned),
        occ: None,
        href: None,
    }
}

#[derive(Debug, PartialEq)]
enum Out {
    Pushed(Pushed),
    Refused(String, Reason),
    Failed(Class),
}

fn run(puts: &[Put], net: &mut Graph) -> Vec<Out> {
    run_in(Some(CAL), puts, net)
}

fn run_in(calendar: Option<&str>, puts: &[Put], net: &mut Graph) -> Vec<Out> {
    let mut packed = Puts::new();
    for put in puts {
        packed.push(put).unwrap();
    }
    let mut write =
        Write::new(api(), calendar.map(str::to_owned), packed, "Europe/Berlin").unwrap();
    let hosts = hosts();
    let mut out = Vec::new();
    let mut tries = 0;
    loop {
        match write.step() {
            Step::Send(request) => exchange(&mut write, &hosts, net, &request),
            Step::Pushed(p) => out.push(Out::Pushed(p)),
            Step::Refused(r) => out.push(Out::Refused(r.id, r.reason)),
            Step::Failed(class @ Class::TryAgain { .. }) => {
                out.push(Out::Failed(class));
                tries += 1;
                if tries >= 3 {
                    break;
                }
            }
            Step::Failed(class) => {
                out.push(Out::Failed(class));
                break;
            }
            Step::Done => break,
            Step::Items(_) => panic!("a write read"),
        }
    }
    out
}

fn created() -> Reply {
    Reply::Json(201, include_str!("fixtures/event_created.json").to_owned())
}

fn link(id: &str, version: &str) -> Option<RemoteRef> {
    Some(RemoteRef::new(id, version))
}

use crate::connect::conv::RemoteRef;

#[test]
fn a_create_is_a_post_into_the_calendar_with_the_key_as_transaction_id_and_is_linked_by_the_answer()
{
    let mut net = Graph::new().on(Verb::Post, "/events", created());
    let out = run(&[create("Brunch")], &mut net);
    assert_eq!(
        out,
        [Out::Pushed(Pushed {
            key: KEY.to_owned(),
            remote: link(ID, "ZlnW4RIAV06KYYwlrfNZvQAALfZeRQ=="),
            occ: None
        })]
    );
    let sent = &net.sent[0];
    assert_eq!(sent.path, "/v1.0/me/calendars/AAMkAGI2TGuLAAA%3D/events");
    assert_eq!(sent.auth, Auth::Bearer);
    assert_eq!(sent.if_match, None);
    let body = sent.json();
    assert_eq!(body["transactionId"], KEY);
    assert_eq!(body["subject"], "Brunch");
    assert_eq!(
        body["body"],
        json!({"contentType": "text", "content": "Bring the card"})
    );
    assert_eq!(body["location"], json!({"displayName": "Harry's Bar"}));
    assert_eq!(body["isAllDay"], false);
    // 09:00 Berlin, written in Microsoft's name for the zone
    assert_eq!(
        body["start"],
        json!({"dateTime": "2026-11-20T09:00:00", "timeZone": "W. Europe Standard Time"})
    );
    assert_eq!(
        body["end"],
        json!({"dateTime": "2026-11-20T10:30:00", "timeZone": "W. Europe Standard Time"})
    );
    assert_eq!(body["isReminderOn"], true);
    assert_eq!(body["reminderMinutesBeforeStart"], 30);
}

#[test]
fn only_our_fields_go_out_and_never_people() {
    let mut net = Graph::new().on(Verb::Post, "/events", created());
    run(&[create("Brunch")], &mut net);
    let body = net.sent[0].json();
    let mut keys: Vec<&str> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "body",
            "end",
            "isAllDay",
            "isReminderOn",
            "location",
            "reminderMinutesBeforeStart",
            "start",
            "subject",
            "transactionId"
        ]
    );
}

#[test]
fn a_create_sent_again_after_a_cut_is_the_same_request_with_the_same_key() {
    let mut net = Graph::new().then(
        Verb::Post,
        "/events",
        vec![Reply::Net(NetKind::Lost), created()],
    );
    let out = run(&[create("Brunch")], &mut net);
    assert_eq!(out.len(), 2);
    assert!(matches!(out[0], Out::Failed(Class::TryAgain { .. })));
    assert!(matches!(out[1], Out::Pushed(_)));
    assert_eq!(net.sent.len(), 2);
    assert_eq!(net.sent[0].body, net.sent[1].body);
    assert_eq!(net.sent[1].json()["transactionId"], KEY);
}

#[test]
fn a_create_whose_answer_cannot_be_read_is_sent_again() {
    let mut net = Graph::new().then(
        Verb::Post,
        "/events",
        vec![Reply::Json(201, "oops".to_owned()), created()],
    );
    let out = run(&[create("Brunch")], &mut net);
    assert!(matches!(out[0], Out::Failed(Class::TryAgain { .. })));
    assert!(matches!(out[1], Out::Pushed(_)));
}

#[test]
fn an_update_is_a_patch_conditional_on_the_linked_version_and_links_the_new_one() {
    let mut net = Graph::new().on(Verb::Patch, "/events/", created());
    let out = run(&[update(Some("old-key"), fields("Brunch"))], &mut net);
    assert_eq!(
        out,
        [Out::Pushed(Pushed {
            key: ID.to_owned(),
            remote: link(ID, "ZlnW4RIAV06KYYwlrfNZvQAALfZeRQ=="),
            occ: None
        })]
    );
    let sent = &net.sent[0];
    assert_eq!(sent.path, "/v1.0/me/events/AAMkAGI1AAAt9AHjAAA%3D");
    assert_eq!(sent.if_match.as_deref(), Some("W/\"old-key\""));
    assert!(sent.json().get("transactionId").is_none());
    assert_eq!(sent.json()["subject"], "Brunch");
}

#[test]
fn an_update_without_a_version_is_unconditional() {
    let mut net = Graph::new().on(Verb::Patch, "/events/", created());
    run(&[update(None, fields("Brunch"))], &mut net);
    assert_eq!(net.sent[0].if_match, None);
}

#[test]
fn a_412_reads_the_event_and_links_it_when_it_already_says_what_the_device_holds() {
    // an earlier try got through and bumped the change key: the event is as we hold it
    let mut there =
        serde_json::from_str::<Value>(include_str!("fixtures/event_created.json")).unwrap();
    there["subject"] = json!("Brunch");
    there["body"] = json!({"contentType": "text", "content": "Bring the card"});
    there["location"] = json!({"displayName": "Harry's Bar"});
    there["originalStartTimeZone"] = json!("W. Europe Standard Time");
    there["originalEndTimeZone"] = json!("W. Europe Standard Time");
    there["start"] = json!({"dateTime": "2026-11-20T08:00:00.0000000", "timeZone": "UTC"});
    there["end"] = json!({"dateTime": "2026-11-20T09:30:00.0000000", "timeZone": "UTC"});
    there["reminderMinutesBeforeStart"] = json!(30);
    there["changeKey"] = json!("newer");
    let mut net = Graph::new()
        .on(Verb::Patch, "/events/", Reply::Plain(412))
        .on(Verb::Get, "/events/", ok(&there));
    let out = run(&[update(Some("old-key"), fields("Brunch"))], &mut net);
    assert_eq!(
        out,
        [Out::Pushed(Pushed {
            key: ID.to_owned(),
            remote: link(ID, "newer"),
            occ: None
        })]
    );
    assert_eq!(net.sent[1].verb, Verb::Get);
}

#[test]
fn a_412_on_an_event_that_says_something_else_is_a_conflict_for_the_next_read_to_decide() {
    let mut other =
        serde_json::from_str::<Value>(include_str!("fixtures/event_created.json")).unwrap();
    other["subject"] = json!("Someone changed this");
    let mut net = Graph::new()
        .on(Verb::Patch, "/events/", Reply::Plain(412))
        .on(Verb::Get, "/events/", ok(&other));
    let out = run(&[update(Some("old-key"), fields("Brunch"))], &mut net);
    assert_eq!(out, [Out::Refused(ID.to_owned(), Reason::Conflict)]);
}

#[test]
fn an_event_deleted_meanwhile_is_a_conflict_on_an_update_and_done_on_a_delete() {
    let mut net = Graph::new().on(Verb::Patch, "/events/", Reply::Plain(404));
    assert_eq!(
        run(&[update(Some("k"), fields("Brunch"))], &mut net),
        [Out::Refused(ID.to_owned(), Reason::Conflict)]
    );
    let mut net = Graph::new().on(Verb::Delete, "/events/", Reply::Plain(404));
    assert_eq!(
        run(&[delete(Some("k"))], &mut net),
        [Out::Pushed(Pushed {
            key: ID.to_owned(),
            remote: None,
            occ: None
        })]
    );
    // a 412 on the verifying read is the same conflict
    let mut net = Graph::new()
        .on(Verb::Patch, "/events/", Reply::Plain(412))
        .on(Verb::Get, "/events/", Reply::Plain(404));
    assert_eq!(
        run(&[update(Some("k"), fields("Brunch"))], &mut net),
        [Out::Refused(ID.to_owned(), Reason::Conflict)]
    );
}

#[test]
fn a_delete_is_conditional_and_has_no_link_after_it() {
    let mut net = Graph::new().on(Verb::Delete, "/events/", Reply::Plain(204));
    let out = run(&[delete(Some("ck"))], &mut net);
    assert_eq!(
        out,
        [Out::Pushed(Pushed {
            key: ID.to_owned(),
            remote: None,
            occ: None
        })]
    );
    assert_eq!(net.sent[0].path, "/v1.0/me/events/AAMkAGI1AAAt9AHjAAA%3D");
    assert_eq!(net.sent[0].if_match.as_deref(), Some("W/\"ck\""));
    assert!(net.sent[0].body.is_empty());

    let mut net = Graph::new().on(Verb::Delete, "/events/", Reply::Plain(412));
    assert_eq!(
        run(&[delete(Some("ck"))], &mut net),
        [Out::Refused(ID.to_owned(), Reason::Conflict)]
    );
}

#[test]
fn an_occurrence_goes_by_its_own_id_and_its_put_says_so() {
    let mut net = Graph::new().on(Verb::Delete, "/events/", Reply::Plain(204));
    let put = Put::Delete {
        id: "occ-1".to_owned(),
        version: None,
        occ: Some("occ-1".to_owned()),
        href: None,
    };
    let out = run(&[put], &mut net);
    assert_eq!(net.sent[0].path, "/v1.0/me/events/occ-1");
    assert_eq!(
        out,
        [Out::Pushed(Pushed {
            key: "occ-1".to_owned(),
            remote: None,
            occ: Some("occ-1".to_owned())
        })]
    );
}

#[test]
fn a_whole_day_is_written_by_its_dates_and_an_unnamed_zone_as_the_utc_instant() {
    let mut f = fields("Holiday");
    f.start = Some(When::day(d(2026, 12, 24)));
    f.end = Some(When::day(d(2026, 12, 25)));
    f.reminders = vec![];
    let mut net = Graph::new().on(Verb::Post, "/events", created());
    run(
        &[Put::Create {
            key: KEY.to_owned(),
            fields: f,
        }],
        &mut net,
    );
    let body = net.sent[0].json();
    assert_eq!(body["isAllDay"], true);
    assert_eq!(
        body["start"],
        json!({"dateTime": "2026-12-24T00:00:00", "timeZone": "W. Europe Standard Time"})
    );
    assert_eq!(
        body["end"],
        json!({"dateTime": "2026-12-25T00:00:00", "timeZone": "W. Europe Standard Time"})
    );
    assert_eq!(body["isReminderOn"], false);
    assert!(body.get("reminderMinutesBeforeStart").is_none());

    // a zone Microsoft has no name for here: the same moment in UTC
    let mut g = fields("Antarctica");
    g.start = Some(timed(d(2026, 11, 20), 9, 0, Some("Antarctica/Troll")));
    g.end = Some(timed(d(2026, 11, 20), 10, 0, Some("Antarctica/Troll")));
    let mut net = Graph::new().on(Verb::Post, "/events", created());
    run(
        &[Put::Create {
            key: KEY.to_owned(),
            fields: g,
        }],
        &mut net,
    );
    let body = net.sent[0].json();
    // Troll is UTC+0 in November
    assert_eq!(
        body["start"],
        json!({"dateTime": "2026-11-20T09:00:00", "timeZone": "UTC"})
    );
    assert_eq!(
        body["end"],
        json!({"dateTime": "2026-11-20T10:00:00", "timeZone": "UTC"})
    );
}

#[test]
fn a_moment_in_another_zone_keeps_it_and_an_absolute_reminder_is_minutes_before() {
    let mut f = fields("Call");
    f.start = Some(timed(d(2026, 11, 20), 9, 0, Some("America/Los_Angeles")));
    f.end = Some(timed(d(2026, 11, 20), 10, 0, Some("America/Los_Angeles")));
    // 08:30 Pacific is 30 minutes before the start
    let at = crate::date::to_utc(
        d(2026, 11, 20),
        Clock::new(8, 30),
        &tzdb::lookup("America/Los_Angeles").unwrap(),
    );
    f.reminders = vec![RemoteReminder::At(at)];
    let mut net = Graph::new().on(Verb::Post, "/events", created());
    run(
        &[Put::Create {
            key: KEY.to_owned(),
            fields: f,
        }],
        &mut net,
    );
    let body = net.sent[0].json();
    assert_eq!(
        body["start"],
        json!({"dateTime": "2026-11-20T09:00:00", "timeZone": "Pacific Standard Time"})
    );
    assert_eq!(body["reminderMinutesBeforeStart"], 30);
}

#[test]
fn what_cannot_be_written_is_that_items_refusal_and_the_push_goes_on() {
    let mut no_start = fields("Undated");
    no_start.start = None;
    let long = "x".repeat(256);
    let mut net = Graph::new().on(Verb::Post, "/events", created());
    let out = run(
        &[
            Put::Create {
                key: "k1".to_owned(),
                fields: no_start,
            },
            Put::Create {
                key: "k2".to_owned(),
                fields: fields(&long),
            },
            Put::MakeList {
                key: "k3".to_owned(),
                name: "List".to_owned(),
            },
            Put::RenameList {
                id: "l1".to_owned(),
                name: "List".to_owned(),
            },
            create("Fine"),
        ],
        &mut net,
    );
    assert_eq!(out[0], Out::Refused("k1".to_owned(), Reason::Malformed));
    assert_eq!(out[1], Out::Refused("k2".to_owned(), Reason::TooLong));
    assert_eq!(out[2], Out::Refused("k3".to_owned(), Reason::Rejected));
    assert_eq!(out[3], Out::Refused("l1".to_owned(), Reason::Rejected));
    assert!(matches!(out[4], Out::Pushed(_)));
    assert_eq!(net.sent.len(), 1);

    // no calendar chosen: nowhere to create
    let mut net = Graph::new();
    assert_eq!(
        run_in(None, &[create("Brunch")], &mut net),
        [Out::Refused(KEY.to_owned(), Reason::Rejected)]
    );
    assert!(net.sent.is_empty());
}

#[test]
fn a_refusal_marks_one_item_and_a_problem_stops_the_push() {
    let mut net = Graph::new().on(Verb::Post, "/events", Reply::Plain(400));
    let out = run(&[create("A"), create("B")], &mut net);
    assert_eq!(out.len(), 2);
    assert!(out
        .iter()
        .all(|o| matches!(o, Out::Refused(_, Reason::Rejected))));

    let mut net = Graph::new().on(Verb::Post, "/events", Reply::Plain(401));
    let out = run(&[create("A"), create("B")], &mut net);
    assert_eq!(out, [Out::Failed(Class::Problem(Problem::Revoked))]);
    assert_eq!(net.sent.len(), 1);
}

#[test]
fn throttling_waits_as_told_and_goes_on_with_the_same_change() {
    let mut net = Graph::new().then(
        Verb::Post,
        "/events",
        vec![Reply::Throttled(429, 5), created()],
    );
    let out = run(&[create("A")], &mut net);
    assert_eq!(
        out[0],
        Out::Failed(Class::TryAgain {
            retry_after: Some(5)
        })
    );
    assert!(matches!(out[1], Out::Pushed(_)));
}

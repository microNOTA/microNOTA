// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The calendar writes: a create with its id, a change with the linked etag, a delete, and what the answers say.

use serde_json::json;

use super::*;
use crate::connect::conv::{Pushed, RemoteFields, RemoteRef, RemoteReminder, When};
use crate::connect::google::calendar::Write;
use crate::connect::phase::{Put, Puts};
use crate::connect::{Problem, Reason};
use crate::date::Clock;

const KEY: &str = "n3f9a1c22e12";
const ID: &str = "4eh8kd8tqbk2o9ml4d5sj3o92g";
const ETAG: &str = "\"3181161784712000\"";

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

fn run(puts: &[Put], net: &mut Google) -> Vec<Out> {
    run_in(Some(CAL), puts, net)
}

fn run_in(calendar: Option<&str>, puts: &[Put], net: &mut Google) -> Vec<Out> {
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
    fixture(200, include_str!("fixtures/event_created.json"))
}

fn link(id: &str, version: &str) -> Option<RemoteRef> {
    Some(RemoteRef::new(id, version))
}

fn pushed(key: &str, remote: Option<RemoteRef>) -> Out {
    Out::Pushed(Pushed {
        key: key.to_owned(),
        remote,
        occ: None,
    })
}

#[test]
fn a_create_is_a_post_into_the_calendar_with_the_key_as_its_id_and_is_linked_by_the_answer() {
    let mut net = Google::new().on(Verb::Post, "/events", created());
    let out = run(&[create("Brunch")], &mut net);
    assert_eq!(out, [pushed(KEY, link(KEY, "\"3181161784712100\""))]);
    let sent = &net.sent[0];
    assert_eq!(sent.path, format!("{CAL_PATH}?fields=id,etag"));
    assert_eq!(sent.auth, Auth::Bearer);
    assert_eq!(sent.if_match, None);
    let body = sent.json();
    assert_eq!(body["id"], KEY);
    assert_eq!(body["summary"], "Brunch");
    assert_eq!(body["description"], "Bring the card");
    assert_eq!(body["location"], "Harry's Bar");
    // 09:00 in the device's zone, written as the wall clock and the zone's IANA name
    assert_eq!(
        body["start"],
        json!({"dateTime": "2026-11-20T09:00:00", "timeZone": "Europe/Berlin"})
    );
    assert_eq!(
        body["end"],
        json!({"dateTime": "2026-11-20T10:30:00", "timeZone": "Europe/Berlin"})
    );
    assert_eq!(
        body["reminders"],
        json!({"useDefault": false, "overrides": [{"method": "popup", "minutes": 30}]})
    );
}

#[test]
fn only_our_fields_go_out_and_never_people() {
    let mut net = Google::new().on(Verb::Post, "/events", created());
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
            "description",
            "end",
            "id",
            "location",
            "reminders",
            "start",
            "summary"
        ]
    );
    // a PATCH names the same fields, without the id
    let mut net = Google::new().on(Verb::Patch, "/events/", created());
    run(&[update(Some(ETAG), fields("Brunch"))], &mut net);
    let mut keys: Vec<String> = net.sent[0]
        .json()
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "description",
            "end",
            "location",
            "reminders",
            "start",
            "summary"
        ]
    );
}

#[test]
fn a_whole_day_is_written_as_dates_and_a_patch_clears_the_other_kinds_fields() {
    let mut day = fields("Holiday");
    day.start = Some(When::day(d(2026, 12, 24)));
    day.end = Some(When::day(d(2026, 12, 27)));
    let mut net = Google::new().on(Verb::Post, "/events", created());
    run(
        &[Put::Create {
            key: KEY.to_owned(),
            fields: day.clone(),
        }],
        &mut net,
    );
    let body = net.sent[0].json();
    assert_eq!(body["start"], json!({"date": "2026-12-24"}));
    assert_eq!(body["end"], json!({"date": "2026-12-27"}));
    // a reminder of a whole day is not sent
    assert!(body.get("reminders").is_none());

    let mut net = Google::new().on(Verb::Patch, "/events/", created());
    run(&[update(Some(ETAG), day)], &mut net);
    let body = net.sent[0].json();
    assert_eq!(
        body["start"],
        json!({"date": "2026-12-24", "dateTime": null, "timeZone": null})
    );

    // a timed event on a day that was whole before: the date is cleared
    let mut net = Google::new().on(Verb::Patch, "/events/", created());
    run(&[update(Some(ETAG), fields("Brunch"))], &mut net);
    assert_eq!(
        net.sent[0].json()["start"],
        json!({"dateTime": "2026-11-20T09:00:00", "timeZone": "Europe/Berlin", "date": null})
    );
}

#[test]
fn a_whole_day_without_an_end_is_one_day_and_a_timed_event_without_an_end_is_a_point() {
    let mut one = fields("Day");
    one.start = Some(When::day(d(2026, 12, 24)));
    one.end = None;
    let mut point = fields("Point");
    point.end = None;
    let mut net = Google::new().on(Verb::Post, "/events", created());
    run(
        &[
            Put::Create {
                key: KEY.to_owned(),
                fields: one,
            },
            Put::Create {
                key: "n3f9a1c22e13".to_owned(),
                fields: point,
            },
        ],
        &mut net,
    );
    assert_eq!(net.sent[0].json()["end"], json!({"date": "2026-12-25"}));
    assert_eq!(
        net.sent[1].json()["end"],
        json!({"dateTime": "2026-11-20T09:00:00", "timeZone": "Europe/Berlin"})
    );
}

#[test]
fn a_time_keeps_its_own_zone_and_a_reminder_out_of_googles_range_is_left_out() {
    let mut york = fields("Call");
    york.start = Some(timed(d(2026, 11, 20), 9, 0, Some("America/New_York")));
    york.end = Some(timed(d(2026, 11, 20), 10, 0, Some("America/New_York")));
    york.reminders = vec![RemoteReminder::Before(40_321)];
    let mut net = Google::new().on(Verb::Post, "/events", created());
    run(
        &[Put::Create {
            key: KEY.to_owned(),
            fields: york,
        }],
        &mut net,
    );
    let body = net.sent[0].json();
    assert_eq!(
        body["start"],
        json!({"dateTime": "2026-11-20T09:00:00", "timeZone": "America/New_York"})
    );
    assert!(body.get("reminders").is_none());

    let mut ranged = fields("Edge");
    ranged.reminders = vec![RemoteReminder::Before(40_320)];
    let mut net = Google::new().on(Verb::Post, "/events", created());
    run(
        &[Put::Create {
            key: KEY.to_owned(),
            fields: ranged,
        }],
        &mut net,
    );
    assert_eq!(
        net.sent[0].json()["reminders"]["overrides"][0]["minutes"],
        40_320
    );
}

#[test]
fn a_create_cut_after_the_server_made_it_finds_its_id_taken_and_links_the_same_event() {
    let mut net = Google::new()
        .then(
            Verb::Post,
            "/events",
            vec![
                fixture(200, "{\"id\": \"half"),
                fixture(409, include_str!("fixtures/error_duplicate.json")),
            ],
        )
        .on(Verb::Get, &format!("/events/{KEY}"), created());
    let out = run(&[create("Brunch")], &mut net);
    assert_eq!(
        out,
        [
            Out::Failed(Class::TRY_AGAIN),
            pushed(KEY, link(KEY, "\"3181161784712100\""))
        ]
    );
    let get = net.sent.iter().find(|s| s.verb == Verb::Get).unwrap();
    assert!(get
        .path
        .starts_with(&format!("{CAL_PATH}/{KEY}?fields=id,etag,status")));
}

#[test]
fn an_id_that_is_taken_is_linked_only_when_the_event_says_what_the_device_holds() {
    let mut same =
        serde_json::from_str::<serde_json::Value>(include_str!("fixtures/event_created.json"))
            .unwrap();
    same["etag"] = json!("\"zz\"");
    let mut other = same.clone();
    other["summary"] = json!("Somebody else's");
    let mut deleted = same.clone();
    deleted["status"] = json!("cancelled");
    let cases = [
        (ok(&same), pushed(KEY, link(KEY, "\"zz\""))),
        (ok(&other), Out::Refused(KEY.to_owned(), Reason::Conflict)),
        (ok(&deleted), Out::Refused(KEY.to_owned(), Reason::Conflict)),
        (
            Reply::Plain(404),
            Out::Refused(KEY.to_owned(), Reason::Conflict),
        ),
        (
            fixture(200, "nope"),
            Out::Refused(KEY.to_owned(), Reason::Conflict),
        ),
    ];
    for (reply, expected) in cases {
        let mut net = Google::new()
            .on(
                Verb::Post,
                "/events",
                fixture(409, include_str!("fixtures/error_duplicate.json")),
            )
            .on(Verb::Get, &format!("/events/{KEY}"), reply);
        let out = run(&[create("Brunch")], &mut net);
        assert_eq!(out, [expected]);
        assert_eq!(net.sent.len(), 2);
    }
}

#[test]
fn a_key_google_would_not_take_as_an_id_is_that_items_refusal_and_sends_nothing() {
    let bad = Put::Create {
        key: "nWXYZ".to_owned(),
        fields: fields("Brunch"),
    };
    let mut net = Google::new();
    let out = run(&[bad], &mut net);
    assert_eq!(out, [Out::Refused("nWXYZ".to_owned(), Reason::Malformed)]);
    assert!(net.sent.is_empty());
}

#[test]
fn an_update_is_a_patch_of_the_event_conditional_on_the_etag_exactly_as_linked() {
    let mut net = Google::new().on(Verb::Patch, "/events/", created());
    let out = run(&[update(Some(ETAG), fields("Brunch"))], &mut net);
    assert_eq!(out, [pushed(ID, link(KEY, "\"3181161784712100\""))]);
    let sent = &net.sent[0];
    assert_eq!(sent.verb, Verb::Patch);
    assert_eq!(sent.path, format!("{CAL_PATH}/{ID}?fields=id,etag"));
    assert_eq!(sent.if_match.as_deref(), Some(ETAG));
    // no version: unconditional
    let mut net = Google::new().on(Verb::Patch, "/events/", created());
    run(&[update(None, fields("Brunch"))], &mut net);
    assert_eq!(net.sent[0].if_match, None);
}

#[test]
fn an_occurrence_is_changed_and_deleted_by_its_own_id_and_the_answer_names_it() {
    let instance = "4eh8kd8tqbk2o9ml4d5sj3o92g_20261120T080000Z";
    let mut net = Google::new().on(Verb::Patch, "/events/", created()).on(
        Verb::Delete,
        "/events/",
        Reply::Plain(204),
    );
    let out = run(
        &[
            Put::Update {
                id: instance.to_owned(),
                version: Some(ETAG.to_owned()),
                occ: Some("20261120T080000Z".to_owned()),
                href: None,
                fields: fields("Brunch"),
            },
            Put::Delete {
                id: instance.to_owned(),
                version: None,
                occ: Some("20261120T080000Z".to_owned()),
                href: None,
            },
        ],
        &mut net,
    );
    assert_eq!(
        net.sent[0].path,
        format!("{CAL_PATH}/{instance}?fields=id,etag")
    );
    assert_eq!(net.sent[1].path, format!("{CAL_PATH}/{instance}"));
    assert!(out.iter().all(|o| matches!(
        o,
        Out::Pushed(Pushed { occ: Some(o), .. }) if o == "20261120T080000Z"
    )));
}

#[test]
fn a_stale_etag_reads_the_event_and_links_it_when_it_already_says_what_the_device_holds() {
    let mut theirs: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/event_created.json")).unwrap();
    theirs["etag"] = json!("\"later\"");
    let mut changed = theirs.clone();
    changed["location"] = json!("Elsewhere");
    let cases = [
        (ok(&theirs), pushed(ID, link(KEY, "\"later\""))),
        (ok(&changed), Out::Refused(ID.to_owned(), Reason::Conflict)),
        (
            Reply::Plain(404),
            Out::Refused(ID.to_owned(), Reason::Conflict),
        ),
    ];
    for (reply, expected) in cases {
        let mut net = Google::new()
            .on(
                Verb::Patch,
                "/events/",
                fixture(412, include_str!("fixtures/error_precondition.json")),
            )
            .on(Verb::Get, &format!("/events/{ID}"), reply);
        let out = run(&[update(Some(ETAG), fields("Brunch"))], &mut net);
        assert_eq!(out, [expected]);
        assert_eq!(net.sent.len(), 2);
    }
}

#[test]
fn a_delete_is_a_delete_with_the_etag_and_what_is_already_gone_is_done() {
    let mut net = Google::new().on(Verb::Delete, "/events/", Reply::Plain(204));
    let out = run(&[delete(Some(ETAG))], &mut net);
    assert_eq!(out, [pushed(ID, None)]);
    assert_eq!(net.sent[0].path, format!("{CAL_PATH}/{ID}"));
    assert_eq!(net.sent[0].if_match.as_deref(), Some(ETAG));
    for gone in [
        fixture(410, include_str!("fixtures/error_deleted.json")),
        fixture(404, include_str!("fixtures/error_not_found.json")),
    ] {
        let mut net = Google::new().on(Verb::Delete, "/events/", gone);
        assert_eq!(run(&[delete(None)], &mut net), [pushed(ID, None)]);
    }
    let mut net = Google::new().on(
        Verb::Delete,
        "/events/",
        fixture(412, include_str!("fixtures/error_precondition.json")),
    );
    assert_eq!(
        run(&[delete(Some(ETAG))], &mut net),
        [Out::Refused(ID.to_owned(), Reason::Conflict)]
    );
}

#[test]
fn with_no_calendar_chosen_and_for_lists_the_item_is_refused_and_nothing_is_sent() {
    let mut net = Google::new();
    let out = run_in(
        None,
        &[create("Brunch"), update(None, fields("x")), delete(None)],
        &mut net,
    );
    assert_eq!(
        out,
        [
            Out::Refused(KEY.to_owned(), Reason::Rejected),
            Out::Refused(ID.to_owned(), Reason::Rejected),
            Out::Refused(ID.to_owned(), Reason::Rejected)
        ]
    );
    let lists = [
        Put::MakeList {
            key: "n3f9a1c22p1".to_owned(),
            name: "Home".to_owned(),
        },
        Put::RenameList {
            id: "l1".to_owned(),
            name: "Home".to_owned(),
        },
    ];
    let out = run(&lists, &mut net);
    assert_eq!(
        out,
        [
            Out::Refused("n3f9a1c22p1".to_owned(), Reason::Rejected),
            Out::Refused("l1".to_owned(), Reason::Rejected)
        ]
    );
    assert!(net.sent.is_empty());
}

#[test]
fn a_limit_is_tried_again_an_event_the_user_may_not_change_is_refused_and_a_permission_stops_the_push(
) {
    let mut net = Google::new().then(Verb::Patch, "/events/", vec![throttled(403, 9), created()]);
    let out = run(&[update(Some(ETAG), fields("Brunch"))], &mut net);
    assert_eq!(
        out,
        [
            Out::Failed(Class::TryAgain {
                retry_after: Some(9)
            }),
            pushed(ID, link(KEY, "\"3181161784712100\""))
        ]
    );
    assert_eq!(net.sent[0].body, net.sent[1].body);

    let mut net = Google::new().on(
        Verb::Patch,
        "/events/",
        fixture(403, include_str!("fixtures/error_non_organizer.json")),
    );
    assert_eq!(
        run(&[update(None, fields("x"))], &mut net),
        [Out::Refused(ID.to_owned(), Reason::Rejected)]
    );

    let mut net = Google::new().on(Verb::Patch, "/events/", Reply::Plain(403));
    let out = run(&[update(None, fields("x")), delete(None)], &mut net);
    assert_eq!(out, [Out::Failed(Class::Problem(Problem::Permission))]);
    assert_eq!(net.sent.len(), 1);

    let mut net = Google::new().on(Verb::Patch, "/events/", Reply::Plain(401));
    assert_eq!(
        run(&[update(None, fields("x"))], &mut net),
        [Out::Failed(Class::Problem(Problem::Revoked))]
    );
}

#[test]
fn a_zone_the_table_does_not_know_makes_no_write() {
    assert!(Write::new(api(), None, Puts::new(), "Mars/Olympus_Mons").is_none());
    let write = Write::new(api(), None, Puts::new(), "Europe/Berlin").unwrap();
    assert_eq!(format!("{write:?}"), "Write(0 of 0 puts)");
}

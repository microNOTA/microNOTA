// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The device's CalDAV writes against `FakeDav`, the server at the HTTP level: creates, updates, moves, deletes and lists
//! reach the objects of the server, nothing is written that the device does not own, a cut at any request leaves no item
//! twice, and the variants of servers (an answer to a `PUT` without its `ETag`, no extended `MKCOL`) are run both ways.

use nota_core::connect::caldav::{Layout, Write};
use nota_core::connect::conv::{
    exchange, Auth, Class, Conversation, Host, Hosts, Pushed, Refusal, RemoteFields, Step, Verb,
    When,
};
use nota_core::connect::phase::{Put, Puts};
use nota_core::connect::{ConnSettings, Epoch, Kind, Problem, Reason};
use nota_core::date::{CivilDate, Clock};
use nota_core::params::P_CONN_TRIES;
use nota_core::time::UnixSecs;
use nota_sim::connect::{sample_todo, Comp, FakeDav, Fault, Target};

const SITE: &str = "dav.example.test";
const KEY: &str = "n3f9a1c22t12";

fn host() -> Host {
    Host::new(SITE, 443).unwrap()
}

fn server() -> FakeDav {
    let mut dav = FakeDav::radicale(host());
    dav.add_calendar("tasks", "Tasks", &[Comp::Todo]);
    dav.add_calendar("work", "Work", &[Comp::Todo]);
    dav.add_calendar("cal", "Calendar", &[Comp::Event]);
    dav
}

fn layout(dav: &FakeDav) -> Layout {
    Layout {
        events: Some(dav.coll_path("cal")),
        home: Layout::home_of(&dav.coll_path("cal")),
    }
}

#[derive(Debug)]
enum Out {
    Pushed(Pushed),
    Refused(Refusal),
    Failed(Class),
}

/// What a phase does with a push: send, retry a `TryAgain` up to the tries, stop at a problem.
fn push(dav: &mut FakeDav, puts: &[Put]) -> Vec<Out> {
    let mut settings = ConnSettings::new(Kind::CalDav, Epoch::new(0x3f9a_1c22).unwrap());
    settings.url = format!("https://{SITE}");
    let hosts = Hosts::of(&settings, None).unwrap();
    let mut write = Write::new(
        host(),
        layout(dav),
        Puts::from_slice(puts).unwrap(),
        "Europe/Berlin",
        UnixSecs::new(1_800_000_000),
    );
    let mut out = Vec::new();
    let mut tries = 0;
    loop {
        match write.step() {
            Step::Send(request) => exchange(&mut write, &hosts, dav, &request),
            Step::Pushed(p) => out.push(Out::Pushed(p)),
            Step::Refused(r) => out.push(Out::Refused(r)),
            Step::Failed(class @ Class::TryAgain { .. }) => {
                out.push(Out::Failed(class));
                tries += 1;
                if tries >= P_CONN_TRIES {
                    break;
                }
            }
            Step::Failed(class) => out.push(Out::Failed(class)),
            Step::Done => break,
            Step::Items(_) => panic!("a write read items"),
        }
    }
    out
}

fn pushed(out: &[Out]) -> Vec<&Pushed> {
    out.iter()
        .filter_map(|o| match o {
            Out::Pushed(p) => Some(p),
            _ => None,
        })
        .collect()
}

fn task(title: &str, list: &str) -> RemoteFields {
    RemoteFields {
        list: Some(list.to_owned()),
        title: title.to_owned(),
        priority: Some(0),
        ..RemoteFields::default()
    }
}

fn berlin(date: &str, time: &str) -> When {
    When {
        date: CivilDate::parse(date).unwrap(),
        time: Some(Clock::parse(time).unwrap()),
        zone: Some("Europe/Berlin".to_owned()),
    }
}

fn create(key: &str, fields: RemoteFields) -> Put {
    Put::Create {
        key: key.to_owned(),
        fields,
    }
}

fn update(remote: &Pushed, fields: RemoteFields) -> Put {
    let link = remote.remote.as_ref().unwrap();
    Put::Update {
        id: link.id.clone(),
        version: Some(link.version.clone()),
        occ: link.occ.clone(),
        href: link.href.clone(),
        fields,
    }
}

#[test]
fn a_create_an_update_a_move_and_a_delete_reach_the_server_and_keep_what_it_added() {
    for put_etag in [true, false] {
        let mut dav = server();
        dav.set_put_etag(put_etag);
        let tasks = dav.coll_path("tasks");
        let work = dav.coll_path("work");
        let out = push(&mut dav, &[create(KEY, task("Milk", &tasks))]);
        let made = pushed(&out)[0].clone();
        let link = made.remote.clone().unwrap();
        let name = format!("{KEY}.ics");
        let stored = dav.object("tasks", &name).expect("the object is there");
        assert_eq!(link.version, stored.etag, "the link holds the server's tag");
        assert_eq!(
            link.href.as_deref(),
            Some(dav.object_path("tasks", &name).as_str())
        );

        // the other user adds what the device does not own
        let with_extras = stored
            .data
            .replace("END:VTODO", "X-OTHER:keep me\r\nEND:VTODO");
        let etag = dav.put("tasks", &name, &with_extras);
        let mut stale = made.clone();
        stale.remote.as_mut().unwrap().version = etag;
        let out = push(&mut dav, &[update(&stale, task("Oat milk", &tasks))]);
        let changed = pushed(&out)[0].clone();
        let data = &dav.object("tasks", &name).unwrap().data;
        assert!(data.contains("SUMMARY:Oat milk") && data.contains("X-OTHER:keep me"));

        let out = push(&mut dav, &[update(&changed, task("Oat milk", &work))]);
        let moved = pushed(&out)[0].clone();
        assert!(dav.names("tasks").is_empty(), "gone from the old list");
        let data = &dav.object("work", &name).expect("in the new list").data;
        assert!(data.contains(&format!("UID:{KEY}")) && data.contains("X-OTHER:keep me"));
        let link = moved.remote.as_ref().unwrap();
        assert_eq!(
            link.href.as_deref(),
            Some(dav.object_path("work", &name).as_str())
        );

        let out = push(
            &mut dav,
            &[Put::Delete {
                id: link.id.clone(),
                version: Some(link.version.clone()),
                occ: None,
                href: link.href.clone(),
            }],
        );
        assert!(pushed(&out)[0].remote.is_none());
        assert!(dav.names("work").is_empty());
    }
}

#[test]
fn an_event_goes_to_the_calendar_and_nothing_names_people() {
    let mut dav = server();
    let fields = RemoteFields {
        title: "Lunch".to_owned(),
        start: Some(berlin("2026-12-07", "12:00")),
        end: Some(berlin("2026-12-07", "13:00")),
        place: "Canteen".to_owned(),
        ..RemoteFields::default()
    };
    let out = push(&mut dav, &[create("n3f9a1c22e7", fields)]);
    assert_eq!(pushed(&out).len(), 1);
    let data = &dav.object("cal", "n3f9a1c22e7.ics").unwrap().data;
    assert!(
        data.contains("LOCATION:Canteen")
            && data.contains("DTEND;TZID=Europe/Berlin:20261207T130000")
    );
    for sent in dav.requests() {
        assert_eq!((sent.auth, sent.host.name()), (Auth::Basic, SITE));
        let body = sent.body_text();
        assert!(!body.contains("ATTENDEE") && !body.contains("ORGANIZER"));
    }
}

#[test]
fn a_cut_after_any_request_leaves_no_item_twice() {
    // the answer to the n-th request is lost; the next push repeats the same changes, as the device does until it is linked
    for cut in 0..4 {
        let mut dav = server();
        let tasks = dav.coll_path("tasks");
        let puts = [create(KEY, task("Milk", &tasks))];
        dav.script(
            Target::Any,
            (0..=cut).map(|n| if n == cut { Fault::Lost } else { Fault::Ok }),
        );
        let first = push(&mut dav, &puts);
        let out = if pushed(&first).is_empty() {
            push(&mut dav, &puts)
        } else {
            first
        };
        let made = pushed(&out);
        assert_eq!(made.len(), 1, "cut {cut}: {out:?}");
        assert_eq!(dav.names("tasks"), vec![format!("{KEY}.ics")], "cut {cut}");
        let tag = &made[0].remote.as_ref().unwrap().version;
        assert_eq!(
            *tag,
            dav.object("tasks", &format!("{KEY}.ics")).unwrap().etag
        );
    }
}

#[test]
fn a_cut_in_the_middle_of_a_move_is_finished_by_the_next_push() {
    for cut in 0..4 {
        let mut dav = server();
        let tasks = dav.coll_path("tasks");
        let work = dav.coll_path("work");
        let made = pushed(&push(&mut dav, &[create(KEY, task("Milk", &tasks))]))[0].clone();
        let go = [update(&made, task("Milk", &work))];
        dav.script(
            Target::Any,
            (0..=cut).map(|n| if n == cut { Fault::Lost } else { Fault::Ok }),
        );
        let first = push(&mut dav, &go);
        if pushed(&first).is_empty() {
            let out = push(&mut dav, &[update(&made, task("Milk", &work))]);
            assert_eq!(pushed(&out).len(), 1, "cut {cut}: {out:?}");
        }
        assert_eq!(dav.names("work"), vec![format!("{KEY}.ics")], "cut {cut}");
        assert!(dav.names("tasks").is_empty(), "cut {cut}");
    }
}

#[test]
fn an_occurrence_is_an_override_or_an_exdate_and_the_series_stays() {
    let mut dav = server();
    let series = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//EN\r\nBEGIN:VEVENT\r\nUID:weekly\r\nDTSTAMP:20260101T000000Z\r\nDTSTART;TZID=Europe/Berlin:20261207T100000\r\nDTEND;TZID=Europe/Berlin:20261207T110000\r\nRRULE:FREQ=WEEKLY;COUNT=6\r\nSUMMARY:Standup\r\nATTENDEE:mailto:boss@example.test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let etag = dav.put("cal", "weekly.ics", series);
    let href = dav.object_path("cal", "weekly.ics");
    let link = |occ: &str| Pushed {
        key: "weekly".to_owned(),
        remote: Some(nota_core::connect::conv::RemoteRef {
            id: "weekly".to_owned(),
            version: etag.clone(),
            href: Some(href.clone()),
            occ: Some(occ.to_owned()),
        }),
        occ: Some(occ.to_owned()),
    };
    let fields = RemoteFields {
        title: "Standup long".to_owned(),
        start: Some(berlin("2026-12-14", "10:00")),
        end: Some(berlin("2026-12-14", "10:45")),
        ..RemoteFields::default()
    };
    let out = push(&mut dav, &[update(&link("20261214T100000"), fields)]);
    assert_eq!(pushed(&out)[0].occ.as_deref(), Some("20261214T100000"));
    let data = dav.object("cal", "weekly.ics").unwrap().data.clone();
    assert_eq!(data.matches("BEGIN:VEVENT").count(), 2);
    assert!(data.contains("RECURRENCE-ID;TZID=Europe/Berlin:20261214T100000"));
    assert!(data.contains("RRULE:FREQ=WEEKLY;COUNT=6") && data.contains("ATTENDEE:mailto:boss"));

    let now = pushed(&out)[0].remote.as_ref().unwrap().version.clone();
    let out = push(
        &mut dav,
        &[Put::Delete {
            id: "weekly".to_owned(),
            version: Some(now),
            occ: Some("20261221T100000".to_owned()),
            href: Some(href.clone()),
        }],
    );
    assert!(pushed(&out)[0].remote.is_none());
    let data = &dav.object("cal", "weekly.ics").unwrap().data;
    assert!(data.contains("EXDATE;TZID=Europe/Berlin:20261221T100000"));
    assert_eq!(data.matches("RRULE:FREQ=WEEKLY").count(), 1);
}

#[test]
fn a_list_is_made_named_and_renamed_where_the_server_allows_it() {
    let mut dav = server();
    let make = |key: &str, name: &str| Put::MakeList {
        key: key.to_owned(),
        name: name.to_owned(),
    };
    let out = push(&mut dav, &[make("n3f9a1c22p3", "Groceries")]);
    let id = pushed(&out)[0].remote.as_ref().unwrap().id.clone();
    assert!(dav.has_collection("n3f9a1c22p3"));
    let rename = Put::RenameList {
        id,
        name: "Shopping".to_owned(),
    };
    let out = push(&mut dav, &[rename]);
    assert_eq!(pushed(&out).len(), 1, "{out:?}");

    dav.set_extended_mkcol(false);
    let out = push(&mut dav, &[make("n3f9a1c22p4", "Garden")]);
    assert!(
        matches!(&out[0], Out::Refused(r) if r.reason == Reason::Rejected),
        "{out:?}"
    );
    assert!(!dav.has_collection("n3f9a1c22p4"));
}

#[test]
fn a_read_only_collection_is_a_permission_problem_and_a_taken_name_is_a_conflict() {
    let mut dav = server();
    let tasks = dav.coll_path("tasks");
    dav.set_read_only("tasks", true);
    let out = push(&mut dav, &[create(KEY, task("Milk", &tasks))]);
    assert!(
        matches!(out[0], Out::Failed(Class::Problem(Problem::Permission))),
        "{out:?}"
    );

    dav.set_read_only("tasks", false);
    dav.put("tasks", "other.ics", &sample_todo(KEY, "someone else's"));
    let out = push(&mut dav, &[create(KEY, task("Milk", &tasks))]);
    assert!(
        matches!(&out[0], Out::Refused(r) if r.reason == Reason::Conflict),
        "{out:?}"
    );

    assert_eq!(dav.of(Verb::Put).len(), 2);
}

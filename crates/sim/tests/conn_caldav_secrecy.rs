// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! What leaves the device for a CalDAV server: a device with both rows connected, the outlet and the transcription on, and
//! **marked words in every place the device holds that is not an item** (a memo's title, its summary, its transcript, an event's
//! people, an undated event, the transcription key, the outlet's token, the Wi-Fi password) runs sessions that create, change,
//! move and delete; then every request `FakeDav` kept is checked: the host (only the user's server), the credential kind
//! (Basic), the address (under the calendar home), the verb, the headers, the XML words of the reports, and in every object
//! written only the properties §6.9 lists. Nothing is sent while a row is off.

mod common;

use common::conn::{device_zoned, session, SYNCED};
use common::dav::{
    again, cal_state, dav, dav_mut, edit_task, host, page_delete_task, server, task_state, SITE,
};
use common::org::{
    event_op, memo_op, project_op, reminded, reminder_minutes_before, task_in_op, task_op,
};
use common::outlet::TOKEN;
use common::KEY;
use nota_core::agenda::journal::{Op, TagRow};
use nota_core::connect::conv::{Auth, HeaderName, Verb};
use nota_core::connect::{Kind, Slot};
use nota_sim::connect::{sample_event, sample_todo, FakeDav};
use nota_sim::{ms, World};

const SPOKEN: &str = "SPOKENMARK-71c2";
const MEMO_TITLE: &str = "MEMOTITLE-5a0d";
const SUMMARY: &str = "SUMMARYMARK-b9e4";
const PEOPLE: &str = "PEOPLEMARK-33fa";
const UNDATED: &str = "UNDATEDMARK-4f19";
const WIFI: &str = "12345678";

/// What must be in no request.
fn forbidden() -> Vec<&'static str> {
    vec![
        SPOKEN, MEMO_TITLE, SUMMARY, PEOPLE, UNDATED, KEY, TOKEN, WIFI,
    ]
}

/// The properties an object written to the server may hold: §6.9's fields and the frame of the format.
const OBJECT: [&str; 26] = [
    "BEGIN",
    "END",
    "VERSION",
    "PRODID",
    "CALSCALE",
    "UID",
    "DTSTAMP",
    "LAST-MODIFIED",
    "SEQUENCE",
    "DTSTART",
    "DTEND",
    "DUE",
    "RECURRENCE-ID",
    "EXDATE",
    "RRULE",
    "SUMMARY",
    "DESCRIPTION",
    "LOCATION",
    "PRIORITY",
    "CATEGORIES",
    "STATUS",
    "COMPLETED",
    "ACTION",
    "TRIGGER",
    "X-NOTA",
    "PERCENT-COMPLETE",
];

/// The XML a request may be made of.
const ROOTS: [&str; 6] = [
    "sync-collection",
    "calendar-multiget",
    "calendar-query",
    "mkcol",
    "propertyupdate",
    "propfind",
];

fn commit_memo() -> Op {
    let Op::Commit { mut memo, outcome } = memo_op(9, &[(9, "Task from the memo")], &[]) else {
        unreachable!("a commit");
    };
    memo.title = MEMO_TITLE.to_owned();
    memo.summary = vec![SUMMARY.to_owned()];
    Op::Commit { memo, outcome }
}

fn world() -> World {
    let mut server = server();
    server.put("tasks", "rent.ics", &sample_todo("rent", "Pay rent"));
    server.put(
        "cal",
        "dentist.ics",
        &sample_event("dentist", "Dentist", "20251008T080000Z"),
    );
    let (cal, tasks) = (cal_state(&server, None), task_state(&server, None, true));
    let Op::EventSet { event: mut lunch } = event_op(1, "Lunch", "2025-10-09", "12:00", 60) else {
        unreachable!("an event op");
    };
    lunch.people = vec![PEOPLE.to_owned()];
    lunch.place = "Canteen".to_owned();
    lunch.notes = "Bring the plan".to_owned();
    let Op::EventSet { event: mut undated } = event_op(2, UNDATED, "2025-10-09", "12:00", 60)
    else {
        unreachable!("an event op");
    };
    undated.start_date = None;
    undated.start_time = None;
    undated.zone = None;
    undated.end = nota_core::agenda::journal::EndRow::Point;
    let tag = Op::TagSet {
        tag: TagRow {
            id: 1,
            title: "errands".to_owned(),
            changed: SYNCED,
        },
    };
    let Op::TaskSet { task: mut milk } = reminded(
        task_op(1, "Buy milk", Some(("2025-10-10", Some("14:30")))),
        vec![reminder_minutes_before(15)],
    ) else {
        unreachable!("a task op");
    };
    milk.body.labels = vec![1];
    milk.body.priority = 4;
    let mut ops = common::dav::project_ops(&server);
    ops.extend([
        commit_memo(),
        tag,
        Op::EventSet { event: lunch },
        Op::EventSet { event: undated },
        Op::TaskSet { task: milk },
        task_in_op(2, "Report", 2),
        project_op(3, "Garden"),
        task_in_op(3, "Plant tulips", 3),
    ]);
    let rows = [
        Some((Kind::CalDav, Some(cal))),
        Some((Kind::CalDav, Some(tasks))),
    ];
    let mut world = device_zoned(ops, rows, true, "Europe/Berlin", &|_, settings| {
        settings.url = format!("https://{SITE}/");
    });
    world.dav = Some(server);
    world
}

fn names_of(body: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in body.split("\r\n") {
        match (raw.strip_prefix(' '), lines.last_mut()) {
            (Some(more), Some(last)) => last.push_str(more),
            _ => lines.push(raw.to_owned()),
        }
    }
    lines
        .iter()
        .filter(|l| !l.is_empty())
        .map(|l| {
            l.split([':', ';'])
                .next()
                .unwrap_or_default()
                .to_ascii_uppercase()
        })
        .collect()
}

fn root_of(body: &str) -> String {
    let start = body.find("?>").map_or(0, |i| i + 2);
    let tag = body[start..].trim_start().trim_start_matches('<');
    let name: String = tag
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != '>')
        .collect();
    name.rsplit(':').next().unwrap_or_default().to_owned()
}

/// Everything the server was sent, checked.
fn sweep(dav: &FakeDav) -> usize {
    let home = dav.layout().home.clone();
    let mut objects = 0;
    for sent in dav.requests() {
        let at = format!("{:?} {}", sent.verb, sent.path);
        assert_eq!(sent.host.name(), SITE, "{at}: only the user's server");
        assert_eq!(sent.host, host(), "{at}");
        assert_eq!(
            sent.auth,
            Auth::Basic,
            "{at}: a sign-in with the app password and nothing else"
        );
        assert!(
            sent.decoded_path().starts_with(&home),
            "{at}: under the calendar home"
        );
        assert!(
            matches!(
                sent.verb,
                Verb::Report
                    | Verb::Get
                    | Verb::Put
                    | Verb::Delete
                    | Verb::Mkcol
                    | Verb::Proppatch
                    | Verb::Propfind
            ),
            "{at}"
        );
        for (name, value) in &sent.headers {
            assert!(
                matches!(
                    name,
                    HeaderName::ContentType
                        | HeaderName::Depth
                        | HeaderName::IfMatch
                        | HeaderName::IfNoneMatch
                ),
                "{at}: header {}",
                name.name()
            );
            for word in forbidden() {
                assert!(!value.contains(word), "{at}: {word} in a header");
            }
        }
        for word in forbidden() {
            assert!(!sent.path.contains(word), "{at}: {word} in the address");
        }
        let body = sent.body_text();
        for word in forbidden() {
            assert!(!body.contains(word), "{at}: {word} in the body");
        }
        if sent.verb == Verb::Put {
            objects += 1;
            for name in names_of(&body) {
                assert!(
                    OBJECT.contains(&name.as_str()),
                    "{at}: property {name} is not one the plan sends:\n{body}"
                );
            }
            assert!(
                !body.contains("ATTENDEE") && !body.contains("ORGANIZER"),
                "{at}"
            );
        } else if !body.is_empty() {
            assert!(
                ROOTS.contains(&root_of(&body).as_str()),
                "{at}: {}",
                root_of(&body)
            );
        }
    }
    objects
}

fn busy_world() -> World {
    let mut world = world();
    world.service.script(
        common::id(3),
        [nota_sim::service::Reply::Text(format!(
            "{SPOKEN} call the dentist"
        ))],
    );
    session(&mut world);
    // the device changes, moves and deletes; the other user changes too
    edit_task(&mut world, "Buy milk", |row| {
        row.body.title = "Buy oat milk".to_owned();
        row.body.project_id = 2;
    });
    page_delete_task(&mut world, "Report");
    let name = dav(&world).names("tasks").remove(0);
    let data = dav(&world).object("tasks", &name).unwrap().data.clone();
    let data = data.replace("Pay rent", "Pay the rent");
    dav_mut(&mut world).put("tasks", &name, &data);
    again(&mut world);
    again(&mut world);
    world
}

#[test]
fn every_request_goes_to_the_users_server_and_carries_only_the_fields_of_the_plan() {
    let world = busy_world();
    let dav = dav(&world);
    assert!(
        dav.requests().len() > 15,
        "{} requests",
        dav.requests().len()
    );
    let objects = sweep(dav);
    assert!(
        objects >= 4,
        "{objects} objects written: the sweep saw the fields"
    );
    // the control: what is meant to go is there
    let all: String = dav.requests().iter().map(|r| r.body_text()).collect();
    for sent in [
        "Buy oat milk",
        "Lunch",
        "Canteen",
        "Bring the plan",
        "PRIORITY:2",
        "CATEGORIES:errands",
        "X-NOTA",
    ] {
        assert!(all.contains(sent), "{sent} was sent");
    }
    assert!(!dav.of(Verb::Delete).is_empty(), "a delete was swept");
    assert!(!dav.of(Verb::Mkcol).is_empty(), "and a list that was made");
    assert!(
        world.app.conn_state(Slot::Task).unwrap().problem.is_none()
            && world.app.conn_state(Slot::Cal).unwrap().problem.is_none()
    );
}

#[test]
fn nothing_goes_while_a_row_is_off_and_a_row_off_does_not_stop_the_other() {
    let mut world = world();
    session(&mut world);
    let before = dav(&world).requests().len();
    assert!(before > 0);
    world.set_connection(Slot::Cal, None);
    world.run_for(ms(2_000));
    let cal = dav(&world).coll_path("cal");
    again(&mut world);
    let after: Vec<_> = dav(&world).requests()[before..].to_vec();
    assert!(
        after.iter().all(|r| !r.decoded_path().starts_with(&cal)),
        "no request for the calendar once its row is off"
    );
    world.set_connection(Slot::Task, None);
    world.run_for(ms(2_000));
    let all = dav(&world).requests().len();
    again(&mut world);
    assert_eq!(
        dav(&world).requests().len(),
        all,
        "and none at all once both are off"
    );
    sweep(dav(&world));
}

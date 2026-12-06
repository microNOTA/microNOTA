// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! What leaves the device for Google: a device with both rows connected and **marked words in every place the device holds that
//! is not an item** (a memo's title and summary, an event's people, an undated event, the transcription key, the Wi-Fi password,
//! the client secret) runs sessions that create, change, move and delete; then every request `FakeGoogle` kept is checked: the
//! host (only Google's three), the credential kind (a bearer token for the APIs, none for the sign-in host), the address and its
//! query (no `key`, no `access_token`, no token or secret anywhere in it), the verb, the headers, and in every JSON body only
//! the fields the plan lists. The refresh token and the client secret leave only in the sign-in host's form. Nothing is sent to
//! Google while a row is off.

mod common;

use std::collections::BTreeSet;

use common::google::*;
use common::org::{
    event_op, memo_op, project_op, reminded, reminder_minutes_before, task_in_op, task_op,
};
use common::KEY;
use nota_core::agenda::journal::Op;
use nota_core::connect::conv::{Auth, HeaderName, Verb};
use nota_core::connect::{First, Slot};
use nota_sim::connect::google::{Route, API_HOST, TASKS_HOST, TOKEN_HOST};
use nota_sim::World;

const MEMO_TITLE: &str = "MEMOTITLE-5a0d";
const SUMMARY: &str = "SUMMARYMARK-b9e4";
const PEOPLE: &str = "PEOPLEMARK-33fa";
const UNDATED: &str = "UNDATEDMARK-4f19";
const WIFI: &str = "12345678";

/// What must be in no request.
fn forbidden() -> Vec<&'static str> {
    vec![MEMO_TITLE, SUMMARY, PEOPLE, UNDATED, KEY, WIFI]
}

/// The fields an event's body may hold.
const EVENT: [&str; 7] = [
    "summary",
    "description",
    "location",
    "start",
    "end",
    "reminders",
    "id",
];
/// The fields a task's body and a list's body may hold.
const TASK: [&str; 6] = ["title", "notes", "due", "status", "completed", "id"];
/// The fields of the sign-in host's form bodies.
const FORM: [&str; 8] = [
    "client_id",
    "client_secret",
    "grant_type",
    "refresh_token",
    "code",
    "redirect_uri",
    "code_verifier",
    "token",
];
/// The query names a request to the APIs may hold.
const QUERY: [&str; 15] = [
    "singleEvents",
    "maxResults",
    "timeMin",
    "timeMax",
    "updatedMin",
    "showDeleted",
    "showCompleted",
    "showHidden",
    "pageToken",
    "fields",
    "minAccessRole",
    "orderBy",
    "sendUpdates",
    "syncToken",
    "timeZone",
];
/// The client secret of the sign-in the sweep runs with.
const CLIENT_SECRET: &str = "CLIENTSECRET-7c21";

fn commit_memo() -> Op {
    let Op::Commit { mut memo, outcome } = memo_op(9, &[(9, "Task from the memo")], &[]) else {
        unreachable!("a commit");
    };
    memo.title = MEMO_TITLE.to_owned();
    memo.summary = vec![SUMMARY.to_owned()];
    Op::Commit { memo, outcome }
}

fn busy_world() -> World {
    let Op::EventSet { event: mut lunch } = event_op(1, "Lunch", "2025-10-09", "12:00", 60) else {
        unreachable!("an event op");
    };
    lunch.people = vec![PEOPLE.to_owned()];
    lunch.place = "Canteen".to_owned();
    lunch.notes = "Bring the plan".to_owned();
    lunch.zone = Some("Europe/Berlin".to_owned());
    let Op::EventSet { event: mut undated } = event_op(2, UNDATED, "2025-10-09", "12:00", 60)
    else {
        unreachable!("an event op");
    };
    undated.start_date = None;
    undated.start_time = None;
    undated.zone = None;
    undated.end = nota_core::agenda::journal::EndRow::Point;
    let Op::TaskSet { task: mut milk } = reminded(
        task_op(1, "Buy milk", Some(("2025-10-10", Some("14:30")))),
        vec![reminder_minutes_before(15)],
    ) else {
        unreachable!("a task op");
    };
    milk.body.priority = 4;
    let ops = vec![
        commit_memo(),
        Op::EventSet { event: lunch },
        Op::EventSet { event: undated },
        Op::TaskSet { task: milk },
        project_op(3, "Garden"),
        task_in_op(3, "Plant tulips", 3),
        task_op(4, "Report", None),
    ];
    let (mut world, _, _) = signed_with_secret(
        "Europe/Berlin",
        ops,
        |google, cal, list| {
            google.add_event(
                cal,
                nota_sim::connect::google::Event::new(
                    "Dentist",
                    common::org::MONDAY + 86_400,
                    common::org::MONDAY + 90_000,
                ),
            );
            google.add_task(list, nota_sim::connect::google::Task::new("Pay rent"));
        },
        First::Send,
        4_242,
        Some(CLIENT_SECRET),
    );
    page(&mut world);
    common::dav::edit_task(&mut world, "Buy milk", |row| {
        row.body.title = "Buy oat milk".to_owned();
    });
    common::dav::page_delete_task(&mut world, "Report");
    common::dav::edit_event(&mut world, "Lunch", "2025-10-09", |row| {
        row.place = "Garden".to_owned();
    });
    sync_long(&mut world);
    sync_long(&mut world);
    world
}

fn keys_of(value: &serde_json::Value) -> BTreeSet<String> {
    value
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default()
}

#[test]
fn every_request_goes_to_google_and_carries_only_the_fields_of_the_plan() {
    let mut world = busy_world();
    let refresh = google_of(&world)
        .refresh_token()
        .expect("a refresh token")
        .to_owned();
    let access = google_of(&world)
        .access_token()
        .expect("an access token")
        .to_owned();
    // a Disconnect takes the sign-in back: one more request to the sign-in host
    for slot in [Slot::Task, Slot::Cal] {
        let reply = ask(
            &mut world,
            |ticket| nota_core::web::WebEvent::Conn {
                ticket,
                slot,
                ask: nota_core::web::ConnAsk::Disconnect,
            },
            30_000,
        );
        assert_eq!(reply, Some(nota_core::web::WebReply::Saved));
    }
    let google = google_of(&world);
    assert!(
        google.requests().len() > 12,
        "{} requests",
        google.requests().len()
    );
    let (mut events, mut tasks, mut with_secret) = (0, 0, 0);
    for sent in google.requests() {
        let at = format!("{:?} {}", sent.verb, sent.path);
        let name = sent.host.name();
        let on_api = name == API_HOST || name == TASKS_HOST;
        assert!(
            on_api || name == TOKEN_HOST,
            "{at}: only Google's hosts, not {name}"
        );
        assert_eq!(
            sent.auth,
            if on_api { Auth::Bearer } else { Auth::None },
            "{at}"
        );
        for (header, value) in &sent.headers {
            assert!(
                matches!(
                    header,
                    HeaderName::Accept | HeaderName::ContentType | HeaderName::IfMatch
                ),
                "{at}: header {}",
                header.name()
            );
            for word in forbidden() {
                assert!(!value.contains(word), "{at}: {word} in a header");
            }
        }
        let body = sent.body_text();
        for word in forbidden() {
            assert!(!sent.path.contains(word), "{at}: {word} in the address");
            assert!(!body.contains(word), "{at}: {word} in the body");
        }
        if !on_api {
            assert_eq!(sent.verb, Verb::Post, "{at}");
            assert!(sent.query().is_empty(), "{at}: nothing in the address");
            for (field, _) in sent.form() {
                assert!(FORM.contains(&field.as_str()), "{at}: form field {field}");
            }
            if sent.form_get("client_secret").as_deref() == Some(CLIENT_SECRET) {
                with_secret += 1;
            }
            assert!(
                !body.contains(&access),
                "{at}: the access token is never sent to the sign-in host"
            );
            continue;
        }
        // the APIs: no token or secret anywhere but the bearer header (which the record does not keep)
        for word in [&refresh, &access] {
            assert!(
                !sent.path.contains(word.as_str()),
                "{at}: a token in the address"
            );
            assert!(!body.contains(word.as_str()), "{at}: a token in the body");
        }
        assert!(
            !sent.path.contains(CLIENT_SECRET) && !body.contains(CLIENT_SECRET),
            "{at}"
        );
        for (field, _) in sent.query() {
            assert!(
                QUERY.contains(&field.as_str()),
                "{at}: query name {field} (never `key` or `access_token`)"
            );
        }
        let Some(json) = sent.json() else { continue };
        match sent.route {
            Route::Events | Route::Event => {
                events += 1;
                for key in keys_of(&json) {
                    assert!(EVENT.contains(&key.as_str()), "{at}: event field {key}");
                }
                assert!(
                    json.get("attendees").is_none(),
                    "{at}: no invitation is sent"
                );
            }
            Route::Tasks | Route::Task | Route::TaskLists | Route::TaskList => {
                tasks += 1;
                for key in keys_of(&json) {
                    assert!(TASK.contains(&key.as_str()), "{at}: task field {key}");
                }
            }
            _ => {}
        }
        assert!(
            matches!(
                sent.verb,
                Verb::Get | Verb::Post | Verb::Patch | Verb::Delete
            ),
            "{at}"
        );
    }
    assert!(
        events >= 2 && tasks >= 4,
        "{events} event and {tasks} task bodies: the sweep saw the fields"
    );
    assert!(
        with_secret >= 2,
        "the client secret goes to the token calls ({with_secret})"
    );
    assert_eq!(
        google.of(Route::Revoke).len(),
        1,
        "the disconnect took the sign-in back"
    );
    // the control: what is meant to go is there
    let all: String = google.requests().iter().map(|r| r.body_text()).collect();
    for sent in [
        "Buy oat milk",
        "Lunch",
        "Canteen",
        "Garden",
        "Bring the plan",
        "Plant tulips",
    ] {
        assert!(all.contains(sent), "{sent} was sent");
    }
    assert!(
        google.requests().iter().any(|r| r.verb == Verb::Delete),
        "a delete was swept"
    );
    assert!(
        !google.of(Route::TaskLists).is_empty(),
        "and a list that was made"
    );
}

#[test]
fn nothing_goes_while_a_row_is_off_and_a_row_off_does_not_stop_the_other() {
    let (mut world, cal, _) = signed(
        [
            task_op(1, "Buy milk", None),
            event_op(1, "Lunch", "2025-10-09", "12:00", 60),
        ],
        |_, _, _| {},
        First::Send,
    );
    page(&mut world);
    world.set_connection(Slot::Cal, None);
    world.run_for(nota_sim::ms(2_000));
    google_mut(&mut world).forget_requests();
    common::dav::edit_event(&mut world, "Lunch", "2025-10-09", |row| {
        row.place = "Canteen".to_owned();
    });
    common::dav::edit_task(&mut world, "Buy milk", |row| {
        row.body.title = "Buy oat milk".to_owned();
    });
    sync_long(&mut world);
    let google = google_of(&world);
    assert!(
        google
            .api_requests()
            .iter()
            .all(|r| !r.decoded_path().contains(&cal)),
        "no request for the calendar once its row is off"
    );
    assert!(
        !google.of(Route::Task).is_empty(),
        "the other row carried on"
    );
}

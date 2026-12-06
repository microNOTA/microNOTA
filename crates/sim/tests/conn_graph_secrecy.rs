// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! What leaves the device for Microsoft: a device with both rows connected and **marked words in every place the device holds
//! that is not an item** (a memo's title and summary, an event's people, an undated event, the transcription key, the Wi-Fi
//! password) runs sessions that create, change, move and delete; then every request `FakeGraph` kept is checked: the host (only
//! Microsoft's two), the credential kind (a bearer token for Graph, none for the sign-in host), the address, the verb, the
//! headers, and in every JSON body only the fields the connector may send. Nothing is sent to Microsoft while a row is off.

mod common;

use std::collections::BTreeSet;

use common::graph::*;
use common::org::{
    event_op, memo_op, project_op, reminded, reminder_minutes_before, task_in_op, task_op,
};
use common::KEY;
use nota_core::agenda::journal::Op;
use nota_core::connect::conv::{Auth, HeaderName, Verb};
use nota_core::connect::{First, Slot};
use nota_sim::connect::graph::{GRAPH_HOST, LOGIN_HOST};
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
const EVENT: [&str; 10] = [
    "subject",
    "body",
    "start",
    "end",
    "isAllDay",
    "location",
    "isReminderOn",
    "reminderMinutesBeforeStart",
    "transactionId",
    "recurrence",
];

/// The fields a task's body, a list's body and a linked resource may hold.
const TASK: [&str; 11] = [
    "title",
    "body",
    "importance",
    "status",
    "categories",
    "dueDateTime",
    "isReminderOn",
    "reminderDateTime",
    "completedDateTime",
    "linkedResources",
    "displayName",
];
const LINKED: [&str; 4] = ["externalId", "applicationName", "displayName", "webUrl"];

/// The fields of the sign-in host's form bodies.
const FORM: [&str; 7] = [
    "client_id",
    "grant_type",
    "refresh_token",
    "code",
    "redirect_uri",
    "code_verifier",
    "scope",
];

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
    let (mut world, cal, list) = signed_in(
        "Europe/Berlin",
        ops,
        |graph, cal, list| {
            graph.add_event(
                cal,
                nota_sim::connect::graph::Event::new(
                    "Dentist",
                    common::org::MONDAY + 86_400,
                    common::org::MONDAY + 90_000,
                ),
            );
            graph.add_task(list, nota_sim::connect::graph::Task::new("Pay rent"));
        },
        First::Send,
    );
    let _ = (cal, list);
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
fn every_request_goes_to_microsoft_and_carries_only_the_fields_of_the_plan() {
    let world = busy_world();
    let graph = graph_of(&world);
    assert!(
        graph.requests().len() > 12,
        "{} requests",
        graph.requests().len()
    );
    let (mut events, mut tasks) = (0, 0);
    for sent in graph.requests() {
        let at = format!("{:?} {}", sent.verb, sent.path);
        let on_graph = sent.host.name() == GRAPH_HOST;
        assert!(
            on_graph || sent.host.name() == LOGIN_HOST,
            "{at}: only Microsoft's hosts"
        );
        assert_eq!(
            sent.auth,
            if on_graph { Auth::Bearer } else { Auth::None },
            "{at}"
        );
        for (name, value) in &sent.headers {
            assert!(
                matches!(
                    name,
                    HeaderName::Accept
                        | HeaderName::ContentType
                        | HeaderName::IfMatch
                        | HeaderName::Prefer
                ),
                "{at}: header {}",
                name.name()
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
        if !on_graph {
            for (name, _) in sent.form() {
                assert!(FORM.contains(&name.as_str()), "{at}: form field {name}");
            }
            continue;
        }
        let Some(json) = sent.json() else { continue };
        match sent.route {
            nota_sim::connect::graph::Route::Events | nota_sim::connect::graph::Route::Event => {
                events += 1;
                for key in keys_of(&json) {
                    assert!(EVENT.contains(&key.as_str()), "{at}: event field {key}");
                }
                assert!(
                    json.get("attendees").is_none(),
                    "{at}: no invitation is sent"
                );
            }
            nota_sim::connect::graph::Route::Tasks
            | nota_sim::connect::graph::Route::Task
            | nota_sim::connect::graph::Route::Lists
            | nota_sim::connect::graph::Route::List => {
                tasks += 1;
                for key in keys_of(&json) {
                    assert!(TASK.contains(&key.as_str()), "{at}: task field {key}");
                }
                for linked in json["linkedResources"].as_array().into_iter().flatten() {
                    for key in keys_of(linked) {
                        assert!(LINKED.contains(&key.as_str()), "{at}: linked field {key}");
                    }
                }
            }
            nota_sim::connect::graph::Route::Linked => {
                for key in keys_of(&json) {
                    assert!(LINKED.contains(&key.as_str()), "{at}: linked field {key}");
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
    // the control: what is meant to go is there
    let all: String = graph.requests().iter().map(|r| r.body_text()).collect();
    for sent in [
        "Buy oat milk",
        "Lunch",
        "Canteen",
        "Garden",
        "Bring the plan",
        "Plant tulips",
        "Garden",
    ] {
        assert!(all.contains(sent), "{sent} was sent");
    }
    assert!(
        graph.requests().iter().any(|r| r.verb == Verb::Delete),
        "a delete was swept"
    );
    assert!(
        !graph.of(nota_sim::connect::graph::Route::Lists).is_empty(),
        "and a list that was made"
    );
    for slot in Slot::ALL {
        assert!(world.app.conn_state(slot).unwrap().problem.is_none());
    }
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
    graph_mut(&mut world).forget_requests();
    common::dav::edit_event(&mut world, "Lunch", "2025-10-09", |row| {
        row.place = "Canteen".to_owned();
    });
    common::dav::edit_task(&mut world, "Buy milk", |row| {
        row.body.title = "Buy oat milk".to_owned();
    });
    sync_long(&mut world);
    let graph = graph_of(&world);
    assert!(
        graph
            .api_requests()
            .iter()
            .all(|r| !r.decoded_path().contains(&cal)),
        "no request for the calendar once its row is off"
    );
    assert!(
        !graph.of(nota_sim::connect::graph::Route::Task).is_empty(),
        "the other row carried on"
    );
}

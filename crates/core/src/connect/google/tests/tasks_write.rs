// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Tasks row's writes: a create that Google gives no id for, a change with the linked etag, a delete, a move between lists
//! and the lists themselves, and what the answers say.

use serde_json::json;

use super::*;
use crate::connect::conv::{Pushed, RemoteFields, RemoteRef, When};
use crate::connect::google::tasks::Write;
use crate::connect::phase::{Put, Puts};
use crate::connect::{Problem, Reason};

const KEY: &str = "n3f9a1c22et12";
const ID: &str = "MTIzNDU2Nzg5MDEyMzQ1Njc4OTA";
const ETAG: &str = "\"LTE4OTk5MDQ3NTI\"";
const LIST: &str = "MDEyMzQ1";
const OTHER: &str = "UHJvamVjdFg";
const TASKS: &str = "/tasks/v1/lists/MDEyMzQ1/tasks";

fn fields(title: &str) -> RemoteFields {
    RemoteFields {
        list: Some(LIST.to_owned()),
        title: title.to_owned(),
        notes: "Bring the card".to_owned(),
        due: Some(When {
            date: CivilDate::new(2026, 11, 24).unwrap(),
            time: crate::date::Clock::new(18, 30),
            zone: Some("Europe/Berlin".to_owned()),
        }),
        priority: Some(4),
        tags: vec!["home".to_owned()],
        ..RemoteFields::default()
    }
}

fn create(title: &str) -> Put {
    Put::Create {
        key: KEY.to_owned(),
        fields: fields(title),
    }
}

fn update(version: Option<&str>, href: Option<&str>, fields: RemoteFields) -> Put {
    Put::Update {
        id: ID.to_owned(),
        version: version.map(str::to_owned),
        occ: None,
        href: href.map(str::to_owned),
        fields,
    }
}

fn delete(version: Option<&str>, href: Option<&str>) -> Put {
    Put::Delete {
        id: ID.to_owned(),
        version: version.map(str::to_owned),
        occ: None,
        href: href.map(str::to_owned),
    }
}

#[derive(Debug, PartialEq)]
enum Out {
    Pushed(Pushed),
    Refused(String, Reason),
    Failed(Class),
}

fn run(puts: &[Put], net: &mut Google) -> Vec<Out> {
    let mut packed = Puts::new();
    for put in puts {
        packed.push(put).unwrap();
    }
    let mut write = Write::new(Api::tasks().unwrap(), packed);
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
    fixture(200, include_str!("fixtures/task_created.json"))
}

fn task_link(id: &str, version: &str, list: &str) -> Option<RemoteRef> {
    let mut link = RemoteRef::new(id, version);
    link.href = Some(list.to_owned());
    Some(link)
}

fn pushed(key: &str, remote: Option<RemoteRef>) -> Out {
    Out::Pushed(Pushed {
        key: key.to_owned(),
        remote,
        occ: None,
    })
}

fn posts(net: &Google) -> usize {
    net.sent.iter().filter(|s| s.verb == Verb::Post).count()
}

#[test]
fn a_create_is_a_post_into_the_list_with_no_id_of_ours_and_is_linked_by_the_answer() {
    let mut net = Google::new().on(Verb::Post, "/tasks", created());
    let out = run(&[create("Call Anna")], &mut net);
    assert_eq!(
        out,
        [pushed(
            KEY,
            task_link("bmV3VGFza0lkMDAwMDAwMQ", "\"LTc0MTY4NzIwMQ\"", LIST)
        )]
    );
    let sent = &net.sent[0];
    assert_eq!(sent.path, format!("{TASKS}?fields=id,etag"));
    assert_eq!(sent.auth, Auth::Bearer);
    assert_eq!(sent.if_match, None);
    let body = sent.json();
    assert_eq!(body["title"], "Call Anna");
    assert_eq!(body["notes"], "Bring the card");
    assert_eq!(body["status"], "needsAction");
    assert!(body.get("id").is_none(), "Google takes no id of ours");
    // the due is the date at midnight UTC: the device's time of day does not go
    assert_eq!(body["due"], "2026-11-24T00:00:00.000Z");
    // no priority, tags or reminders exist there
    let mut names: Vec<_> = body.as_object().unwrap().keys().cloned().collect();
    names.sort();
    assert_eq!(names, ["due", "notes", "status", "title"]);
}

#[test]
fn a_done_task_is_created_completed_with_the_time_it_was_done() {
    let mut done = fields("Pay rent");
    done.done = true;
    done.done_at = Some(UnixSecs::new(NOW - 60));
    let mut net = Google::new().on(Verb::Post, "/tasks", created());
    run(
        &[Put::Create {
            key: KEY.to_owned(),
            fields: done,
        }],
        &mut net,
    );
    let body = net.sent[0].json();
    assert_eq!(body["status"], "completed");
    assert_eq!(body["completed"], "2026-11-19T11:59:00Z");
}

#[test]
fn a_create_into_no_list_or_too_long_is_refused_without_a_request() {
    let mut net = Google::new();
    let mut nowhere = fields("T");
    nowhere.list = None;
    let long = fields(&"x".repeat(2000));
    let out = run(
        &[
            Put::Create {
                key: "a".to_owned(),
                fields: nowhere,
            },
            Put::Create {
                key: "b".to_owned(),
                fields: long,
            },
        ],
        &mut net,
    );
    assert_eq!(
        out,
        [
            Out::Refused("a".to_owned(), Reason::Rejected),
            Out::Refused("b".to_owned(), Reason::TooLong)
        ]
    );
    assert!(net.sent.is_empty());
}

#[test]
fn a_create_that_may_have_gone_through_is_never_sent_again_and_ends_the_push() {
    // a cut connection, a server error, an answer that cannot be read: each leaves the next read to find the task
    for reply in [
        Reply::Net(NetKind::Lost),
        Reply::Plain(500),
        Reply::Plain(503),
        fixture(200, "<html>"),
    ] {
        let mut net = Google::new().on(Verb::Post, "/tasks", reply);
        let out = run(&[create("A"), create("B")], &mut net);
        assert_eq!(posts(&net), 1, "{out:?}");
        assert_eq!(out.len(), 1);
        assert!(matches!(out[0], Out::Failed(Class::TryAgain { .. })));
    }
}

#[test]
fn a_create_google_refused_for_its_limit_certainly_made_nothing_and_is_sent_again() {
    let mut net = Google::new().then(
        Verb::Post,
        "/tasks",
        vec![throttled(429, 3), throttled(403, 5), created()],
    );
    let out = run(&[create("Call Anna")], &mut net);
    assert_eq!(posts(&net), 3);
    assert_eq!(
        out[0..2],
        [
            Out::Failed(Class::TryAgain {
                retry_after: Some(3)
            }),
            Out::Failed(Class::TryAgain {
                retry_after: Some(5)
            })
        ]
    );
    assert!(matches!(out[2], Out::Pushed(_)));
}

#[test]
fn an_update_is_a_patch_with_the_linked_etag_our_fields_and_nulls_for_what_is_empty() {
    let mut cleared = fields("Buy oat milk");
    cleared.notes.clear();
    cleared.due = None;
    let mut net = Google::new().on(
        Verb::Patch,
        "/tasks/",
        fixture(200, include_str!("fixtures/task_created.json")),
    );
    let out = run(&[update(Some(ETAG), Some(LIST), cleared)], &mut net);
    assert_eq!(
        out,
        [pushed(
            ID,
            task_link("bmV3VGFza0lkMDAwMDAwMQ", "\"LTc0MTY4NzIwMQ\"", LIST)
        )]
    );
    let sent = &net.sent[0];
    assert_eq!(sent.path, format!("{TASKS}/{ID}?fields=id,etag"));
    assert_eq!(sent.if_match.as_deref(), Some(ETAG));
    assert_eq!(
        sent.json(),
        json!({"title": "Buy oat milk", "notes": null, "due": null, "status": "needsAction", "completed": null})
    );
}

#[test]
fn an_update_with_no_version_is_unconditional_and_a_link_without_a_list_uses_the_fields_list() {
    let mut net = Google::new().on(Verb::Patch, "/tasks/", created());
    run(&[update(None, None, fields("T"))], &mut net);
    assert_eq!(net.sent[0].if_match, None);
    assert!(net.sent[0].path.starts_with(&format!("{TASKS}/{ID}")));
    let mut without = fields("T");
    without.list = None;
    let mut net = Google::new();
    let out = run(&[update(None, None, without)], &mut net);
    assert_eq!(out, [Out::Refused(ID.to_owned(), Reason::Malformed)]);
}

#[test]
fn a_412_reads_the_task_and_links_it_only_when_it_already_says_what_the_device_holds() {
    let theirs = |title: &str| {
        ok(&json!({
            "id": ID, "etag": "\"newer\"", "title": title, "notes": "Bring the card",
            "due": "2026-11-24T00:00:00.000Z", "status": "needsAction",
        }))
    };
    let precondition = Reply::Json(
        412,
        include_str!("fixtures/error_precondition.json").to_owned(),
    );
    let mut net = Google::new()
        .on(Verb::Patch, "/tasks/", precondition.clone())
        .on(Verb::Get, "/tasks/", theirs("Same"));
    let out = run(&[update(Some(ETAG), Some(LIST), fields("Same"))], &mut net);
    assert_eq!(out, [pushed(ID, task_link(ID, "\"newer\"", LIST))]);
    assert_eq!(net.sent[1].verb, Verb::Get);
    assert!(net.sent[1].param("fields").unwrap().contains("etag"));
    // another title, or a task deleted meanwhile: that is the read's conflict
    let mut net = Google::new()
        .on(Verb::Patch, "/tasks/", precondition.clone())
        .on(Verb::Get, "/tasks/", theirs("Different"));
    let out = run(&[update(Some(ETAG), Some(LIST), fields("Same"))], &mut net);
    assert_eq!(out, [Out::Refused(ID.to_owned(), Reason::Conflict)]);
    let deleted = ok(&json!({
        "id": ID, "etag": "\"x\"", "title": "Same", "notes": "Bring the card",
        "due": "2026-11-24T00:00:00.000Z", "status": "needsAction", "deleted": true,
    }));
    let mut net = Google::new()
        .on(Verb::Patch, "/tasks/", precondition.clone())
        .on(Verb::Get, "/tasks/", deleted);
    let out = run(&[update(Some(ETAG), Some(LIST), fields("Same"))], &mut net);
    assert_eq!(out, [Out::Refused(ID.to_owned(), Reason::Conflict)]);
    let mut net = Google::new().on(Verb::Patch, "/tasks/", precondition).on(
        Verb::Get,
        "/tasks/",
        Reply::Plain(404),
    );
    let out = run(&[update(Some(ETAG), Some(LIST), fields("Same"))], &mut net);
    assert_eq!(out, [Out::Refused(ID.to_owned(), Reason::Conflict)]);
}

#[test]
fn a_done_change_reopens_and_completes_with_the_status_and_the_time() {
    let mut reopened = fields("T");
    reopened.done = false;
    let mut net = Google::new().on(Verb::Patch, "/tasks/", created());
    run(&[update(Some(ETAG), Some(LIST), reopened)], &mut net);
    let body = net.sent[0].json();
    assert_eq!(body["status"], "needsAction");
    assert!(body["completed"].is_null() && body.get("completed").is_some());
    let mut done = fields("T");
    done.done = true;
    let mut net = Google::new().on(Verb::Patch, "/tasks/", created());
    run(&[update(Some(ETAG), Some(LIST), done)], &mut net);
    let body = net.sent[0].json();
    assert_eq!(body["status"], "completed");
    assert!(body.get("completed").is_none(), "Google stamps it");
}

#[test]
fn a_delete_carries_the_etag_and_a_task_already_gone_is_done() {
    let mut net = Google::new().on(Verb::Delete, "/tasks/", Reply::Plain(204));
    let out = run(&[delete(Some(ETAG), Some(LIST))], &mut net);
    assert_eq!(out, [pushed(ID, None)]);
    assert_eq!(net.sent[0].path, format!("{TASKS}/{ID}"));
    assert_eq!(net.sent[0].if_match.as_deref(), Some(ETAG));
    for status in [404, 410] {
        let mut net = Google::new().on(Verb::Delete, "/tasks/", Reply::Plain(status));
        assert_eq!(
            run(&[delete(None, Some(LIST))], &mut net),
            [pushed(ID, None)],
            "{status}"
        );
        assert_eq!(net.sent[0].if_match, None);
    }
    let mut net = Google::new().on(
        Verb::Delete,
        "/tasks/",
        Reply::Json(
            412,
            include_str!("fixtures/error_precondition.json").to_owned(),
        ),
    );
    assert_eq!(
        run(&[delete(Some(ETAG), Some(LIST))], &mut net),
        [Out::Refused(ID.to_owned(), Reason::Conflict)]
    );
    // a delete that does not know the list cannot be sent
    let mut net = Google::new();
    assert_eq!(
        run(&[delete(Some(ETAG), None)], &mut net),
        [Out::Refused(ID.to_owned(), Reason::Malformed)]
    );
    assert!(net.sent.is_empty());
}

#[test]
fn a_move_is_a_create_in_the_new_list_and_a_delete_in_the_old_one_and_the_link_changes() {
    let mut to = fields("T");
    to.list = Some(OTHER.to_owned());
    let mut net = Google::new()
        .on(Verb::Post, "/lists/UHJvamVjdFg/tasks", created())
        .on(Verb::Delete, "/tasks/", Reply::Plain(204));
    let out = run(&[update(Some(ETAG), Some(LIST), to)], &mut net);
    // the answer names the old id as the key and the new task, in the new list, as the link
    assert_eq!(
        out,
        [pushed(
            ID,
            task_link("bmV3VGFza0lkMDAwMDAwMQ", "\"LTc0MTY4NzIwMQ\"", OTHER)
        )]
    );
    assert_eq!(net.sent[0].verb, Verb::Post);
    assert_eq!(
        net.sent[0].path,
        format!("/tasks/v1/lists/{OTHER}/tasks?fields=id,etag")
    );
    assert!(net.sent[0].json().get("id").is_none());
    assert_eq!(net.sent[1].verb, Verb::Delete);
    assert_eq!(net.sent[1].path, format!("{TASKS}/{ID}"));
    assert_eq!(net.sent[1].if_match, None, "the device moved it");
    assert_eq!(net.sent.len(), 2);
}

#[test]
fn a_move_whose_old_copy_cannot_be_deleted_keeps_the_new_link_and_tries_the_delete_again() {
    let mut to = fields("T");
    to.list = Some(OTHER.to_owned());
    let mut net = Google::new()
        .on(Verb::Post, "/lists/UHJvamVjdFg/tasks", created())
        .then(
            Verb::Delete,
            "/tasks/",
            vec![Reply::Plain(503), Reply::Plain(204)],
        );
    let out = run(&[update(None, Some(LIST), to.clone())], &mut net);
    assert!(matches!(out[0], Out::Pushed(_)));
    assert_eq!(out[1], Out::Failed(Class::TryAgain { retry_after: None }));
    assert_eq!(out.len(), 2);
    assert_eq!(posts(&net), 1, "the create is not made twice");
    assert_eq!(net.sent.len(), 3);
    // a delete Google refuses for good leaves the old copy: the move stands
    let mut net = Google::new()
        .on(Verb::Post, "/lists/UHJvamVjdFg/tasks", created())
        .on(Verb::Delete, "/tasks/", Reply::Plain(400));
    let out = run(&[update(None, Some(LIST), to)], &mut net);
    assert!(matches!(out[0], Out::Pushed(_)));
    assert_eq!(out.len(), 1);
}

#[test]
fn a_move_whose_create_goes_unanswered_deletes_nothing() {
    let mut to = fields("T");
    to.list = Some(OTHER.to_owned());
    let mut net = Google::new().on(Verb::Post, "/lists/", Reply::Net(NetKind::Lost));
    let out = run(&[update(Some(ETAG), Some(LIST), to)], &mut net);
    assert_eq!(out, [Out::Failed(Class::TryAgain { retry_after: None })]);
    assert_eq!(net.sent.len(), 1);
}

#[test]
fn a_list_is_made_and_renamed_by_its_title_and_linked_by_its_id() {
    let made = fixture(200, include_str!("fixtures/task_list_created.json"));
    let mut net = Google::new().on(Verb::Post, "/users/@me/lists", made.clone());
    let out = run(
        &[Put::MakeList {
            key: "n3f9a1c22ep4".to_owned(),
            name: "Holiday".to_owned(),
        }],
        &mut net,
    );
    assert_eq!(
        out,
        [pushed(
            "n3f9a1c22ep4",
            Some(RemoteRef::new("TmV3TGlzdDAwMQ", "\"LTMyMTg5NzE0MA\""))
        )]
    );
    assert_eq!(net.sent[0].path, "/tasks/v1/users/@me/lists?fields=id,etag");
    assert_eq!(net.sent[0].json(), json!({"title": "Holiday"}));
    let mut net = Google::new().on(Verb::Patch, "/users/@me/lists/", made);
    let out = run(
        &[Put::RenameList {
            id: "TmV3TGlzdDAwMQ".to_owned(),
            name: "Holiday".to_owned(),
        }],
        &mut net,
    );
    assert_eq!(
        out,
        [pushed(
            "TmV3TGlzdDAwMQ",
            Some(RemoteRef::new("TmV3TGlzdDAwMQ", "\"LTMyMTg5NzE0MA\""))
        )]
    );
    assert_eq!(
        net.sent[0].path,
        "/tasks/v1/users/@me/lists/TmV3TGlzdDAwMQ?fields=id,etag"
    );
    assert_eq!(net.sent[0].if_match, None);
}

#[test]
fn a_list_made_twice_is_not_a_risk_taken_after_an_unanswered_try() {
    let mut net = Google::new().on(Verb::Post, "/users/@me/lists", Reply::Net(NetKind::Lost));
    let out = run(
        &[Put::MakeList {
            key: "k".to_owned(),
            name: "Holiday".to_owned(),
        }],
        &mut net,
    );
    assert_eq!(out, [Out::Failed(Class::TryAgain { retry_after: None })]);
    assert_eq!(net.sent.len(), 1);
}

#[test]
fn errors_are_told_by_their_class_for_the_item_or_the_connection() {
    for (status, expect) in [
        (401, Out::Failed(Class::Problem(Problem::Revoked))),
        (403, Out::Failed(Class::Problem(Problem::Permission))),
    ] {
        let mut net = Google::new().on(Verb::Patch, "/tasks/", Reply::Plain(status));
        let out = run(&[update(None, Some(LIST), fields("T"))], &mut net);
        assert_eq!(out, [expect], "{status}");
    }
    // the task is gone: that item's conflict, and the push goes on with the next
    let mut net = Google::new()
        .on(Verb::Patch, "/tasks/", Reply::Plain(404))
        .on(Verb::Post, "/tasks", created());
    let out = run(
        &[update(None, Some(LIST), fields("T")), create("Next")],
        &mut net,
    );
    assert_eq!(out[0], Out::Refused(ID.to_owned(), Reason::Conflict));
    assert!(matches!(out[1], Out::Pushed(_)));
    // a task too big for the server
    let mut net = Google::new().on(Verb::Post, "/tasks", Reply::Plain(413));
    let out = run(&[create("T")], &mut net);
    assert_eq!(out.len(), 1);
    assert!(matches!(out[0], Out::Refused(..)));
}

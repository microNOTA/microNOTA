// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The To Do writes: a create with its key as a linked resource, the look before a create is sent again, a change with the
//! linked version, a delete, a move as copy and delete, the lists, and what the answers say.

use serde_json::json;

use super::todo_read::{task, LIST};
use super::*;
use crate::connect::conv::{Pushed, RemoteFields, RemoteRef, RemoteReminder, When};
use crate::connect::graph::todo::Write;
use crate::connect::phase::{Put, Puts};
use crate::connect::{Problem, Reason};
use crate::time::UnixSecs;

const KEY: &str = "n3f9a1c22e12";
const ID: &str = "AAMkAGI1AAAt9AHjAAA=";
const OTHER: &str = "AQMkADAwATM0MDAAMS0yMDkyLWVjMzYtMother";
const TASKS: &str = "/v1.0/me/todo/lists/AQMkADAwATM0MDAAMS0yMDkyLWVjMzYtM/tasks";

fn d(y: u16, m: u8, day: u8) -> CivilDate {
    CivilDate::new(y, m, day).unwrap()
}

fn fields(title: &str) -> RemoteFields {
    RemoteFields {
        list: Some(LIST.to_owned()),
        title: title.to_owned(),
        notes: "Two litres".to_owned(),
        due: Some(When::day(d(2026, 11, 25))),
        priority: Some(5),
        tags: vec!["errands".to_owned()],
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

fn delete(version: Option<&str>) -> Put {
    Put::Delete {
        id: ID.to_owned(),
        version: version.map(str::to_owned),
        occ: None,
        href: Some(LIST.to_owned()),
    }
}

#[derive(Debug, PartialEq)]
enum Out {
    Pushed(Pushed),
    Refused(String, Reason),
    Failed(Class),
}

fn run(puts: &[Put], net: &mut Graph) -> Vec<Out> {
    let mut packed = Puts::new();
    for put in puts {
        packed.push(put).unwrap();
    }
    let mut write = Write::new(api(), packed, "Europe/Berlin").unwrap();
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

/// A task of `LIST` as the server holds it, with the linked resource that carries `marker`.
fn made(id: &str, tag: &str, title: &str, marker: Option<&str>) -> Value {
    let mut value = task(id, title);
    value["@odata.etag"] = json!(format!("W/\"{tag}\""));
    if let Some(marker) = marker {
        value["linkedResources"] = json!([{
            "id": "lr1",
            "applicationName": "microNOTA",
            "displayName": "microNOTA",
            "externalId": marker,
        }]);
    }
    value
}

fn page(tasks: &[Value]) -> Reply {
    ok(&json!({"value": tasks}))
}

/// A server whose list holds nothing yet: the look a push that begins with a create makes finds nothing.
fn graph() -> Graph {
    Graph::new().on(Verb::Get, "/tasks", page(&[]))
}

/// The first `POST` the server saw (a push that begins with a create looks first).
fn posted(net: &Graph) -> &Sent {
    net.sent.iter().find(|s| s.verb == Verb::Post).unwrap()
}

fn pushed(key: &str, remote: Option<RemoteRef>) -> Out {
    Out::Pushed(Pushed {
        key: key.to_owned(),
        remote,
        occ: None,
    })
}

fn link(id: &str, version: &str, list: &str) -> Option<RemoteRef> {
    let mut link = RemoteRef::new(id, version);
    link.href = Some(list.to_owned());
    Some(link)
}

fn marker_of(post: &Sent) -> String {
    post.json()["linkedResources"][0]["externalId"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn a_create_is_a_post_into_the_list_with_the_key_as_a_linked_resource_and_is_linked_by_the_answer()
{
    let mut net = graph().on(
        Verb::Post,
        "/tasks",
        json(201, &made(ID, "v1", "Milk", Some(KEY))),
    );
    let out = run(&[create("Milk")], &mut net);
    assert_eq!(out, [pushed(KEY, link(ID, "v1", LIST))]);
    assert_eq!(net.sent.len(), 2, "the look, then the create");
    let sent = posted(&net);
    assert_eq!((sent.verb, sent.path.as_str()), (Verb::Post, TASKS));
    assert_eq!(sent.auth, Auth::Bearer);
    assert_eq!(sent.if_match, None);
    let body = sent.json();
    assert_eq!(body["title"], "Milk");
    assert_eq!(
        body["body"],
        json!({"contentType": "text", "content": "Two litres"})
    );
    assert_eq!(body["importance"], "high");
    assert_eq!(body["status"], "notStarted");
    assert_eq!(body["categories"], json!(["errands"]));
    assert_eq!(body["isReminderOn"], false);
    assert_eq!(
        body["dueDateTime"],
        json!({"dateTime": "2026-11-25T00:00:00", "timeZone": "UTC"})
    );
    assert_eq!(body["linkedResources"][0]["externalId"], KEY);
    assert!(body.get("reminderDateTime").is_none());
}

#[test]
fn the_pages_own_answer_to_a_create_is_read_and_a_server_that_leaves_the_resource_out_is_told_it() {
    let mut net = graph()
        .on(
            Verb::Post,
            "/tasks/AlMKXwbQAAAJws6wcAAAA%3D/linkedResources",
            json(201, &json!({"id": "lr9"})),
        )
        .on(
            Verb::Post,
            "/tasks",
            Reply::Json(201, include_str!("fixtures/todo_created.json").to_owned()),
        );
    let out = run(&[create("A new task")], &mut net);
    assert_eq!(
        out,
        [pushed(
            KEY,
            link(
                "AlMKXwbQAAAJws6wcAAAA=",
                "xzyPKP0BiUGgld+lMKXwbQAAnBoTIw==",
                LIST
            )
        )]
    );
    assert_eq!(net.sent.len(), 3);
    let second = &net.sent[2];
    assert_eq!(
        second.path,
        format!("{TASKS}/AlMKXwbQAAAJws6wcAAAA%3D/linkedResources")
    );
    assert_eq!(second.json()["externalId"], KEY);
    assert_eq!(second.if_match, None);
}

#[test]
fn a_priority_goes_out_as_the_importance_it_folds_to() {
    for (priority, word) in [
        (0, "normal"),
        (1, "low"),
        (2, "normal"),
        (3, "high"),
        (5, "high"),
    ] {
        let mut put = fields("Milk");
        put.priority = Some(priority);
        let mut net = graph().on(
            Verb::Post,
            "/tasks",
            json(201, &made(ID, "v1", "Milk", Some(KEY))),
        );
        run(
            &[Put::Create {
                key: KEY.to_owned(),
                fields: put,
            }],
            &mut net,
        );
        assert_eq!(
            posted(&net).json()["importance"],
            word,
            "priority {priority}"
        );
    }
    let mut none = fields("Milk");
    none.priority = None;
    let mut net = graph().on(
        Verb::Post,
        "/tasks",
        json(201, &made(ID, "v1", "Milk", Some(KEY))),
    );
    run(
        &[Put::Create {
            key: KEY.to_owned(),
            fields: none,
        }],
        &mut net,
    );
    assert!(posted(&net).json().get("importance").is_none());
}

#[test]
fn a_reminder_needs_a_moment_and_a_relative_one_on_a_date_alone_is_not_sent() {
    let at = UnixSecs::new(1_795_000_000);
    let mut absolute = fields("Milk");
    absolute.reminders = vec![RemoteReminder::At(at)];
    let mut relative = fields("Milk");
    relative.reminders = vec![RemoteReminder::Before(30)];
    for (put, on) in [(absolute, true), (relative, false)] {
        let mut net = graph().on(
            Verb::Post,
            "/tasks",
            json(201, &made(ID, "v1", "Milk", Some(KEY))),
        );
        let out = run(
            &[Put::Create {
                key: KEY.to_owned(),
                fields: put,
            }],
            &mut net,
        );
        assert!(matches!(out[..], [Out::Pushed(_)]));
        let body = posted(&net).json();
        assert_eq!(body["isReminderOn"], on);
        assert_eq!(body.get("reminderDateTime").is_some(), on);
        if on {
            assert_eq!(body["reminderDateTime"]["timeZone"], "UTC");
            assert_eq!(body["reminderDateTime"]["dateTime"], "2026-11-18T11:06:40");
        }
    }
}

#[test]
fn a_done_task_says_so_with_its_moment_and_a_cleared_due_date_is_null_on_a_patch_only() {
    let mut done = fields("Milk");
    done.done = true;
    done.done_at = Some(UnixSecs::new(1_795_000_000));
    done.due = None;
    let mut net = graph().on(Verb::Patch, "/tasks", ok(&made(ID, "v2", "Milk", None)));
    let out = run(&[update(Some("v1"), Some(LIST), done.clone())], &mut net);
    assert!(matches!(out[..], [Out::Pushed(_)]));
    let body = net.sent[0].json();
    assert_eq!(body["status"], "completed");
    assert_eq!(body["completedDateTime"]["dateTime"], "2026-11-18T11:06:40");
    assert!(body["dueDateTime"].is_null() && body.as_object().unwrap().contains_key("dueDateTime"));
    assert!(body.get("linkedResources").is_none());

    let mut net = graph().on(
        Verb::Post,
        "/tasks",
        json(201, &made(ID, "v1", "Milk", Some(KEY))),
    );
    run(
        &[Put::Create {
            key: KEY.to_owned(),
            fields: done,
        }],
        &mut net,
    );
    assert!(posted(&net).json().get("dueDateTime").is_none());
}

#[test]
fn an_update_is_a_patch_conditional_on_the_linked_version_and_links_the_new_one() {
    let mut net = Graph::new().on(Verb::Patch, "/tasks", ok(&made(ID, "v2", "Oat milk", None)));
    let out = run(
        &[update(Some("v1"), Some(LIST), fields("Oat milk"))],
        &mut net,
    );
    assert_eq!(out, [pushed(ID, link(ID, "v2", LIST))]);
    let sent = &net.sent[0];
    assert_eq!(sent.verb, Verb::Patch);
    assert_eq!(sent.path, format!("{TASKS}/AAMkAGI1AAAt9AHjAAA%3D"));
    assert_eq!(sent.if_match.as_deref(), Some("W/\"v1\""));
    assert_eq!(sent.json()["title"], "Oat milk");
}

#[test]
fn an_update_without_a_version_is_unconditional_and_one_without_a_list_is_refused() {
    let mut net = Graph::new().on(Verb::Patch, "/tasks", ok(&made(ID, "v2", "Milk", None)));
    run(&[update(None, Some(LIST), fields("Milk"))], &mut net);
    assert_eq!(net.sent[0].if_match, None);

    let mut nowhere = fields("Milk");
    nowhere.list = None;
    let mut net = Graph::new();
    let out = run(&[update(Some("v1"), None, nowhere)], &mut net);
    assert_eq!(out, [Out::Refused(ID.to_owned(), Reason::Malformed)]);
    assert!(net.sent.is_empty());
}

#[test]
fn a_412_reads_the_task_and_links_it_when_it_already_says_what_the_device_holds() {
    let mut mine = made(ID, "v3", "Milk", None);
    mine["importance"] = json!("high");
    mine["categories"] = json!(["errands"]);
    mine["body"] = json!({"content": "Two litres", "contentType": "text"});
    mine["dueDateTime"] = json!({"dateTime": "2026-11-25T00:00:00.0000000", "timeZone": "UTC"});
    let mut net = Graph::new().on(Verb::Get, "/tasks/", ok(&mine)).on(
        Verb::Patch,
        "/tasks",
        Reply::Plain(412),
    );
    let out = run(&[update(Some("v1"), Some(LIST), fields("Milk"))], &mut net);
    assert_eq!(out, [pushed(ID, link(ID, "v3", LIST))]);
    assert_eq!(net.sent[1].verb, Verb::Get);
}

#[test]
fn a_412_on_a_task_that_says_something_else_or_a_404_is_a_conflict_for_the_next_read_to_decide() {
    let theirs = made(ID, "v3", "Their title", None);
    let mut net = Graph::new().on(Verb::Get, "/tasks/", ok(&theirs)).on(
        Verb::Patch,
        "/tasks",
        Reply::Plain(412),
    );
    let out = run(&[update(Some("v1"), Some(LIST), fields("Milk"))], &mut net);
    assert_eq!(out, [Out::Refused(ID.to_owned(), Reason::Conflict)]);

    let mut net = Graph::new().on(Verb::Patch, "/tasks", Reply::Plain(404));
    let out = run(&[update(Some("v1"), Some(LIST), fields("Milk"))], &mut net);
    assert_eq!(out, [Out::Refused(ID.to_owned(), Reason::Conflict)]);
}

#[test]
fn a_delete_is_conditional_and_has_no_link_after_it_and_a_404_is_done() {
    let mut net = Graph::new().on(Verb::Delete, "/tasks", Reply::Plain(204));
    let out = run(&[delete(Some("v1"))], &mut net);
    assert_eq!(out, [pushed(ID, None)]);
    let sent = &net.sent[0];
    assert_eq!(sent.verb, Verb::Delete);
    assert_eq!(sent.path, format!("{TASKS}/AAMkAGI1AAAt9AHjAAA%3D"));
    assert_eq!(sent.if_match.as_deref(), Some("W/\"v1\""));

    let mut net = Graph::new().on(Verb::Delete, "/tasks", Reply::Plain(404));
    assert_eq!(run(&[delete(Some("v1"))], &mut net), [pushed(ID, None)]);

    let mut net = Graph::new().on(Verb::Delete, "/tasks", Reply::Plain(412));
    assert_eq!(
        run(&[delete(Some("v1"))], &mut net),
        [Out::Refused(ID.to_owned(), Reason::Conflict)]
    );

    let mut net = Graph::new();
    let mut put = delete(Some("v1"));
    if let Put::Delete { href, .. } = &mut put {
        *href = None;
    }
    assert_eq!(
        run(&[put], &mut net),
        [Out::Refused(ID.to_owned(), Reason::Malformed)]
    );
}

#[test]
fn a_push_that_begins_with_a_create_looks_for_its_key_and_is_linked_by_what_it_finds() {
    let mut net = Graph::new()
        .on(
            Verb::Get,
            "/tasks",
            page(&[
                made("other", "o1", "Other", None),
                made(ID, "v1", "Milk", Some(KEY)),
            ]),
        )
        .on(
            Verb::Post,
            "/tasks",
            json(201, &made("dup", "d1", "Milk", Some(KEY))),
        );
    let out = run(&[create("Milk")], &mut net);
    assert_eq!(out, [pushed(KEY, link(ID, "v1", LIST))]);
    let verbs: Vec<_> = net.sent.iter().map(|s| s.verb).collect();
    assert_eq!(verbs, [Verb::Get], "nothing was made twice");
    assert!(net.sent[0].path.contains("$expand=linkedResources"));
    assert!(net.sent[0].path.contains("$top="));
}

#[test]
fn a_create_cut_after_the_server_made_it_is_not_doubled_by_the_push_the_phase_sends_next() {
    let mut net = Graph::new()
        .then(
            Verb::Get,
            "/tasks",
            vec![page(&[]), page(&[made(ID, "v1", "Milk", Some(KEY))])],
        )
        .on(Verb::Post, "/tasks", Reply::Net(NetKind::Lost));
    let first = run(&[create("Milk")], &mut net);
    assert_eq!(first[0], Out::Failed(Class::TRY_AGAIN));
    // the phase sends the same change in a new push: the look meets the key
    let second = run(&[create("Milk")], &mut net);
    assert_eq!(second, [pushed(KEY, link(ID, "v1", LIST))]);
    assert_eq!(net.sent.iter().filter(|s| s.verb == Verb::Post).count(), 1);
}

#[test]
fn only_the_first_change_of_a_push_looks_and_a_later_create_cut_in_the_same_push_looks_before_it_is_sent_again(
) {
    let other = "n3f9a1c22e13";
    let second = Put::Create {
        key: other.to_owned(),
        fields: fields("Eggs"),
    };
    let mut net = Graph::new()
        .then(Verb::Get, "/tasks", vec![page(&[]), page(&[])])
        .then(
            Verb::Post,
            "/tasks",
            vec![
                json(201, &made(ID, "v1", "Milk", Some(KEY))),
                Reply::Plain(503),
                json(201, &made("eggs", "e1", "Eggs", Some(other))),
            ],
        );
    let out = run(&[create("Milk"), second], &mut net);
    assert_eq!(out[0], pushed(KEY, link(ID, "v1", LIST)));
    assert!(matches!(out[1], Out::Failed(Class::TryAgain { .. })));
    assert_eq!(out[2], pushed(other, link("eggs", "e1", LIST)));
    let verbs: Vec<_> = net.sent.iter().map(|s| s.verb).collect();
    assert_eq!(
        verbs,
        [Verb::Get, Verb::Post, Verb::Post, Verb::Get, Verb::Post]
    );
    assert_eq!(net.sent[2].body, net.sent[4].body);
}

#[test]
fn a_create_the_server_did_not_get_is_sent_again_as_the_same_request_after_the_look_found_nothing()
{
    let mut net = graph().then(
        Verb::Post,
        "/tasks",
        vec![
            Reply::Plain(503),
            json(201, &made(ID, "v1", "Milk", Some(KEY))),
        ],
    );
    let out = run(&[create("Milk")], &mut net);
    assert_eq!(out.len(), 2);
    assert!(matches!(out[0], Out::Failed(Class::TryAgain { .. })));
    assert_eq!(out[1], pushed(KEY, link(ID, "v1", LIST)));
    let verbs: Vec<_> = net.sent.iter().map(|s| s.verb).collect();
    assert_eq!(verbs, [Verb::Get, Verb::Post, Verb::Get, Verb::Post]);
    assert_eq!(net.sent[1].body, net.sent[3].body);
}

#[test]
fn a_create_whose_answer_cannot_be_read_looks_before_it_is_sent_again() {
    let mut net = Graph::new()
        .then(
            Verb::Get,
            "/tasks",
            vec![page(&[]), page(&[made(ID, "v1", "Milk", Some(KEY))])],
        )
        .on(
            Verb::Post,
            "/tasks",
            Reply::Json(201, "not json".to_owned()),
        );
    let out = run(&[create("Milk")], &mut net);
    assert_eq!(out[1], pushed(KEY, link(ID, "v1", LIST)));
    assert_eq!(net.sent.iter().filter(|s| s.verb == Verb::Post).count(), 1);
}

#[test]
fn a_throttled_create_waits_as_told_and_is_sent_again_without_a_second_look() {
    let mut net = graph().then(
        Verb::Post,
        "/tasks",
        vec![
            Reply::Throttled(429, 9),
            json(201, &made(ID, "v1", "Milk", Some(KEY))),
        ],
    );
    let out = run(&[create("Milk")], &mut net);
    assert_eq!(
        out[0],
        Out::Failed(Class::TryAgain {
            retry_after: Some(9)
        })
    );
    assert_eq!(out[1], pushed(KEY, link(ID, "v1", LIST)));
    assert_eq!(net.sent.iter().filter(|s| s.verb == Verb::Post).count(), 2);
    assert_eq!(net.sent.iter().filter(|s| s.verb == Verb::Get).count(), 1);
}

#[test]
fn a_move_is_a_copy_in_the_new_list_with_a_marker_and_then_the_original_deleted() {
    let target = fields_in(OTHER);
    let mut net = Graph::new()
        .on(Verb::Delete, "/tasks", Reply::Plain(204))
        .on(Verb::Get, "/tasks", page(&[]))
        .on(
            Verb::Post,
            "/tasks",
            json(201, &made("copy", "c1", "Milk", None)),
        );
    // the answer carries the marker the copy was made with, whatever it is
    let out = run(&[update(Some("v1"), Some(LIST), target)], &mut net);
    let verbs: Vec<_> = net.sent.iter().map(|s| (s.verb, s.path.clone())).collect();
    assert_eq!(verbs[0].0, Verb::Get);
    assert!(verbs[0]
        .1
        .starts_with("/v1.0/me/todo/lists/AQMkADAwATM0MDAAMS0yMDkyLWVjMzYtMother/tasks"));
    assert_eq!(verbs[1].0, Verb::Post);
    assert!(verbs[1].1.ends_with("MS0yMDkyLWVjMzYtMother/tasks"));
    let marker = marker_of(&net.sent[1]);
    assert!(marker.starts_with("nm") && marker.len() == 18);
    // the marker is not in the answer, so the server is told it, then the original goes
    assert_eq!(net.sent[2].verb, Verb::Post);
    assert!(net.sent[2].path.ends_with("/tasks/copy/linkedResources"));
    assert_eq!(net.sent[2].json()["externalId"], marker);
    let last = net.sent.last().unwrap();
    assert_eq!(last.verb, Verb::Delete);
    assert_eq!(last.path, format!("{TASKS}/AAMkAGI1AAAt9AHjAAA%3D"));
    assert_eq!(last.if_match, None);
    assert_eq!(out, [pushed(ID, link("copy", "c1", OTHER))]);
}

fn fields_in(list: &str) -> RemoteFields {
    RemoteFields {
        list: Some(list.to_owned()),
        ..fields("Milk")
    }
}

#[test]
fn a_move_cut_between_the_copy_and_the_delete_finds_its_copy_and_only_deletes() {
    let first = Graph::new()
        .on(Verb::Get, "/tasks", page(&[]))
        .on(
            Verb::Post,
            "/tasks",
            json(201, &made("copy", "c1", "Milk", Some("x"))),
        )
        .on(Verb::Delete, "/tasks", Reply::Plain(204));
    let mut net = first;
    run(
        &[update(Some("v1"), Some(LIST), fields_in(OTHER))],
        &mut net,
    );
    let marker = marker_of(&net.sent[1]);

    let mut net = Graph::new()
        .on(
            Verb::Get,
            "/tasks",
            page(&[made("copy", "c1", "Milk", Some(&marker))]),
        )
        .on(Verb::Delete, "/tasks", Reply::Plain(204));
    let out = run(
        &[update(Some("v1"), Some(LIST), fields_in(OTHER))],
        &mut net,
    );
    let verbs: Vec<_> = net.sent.iter().map(|s| s.verb).collect();
    assert_eq!(verbs, [Verb::Get, Verb::Delete]);
    assert_eq!(out, [pushed(ID, link("copy", "c1", OTHER))]);
}

#[test]
fn a_move_whose_original_is_gone_meanwhile_is_still_done() {
    let mut net = Graph::new()
        .on(Verb::Get, "/tasks", page(&[]))
        .on(
            Verb::Post,
            "/tasks",
            json(201, &made("copy", "c1", "Milk", Some("any"))),
        )
        .on(Verb::Delete, "/tasks", Reply::Plain(404));
    let marker_free = run(
        &[update(Some("v1"), Some(LIST), fields_in(OTHER))],
        &mut net,
    );
    // the copy answered without the marker it was sent with: it is told it, and the 404 of the delete is done
    assert!(matches!(marker_free[..], [Out::Pushed(_)]));
}

#[test]
fn a_list_is_made_by_its_name_and_renamed_and_a_made_list_is_looked_for_after_a_cut() {
    let make = Put::MakeList {
        key: "lk".to_owned(),
        name: "Groceries".to_owned(),
    };
    let mut net = Graph::new()
        .on(Verb::Get, "/todo/lists", ok(&json!({"value": []})))
        .on(
            Verb::Post,
            "/todo/lists",
            json(201, &json!({"id": "L9", "displayName": "Groceries"})),
        );
    let out = run(std::slice::from_ref(&make), &mut net);
    assert_eq!(out, [pushed("lk", Some(RemoteRef::new("L9", "1")))]);
    assert_eq!(net.sent[0].verb, Verb::Get);
    assert_eq!(net.sent[1].path, "/v1.0/me/todo/lists");
    assert_eq!(net.sent[1].json(), json!({"displayName": "Groceries"}));

    // cut after the server made it: the push the phase sends next finds the list by its name
    let mut net = Graph::new()
        .then(
            Verb::Get,
            "/todo/lists",
            vec![
                ok(&json!({"value": []})),
                ok(&json!({"value": [{"id": "L7", "displayName": " Groceries "}]})),
            ],
        )
        .on(Verb::Post, "/todo/lists", Reply::Net(NetKind::Lost));
    let first = run(std::slice::from_ref(&make), &mut net);
    assert_eq!(first[0], Out::Failed(Class::TRY_AGAIN));
    let second = run(std::slice::from_ref(&make), &mut net);
    assert_eq!(second, [pushed("lk", Some(RemoteRef::new("L7", "1")))]);
    assert_eq!(net.sent.iter().filter(|s| s.verb == Verb::Post).count(), 1);

    let rename = Put::RenameList {
        id: "L9".to_owned(),
        name: "Shopping".to_owned(),
    };
    let mut net = Graph::new().on(Verb::Patch, "/todo/lists/L9", ok(&json!({"id": "L9"})));
    let out = run(&[rename], &mut net);
    assert_eq!(out, [pushed("L9", Some(RemoteRef::new("L9", "1")))]);
    assert_eq!(net.sent[0].json(), json!({"displayName": "Shopping"}));
}

#[test]
fn what_cannot_be_written_is_that_items_refusal_and_the_push_goes_on() {
    let long = "x".repeat(300);
    let mut net = graph().on(
        Verb::Post,
        "/tasks",
        json(201, &made(ID, "v1", "Milk", Some(KEY))),
    );
    let out = run(&[create(&long), create("Milk")], &mut net);
    assert_eq!(out[0], Out::Refused(KEY.to_owned(), Reason::TooLong));
    assert_eq!(out[1], pushed(KEY, link(ID, "v1", LIST)));

    let mut net = graph().on(Verb::Post, "/tasks", Reply::Plain(400));
    let out = run(&[create("Milk")], &mut net);
    assert!(matches!(out[..], [Out::Refused(..)]));
}

#[test]
fn a_sign_in_that_expired_stops_the_push_and_only_our_fields_go_out() {
    let mut net = graph().on(Verb::Post, "/tasks", Reply::Plain(401));
    let out = run(&[create("Milk"), create("Eggs")], &mut net);
    assert_eq!(out, [Out::Failed(Class::Problem(Problem::Revoked))]);
    assert_eq!(net.sent.len(), 2, "the look, then the refused create");

    let keys: Vec<String> = posted(&net)
        .json()
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    for key in &keys {
        assert!(
            [
                "title",
                "body",
                "status",
                "categories",
                "isReminderOn",
                "importance",
                "dueDateTime",
                "linkedResources"
            ]
            .contains(&key.as_str()),
            "{key}"
        );
    }
}

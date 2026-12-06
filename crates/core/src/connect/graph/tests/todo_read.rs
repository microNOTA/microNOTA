// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A To Do list read: the tasks in the device's terms, the delta's pages, the cursor, the places a cut read goes on from and
//! what an expired link does.

use super::*;
use crate::agenda::model::TaskId;
use crate::connect::apply::{plan, Device, Env, Plan};
use crate::connect::conv::{RemoteReminder, When};
use crate::connect::graph::todo::{Read, ReadSpec};
use crate::connect::graph::Wall;
use crate::connect::push::create_key;
use crate::connect::{Problem, Slot, Subject, CURSOR_MAX};
use crate::params::P_CONN_DONE_PAST;
use crate::time::UnixSecs;

pub(super) const LIST: &str = "AQMkADAwATM0MDAAMS0yMDkyLWVjMzYtM";
const FIRST: &str = "https://graph.microsoft.com/v1.0/me/todo/lists/AQMkADAwATM0MDAAMS0yMDkyLWVjMzYtM/tasks/delta?$expand=linkedResources";
const DELTA: &str = "https://graph.microsoft.com/v1.0/me/todo/lists/AQMkADAwATM0MDAAMS0yMDkyLWVjMzYtM/tasks/delta?$deltatoken=d1";
const NEXT: &str = "https://graph.microsoft.com/v1.0/me/todo/lists/AQMkADAwATM0MDAAMS0yMDkyLWVjMzYtM/tasks/delta?$skiptoken=p2";

pub(super) fn spec(cursor: Option<ReadCursor>) -> ReadSpec {
    ReadSpec {
        api: api(),
        list: LIST.to_owned(),
        cursor,
        epoch: epoch(),
    }
}

fn start(cursor: Option<ReadCursor>) -> Read {
    Read::new(spec(cursor)).unwrap()
}

/// A task as Graph writes it (the `todoTask` resource's property names).
pub(super) fn task(id: &str, title: &str) -> Value {
    json!({
        "@odata.etag": format!("W/\"ck-{id}\""),
        "id": id,
        "title": title,
        "importance": "normal",
        "isReminderOn": false,
        "status": "notStarted",
        "createdDateTime": "2026-10-01T08:00:00.1234567Z",
        "lastModifiedDateTime": "2026-11-01T10:15:30.2500000Z",
        "bodyLastModifiedDateTime": "2026-11-01T10:15:30.2500000Z",
        "categories": [],
        "body": {"content": "", "contentType": "text"},
    })
}

fn page(tasks: &[Value], next: Option<&str>, done: Option<&str>) -> Reply {
    let mut page = json!({"value": tasks});
    if let Some(next) = next {
        page["@odata.nextLink"] = json!(next);
    }
    if let Some(done) = done {
        page["@odata.deltaLink"] = json!(done);
    }
    ok(&page)
}

/// What a phase saw of a read of a list.
fn drive_list(read: &mut Read, net: &mut Graph) -> Got {
    let hosts = hosts();
    let mut got = Got::default();
    let mut tries = 0;
    loop {
        match read.step() {
            Step::Send(request) => exchange(read, &hosts, net, &request),
            Step::Items(batch) => {
                got.batches.push(batch.len());
                got.items.extend(batch.iter().map(|i| i.unwrap()));
                got.resumes.push(read.resume());
            }
            Step::Refused(r) => got.refused.push((r.id, r.reason)),
            Step::Failed(class @ Class::TryAgain { .. }) => {
                got.failed.push(class);
                tries += 1;
                if tries >= P_CONN_TRIES {
                    break;
                }
            }
            Step::Failed(class) => {
                got.failed.push(class);
                break;
            }
            Step::Done => {
                got.done = true;
                break;
            }
            Step::Pushed(_) => panic!("a read pushed"),
        }
    }
    got
}

#[test]
fn the_pages_own_task_is_read_with_its_version_and_the_list_it_is_in() {
    let mut net = Graph::new().on(
        Verb::Get,
        "/tasks/delta",
        Reply::Json(
            200,
            include_str!("fixtures/todo_delta_page.json").to_owned(),
        ),
    );
    let mut read = start(None);
    let got = drive_list(&mut read, &mut net);
    assert!(got.done && got.failed.is_empty() && got.refused.is_empty());
    let item = &got.live()[0];
    assert_eq!(item.fields.title, "empty task3");
    assert_eq!(item.link.version, "4rfRVIPi9EqXgDbc8U7HGwADLLQ9xQ==");
    assert_eq!(item.link.href.as_deref(), Some(LIST));
    assert_eq!(item.fields.list.as_deref(), Some(LIST));
    assert_eq!(item.fields.priority, Some(0));
    assert!(!item.fields.done && item.fields.due.is_none() && item.fields.reminders.is_empty());
    assert!(item.modified.is_some() && item.key.is_none());

    let first = &net.sent[0];
    assert_eq!(
        first.path,
        "/v1.0/me/todo/lists/AQMkADAwATM0MDAAMS0yMDkyLWVjMzYtM/tasks/delta?$expand=linkedResources"
    );
    assert_eq!(first.auth, Auth::Bearer);
    assert_eq!(first.prefer.as_deref(), Some(Api::prefer().as_str()));
    let cursor = read.cursor().unwrap();
    assert!(cursor
        .token
        .unwrap()
        .ends_with("$deltatoken=MoVMZ_DzHG4AhT3WE8VioVS1IXZJ-ArqK5fknOjnKFY"));
    assert!(
        !read.full(),
        "a deletion is told by the delta, not concluded from a listing"
    );
}

#[test]
fn a_task_is_read_with_every_field_the_device_has() {
    let mut full = task("t-1", "Pay rent");
    full["importance"] = json!("high");
    full["body"] =
        json!({"contentType": "html", "content": "<p>Before the 1st</p><p>Bank: ING</p>"});
    full["dueDateTime"] = json!({"dateTime": "2026-12-01T00:00:00.0000000", "timeZone": "UTC"});
    full["isReminderOn"] = json!(true);
    full["reminderDateTime"] =
        json!({"dateTime": "2026-11-30T08:00:00.0000000", "timeZone": "UTC"});
    full["categories"] = json!(["home", "money"]);
    full["recurrence"] = json!({"pattern": {"type": "monthly", "interval": 1}});
    full["linkedResources"] = json!([
        {"id": "r1", "applicationName": "Mail", "externalId": "outlook-item"},
        {"id": "r2", "applicationName": "microNOTA", "externalId": create_key(epoch(), Subject::Task(TaskId::new(12).unwrap()))},
    ]);
    let mut done = task("t-2", "Old news");
    done["status"] = json!("completed");
    done["importance"] = json!("low");
    done["completedDateTime"] =
        json!({"dateTime": "2026-11-18T09:30:00.0000000", "timeZone": "UTC"});
    let mut net = Graph::new().on(
        Verb::Get,
        "/tasks/delta",
        page(&[full, done], None, Some(DELTA)),
    );
    let got = drive_list(&mut start(None), &mut net);

    let a = got.item("t-1");
    assert_eq!(a.fields.priority, Some(5));
    assert_eq!(a.fields.notes, "Before the 1st\nBank: ING");
    assert_eq!(
        a.fields.due,
        Some(When::day(CivilDate::new(2026, 12, 1).unwrap()))
    );
    assert_eq!(
        a.fields.reminders,
        [RemoteReminder::At(UnixSecs::new(secs(
            "2026-11-30T08:00:00Z"
        )))]
    );
    assert_eq!(a.fields.tags, ["home", "money"]);
    assert!(a.fields.repeats && !a.fields.done);
    assert_eq!(
        a.key.as_deref(),
        Some(create_key(epoch(), Subject::Task(TaskId::new(12).unwrap())).as_str()),
        "the linked resource that parses as this connection's key"
    );

    let b = got.item("t-2");
    assert_eq!(b.fields.priority, Some(1));
    assert!(b.fields.done);
    assert_eq!(
        b.fields.done_at,
        Some(UnixSecs::new(secs("2026-11-18T09:30:00Z")))
    );
}

fn secs(text: &str) -> i64 {
    Wall::parse(text).unwrap().secs
}

#[test]
fn a_removed_entry_is_a_deletion_of_that_id_in_this_list() {
    let mut net = Graph::new().on(
        Verb::Get,
        "/tasks/delta",
        page(
            &[
                removed("t-9"),
                task("t-1", "Kept"),
                json!({"title": "No id"}),
            ],
            None,
            Some(DELTA),
        ),
    );
    let got = drive_list(&mut start(None), &mut net);
    let gone = got.gone();
    assert_eq!(gone.len(), 1);
    assert_eq!(gone[0].link.id, "t-9");
    assert_eq!(gone[0].link.href.as_deref(), Some(LIST));
    assert_eq!(got.titles(), ["Kept"]);
}

#[test]
fn a_task_that_cannot_be_read_is_that_task_s_refusal_and_the_read_goes_on() {
    let mut no_version = task("t-1", "No tag");
    no_version.as_object_mut().unwrap().remove("@odata.etag");
    no_version
        .as_object_mut()
        .unwrap()
        .remove("lastModifiedDateTime");
    let mut bad_due = task("t-2", "Bad due");
    bad_due["dueDateTime"] = json!({"dateTime": "next week", "timeZone": "UTC"});
    let huge = task("t-3", &"x".repeat(70_000));
    let mut net = Graph::new().on(
        Verb::Get,
        "/tasks/delta",
        page(
            &[no_version, bad_due, huge, task("t-4", "Fine")],
            None,
            Some(DELTA),
        ),
    );
    let got = drive_list(&mut start(None), &mut net);
    assert_eq!(
        got.refused,
        [
            ("t-1".to_owned(), Reason::Malformed),
            ("t-2".to_owned(), Reason::Malformed),
            ("t-3".to_owned(), Reason::TooLong),
        ]
    );
    assert_eq!(got.titles(), ["Fine"]);
    assert!(got.done);
}

#[test]
fn the_pages_are_followed_and_a_cut_read_goes_on_from_the_page_of_the_last_batch() {
    let one = page(&[task("t-1", "One")], Some(NEXT), None);
    let two = page(&[task("t-2", "Two")], None, Some(DELTA));
    let mut net =
        Graph::new()
            .on(Verb::Get, "$skiptoken=p2", two)
            .on(Verb::Get, "/tasks/delta", one);
    let mut read = start(None);
    let got = drive_list(&mut read, &mut net);
    assert_eq!(got.titles(), ["One", "Two"]);
    assert_eq!(
        net.paths()[1],
        "/v1.0/me/todo/lists/AQMkADAwATM0MDAAMS0yMDkyLWVjMzYtM/tasks/delta?$skiptoken=p2"
    );
    assert_eq!(net.sent[1].prefer.as_deref(), Some(Api::prefer().as_str()));
    // the first page was the read's own request (nothing to go on from); the second is re-read when the read is cut there
    assert_eq!(
        parts_all(&got.resumes),
        [None, Some((None, Some(NEXT.to_owned()), None))]
    );
    assert_eq!(
        parts(&read.cursor()),
        Some((Some(DELTA.to_owned()), None, None))
    );
}

#[test]
fn a_read_resumed_from_a_page_asks_for_that_page_and_ends_with_the_deltas_cursor() {
    let two = page(&[task("t-2", "Two")], None, Some(DELTA));
    let mut net = Graph::new().on(Verb::Get, "$skiptoken=p2", two);
    let mut read = start(page_cursor(None, NEXT, None));
    let got = drive_list(&mut read, &mut net);
    assert_eq!(got.titles(), ["Two"]);
    assert_eq!(net.sent.len(), 1);
    assert_eq!(
        parts(&read.cursor()),
        Some((Some(DELTA.to_owned()), None, None))
    );
}

#[test]
fn a_stored_link_is_asked_as_given_and_brings_only_what_changed() {
    let mut net = Graph::new().on(
        Verb::Get,
        "$deltatoken=d1",
        page(&[task("t-5", "Changed"), removed("t-6")], None, Some(LINK)),
    );
    let mut read = start(token(DELTA, None));
    let got = drive_list(&mut read, &mut net);
    assert_eq!(got.titles(), ["Changed"]);
    assert_eq!(got.gone().len(), 1);
    assert_eq!(
        net.sent[0].path,
        "/v1.0/me/todo/lists/AQMkADAwATM0MDAAMS0yMDkyLWVjMzYtM/tasks/delta?$deltatoken=d1"
    );
}

#[test]
fn a_stored_link_to_another_host_is_not_asked_the_list_is_read_from_the_start() {
    let mut net = Graph::new().on(
        Verb::Get,
        "/tasks/delta",
        page(&[task("t-1", "One")], None, Some(DELTA)),
    );
    let mut read = start(token(
        "https://evil.example/v1.0/me/todo/lists/x/tasks/delta?$deltatoken=d",
        None,
    ));
    let got = drive_list(&mut read, &mut net);
    assert_eq!(got.titles(), ["One"]);
    assert_eq!(
        net.sent[0].path,
        FIRST.strip_prefix("https://graph.microsoft.com").unwrap()
    );
}

#[test]
fn an_expired_link_starts_the_list_again_once_and_a_second_one_is_the_lists_problem() {
    let mut net = Graph::new()
        .then(Verb::Get, "$deltatoken=d1", vec![gone_error()])
        .on(
            Verb::Get,
            "$expand=linkedResources",
            page(&[task("t-1", "Again")], None, Some(DELTA)),
        );
    let mut read = start(token(DELTA, None));
    let got = drive_list(&mut read, &mut net);
    assert_eq!(got.titles(), ["Again"]);
    assert!(got.failed.is_empty() && got.done);
    assert_eq!(net.sent.len(), 2);

    let mut net = Graph::new().on(Verb::Get, "/tasks/delta", gone_error());
    let mut read = start(token(DELTA, None));
    let got = drive_list(&mut read, &mut net);
    assert_eq!(got.failed, [Class::Problem(Problem::Gone)]);
    assert_eq!(
        net.sent.len(),
        2,
        "one restart, then it is the list's problem"
    );

    let mut net = Graph::new().on(
        Verb::Get,
        "/tasks/delta",
        json(
            400,
            &json!({"error": {"code": "syncStateNotFound", "message": "x"}}),
        ),
    );
    let got = drive_list(&mut start(token(DELTA, None)), &mut net);
    assert_eq!(got.failed, [Class::Problem(Problem::Gone)]);
}

#[test]
fn a_list_that_is_not_there_is_the_connections_problem_and_a_throttled_read_waits() {
    let mut net = Graph::new().on(Verb::Get, "/tasks/delta", Reply::Plain(404));
    let got = drive_list(&mut start(None), &mut net);
    assert_eq!(got.failed, [Class::Problem(Problem::Gone)]);

    let mut net = Graph::new().then(
        Verb::Get,
        "/tasks/delta",
        vec![
            Reply::Throttled(429, 11),
            page(&[task("t-1", "One")], None, Some(DELTA)),
        ],
    );
    let got = drive_list(&mut start(None), &mut net);
    assert_eq!(
        got.failed,
        [Class::TryAgain {
            retry_after: Some(11)
        }]
    );
    assert_eq!(got.titles(), ["One"]);
}

#[test]
fn malformed_pages_and_cuts_are_the_servers_problem_or_a_retry_and_a_long_link_is_no_cursor() {
    let mut net = Graph::new().on(
        Verb::Get,
        "/tasks/delta",
        Reply::Json(200, "<html>".to_owned()),
    );
    let got = drive_list(&mut start(None), &mut net);
    assert_eq!(got.failed, [Class::Problem(Problem::Server)]);

    let mut net = Graph::new().on(
        Verb::Get,
        "/tasks/delta",
        Reply::Json(200, json!({"value": []}).to_string()),
    );
    let got = drive_list(&mut start(None), &mut net);
    assert_eq!(
        got.failed,
        [Class::Problem(Problem::Server)],
        "neither link nor delta"
    );

    let long = format!("{DELTA}{}", "z".repeat(CURSOR_MAX));
    let mut net = Graph::new().on(
        Verb::Get,
        "/tasks/delta",
        page(&[task("t-1", "One")], None, Some(&long)),
    );
    let mut read = start(None);
    let got = drive_list(&mut read, &mut net);
    assert!(got.done);
    assert!(
        read.cursor().is_none(),
        "the next read lists the list again"
    );

    let mut net = Graph::new().on(Verb::Get, "/tasks/delta", Reply::Broken(page_text(), 120));
    let got = drive_list(&mut start(None), &mut net);
    assert!(!got.failed.is_empty());
}

fn page_text() -> String {
    json!({"value": [task("t-1", "One"), task("t-2", "Two")], "@odata.deltaLink": DELTA})
        .to_string()
}

#[test]
fn many_tasks_arrive_in_batches_of_the_device_s_size() {
    let tasks: Vec<Value> = (0..45)
        .map(|n| task(&format!("t-{n}"), &format!("Task {n}")))
        .collect();
    let mut net = Graph::new().on(Verb::Get, "/tasks/delta", page(&tasks, None, Some(DELTA)));
    let got = drive_list(&mut start(None), &mut net);
    assert_eq!(got.items.len(), 45);
    assert!(got
        .batches
        .iter()
        .all(|n| *n <= crate::params::K_CONN_BATCH));
}

fn env(now: UnixSecs) -> Env<'static> {
    Env {
        slot: Slot::Task,
        kind: Kind::Microsoft,
        epoch: epoch(),
        zone: "Europe/Berlin",
        now,
        project: None,
        first: false,
    }
}

#[test]
fn a_task_done_longer_ago_than_the_limit_is_read_with_its_moment_and_not_brought_in() {
    let now = UnixSecs::new(secs("2026-11-20T10:00:00Z"));
    let past = i64::try_from(P_CONN_DONE_PAST.get() / 1000).unwrap();
    let mut old = task("t-1", "Old");
    old["status"] = json!("completed");
    old["completedDateTime"] = json!({"dateTime": crate::connect::graph::wire::iso(now.get() - past - 60).unwrap(), "timeZone": "UTC"});
    let mut recent = task("t-2", "Recent");
    recent["status"] = json!("completed");
    recent["completedDateTime"] = json!({"dateTime": crate::connect::graph::wire::iso(now.get() - past + 3600).unwrap(), "timeZone": "UTC"});
    let mut net = Graph::new().on(
        Verb::Get,
        "/tasks/delta",
        page(&[old, recent, task("t-3", "Open")], None, Some(DELTA)),
    );
    let got = drive_list(&mut start(None), &mut net);
    let plans: Vec<bool> = got
        .live()
        .iter()
        .map(|i| matches!(plan(&Device::none(), i, &env(now)), Plan::Create(_)))
        .collect();
    assert_eq!(plans, [false, true, true]);
}

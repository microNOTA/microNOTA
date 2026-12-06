// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Tasks row's reads against a scripted server: one list read by the time of the last read, the lists to choose from, and
//! what the driver is given for the row. Shapes are Google's Tasks reference pages (`fixtures/README.md`).

use super::*;
use crate::connect::conv::Conversation;
use crate::connect::google::tasks::{Lists, Read as TasksRead, ReadSpec as TasksSpec};
use crate::connect::google::{lists, push, read as serve_read, Setup};
use crate::connect::phase::{Puts, ReadAsk};
use crate::connect::run::{Fault, Listing};
use crate::connect::{Chosen, ConnState, Problem, Slot, CURSOR_MAX};

const LIST: &str = "MDEyMzQ1";
const TASKS_PATH: &str = "/tasks/v1/lists/MDEyMzQ1/tasks";

fn read_of(cursor: Option<ReadCursor>) -> TasksRead {
    TasksRead::new(TasksSpec {
        api: Api::tasks().unwrap(),
        list: LIST.to_owned(),
        cursor,
        now: UnixSecs::new(NOW),
    })
    .unwrap()
}

fn tasks_net() -> Google {
    Google::new()
}

fn tasks_page() -> Reply {
    fixture(200, include_str!("fixtures/tasks_page.json"))
}

/// Drives a task read the way the phase does.
fn drive_tasks(read: &mut TasksRead, net: &mut Google) -> Got {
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

fn since(secs: i64) -> Option<ReadCursor> {
    Some(ReadCursor {
        token: None,
        page: None,
        since: Some(secs),
    })
}

fn tasks_json(ids: &[&str]) -> Vec<Value> {
    ids.iter()
        .map(|id| {
            json!({
                "kind": "tasks#task", "id": id, "etag": format!("\"e-{id}\""), "title": format!("Task {id}"),
                "updated": "2026-11-18T09:30:15.000Z", "status": "needsAction",
            })
        })
        .collect()
}

fn tasks_of(items: &[Value], next: Option<&str>) -> Reply {
    let mut page = json!({"kind": "tasks#tasks", "etag": "\"x\"", "items": items});
    if let Some(next) = next {
        page["nextPageToken"] = json!(next);
    }
    ok(&page)
}

#[test]
fn a_read_without_a_cursor_lists_every_live_task_with_the_hidden_and_completed_ones() {
    let mut net = tasks_net().on(Verb::Get, TASKS_PATH, tasks_page());
    let mut read = read_of(None);
    let got = drive_tasks(&mut read, &mut net);
    assert!(got.done && got.failed.is_empty());
    let sent = &net.sent[0];
    assert_eq!(sent.auth, Auth::Bearer);
    assert_eq!(sent.param("showCompleted").as_deref(), Some("true"));
    assert_eq!(sent.param("showHidden").as_deref(), Some("true"));
    assert_eq!(sent.param("showDeleted"), None);
    assert_eq!(sent.param("updatedMin"), None);
    assert_eq!(sent.param("maxResults").as_deref(), Some("50"));
    assert!(sent
        .param("fields")
        .unwrap()
        .starts_with("nextPageToken,items("));
    assert!(read.full());
    let cursor = read.cursor().unwrap();
    assert_eq!(
        (cursor.token, cursor.page, cursor.since),
        (None, None, Some(NOW))
    );
    // the deleted entry is a deletion even in a listing; the live ones are items
    assert_eq!(got.live().len(), 3);
    assert_eq!(got.gone().len(), 1);
}

#[test]
fn a_task_is_mapped_to_the_devices_terms_the_due_a_date_alone_and_the_link_naming_its_list() {
    let mut net = tasks_net().on(Verb::Get, TASKS_PATH, tasks_page());
    let got = drive_tasks(&mut read_of(None), &mut net);
    let milk = got.item("MTIzNDU2Nzg5MDEyMzQ1Njc4OTA");
    assert_eq!(milk.fields.title, "Buy milk");
    assert_eq!(milk.fields.notes, "Two litres, the oat one.");
    assert_eq!(milk.fields.list.as_deref(), Some(LIST));
    let due = milk.fields.due.as_ref().unwrap();
    assert_eq!(due.date, d(2026, 11, 24));
    assert_eq!((due.time, due.zone.as_deref()), (None, None));
    assert!(!milk.fields.done && milk.fields.done_at.is_none());
    assert_eq!(milk.link.version, "\"LTE4OTk5MDQ3NTI\"");
    assert_eq!(milk.link.href.as_deref(), Some(LIST));
    assert_eq!(milk.link.occ, None);
    // 2026-11-18 09:30:15 UTC
    assert_eq!(milk.modified, Some(UnixSecs::new(1_794_994_215)));
    assert_eq!(milk.key, None);
    // no priority, tags or reminders are ever read
    assert_eq!(milk.fields.priority, None);
    assert!(milk.fields.tags.is_empty() && milk.fields.reminders.is_empty());
    let invoice = got.item("QUJDREVGR0hJSktMTU5PUA");
    assert!(invoice.fields.done);
    assert_eq!(invoice.fields.done_at, Some(UnixSecs::new(1_794_931_320)));
    assert_eq!(invoice.fields.due, None);
    // a subtask is a task of its own on the device
    assert_eq!(
        got.item("UVJTVFVWV1hZWjAxMjM0NQ").fields.title,
        "Book the train"
    );
}

fn d(y: u16, m: u8, day: u8) -> CivilDate {
    CivilDate::new(y, m, day).unwrap()
}

#[test]
fn a_read_with_a_cursor_asks_for_the_changes_since_five_minutes_before_it_with_the_deleted_ones() {
    let mut net = tasks_net().on(Verb::Get, TASKS_PATH, tasks_page());
    let last = NOW - 3_600;
    let mut read = read_of(since(last));
    let got = drive_tasks(&mut read, &mut net);
    let sent = &net.sent[0];
    // 2026-11-19 10:55:00 UTC = the last read less five minutes
    assert_eq!(
        sent.param("updatedMin").as_deref(),
        Some("2026-11-19T10:55:00Z")
    );
    assert_eq!(sent.param("showDeleted").as_deref(), Some("true"));
    assert!(!read.full());
    assert_eq!(got.gone().len(), 1);
    assert_eq!(
        got.gone()[0].link.id,
        "ZGVsZXRlZFRhc2swMDAwMQ",
        "a deleted task is a deletion with no address"
    );
    assert_eq!(got.gone()[0].link.href, None);
    assert_eq!(read.cursor().unwrap().since, Some(NOW));
}

#[test]
fn pages_are_followed_by_their_token_and_each_batch_says_where_a_cut_read_goes_on() {
    let first = tasks_of(&tasks_json(&["a1", "a2"]), Some("tok/1"));
    let last = tasks_of(&tasks_json(&["b1"]), None);
    let mut net =
        tasks_net()
            .on(Verb::Get, "pageToken=tok%2F1", last)
            .on(Verb::Get, TASKS_PATH, first);
    let mut read = read_of(since(NOW - 600));
    let got = drive_tasks(&mut read, &mut net);
    assert_eq!(got.titles(), ["Task a1", "Task a2", "Task b1"]);
    assert_eq!(net.sent.len(), 2);
    assert_eq!(net.sent[1].param("pageToken").as_deref(), Some("tok%2F1"));
    // a batch says where the page it came from is: its token and the query it asked (the updatedMin of that time), so a cut
    // read asks that page again
    let first = got.resumes[0].clone().unwrap();
    assert!(first.page.as_deref().unwrap().starts_with("- "));
    let first_place = got.resumes[1].clone().unwrap();
    assert_eq!(first_place.since, Some(NOW));
    assert!(first_place.page.as_deref().unwrap().starts_with("tok%2F1 "));
    assert!(first_place.page.as_deref().unwrap().contains("updatedMin="));
    let mut later = Google::new().on(Verb::Get, TASKS_PATH, tasks_of(&tasks_json(&["b1"]), None));
    let mut resumed = TasksRead::new(TasksSpec {
        api: Api::tasks().unwrap(),
        list: LIST.to_owned(),
        cursor: Some(first_place),
        // a day later: the questions are still the ones of the first try
        now: UnixSecs::new(NOW + 86_400),
    })
    .unwrap();
    let got = drive_tasks(&mut resumed, &mut later);
    assert_eq!(got.titles(), ["Task b1"]);
    assert_eq!(later.sent[0].param("pageToken").as_deref(), Some("tok%2F1"));
    assert_eq!(
        later.sent[0].param("updatedMin").as_deref(),
        Some("2026-11-19T11:45:00Z")
    );
    assert_eq!(resumed.cursor().unwrap().since, Some(NOW));
}

#[test]
fn a_cursor_in_the_middle_of_a_read_is_never_taken_for_a_finished_one() {
    let mut net = tasks_net().on(
        Verb::Get,
        TASKS_PATH,
        tasks_of(&tasks_json(&["a"]), Some("t")),
    );
    let mut read = read_of(None);
    let hosts = hosts();
    loop {
        match read.step() {
            Step::Send(request) => exchange(&mut read, &hosts, &mut net, &request),
            Step::Items(_) => break,
            other => panic!("{other:?}"),
        }
    }
    assert!(
        read.cursor().is_none(),
        "a read cut on its way has no end cursor"
    );
    assert!(read.resume().unwrap().page.is_some());
}

#[test]
fn a_place_too_long_to_keep_is_none_and_the_next_read_starts_over() {
    let token = "t".repeat(CURSOR_MAX + 10);
    let mut net = tasks_net()
        .on(Verb::Get, "pageToken", tasks_of(&tasks_json(&["b"]), None))
        .on(
            Verb::Get,
            TASKS_PATH,
            tasks_of(&tasks_json(&["a"]), Some(&token)),
        );
    let got = drive_tasks(&mut read_of(None), &mut net);
    assert!(got.resumes[0].is_some());
    assert!(got.resumes[1].is_none());
}

#[test]
fn a_cursor_that_does_not_read_lists_everything_again() {
    for bad in [
        ReadCursor::default(),
        ReadCursor {
            page: Some("-".to_owned()),
            since: Some(1),
            ..ReadCursor::default()
        },
        ReadCursor {
            page: Some("tok base".to_owned()),
            since: None,
            ..ReadCursor::default()
        },
    ] {
        let mut net = tasks_net().on(Verb::Get, TASKS_PATH, tasks_of(&[], None));
        let mut read = read_of(Some(bad));
        drive_tasks(&mut read, &mut net);
        assert_eq!(net.sent[0].param("updatedMin"), None);
        assert!(read.full());
    }
}

#[test]
fn an_updated_min_google_no_longer_takes_starts_the_whole_list_once() {
    let gone = Reply::Json(
        410,
        include_str!("fixtures/error_updated_min.json").to_owned(),
    );
    let mut net = tasks_net().then(
        Verb::Get,
        TASKS_PATH,
        vec![gone.clone(), tasks_of(&tasks_json(&["a"]), None)],
    );
    let mut read = read_of(since(NOW - 99_999_999));
    let got = drive_tasks(&mut read, &mut net);
    assert!(got.done);
    assert_eq!(net.sent.len(), 2);
    assert!(net.sent[0].param("updatedMin").is_some());
    assert_eq!(net.sent[1].param("updatedMin"), None);
    assert!(
        read.full(),
        "what was listed without updatedMin names every live task"
    );
    // a second one is the problem Gone
    let mut again = tasks_net().on(Verb::Get, TASKS_PATH, gone);
    let got = drive_tasks(&mut read_of(since(NOW - 99_999_999)), &mut again);
    assert_eq!(got.failed, [Class::Problem(Problem::Gone)]);
}

#[test]
fn a_token_google_refuses_is_the_same_query_without_it_once() {
    let mut net = tasks_net()
        .on(Verb::Get, "pageToken=old", Reply::Plain(400))
        .then(
            Verb::Get,
            TASKS_PATH,
            vec![
                tasks_of(&tasks_json(&["a"]), Some("old")),
                tasks_of(&tasks_json(&["a"]), None),
            ],
        );
    let got = drive_tasks(&mut read_of(None), &mut net);
    assert!(got.done);
    assert_eq!(net.sent.len(), 3);
    assert_eq!(net.sent[2].param("pageToken"), None);
}

#[test]
fn a_limit_that_clears_is_tried_again_and_other_errors_stop_the_read() {
    let mut net = tasks_net().then(
        Verb::Get,
        TASKS_PATH,
        vec![throttled(429, 7), tasks_of(&tasks_json(&["a"]), None)],
    );
    let got = drive_tasks(&mut read_of(None), &mut net);
    assert_eq!(
        got.failed,
        [Class::TryAgain {
            retry_after: Some(7)
        }]
    );
    assert!(got.done);
    for (status, class) in [
        (401, Class::Problem(Problem::Revoked)),
        (404, Class::Problem(Problem::Gone)),
    ] {
        let mut net = tasks_net().on(Verb::Get, TASKS_PATH, Reply::Plain(status));
        let got = drive_tasks(&mut read_of(None), &mut net);
        assert_eq!(got.failed, [class], "{status}");
        assert!(!got.done);
    }
}

#[test]
fn an_unreadable_page_and_a_task_too_big_for_the_device_are_told_apart() {
    let mut net = tasks_net().on(Verb::Get, TASKS_PATH, fixture(200, "<html>"));
    let got = drive_tasks(&mut read_of(None), &mut net);
    assert_eq!(got.failed, [Class::Problem(Problem::Server)]);
    let huge = json!({"id": "big", "etag": "\"1\"", "title": "T", "notes": "x".repeat(70_000), "status": "needsAction"});
    let mut items = tasks_json(&["a"]);
    items.push(huge);
    items.extend(tasks_json(&["z"]));
    let mut net = tasks_net().on(Verb::Get, TASKS_PATH, tasks_of(&items, None));
    let got = drive_tasks(&mut read_of(None), &mut net);
    assert!(got.done);
    assert_eq!(got.titles(), ["Task a", "Task z"]);
    assert_eq!(got.refused, [("big".to_owned(), Reason::TooLong)]);
    // an entry with no id is no task
    let mut net = tasks_net().on(
        Verb::Get,
        TASKS_PATH,
        tasks_of(&[json!({"title": "x"})], None),
    );
    assert!(drive_tasks(&mut read_of(None), &mut net).items.is_empty());
}

#[test]
fn a_cut_answer_is_tried_again_and_a_full_batch_goes_on_as_one() {
    let ids: Vec<String> = (0..25).map(|i| format!("t{i:02}")).collect();
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let mut net = tasks_net().then(
        Verb::Get,
        TASKS_PATH,
        vec![
            Reply::Net(NetKind::Lost),
            tasks_of(&tasks_json(&refs), None),
        ],
    );
    let got = drive_tasks(&mut read_of(None), &mut net);
    assert!(got.done);
    assert_eq!(got.failed.len(), 1);
    assert_eq!(got.batches, [20, 5]);
}

// ---- the lists

fn list_task_lists(net: &mut Google) -> Result<Vec<(String, String)>, Fault> {
    let mut found = Lists::new(Api::tasks().unwrap()).unwrap();
    let hosts = hosts();
    loop {
        match found.step() {
            Step::Send(request) => exchange(&mut found, &hosts, net, &request),
            Step::Failed(Class::TryAgain { .. }) => {}
            Step::Failed(_) | Step::Done => break,
            other => panic!("{other:?}"),
        }
    }
    found
        .lists()
        .map(|l| l.into_iter().map(|c| (c.id, c.name)).collect())
}

#[test]
fn the_task_lists_are_offered_in_the_accounts_order_under_their_titles() {
    let mut net = Google::new().on(
        Verb::Get,
        "/tasks/v1/users/@me/lists",
        fixture(200, include_str!("fixtures/task_lists.json")),
    );
    assert_eq!(
        list_task_lists(&mut net).unwrap(),
        [
            (LIST.to_owned(), "My Tasks".to_owned()),
            ("UHJvamVjdFg".to_owned(), "Garden".to_owned())
        ]
    );
    let sent = &net.sent[0];
    assert_eq!(sent.auth, Auth::Bearer);
    assert!(sent.path.starts_with("/tasks/v1/users/@me/lists?"));
    assert!(sent.param("fields").unwrap().contains("title"));
}

#[test]
fn list_pages_are_followed_and_entries_without_an_id_or_a_title_are_passed_by() {
    let first = ok(&json!({
        "items": [{"id": "a", "title": "A"}, {"title": "no id"}, {"id": "c"}],
        "nextPageToken": "n/1",
    }));
    let second = ok(&json!({"items": [{"id": "b", "title": "B"}]}));
    let mut net = Google::new().on(Verb::Get, "pageToken=n%2F1", second).on(
        Verb::Get,
        "/users/@me/lists",
        first,
    );
    let found = list_task_lists(&mut net).unwrap();
    assert_eq!(
        found,
        [
            ("a".to_owned(), "A".to_owned()),
            ("b".to_owned(), "B".to_owned())
        ]
    );
}

#[test]
fn a_list_that_cannot_be_read_is_a_fault_with_its_class() {
    let mut net = Google::new().on(Verb::Get, "/users/@me/lists", Reply::Plain(401));
    let fault = list_task_lists(&mut net).unwrap_err();
    assert_eq!(fault.class, Class::Problem(Problem::Revoked));
    assert_eq!(fault.status, Some(401));
}

// ---- the arms

fn setup(slot: Slot) -> Setup {
    let settings = ConnSettings::new(Kind::Google, epoch());
    let mut state = ConnState::new(Kind::Google, epoch(), UnixSecs::new(NOW));
    state.cal = Some(Chosen {
        id: CAL.to_owned(),
        name: "Team".to_owned(),
    });
    Setup::new(slot, &settings, &state, "Europe/Berlin", UnixSecs::new(NOW)).unwrap()
}

#[test]
fn the_tasks_row_has_all_three_arms_on_the_tasks_host() {
    let task = setup(Slot::Task);
    assert_eq!(task.api.host().name(), crate::connect::google::TASKS_HOST);
    assert_eq!(
        setup(Slot::Cal).api.host().name(),
        crate::connect::google::API_HOST
    );
    let hosts = Setup::hosts(&ConnSettings::new(Kind::Google, epoch())).unwrap();
    assert!(hosts.allows(task.api.host()));
    assert!(push(&task, Puts::new()).is_some());
    assert!(lists(&task).is_some());
    // a read names its list; without one there is nothing to read
    assert!(serve_read(&task, &ReadAsk::default()).is_none());
    let ask = ReadAsk::new(None, Some(LIST.to_owned()));
    assert!(serve_read(&task, &ask).is_some());
}

#[test]
fn a_read_by_the_order_of_a_setup_ends_with_the_cursor_and_the_fullness_of_it() {
    let task = setup(Slot::Task);
    let mut net = Google::new().on(Verb::Get, TASKS_PATH, tasks_of(&tasks_json(&["a"]), None));
    let hosts = hosts();
    for (ask, full) in [
        (ReadAsk::new(None, Some(LIST.to_owned())), true),
        (ReadAsk::new(since(NOW - 60), Some(LIST.to_owned())), false),
    ] {
        let mut reading = serve_read(&task, &ask).unwrap();
        loop {
            match reading.step() {
                Step::Send(request) => exchange(&mut *reading, &hosts, &mut net, &request),
                Step::Items(_) => {}
                Step::Done => break,
                other => panic!("{other:?}"),
            }
        }
        let end = reading.finished();
        assert_eq!(end.full, full);
        assert_eq!(end.cursor.map(|c| c.since), Some(Some(NOW)));
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The Tasks row of Google end to end in the `World`, over `FakeGoogle`'s HTTP: lists, tasks and their fields: the default list
//! and the lists of projects, a project made on the device, the fields Google Tasks holds (and the ones it does not), done and
//! reopen with a task completed in one of Google's own apps, conflicts, deletes, the first read that links, and what Disconnect
//! leaves. The pending creates (a task has no id of ours) are in `app_conn_google.rs`.

mod common;

use common::google::*;
use common::org::{agenda_of, project_op, reminded, reminder_utc, task_in_op, task_named, task_op};
use nota_core::agenda::journal::Op;
use nota_core::connect::conv::Verb;
use nota_core::connect::{First, ListChoice, Slot};
use nota_core::web::ConnAsk;
use nota_sim::connect::google::{Route, Task};
use nota_sim::World;

const MONDAY: i64 = common::org::MONDAY;

fn row_of(world: &World, title: &str) -> nota_core::agenda::journal::TaskRow {
    let task = task_named(world, title).expect("the task");
    nota_core::agenda::journal::TaskRow::of(agenda_of(world), &task)
}

fn server_task(world: &World, list: &str, title: &str) -> Task {
    let google = google_of(world);
    google
        .task_ids(list)
        .into_iter()
        .filter(|id| !google.is_deleted_task(list, id))
        .filter_map(|id| google.task(list, &id).cloned())
        .find(|t| t.title == title)
        .unwrap_or_else(|| panic!("no task {title}"))
}

fn id_of(world: &World, list: &str, title: &str) -> String {
    let google = google_of(world);
    google
        .task_ids(list)
        .into_iter()
        .find(|id| {
            !google.is_deleted_task(list, id) && google.task(list, id).unwrap().title == title
        })
        .unwrap_or_else(|| panic!("no task {title}"))
}

/// The device with a second list `Work` for project 2.
fn two_lists(
    ops: Vec<Op>,
    fill: impl FnOnce(&mut nota_sim::connect::FakeGoogle, &str, &str),
) -> (World, String, String) {
    let mut work = String::new();
    let (world, _, list) = signed(
        std::iter::once(project_op(2, "Work")).chain(ops),
        |google, _, list| {
            work = google.add_list("Work");
            fill(google, list, &work);
        },
        First::Send,
    );
    let mut state = world.app.conn_state(Slot::Task).unwrap().clone();
    state.lists.push(ListChoice {
        id: work.clone(),
        name: "Work".to_owned(),
        project: 2,
        default: false,
        cursor: None,
    });
    let world = persist(world, [(Slot::Task, state)]);
    (world, list, work)
}

#[test]
fn and_815_tasks_go_both_ways_through_the_default_list_which_is_inbox() {
    let (mut world, _, list) = signed(
        [task_op(1, "Buy milk", None)],
        |google, _, list| {
            google.add_task(list, Task::new("Pay rent"));
        },
        First::Send,
    );
    page(&mut world);
    assert_eq!(server_tasks(&world, &list), ["Buy milk", "Pay rent"]);
    assert_eq!(task_titles(&world), ["Buy milk", "Pay rent"]);
    assert_eq!(row_of(&world, "Pay rent").body.project_id, 1, "Inbox");
}

#[test]
fn a_task_of_a_project_is_in_that_projects_list_and_a_task_moved_there_changes_project() {
    let (mut world, list, work) = two_lists(
        vec![task_in_op(2, "Report", 2), task_op(1, "Buy milk", None)],
        |google, list, _| {
            google.add_task(list, Task::new("Call Anna"));
        },
    );
    page(&mut world);
    assert_eq!(server_tasks(&world, &work), ["Report"]);
    assert_eq!(server_tasks(&world, &list), ["Buy milk", "Call Anna"]);

    // the other side moves Call Anna to Work (the app deletes it in one list and makes it in the other): one task on the device,
    // in the project of the list it is in now
    google_mut(&mut world).advance(600);
    let id = id_of(&world, &list, "Call Anna");
    google_mut(&mut world).remove_task(&list, &id);
    google_mut(&mut world).add_task(&work, Task::new("Call Anna"));
    sync_long(&mut world);
    sync_long(&mut world);
    assert_eq!(row_of(&world, "Call Anna").body.project_id, 2);
    assert_eq!(task_titles(&world), ["Buy milk", "Call Anna", "Report"]);

    // the device moves Buy milk to Work: the task is made in Work and deleted from Inbox's list, nothing else
    google_mut(&mut world).forget_requests();
    common::dav::edit_task(&mut world, "Buy milk", |row| row.body.project_id = 2);
    sync_long(&mut world);
    assert_eq!(
        server_tasks(&world, &work),
        ["Buy milk", "Call Anna", "Report"]
    );
    assert!(server_tasks(&world, &list).is_empty());
    assert_eq!(
        task_titles(&world).len(),
        3,
        "nothing doubled on the device"
    );
    let creates = google_of(&world)
        .of(Route::Tasks)
        .into_iter()
        .filter(|s| s.verb == Verb::Post)
        .count();
    assert_eq!(creates, 1, "one create");
    assert!(agenda_of(&world).tasks().all(|t| t.link.is_some()));
}

#[test]
fn a_project_made_on_the_device_creates_a_list() {
    let (mut world, _, list) = signed(
        [project_op(3, "Errands"), task_in_op(5, "Post the card", 3)],
        |_, _, _| {},
        First::Send,
    );
    page(&mut world);
    let google = google_of(&world);
    let lists = google.list_ids();
    assert_eq!(
        lists.len(),
        2,
        "a list for the project beside the default one"
    );
    let made = lists
        .into_iter()
        .find(|id| *id != list)
        .expect("the new list");
    assert_eq!(google.list_title(&made), Some("Errands"));
    assert_eq!(server_tasks(&world, &made), ["Post the card"]);
}

#[test]
fn title_notes_and_due_date_go_out_and_what_google_cannot_hold_stays_here() {
    let Op::TaskSet { mut task } = reminded(
        task_op(1, "Buy milk", Some(("2025-10-10", Some("14:30")))),
        vec![reminder_utc("2025-10-10", "08:00")],
    ) else {
        panic!("a task");
    };
    task.body.description = "Two litres".to_owned();
    task.body.priority = 4;
    let (mut world, _, list) = signed([Op::TaskSet { task }], |_, _, _| {}, First::Send);
    page(&mut world);
    let milk = server_task(&world, &list, "Buy milk");
    assert_eq!(milk.notes, "Two litres");
    assert_eq!(milk.due.as_deref(), Some("2025-10-10"), "the date, no time");
    let body = google_of(&world)
        .of(Route::Tasks)
        .into_iter()
        .find(|s| s.verb == Verb::Post)
        .and_then(|s| s.json())
        .expect("a create");
    let mut keys: Vec<&str> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["due", "notes", "status", "title"],
        "no priority, tags or reminders, no id"
    );
    assert_eq!(body["due"], "2025-10-10T00:00:00.000Z");
    // the other side's coarser value changes nothing here: the due time, the priority and the reminder stay
    let id = id_of(&world, &list, "Buy milk");
    google_mut(&mut world).advance(600);
    google_mut(&mut world).edit_task(&list, &id, |t| t.title = "Buy oat milk".to_owned());
    sync_long(&mut world);
    let row = row_of(&world, "Buy oat milk");
    assert_eq!(row.body.due_time.as_deref(), Some("14:30"));
    assert_eq!(row.body.priority, 4);
    assert_eq!(row.body.reminders.len(), 1);
    // but the date moved on the other side is taken, and the time stays
    google_mut(&mut world).advance(600);
    google_mut(&mut world).edit_task(&list, &id, |t| t.due = Some("2025-10-12".to_owned()));
    sync_long(&mut world);
    let row = row_of(&world, "Buy oat milk");
    assert_eq!(row.body.due_date.as_deref(), Some("2025-10-12"));
    assert_eq!(row.body.due_time.as_deref(), Some("14:30"));
}

#[test]
fn a_task_of_google_comes_with_its_notes_and_date() {
    let (mut world, _, _) = signed(
        [],
        |google, _, list| {
            google.add_task(
                list,
                Task::new("File the report")
                    .with_notes("Two copies")
                    .with_due("2025-10-11"),
            );
        },
        First::Send,
    );
    page(&mut world);
    let row = row_of(&world, "File the report");
    assert_eq!(row.body.due_date.as_deref(), Some("2025-10-11"));
    assert_eq!(row.body.due_time, None);
    assert_eq!(
        row.body.description,
        "Two litres".replace("Two litres", "Two copies")
    );
    assert_eq!(row.body.priority, 0);
    assert!(row.body.reminders.is_empty() && row.body.labels.is_empty());
}

#[test]
fn done_and_reopen_go_both_ways_and_a_task_completed_in_googles_own_app_is_done_here() {
    let (mut world, _, list) = signed(
        [
            task_op(1, "Buy milk", None),
            task_op(2, "Call Anna", None),
            task_op(3, "Pay rent", None),
        ],
        |_, _, _| {},
        First::Send,
    );
    page(&mut world);
    sync_long(&mut world);
    sync_long(&mut world);
    // done on the device
    let milk = task_named(&world, "Buy milk").unwrap();
    common::dav::page(
        &mut world,
        nota_core::agenda::edit::Edit::TaskDone {
            id: milk.id,
            seen: milk.changed,
            done: true,
        },
    );
    sync_long(&mut world);
    let done = server_task(&world, &list, "Buy milk");
    assert_eq!(done.status, "completed");
    assert!(done.completed.is_some(), "the time it happened");
    // reopened on the other side
    let id = id_of(&world, &list, "Buy milk");
    google_mut(&mut world).advance(3_600);
    google_mut(&mut world).edit_task(&list, &id, |t| {
        t.status = "needsAction".to_owned();
        t.completed = None;
    });
    sync_long(&mut world);
    assert!(!task_named(&world, "Buy milk").unwrap().done, "reopened");
    // done on the other side through the API
    let id = id_of(&world, &list, "Call Anna");
    google_mut(&mut world).advance(3_600);
    google_mut(&mut world).edit_task(&list, &id, |t| {
        t.status = "completed".to_owned();
        t.completed = Some(MONDAY * 1_000 + 7_200_000);
    });
    sync_long(&mut world);
    let anna = task_named(&world, "Call Anna").unwrap();
    assert!(anna.done);
    assert!(anna
        .done_at
        .is_some_and(|at| at >= nota_core::time::UnixSecs::new(MONDAY)));
    // completed in one of Google's own apps, which hides it from the API's default list
    let id = id_of(&world, &list, "Pay rent");
    google_mut(&mut world).advance(3_600);
    assert!(google_mut(&mut world).complete_task_first_party(&list, &id));
    sync_long(&mut world);
    assert!(
        task_named(&world, "Pay rent").is_some_and(|t| t.done),
        "done, not deleted"
    );
    assert_eq!(task_titles(&world).len(), 3);
}

#[test]
fn a_change_on_both_sides_is_won_by_the_later_one_and_a_delete_counts() {
    let (mut world, _, list) = signed(
        [
            task_op(1, "Buy milk", None),
            task_op(2, "Call Anna", None),
            task_op(3, "Pay rent", None),
        ],
        |_, _, _| {},
        First::Send,
    );
    page(&mut world);
    sync_long(&mut world);
    sync_long(&mut world);
    // Call Anna: the device changes it after the other side did
    let id = id_of(&world, &list, "Call Anna");
    google_mut(&mut world).edit_task(&list, &id, |t| t.title = "Call Anna (server)".to_owned());
    common::dav::edit_task(&mut world, "Call Anna", |row| {
        row.body.title = "Call Anna (device)".to_owned();
    });
    // Pay rent: deleted on the other side, changed on the device later
    let id = id_of(&world, &list, "Pay rent");
    google_mut(&mut world).remove_task(&list, &id);
    common::dav::edit_task(&mut world, "Pay rent", |row| {
        row.body.description = "Transfer".to_owned();
    });
    // Buy milk: the other side changes it after the device did
    common::dav::edit_task(&mut world, "Buy milk", |row| {
        row.body.title = "Buy milk (device)".to_owned();
    });
    let id = id_of(&world, &list, "Buy milk");
    google_mut(&mut world).advance(3_600);
    google_mut(&mut world).edit_task(&list, &id, |t| t.title = "Buy milk (server)".to_owned());
    sync_long(&mut world);
    sync_long(&mut world);
    sync_long(&mut world);
    assert_eq!(
        server_tasks(&world, &list),
        ["Buy milk (server)", "Call Anna (device)", "Pay rent"],
        "the later change wins as a whole item, and the device's change brings back the deleted task"
    );
    assert_eq!(
        task_titles(&world),
        ["Buy milk (server)", "Call Anna (device)", "Pay rent"]
    );
}

#[test]
fn a_delete_on_either_side_deletes_the_item_on_the_other() {
    let (mut world, _, list) = signed(
        [task_op(1, "Buy milk", None), task_op(2, "Call Anna", None)],
        |_, _, _| {},
        First::Send,
    );
    page(&mut world);
    sync_long(&mut world);
    sync_long(&mut world);
    common::dav::page_delete_task(&mut world, "Buy milk");
    let id = id_of(&world, &list, "Call Anna");
    google_mut(&mut world).remove_task(&list, &id);
    sync_long(&mut world);
    sync_long(&mut world);
    assert!(server_tasks(&world, &list).is_empty());
    assert!(task_titles(&world).is_empty());
}

#[test]
fn the_first_read_links_instead_of_doubling() {
    let (mut world, _, list) = signed(
        [task_op(1, "Call Anna", None), task_op(2, "Buy milk", None)],
        |google, _, list| {
            google.add_task(
                list,
                Task::new("Call Anna").with_notes("from the other side"),
            );
        },
        First::Send,
    );
    page(&mut world);
    assert_eq!(
        server_tasks(&world, &list),
        ["Buy milk", "Call Anna"],
        "one Call Anna on the server"
    );
    assert_eq!(
        task_titles(&world),
        ["Buy milk", "Call Anna"],
        "one on the device"
    );
    assert!(agenda_of(&world).tasks().all(|t| t.link.is_some()));
}

#[test]
fn disconnect_leaves_every_item_unlinked_and_deletes_nothing_there() {
    let (mut world, _, list) = signed(
        [task_op(1, "Buy milk", None)],
        |google, _, list| {
            google.add_task(list, Task::new("Pay rent"));
        },
        First::Send,
    );
    page(&mut world);
    assert_eq!(task_titles(&world), ["Buy milk", "Pay rent"]);
    for slot in [Slot::Task, Slot::Cal] {
        let reply = ask(
            &mut world,
            |ticket| nota_core::web::WebEvent::Conn {
                ticket,
                slot,
                ask: ConnAsk::Disconnect,
            },
            30_000,
        );
        assert_eq!(reply, Some(nota_core::web::WebReply::Saved));
    }
    assert!(world.app.connection(Slot::Task).is_none());
    assert!(
        world.conn_secrets.iter().all(Option::is_none),
        "the secrets are gone"
    );
    assert_eq!(
        task_titles(&world),
        ["Buy milk", "Pay rent"],
        "every item stays"
    );
    assert!(
        agenda_of(&world).tasks().all(|t| t.link.is_none()),
        "unlinked"
    );
    assert_eq!(
        server_tasks(&world, &list),
        ["Buy milk", "Pay rent"],
        "nothing deleted there"
    );
    assert_eq!(
        google_of(&world)
            .of(Route::Task)
            .iter()
            .filter(|s| s.verb == Verb::Delete)
            .count(),
        0
    );
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The Tasks row of Microsoft end to end in the `World`: lists, tasks and their fields: the default list and the lists of
//! projects, a project made on the device, the fields To Do holds, what stays on the device, done and reopen, conflicts,
//! deletes, the first read that links, and what Disconnect leaves.

mod common;

use common::graph::*;
use common::org::{agenda_of, project_op, reminded, reminder_utc, task_in_op, task_named, task_op};
use nota_core::agenda::journal::Op;
use nota_core::connect::{First, ListChoice, Slot};
use nota_core::time::UnixSecs;
use nota_core::web::ConnAsk;
use nota_sim::connect::graph::{Route, Task};
use nota_sim::World;

const MONDAY: i64 = common::org::MONDAY;

fn row_of(world: &World, title: &str) -> nota_core::agenda::journal::TaskRow {
    let task = task_named(world, title).expect("the task");
    nota_core::agenda::journal::TaskRow::of(agenda_of(world), &task)
}

fn server_task(world: &World, list: &str, title: &str) -> Task {
    let graph = graph_of(world);
    graph
        .task_ids(list)
        .into_iter()
        .filter_map(|id| graph.task(list, &id).cloned())
        .find(|t| t.title == title)
        .unwrap_or_else(|| panic!("no task {title}"))
}

/// The device with a second list `Work` for project 2.
fn two_lists(
    ops: Vec<Op>,
    fill: impl FnOnce(&mut nota_sim::connect::FakeGraph, &str, &str),
) -> (World, String, String) {
    let mut work = String::new();
    let (world, _, list) = signed(
        std::iter::once(project_op(2, "Work")).chain(ops),
        |graph, _, list| {
            work = graph.add_list("Work");
            fill(graph, list, &work);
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
        |graph, _, list| {
            graph.add_task(list, Task::new("Pay rent"));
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
        |graph, list, _| {
            graph.add_task(list, Task::new("Call Anna"));
        },
    );
    page(&mut world);
    assert_eq!(server_tasks(&world, &work), ["Report"]);
    assert_eq!(server_tasks(&world, &list), ["Buy milk", "Call Anna"]);

    // the other side moves Call Anna to Work: the task changes project on the device
    let id = graph_of(&world)
        .task_ids(&list)
        .into_iter()
        .find(|id| graph_of(&world).task(&list, id).unwrap().title == "Call Anna")
        .unwrap();
    graph_mut(&mut world).set_now(MONDAY + 600);
    graph_mut(&mut world).move_task(&list, &work, &id).unwrap();
    sync_long(&mut world);
    assert_eq!(row_of(&world, "Call Anna").body.project_id, 2);
    assert_eq!(task_titles(&world), ["Buy milk", "Call Anna", "Report"]);
    assert_eq!(server_tasks(&world, &work), ["Call Anna", "Report"]);

    // the device moves Buy milk to Work: it moves on the other side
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
}

#[test]
fn a_project_made_on_the_device_creates_a_list_and_a_rename_follows() {
    let (mut world, _, list) = signed(
        [project_op(3, "Errands"), task_in_op(5, "Post the card", 3)],
        |_, _, _| {},
        First::Send,
    );
    page(&mut world);
    let graph = graph_of(&world);
    let lists = graph.list_ids();
    assert_eq!(
        lists.len(),
        2,
        "a list for the project beside the default one"
    );
    let made = lists
        .into_iter()
        .find(|id| *id != list)
        .expect("the new list");
    assert_eq!(graph.list_name(&made), Some("Errands"));
    assert_eq!(server_tasks(&world, &made), ["Post the card"]);
}

#[test]
fn title_notes_due_date_priority_and_the_first_reminder_go_where_to_do_holds_them() {
    let Op::TaskSet { mut task } = reminded(
        task_op(1, "Buy milk", Some(("2025-10-10", None))),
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
    assert_eq!(milk.importance, "high", "priority 4 is high");
    assert_eq!(
        milk.due.as_ref().map(|(d, _)| d.as_str()),
        Some("2025-10-10")
    );
    assert!(milk.reminder.is_some(), "the first reminder");
    assert!(
        milk.external_id().is_some_and(|key| !key.is_empty()),
        "the key"
    );
}

#[test]
fn a_read_never_coarsens_what_to_do_cannot_hold() {
    let Op::TaskSet { mut task } = task_op(1, "Buy milk", Some(("2025-10-10", None))) else {
        panic!("a task");
    };
    task.body.priority = 4;
    let (mut world, _, list) = signed([Op::TaskSet { task }], |_, _, _| {}, First::Send);
    page(&mut world);
    assert_eq!(server_task(&world, &list, "Buy milk").importance, "high");
    // the other side changes the title; the device's finer priority stays
    let id = graph_of(&world).task_ids(&list).remove(0);
    graph_mut(&mut world).set_now(MONDAY + 600);
    graph_mut(&mut world).edit_task(&list, &id, |t| t.title = "Buy oat milk".to_owned());
    sync_long(&mut world);
    let row = row_of(&world, "Buy oat milk");
    assert_eq!(row.body.priority, 4, "high on the other side, 4 here");
    // the other side's own change of the level is taken
    graph_mut(&mut world).set_now(MONDAY + 1_200);
    graph_mut(&mut world).edit_task(&list, &id, |t| t.importance = "low".to_owned());
    sync_long(&mut world);
    assert!(row_of(&world, "Buy oat milk").body.priority < 4);
}

#[test]
fn and_820_done_and_reopen_go_both_ways_with_the_time_where_to_do_keeps_it() {
    let (mut world, _, list) = signed(
        [task_op(1, "Buy milk", None), task_op(2, "Call Anna", None)],
        |_, _, _| {},
        First::Send,
    );
    page(&mut world);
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
    let id = graph_of(&world)
        .task_ids(&list)
        .into_iter()
        .find(|id| graph_of(&world).task(&list, id).unwrap().title == "Buy milk")
        .unwrap();
    graph_mut(&mut world).set_now(MONDAY + 3_600);
    graph_mut(&mut world).edit_task(&list, &id, |t| {
        t.status = "notStarted".to_owned();
        t.completed = None;
    });
    sync_long(&mut world);
    assert!(!task_named(&world, "Buy milk").unwrap().done, "reopened");
    // done on the other side, at a time
    let id = graph_of(&world)
        .task_ids(&list)
        .into_iter()
        .find(|id| graph_of(&world).task(&list, id).unwrap().title == "Call Anna")
        .unwrap();
    graph_mut(&mut world).set_now(MONDAY + 7_200);
    graph_mut(&mut world).edit_task(&list, &id, |t| t.status = "completed".to_owned());
    sync_long(&mut world);
    let anna = task_named(&world, "Call Anna").unwrap();
    assert!(anna.done);
    assert!(anna.done_at.is_some_and(|at| at >= UnixSecs::new(MONDAY)));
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
    // the first read came before the creates: one more turn puts the delta position after them
    sync_long(&mut world);
    let id_of = |world: &World, title: &str| {
        graph_of(world)
            .task_ids(&list)
            .into_iter()
            .find(|id| graph_of(world).task(&list, id).unwrap().title == title)
            .unwrap()
    };
    // Buy milk: the other side changes it after the device did
    common::dav::edit_task(&mut world, "Buy milk", |row| {
        row.body.title = "Buy milk (device)".to_owned();
    });
    let id = id_of(&world, "Buy milk");
    graph_mut(&mut world).set_now(MONDAY + 3_600);
    graph_mut(&mut world).edit_task(&list, &id, |t| t.title = "Buy milk (server)".to_owned());
    // Call Anna: the device changes it after the other side did
    let id = id_of(&world, "Call Anna");
    graph_mut(&mut world).set_now(MONDAY);
    graph_mut(&mut world).edit_task(&list, &id, |t| t.title = "Call Anna (server)".to_owned());
    common::dav::edit_task(&mut world, "Call Anna", |row| {
        row.body.title = "Call Anna (device)".to_owned();
    });
    // Pay rent: deleted on the other side, changed on the device later
    let id = id_of(&world, "Pay rent");
    graph_mut(&mut world).remove_task(&list, &id);
    common::dav::edit_task(&mut world, "Pay rent", |row| {
        row.body.description = "Transfer".to_owned();
    });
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
    // the first read came before the creates: one more turn puts the delta position after them
    sync_long(&mut world);
    common::dav::page_delete_task(&mut world, "Buy milk");
    let id = graph_of(&world)
        .task_ids(&list)
        .into_iter()
        .find(|id| graph_of(&world).task(&list, id).unwrap().title == "Call Anna")
        .unwrap();
    graph_mut(&mut world).remove_task(&list, &id);
    sync_long(&mut world);
    assert!(server_tasks(&world, &list).is_empty());
    assert!(task_titles(&world).is_empty());
}

#[test]
fn the_first_read_links_instead_of_doubling() {
    let (mut world, _, list) = signed(
        [task_op(1, "Call Anna", None), task_op(2, "Buy milk", None)],
        |graph, _, list| {
            graph.add_task(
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
        |graph, _, list| {
            graph.add_task(list, Task::new("Pay rent"));
        },
        First::Send,
    );
    page(&mut world);
    assert_eq!(task_titles(&world), ["Buy milk", "Pay rent"]);
    for slot in [Slot::Task, Slot::Cal] {
        let reply = conn(&mut world, slot, ConnAsk::Disconnect);
        assert_eq!(reply, Some(nota_core::web::WebReply::Saved));
        world.run_for(nota_sim::ms(5_000));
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
        graph_of(&world)
            .of(Route::Task)
            .iter()
            .filter(|s| s.verb == nota_core::connect::conv::Verb::Delete)
            .count(),
        0
    );
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! CalDAV tasks end to end in the `World`: the mapping of tasks, projects and lists.

mod common;

use common::conn::{session, EDITED, SYNCED};
use common::dav::{
    again, body, dav, dav_mut, edit_task, page, page_delete_task, server, summaries, task_list,
    tasks_device, utc,
};
use common::org::{agenda_of, project_op, task_in_op, task_named, task_op};
use nota_core::agenda::journal::Op;
use nota_core::connect::conv::Verb;
use nota_core::connect::Slot;
use nota_sim::connect::{sample_todo, Fault, Target};

fn milk_world() -> nota_sim::World {
    let mut world = tasks_device(server(), None, vec![task_op(1, "Buy milk", None)]);
    session(&mut world);
    world
}

fn todo(uid: &str, summary: &str, extra: &str) -> String {
    sample_todo(uid, summary).replace("END:VTODO", &format!("{extra}END:VTODO"))
}

#[test]
fn tasks_go_to_the_list_of_their_project_and_each_list_comes_back() {
    let mut dav_ = server();
    dav_.put("tasks", "rent.ics", &sample_todo("rent", "Pay rent"));
    dav_.put("work", "plan.ics", &sample_todo("plan", "Plan the week"));
    let mut world = tasks_device(
        dav_,
        None,
        vec![task_op(1, "Buy milk", None), task_in_op(2, "Report", 2)],
    );
    session(&mut world);
    assert_eq!(
        task_list(&world),
        [
            "Buy milk (1)",
            "Pay rent (1)",
            "Plan the week (2)",
            "Report (2)"
        ]
    );
    assert_eq!(summaries(&world, "tasks"), ["Buy milk", "Pay rent"]);
    assert_eq!(summaries(&world, "work"), ["Plan the week", "Report"]);
}

#[test]
fn a_link_holds_the_uid_the_tag_as_sent_and_the_address_as_sent() {
    let world = milk_world();
    let task = task_named(&world, "Buy milk").unwrap();
    let link = task.link.expect("linked");
    let agenda = agenda_of(&world);
    let name = "n3f9a1c22t1.ics";
    let stored = dav(&world).object("tasks", name).expect("on the server");
    assert_eq!(
        agenda.text(link.id),
        "n3f9a1c22t1",
        "the UID is the create key"
    );
    assert_eq!(agenda.text(link.version), stored.etag);
    assert_eq!(
        agenda.text(link.href),
        dav(&world).object_path("tasks", name)
    );
    assert_eq!(agenda.text(link.occ), "", "a task has no occurrence");
}

#[test]
fn a_task_changed_on_either_side_goes_to_the_other() {
    let mut world = milk_world();
    edit_task(&mut world, "Buy milk", |row| {
        row.body.title = "Buy oat milk".to_owned()
    });
    again(&mut world);
    assert_eq!(summaries(&world, "tasks"), ["Buy oat milk"]);
    let (name, stored) = {
        let dav = dav(&world);
        let name = dav.names("tasks").remove(0);
        let etag = dav.object("tasks", &name).unwrap().etag.clone();
        (name, etag)
    };
    // the other user changes it
    let data = body(&world, "tasks", &name).replace("Buy oat milk", "Buy goat milk");
    dav_mut(&mut world).put("tasks", &name, &data);
    assert_ne!(stored, dav(&world).object("tasks", &name).unwrap().etag);
    again(&mut world);
    assert_eq!(task_list(&world), ["Buy goat milk (1)"]);
}

#[test]
fn a_task_done_longer_ago_than_the_limit_is_not_brought_to_the_device() {
    let mut dav_ = server();
    let done =
        |uid: &str, at: &str| todo(uid, uid, &format!("STATUS:COMPLETED\r\nCOMPLETED:{at}\r\n"));
    dav_.put("tasks", "old.ics", &done("Old", "20240101T100000Z"));
    dav_.put("tasks", "recent.ics", &done("Recent", "20251004T100000Z"));
    let mut world = tasks_device(dav_, None, vec![]);
    session(&mut world);
    assert_eq!(task_list(&world), ["Recent (1)"]);
}

#[test]
fn a_task_moved_to_another_project_moves_to_that_list_and_is_still_one_task() {
    let mut world = milk_world();
    edit_task(&mut world, "Buy milk", |row| row.body.project_id = 2);
    again(&mut world);
    assert!(
        dav(&world).names("tasks").is_empty(),
        "gone from Inbox's list"
    );
    assert_eq!(summaries(&world, "work"), ["Buy milk"]);
    let name = dav(&world).names("work").remove(0);
    assert!(body(&world, "work", &name).contains("UID:n3f9a1c22t1"));
    assert_eq!(task_list(&world), ["Buy milk (2)"]);
    let link = task_named(&world, "Buy milk").unwrap().link.unwrap();
    assert_eq!(
        agenda_of(&world).text(link.href),
        dav(&world).object_path("work", &name)
    );
    // and nothing comes back on the next turn
    again(&mut world);
    assert_eq!(task_list(&world), ["Buy milk (2)"]);
    assert!(dav(&world).names("tasks").is_empty());
}

#[test]
fn a_task_moved_to_another_list_on_the_server_moves_to_that_project() {
    let mut world = milk_world();
    let name = dav(&world).names("tasks").remove(0);
    let data = body(&world, "tasks", &name);
    dav_mut(&mut world).remove("tasks", &name);
    dav_mut(&mut world).put("work", &name, &data);
    again(&mut world);
    assert_eq!(
        task_list(&world),
        ["Buy milk (2)"],
        "the same task, in Work"
    );
    assert_eq!(dav(&world).names("work").len(), 1);
    assert!(dav(&world).names("tasks").is_empty());
    let _ = (
        Op::default_source,
        SYNCED,
        EDITED,
        project_op,
        utc,
        Slot::Cal,
        Verb::Put,
        Fault::Ok,
        Target::Any,
        page_delete_task,
    );
}

fn project_row(n: u32, title: &str, changed: i64) -> Op {
    let Op::ProjectSet { mut project } = project_op(n, title) else {
        unreachable!("a project op");
    };
    project.changed = changed;
    Op::ProjectSet { project }
}

#[test]
fn a_project_made_on_the_device_makes_a_list_and_its_tasks_go_there() {
    let mut world = tasks_device(
        server(),
        None,
        vec![
            project_row(3, "Garden", EDITED),
            task_in_op(1, "Plant tulips", 3),
        ],
    );
    session(&mut world);
    let id = "n3f9a1c22p3";
    assert!(
        dav(&world).has_collection(id),
        "an extended MKCOL made the list"
    );
    assert_eq!(dav(&world).collection_name(id), Some("Garden"));
    assert_eq!(summaries(&world, id), ["Plant tulips"]);
    let state = world.app.conn_state(Slot::Task).unwrap();
    assert!(state
        .lists
        .iter()
        .any(|l| l.project == 3 && l.name == "Garden"));

    // renamed on the device: the list is renamed by a PROPPATCH
    let project = agenda_of(&world)
        .project(nota_core::agenda::model::ProjectId::new(3).unwrap())
        .copied()
        .unwrap();
    let mut row = nota_core::agenda::journal::ProjectRow::of(agenda_of(&world), &project);
    row.title = "Garden beds".to_owned();
    row.changed = utc(&world) + 600;
    world
        .commit(Op::ProjectSet { project: row })
        .expect("accepted");
    world.run_for(nota_sim::ms(2_000));
    again(&mut world);
    assert_eq!(dav(&world).collection_name(id), Some("Garden beds"));
}

#[test]
fn a_list_deleted_on_the_server_deletes_nothing_on_the_device() {
    // Unlinking the project of a list that is gone, like a rename on the server, needs the lists order of the phase (open).
    let mut world = tasks_device(
        server(),
        None,
        vec![task_op(1, "Buy milk", None), task_in_op(2, "Report", 2)],
    );
    session(&mut world);
    dav_mut(&mut world).remove_collection("work");
    again(&mut world);
    assert_eq!(task_list(&world), ["Buy milk (1)", "Report (2)"]);
    let state = world.app.conn_state(Slot::Task).unwrap();
    assert_eq!(
        state.problem.map(|p| p.class),
        Some(nota_core::connect::Problem::Gone),
        "the list is gone"
    );
    let before = dav(&world).requests().len();
    again(&mut world);
    assert_eq!(dav(&world).requests().len(), before, "and no more requests");
}

fn first_name(world: &nota_sim::World, id: &str) -> String {
    dav(world).names(id).remove(0)
}

#[test]
fn the_fields_the_server_can_hold_go_out_in_its_words() {
    use common::org::{reminded, reminder_minutes_before};
    use nota_core::agenda::journal::TagRow;
    let Op::TaskSet { mut task } = reminded(
        task_op(1, "Send the tax form", Some(("2025-10-10", Some("14:30")))),
        vec![reminder_minutes_before(30)],
    ) else {
        unreachable!("a task op");
    };
    task.body.priority = 5;
    task.body.zone = Some("Europe/Berlin".to_owned());
    task.body.labels = vec![1];
    let tag = Op::TagSet {
        tag: TagRow {
            id: 1,
            title: "errands".to_owned(),
            changed: SYNCED,
        },
    };
    let mut world = tasks_device(server(), None, vec![tag, Op::TaskSet { task }]);
    session(&mut world);
    let name = first_name(&world, "tasks");
    let data = body(&world, "tasks", &name);
    for line in [
        "SUMMARY:Send the tax form",
        "DUE;TZID=Europe/Berlin:20251010T143000",
        "PRIORITY:1",
        "CATEGORIES:errands",
        "BEGIN:VALARM",
        "TRIGGER:-PT30M",
        "X-NOTA",
    ] {
        assert!(data.contains(line), "{line} in\n{data}");
    }
    assert!(!data.contains("ATTENDEE") && !data.contains("ORGANIZER"));
}

#[test]
fn the_fields_of_a_task_of_the_server_come_to_the_device() {
    let mut dav_ = server();
    dav_.put(
        "tasks",
        "t.ics",
        &todo(
            "t",
            "File the report",
            "DUE;TZID=Europe/Berlin:20251011T090000\r\nPRIORITY:9\r\nCATEGORIES:home,garden\r\nDESCRIPTION:Two copies\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nDESCRIPTION:x\r\nEND:VALARM\r\n",
        ),
    );
    let mut world = tasks_device(dav_, None, vec![]);
    session(&mut world);
    let task = task_named(&world, "File the report").expect("imported");
    let row = nota_core::agenda::journal::TaskRow::of(agenda_of(&world), &task);
    assert_eq!(row.body.due_date.as_deref(), Some("2025-10-11"));
    assert_eq!(row.body.due_time.as_deref(), Some("09:00"));
    assert_eq!(row.body.zone.as_deref(), Some("Europe/Berlin"));
    assert_eq!(row.body.priority, 1, "PRIORITY 9 is the lowest");
    assert_eq!(row.body.labels.len(), 2);
    assert_eq!(row.body.description, "Two copies");
    assert_eq!(row.body.reminders.len(), 1);
    assert!(
        row.body.reminders[0].o,
        "the other side's reminder is marked"
    );
}

#[test]
fn a_priority_the_server_holds_coarser_stays_as_the_device_has_it() {
    let mut world = tasks_device(
        server(),
        None,
        vec![{
            let Op::TaskSet { mut task } = task_op(1, "Ring the bank", None) else {
                unreachable!("a task op");
            };
            task.body.priority = 4;
            Op::TaskSet { task }
        }],
    );
    session(&mut world);
    let name = first_name(&world, "tasks");
    let data = body(&world, "tasks", &name);
    assert!(data.contains("PRIORITY:2"), "{data}");
    // the other user changes the title only: the read must not turn 4 into 5
    dav_mut(&mut world).put(
        "tasks",
        &name,
        &data.replace("Ring the bank", "Ring the bank today"),
    );
    again(&mut world);
    let task = task_named(&world, "Ring the bank today").expect("the new title came");
    assert_eq!(task.body.priority, 4);
}

#[test]
fn done_and_reopen_go_both_ways_with_the_time_where_the_server_keeps_it() {
    let mut world = milk_world();
    let done_at = utc(&world) + 300;
    edit_task(&mut world, "Buy milk", |row| {
        row.done = true;
        row.done_at = Some(done_at);
    });
    again(&mut world);
    let name = first_name(&world, "tasks");
    let data = body(&world, "tasks", &name);
    assert!(
        data.contains("STATUS:COMPLETED") && data.contains("COMPLETED:"),
        "{data}"
    );

    // the server reopens it
    let reopened = data
        .replace("STATUS:COMPLETED", "STATUS:NEEDS-ACTION")
        .lines()
        .filter(|l| !l.starts_with("COMPLETED:"))
        .collect::<Vec<_>>()
        .join("\r\n")
        + "\r\n";
    let reopened = reopened.replace("LAST-MODIFIED:", "X-OLD:");
    let reopened = reopened.replace("END:VTODO", "LAST-MODIFIED:20251231T000000Z\r\nEND:VTODO");
    dav_mut(&mut world).put("tasks", &name, &reopened);
    again(&mut world);
    assert!(
        !task_named(&world, "Buy milk").unwrap().done,
        "reopened on the device"
    );

    // and marks it done at a time of its own
    let finished = reopened
        .replace(
            "STATUS:NEEDS-ACTION",
            "STATUS:COMPLETED\r\nCOMPLETED:20251230T101500Z",
        )
        .replace(
            "LAST-MODIFIED:20251231T000000Z",
            "LAST-MODIFIED:20260101T000000Z",
        );
    dav_mut(&mut world).put("tasks", &name, &finished);
    again(&mut world);
    let task = task_named(&world, "Buy milk").unwrap();
    assert!(task.done);
    assert_eq!(
        task.done_at.map(|at| at.get()),
        Some(1_767_089_700),
        "2025-12-30 10:15 UTC"
    );
}

#[test]
fn the_other_sides_reminders_stay_with_the_item_and_go_back_unchanged() {
    let mut dav_ = server();
    dav_.put(
        "tasks",
        "t.ics",
        &todo(
            "t",
            "Water plants",
            "DUE:20251012T090000Z\r\nBEGIN:VALARM\r\nACTION:AUDIO\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\n",
        ),
    );
    let mut world = tasks_device(dav_, None, vec![]);
    session(&mut world);
    edit_task(&mut world, "Water plants", |row| {
        row.body.title = "Water the plants".to_owned()
    });
    again(&mut world);
    let data = body(&world, "tasks", "t.ics");
    assert!(data.contains("SUMMARY:Water the plants"), "{data}");
    assert!(
        data.contains("ACTION:AUDIO") && data.contains("TRIGGER:-PT5M"),
        "the server's alarm is kept as it was:\n{data}"
    );
    assert_eq!(data.matches("BEGIN:VALARM").count(), 1);
}

/// The server's copy of the only task of Inbox's list with its title changed and its change time set.
fn server_edits(world: &mut nota_sim::World, title: &str, modified: &str) {
    let name = first_name(world, "tasks");
    let data = body(world, "tasks", &name);
    let data = data
        .lines()
        .filter(|l| !l.starts_with("LAST-MODIFIED:") && !l.starts_with("SUMMARY:"))
        .collect::<Vec<_>>()
        .join("\r\n");
    let data = data.replace(
        "END:VTODO",
        &format!("SUMMARY:{title}\r\nLAST-MODIFIED:{modified}\r\nEND:VTODO"),
    ) + "\r\n";
    dav_mut(world).put("tasks", &name, &data);
}

#[test]
fn the_later_change_wins_as_a_whole_item_the_servers_and_the_devices() {
    // the server's change is later: it comes to the device, and the device's version is kept for the undo
    let mut world = milk_world();
    edit_task(&mut world, "Buy milk", |row| {
        row.body.title = "Buy oat milk".to_owned()
    });
    server_edits(&mut world, "Buy goat milk", "20301231T000000Z");
    again(&mut world);
    assert_eq!(task_list(&world), ["Buy goat milk (1)"]);
    let changes = world.app.outlet_changes();
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].src, nota_core::outlet::undo::Src::Connector);
    assert!(!changes[0].lost);
    assert_eq!(
        summaries(&world, "tasks"),
        ["Buy goat milk"],
        "the server is left as it is"
    );

    // the device's change is later: it goes to the server
    let mut world = milk_world();
    edit_task(&mut world, "Buy milk", |row| {
        row.body.title = "Buy oat milk".to_owned()
    });
    server_edits(&mut world, "Buy goat milk", "20200101T000000Z");
    again(&mut world);
    assert_eq!(
        task_list(&world),
        ["Buy oat milk (1)"],
        "the device keeps its version"
    );
    assert_eq!(
        summaries(&world, "tasks"),
        ["Buy goat milk"],
        "the push found the object changed and left it for the read to decide"
    );
    again(&mut world);
    assert_eq!(
        summaries(&world, "tasks"),
        ["Buy oat milk"],
        "and the next push sends it"
    );
    let changes = world.app.outlet_changes();
    assert!(changes
        .iter()
        .all(|c| c.src == nota_core::outlet::undo::Src::Connector));
    assert!(
        changes.iter().any(|c| c.lost),
        "the server's version is recorded as lost: {changes:?}"
    );
}

#[test]
fn a_delete_on_either_side_deletes_the_item_on_the_other() {
    // the device deletes: DELETE with If-Match
    let mut world = milk_world();
    let etag = dav(&world)
        .object("tasks", &first_name(&world, "tasks"))
        .unwrap()
        .etag
        .clone();
    page_delete_task(&mut world, "Buy milk");
    again(&mut world);
    assert!(dav(&world).names("tasks").is_empty());
    let deletes = dav(&world).of(Verb::Delete);
    assert_eq!(deletes.len(), 1);
    assert_eq!(
        deletes[0].header(nota_core::connect::conv::HeaderName::IfMatch),
        Some(etag.as_str())
    );
    again(&mut world);
    assert!(task_list(&world).is_empty(), "and it does not come back");

    // the server deletes
    let mut world = milk_world();
    let name = first_name(&world, "tasks");
    dav_mut(&mut world).remove("tasks", &name);
    again(&mut world);
    assert!(task_list(&world).is_empty());
    assert!(
        dav(&world).of(Verb::Delete).is_empty(),
        "nothing is deleted back"
    );

    // the device changed it after the server deleted it: the item is made there again
    let mut world = milk_world();
    let name = first_name(&world, "tasks");
    dav_mut(&mut world).remove("tasks", &name);
    edit_task(&mut world, "Buy milk", |row| {
        row.body.title = "Buy oat milk".to_owned()
    });
    again(&mut world);
    again(&mut world);
    assert_eq!(task_list(&world), ["Buy oat milk (1)"]);
    assert_eq!(
        summaries(&world, "tasks"),
        ["Buy oat milk"],
        "made there again, once"
    );
}

#[test]
fn disconnecting_leaves_every_item_on_the_device_and_nothing_is_sent_again() {
    let mut world = milk_world();
    let requests = dav(&world).requests().len();
    world.set_connection(Slot::Task, None);
    world.run_for(nota_sim::ms(2_000));
    session(&mut world);
    assert_eq!(task_list(&world), ["Buy milk (1)"], "the item stays");
    assert_eq!(
        summaries(&world, "tasks"),
        ["Buy milk"],
        "and so does the server's"
    );
    assert_eq!(
        dav(&world).requests().len(),
        requests,
        "no request once it is off"
    );
    assert!(dav(&world).of(Verb::Delete).is_empty());
}

#[test]
fn the_first_read_links_the_same_task_instead_of_doubling_it() {
    let mut dav_ = server();
    dav_.put("tasks", "anna.ics", &sample_todo("anna", "Call Anna"));
    let mut world = tasks_device(
        dav_,
        None,
        vec![task_op(1, "Call Anna", None), task_op(2, "Pay rent", None)],
    );
    session(&mut world);
    assert_eq!(task_list(&world), ["Call Anna (1)", "Pay rent (1)"]);
    assert_eq!(summaries(&world, "tasks"), ["Call Anna", "Pay rent"]);
    let anna = task_named(&world, "Call Anna")
        .unwrap()
        .link
        .expect("linked");
    assert_eq!(
        agenda_of(&world).text(anna.id),
        "anna",
        "to the server's own"
    );
    assert_eq!(
        dav(&world).of(Verb::Put).len(),
        1,
        "only the other task was sent"
    );
}

#[test]
fn a_device_series_goes_out_as_its_instances_each_a_plain_task() {
    use nota_core::agenda::edit::{Edit, TaskForm};
    use nota_core::agenda::series::{Rule, SeriesRule, WeekdaySet};
    use nota_core::date::CivilDate;
    use nota_core::time::Weekday;
    let mut world = tasks_device(server(), Some(SYNCED), vec![]);
    page(
        &mut world,
        Edit::NewSeries {
            form: TaskForm {
                title: "Water the plants".to_owned(),
                description: String::new(),
                project: 1,
                tags: vec![],
                priority: 0,
                due_date: Some("2025-10-13".to_owned()),
                due_time: Some("09:00".to_owned()),
                reminders: vec![],
                done: false,
            },
            series: SeriesRule {
                rule: Rule::Weeks {
                    n: 1,
                    weekdays: WeekdaySet::of(&[Weekday::Mon]),
                },
                until: CivilDate::new(2025, 11, 3).unwrap(),
            },
        },
    );
    again(&mut world);
    let instances = agenda_of(&world).tasks().count();
    assert!(instances >= 2, "{instances}");
    assert_eq!(
        summaries(&world, "tasks").len(),
        instances,
        "one object each"
    );
    let dav = dav(&world);
    for name in dav.names("tasks") {
        let data = &dav.object("tasks", &name).unwrap().data;
        assert!(!data.contains("RRULE"), "a plain task:\n{data}");
    }
}

#[test]
fn a_repeating_task_of_the_server_comes_in_as_one_task() {
    let mut dav_ = server();
    dav_.put(
        "tasks",
        "r.ics",
        &todo(
            "r",
            "Take the bins out",
            "DUE:20251008T180000Z\r\nRRULE:FREQ=WEEKLY\r\n",
        ),
    );
    let mut world = tasks_device(dav_, None, vec![]);
    session(&mut world);
    assert_eq!(
        task_list(&world),
        ["Take the bins out (1)"],
        "its current instance"
    );
    let task = task_named(&world, "Take the bins out").unwrap();
    assert_eq!(
        nota_core::agenda::journal::TaskRow::of(agenda_of(&world), &task)
            .body
            .due_date
            .as_deref(),
        Some("2025-10-08")
    );
}

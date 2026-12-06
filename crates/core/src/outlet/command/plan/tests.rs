// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Commands planned as page edits: each op and outcome, the stale rule, the external
//! reference, a series instance, and that no command names more than a task or an event.

use serde_json::{json, Value};

use super::*;
use crate::agenda::edit::{Planned, ProjectEdit};
use crate::agenda::journal::{apply, validate, Record, TagRow};
use crate::agenda::model::Kind;
use crate::agenda::series::{Rule, SeriesRule, WeekdaySet};
use crate::date::CivilDate;
use crate::outlet::state::{Epoch, OutletState};
use crate::outlet::wire::text::utc;
use crate::outlet::wire::{Command, CommandBatch, CommandOp};
use crate::params::P_EXT_REF_MAX;
use crate::time::Weekday;

use super::super::{check, plan_one, Step, Valid};

const ZONE: &str = "Europe/Berlin";

fn env(now: i64) -> Env<'static> {
    Env {
        now: Some(UnixSecs::new(now)),
        zone: ZONE,
    }
}

fn store(a: &mut Agenda, planned: &Planned) {
    let record = Record {
        src: None,
        cmd: None,
        seq: 1,
        at: planned.at.get(),
        op: planned.op.clone(),
    };
    validate(a, &record).expect("the plan validates");
    apply(a, &record).expect("and applies");
}

/// Plans an edit and stores it, as the edit queue does.
fn put(a: &mut Agenda, edit: &Edit, now: i64) {
    let planned = plan_edit(a, edit, &env(now)).expect("the edit plans");
    store(a, &planned);
}

fn valid(command: Value) -> Valid {
    let batch: CommandBatch =
        serde_json::from_value(json!({ "batch": "b-1", "items": [command.clone()] }))
            .expect("a batch");
    let state = OutletState::new(Epoch(1), 0, 0);
    match check(&batch, &state).remove(0).step {
        Step::Run(v) => *v,
        other => panic!("{command} gave {other:?}"),
    }
}

fn run(a: &Agenda, command: Value, now: i64) -> Result<Edit, Outcome> {
    plan(a, &valid(command), &env(now))
}

/// Plans and stores a command that must apply.
fn make(a: &mut Agenda, command: Value, now: i64) -> Edit {
    let edit = run(a, command.clone(), now).unwrap_or_else(|o| panic!("{command} gave {o:?}"));
    let planned = plan_edit(a, &edit, &env(now)).expect("the edit plans again");
    store(a, &planned);
    edit
}

fn refused(a: &Agenda, command: Value) -> RefusalClass {
    match run(a, command.clone(), 5_000) {
        Err(Outcome::Refused(class)) => class,
        other => panic!("{command} gave {other:?}"),
    }
}

fn create_task(title: &str) -> Value {
    json!({ "op": "create", "item": "task", "fields": { "title": title } })
}

fn create_event(title: &str) -> Value {
    json!({ "op": "create", "item": "event", "fields": {
        "title": title, "start": { "date": "2026-11-04", "time": "19:00" }, "end": { "minutes": 90 } } })
}

fn task(a: &mut Agenda, title: &str, now: i64) -> TaskId {
    let id = a.next_ids().task;
    make(a, create_task(title), now);
    TaskId::new(id).unwrap()
}

fn event(a: &mut Agenda, title: &str, now: i64) -> EventId {
    let id = a.next_ids().event;
    make(a, create_event(title), now);
    EventId::new(id).unwrap()
}

fn row(a: &Agenda, id: TaskId) -> TaskRow {
    TaskRow::of(a, a.task(id).expect("the task"))
}

fn erow(a: &Agenda, id: EventId) -> EventRow {
    EventRow::of(a, a.event(id).expect("the event"))
}

fn target(id: u32) -> Value {
    json!({ "id": id })
}

fn tag(a: &mut Agenda, id: u32, title: &str) {
    let op = Op::TagSet {
        tag: TagRow {
            id,
            title: title.into(),
            changed: 1,
        },
    };
    store(
        a,
        &Planned {
            op,
            at: UnixSecs::new(1),
            memos: Vec::new(),
            answers: Vec::new(),
        },
    );
}

fn project(a: &mut Agenda, title: &str) -> u32 {
    let id = a.next_ids().project;
    let edit = Edit::Project(ProjectEdit::New {
        title: title.into(),
        description: String::new(),
    });
    put(a, &edit, 10);
    id
}

// --- create ---------------------------------------------------------------------------------

#[test]
fn a_create_is_a_new_task_or_event_with_the_fields_given() {
    let mut a = Agenda::new();
    let command = json!({ "op": "create", "item": "task", "fields": {
        "title": "  Call Anna ", "description": "about the lease", "priority": 3,
        "due": { "date": "2026-11-03", "time": "09:30" } } });
    let Ok(Edit::NewTask(form)) = run(&a, command.clone(), 100) else {
        panic!("a new task");
    };
    assert_eq!(form.project, ProjectId::INBOX.get());
    assert_eq!(form.priority, 3);
    assert_eq!(form.due_time.as_deref(), Some("09:30"));
    let id = a.next_ids().task;
    make(&mut a, command, 100);
    let task = row(&a, TaskId::new(id).unwrap());
    assert_eq!(task.body.title, "Call Anna");
    assert_eq!(task.body.zone.as_deref(), Some(ZONE));
    assert_eq!((task.created, task.changed), (100, 100));
    assert_eq!(task.remote_id, "");

    let Ok(Edit::NewEvent(form)) = run(&a, create_event("Dinner"), 100) else {
        panic!("a new event");
    };
    assert_eq!(form.end, EndRow::Length(90));
}

#[test]
fn a_create_with_a_ref_stores_it_on_the_new_item() {
    let mut a = Agenda::new();
    let (t, e) = (a.next_ids().task, a.next_ids().event);
    let mut command = create_task("Call Anna");
    command["ref"] = json!("vk:42");
    assert!(matches!(
        make(&mut a, command, 100),
        Edit::Referenced { .. }
    ));
    assert_eq!(row(&a, TaskId::new(t).unwrap()).remote_id, "vk:42");
    let mut command = create_event("Dinner");
    command["ref"] = json!("cal:7");
    make(&mut a, command, 100);
    assert_eq!(erow(&a, EventId::new(e).unwrap()).remote_id, "cal:7");
}

#[test]
fn a_create_without_a_ref_or_with_an_empty_one_has_none() {
    let mut a = Agenda::new();
    let t = a.next_ids().task;
    let mut command = create_task("Call Anna");
    command["ref"] = json!("");
    assert!(matches!(run(&a, command.clone(), 1), Ok(Edit::NewTask(_))));
    make(&mut a, command, 1);
    assert_eq!(row(&a, TaskId::new(t).unwrap()).remote_id, "");
}

#[test]
fn a_create_whose_ref_an_item_of_its_kind_carries_changes_nothing() {
    let mut a = Agenda::new();
    let mut command = create_task("Call Anna");
    command["ref"] = json!("vk:42");
    make(&mut a, command.clone(), 100);
    assert_eq!(run(&a, command.clone(), 200), Err(Outcome::Unchanged));
    assert_eq!(a.tasks().count(), 1);
    // the same reference on an event is another item
    let mut other = create_event("Dinner");
    other["ref"] = json!("vk:42");
    assert!(matches!(run(&a, other, 200), Ok(Edit::Referenced { .. })));
    // another reference makes another task
    command["ref"] = json!("vk:43");
    assert!(run(&a, command, 200).is_ok());
}

#[test]
fn a_create_names_its_project_and_tags_by_name_and_makes_neither() {
    let mut a = Agenda::new();
    let work = project(&mut a, "Work");
    tag(&mut a, 1, "Urgent");
    tag(&mut a, 2, "Home");
    let command = json!({ "op": "create", "item": "task", "fields": {
        "title": "Report", "project": " work ", "tags": ["URGENT", "home", "urgent"] } });
    let Ok(Edit::NewTask(form)) = run(&a, command, 100) else {
        panic!("a new task");
    };
    assert_eq!((form.project, form.tags), (work, vec![1, 2]));
    for fields in [
        json!({ "title": "x", "project": "Nowhere" }),
        json!({ "title": "x", "tags": ["urgent", "nothing"] }),
    ] {
        let command = json!({ "op": "create", "item": "task", "fields": fields });
        assert_eq!(refused(&a, command), RefusalClass::Invalid);
    }
    assert_eq!(a.projects().count(), 2, "Inbox and Work: nothing was made");
    assert_eq!(a.tags().count(), 2);
}

#[test]
fn a_create_that_the_agenda_refuses_is_invalid() {
    let a = Agenda::new();
    let no_start = json!({ "op": "create", "item": "event", "fields": {
        "title": "x", "end": { "minutes": 30 } } });
    let before = json!({ "op": "create", "item": "event", "fields": {
        "title": "x", "start": { "date": "2026-11-04", "time": "19:00" },
        "end": { "until": { "date": "2026-11-04", "time": "18:00" } } } });
    let same = json!({ "op": "create", "item": "event", "fields": {
        "title": "x", "start": { "date": "2026-11-04", "time": "19:00" },
        "end": { "until": { "date": "2026-11-04", "time": "19:00" } } } });
    for command in [no_start, before, same] {
        assert_eq!(refused(&a, command), RefusalClass::Invalid);
    }
}

#[test]
fn a_full_agenda_is_a_limit_and_a_stamp_that_moved_is_stale() {
    let gone = |why| rejected(Found::Task(TaskId::new(1).unwrap()))(why);
    assert_eq!(
        gone(Rejected::Refused(Error::Full(Kind::Task))),
        Outcome::Refused(RefusalClass::Limit)
    );
    assert_eq!(
        gone(Rejected::Invalid(Invalid::TextLong { chars: 9, max: 8 })),
        Outcome::Refused(RefusalClass::Limit)
    );
    assert_eq!(
        gone(Rejected::Invalid(Invalid::UnknownTag)),
        Outcome::Refused(RefusalClass::Invalid)
    );
    assert_eq!(
        gone(Rejected::Gone),
        Outcome::Refused(RefusalClass::Unknown)
    );
    assert_eq!(
        gone(Rejected::ChangedSince),
        Outcome::Stale(ItemRef {
            kind: ItemKind::Task,
            id: 1
        })
    );
    assert_eq!(gone(Rejected::Unchanged), Outcome::Unchanged);
}

// --- change ---------------------------------------------------------------------------------

#[test]
fn a_change_lays_its_fields_over_the_item_and_keeps_the_rest() {
    let mut a = Agenda::new();
    let work = project(&mut a, "Work");
    tag(&mut a, 1, "Urgent");
    let id = a.next_ids().task;
    make(
        &mut a,
        json!({ "op": "create", "item": "task", "ref": "vk:1", "fields": {
            "title": "Call Anna", "description": "lease", "priority": 2,
            "due": { "date": "2026-11-03", "time": "09:30" }, "tags": ["urgent"] } }),
        100,
    );
    let task = TaskId::new(id).unwrap();
    let before = row(&a, task);
    let command = json!({ "op": "change", "item": "task", "target": target(id),
        "fields": { "title": "Call Anna back", "project": "work" } });
    let Ok(Edit::Task {
        id: got,
        seen,
        form,
    }) = run(&a, command.clone(), 200)
    else {
        panic!("a task edit");
    };
    assert_eq!(
        (got, seen.get()),
        (task, 100),
        "seen is the stamp it was planned on"
    );
    assert_eq!(form.project, work);
    assert_eq!(form.description, "lease");
    assert_eq!(form.tags, vec![1]);
    make(&mut a, command, 200);
    let after = row(&a, task);
    assert_eq!(after.body.title, "Call Anna back");
    assert_eq!(after.body.project_id, work);
    assert_eq!(after.body.due_date, before.body.due_date);
    assert_eq!(after.body.priority, 2);
    assert_eq!(
        after.remote_id, "vk:1",
        "the reference is kept through a change"
    );
    assert_eq!((after.created, after.changed), (100, 200));
}

#[test]
fn a_patch_keeps_clears_or_sets_the_due_date_and_the_lists_are_whole() {
    let mut a = Agenda::new();
    tag(&mut a, 1, "Urgent");
    let id = a.next_ids().task;
    make(
        &mut a,
        json!({ "op": "create", "item": "task", "fields": { "title": "Report",
            "due": { "date": "2026-11-03", "time": "09:30" }, "tags": ["urgent"],
            "reminders": [{ "before": 15 }] } }),
        100,
    );
    let task = TaskId::new(id).unwrap();
    let change = |fields: Value| json!({ "op": "change", "item": "task", "target": target(id), "fields": fields });
    make(
        &mut a,
        change(json!({ "due": { "date": "2026-11-09" } })),
        200,
    );
    let t = row(&a, task);
    assert_eq!(
        (t.body.due_date.as_deref(), t.body.due_time.as_deref()),
        (Some("2026-11-09"), None)
    );
    assert_eq!(t.body.labels, vec![1], "tags not named stay");
    make(&mut a, change(json!({ "due": null, "tags": [] })), 300);
    let t = row(&a, task);
    assert_eq!((t.body.due_date, t.body.labels), (None, Vec::new()));
    assert_eq!(t.body.reminders.len(), 1, "reminders not named stay");
    make(
        &mut a,
        change(
            json!({ "reminders": [{ "at": { "date": "2026-11-08", "time": "08:00" } }, { "before": 30 }] }),
        ),
        400,
    );
    let t = row(&a, task);
    assert_eq!(t.body.reminders.len(), 2);
    let ReminderSpecRow::At(when) = &t.body.reminders[0].spec else {
        panic!("an at reminder");
    };
    assert_eq!(
        (when.date.as_str(), when.zone.as_str()),
        ("2026-11-08", ZONE)
    );
    make(&mut a, change(json!({ "reminders": [] })), 500);
    assert!(row(&a, task).body.reminders.is_empty());
}

#[test]
fn an_event_change_sets_its_start_end_and_people() {
    let mut a = Agenda::new();
    let id = event(&mut a, "Dinner", 100);
    let command = json!({ "op": "change", "item": "event", "target": target(id.get()),
        "fields": { "start": { "date": "2026-11-05", "time": "20:00" }, "end": { "until": { "date": "2026-11-05", "time": "22:00" } },
            "place": "Home", "people": ["Sam", "Kim"], "notes": "bring wine" } });
    make(&mut a, command, 200);
    let e = erow(&a, id);
    assert_eq!(e.start_date.as_deref(), Some("2026-11-05"));
    assert_eq!(
        e.end,
        EndRow::Until {
            date: "2026-11-05".into(),
            time: Some("22:00".into())
        }
    );
    assert_eq!((e.place.as_str(), e.people.len()), ("Home", 2));
    // no end: a point
    let clear = json!({ "op": "change", "item": "event", "target": target(id.get()), "fields": { "end": null } });
    make(&mut a, clear, 300);
    assert_eq!(erow(&a, id).end, EndRow::Point);
    // no start with an end left is the agenda's EndInvalid
    let command = json!({ "op": "change", "item": "event", "target": target(id.get()),
        "fields": { "start": null, "end": { "minutes": 30 } } });
    assert_eq!(refused(&a, command), RefusalClass::Invalid);
}

#[test]
fn a_change_that_the_agenda_refuses_is_invalid() {
    let mut a = Agenda::new();
    let id = event(&mut a, "Dinner", 100);
    let before = json!({ "op": "change", "item": "event", "target": target(id.get()),
        "fields": { "end": { "until": { "date": "2026-11-04", "time": "18:00" } } } });
    assert_eq!(refused(&a, before), RefusalClass::Invalid);
    let t = task(&mut a, "Report", 100);
    let unknown = json!({ "op": "change", "item": "task", "target": target(t.get()),
        "fields": { "project": "Nowhere" } });
    assert_eq!(refused(&a, unknown), RefusalClass::Invalid);
}

#[test]
fn a_change_that_leaves_the_item_as_it_is_changes_nothing() {
    let mut a = Agenda::new();
    let id = a.next_ids().task;
    make(
        &mut a,
        json!({ "op": "create", "item": "task", "ref": "vk:1", "fields": {
            "title": "Call Anna", "priority": 2, "due": { "date": "2026-11-03", "time": "09:30" },
            "reminders": [{ "before": 15 }] } }),
        100,
    );
    let same = |fields: Value| json!({ "op": "change", "item": "task", "target": target(id), "fields": fields });
    for fields in [
        json!({ "title": "Call Anna" }),
        json!({ "title": " Call Anna  ", "priority": 2 }),
        json!({ "due": { "date": "2026-11-03", "time": "09:30" } }),
        json!({ "reminders": [{ "before": 15 }] }),
        json!({ "project": "inbox", "tags": [] }),
    ] {
        assert_eq!(
            run(&a, same(fields.clone()), 200),
            Err(Outcome::Unchanged),
            "{fields}"
        );
    }
    assert!(run(&a, same(json!({ "priority": 3 })), 200).is_ok());
    let e = event(&mut a, "Dinner", 100);
    let command = json!({ "op": "change", "item": "event", "target": target(e.get()),
        "fields": { "title": "Dinner", "end": { "minutes": 90 }, "place": "" } });
    assert_eq!(run(&a, command, 200), Err(Outcome::Unchanged));
}

// --- done, reopen, delete -------------------------------------------------------------------

#[test]
fn done_and_reopen_are_the_task_done_edit() {
    let mut a = Agenda::new();
    let id = task(&mut a, "Call Anna", 100);
    let done = json!({ "op": "done", "item": "task", "target": target(id.get()) });
    let reopen = json!({ "op": "reopen", "item": "task", "target": target(id.get()) });
    assert_eq!(run(&a, reopen.clone(), 150), Err(Outcome::Unchanged));
    let edit = make(&mut a, done.clone(), 200);
    assert_eq!(
        edit,
        Edit::TaskDone {
            id,
            seen: UnixSecs::new(100),
            done: true
        }
    );
    assert!(a.task(id).unwrap().done);
    assert_eq!(run(&a, done, 250), Err(Outcome::Unchanged));
    make(&mut a, reopen, 300);
    assert!(!a.task(id).unwrap().done);
}

#[test]
fn delete_removes_a_task_or_an_event() {
    let mut a = Agenda::new();
    let (t, e) = (task(&mut a, "Report", 100), event(&mut a, "Dinner", 100));
    let edit = make(
        &mut a,
        json!({ "op": "delete", "item": "task", "target": target(t.get()) }),
        200,
    );
    assert!(matches!(edit, Edit::TaskDelete { .. }));
    let edit = make(
        &mut a,
        json!({ "op": "delete", "item": "event", "target": target(e.get()) }),
        200,
    );
    assert!(matches!(edit, Edit::EventDelete { .. }));
    assert_eq!((a.tasks().count(), a.events().count()), (0, 0));
    // an item that is gone is unknown, not an error of the plan
    let again = json!({ "op": "delete", "item": "task", "target": target(t.get()) });
    assert_eq!(refused(&a, again), RefusalClass::Unknown);
}

// --- the reference --------------------------------------------------------------------------

#[test]
fn set_ref_sets_and_clears_the_reference_and_changes_nothing_else() {
    let mut a = Agenda::new();
    let id = a.next_ids().task;
    make(
        &mut a,
        json!({ "op": "create", "item": "task", "fields": { "title": "Report",
            "due": { "date": "2026-11-03", "time": "09:30" }, "priority": 4 } }),
        100,
    );
    let task = TaskId::new(id).unwrap();
    let set = |r: &str| json!({ "op": "set_ref", "item": "task", "target": target(id), "ref": r });
    let before = row(&a, task);
    make(&mut a, set("vk:42"), 200);
    let after = row(&a, task);
    assert_eq!(after.remote_id, "vk:42");
    assert_eq!(
        (after.body.clone(), after.created),
        (before.body, before.created)
    );
    assert_eq!(after.changed, 200);
    assert_eq!(run(&a, set("vk:42"), 300), Err(Outcome::Unchanged));
    make(&mut a, set(""), 300);
    assert_eq!(row(&a, task).remote_id, "");
    assert_eq!(run(&a, set(""), 400), Err(Outcome::Unchanged));
}

#[test]
fn an_event_takes_a_reference_too_and_is_found_by_it() {
    let mut a = Agenda::new();
    let id = event(&mut a, "Dinner", 100);
    make(
        &mut a,
        json!({ "op": "set_ref", "item": "event", "target": target(id.get()), "ref": "cal:7" }),
        200,
    );
    assert_eq!(erow(&a, id).remote_id, "cal:7");
    let by_ref = json!({ "op": "change", "item": "event", "target": { "ref": "cal:7" },
        "fields": { "title": "Late dinner" } });
    make(&mut a, by_ref, 300);
    let e = erow(&a, id);
    assert_eq!(
        (e.title.as_str(), e.remote_id.as_str()),
        ("Late dinner", "cal:7")
    );
}

#[test]
fn a_target_that_is_unknown_or_ambiguous_is_refused() {
    let mut a = Agenda::new();
    for title in ["one", "two"] {
        let mut command = create_task(title);
        command["ref"] = json!(if title == "one" { "dup" } else { "dup2" });
        make(&mut a, command, 100);
    }
    make(
        &mut a,
        json!({ "op": "set_ref", "item": "task", "target": target(2), "ref": "dup" }),
        200,
    );
    let by_ref = |r: &str| json!({ "op": "done", "item": "task", "target": { "ref": r } });
    assert_eq!(refused(&a, by_ref("dup")), RefusalClass::Ambiguous);
    assert_eq!(refused(&a, by_ref("none")), RefusalClass::Unknown);
    let by_id = json!({ "op": "done", "item": "task", "target": target(99) });
    assert_eq!(refused(&a, by_id), RefusalClass::Unknown);
}

// --- stale ----------------------------------------------------------------------------------

#[test]
fn a_seen_older_than_the_item_is_stale_and_names_the_item() {
    let mut a = Agenda::new();
    let id = task(&mut a, "Report", 1_000);
    let with = |seen: i64, op: &str| {
        json!({ "op": op, "item": "task", "target": target(id.get()), "seen": utc(UnixSecs::new(seen)),
            "fields": { "title": "New title" } })
    };
    let change = |seen: i64| {
        let mut c = with(seen, "change");
        c["fields"] = json!({ "title": "New title" });
        c
    };
    let stale = Outcome::Stale(ItemRef {
        kind: ItemKind::Task,
        id: id.get(),
    });
    assert_eq!(run(&a, change(999), 2_000), Err(stale));
    assert!(run(&a, change(1_000), 2_000).is_ok(), "the stamp it saw");
    assert!(
        run(&a, change(5_000), 2_000).is_ok(),
        "never older than the item"
    );
    // every op that names an item judges it
    let mut done = with(500, "done");
    done.as_object_mut().unwrap().remove("fields");
    assert_eq!(run(&a, done, 2_000), Err(stale));
    let mut delete = with(500, "delete");
    delete.as_object_mut().unwrap().remove("fields");
    assert_eq!(run(&a, delete, 2_000), Err(stale));
    assert_eq!(a.tasks().count(), 1, "nothing was applied");
}

#[test]
fn a_command_without_seen_is_never_stale_and_an_event_is_judged_too() {
    let mut a = Agenda::new();
    let id = event(&mut a, "Dinner", 1_000);
    let mut command = json!({ "op": "change", "item": "event", "target": target(id.get()),
        "fields": { "title": "Late dinner" } });
    assert!(run(&a, command.clone(), 2_000).is_ok());
    command["seen"] = json!(utc(UnixSecs::new(10)));
    assert_eq!(
        run(&a, command, 2_000),
        Err(Outcome::Stale(ItemRef {
            kind: ItemKind::Event,
            id: id.get()
        }))
    );
}

#[test]
fn a_task_edited_on_the_device_after_the_pull_is_stale_for_the_old_stamp() {
    let mut a = Agenda::new();
    let id = task(&mut a, "Report", 1_000);
    let seen = utc(UnixSecs::new(1_000));
    let device = Edit::TaskDone {
        id,
        seen: UnixSecs::new(1_000),
        done: true,
    };
    put(&mut a, &device, 1_500);
    let command = json!({ "op": "change", "item": "task", "target": target(id.get()),
        "seen": seen, "fields": { "title": "Other" } });
    assert!(matches!(run(&a, command, 2_000), Err(Outcome::Stale(_))));
    assert_eq!(row(&a, id).body.title, "Report");
}

// --- series ---------------------------------------------------------------------------------

#[test]
fn a_series_instance_is_changed_alone_and_stays_in_its_series() {
    let mut a = Agenda::new();
    let form = TaskForm {
        title: "Water the plants".into(),
        description: String::new(),
        project: ProjectId::INBOX.get(),
        tags: Vec::new(),
        priority: 0,
        due_date: Some("2026-11-02".into()),
        due_time: None,
        reminders: Vec::new(),
        done: false,
    };
    let series = SeriesRule {
        rule: Rule::Weeks {
            n: 1,
            weekdays: WeekdaySet::of(&[Weekday::Mon]),
        },
        until: CivilDate::new(2026, 11, 30).unwrap(),
    };
    let edit = Edit::NewSeries { form, series };
    put(&mut a, &edit, 100);
    assert_eq!(a.tasks().count(), 5);
    let second = row(&a, TaskId::new(2).unwrap());
    let command = json!({ "op": "change", "item": "task", "target": target(2),
        "fields": { "title": "Water the ferns", "due": { "date": "2026-11-10" } } });
    make(&mut a, command, 200);
    let moved = row(&a, TaskId::new(2).unwrap());
    assert_eq!(moved.series, second.series, "still in its series");
    assert_eq!(moved.body.title, "Water the ferns");
    assert_eq!(moved.body.due_date.as_deref(), Some("2026-11-10"));
    for other in [1, 3, 4, 5] {
        assert_eq!(
            row(&a, TaskId::new(other).unwrap()).body.title,
            "Water the plants"
        );
    }
    make(
        &mut a,
        json!({ "op": "done", "item": "task", "target": target(3) }),
        300,
    );
    assert_eq!(a.tasks().filter(|t| t.done).count(), 1);
}

// --- what a command can reach ---------------------------------------------------------------

/// The ops and the kinds are closed enums with these members and no memo, setting,
/// outlet, password or token among them. Adding a member breaks this match on purpose.
#[test]
fn no_op_or_kind_names_more_than_a_task_or_an_event() {
    for op in CommandOp::ALL {
        match op {
            CommandOp::Create
            | CommandOp::Change
            | CommandOp::Done
            | CommandOp::Reopen
            | CommandOp::Delete
            | CommandOp::SetRef => {}
        }
    }
    for kind in [ItemKind::Task, ItemKind::Event] {
        match kind {
            ItemKind::Task | ItemKind::Event => {}
        }
    }
    assert_eq!(CommandOp::ALL.len(), 6);
    // and whatever `plan` makes is an edit of a task or an event
    let mut a = Agenda::new();
    let (t, e) = (task(&mut a, "Report", 100), event(&mut a, "Dinner", 100));
    let mut seen_edits = 0;
    for (kind, id) in [("task", t.get()), ("event", e.get())] {
        for op in ["change", "done", "reopen", "delete", "set_ref"] {
            let mut command = json!({ "op": op, "item": kind, "target": target(id) });
            match op {
                "change" => command["fields"] = json!({ "title": "Other" }),
                "set_ref" => command["ref"] = json!("x:1"),
                _ => {}
            }
            let Ok(edit) = run_checked(&a, command) else {
                continue;
            };
            seen_edits += 1;
            let edit = match edit {
                Edit::Referenced { edit, .. } => *edit,
                edit => edit,
            };
            assert!(
                matches!(
                    edit,
                    Edit::Task { .. }
                        | Edit::Event { .. }
                        | Edit::TaskDone { .. }
                        | Edit::TaskDelete { .. }
                        | Edit::EventDelete { .. }
                ),
                "{edit:?}"
            );
        }
    }
    assert!(seen_edits >= 7);
}

fn run_checked(a: &Agenda, command: Value) -> Result<Edit, Outcome> {
    let batch: CommandBatch =
        serde_json::from_value(json!({ "batch": "b-1", "items": [command] })).expect("a batch");
    match check(&batch, &OutletState::new(Epoch(1), 0, 0))
        .remove(0)
        .step
    {
        Step::Run(v) => plan(a, &v, &env(5_000)),
        Step::Refused(class) => Err(Outcome::Refused(class)),
        Step::Resumed => unreachable!("no mark"),
    }
}

#[test]
fn a_referenced_edit_is_only_a_task_or_event_form() {
    let a = Agenda::new();
    let edit = Edit::Referenced {
        edit: Box::new(Edit::Project(ProjectEdit::New {
            title: "x".into(),
            description: String::new(),
        })),
        reference: "x".into(),
    };
    assert_eq!(
        plan_edit(&a, &edit, &env(1)).unwrap_err(),
        Rejected::NotOffered
    );
}

#[test]
fn a_reference_is_at_most_p_ext_ref_max_bytes_in_the_edit_and_in_the_journal() {
    let a = Agenda::new();
    let task = |reference: String| Edit::Referenced {
        edit: Box::new(Edit::NewTask(TaskForm {
            title: "x".into(),
            description: String::new(),
            project: ProjectId::INBOX.get(),
            tags: Vec::new(),
            priority: 0,
            due_date: None,
            due_time: None,
            reminders: Vec::new(),
            done: false,
        })),
        reference,
    };
    let max = "r".repeat(P_EXT_REF_MAX);
    let planned = plan_edit(&a, &task(max.clone()), &env(1)).expect("the longest");
    assert!(matches!(
        plan_edit(&a, &task(format!("{max}r")), &env(1)),
        Err(Rejected::Invalid(Invalid::TextLong { .. }))
    ));
    // the journal refuses a longer one on a record of its own
    let record = |reference: &str, mut planned: Planned| {
        match &mut planned.op {
            Op::TaskSet { task } => task.remote_id = reference.to_owned(),
            _ => unreachable!(),
        }
        Record {
            src: None,
            cmd: None,
            seq: 1,
            at: 1,
            op: planned.op,
        }
    };
    assert!(validate(&a, &record(&max, planned.clone())).is_ok());
    assert!(validate(&a, &record(&format!("{max}r"), planned)).is_err());
    let event = plan_edit(
        &a,
        &Edit::NewEvent(EventForm {
            title: "x".into(),
            start_date: None,
            start_time: None,
            end: EndRow::Point,
            place: String::new(),
            people: Vec::new(),
            notes: String::new(),
            reminders: Vec::new(),
        }),
        &env(1),
    )
    .unwrap();
    let Op::EventSet { event: mut row } = event.op else {
        unreachable!()
    };
    row.remote_id = "r".repeat(P_EXT_REF_MAX + 1);
    let record = Record {
        src: None,
        cmd: None,
        seq: 1,
        at: 1,
        op: Op::EventSet { event: row },
    };
    assert!(validate(&a, &record).is_err());
}

// --- the result -----------------------------------------------------------------------------

#[test]
fn an_outcome_is_the_result_line_of_its_command() {
    let item = ItemRef {
        kind: ItemKind::Task,
        id: 1,
    };
    let result = |o: Outcome| {
        let r = o.result("b-1/2".into());
        (r.cmd, r.outcome, r.class)
    };
    assert_eq!(
        result(Outcome::Unchanged),
        ("b-1/2".into(), CommandOutcome::Unchanged, None)
    );
    assert_eq!(
        result(Outcome::Stale(item)),
        ("b-1/2".into(), CommandOutcome::Stale, None)
    );
    assert_eq!(
        result(Outcome::Refused(RefusalClass::Ambiguous)),
        (
            "b-1/2".into(),
            CommandOutcome::Refused,
            Some(RefusalClass::Ambiguous)
        )
    );
}

#[test]
fn debug_prints_no_word_of_the_user() {
    let mut a = Agenda::new();
    let mut command = create_task("Secret errand");
    command["ref"] = json!("secret:ref");
    let edit = run(&a, command.clone(), 1).unwrap();
    assert!(!format!("{edit:?}").contains("Secret"));
    assert!(!format!("{edit:?}").contains("secret"));
    make(&mut a, command, 1);
    let again = run(&a, create_task("Secret errand"), 2);
    assert!(!format!("{again:?}").contains("Secret"));
}

#[test]
fn a_command_of_the_device_api_is_judged_alone_and_planned_like_the_pulls() {
    let mut a = Agenda::new();
    let create: Command = serde_json::from_value(json!({
        "op": "create", "item": "task", "fields": {"title": "Milk"}
    }))
    .expect("a command");
    let edit = plan_one(&a, create, &env(1_000)).expect("a create plans");
    put(&mut a, &edit, 1_000);
    assert_eq!(a.tasks().count(), 1);
    let bad: Command = serde_json::from_value(json!({
        "op": "create", "item": "task", "fields": {"priority": 9, "title": "x"}
    }))
    .expect("a command");
    assert!(matches!(
        plan_one(&a, bad, &env(1_000)),
        Err(Outcome::Refused(_))
    ));
    let stale: Command = serde_json::from_value(json!({
        "op": "delete", "item": "task", "target": {"id": 1}, "seen": "1970-01-01T00:00:01Z"
    }))
    .expect("a command");
    assert!(matches!(
        plan_one(&a, stale, &env(2_000)),
        Err(Outcome::Stale(_))
    ));
}

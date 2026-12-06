// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The undo lines: the line's codec, the draft a planned command leaves, and the page
//! edit that undoes it (the stamp rule, a create deleted, an item gone).

use serde_json::{json, Value};

use super::*;
use crate::agenda::edit::{plan_edit, Env};
use crate::agenda::journal::{apply, validate, Record};
use crate::outlet::command::{check, plan, Step, Valid};
use crate::outlet::state::{Epoch, OutletState};
use crate::outlet::wire::CommandBatch;

const ZONE: &str = "Europe/Berlin";

fn env(now: i64) -> Env<'static> {
    Env {
        now: Some(UnixSecs::new(now)),
        zone: ZONE,
    }
}

fn valid(command: Value) -> Valid {
    let batch: CommandBatch =
        serde_json::from_value(json!({ "batch": "b-1", "items": [command] })).expect("a batch");
    match check(&batch, &OutletState::new(Epoch(1), 0, 0))
        .remove(0)
        .step
    {
        Step::Run(v) => *v,
        other => panic!("{other:?}"),
    }
}

/// Applies the command at `now` and returns the line it leaves (numbered 1).
fn apply_command(a: &mut Agenda, command: Value, now: i64) -> Option<Line> {
    let v = valid(command);
    let edit = plan(a, &v, &env(now)).expect("the command plans");
    let planned = plan_edit(a, &edit, &env(now)).expect("the edit plans");
    let draft = Draft::of(a, v.op, &planned);
    let record = Record {
        src: None,
        cmd: None,
        seq: 1,
        at: planned.at.get(),
        op: planned.op,
    };
    validate(a, &record).expect("valid");
    apply(a, &record).expect("applies");
    draft.map(|d| d.line(1, UnixSecs::new(now), "b-1/0".to_owned()))
}

fn create(title: &str) -> Value {
    json!({ "op": "create", "item": "task", "ref": "vk:1", "fields": { "title": title } })
}

fn title_of(a: &Agenda, id: u32) -> String {
    let task = a.task(TaskId::new(id).unwrap()).expect("the task");
    a.text(task.body.title).to_owned()
}

fn sealed(line: &Line) -> String {
    line.encode().expect("a line")
}

#[test]
fn a_line_round_trips_with_its_row_and_its_head_without_it() {
    let mut a = Agenda::new();
    apply_command(&mut a, create("Call Anna"), 1_000).expect("a create has a line");
    let line = apply_command(
        &mut a,
        json!({ "op": "change", "item": "task", "target": { "id": 1 }, "fields": { "title": "Phone Anna" } }),
        2_000,
    )
    .expect("a change has a line");
    assert_eq!(line.what, What::Changed);
    assert_eq!(line.after, UnixSecs::new(2_000));
    assert!(matches!(&line.before, Some(Prior::Task(row)) if row.body.title == "Call Anna"));
    let text = sealed(&line);
    assert_eq!(Line::decode(&text), Ok(line.clone()));
    let head = Line::decode_head(&text).expect("a head");
    assert_eq!(head, line.head());
    assert_eq!(head.title, "Phone Anna");
    assert!(!head.undone);
}

#[test]
fn a_title_over_the_name_limit_is_clipped_at_a_word_in_the_line() {
    let mut a = Agenda::new();
    let line = apply_command(
        &mut a,
        create("Instagram-Klon-Entwicklung-Planung-Tattoo-App-Neu-Starten"),
        1_000,
    )
    .unwrap();
    assert_eq!(line.title, "Instagram-Klon-Entwicklung-Planung-\u{2026}");
}

#[test]
fn a_create_has_no_row_before_and_a_delete_has_no_line() {
    let mut a = Agenda::new();
    let line = apply_command(&mut a, create("Call Anna"), 1_000).expect("a line");
    assert_eq!((line.what, line.before.clone()), (What::Created, None));
    assert_eq!(Line::decode(&sealed(&line)), Ok(line));
    let gone = apply_command(
        &mut a,
        json!({ "op": "delete", "item": "task", "target": { "id": 1 } }),
        2_000,
    );
    assert_eq!(gone, None, "a command's delete is not undoable");
}

#[test]
fn done_reopen_and_set_ref_leave_lines_with_the_old_row() {
    let mut a = Agenda::new();
    apply_command(&mut a, create("Call Anna"), 1_000);
    let done = apply_command(
        &mut a,
        json!({ "op": "done", "item": "task", "target": { "id": 1 } }),
        2_000,
    )
    .expect("done");
    assert_eq!(done.what, What::Done);
    assert!(matches!(&done.before, Some(Prior::Task(row)) if !row.done));
    let reopen = apply_command(
        &mut a,
        json!({ "op": "reopen", "item": "task", "target": { "id": 1 } }),
        3_000,
    )
    .expect("reopen");
    assert_eq!(reopen.what, What::Reopened);
    assert!(matches!(&reopen.before, Some(Prior::Task(row)) if row.done));
    let set_ref = apply_command(
        &mut a,
        json!({ "op": "set_ref", "item": "task", "target": { "id": 1 }, "ref": "vk:2" }),
        4_000,
    )
    .expect("set_ref");
    assert_eq!(set_ref.what, What::Changed);
    assert!(matches!(&set_ref.before, Some(Prior::Task(row)) if row.remote_id == "vk:1"));
}

#[test]
fn a_damaged_line_or_a_row_of_another_item_does_not_read() {
    let mut a = Agenda::new();
    apply_command(&mut a, create("Call Anna"), 1_000);
    let line = apply_command(
        &mut a,
        json!({ "op": "done", "item": "task", "target": { "id": 1 } }),
        2_000,
    )
    .unwrap();
    let text = sealed(&line);
    let flipped = text.replacen("Call", "Cell", 1);
    assert_eq!(Line::decode(&flipped), Err(Error::Bad), "the seal");
    assert_eq!(Line::decode_head(&flipped), Err(Error::Bad));
    let other = Line {
        item: Item::Task(9),
        ..line
    };
    assert_eq!(Line::decode(&sealed(&other)), Err(Error::Bad));
}

#[test]
fn a_line_over_the_limit_is_not_written() {
    let mut a = Agenda::new();
    apply_command(&mut a, create("x"), 1_000);
    let mut line = apply_command(
        &mut a,
        json!({ "op": "done", "item": "task", "target": { "id": 1 } }),
        2_000,
    )
    .unwrap();
    line.cmd = "c".repeat(LINE_MAX);
    assert_eq!(line.encode(), Err(Error::TooLong));
}

#[test]
fn undoing_a_change_puts_the_old_row_back_and_a_create_is_deleted() {
    let mut a = Agenda::new();
    let made = apply_command(&mut a, create("Call Anna"), 1_000).unwrap();
    let changed = apply_command(
        &mut a,
        json!({ "op": "change", "item": "task", "target": { "id": 1 }, "fields": { "title": "Phone Anna", "priority": 3 } }),
        2_000,
    )
    .unwrap();
    let undo = edit(&a, &changed, false).expect("clean");
    let planned = plan_edit(&a, &undo, &env(3_000)).expect("plans");
    let record = Record {
        src: None,
        cmd: None,
        seq: 2,
        at: planned.at.get(),
        op: planned.op,
    };
    apply(&mut a, &record).expect("applies");
    assert_eq!(title_of(&a, 1), "Call Anna");
    let task = a.task(TaskId::new(1).unwrap()).unwrap();
    assert_eq!(task.body.priority, 0);
    assert_eq!(a.text(task.remote_id), "vk:1", "the reference is restored");

    // the create's undo is a delete; the item was stamped since, so it asks first
    assert_eq!(
        edit(&a, &made, false).map(|e| plan_edit(&a, &e, &env(4_000))),
        Ok(Err(Rejected::ChangedSince))
    );
    let anyway = edit(&a, &made, true).expect("anyway");
    assert!(matches!(anyway, Edit::TaskDelete { .. }));
    assert!(plan_edit(&a, &anyway, &env(4_000)).is_ok());
}

#[test]
fn the_stamp_rule_a_second_command_since_asks_and_an_untouched_item_does_not() {
    let mut a = Agenda::new();
    apply_command(&mut a, create("Call Anna"), 1_000);
    let first = apply_command(
        &mut a,
        json!({ "op": "change", "item": "task", "target": { "id": 1 }, "fields": { "title": "A" } }),
        2_000,
    )
    .unwrap();
    // right after the command: the item is stamped `after`, nothing asks
    let clean = edit(&a, &first, false).unwrap();
    assert!(plan_edit(&a, &clean, &env(2_500)).is_ok());
    // another change since
    apply_command(
        &mut a,
        json!({ "op": "change", "item": "task", "target": { "id": 1 }, "fields": { "title": "B" } }),
        3_000,
    )
    .unwrap();
    let asks = edit(&a, &first, false).unwrap();
    assert_eq!(
        plan_edit(&a, &asks, &env(3_500)).map(drop),
        Err(Rejected::ChangedSince)
    );
    let anyway = edit(&a, &first, true).unwrap();
    assert!(plan_edit(&a, &anyway, &env(3_500)).is_ok());
}

#[test]
fn an_item_that_is_gone_cannot_be_undone() {
    let mut a = Agenda::new();
    let made = apply_command(&mut a, create("Call Anna"), 1_000).unwrap();
    apply_command(
        &mut a,
        json!({ "op": "delete", "item": "task", "target": { "id": 1 } }),
        2_000,
    );
    assert_eq!(edit(&a, &made, true), Err(Rejected::Gone));
}

#[test]
fn nothing_prints_a_word_of_the_user() {
    let mut a = Agenda::new();
    apply_command(&mut a, create("Secret title"), 1_000);
    let line = apply_command(
        &mut a,
        json!({ "op": "change", "item": "task", "target": { "id": 1 }, "fields": { "title": "Other secret" } }),
        2_000,
    )
    .unwrap();
    let draft = Draft {
        item: line.item,
        what: line.what,
        title: line.title.clone(),
        after: line.after,
        before: line.before.clone(),
    };
    for text in [
        format!("{line:?}"),
        format!("{:?}", line.head()),
        format!("{draft:?}"),
        format!("{:?}", line.before),
    ] {
        assert!(!text.contains("secret"), "{text}");
    }
}

fn a_done_line() -> Line {
    let mut a = Agenda::new();
    apply_command(&mut a, create("Call Anna"), 1_000);
    apply_command(
        &mut a,
        json!({ "op": "done", "item": "task", "target": { "id": 1 } }),
        2_000,
    )
    .unwrap()
}

#[test]
fn a_command_line_has_neither_new_key_and_an_old_line_reads_as_a_command() {
    let line = a_done_line();
    assert_eq!((line.src, line.lost), (Src::Command, false));
    let text = sealed(&line);
    assert!(text.contains("\"cmd\":\"b-1/0\""), "{text}");
    assert!(
        !text.contains("\"src\"") && !text.contains("\"lost\""),
        "{text}"
    );
    assert_eq!(Line::decode(&text).unwrap(), line);
    let head = Line::decode_head(&text).unwrap();
    assert_eq!((head.src, head.lost), (Src::Command, false));
    // a line as the first version wrote it, before the two keys existed
    let old = seal(
        r#"{"n":4,"at":1793541731,"cmd":"b-7/0","item":{"task":3},"op":"created","title":"Call","after":1793541731,"before":null}"#,
    );
    let read = Line::decode(&old).unwrap();
    assert_eq!(
        (read.n, read.src, read.lost, read.cmd.as_str()),
        (4, Src::Command, false, "b-7/0")
    );
    let head = Line::decode_head(&old).unwrap();
    assert_eq!((head.src, head.lost), (Src::Command, false));
}

#[test]
fn a_connector_line_has_src_and_no_cmd_and_a_lost_one_says_so() {
    for lost in [false, true] {
        let mut line = a_done_line();
        line.src = Src::Connector;
        line.lost = lost;
        line.cmd = String::new();
        let text = sealed(&line);
        assert!(text.contains("\"src\":\"connector\""), "{text}");
        assert!(!text.contains("\"cmd\""), "{text}");
        assert_eq!(text.contains("\"lost\":true"), lost, "{text}");
        let back = Line::decode(&text).unwrap();
        assert_eq!(back, line);
        let head = Line::decode_head(&text).unwrap();
        assert_eq!((head.src, head.lost), (Src::Connector, lost));
        assert_eq!(back.head(), head);
    }
}

#[test]
fn a_draft_makes_a_connector_line() {
    let mut a = Agenda::new();
    apply_command(&mut a, create("Call Anna"), 1_000);
    let v = valid(json!({ "op": "done", "item": "task", "target": { "id": 1 } }));
    let edit = plan(&a, &v, &env(2_000)).expect("plans");
    let planned = plan_edit(&a, &edit, &env(2_000)).expect("plans");
    let draft = Draft::of(&a, v.op, &planned).expect("a draft");
    let line = draft.connector_line(7, UnixSecs::new(2_000), true);
    assert_eq!(
        (line.n, line.src, line.lost, line.cmd.as_str()),
        (7, Src::Connector, true, "")
    );
    assert_eq!(Line::decode(&sealed(&line)).unwrap(), line);
}

#[test]
fn the_line_of_a_delete_by_a_connector_is_undone_by_making_the_item_again() {
    let mut a = Agenda::new();
    apply_command(&mut a, create("Call Anna"), 1_000).expect("a line");
    let row = TaskRow::of(&a, a.task(TaskId::new(1).unwrap()).expect("the task"));
    let draft = Draft::connector(
        Item::Task(1),
        What::Deleted,
        "Call Anna",
        UnixSecs::new(3_000),
        Some(Prior::Task(row)),
    );
    let line = draft.connector_line(2, UnixSecs::new(3_000), false);
    let text = sealed(&line);
    assert!(text.contains(r#""op":"deleted""#), "{text}");
    assert_eq!(Line::decode(&text), Ok(line.clone()));
    // the item is gone (the delete was applied); the edit does not need it
    let id = TaskId::new(1).unwrap();
    a.remove_task(id);
    let edit = edit(&a, &line, false).expect("an edit");
    let Edit::Referenced { edit, .. } = edit else {
        panic!("a referenced edit");
    };
    assert!(matches!(*edit, Edit::NewTask(_)));
    let planned = plan_edit(
        &a,
        &Edit::Referenced {
            edit,
            reference: String::new(),
        },
        &env(4_000),
    )
    .expect("plans");
    apply(
        &mut a,
        &Record {
            src: None,
            cmd: None,
            seq: 2,
            at: planned.at.get(),
            op: planned.op,
        },
    )
    .expect("applies");
    assert_eq!(a.tasks().count(), 1);
    assert_ne!(a.tasks().next().unwrap().id, id, "a new number");
}

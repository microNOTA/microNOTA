// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The command batch n8n answers with and the results the device reports.

use serde_json::{json, Value};

use crate::outlet::wire::{
    cmd_id, split_cmd, Command, CommandBatch, CommandFields, CommandOp, CommandOutcome,
    CommandResult, CommandResults, End, Item, ItemKind, Local, NewReminder, Patch, PullAnswer,
    RefusalClass,
};
use crate::params::K_OUT_FORMAT;

fn value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).expect("serializes")
}

fn command(item: &Item) -> &Command {
    match item {
        Item::Command(c) => c,
        Item::Malformed => panic!("a command"),
    }
}

/// An answer with one command of every op.
fn answer_text() -> Value {
    json!({
        "format": 1,
        "commands": {
            "batch": "b-19",
            "items": [
                {"id": "a", "op": "create", "item": "task",
                 "fields": {"title": "Call Anna", "due": {"date": "2026-11-05", "time": "15:00"},
                            "priority": 3, "project": "Work", "tags": ["calls"],
                            "reminders": [{"before": 30}, {"at": {"date": "2026-11-05", "time": "08:00"}}]},
                 "ref": "vk:42"},
                {"id": "b", "op": "change", "item": "event", "target": {"id": 12},
                 "seen": "2026-11-01T14:02:11Z",
                 "fields": {"start": {"date": "2026-11-06"}, "end": {"minutes": 45},
                            "place": "Main Street 4", "people": ["Ana"]}},
                {"id": "c", "op": "done", "item": "task", "target": {"ref": "vk:42"}},
                {"id": "d", "op": "reopen", "item": "task", "target": {"id": 3}},
                {"id": "e", "op": "delete", "item": "event", "target": {"id": 4}},
                {"id": "f", "op": "set_ref", "item": "task", "target": {"id": 5}, "ref": ""}
            ]
        }
    })
}

#[test]
fn the_documented_answer_reads_into_its_commands() {
    let answer: PullAnswer = serde_json::from_value(answer_text()).expect("reads");
    assert_eq!(answer.format, K_OUT_FORMAT);
    assert_eq!(answer.commands.batch, "b-19");
    let items = &answer.commands.items;
    let ops: Vec<_> = items.iter().map(|i| command(i).op).collect();
    assert_eq!(
        ops,
        [
            CommandOp::Create,
            CommandOp::Change,
            CommandOp::Done,
            CommandOp::Reopen,
            CommandOp::Delete,
            CommandOp::SetRef
        ]
    );
    let create = command(&items[0]);
    assert_eq!(create.item, ItemKind::Task);
    assert_eq!(create.reference.as_deref(), Some("vk:42"));
    assert!(create.target.is_none());
    let f = create.fields.as_ref().expect("fields");
    assert_eq!(f.title.as_deref(), Some("Call Anna"));
    assert_eq!(
        f.due,
        Patch::Set(Local {
            date: "2026-11-05".to_owned(),
            time: Some("15:00".to_owned())
        })
    );
    assert_eq!(f.priority, Some(3));
    assert_eq!(f.tags, Some(vec!["calls".to_owned()]));
    assert_eq!(
        f.reminders,
        Some(vec![
            NewReminder {
                at: None,
                before: Some(30)
            },
            NewReminder {
                at: Some(Local {
                    date: "2026-11-05".to_owned(),
                    time: Some("08:00".to_owned())
                }),
                before: None
            }
        ])
    );
    let change = command(&items[1]);
    assert_eq!(change.target.as_ref().and_then(|t| t.id), Some(12));
    assert_eq!(change.seen.as_deref(), Some("2026-11-01T14:02:11Z"));
    let f = change.fields.as_ref().expect("fields");
    assert_eq!(f.end, Patch::Set(End::Minutes(45)));
    assert!(!f.start.is_keep());
    assert!(f.due.is_keep());
    let by_ref = command(&items[2]);
    assert_eq!(
        by_ref.target.as_ref().and_then(|t| t.reference.as_deref()),
        Some("vk:42")
    );
    assert_eq!(command(&items[5]).reference.as_deref(), Some(""));
}

#[test]
fn a_command_written_and_read_again_is_the_same() {
    let answer: PullAnswer = serde_json::from_value(answer_text()).expect("reads");
    let again: PullAnswer = serde_json::from_value(value(&answer)).expect("reads back");
    assert!(again == answer);
}

#[test]
fn null_clears_and_absent_leaves_alone() {
    let f: CommandFields =
        serde_json::from_value(json!({"due": null, "end": null, "title": "x"})).expect("reads");
    assert_eq!(f.due, Patch::Clear);
    assert_eq!(f.end, Patch::Clear);
    assert!(f.start.is_keep());
    let v = value(&CommandFields {
        title: Some("x".to_owned()),
        due: Patch::Set(Local {
            date: "2026-11-05".to_owned(),
            time: None,
        }),
        ..CommandFields::default()
    });
    assert_eq!(
        v,
        json!({"title": "x", "due": {"date": "2026-11-05", "time": null}})
    );
    // An empty set of fields writes nothing and reads back as itself.
    let none = value(&CommandFields::default());
    assert_eq!(none, json!({}));
    let back: CommandFields = serde_json::from_value(none).expect("reads");
    assert!(back == CommandFields::default());
}

#[test]
fn an_item_that_is_not_a_command_keeps_its_place() {
    let batch: CommandBatch = serde_json::from_value(json!({
        "batch": "b-1",
        "items": [
            {"op": "done", "item": "task", "target": {"id": 1}},
            {"op": "explode", "item": "task"},
            7,
            "done",
            null,
            {"op": "done"},
            {"op": "delete", "item": "event", "target": {"id": 2}}
        ]
    }))
    .expect("the batch reads");
    let shape: Vec<bool> = batch
        .items
        .iter()
        .map(|i| matches!(i, Item::Command(_)))
        .collect();
    assert_eq!(shape, [true, false, false, false, false, false, true]);
    assert_eq!(command(&batch.items[6]).op, CommandOp::Delete);
    // A malformed place is written as null and still a place.
    assert_eq!(value(&batch)["items"][1], Value::Null);
}

#[test]
fn a_batch_without_its_name_or_list_does_not_read() {
    for bad in [
        json!({"items": []}),
        json!({"batch": "b"}),
        json!({"batch": "b", "items": {"op": "done"}}),
        json!({"batch": 4, "items": []}),
        json!([]),
    ] {
        assert!(serde_json::from_value::<CommandBatch>(bad).is_err());
    }
}

#[test]
fn an_answer_is_read_only_when_it_holds_commands() {
    let body = answer_text().to_string();
    let read = PullAnswer::read(body.as_bytes())
        .expect("a batch")
        .expect("an answer");
    assert_eq!(read.commands.items.len(), 6);
    for none in ["", "ok", "<html>", "[]", "{}", r#"{"format":1}"#, "null"] {
        assert_eq!(PullAnswer::read(none.as_bytes()), Ok(None), "{none}");
    }
    for bad in [
        r#"{"commands":[]}"#,
        r#"{"commands":{"batch":"b"}}"#,
        r#"{"commands":"x"}"#,
        r#"{"commands":null}"#,
    ] {
        assert!(PullAnswer::read(bad.as_bytes()).is_err(), "{bad}");
    }
}

#[test]
fn a_missing_format_reads_as_the_current_one() {
    let a = PullAnswer::read(br#"{"commands":{"batch":"b","items":[]}}"#)
        .expect("a batch")
        .expect("an answer");
    assert_eq!(a.format, K_OUT_FORMAT);
    let made = PullAnswer::new(CommandBatch {
        batch: "b".to_owned(),
        items: Vec::new(),
    });
    assert_eq!(
        value(&made),
        json!({"format": 1, "commands": {"batch": "b", "items": []}})
    );
}

#[test]
fn the_results_are_one_record_per_batch() {
    let results = CommandResults::new(
        "b-18",
        vec![
            CommandResult {
                cmd: cmd_id("b-18", 0),
                outcome: CommandOutcome::Applied,
                class: None,
            },
            CommandResult {
                cmd: cmd_id("b-18", 1),
                outcome: CommandOutcome::Stale,
                class: None,
            },
            CommandResult {
                cmd: cmd_id("b-18", 2),
                outcome: CommandOutcome::Refused,
                class: Some(RefusalClass::Ambiguous),
            },
        ],
    );
    assert_eq!(
        value(&results),
        json!({
            "kind": "command.result",
            "format": 1,
            "batch": "b-18",
            "results": [
                {"cmd": "b-18/0", "outcome": "applied"},
                {"cmd": "b-18/1", "outcome": "stale"},
                {"cmd": "b-18/2", "outcome": "refused", "class": "ambiguous"}
            ]
        })
    );
    let back: CommandResults = serde_json::from_value(value(&results)).expect("reads back");
    assert!(back == results);
}

#[test]
fn the_wire_strings_of_commands_outcomes_and_classes() {
    for (op, name) in CommandOp::ALL
        .iter()
        .zip(["create", "change", "done", "reopen", "delete", "set_ref"])
    {
        assert_eq!(value(op), json!(name));
        assert_eq!(op.as_str(), name);
    }
    for (o, name) in CommandOutcome::ALL
        .iter()
        .zip(["applied", "unchanged", "stale", "refused"])
    {
        assert_eq!(value(o), json!(name));
    }
    for (c, name) in
        RefusalClass::ALL
            .iter()
            .zip(["unknown", "ambiguous", "invalid", "limit", "malformed"])
    {
        assert_eq!(value(c), json!(name));
    }
}

#[test]
fn a_command_is_named_by_its_batch_and_place() {
    assert_eq!(cmd_id("b-18", 2), "b-18/2");
    assert_eq!(split_cmd("b-18/2"), Some(("b-18", 2)));
    assert_eq!(split_cmd("a/b/12"), Some(("a/b", 12)));
    for bad in ["", "b-18", "b-18/", "b-18/x", "/-1"] {
        assert_eq!(split_cmd(bad), None, "{bad}");
    }
}

#[test]
fn debug_prints_the_type_only() {
    let answer: PullAnswer = serde_json::from_value(answer_text()).expect("reads");
    assert_eq!(format!("{answer:?}"), "PullAnswer");
    assert_eq!(format!("{:?}", answer.commands.items[0]), "Item");
    assert_eq!(format!("{:?}", answer.commands), "CommandBatch");
}

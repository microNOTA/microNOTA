// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The check of a pull's commands: a table per class, the cap, the resume rule, the
//! target and a property test that no batch panics.

use proptest::prelude::*;
use serde_json::{json, Value};

use super::*;
use crate::agenda::model::{Event, ProjectId, Source, Task, TaskBody};
use crate::outlet::state::Epoch;
use crate::outlet::wire::PullAnswer;

fn state() -> OutletState {
    OutletState::new(Epoch(1), 0, 0)
}

fn batch(items: Vec<Value>) -> CommandBatch {
    serde_json::from_value(json!({ "batch": "b-1", "items": items })).expect("a batch")
}

fn step(command: Value) -> Step {
    let checked = check(&batch(vec![command]), &state());
    assert_eq!(checked.len(), 1);
    checked.into_iter().next().expect("one").step
}

fn valid(command: Value) -> Valid {
    match step(command.clone()) {
        Step::Run(v) => *v,
        other => panic!("{command} gave {other:?}"),
    }
}

fn refused(command: Value) -> RefusalClass {
    match step(command.clone()) {
        Step::Refused(class) => class,
        other => panic!("{command} gave {other:?}"),
    }
}

/// The plan's limit from the parameter itself, not from the module's helper.
fn cap() -> usize {
    usize::try_from(P_PULL_MAX).unwrap()
}

fn long(n: usize) -> String {
    "x".repeat(n)
}

fn create_task(fields: Value) -> Value {
    json!({ "op": "create", "item": "task", "fields": fields })
}

fn change(item: &str, fields: Value) -> Value {
    json!({ "op": "change", "item": item, "target": { "id": 1 }, "fields": fields })
}

// --- what passes ----------------------------------------------------------------------------

#[test]
fn every_op_has_a_command_that_passes() {
    let create = valid(json!({
        "id": "n8n-7", "op": "create", "item": "task", "ref": "vk:42",
        "fields": { "title": "Call Anna", "due": { "date": "2026-11-03", "time": "09:30" },
                    "priority": 3, "tags": ["home"], "project": "Work",
                    "reminders": [{ "at": { "date": "2026-11-03", "time": "09:00" } }, { "before": 15 }] }
    }));
    assert_eq!(create.op, CommandOp::Create);
    assert_eq!(create.aim, None);
    assert_eq!(create.reference.as_deref(), Some("vk:42"));
    assert_eq!(
        create.fields.expect("fields").title.as_deref(),
        Some("Call Anna")
    );

    let seen = "2026-10-31T08:00:00Z";
    let edit = valid(json!({
        "op": "change", "item": "event", "target": { "ref": "cal:9" }, "seen": seen,
        "fields": { "start": { "date": "2026-11-03", "time": "14:00" },
                    "end": { "until": { "date": "2026-11-03", "time": "15:00" } },
                    "place": "Room 2", "people": ["Anna"], "notes": "bring it" }
    }));
    assert_eq!(edit.aim, Some(Aim::Ref("cal:9".into())));
    assert_eq!(edit.seen, parse_utc(seen));

    for op in ["done", "reopen", "delete"] {
        let v = valid(json!({ "op": op, "item": "task", "target": { "id": 4 } }));
        assert_eq!(
            (v.aim, v.fields, v.reference),
            (Some(Aim::Id(4)), None, None)
        );
    }
    let gone = valid(json!({ "op": "delete", "item": "event", "target": { "id": 2 } }));
    assert_eq!(gone.item, ItemKind::Event);

    let set =
        valid(json!({ "op": "set_ref", "item": "task", "target": { "id": 4 }, "ref": "vk:1" }));
    assert_eq!(set.reference.as_deref(), Some("vk:1"));
    let clear = valid(json!({ "op": "set_ref", "item": "task", "target": { "id": 4 }, "ref": "" }));
    assert_eq!(clear.reference.as_deref(), Some(""), "an empty ref clears");
}

#[test]
fn the_edges_of_every_limit_pass() {
    let text = long(K_TEXT_MAX);
    let name = long(K_NAME_MAX);
    valid(create_task(
        json!({ "title": text, "description": text, "project": name, "tags": [name], "priority": 5 }),
    ));
    valid(change(
        "event",
        json!({ "place": text, "notes": text, "people": [name] }),
    ));
    let reminders: Vec<Value> = (0..REMINDERS_MAX).map(|_| json!({ "before": 5 })).collect();
    valid(change("task", json!({ "reminders": reminders })));
    valid(
        json!({ "op": "set_ref", "item": "task", "target": { "id": 1 }, "ref": long(P_EXT_REF_MAX) }),
    );
    valid(change("task", json!({})));
    let multibyte = "é".repeat(K_TEXT_MAX);
    valid(create_task(json!({ "title": multibyte })));
}

#[test]
fn a_patch_keeps_clears_or_sets() {
    let v = valid(change("task", json!({ "due": null })));
    assert_eq!(v.fields.expect("fields").due, Patch::Clear);
    let v = valid(change("event", json!({ "end": null })));
    assert_eq!(v.fields.expect("fields").end, Patch::Clear);
    let v = valid(change("event", json!({ "end": { "minutes": 30 } })));
    assert_eq!(v.fields.expect("fields").end, Patch::Set(End::Minutes(30)));
}

// --- malformed ------------------------------------------------------------------------------

#[test]
fn a_place_that_holds_no_command_is_malformed_and_keeps_its_number() {
    let b = batch(vec![
        json!({ "op": "done", "item": "task", "target": { "id": 1 } }),
        json!(null),
        json!(7),
        json!({ "op": "explode", "item": "task" }),
        json!({ "op": "done", "item": "task", "target": { "id": 2 } }),
    ]);
    let checked = check(&b, &state());
    let indexes: Vec<u32> = checked.iter().map(|c| c.index).collect();
    assert_eq!(indexes, [0, 1, 2, 3, 4]);
    let steps: Vec<bool> = checked
        .iter()
        .map(|c| matches!(c.step, Step::Refused(RefusalClass::Malformed)))
        .collect();
    assert_eq!(steps, [false, true, true, true, false]);
}

#[test]
fn a_shape_that_is_wrong_is_malformed() {
    let task = |t: Value| json!({ "op": "done", "item": "task", "target": t });
    let cases = [
        // the target
        ("no target", json!({ "op": "done", "item": "task" })),
        ("both", task(json!({ "id": 1, "ref": "a" }))),
        ("neither", task(json!({}))),
        ("empty ref", task(json!({ "ref": "" }))),
        (
            "a create with a target",
            json!({ "op": "create", "item": "task", "target": { "id": 1 }, "fields": { "title": "t" } }),
        ),
        // seen
        (
            "seen that is no instant",
            json!({ "op": "done", "item": "task", "target": { "id": 1 }, "seen": "yesterday" }),
        ),
        (
            "seen with a zone",
            json!({ "op": "done", "item": "task", "target": { "id": 1 }, "seen": "2026-10-31T08:00:00+01:00" }),
        ),
        (
            "seen on a create",
            json!({ "op": "create", "item": "task", "seen": "2026-10-31T08:00:00Z", "fields": { "title": "t" } }),
        ),
        // fields where they do not belong or are missing
        (
            "done an event",
            json!({ "op": "done", "item": "event", "target": { "id": 1 } }),
        ),
        (
            "reopen an event",
            json!({ "op": "reopen", "item": "event", "target": { "id": 1 } }),
        ),
        (
            "a create with no fields",
            json!({ "op": "create", "item": "task" }),
        ),
        (
            "a create with no title",
            create_task(json!({ "priority": 2 })),
        ),
        (
            "a change with no fields",
            json!({ "op": "change", "item": "task", "target": { "id": 1 } }),
        ),
        (
            "fields on a done",
            json!({ "op": "done", "item": "task", "target": { "id": 1 }, "fields": {} }),
        ),
        (
            "fields on a delete",
            json!({ "op": "delete", "item": "task", "target": { "id": 1 }, "fields": { "title": "t" } }),
        ),
        (
            "fields on a set_ref",
            json!({ "op": "set_ref", "item": "task", "target": { "id": 1 }, "ref": "a", "fields": {} }),
        ),
        (
            "a set_ref with no ref",
            json!({ "op": "set_ref", "item": "task", "target": { "id": 1 } }),
        ),
        (
            "a ref on a change",
            json!({ "op": "change", "item": "task", "target": { "id": 1 }, "fields": {}, "ref": "a" }),
        ),
        (
            "a ref on a done",
            json!({ "op": "done", "item": "task", "target": { "id": 1 }, "ref": "a" }),
        ),
        // an item's own fields
        (
            "due on an event",
            change("event", json!({ "due": { "date": "2026-11-03" } })),
        ),
        (
            "due cleared on an event",
            change("event", json!({ "due": null })),
        ),
        (
            "a description on an event",
            change("event", json!({ "description": "d" })),
        ),
        (
            "a priority on an event",
            change("event", json!({ "priority": 1 })),
        ),
        (
            "a project on an event",
            change("event", json!({ "project": "p" })),
        ),
        ("tags on an event", change("event", json!({ "tags": [] }))),
        (
            "start on a task",
            change("task", json!({ "start": { "date": "2026-11-03" } })),
        ),
        ("end on a task", change("task", json!({ "end": null }))),
        ("a place on a task", change("task", json!({ "place": "p" }))),
        ("people on a task", change("task", json!({ "people": [] }))),
        ("notes on a task", change("task", json!({ "notes": "n" }))),
        // dates that do not read
        (
            "a date that does not exist",
            change("task", json!({ "due": { "date": "2026-02-30" } })),
        ),
        (
            "a date in words",
            change("task", json!({ "due": { "date": "tomorrow" } })),
        ),
        (
            "a time that does not read",
            change(
                "task",
                json!({ "due": { "date": "2026-11-03", "time": "9:5" } }),
            ),
        ),
        (
            "24:00",
            change(
                "event",
                json!({ "start": { "date": "2026-11-03", "time": "24:00" } }),
            ),
        ),
        (
            "an end date that does not read",
            change(
                "event",
                json!({ "end": { "until": { "date": "2026-13-01" } } }),
            ),
        ),
        (
            "a reminder date that does not read",
            change(
                "task",
                json!({ "reminders": [{ "at": { "date": "x", "time": "09:00" } }] }),
            ),
        ),
        (
            "a reminder with both",
            change(
                "task",
                json!({ "reminders": [{ "at": { "date": "2026-11-03", "time": "09:00" }, "before": 5 }] }),
            ),
        ),
        (
            "a reminder with neither",
            change("task", json!({ "reminders": [{}] })),
        ),
    ];
    for (what, command) in cases {
        assert_eq!(refused(command), RefusalClass::Malformed, "{what}");
    }
}

// --- limits and invalid ---------------------------------------------------------------------

#[test]
fn a_length_or_count_over_the_limit_is_a_limit() {
    let text = long(K_TEXT_MAX + 1);
    let name = long(K_NAME_MAX + 1);
    let many: Vec<Value> = (0..=REMINDERS_MAX)
        .map(|_| json!({ "before": 5 }))
        .collect();
    let cases = [
        ("title", create_task(json!({ "title": text }))),
        (
            "description",
            change("task", json!({ "description": text })),
        ),
        ("place", change("event", json!({ "place": text }))),
        ("notes", change("event", json!({ "notes": text }))),
        (
            "a person",
            change("event", json!({ "people": ["Anna", name] })),
        ),
        ("a tag", change("task", json!({ "tags": [name] }))),
        ("a project", change("task", json!({ "project": name }))),
        ("reminders", change("task", json!({ "reminders": many }))),
        (
            "a ref on a create",
            json!({ "op": "create", "item": "task", "ref": long(P_EXT_REF_MAX + 1), "fields": { "title": "t" } }),
        ),
        (
            "a ref on a set_ref",
            json!({ "op": "set_ref", "item": "task", "target": { "id": 1 }, "ref": long(P_EXT_REF_MAX + 1) }),
        ),
        (
            "a target ref",
            json!({ "op": "done", "item": "task", "target": { "ref": long(P_EXT_REF_MAX + 1) } }),
        ),
        (
            "a title of many characters",
            create_task(json!({ "title": "é".repeat(K_TEXT_MAX + 1) })),
        ),
    ];
    for (what, command) in cases {
        assert_eq!(refused(command), RefusalClass::Limit, "{what}");
    }
}

#[test]
fn a_value_the_device_refuses_is_invalid() {
    let cases = [
        ("an empty title", create_task(json!({ "title": "" }))),
        ("a blank title", create_task(json!({ "title": " \t " }))),
        (
            "a title changed to nothing",
            change("task", json!({ "title": "  " })),
        ),
        (
            "a priority over 5",
            change("task", json!({ "priority": 6 })),
        ),
        ("an empty project", change("task", json!({ "project": "" }))),
        (
            "an empty tag",
            change("task", json!({ "tags": ["ok", " "] })),
        ),
        (
            "an end of no minutes",
            change("event", json!({ "end": { "minutes": 0 } })),
        ),
        (
            "a reminder with no time",
            change(
                "task",
                json!({ "reminders": [{ "at": { "date": "2026-11-03" } }] }),
            ),
        ),
    ];
    for (what, command) in cases {
        assert_eq!(refused(command), RefusalClass::Invalid, "{what}");
    }
}

#[test]
fn the_shape_is_judged_before_the_rest() {
    let both = json!({ "op": "change", "item": "task", "target": { "id": 1 },
        "fields": { "title": long(K_TEXT_MAX + 1), "start": { "date": "2026-11-03" } } });
    assert_eq!(refused(both), RefusalClass::Malformed);
    let limit_first = change(
        "task",
        json!({ "title": long(K_TEXT_MAX + 1), "priority": 9 }),
    );
    assert_eq!(refused(limit_first), RefusalClass::Limit);
}

// --- the cap and the resume rule ------------------------------------------------------------

fn done(n: usize) -> Vec<Value> {
    (0..n)
        .map(|i| json!({ "op": "done", "item": "task", "target": { "id": i + 1 } }))
        .collect()
}

#[test]
fn at_most_p_pull_max_commands_are_taken_and_the_rest_wait() {
    let at = cap();
    let exact = batch(done(at));
    assert_eq!(check(&exact, &state()).len(), at);
    assert_eq!(deferred(&exact), 0);

    let over = batch(done(at + 7));
    let checked = check(&over, &state());
    assert_eq!(checked.len(), at);
    assert_eq!(
        checked.last().map(|c| c.index),
        Some(u32::try_from(at - 1).unwrap())
    );
    assert_eq!(deferred(&over), 7);
    assert_eq!(deferred(&batch(Vec::new())), 0);
    assert!(check(&batch(Vec::new()), &state()).is_empty());
}

#[test]
fn commands_up_to_the_mark_are_applied_without_applying_again() {
    let mut items = done(5);
    items[1] = json!(null);
    let b = batch(items);
    let mut s = state();
    s.command_applied("b-1", 2);
    let checked = check(&b, &s);
    let steps: Vec<&Step> = checked.iter().map(|c| &c.step).collect();
    assert!(matches!(steps[0], Step::Resumed));
    assert!(
        matches!(steps[1], Step::Resumed),
        "a place at or below the mark is resumed whatever it holds"
    );
    assert!(matches!(steps[2], Step::Resumed));
    assert!(matches!(steps[3], Step::Run(_)));
    assert!(matches!(steps[4], Step::Run(_)));

    let resumed = checked[2].settled("b-1").expect("settled");
    assert_eq!(resumed.cmd, "b-1/2");
    assert_eq!(resumed.outcome, CommandOutcome::Applied);
    assert_eq!(resumed.class, None);
    assert!(
        checked[3].settled("b-1").is_none(),
        "a command to run has no result yet"
    );
}

#[test]
fn the_mark_of_another_batch_resumes_nothing() {
    let mut s = state();
    s.command_applied("b-0", 9);
    let checked = check(&batch(done(3)), &s);
    assert!(checked.iter().all(|c| matches!(c.step, Step::Run(_))));
}

#[test]
fn a_refused_command_has_its_result() {
    let checked = check(&batch(vec![json!(null)]), &state());
    let result = checked[0].settled("b-1").expect("settled");
    assert_eq!(result.cmd, "b-1/0");
    assert_eq!(result.outcome, CommandOutcome::Refused);
    assert_eq!(result.class, Some(RefusalClass::Malformed));
}

// --- the target -----------------------------------------------------------------------------

fn agenda() -> Agenda {
    let mut a = Agenda::new();
    let at = UnixSecs::new(10);
    for (title, reference) in [
        ("one", "vk:1"),
        ("two", "dup"),
        ("three", "dup"),
        ("four", ""),
    ] {
        let title = a.add_text(title).expect("text");
        let reference = a.add_text(reference).expect("text");
        a.add_task(|id| {
            let mut t = Task::new(id, TaskBody::new(title, ProjectId::INBOX), Source::Page, at);
            t.remote_id = reference;
            t
        })
        .expect("task");
    }
    for (title, reference) in [("meet", "dup"), ("lunch", "cal:2")] {
        let title = a.add_text(title).expect("text");
        let reference = a.add_text(reference).expect("text");
        a.add_event(|id| {
            let mut e = Event::new(id, title, Source::Page, at);
            e.remote_id = reference;
            e
        })
        .expect("event");
    }
    a
}

fn found(kind: ItemKind, aim: Aim) -> Result<Found, RefusalClass> {
    resolve(&agenda(), kind, &aim)
}

#[test]
fn a_target_by_id_is_found_or_unknown() {
    let id = |n| Aim::Id(n);
    assert_eq!(
        found(ItemKind::Task, id(2)),
        Ok(Found::Task(TaskId::new(2).unwrap()))
    );
    assert_eq!(
        found(ItemKind::Event, id(1)),
        Ok(Found::Event(EventId::new(1).unwrap()))
    );
    assert_eq!(found(ItemKind::Task, id(5)), Err(RefusalClass::Unknown));
    assert_eq!(found(ItemKind::Task, id(0)), Err(RefusalClass::Unknown));
    assert_eq!(found(ItemKind::Event, id(3)), Err(RefusalClass::Unknown));
    assert_eq!(
        found(ItemKind::Event, id(u32::MAX)),
        Err(RefusalClass::Unknown)
    );
}

#[test]
fn a_target_by_reference_is_one_none_or_two() {
    let by = |r: &str| Aim::Ref(r.to_owned());
    assert_eq!(
        found(ItemKind::Task, by("vk:1")),
        Ok(Found::Task(TaskId::new(1).unwrap()))
    );
    assert_eq!(
        found(ItemKind::Event, by("cal:2")),
        Ok(Found::Event(EventId::new(2).unwrap()))
    );
    assert_eq!(
        found(ItemKind::Task, by("nope")),
        Err(RefusalClass::Unknown)
    );
    assert_eq!(
        found(ItemKind::Task, by("dup")),
        Err(RefusalClass::Ambiguous)
    );
    assert_eq!(
        found(ItemKind::Event, by("dup")),
        Ok(Found::Event(EventId::new(1).unwrap())),
        "the same reference on a task and an event names each by its kind"
    );
    assert_eq!(
        found(ItemKind::Event, by("vk:1")),
        Err(RefusalClass::Unknown)
    );
}

#[test]
fn an_empty_target_reference_never_matches_the_items_without_one() {
    assert_eq!(
        refused(json!({ "op": "done", "item": "task", "target": { "ref": "" } })),
        RefusalClass::Malformed
    );
    assert_eq!(
        found(ItemKind::Task, Aim::Ref(String::new())),
        Err(RefusalClass::Unknown),
        "and resolve does not find the item without a reference either"
    );
}

// --- privacy and fuzz -----------------------------------------------------------------------

#[test]
fn debug_prints_no_word_of_the_user() {
    let checked = check(
        &batch(vec![create_task(
            json!({ "title": "Secret errand", "notes": null }),
        )]),
        &state(),
    );
    let printed = format!("{checked:?}");
    assert!(!printed.contains("Secret"), "{printed}");
    assert!(printed.contains("create"));
}

fn word() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just("2026-11-03".to_owned()),
        Just("09:30".to_owned()),
        Just("2026-10-31T08:00:00Z".to_owned()),
        Just("vk:1".to_owned()),
        Just("dup".to_owned()),
        "\\PC{0,12}",
        (K_NAME_MAX - 1..K_NAME_MAX + 3).prop_map(long),
        (P_EXT_REF_MAX - 1..P_EXT_REF_MAX + 3).prop_map(long),
    ]
}

fn local() -> impl Strategy<Value = Value> {
    (word(), proptest::option::of(word()))
        .prop_map(|(date, time)| json!({ "date": date, "time": time }))
}

fn leaf() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<u32>().prop_map(Value::from),
        word().prop_map(Value::from),
        local(),
        proptest::collection::vec(word(), 0..4).prop_map(Value::from),
        proptest::collection::vec(
            prop_oneof![
                local().prop_map(|at| json!({ "at": at })),
                any::<u32>().prop_map(|m| json!({ "before": m })),
                Just(json!({}))
            ],
            0..8
        )
        .prop_map(Value::from),
    ]
}

fn fields() -> impl Strategy<Value = Value> {
    let keys = [
        "title",
        "description",
        "due",
        "start",
        "end",
        "place",
        "people",
        "notes",
        "priority",
        "project",
        "tags",
        "reminders",
    ];
    proptest::collection::vec((proptest::sample::select(keys.to_vec()), leaf()), 0..8).prop_map(
        |pairs| Value::Object(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()),
    )
}

fn command() -> impl Strategy<Value = Value> {
    let ops = [
        "create", "change", "done", "reopen", "delete", "set_ref", "bogus",
    ];
    let target = prop_oneof![
        Just(Value::Null),
        any::<u32>().prop_map(|id| json!({ "id": id })),
        word().prop_map(|r| json!({ "ref": r })),
        (any::<u32>(), word()).prop_map(|(id, r)| json!({ "id": id, "ref": r })),
        Just(json!({})),
    ];
    (
        proptest::sample::select(ops.to_vec()),
        proptest::sample::select(vec!["task", "event", "memo"]),
        target,
        proptest::option::of(word()),
        proptest::option::of(fields()),
        proptest::option::of(word()),
        proptest::option::of(leaf()),
    )
        .prop_map(|(op, item, target, seen, fields, reference, junk)| {
            let mut c = json!({ "op": op, "item": item, "target": target });
            if let Some(s) = seen {
                c["seen"] = s.into();
            }
            if let Some(f) = fields {
                c["fields"] = f;
            }
            if let Some(r) = reference {
                c["ref"] = r.into();
            }
            if let Some(j) = junk {
                c["fields"] = j;
            }
            c
        })
}

fn items() -> impl Strategy<Value = Vec<Value>> {
    proptest::collection::vec(prop_oneof![command(), leaf()], 0..70)
}

fn holds(batch: &CommandBatch, s: &OutletState) {
    let agenda = agenda();
    let checked = check(batch, s);
    assert_eq!(checked.len(), batch.items.len().min(cap()));
    for (at, c) in checked.iter().enumerate() {
        assert_eq!(usize::try_from(c.index).unwrap(), at);
        let _ = c.settled(&batch.batch);
        if let Step::Run(v) = &c.step {
            assert_eq!(v.aim.is_none(), v.op == CommandOp::Create);
            assert_eq!(
                v.fields.is_some(),
                matches!(v.op, CommandOp::Create | CommandOp::Change)
            );
            if let Some(aim) = &v.aim {
                let _ = resolve(&agenda, v.item, aim);
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn no_batch_panics(items in items(), mark in proptest::option::of(0u32..80)) {
        let batch: CommandBatch = serde_json::from_value(json!({ "batch": "b-1", "items": items }))
            .expect("items of any shape read");
        let mut s = state();
        if let Some(i) = mark {
            s.command_applied("b-1", i);
        }
        holds(&batch, &s);
    }

    #[test]
    fn no_body_panics(body in proptest::collection::vec(any::<u8>(), 0..300)) {
        if let Ok(Some(PullAnswer { commands, .. })) = PullAnswer::read(&body) {
            holds(&commands, &state());
        }
    }

    #[test]
    fn no_command_in_a_valid_answer_panics(items in items()) {
        let body = json!({ "format": 1, "commands": { "batch": "b-2", "items": items } }).to_string();
        let answer = PullAnswer::read(body.as_bytes()).expect("a batch").expect("commands");
        holds(&answer.commands, &state());
    }
}

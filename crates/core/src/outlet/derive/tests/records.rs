// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One test per row of the derivation table: the events each
//! journal operation gives, in their order, over the fixture agenda.

use serde_json::json;

use super::{data, fresh, kinds, record, row, shape, step};
use crate::agenda::journal::{
    ChangeKindRow, ChangeRow, EventRow, FieldsRow, ItemRow, MemoRow, MoreRow, Op, OriginRow,
    Outcome, PendingRow, ProjectRow, QuestionRow, RereadRow, RuleRow, SeriesRow, Src, TagRow,
    TaskRow, WholeRow, ZonesRow,
};
use crate::outlet::derive::{derive, Before};
use crate::outlet::wire::tests::fixture::{event, plain_event, plain_task, task};
use crate::outlet::wire::EventKind;
use crate::outlet::wire::Operation::{Changed, Created, Deleted, Done, Reopened, Undone};
use crate::packed::Packed;

const TASK: &str = "task.changed";
const EVENT: &str = "event.changed";

fn memo_row(memo: u32, tasks: &[u32], events: &[u32], changes: &[u32]) -> MemoRow {
    MemoRow {
        memo,
        title: format!("Memo {memo}"),
        summary: vec!["A point".to_owned()],
        labels: vec![],
        people: vec![],
        projects: vec![],
        tasks: tasks.to_vec(),
        events: events.to_vec(),
        changes: changes.to_vec(),
        notes: vec![],
        model: "test-model".to_owned(),
        schema: 3,
        at: super::NOW,
        usage: None,
    }
}

fn change(id: u32, memo: u32, kind: ChangeKindRow, item: ItemRow, before: FieldsRow) -> ChangeRow {
    let after = match &before {
        FieldsRow::Done { done, .. } => FieldsRow::Done {
            done: !done,
            done_at: (!done).then_some(super::NOW),
        },
        FieldsRow::Whole(_) => FieldsRow::Gone(true),
        other => panic!("no after for {}", matches!(other, FieldsRow::Due(_))),
    };
    ChangeRow {
        id,
        memo,
        kind,
        item,
        title: "the item".to_owned(),
        phrase: "that one".to_owned(),
        before,
        after,
        at: super::NOW,
        stamp: super::NOW,
        undone: false,
        more: Vec::new(),
    }
}

fn open() -> FieldsRow {
    FieldsRow::Done {
        done: false,
        done_at: None,
    }
}

fn outcome() -> Outcome {
    Outcome::default()
}

#[test]
fn a_commit_gives_the_memo_then_its_tasks_and_events_by_id_each_change_naming_itself() {
    let (rig, mut a) = fresh();
    let gone = WholeRow::Event(plain_event(2, "Pick a date for the party"));
    let o = Outcome {
        tasks: vec![plain_task(4, "Buy milk", 1)],
        events: vec![plain_event(4, "Party")],
        changes: vec![
            change(2, 8, ChangeKindRow::Done, ItemRow::Task(1), open()),
            change(
                3,
                8,
                ChangeKindRow::Delete,
                ItemRow::Event(2),
                FieldsRow::Whole(Box::new(gone)),
            ),
        ],
        ..outcome()
    };
    let op = Op::Commit {
        memo: memo_row(8, &[4], &[4], &[2, 3]),
        outcome: o,
    };
    let drafts = step(&rig, &mut a, &record(10, Src::Voice, op));
    assert_eq!(
        shape(&drafts),
        vec![
            row("memo.organised", 8, None, None),
            row(TASK, 1, Some(Done), Some("ch-2")),
            row(TASK, 4, Some(Created), None),
            row(EVENT, 2, Some(Deleted), Some("ch-3")),
            row(EVENT, 4, Some(Created), None),
        ]
    );
    let memo = data(&drafts[0].event);
    assert_eq!(memo["tasks"], json!([4]));
    assert_eq!(memo["states"]["organise"], "organised");
    assert_eq!(data(&drafts[3].event)["title"], "Pick a date for the party");
    assert!(drafts.iter().all(|d| d.jseq == Some(10)));
    assert!(drafts.iter().all(|d| d.event.source.as_str() == "voice"));
}

#[test]
fn a_task_a_change_made_and_the_commit_made_is_one_event() {
    let (rig, mut a) = fresh();
    // task 4 is made by the commit and a change of the same commit reopens it
    let mut moved = change(2, 8, ChangeKindRow::Done, ItemRow::Task(4), open());
    moved.kind = ChangeKindRow::Done;
    let o = Outcome {
        tasks: vec![plain_task(4, "Buy milk", 1)],
        changes: vec![moved],
        ..outcome()
    };
    let op = Op::Commit {
        memo: memo_row(8, &[4], &[], &[2]),
        outcome: o,
    };
    let drafts = step(&rig, &mut a, &record(10, Src::Voice, op));
    assert_eq!(
        shape(&drafts),
        vec![
            row("memo.organised", 8, None, None),
            row(TASK, 4, Some(Created), Some("ch-2")),
        ]
    );
}

#[test]
fn a_task_set_is_created_when_the_id_is_new_and_changed_when_it_replaces() {
    let (rig, mut a) = fresh();
    let set = |title: &str| Op::TaskSet {
        task: plain_task(4, title, 1),
    };
    let first = step(&rig, &mut a, &record(10, Src::Page, set("Buy milk")));
    assert_eq!(shape(&first), vec![row(TASK, 4, Some(Created), None)]);
    assert_eq!(data(&first[0].event)["title"], "Buy milk");
    assert_eq!(first[0].event.source.as_str(), "page");

    let again = step(&rig, &mut a, &record(11, Src::Page, set("Buy oat milk")));
    assert_eq!(shape(&again), vec![row(TASK, 4, Some(Changed), None)]);
    assert_eq!(data(&again[0].event)["title"], "Buy oat milk");
}

/// An import gives `created` or `changed` per item it carries, tasks then
/// events by id, source `page`, and no event for the names it adds.
#[test]
fn an_import_gives_created_or_changed_per_item_with_the_source_page() {
    let (rig, mut a) = fresh();
    let mut replaced = plain_task(2, "Water the plants again", 1);
    replaced.changed += 5;
    let op = Op::Import {
        from: "nota-9999".to_owned(),
        same: false,
        projects: Packed::from_slice(&[ProjectRow {
            id: 4,
            title: "Travel".to_owned(),
            description: String::new(),
            aliases: Vec::new(),
            parent: None,
            archived: false,
            order: 3,
            changed: super::NOW,
            link: None,
        }])
        .expect("packs"),
        tags: Packed::from_slice(&[TagRow {
            id: 4,
            title: "trip".to_owned(),
            changed: super::NOW,
        }])
        .expect("packs"),
        tasks: Packed::from_slice(&[plain_task(5, "Pack", 4), replaced]).expect("packs"),
        events: Packed::from_slice(&[plain_event(4, "Flight"), plain_event(2, "Party date")])
            .expect("packs"),
        questions: Packed::new(),
    };
    let drafts = step(&rig, &mut a, &record(10, Src::Page, op));
    assert_eq!(
        shape(&drafts),
        vec![
            row(TASK, 2, Some(Changed), None),
            row(TASK, 5, Some(Created), None),
            row(EVENT, 2, Some(Changed), None),
            row(EVENT, 4, Some(Created), None),
        ],
        "what the merge added or changed, each once"
    );
    assert_eq!(data(&drafts[1].event)["project"], "Travel");
    assert_eq!(data(&drafts[0].event)["title"], "Water the plants again");
    assert!(drafts.iter().all(|d| d.event.source.as_str() == "page"));
}

#[test]
fn a_task_done_is_done_and_its_reopen_is_reopened() {
    let (rig, mut a) = fresh();
    let done = |done| Op::TaskDone {
        id: 1,
        done,
        done_at: done.then_some(super::NOW),
    };
    let first = step(&rig, &mut a, &record(10, Src::Device, done(true)));
    assert_eq!(shape(&first), vec![row(TASK, 1, Some(Done), None)]);
    assert_eq!(data(&first[0].event)["done"], true);
    let reopened = step(&rig, &mut a, &record(11, Src::Page, done(false)));
    assert_eq!(shape(&reopened), vec![row(TASK, 1, Some(Reopened), None)]);
    assert_eq!(data(&reopened[0].event)["done"], false);
}

#[test]
fn a_task_delete_gives_deleted_with_the_task_as_it_was() {
    let (rig, mut a) = fresh();
    let drafts = step(
        &rig,
        &mut a,
        &record(10, Src::Page, Op::TaskDelete { id: 1 }),
    );
    assert_eq!(shape(&drafts), vec![row(TASK, 1, Some(Deleted), None)]);
    let d = data(&drafts[0].event);
    assert_eq!(d["title"], "Send the invoice");
    assert_eq!(d["project"], "Work");
    assert_eq!(d["tags"], json!(["urgent", "Home"]));
    assert_eq!(d["ref"], "vk:42");
}

#[test]
fn a_series_set_gives_an_event_per_instance_made_replaced_or_deleted() {
    let (rig, mut a) = fresh();
    let instance = |id| {
        let mut t = plain_task(id, "Water the plants", 1);
        t.series = Some(SeriesRow {
            id: 9,
            rule: RuleRow::Days(7),
        });
        t
    };
    let made = Op::SeriesSet {
        tasks: vec![instance(4), instance(5)],
        delete: vec![],
    };
    let first = step(&rig, &mut a, &record(10, Src::Page, made));
    assert_eq!(
        shape(&first),
        vec![
            row(TASK, 4, Some(Created), None),
            row(TASK, 5, Some(Created), None)
        ]
    );
    assert_eq!(data(&first[1].event)["series"]["id"], 9);

    let changed = Op::SeriesSet {
        tasks: vec![instance(4), instance(6)],
        delete: vec![5],
    };
    let second = step(&rig, &mut a, &record(11, Src::Page, changed));
    assert_eq!(
        shape(&second),
        vec![
            row(TASK, 4, Some(Changed), None),
            row(TASK, 5, Some(Deleted), None),
            row(TASK, 6, Some(Created), None),
        ]
    );
}

#[test]
fn an_event_set_and_delete_give_created_changed_and_deleted() {
    let (rig, mut a) = fresh();
    let set = |title: &str| Op::EventSet {
        event: plain_event(4, title),
    };
    let made = step(&rig, &mut a, &record(10, Src::Page, set("Party")));
    assert_eq!(shape(&made), vec![row(EVENT, 4, Some(Created), None)]);
    let replaced = step(&rig, &mut a, &record(11, Src::Page, set("Big party")));
    assert_eq!(shape(&replaced), vec![row(EVENT, 4, Some(Changed), None)]);
    let deleted = step(
        &rig,
        &mut a,
        &record(12, Src::Page, Op::EventDelete { id: 1 }),
    );
    assert_eq!(shape(&deleted), vec![row(EVENT, 1, Some(Deleted), None)]);
    assert_eq!(data(&deleted[0].event)["place"], "Main Street 4");
}

fn project(id: u32, title: &str, archived: bool) -> ProjectRow {
    ProjectRow {
        id,
        title: title.to_owned(),
        description: String::new(),
        aliases: Vec::new(),
        parent: None,
        archived,
        order: id,
        changed: super::NOW,
        link: None,
    }
}

fn mark_done(rig: &super::Rig, a: &mut crate::agenda::model::Agenda, id: u32, seq: u64) {
    let op = Op::TaskDone {
        id,
        done: true,
        done_at: Some(super::NOW),
    };
    step(rig, a, &record(seq, Src::Device, op));
}

#[test]
fn a_project_rename_is_one_changed_per_task_in_it_done_ones_too() {
    let (rig, mut a) = fresh();
    mark_done(&rig, &mut a, 1, 10);
    let set = Op::ProjectSet {
        project: project(2, "Office", false),
    };
    let drafts = step(&rig, &mut a, &record(11, Src::Page, set));
    assert_eq!(shape(&drafts), vec![row(TASK, 1, Some(Changed), None)]);
    let d = data(&drafts[0].event);
    assert_eq!(
        (&d["project"], &d["done"]),
        (&json!("Office"), &json!(true))
    );
    assert_eq!(drafts[0].jseq, Some(11));
}

#[test]
fn a_project_that_keeps_its_name_or_is_new_touches_no_task() {
    let (rig, mut a) = fresh();
    let archive = Op::ProjectSet {
        project: project(2, "Work", true),
    };
    assert!(step(&rig, &mut a, &record(10, Src::Page, archive)).is_empty());
    let new = Op::ProjectSet {
        project: project(4, "Garage", false),
    };
    assert!(step(&rig, &mut a, &record(11, Src::Page, new)).is_empty());
}

#[test]
fn a_project_merge_and_delete_touch_the_tasks_that_moved() {
    let (rig, mut a) = fresh();
    let merge = Op::ProjectMerge {
        from: 3,
        into: 2,
        alias: false,
    };
    let merged = step(&rig, &mut a, &record(10, Src::Page, merge));
    assert_eq!(shape(&merged), vec![row(TASK, 3, Some(Changed), None)]);
    assert_eq!(data(&merged[0].event)["project"], "Work");

    let delete = Op::ProjectDelete { id: 2 };
    let deleted = step(&rig, &mut a, &record(11, Src::Page, delete));
    assert_eq!(
        shape(&deleted),
        vec![
            row(TASK, 1, Some(Changed), None),
            row(TASK, 3, Some(Changed), None)
        ]
    );
    assert_eq!(data(&deleted[0].event)["project"], "Inbox");
}

fn tag(id: u32, title: &str) -> TagRow {
    TagRow {
        id,
        title: title.to_owned(),
        changed: super::NOW,
    }
}

#[test]
fn a_tag_rename_merge_and_delete_touch_the_tasks_that_carry_it() {
    let (rig, mut a) = fresh();
    let renamed = step(
        &rig,
        &mut a,
        &record(
            10,
            Src::Page,
            Op::TagSet {
                tag: tag(1, "asap"),
            },
        ),
    );
    assert_eq!(shape(&renamed), vec![row(TASK, 1, Some(Changed), None)]);
    assert_eq!(data(&renamed[0].event)["tags"], json!(["asap", "Home"]));

    let same = Op::TagSet {
        tag: tag(1, "asap"),
    };
    assert!(step(&rig, &mut a, &record(11, Src::Page, same)).is_empty());

    let merge = Op::TagMerge { from: 2, into: 1 };
    let merged = step(&rig, &mut a, &record(12, Src::Page, merge));
    assert_eq!(shape(&merged), vec![row(TASK, 1, Some(Changed), None)]);
    assert_eq!(data(&merged[0].event)["tags"], json!(["asap"]));

    let delete = Op::TagDelete { id: 1 };
    let deleted = step(&rig, &mut a, &record(13, Src::Page, delete));
    assert_eq!(shape(&deleted), vec![row(TASK, 1, Some(Changed), None)]);
    assert_eq!(data(&deleted[0].event)["tags"], json!([]));

    let unused = Op::TagDelete { id: 3 };
    assert!(step(&rig, &mut a, &record(14, Src::Page, unused)).is_empty());
}

#[test]
fn a_question_drop_gives_the_question_settled_as_dropped_and_no_item() {
    let (rig, mut a) = fresh();
    let drop = Op::QuestionDrop {
        id: 1,
        note: "Never mind".to_owned(),
    };
    let drafts = step(&rig, &mut a, &record(10, Src::Voice, drop));
    assert_eq!(shape(&drafts), vec![row("question.settled", 1, None, None)]);
    let d = data(&drafts[0].event);
    assert_eq!(
        (&d["outcome"], &d["change"]),
        (&json!("dropped"), &json!(null))
    );
    assert_eq!(d["memo"], 7);
}

#[test]
fn a_question_answer_gives_the_question_then_the_items_of_the_change_it_made() {
    let (rig, mut a) = fresh();
    let o = Outcome {
        tasks: vec![plain_task(4, "Call back", 1)],
        changes: vec![change(2, 7, ChangeKindRow::Done, ItemRow::Task(1), open())],
        ..outcome()
    };
    let answer = Op::QuestionAnswer { id: 1, outcome: o };
    let drafts = step(&rig, &mut a, &record(10, Src::Voice, answer));
    assert_eq!(
        shape(&drafts),
        vec![
            row("question.settled", 1, None, None),
            row(TASK, 1, Some(Done), Some("ch-2")),
            row(TASK, 4, Some(Created), None),
        ]
    );
    let d = data(&drafts[0].event);
    assert_eq!(d["outcome"], "answered");
    assert_eq!(d["change"]["id"], "ch-2");
}

fn asks_about_task_one() -> QuestionRow {
    QuestionRow {
        id: 2,
        memo: 8,
        text: "Which one?".to_owned(),
        pending: PendingRow::Change {
            kind: ChangeKindRow::Done,
            phrase: "the invoice".to_owned(),
            new_date: None,
            new_clock: None,
            origin: OriginRow::Unknown,
        },
        candidates: vec![ItemRow::Task(1)],
        answer: None,
        asked: super::NOW,
        moment: None,
    }
}

#[test]
fn a_question_yes_gives_the_question_then_the_item_it_changed_and_asking_one_gives_nothing() {
    let (rig, mut a) = fresh();
    let o = Outcome {
        questions: vec![asks_about_task_one()],
        ..outcome()
    };
    let asking = Op::Commit {
        memo: memo_row(8, &[], &[], &[]),
        outcome: o,
    };
    let asked = step(&rig, &mut a, &record(10, Src::Voice, asking));
    assert_eq!(kinds(&asked), vec![EventKind::MemoOrganised]);

    let o = Outcome {
        changes: vec![change(2, 8, ChangeKindRow::Done, ItemRow::Task(1), open())],
        ..outcome()
    };
    let yes = Op::QuestionYes { id: 2, outcome: o };
    let drafts = step(&rig, &mut a, &record(11, Src::Device, yes));
    assert_eq!(
        shape(&drafts),
        vec![
            row("question.settled", 2, None, None),
            row(TASK, 1, Some(Done), Some("ch-2")),
        ]
    );
    assert_eq!(data(&drafts[0].event)["outcome"], "answered");
    assert_eq!(drafts[1].event.source.as_str(), "device");
}

#[test]
fn a_small_hours_pick_settles_the_day_question_as_answered() {
    use crate::agenda::journal::DayWordRow;
    let (rig, mut a) = fresh();
    let mut asked = asks_about_task_one();
    asked.text = String::new();
    asked.pending = PendingRow::Day {
        word: DayWordRow::Tomorrow,
        began: "2026-10-22".to_owned(),
        other: "2026-10-23".to_owned(),
    };
    let asking = Op::Commit {
        memo: memo_row(8, &[], &[], &[]),
        outcome: Outcome {
            questions: vec![asked],
            ..outcome()
        },
    };
    let drafts = step(&rig, &mut a, &record(10, Src::Voice, asking));
    assert_eq!(kinds(&drafts), vec![EventKind::MemoOrganised]);

    let pick = Op::QuestionPick {
        id: 2,
        n: 1,
        outcome: outcome(),
    };
    let drafts = step(&rig, &mut a, &record(11, Src::Page, pick));
    assert_eq!(shape(&drafts), vec![row("question.settled", 2, None, None)]);
    let d = data(&drafts[0].event);
    assert_eq!(
        (&d["outcome"], &d["pending"]["kind"]),
        (&"answered".into(), &"day".into())
    );
}

/// A voice delete over task 3 and event 3 in one change.
fn delete_both() -> Op {
    let (_, a) = fresh();
    let whole_task = WholeRow::Task(TaskRow::of(&a, &task(&a, 3)));
    let whole_event = WholeRow::Event(EventRow::of(&a, &event(&a, 3)));
    let mut c = change(
        2,
        9,
        ChangeKindRow::Delete,
        ItemRow::Task(3),
        FieldsRow::Whole(Box::new(whole_task)),
    );
    c.more = vec![MoreRow {
        item: ItemRow::Event(3),
        before: FieldsRow::Whole(Box::new(whole_event)),
        after: FieldsRow::Gone(true),
        stamp: super::NOW,
    }];
    Op::Commit {
        memo: memo_row(9, &[], &[], &[2]),
        outcome: Outcome {
            changes: vec![c],
            ..outcome()
        },
    }
}

#[test]
fn a_change_over_several_items_gives_an_event_per_item_each_naming_it_and_its_undo_the_restored_state(
) {
    let (rig, mut a) = fresh();
    let drafts = step(&rig, &mut a, &record(10, Src::Voice, delete_both()));
    assert_eq!(
        shape(&drafts),
        vec![
            row("memo.organised", 9, None, None),
            row(TASK, 3, Some(Deleted), Some("ch-2")),
            row(EVENT, 3, Some(Deleted), Some("ch-2")),
        ]
    );
    assert_eq!(data(&drafts[1].event)["title"], "Call the plumber");

    let undone = step(
        &rig,
        &mut a,
        &record(11, Src::Page, Op::ChangeUndo { id: 2 }),
    );
    assert_eq!(
        shape(&undone),
        vec![
            row(TASK, 3, Some(Undone), Some("ch-2")),
            row(EVENT, 3, Some(Undone), Some("ch-2")),
        ]
    );
    assert_eq!(data(&undone[0].event)["title"], "Call the plumber");
}

#[test]
fn an_undo_of_a_change_that_is_not_there_gives_nothing() {
    let (rig, a) = fresh();
    let rec = record(10, Src::Page, Op::ChangeUndo { id: 77 });
    let before = Before::of(&rec, &a);
    assert!(derive(&rec, &a, &before, &rig.ctx()).is_empty());
}

fn rows(from: &str, to: &str) -> Vec<RereadRow> {
    vec![RereadRow {
        item: ItemRow::Task(1),
        before: ZonesRow {
            when: Some(from.to_owned()),
            reminders: vec![],
        },
        after: ZonesRow {
            when: Some(to.to_owned()),
            reminders: vec![],
        },
    }]
}

#[test]
fn a_zone_reread_gives_changed_and_its_undo_undone_for_the_items_it_moved() {
    let (rig, mut a) = fresh();
    let reread = Op::ZoneReread {
        id: 700,
        zone: "Europe/Paris".to_owned(),
        items: rows("Europe/Berlin", "Europe/Paris"),
    };
    let first = step(&rig, &mut a, &record(10, Src::Device, reread));
    assert_eq!(shape(&first), vec![row(TASK, 1, Some(Changed), None)]);
    assert_eq!(data(&first[0].event)["due"]["zone"], "Europe/Paris");

    let undo = Op::ZoneUndo {
        id: 700,
        items: rows("Europe/Paris", "Europe/Berlin"),
    };
    let second = step(&rig, &mut a, &record(11, Src::Device, undo));
    assert_eq!(shape(&second), vec![row(TASK, 1, Some(Undone), None)]);
    assert_eq!(data(&second[0].event)["due"]["zone"], "Europe/Berlin");
}

#[test]
fn a_memo_delete_gives_the_memo_then_its_items_deleted() {
    let (rig, mut a) = fresh();
    let op = Op::MemoDelete {
        memo: 7,
        keep_items: false,
    };
    let drafts = step(&rig, &mut a, &record(10, Src::Page, op));
    assert_eq!(
        shape(&drafts),
        vec![
            row("memo.deleted", 7, None, None),
            row(TASK, 3, Some(Deleted), None),
            row(EVENT, 3, Some(Deleted), None),
        ]
    );
    assert_eq!(data(&drafts[1].event)["title"], "Call the plumber");
    assert_eq!(data(&drafts[0].event)["title"], json!(null));
    assert_eq!(drafts[0].event.source.as_str(), "page");
}

#[test]
fn a_memo_delete_that_keeps_its_items_changes_them_to_source_deleted() {
    let (rig, mut a) = fresh();
    let op = Op::MemoDelete {
        memo: 7,
        keep_items: true,
    };
    let drafts = step(&rig, &mut a, &record(10, Src::Device, op));
    assert_eq!(
        shape(&drafts),
        vec![
            row("memo.deleted", 7, None, None),
            row(TASK, 3, Some(Changed), None),
            row(EVENT, 3, Some(Changed), None),
        ]
    );
    assert_eq!(data(&drafts[1].event)["source"], json!({"kind": "deleted"}));
}

#[test]
fn a_question_tie_and_a_reminder_give_nothing() {
    let (rig, mut a) = fresh();
    let tie = Op::QuestionTie { id: 1, answer: 20 };
    assert!(step(&rig, &mut a, &record(10, Src::Device, tie)).is_empty());
    let alert = Op::Reminder {
        item: ItemRow::Task(1),
        index: 0,
        state: crate::agenda::journal::ReminderStateRow::Alerted,
    };
    assert!(step(&rig, &mut a, &record(11, Src::Device, alert)).is_empty());
}

#[test]
fn memo_organised_carries_what_the_memo_cost_and_a_memo_without_usage_says_null() {
    use crate::agenda::journal::{EstRow, UsageRow};
    let (rig, mut a) = fresh();
    let mut row = memo_row(8, &[], &[], &[]);
    row.usage = Some(UsageRow {
        tx_s: Some(95),
        tokens_in: 1_480,
        tokens_out: 312,
        est: vec![EstRow::Out],
    });
    let op = Op::Commit {
        memo: row,
        outcome: outcome(),
    };
    let drafts = step(&rig, &mut a, &record(10, Src::Voice, op));
    assert_eq!(
        data(&drafts[0].event)["usage"],
        json!({"tx_s": 95, "in": 1480, "out": 312, "est": ["out"]})
    );

    let (rig, mut a) = fresh();
    let op = Op::Commit {
        memo: memo_row(9, &[], &[], &[]),
        outcome: outcome(),
    };
    let drafts = step(&rig, &mut a, &record(11, Src::Voice, op));
    assert_eq!(data(&drafts[0].event)["usage"], serde_json::Value::Null);
}

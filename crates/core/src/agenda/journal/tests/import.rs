// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `import` operation: what it
//! creates and replaces, what it refuses (all or none), that it survives its line and the fold, and
//! that nothing but the import knows it (`Op::name`, the default source).

use super::fixture::{canon, event, project, put, question, rec, tag, task};
use crate::agenda::journal::{
    apply, decode_record, encode_record, fold, validate, Error, Op, PendingRow, QuestionRow,
    RuleRow, SeriesRow, Snapshot, Src, TaskRow,
};
use crate::agenda::model::{Agenda, Error as Model, Kind};
use crate::packed::Packed;
use crate::params::P_QST_MAX;

fn import(
    projects: Vec<crate::agenda::journal::ProjectRow>,
    tags: Vec<crate::agenda::journal::TagRow>,
    tasks: Vec<TaskRow>,
    events: Vec<crate::agenda::journal::EventRow>,
    questions: Vec<QuestionRow>,
) -> Op {
    Op::Import {
        from: "nota-9999".to_owned(),
        same: false,
        projects: Packed::from_slice(&projects).expect("packs"),
        tags: Packed::from_slice(&tags).expect("packs"),
        tasks: Packed::from_slice(&tasks).expect("packs"),
        events: Packed::from_slice(&events).expect("packs"),
        questions: Packed::from_slice(&questions).expect("packs"),
    }
}

fn items(tasks: Vec<TaskRow>) -> Op {
    import(vec![], vec![], tasks, vec![], vec![])
}

fn base() -> Agenda {
    let mut a = Agenda::new();
    put(
        &mut a,
        1,
        100,
        Op::ProjectSet {
            project: project(2, "Work", 1),
        },
    );
    put(
        &mut a,
        2,
        101,
        Op::TaskSet {
            task: task(1, "Old", 2),
        },
    );
    put(
        &mut a,
        3,
        102,
        Op::EventSet {
            event: event(1, "Standup"),
        },
    );
    a
}

fn refused(a: &mut Agenda, op: Op) -> Error {
    let before = canon(a, 0);
    let record = rec(9, 600, op);
    let err = apply(a, &record).expect_err("the record is refused");
    assert_eq!(validate(a, &record), Err(err));
    assert_eq!(
        canon(a, 0),
        before,
        "a refused import leaves nothing behind"
    );
    err
}

#[test]
fn an_import_creates_and_replaces_in_one_record() {
    let mut a = base();
    let mut replaced = task(1, "New", 3);
    replaced.changed = 500;
    put(
        &mut a,
        4,
        600,
        import(
            vec![project(3, "Travel", 2)],
            vec![tag(1, "trip")],
            vec![replaced, task(5, "Pack", 3)],
            vec![event(1, "Standup moved"), event(2, "Flight")],
            vec![],
        ),
    );
    assert_eq!(a.tasks().count(), 2);
    assert_eq!(a.events().count(), 2);
    assert_eq!(a.projects().len(), 3);
    let one = a
        .task(crate::agenda::model::TaskId::new(1).unwrap())
        .unwrap();
    assert_eq!(a.text(one.body.title), "New");
    assert_eq!(a.next_ids().task, 6);
    assert_eq!(a.next_ids().project, 4);
    assert_eq!(a.next_ids().tag, 2);
}

#[test]
fn an_import_survives_its_line_and_the_fold_gives_the_live_agenda() {
    let op = import(
        vec![project(3, "Travel", 2)],
        vec![tag(1, "trip")],
        vec![task(5, "Pack", 3)],
        vec![event(2, "Flight")],
        vec![],
    );
    let record = rec(4, 600, op);
    let line = encode_record(&record).expect("a line");
    assert!(line.contains("\"op\":\"import\""), "{line}");
    assert_eq!(decode_record(line.trim_end()).expect("it decodes"), record);

    let mut live = base();
    apply(&mut live, &record).expect("applies");
    let folded = fold(
        Snapshot {
            seq: 0,
            agenda: base(),
        },
        [record],
    );
    assert_eq!((folded.applied, folded.rejected), (1, 0));
    assert_eq!(canon(&live, 0), canon(&folded.agenda, 0));
}

#[test]
fn an_import_is_a_page_operation_named_import() {
    let op = import(vec![], vec![], vec![], vec![], vec![]);
    assert_eq!(op.name(), "import");
    assert_eq!(op.default_source(), Src::Page);
    let line = encode_record(&rec(1, 1, op)).expect("a line");
    assert!(
        !line.contains("projects") && !line.contains("tasks"),
        "empty lists are left out of the line: {line}"
    );
}

#[test]
fn an_import_with_a_row_that_does_not_fit_is_refused_whole() {
    let mut a = base();
    // a task twice
    refused(&mut a, items(vec![task(5, "A", 2), task(5, "B", 2)]));
    // a task of a project nobody has
    refused(&mut a, items(vec![task(5, "A", 9)]));
    // a new project named like the Work project, and an Inbox
    refused(
        &mut a,
        import(
            vec![project(3, " work ", 2)],
            vec![],
            vec![],
            vec![],
            vec![],
        ),
    );
    refused(
        &mut a,
        import(vec![project(3, "Inbox", 2)], vec![], vec![], vec![], vec![]),
    );
    // a project id that is taken
    refused(
        &mut a,
        import(vec![project(2, "Other", 2)], vec![], vec![], vec![], vec![]),
    );
    // a tag twice
    refused(
        &mut a,
        import(
            vec![],
            vec![tag(1, "x"), tag(2, "X")],
            vec![],
            vec![],
            vec![],
        ),
    );
    // a reference over the limit
    let mut long = task(5, "A", 2);
    long.remote_id = "x".repeat(129);
    assert_eq!(refused(&mut a, items(vec![long])), Error::Bad);
    // the second row is fine, the first is not: nothing of the second stays
    let mut bad = task(6, "Bad", 2);
    bad.body.priority = 9;
    let err = refused(&mut a, items(vec![task(5, "Fine", 2), bad]));
    assert_eq!(err, Error::Bad);
}

#[test]
fn a_replaced_task_keeps_its_series_and_its_rule() {
    let mut a = Agenda::new();
    let mut member = task(1, "Water", 1);
    member.series = Some(SeriesRow {
        id: 1,
        rule: RuleRow::Days(7),
    });
    put(
        &mut a,
        1,
        100,
        Op::TaskSet {
            task: member.clone(),
        },
    );

    let mut plain = member.clone();
    plain.series = None;
    assert_eq!(refused(&mut a, items(vec![plain])), Error::Bad);
    let mut other = member.clone();
    other.series = Some(SeriesRow {
        id: 2,
        rule: RuleRow::Days(7),
    });
    assert_eq!(refused(&mut a, items(vec![other])), Error::Bad);
    let mut rule = member.clone();
    rule.series = Some(SeriesRow {
        id: 1,
        rule: RuleRow::Days(3),
    });
    assert_eq!(refused(&mut a, items(vec![rule])), Error::Bad);

    let mut fresh = task(5, "Water", 1);
    fresh.series = Some(SeriesRow {
        id: 1,
        rule: RuleRow::Days(3),
    });
    assert_eq!(
        refused(&mut a, items(vec![fresh])),
        Error::Bad,
        "a new instance of the list's series has the list's rule"
    );
    let mut joined = task(5, "Water", 1);
    joined.series = Some(SeriesRow {
        id: 1,
        rule: RuleRow::Days(7),
    });
    let mut again = member;
    again.changed = 900;
    put(&mut a, 2, 700, items(vec![again, joined]));
    assert_eq!(a.tasks().count(), 2);
}

#[test]
fn an_import_cannot_pass_a_capacity_or_the_question_cap() {
    let (mut full, _, _) = crate::agenda::tests::capacity::filled();
    let err = refused(&mut full, items(vec![task(900_001, "One more", 1)]));
    assert_eq!(err, Error::Agenda(Model::Full(Kind::Task)));
    let mut a = base();
    let questions: Vec<QuestionRow> = (1..=P_QST_MAX as u32 + 1).map(|n| question(n, 7)).collect();
    refused(&mut a, import(vec![], vec![], vec![], vec![], questions));
}

#[test]
fn a_restored_question_needs_its_items_and_a_free_id() {
    let mut a = base();
    // candidates 1 and 2: task 2 is not there
    assert_eq!(
        refused(
            &mut a,
            import(vec![], vec![], vec![], vec![], vec![question(1, 7)])
        ),
        Error::Agenda(Model::Missing)
    );
    put(
        &mut a,
        4,
        600,
        import(
            vec![],
            vec![],
            vec![task(2, "Two", 2)],
            vec![],
            vec![question(1, 7)],
        ),
    );
    assert_eq!(
        a.questions().len(),
        1,
        "a question may name an item the same record brings"
    );
    assert_eq!(
        refused(
            &mut a,
            import(vec![], vec![], vec![], vec![], vec![question(1, 8)])
        ),
        Error::Agenda(Model::Exists)
    );
    let mut reminder = question(2, 8);
    reminder.pending = PendingRow::Reminder {
        item: crate::agenda::journal::ItemRow::Event(9),
        phrase: "x".to_owned(),
    };
    reminder.candidates.clear();
    refused(
        &mut a,
        import(vec![], vec![], vec![], vec![], vec![reminder]),
    );
}

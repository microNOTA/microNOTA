// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What each journal operation does to the agenda, and the fold.

use super::fixture::{
    body, canon, commit, done_change, event, memo, project, put, question, rec, reminder_at,
    reminder_before, rich, rich_records, tag, task,
};
use crate::agenda::journal::{
    apply, decode_record, encode_record, fold, read_snapshot, validate, ChangeKindRow, EndRow,
    Error, FieldsRow, ItemRow, Op, Outcome, PendingRow, ReminderAddRow, ReminderStateRow, Snapshot,
    SourceRow, TaskRow,
};
use crate::agenda::model::{
    Agenda, Error as Model, Kind, Origin, ProjectId, ReminderState, Source, TagId, TaskId,
};
use crate::params::P_CAPACITY;
use crate::recording::RecordingId;
use crate::time::UnixSecs;

fn tid(n: u32) -> TaskId {
    TaskId::new(n).unwrap()
}

fn qid(n: u32) -> crate::agenda::model::QuestionId {
    crate::agenda::model::QuestionId::new(n).unwrap()
}

fn rid(n: u32) -> RecordingId {
    RecordingId::new(n).unwrap()
}

fn titles(a: &Agenda) -> Vec<String> {
    a.tasks().map(|t| a.text(t.body.title).to_owned()).collect()
}

fn refused(a: &mut Agenda, seq: u64, op: Op) -> Error {
    let before = canon(a, 0);
    let record = rec(seq, 500, op);
    let err = apply(a, &record).expect_err("the record is refused");
    assert_eq!(validate(a, &record), Err(err));
    assert_eq!(
        canon(a, 0),
        before,
        "a refused record leaves nothing behind"
    );
    err
}

#[test]
fn a_task_is_made_replaced_marked_done_reopened_and_deleted() {
    let mut a = Agenda::new();
    put(
        &mut a,
        1,
        100,
        Op::TaskSet {
            task: task(1, "Buy milk", 1),
        },
    );
    put(
        &mut a,
        2,
        110,
        Op::TaskSet {
            task: task(1, "Buy oat milk", 1),
        },
    );
    assert_eq!(titles(&a), ["Buy oat milk"]);
    put(
        &mut a,
        3,
        120,
        Op::TaskDone {
            id: 1,
            done: true,
            done_at: Some(118),
        },
    );
    let t = a.task(tid(1)).unwrap();
    assert!(t.done);
    assert_eq!(
        (t.done_at, t.changed),
        (Some(UnixSecs::new(118)), UnixSecs::new(120))
    );
    put(
        &mut a,
        4,
        130,
        Op::TaskDone {
            id: 1,
            done: false,
            done_at: Some(125),
        },
    );
    let t = a.task(tid(1)).unwrap();
    assert!(
        !t.done && t.done_at.is_none(),
        "reopening clears the done time"
    );
    assert_eq!(
        t.changed,
        UnixSecs::new(130),
        "every change stamps the task"
    );
    put(&mut a, 5, 140, Op::TaskDelete { id: 1 });
    assert_eq!(a.tasks().len(), 0);
    assert_eq!(a.next_ids().task, 2, "the id is not reused");
    assert_eq!(
        refused(
            &mut a,
            6,
            Op::TaskDone {
                id: 1,
                done: true,
                done_at: None
            }
        ),
        Error::Agenda(Model::Missing)
    );
}

#[test]
fn ids_are_never_reused_across_a_snapshot() {
    let mut a = Agenda::new();
    for n in 1..=3 {
        put(
            &mut a,
            n.into(),
            100,
            Op::TaskSet {
                task: task(n, "x", 1),
            },
        );
    }
    put(&mut a, 4, 100, Op::TaskDelete { id: 3 });
    let again = read_snapshot(&canon(&a, 4)).unwrap();
    assert_eq!(again.agenda.next_ids().task, 4);
    let mut after = fold(again, []);
    assert_eq!(after.agenda.next_ids().task, 4);
    put(
        &mut after.agenda,
        5,
        100,
        Op::TaskSet {
            task: task(4, "y", 1),
        },
    );
    assert_eq!(after.agenda.tasks().len(), 3);
}

#[test]
fn a_series_id_is_never_reused_either() {
    let (a, seq) = rich();
    assert_eq!(a.next_ids().series, 4);
    let from_journal = fold(Snapshot::empty(), rich_records());
    assert_eq!(from_journal.agenda.next_ids().series, 4);
    assert_eq!(canon(&from_journal.agenda, seq), canon(&a, seq));
}

#[test]
fn a_task_names_a_project_and_tags_that_exist() {
    let mut a = Agenda::new();
    let mut t = task(1, "x", 9);
    assert_eq!(
        refused(&mut a, 1, Op::TaskSet { task: t.clone() }),
        Error::Agenda(Model::Missing)
    );
    t.body.project_id = 1;
    t.body.labels = vec![5];
    assert_eq!(
        refused(&mut a, 1, Op::TaskSet { task: t }),
        Error::Agenda(Model::Missing)
    );
}

#[test]
fn values_the_agenda_cannot_store_are_refused_before_anything_changes() {
    let mut a = Agenda::new();
    let mut bad = task(1, "x", 1);
    bad.body.due_date = Some("2026-02-30".to_owned());
    bad.body.zone = Some("UTC".to_owned());
    assert_eq!(refused(&mut a, 1, Op::TaskSet { task: bad }), Error::Bad);
    let mut no_zone = task(1, "x", 1);
    no_zone.body.due_date = Some("2026-02-20".to_owned());
    assert_eq!(
        refused(&mut a, 1, Op::TaskSet { task: no_zone }),
        Error::Bad
    );
    assert_eq!(
        refused(
            &mut a,
            1,
            Op::TaskSet {
                task: task(0, "x", 1)
            }
        ),
        Error::Bad
    );
    let mut priority = task(1, "x", 1);
    priority.body.priority = 6;
    assert_eq!(
        refused(&mut a, 1, Op::TaskSet { task: priority }),
        Error::Bad
    );
    let long = "x".repeat(70_000);
    assert_eq!(
        refused(
            &mut a,
            1,
            Op::TaskSet {
                task: task(1, &long, 1)
            }
        ),
        Error::Bad
    );
    let mut reminder = task(1, "x", 1);
    reminder.body.reminders = vec![crate::agenda::journal::ReminderRow {
        spec: crate::agenda::journal::ReminderSpecRow::At(super::fixture::when("2026-10-23", None)),
        state: ReminderStateRow::Pending,
        o: false,
    }];
    assert_eq!(
        refused(&mut a, 1, Op::TaskSet { task: reminder }),
        Error::Bad
    );
}

#[test]
fn a_memo_commits_whole_or_not_at_all() {
    let (mut a, _) = rich();
    let before = canon(&a, 0);
    let mut ok = task(10, "First", 1);
    ok.source = SourceRow::Memo(8);
    let mut orphan = task(11, "Second", 77);
    orphan.source = SourceRow::Memo(8);
    let mut outcome = Outcome {
        tasks: vec![ok, orphan],
        questions: vec![question(5, 8)],
        ..Outcome::default()
    };
    let err = refused(&mut a, 20, commit(memo(8), outcome.clone()));
    assert_eq!(err, Error::Agenda(Model::Missing));
    assert!(a.memo(rid(8)).is_none() && a.task(tid(10)).is_none());
    assert_eq!(canon(&a, 0), before);
    outcome.tasks[1].body.project_id = 1;
    put(&mut a, 20, 600, commit(memo(8), outcome));
    assert!(a.memo(rid(8)).is_some() && a.task(tid(10)).is_some() && a.task(tid(11)).is_some());
    assert!(a
        .question(crate::agenda::model::QuestionId::new(5).unwrap())
        .is_some());
}

#[test]
fn a_commit_that_does_not_fit_applies_none_of_it() {
    let mut a = Agenda::new();
    let title = a.add_text("filler").unwrap();
    while a.slots().tasks > 1 {
        a.add_task(|id| {
            crate::agenda::model::Task::new(
                id,
                crate::agenda::model::TaskBody::new(title, ProjectId::INBOX),
                Source::Page,
                UnixSecs::new(1),
            )
        })
        .unwrap();
    }
    let first = a.next_ids().task;
    let mut outcome = Outcome {
        tasks: vec![task(first, "fits", 1), task(first + 1, "does not", 1)],
        tags: vec![tag(1, "new tag")],
        ..Outcome::default()
    };
    let err = refused(&mut a, 1, commit(memo(1), outcome.clone()));
    assert_eq!(err, Error::Agenda(Model::Full(Kind::Task)));
    assert_eq!(a.tags().len(), 0);
    assert_eq!(a.memos().len(), 0);
    outcome.tasks.pop();
    put(&mut a, 1, 1, commit(memo(1), outcome));
    assert_eq!(a.slots().tasks, 0);
    assert_eq!(
        refused(
            &mut a,
            2,
            Op::TaskSet {
                task: task(first + 5, "no room", 1)
            }
        ),
        Error::Agenda(Model::Full(Kind::Task))
    );
    put(
        &mut a,
        2,
        1,
        Op::TaskSet {
            task: task(first, "an edit needs no room", 1),
        },
    );
    assert_eq!(P_CAPACITY.projects as usize, a.slots().projects);
}

#[test]
fn a_commit_applies_its_changes_to_the_items_and_stamps_them() {
    let (a, _) = rich();
    let t = a.task(tid(2)).unwrap();
    assert!(t.done);
    assert_eq!(t.done_at, Some(UnixSecs::new(300)));
    assert_eq!(t.changed, UnixSecs::new(300));
    let change = a
        .change(crate::agenda::model::ChangeId::new(1).unwrap())
        .unwrap();
    assert_eq!(change.stamp, UnixSecs::new(300));
    assert!(!change.undone);
    let m = a.memo(rid(7)).unwrap();
    assert_eq!(a.ids::<TaskId>(m.tasks).collect::<Vec<_>>(), [tid(3)]);
    assert_eq!(a.model(m.model), "test-model");
    assert_eq!((m.schema, m.at), (2, UnixSecs::new(200)));
}

#[test]
fn a_change_names_an_item_and_fields_of_its_kind() {
    let (mut a, _) = rich();
    let mut wrong_item = done_change(9, 7, 99);
    wrong_item.item = ItemRow::Task(99);
    let outcome = Outcome {
        changes: vec![wrong_item],
        ..Outcome::default()
    };
    assert_eq!(
        refused(&mut a, 30, commit(memo(9), outcome)),
        Error::Agenda(Model::Missing)
    );
    let mut wrong_fields = done_change(9, 7, 2);
    wrong_fields.kind = ChangeKindRow::RescheduleTask;
    let outcome = Outcome {
        changes: vec![wrong_fields],
        ..Outcome::default()
    };
    assert_eq!(refused(&mut a, 30, commit(memo(9), outcome)), Error::Bad);
}

#[test]
fn a_committed_memo_can_be_committed_again_and_replaces_its_record() {
    let (mut a, _) = rich();
    let mut again = memo(7);
    again.title = "Renamed".to_owned();
    put(&mut a, 30, 700, commit(again, Outcome::default()));
    assert_eq!(a.memos().len(), 1);
    assert_eq!(a.text(a.memo(rid(7)).unwrap().title), "Renamed");
    assert_eq!(a.tasks().len(), 3, "what it made stays");
}

#[test]
fn an_undo_puts_the_item_back_and_marks_the_change() {
    let (mut a, _) = rich();
    let id = crate::agenda::model::ChangeId::new(1).unwrap();
    put(&mut a, 30, 800, Op::ChangeUndo { id: 1 });
    let t = a.task(tid(2)).unwrap();
    assert!(!t.done && t.done_at.is_none());
    assert_eq!(t.changed, UnixSecs::new(800));
    assert!(a.change(id).unwrap().undone);
    assert_eq!(refused(&mut a, 31, Op::ChangeUndo { id: 1 }), Error::Bad);
}

#[test]
fn an_undo_of_a_change_whose_item_is_gone_only_marks_the_change() {
    let (mut a, _) = rich();
    put(&mut a, 30, 800, Op::TaskDelete { id: 2 });
    put(&mut a, 31, 810, Op::ChangeUndo { id: 1 });
    assert!(
        a.change(crate::agenda::model::ChangeId::new(1).unwrap())
            .unwrap()
            .undone
    );
}

#[test]
fn a_reminder_state_changes_in_place_and_leaves_the_stamp() {
    let (mut a, _) = rich();
    let t = a.task(tid(1)).unwrap();
    let stamp = t.changed;
    let list = t.body.reminders;
    assert_eq!(
        a.reminders(list)[0].state,
        ReminderState::Snoozed(UnixSecs::new(500))
    );
    put(
        &mut a,
        30,
        900,
        Op::Reminder {
            item: ItemRow::Task(1),
            index: 1,
            state: ReminderStateRow::Missed,
        },
    );
    assert_eq!(a.reminders(list)[1].state, ReminderState::Missed);
    assert_eq!(a.task(tid(1)).unwrap().changed, stamp);
    let past_the_end = Op::Reminder {
        item: ItemRow::Task(1),
        index: 2,
        state: ReminderStateRow::Alerted,
    };
    assert_eq!(
        refused(&mut a, 31, past_the_end),
        Error::Agenda(Model::Missing)
    );
}

#[test]
fn inbox_cannot_be_renamed_archived_merged_or_deleted_by_a_record() {
    let mut a = Agenda::new();
    let mut inbox = project(1, "Home", 0);
    assert_eq!(
        refused(
            &mut a,
            1,
            Op::ProjectSet {
                project: inbox.clone()
            }
        ),
        Error::Agenda(Model::Inbox)
    );
    inbox.title = "inbox".to_owned();
    inbox.description = "where things land".to_owned();
    put(&mut a, 1, 100, Op::ProjectSet { project: inbox });
    assert_eq!(
        a.text(a.project(ProjectId::INBOX).unwrap().description),
        "where things land"
    );
    put(
        &mut a,
        2,
        100,
        Op::ProjectSet {
            project: project(2, "Work", 1),
        },
    );
    for op in [
        Op::ProjectDelete { id: 1 },
        Op::ProjectMerge {
            from: 1,
            into: 2,
            alias: false,
        },
    ] {
        assert_eq!(refused(&mut a, 3, op), Error::Agenda(Model::Inbox));
    }
    assert_eq!(
        refused(
            &mut a,
            3,
            Op::ProjectSet {
                project: project(3, " WORK ", 2)
            }
        ),
        Error::Agenda(Model::Exists)
    );
}

fn project_with(id: u32, title: &str, aliases: &[&str]) -> Op {
    let mut row = project(id, title, id);
    row.aliases = aliases.iter().map(|a| (*a).to_owned()).collect();
    Op::ProjectSet { project: row }
}

/// The aliases of a row are set, changed and cleared with it.
#[test]
fn a_project_row_sets_changes_and_clears_the_aliases() {
    let mut a = Agenda::new();
    put(&mut a, 2, 100, project_with(2, "Work", &["Job"]));
    let work = ProjectId::new(2).unwrap();
    assert_eq!(a.aliases(work).collect::<Vec<_>>(), ["Job"]);
    assert_eq!(a.project_by_name("JOB"), Some(work));
    put(&mut a, 3, 110, project_with(2, "Work", &["Job", "Arbeit"]));
    assert_eq!(a.aliases(work).collect::<Vec<_>>(), ["Job", "Arbeit"]);
    put(&mut a, 4, 120, project_with(2, "Office", &["Arbeit"]));
    assert_eq!(a.aliases(work).collect::<Vec<_>>(), ["Arbeit"]);
    assert_eq!(a.project_by_name("Job"), None);
    put(&mut a, 5, 130, project_with(2, "Office", &[]));
    assert_eq!(a.aliases(work).count(), 0);
}

/// What the page refuses the journal refuses, with the same error, so a record
/// can never make two projects answer to one name.
#[test]
fn an_alias_that_is_taken_is_refused_by_the_journal_too() {
    let mut a = Agenda::new();
    put(&mut a, 2, 100, project_with(2, "Work", &["Job"]));
    put(&mut a, 3, 110, project_with(3, "Home", &[]));
    let exists = Error::Agenda(Model::Exists);
    assert_eq!(
        refused(&mut a, 4, project_with(3, "Home", &["job"])),
        exists
    );
    assert_eq!(
        refused(&mut a, 4, project_with(3, "Home", &["WORK"])),
        exists
    );
    assert_eq!(refused(&mut a, 4, project_with(3, "Job", &[])), exists);
    assert_eq!(
        refused(&mut a, 4, project_with(4, "Jób", &[])),
        exists,
        "a new project"
    );
    assert_eq!(
        refused(&mut a, 4, project_with(4, "Den", &["Home"])),
        exists
    );
    let home = ProjectId::new(3).unwrap();
    assert_eq!(a.aliases(home).count(), 0);
}

/// A merge with `alias` keeps the merged project's name and aliases on the project
/// that stays, as far as there is room and nothing repeats; without it they go; the record of a
/// merge without it is the line of today's firmware.
#[test]
fn a_merge_keeps_the_merged_name_and_aliases_when_asked() {
    let setup = || {
        let mut a = Agenda::new();
        put(&mut a, 2, 100, project_with(2, "Work", &["Job"]));
        put(
            &mut a,
            3,
            100,
            project_with(3, "Office", &["Arbeit", "job x"]),
        );
        a
    };
    let work = ProjectId::new(2).unwrap();
    let mut a = setup();
    put(
        &mut a,
        4,
        200,
        Op::ProjectMerge {
            from: 3,
            into: 2,
            alias: true,
        },
    );
    assert_eq!(
        a.aliases(work).collect::<Vec<_>>(),
        ["Job", "Office", "Arbeit", "job x"]
    );
    assert_eq!(a.project(work).unwrap().changed, UnixSecs::new(200));
    assert_eq!(a.project_by_name("office"), Some(work));
    let mut a = setup();
    put(
        &mut a,
        4,
        200,
        Op::ProjectMerge {
            from: 3,
            into: 2,
            alias: false,
        },
    );
    assert_eq!(a.aliases(work).collect::<Vec<_>>(), ["Job"]);
    assert_eq!(a.project(work).unwrap().changed, UnixSecs::new(100));
    assert_eq!(a.project_by_name("office"), None);
}

#[test]
fn a_merge_that_keeps_names_stops_at_the_limit() {
    let mut a = Agenda::new();
    put(&mut a, 2, 100, project_with(2, "Work", &["a1", "a2", "a3"]));
    put(&mut a, 3, 100, project_with(3, "Office", &["b1", "b2"]));
    put(
        &mut a,
        4,
        200,
        Op::ProjectMerge {
            from: 3,
            into: 2,
            alias: true,
        },
    );
    let work = ProjectId::new(2).unwrap();
    assert_eq!(
        a.aliases(work).collect::<Vec<_>>(),
        ["a1", "a2", "a3", "Office", "b1"],
        "five at most"
    );
    put(&mut a, 5, 210, project_with(3, "Home", &[]));
    put(
        &mut a,
        6,
        220,
        Op::ProjectMerge {
            from: 3,
            into: 2,
            alias: true,
        },
    );
    assert_eq!(a.aliases(work).count(), 5, "no room: the name is not kept");
}

#[test]
fn a_merge_record_without_the_alias_is_written_as_before() {
    let line = |alias: bool| {
        let record = rec(
            7,
            200,
            Op::ProjectMerge {
                from: 3,
                into: 2,
                alias,
            },
        );
        encode_record(&record).expect("encodes")
    };
    assert!(!line(false).contains("alias"), "{}", line(false));
    assert!(line(true).contains(r#""alias":true"#), "{}", line(true));
    let read = decode_record(line(true).trim_end()).expect("reads back");
    assert_eq!(
        read.op,
        Op::ProjectMerge {
            from: 3,
            into: 2,
            alias: true
        }
    );
}

/// The same rule for the projects a commit (or an import) makes: their aliases share the namespace
/// with the names already there and with each other.
#[test]
fn the_new_projects_of_a_commit_may_not_take_a_name_or_an_alias_twice() {
    let mut a = Agenda::new();
    put(&mut a, 2, 100, project_with(2, "Work", &["Job"]));
    let exists = Error::Agenda(Model::Exists);
    let row = |id: u32, title: &str, aliases: &[&str]| {
        let Op::ProjectSet { project } = project_with(id, title, aliases) else {
            unreachable!("a project row")
        };
        project
    };
    for projects in [
        vec![row(3, "Home", &["job"])],
        vec![row(3, "Home", &["WORK"])],
        vec![row(3, "Home", &["Den"]), row(4, "Den", &[])],
        vec![row(3, "Home", &["Den"]), row(4, "Attic", &["den"])],
    ] {
        let outcome = Outcome {
            projects,
            ..Outcome::default()
        };
        assert_eq!(refused(&mut a, 3, commit(memo(8), outcome)), exists);
    }
    let outcome = Outcome {
        projects: vec![row(3, "Home", &["Den"])],
        ..Outcome::default()
    };
    put(&mut a, 3, 110, commit(memo(8), outcome));
    assert_eq!(
        a.project_by_name("den"),
        Some(ProjectId::new(3).unwrap()),
        "and one that is free is made with its alias"
    );
}

#[test]
fn an_alias_list_that_does_not_fit_is_a_bad_row() {
    let mut a = Agenda::new();
    for aliases in [
        &["a1", "a2", "a3", "a4", "a5", "a6"][..],
        &["Job", "job"],
        &["Work"],
        &["Job", " - "],
    ] {
        assert_eq!(
            refused(&mut a, 2, project_with(2, "Work", aliases)),
            Error::Bad,
            "{aliases:?}"
        );
    }
}

/// The row of today's firmware has no `aliases` key and reads as none, and a row
/// without any writes none (so today's file is written byte for byte as before).
#[test]
fn a_project_row_of_today_reads_without_aliases_and_is_written_without_the_key() {
    let old = r#"{"seq":3,"at":110,"op":"project.set","project":{"id":2,"title":"Work","order":1,"changed":100}}"#;
    let line = format!(
        "{old} {:08x}",
        crate::agenda::journal::Crc32::of(old.as_bytes())
    );
    let record = decode_record(&line).expect("today's line decodes");
    let Op::ProjectSet { project } = &record.op else {
        panic!("a project row");
    };
    assert!(project.aliases.is_empty());
    assert_eq!(encode_record(&record).unwrap(), format!("{line}\n"));
    let with = encode_record(&rec(3, 110, project_with(2, "Work", &["Job"]))).unwrap();
    assert!(with.contains(r#""aliases":["Job"]"#), "{with}");
}

#[test]
fn a_project_is_renamed_archived_merged_and_deleted() {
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
        100,
        Op::ProjectSet {
            project: project(3, "Home", 2),
        },
    );
    put(
        &mut a,
        3,
        100,
        Op::TaskSet {
            task: task(1, "a", 2),
        },
    );
    put(
        &mut a,
        4,
        100,
        Op::TaskSet {
            task: task(2, "b", 3),
        },
    );
    let mut renamed = project(3, "House", 2);
    renamed.archived = true;
    put(&mut a, 5, 110, Op::ProjectSet { project: renamed });
    let p = a.project(ProjectId::new(3).unwrap()).unwrap();
    assert_eq!(a.text(p.title), "House");
    assert!(p.archived);
    assert_eq!(a.project_by_name("house"), ProjectId::new(3));
    let mut result = memo(1);
    result.projects = vec![2, 3];
    put(&mut a, 6, 120, commit(result, Outcome::default()));
    put(
        &mut a,
        7,
        130,
        Op::ProjectMerge {
            from: 3,
            into: 2,
            alias: false,
        },
    );
    assert!(a.project(ProjectId::new(3).unwrap()).is_none());
    assert_eq!(
        a.task(tid(2)).unwrap().body.project,
        ProjectId::new(2).unwrap()
    );
    assert_eq!(a.task(tid(2)).unwrap().changed, UnixSecs::new(130));
    let m = a.memo(rid(1)).unwrap();
    assert_eq!(
        a.ids::<ProjectId>(m.projects)
            .map(|p| p.get())
            .collect::<Vec<_>>(),
        [2]
    );
    put(&mut a, 8, 140, Op::ProjectDelete { id: 2 });
    assert!(a.tasks().all(|t| t.body.project == ProjectId::INBOX));
    assert_eq!(
        a.ids::<ProjectId>(a.memo(rid(1)).unwrap().projects).count(),
        0
    );
    assert_eq!(a.next_ids().project, 4, "the ids stay used");
    assert_eq!(
        refused(
            &mut a,
            9,
            Op::ProjectMerge {
                from: 2,
                into: 2,
                alias: false
            }
        ),
        Error::Bad
    );
}

#[test]
fn a_tag_is_renamed_merged_and_deleted() {
    let mut a = Agenda::new();
    for (n, name) in [(1, "urgent"), (2, "Rush"), (3, "home")] {
        put(&mut a, n.into(), 100, Op::TagSet { tag: tag(n, name) });
    }
    let mut both = task(1, "a", 1);
    both.body.labels = vec![1, 2, 3];
    let mut one = task(2, "b", 1);
    one.body.labels = vec![1];
    put(&mut a, 4, 100, Op::TaskSet { task: both });
    put(&mut a, 5, 100, Op::TaskSet { task: one });
    let mut result = memo(1);
    result.labels = vec![1, 2];
    put(&mut a, 6, 100, commit(result, Outcome::default()));
    assert_eq!(
        refused(
            &mut a,
            7,
            Op::TagSet {
                tag: tag(4, "  HOME")
            }
        ),
        Error::Agenda(Model::Exists)
    );
    put(
        &mut a,
        7,
        110,
        Op::TagSet {
            tag: tag(3, "house"),
        },
    );
    assert_eq!(a.text(a.tag(TagId::new(3).unwrap()).unwrap().name), "house");
    put(&mut a, 8, 120, Op::TagMerge { from: 1, into: 2 });
    let ids = |a: &Agenda, n| {
        a.ids::<TagId>(a.task(tid(n)).unwrap().body.tags)
            .map(|t| t.get())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&a, 1), [2, 3], "the repeat is dropped");
    assert_eq!(ids(&a, 2), [2]);
    assert_eq!(a.task(tid(2)).unwrap().changed, UnixSecs::new(120));
    let memo_tags: Vec<u32> = a
        .ids::<TagId>(a.memo(rid(1)).unwrap().tags)
        .map(|t| t.get())
        .collect();
    assert_eq!(memo_tags, [2]);
    put(&mut a, 9, 130, Op::TagDelete { id: 2 });
    assert_eq!(ids(&a, 1), [3]);
    assert!(ids(&a, 2).is_empty());
    assert_eq!(
        refused(&mut a, 10, Op::TagMerge { from: 3, into: 3 }),
        Error::Bad
    );
}

fn with_a_question() -> Agenda {
    let (mut a, _) = rich();
    let outcome = Outcome {
        questions: vec![question(2, 7)],
        ..Outcome::default()
    };
    put(&mut a, 11, 500, Op::QuestionAnswer { id: 1, outcome });
    a
}

#[test]
fn a_dropped_question_is_gone_and_its_memo_notes_it() {
    let (mut a, _) = rich();
    put(
        &mut a,
        11,
        500,
        Op::QuestionDrop {
            id: 1,
            note: "Dropped: which call".to_owned(),
        },
    );
    assert_eq!(a.questions().len(), 0);
    let notes: Vec<&str> = a.texts(a.memo(rid(7)).unwrap().notes).collect();
    assert_eq!(notes, ["Cut one task: too many", "Dropped: which call"]);
    assert_eq!(a.next_ids().question, 2);
    assert_eq!(
        refused(
            &mut a,
            12,
            Op::QuestionDrop {
                id: 1,
                note: String::new()
            }
        ),
        Error::Agenda(Model::Missing)
    );
}

#[test]
fn a_question_answered_adds_what_the_answer_made_to_its_memo() {
    let mut a = with_a_question();
    assert_eq!(a.questions().map(|q| q.id.get()).collect::<Vec<_>>(), [2]);
    let mut made = task(20, "Rescheduled call", 1);
    made.source = SourceRow::Memo(7);
    let mut change = done_change(5, 7, 1);
    change.at = 520;
    change.stamp = 520;
    let outcome = Outcome {
        tasks: vec![made],
        changes: vec![change],
        notes: vec!["Answered".to_owned()],
        ..Outcome::default()
    };
    put(&mut a, 12, 520, Op::QuestionYes { id: 2, outcome });
    assert_eq!(a.questions().len(), 0);
    let m = *a.memo(rid(7)).unwrap();
    assert_eq!(
        a.ids::<TaskId>(m.tasks)
            .map(|t| t.get())
            .collect::<Vec<_>>(),
        [3, 20]
    );
    assert_eq!(
        a.ids::<crate::agenda::model::ChangeId>(m.changes)
            .map(|c| c.get())
            .collect::<Vec<_>>(),
        [1, 5]
    );
    assert_eq!(a.texts(m.notes).last(), Some("Answered"));
    assert_eq!(a.task(tid(1)).unwrap().changed, UnixSecs::new(520));
    assert!(a.task(tid(1)).unwrap().done);
}

#[test]
fn a_tie_names_the_answer_recording_and_a_later_one_replaces_it() {
    let (mut a, _) = rich();
    assert_eq!(a.question(qid(1)).unwrap().answer, None);
    put(&mut a, 11, 500, Op::QuestionTie { id: 1, answer: 20 });
    assert_eq!(a.question(qid(1)).unwrap().answer, Some(rid(20)));
    put(&mut a, 12, 510, Op::QuestionTie { id: 1, answer: 21 });
    assert_eq!(a.question(qid(1)).unwrap().answer, Some(rid(21)));
    let line = encode_record(&rec(13, 520, Op::QuestionTie { id: 1, answer: 22 })).unwrap();
    assert!(
        decode_record(&line).is_ok(),
        "the tie is a line of the journal"
    );
}

#[test]
fn a_tie_is_refused_for_a_missing_question_a_memo_and_a_recording_that_answers_another() {
    let mut a = with_a_question();
    put(&mut a, 12, 510, Op::QuestionTie { id: 2, answer: 20 });
    assert_eq!(
        refused(&mut a, 13, Op::QuestionTie { id: 9, answer: 21 }),
        Error::Agenda(Model::Missing)
    );
    assert_eq!(
        refused(&mut a, 13, Op::QuestionTie { id: 2, answer: 7 }),
        Error::Bad,
        "a recording that is a memo with a result answers nothing"
    );
    let outcome = Outcome {
        questions: vec![question(3, 7)],
        ..Outcome::default()
    };
    put(&mut a, 13, 520, Op::QuestionAnswer { id: 2, outcome });
    assert_eq!(
        refused(&mut a, 14, Op::QuestionTie { id: 2, answer: 21 }),
        Error::Agenda(Model::Missing)
    );
}

#[test]
fn one_recording_answers_one_question() {
    let (mut a, _) = rich();
    let outcome = Outcome {
        questions: vec![question(2, 8)],
        ..Outcome::default()
    };
    put(&mut a, 11, 500, commit(memo(8), outcome));
    put(&mut a, 12, 510, Op::QuestionTie { id: 1, answer: 20 });
    assert_eq!(
        refused(&mut a, 13, Op::QuestionTie { id: 2, answer: 20 }),
        Error::Bad
    );
    put(&mut a, 13, 520, Op::QuestionTie { id: 1, answer: 20 });
}

fn reminder_outcome(item: ItemRow, stamp: i64) -> Outcome {
    Outcome {
        reminders: vec![ReminderAddRow {
            item,
            reminder: reminder_at("2026-11-02", "08:15"),
            stamp,
        }],
        notes: vec!["Reminder set".to_owned()],
        ..Outcome::default()
    }
}

#[test]
fn an_answer_places_a_reminder_on_its_item_and_the_question_goes() {
    let mut a = with_a_question();
    let before = a.reminders(a.task(tid(1)).unwrap().body.reminders).len();
    let outcome = reminder_outcome(ItemRow::Task(1), 530);
    put(&mut a, 12, 530, Op::QuestionAnswer { id: 2, outcome });
    let t = a.task(tid(1)).unwrap();
    assert_eq!(a.reminders(t.body.reminders).len(), before + 1);
    assert_eq!(
        a.reminders(t.body.reminders).last().map(|r| r.state),
        Some(ReminderState::Pending)
    );
    assert_eq!(t.changed, UnixSecs::new(530));
    assert_eq!(a.questions().len(), 0);
}

#[test]
fn an_answer_reminder_needs_its_item_and_the_limit_and_only_an_answer_carries_one() {
    let mut a = with_a_question();
    assert_eq!(
        refused(
            &mut a,
            12,
            Op::QuestionAnswer {
                id: 2,
                outcome: reminder_outcome(ItemRow::Task(99), 530),
            }
        ),
        Error::Agenda(Model::Missing)
    );
    assert_eq!(
        refused(
            &mut a,
            12,
            Op::QuestionYes {
                id: 2,
                outcome: reminder_outcome(ItemRow::Task(1), 530),
            }
        ),
        Error::Bad
    );
    let mut full = Outcome::default();
    for _ in 0..6 {
        full.reminders
            .extend(reminder_outcome(ItemRow::Task(2), 530).reminders);
    }
    assert_eq!(
        refused(
            &mut a,
            12,
            Op::QuestionAnswer {
                id: 2,
                outcome: full
            }
        ),
        Error::Bad,
        "no item holds more than REMINDERS_MAX reminders"
    );
}

#[test]
fn deleting_a_memo_removes_its_result_questions_and_changes() {
    let (mut a, _) = rich();
    put(
        &mut a,
        11,
        900,
        Op::MemoDelete {
            memo: 7,
            keep_items: false,
        },
    );
    assert_eq!(a.memos().len() + a.questions().len() + a.changes().len(), 0);
    assert!(
        a.task(tid(3)).is_none()
            && a.event(crate::agenda::model::EventId::new(3).unwrap())
                .is_none()
    );
    assert!(
        a.task(tid(1)).is_some() && a.task(tid(2)).is_some(),
        "the page's tasks stay"
    );
    assert!(
        a.task(tid(2)).unwrap().done,
        "a change it applied stays applied"
    );
    assert_eq!(
        refused(
            &mut a,
            12,
            Op::MemoDelete {
                memo: 7,
                keep_items: false
            }
        ),
        Error::Agenda(Model::Missing)
    );
}

#[test]
fn kept_items_of_a_deleted_memo_say_source_deleted() {
    let (mut a, _) = rich();
    put(
        &mut a,
        11,
        900,
        Op::MemoDelete {
            memo: 7,
            keep_items: true,
        },
    );
    let kept = a.task(tid(3)).unwrap();
    assert_eq!(
        (kept.source, kept.changed),
        (Source::Deleted, UnixSecs::new(900))
    );
    let event = a
        .event(crate::agenda::model::EventId::new(3).unwrap())
        .unwrap();
    assert_eq!(event.source, Source::Deleted);
    assert_eq!(a.memos().len(), 0);
}

#[test]
fn events_keep_their_end_and_an_undated_one_has_no_zone() {
    let (a, _) = rich();
    let dated = a
        .event(crate::agenda::model::EventId::new(1).unwrap())
        .unwrap();
    assert!(matches!(dated.end, crate::agenda::model::End::Until { .. }));
    assert_eq!(a.zone(dated.start.unwrap().zone), "Europe/Berlin");
    assert_eq!(dated.date_origin, Origin::Explicit);
    let undated = a
        .event(crate::agenda::model::EventId::new(2).unwrap())
        .unwrap();
    assert!(undated.is_undated());
    let mut broken = event(9, "x");
    broken.zone = None;
    let mut a = a;
    assert_eq!(
        refused(&mut a, 40, Op::EventSet { event: broken }),
        Error::Bad
    );
}

// --- the fold --------------------------------------------------------------------------------

#[test]
fn the_fold_of_the_journal_is_the_live_agenda() {
    let (live, seq) = rich();
    let folded = fold(Snapshot::empty(), rich_records());
    assert_eq!((folded.applied, folded.stale, folded.rejected), (10, 0, 0));
    assert_eq!(folded.seq, seq);
    assert_eq!(canon(&folded.agenda, seq), canon(&live, seq));
}

#[test]
fn records_not_above_the_snapshots_seq_are_skipped() {
    let (live, seq) = rich();
    let records = rich_records();
    for k in 0..=records.len() {
        let mut upto = Agenda::new();
        for r in &records[..k] {
            apply(&mut upto, r).unwrap();
        }
        let snapshot = read_snapshot(&canon(&upto, k as u64)).unwrap();
        let folded = fold(snapshot, records.clone());
        assert_eq!(
            (folded.stale, folded.applied),
            (k, records.len() - k),
            "k = {k}"
        );
        assert_eq!(canon(&folded.agenda, seq), canon(&live, seq), "k = {k}");
    }
}

#[test]
fn a_repeated_or_older_record_is_not_applied_twice() {
    let records = rich_records();
    let mut twice = records.clone();
    twice.extend(records.iter().cloned());
    let folded = fold(Snapshot::empty(), twice);
    assert_eq!((folded.applied, folded.stale), (10, 10));
}

#[test]
fn a_record_that_does_not_validate_is_left_out_whole_and_the_rest_goes_on() {
    let mut records = rich_records();
    let before = records.len() as u64;
    records.push(rec(before + 1, 900, Op::TaskDelete { id: 99 }));
    records.push(rec(before + 2, 910, Op::TaskDelete { id: 1 }));
    let folded = fold(Snapshot::empty(), records);
    assert_eq!((folded.applied, folded.rejected), (11, 1));
    assert_eq!(folded.seq, before + 2);
    assert!(folded.agenda.task(tid(1)).is_none());
}

#[test]
fn a_journal_without_its_last_commit_shows_nothing_of_the_memo() {
    let records = rich_records();
    let commit_at = records
        .iter()
        .position(|r| r.op.name() == "commit")
        .unwrap();
    let without: Vec<_> = records[..commit_at].to_vec();
    let folded = fold(Snapshot::empty(), without);
    let a = folded.agenda;
    assert_eq!(a.memos().len() + a.questions().len() + a.changes().len(), 0);
    assert_eq!(a.tasks().len(), 2);
    assert!(
        !a.task(tid(2)).unwrap().done,
        "the memo's change is not applied either"
    );
    assert_eq!(a.events().len(), 2);
}

#[test]
fn records_go_through_their_lines_into_the_same_agenda() {
    let (live, seq) = rich();
    let decoded: Vec<_> = rich_records()
        .iter()
        .map(|r| decode_record(&encode_record(r).unwrap()).unwrap())
        .collect();
    let folded = fold(Snapshot::empty(), decoded);
    assert_eq!(canon(&folded.agenda, seq), canon(&live, seq));
}

#[test]
fn a_page_edit_reads_the_ids_it_needs_from_the_agenda() {
    let mut a = Agenda::new();
    let id = a.next_ids().task;
    put(
        &mut a,
        1,
        100,
        Op::TaskSet {
            task: TaskRow {
                id,
                ..task(0, "from the page", 1)
            },
        },
    );
    let again = a.next_ids().task;
    assert_eq!((id, again), (1, 2));
    let t = a.task(tid(1)).unwrap();
    assert_eq!(t.source, Source::Page);
    let row = TaskRow::of(&a, t);
    assert_eq!(row.body, body("from the page", 1));
    let _ = (
        event,
        reminder_before,
        FieldsRow::Due(None),
        PendingRow::Reminder {
            item: ItemRow::Task(1),
            phrase: String::new(),
        },
    );
}

#[test]
fn a_series_id_given_by_an_edit_is_not_reused_either() {
    use crate::agenda::journal::{RuleRow, SeriesRow};
    let mut a = Agenda::new();
    put(
        &mut a,
        1,
        100,
        Op::TaskSet {
            task: task(1, "x", 1),
        },
    );
    let mut repeating = task(1, "x", 1);
    repeating.series = Some(SeriesRow {
        id: 6,
        rule: RuleRow::Days(2),
    });
    put(&mut a, 2, 110, Op::TaskSet { task: repeating });
    assert_eq!(a.next_ids().series, 7);
}

/// A timed event stored without an end (every event of an old card) is
/// read and written back without one; only the organising check ever gives an event a default end.
#[test]
fn a_timed_event_keeps_no_end() {
    let mut row = event(1, "Lunch");
    row.end = EndRow::Point;
    let mut a = Agenda::new();
    put(&mut a, 1, 100, Op::EventSet { event: row });
    let text = canon(&a, 1);
    assert!(text.contains("\"start_time\":\"09:30\"") && !text.contains("\"end\":{"));
    let snapshot = read_snapshot(&text).expect("the snapshot reads");
    assert_eq!(canon(&snapshot.agenda, snapshot.seq), text);
}

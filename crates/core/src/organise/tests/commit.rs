// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A finished memo as one journal record: the record validates and applies against the
//! agenda it was built from, resolves names as the agenda is now, plans every change against the item
//! as it is now, and never raises more questions than the caps allow.

use crate::agenda::arena::Id;
use crate::agenda::journal::{
    apply, validate, ChangeKindRow, FieldsRow, ItemRow, Op, PendingRow, Record,
};
use crate::agenda::model::{
    Agenda, DayWord, Event, ItemRef, Pending, ProjectId, Source, Task, TaskBody, TaskId, When,
};
use crate::agenda::question::{ask, Ask};
use crate::agenda::series::Rule;
use crate::date::{to_utc, CivilDate, Clock};
use crate::organise::answer::check::{
    ChangeItem, Checked, Dated, EventEnd, EventItem, ItemRef as DraftItem, NameRef, Note, NoteKind,
    Pending as DraftPending, QuestionDraft, QuestionKind, ReminderSpec, RepeatPlan, TaskItem,
};
use crate::organise::commit::{build, BuildEnv};
use crate::organise::resolve::{Resolved, Verdict};
use crate::organise::rounds::Commit;
use crate::organise::schema::{ChangeKind, DateOrigin};
use crate::params::{K_ORG_SCHEMA, P_ORG_MODEL, P_QST_PER_MEMO};
use crate::recording::RecordingId;
use crate::time::UnixSecs;
use crate::tz::{self, TzRule};

const NOW: i64 = 1_790_000_000;

fn memo() -> RecordingId {
    RecordingId::new(7).expect("an id")
}

fn rule() -> TzRule {
    tz::parse(crate::tzdb::rule_text("Europe/Berlin").unwrap()).unwrap()
}

fn env(rule: &TzRule) -> BuildEnv<'_> {
    BuildEnv {
        now: Some(UnixSecs::new(NOW)),
        zone: "Europe/Berlin",
        rule,
        model: P_ORG_MODEL,
        audio: None,
    }
}

fn date(y: u16, m: u8, d: u8) -> CivilDate {
    CivilDate::new(y, m, d).expect("a date")
}

fn dated(date: Option<CivilDate>, clock: Option<Clock>) -> Dated {
    Dated {
        date,
        clock,
        phrase: date.map(|_| "on the day".to_owned()),
        origin: if date.is_some() {
            DateOrigin::Relative
        } else {
            DateOrigin::Unknown
        },
    }
}

fn item(title: &str) -> TaskItem {
    TaskItem {
        title: title.to_owned(),
        description: None,
        project: None,
        tags: Vec::new(),
        priority: 0,
        due: dated(None, None),
        reminders: Vec::new(),
        repeat: None,
    }
}

fn checked() -> Checked {
    Checked {
        language: "en".into(),
        title: "A memo".into(),
        summary: vec!["A point".into()],
        tags: Vec::new(),
        people: Vec::new(),
        projects: Vec::new(),
        events: Vec::new(),
        tasks: vec![item("A task")],
        changes: Vec::new(),
        questions: Vec::new(),
        notes: Vec::new(),
        resolutions: Vec::new(),
    }
}

fn commit(result: Checked, changes: Vec<Resolved>) -> Commit {
    Commit {
        memo: memo(),
        result,
        changes,
        usage: Default::default(),
    }
}

fn record(op: Op) -> Record {
    Record {
        src: None,
        cmd: None,
        seq: 1,
        at: NOW,
        op,
    }
}

/// Builds, validates and applies, as the app does; returns the op for inspection.
fn run(agenda: &mut Agenda, commit: &Commit) -> Op {
    let r = rule();
    let op = build(agenda, commit, &env(&r));
    let rec = record(op.clone());
    validate(agenda, &rec).expect("the record validates against the agenda it was built from");
    apply(agenda, &rec).expect("and applies");
    op
}

fn outcome(op: &Op) -> &crate::agenda::journal::Outcome {
    match op {
        Op::Commit { outcome, .. } => outcome,
        other => panic!("a commit, not {}", other.name()),
    }
}

fn memo_row(op: &Op) -> &crate::agenda::journal::MemoRow {
    match op {
        Op::Commit { memo, .. } => memo,
        other => panic!("a commit, not {}", other.name()),
    }
}

fn task_in(agenda: &mut Agenda, title: &str, due: Option<(CivilDate, Option<Clock>)>) -> TaskId {
    let zone = agenda.intern_zone("Europe/Berlin").unwrap();
    let title = agenda.add_text(title).unwrap();
    let body = TaskBody {
        due: due.map(|(date, clock)| When { date, clock, zone }),
        ..TaskBody::new(title, ProjectId::INBOX)
    };
    agenda
        .add_task(|id| Task::new(id, body, Source::Page, UnixSecs::new(1_000)))
        .unwrap()
}

fn change_item(kind: ChangeKind, phrase: &str, new_date: Option<CivilDate>) -> ChangeItem {
    ChangeItem {
        kind,
        phrase: phrase.to_owned(),
        all: false,
        new_date,
        new_time: None,
        origin: DateOrigin::Explicit,
    }
}

fn name(name: &str, is_new: bool) -> NameRef {
    NameRef {
        name: name.to_owned(),
        is_new,
        parent: None,
    }
}

#[test]
fn a_plain_memo_is_one_record_that_validates_and_applies() {
    let mut agenda = Agenda::new();
    let op = run(&mut agenda, &commit(checked(), Vec::new()));
    let row = memo_row(&op);
    assert_eq!((row.memo, row.title.as_str()), (7, "A memo"));
    assert_eq!(
        (row.model.as_str(), row.schema, row.at),
        (P_ORG_MODEL, K_ORG_SCHEMA, NOW)
    );
    assert_eq!(row.tasks, [1]);
    let task = agenda.task(TaskId::from_raw(1)).expect("the task");
    assert_eq!(task.source, Source::Memo(memo()));
    assert!(agenda.memo(memo()).is_some());
}

#[test]
fn a_project_that_is_new_in_the_check_but_exists_now_is_the_existing_one() {
    let mut agenda = Agenda::new();
    let haus = agenda
        .add_project("Haus", "", UnixSecs::new(10))
        .expect("room");
    let mut result = checked();
    result.projects = vec![name("haus", true)];
    result.tasks[0].project = Some(name("HAUS", true));
    let op = run(&mut agenda, &commit(result, Vec::new()));
    assert!(
        outcome(&op).projects.is_empty(),
        "an older memo made it meanwhile"
    );
    assert_eq!(outcome(&op).tasks[0].body.project_id, haus.get());
    assert_eq!(memo_row(&op).projects, [haus.get()]);
}

#[test]
fn a_new_name_gets_the_next_id_once_however_often_it_is_used() {
    let mut agenda = Agenda::new();
    agenda.add_project("Old", "", UnixSecs::new(10)).unwrap();
    let mut result = checked();
    result.projects = vec![name("Garden", true)];
    result.tags = vec![name("urgent", true)];
    let mut second = item("Another");
    second.project = Some(name("garden", true));
    second.tags = vec![name("Urgent", true)];
    result.tasks[0].project = Some(name("Garden", true));
    result.tasks[0].tags = vec![name("urgent", true)];
    result.tasks.push(second);
    let op = run(&mut agenda, &commit(result, Vec::new()));
    let out = outcome(&op);
    assert_eq!(out.projects.len(), 1, "one row per name, by key");
    assert_eq!(out.projects[0].title, "Garden");
    assert!(out.projects[0].order > 1, "after the last project");
    assert_eq!(out.tags.len(), 1);
    assert_eq!(out.tasks[0].body.project_id, out.tasks[1].body.project_id);
    assert_eq!(out.tasks[0].body.labels, out.tasks[1].body.labels);
}

fn under(name: &str, parent: &str) -> NameRef {
    NameRef {
        parent: Some(parent.to_owned()),
        ..self::name(name, true)
    }
}

/// a new project the memo put under an existing top-level project is made with
/// that parent (and is archived with it); a parent that is not there, or is a sub-project itself,
/// leaves it top-level; a project named without a parent is top-level.
#[test]
fn a_new_project_is_made_under_the_parent_the_memo_named() {
    let mut agenda = Agenda::new();
    let work = agenda.add_project("Work", "", UnixSecs::new(10)).unwrap();
    let alpha = agenda.add_project("Alpha", "", UnixSecs::new(10)).unwrap();
    agenda.set_parent(alpha, Some(work)).unwrap();
    let old = agenda.add_project("Old", "", UnixSecs::new(10)).unwrap();
    agenda.set_parent(old, Some(work)).unwrap();
    agenda
        .archive_project(old, true, UnixSecs::new(11))
        .unwrap();
    let mut result = checked();
    result.projects = vec![under("Gamma", "Work"), name("Delta", true)];
    result.tasks[0].project = Some(under("Gamma", "work"));
    let mut lost = item("Lost");
    lost.project = Some(under("Epsilon", "Nowhere"));
    let mut deep = item("Deep");
    deep.project = Some(under("Zeta", "Alpha"));
    result.tasks.extend([lost, deep]);
    let op = run(&mut agenda, &commit(result, Vec::new()));
    let parent_of = |title: &str| {
        let id = agenda.project_by_name(title).expect(title);
        agenda.parent_of(id)
    };
    assert_eq!(parent_of("Gamma"), Some(work));
    for top in ["Delta", "Epsilon", "Zeta"] {
        assert_eq!(parent_of(top), None, "{top}");
    }
    assert_eq!(outcome(&op).projects.len(), 4);
    assert_eq!(
        outcome(&op).tasks[0].body.project_id,
        agenda.project_by_name("Gamma").unwrap().get()
    );
}

/// A sub-project made under an archived parent is archived with it, so the cascade
/// holds for a project made later too.
#[test]
fn a_new_sub_project_of_an_archived_parent_is_archived() {
    let mut agenda = Agenda::new();
    let work = agenda.add_project("Work", "", UnixSecs::new(10)).unwrap();
    agenda
        .archive_project(work, true, UnixSecs::new(11))
        .unwrap();
    let mut result = checked();
    result.projects = vec![under("Gamma", "Work")];
    run(&mut agenda, &commit(result, Vec::new()));
    let gamma = agenda.project_by_name("Gamma").unwrap();
    assert!(agenda.project(gamma).unwrap().archived);
    assert_eq!(agenda.parent_of(gamma), Some(work));
}

#[test]
fn ids_follow_the_counters_of_the_agenda() {
    let mut agenda = Agenda::new();
    task_in(&mut agenda, "Old", None);
    task_in(&mut agenda, "Older", None);
    let mut result = checked();
    result.tasks.push(item("Third"));
    let op = run(&mut agenda, &commit(result, Vec::new()));
    let ids: Vec<u32> = outcome(&op).tasks.iter().map(|t| t.id).collect();
    assert_eq!(ids, [3, 4], "an id is never reused");
}

#[test]
fn a_task_with_a_date_keeps_its_time_and_the_device_zone() {
    let mut agenda = Agenda::new();
    let mut result = checked();
    result.tasks[0].due = dated(Some(date(2026, 10, 30)), Clock::new(15, 0));
    result.tasks[0].reminders = vec![ReminderSpec::Before(30)];
    let op = run(&mut agenda, &commit(result, Vec::new()));
    let body = &outcome(&op).tasks[0].body;
    assert_eq!(body.due_date.as_deref(), Some("2026-10-30"));
    assert_eq!(body.due_time.as_deref(), Some("15:00"));
    assert_eq!(body.zone.as_deref(), Some("Europe/Berlin"));
    assert_eq!(body.reminders.len(), 1);
}

#[test]
fn a_repeating_task_is_one_task_per_date_with_one_series() {
    let mut agenda = Agenda::new();
    let mut result = checked();
    result.tasks[0].due = dated(Some(date(2026, 11, 2)), Clock::new(9, 0));
    result.tasks[0].repeat = Some(RepeatPlan {
        rule: Rule::Days(7),
        dates: vec![date(2026, 11, 2), date(2026, 11, 9), date(2026, 11, 16)],
    });
    let op = run(&mut agenda, &commit(result, Vec::new()));
    let tasks = &outcome(&op).tasks;
    assert_eq!(tasks.len(), 3);
    let series: Vec<_> = tasks
        .iter()
        .map(|t| t.series.clone().expect("series").id)
        .collect();
    assert!(
        series.iter().all(|s| *s == series[0]),
        "the instances share one series"
    );
    let dates: Vec<_> = tasks
        .iter()
        .map(|t| t.body.due_date.clone().unwrap())
        .collect();
    assert_eq!(dates, ["2026-11-02", "2026-11-09", "2026-11-16"]);
}

#[test]
fn an_applied_change_records_before_and_after_in_the_device_zone() {
    let mut agenda = Agenda::new();
    let task = task_in(
        &mut agenda,
        "Call the dentist",
        Some((date(2026, 10, 28), Clock::new(10, 0))),
    );
    let mut result = checked();
    result.tasks.clear();
    result.changes = vec![change_item(
        ChangeKind::RescheduleTask,
        "the dentist call",
        Some(date(2026, 10, 30)),
    )];
    let verdicts = vec![Resolved {
        change: 0,
        verdict: Verdict::Apply(vec![ItemRef::Task(task)]),
    }];
    let op = run(&mut agenda, &commit(result, verdicts));
    let [change] = &outcome(&op).changes[..] else {
        panic!("one change");
    };
    assert_eq!(change.kind, ChangeKindRow::RescheduleTask);
    assert_eq!(change.item, ItemRow::Task(task.get()));
    assert_eq!(change.phrase, "the dentist call");
    assert_eq!(change.title, "Call the dentist");
    let FieldsRow::Due(Some(after)) = &change.after else {
        panic!("a due moment");
    };
    assert_eq!(
        (
            after.date.as_str(),
            after.time.as_deref(),
            after.zone.as_str()
        ),
        ("2026-10-30", Some("10:00"), "Europe/Berlin"),
        "a date alone keeps the time"
    );
    assert!(change.stamp > 1_000, "the stamp rises");
    let moved = agenda.task(task).expect("still there");
    assert_eq!(moved.body.due.map(|w| w.date), Some(date(2026, 10, 30)));
    assert_eq!(memo_row(&op).changes, [change.id]);
}

#[test]
fn a_change_whose_item_is_gone_is_noted_and_nothing_else_is_lost() {
    let mut agenda = Agenda::new();
    let gone = task_in(&mut agenda, "Gone", None);
    agenda.remove_task(gone);
    let mut result = checked();
    result.changes = vec![change_item(ChangeKind::Done, "the gone one", None)];
    let verdicts = vec![Resolved {
        change: 0,
        verdict: Verdict::Apply(vec![ItemRef::Task(gone)]),
    }];
    let op = run(&mut agenda, &commit(result, verdicts));
    assert!(outcome(&op).changes.is_empty());
    assert_eq!(outcome(&op).tasks.len(), 1, "the rest is stored");
    assert!(memo_row(&op).notes[0].starts_with("Change not applied"));
}

#[test]
fn a_change_the_item_already_has_is_noted_as_such() {
    let mut agenda = Agenda::new();
    let task = task_in(&mut agenda, "Done already", None);
    agenda.task_mut(task).expect("task").done = true;
    let mut result = checked();
    result.tasks.clear();
    result.changes = vec![change_item(ChangeKind::Done, "that one", None)];
    let verdicts = vec![Resolved {
        change: 0,
        verdict: Verdict::Apply(vec![ItemRef::Task(task)]),
    }];
    let op = run(&mut agenda, &commit(result, verdicts));
    assert!(memo_row(&op).notes[0].starts_with("Already as asked"));
}

#[test]
fn two_changes_on_one_item_apply_once() {
    let mut agenda = Agenda::new();
    let task = task_in(&mut agenda, "Once", None);
    let mut result = checked();
    result.tasks.clear();
    result.changes = vec![
        change_item(ChangeKind::Done, "once", None),
        change_item(ChangeKind::Done, "once again", None),
    ];
    let verdicts = (0..2)
        .map(|change| Resolved {
            change,
            verdict: Verdict::Apply(vec![ItemRef::Task(task)]),
        })
        .collect();
    let op = run(&mut agenda, &commit(result, verdicts));
    assert_eq!(outcome(&op).changes.len(), 1);
    assert_eq!(memo_row(&op).notes.len(), 1);
}

#[test]
fn a_change_over_several_items_is_one_record_with_the_others_in_more() {
    let mut agenda = Agenda::new();
    let first = task_in(&mut agenda, "Buy milk", None);
    let second = task_in(&mut agenda, "Buy milk", None);
    let mut result = checked();
    result.tasks.clear();
    result.changes = vec![change_item(ChangeKind::Done, "both milks", None)];
    let verdicts = vec![Resolved {
        change: 0,
        verdict: Verdict::Apply(vec![ItemRef::Task(first), ItemRef::Task(second)]),
    }];
    let op = run(&mut agenda, &commit(result, verdicts));
    let [change] = &outcome(&op).changes[..] else {
        panic!("one change for both items");
    };
    assert_eq!(change.item, ItemRow::Task(first.get()));
    assert_eq!(change.more.len(), 1);
    assert_eq!(change.more[0].item, ItemRow::Task(second.get()));
    assert!(agenda.task(first).unwrap().done && agenda.task(second).unwrap().done);
    assert_eq!(memo_row(&op).changes, [change.id], "one change in the memo");
    assert!(memo_row(&op).notes.is_empty());
}

#[test]
fn an_item_of_several_that_cannot_take_the_change_is_left_out_with_a_line() {
    let mut agenda = Agenda::new();
    let first = task_in(&mut agenda, "Buy milk", None);
    let second = task_in(&mut agenda, "Buy milk", None);
    agenda.task_mut(second).expect("task").done = true;
    let mut result = checked();
    result.tasks.clear();
    result.changes = vec![change_item(ChangeKind::Done, "both milks", None)];
    let verdicts = vec![Resolved {
        change: 0,
        verdict: Verdict::Apply(vec![ItemRef::Task(first), ItemRef::Task(second)]),
    }];
    let op = run(&mut agenda, &commit(result, verdicts));
    let [change] = &outcome(&op).changes[..] else {
        panic!("one change");
    };
    assert!(change.more.is_empty(), "only the first could change");
    assert_eq!(memo_row(&op).notes.len(), 1);
    assert!(memo_row(&op).notes[0].starts_with("Already as asked"));
}

#[test]
fn an_item_changed_by_this_memo_already_is_left_out_of_a_later_change_over_several() {
    let mut agenda = Agenda::new();
    let first = task_in(&mut agenda, "Buy milk", None);
    let second = task_in(&mut agenda, "Buy milk", None);
    let mut result = checked();
    result.tasks.clear();
    result.changes = vec![
        change_item(ChangeKind::Done, "one", None),
        change_item(ChangeKind::Done, "both", None),
    ];
    let verdicts = vec![
        Resolved {
            change: 0,
            verdict: Verdict::Apply(vec![ItemRef::Task(first)]),
        },
        Resolved {
            change: 1,
            verdict: Verdict::Apply(vec![ItemRef::Task(first), ItemRef::Task(second)]),
        },
    ];
    let op = run(&mut agenda, &commit(result, verdicts));
    let changes = &outcome(&op).changes;
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[1].item, ItemRow::Task(second.get()));
    assert!(changes[1].more.is_empty());
    assert!(memo_row(&op).notes[0].starts_with("Change not applied, the item was changed"));
}

#[test]
fn a_change_found_nowhere_is_noted_with_the_speakers_words() {
    let mut agenda = Agenda::new();
    let mut result = checked();
    result.changes = vec![
        change_item(ChangeKind::Done, "the dentist", None),
        change_item(
            ChangeKind::RescheduleEvent,
            "the concert",
            Some(date(2026, 11, 1)),
        ),
    ];
    let verdicts = (0..2)
        .map(|change| Resolved {
            change,
            verdict: Verdict::NotFound,
        })
        .collect();
    let op = run(&mut agenda, &commit(result, verdicts));
    assert_eq!(
        memo_row(&op).notes,
        [
            "No task found for \"the dentist\"",
            "No event found for \"the concert\""
        ]
    );
}

#[test]
fn a_question_for_several_candidates_keeps_the_change_and_the_models_text() {
    let mut agenda = Agenda::new();
    let a = task_in(&mut agenda, "Call Anna", None);
    let b = task_in(&mut agenda, "Call Ben", None);
    let mut result = checked();
    result.tasks.clear();
    result.changes = vec![change_item(
        ChangeKind::RescheduleTask,
        "the call",
        Some(date(2026, 11, 3)),
    )];
    let verdicts = vec![Resolved {
        change: 0,
        verdict: Verdict::Ask {
            text: "Which call?".into(),
            candidates: vec![ItemRef::Task(a), ItemRef::Task(b)],
        },
    }];
    let op = run(&mut agenda, &commit(result, verdicts));
    let [question] = &outcome(&op).questions[..] else {
        panic!("one question");
    };
    assert_eq!(question.text, "Which call?");
    assert_eq!(
        question.candidates,
        [ItemRow::Task(a.get()), ItemRow::Task(b.get())]
    );
    let PendingRow::Change { kind, new_date, .. } = &question.pending else {
        panic!("a change");
    };
    assert_eq!(*kind, ChangeKindRow::RescheduleTask);
    assert_eq!(new_date.as_deref(), Some("2026-11-03"));
    assert!(question.moment.is_some(), "a reschedule has its moment");
    assert!(outcome(&op).changes.is_empty(), "never a guess");
    assert_eq!(agenda.questions().len(), 1);
}

#[test]
fn rounds_used_up_leave_the_question_text_empty_for_the_device_to_word() {
    // the device words the question: this is the one place that decides it
    let mut agenda = Agenda::new();
    let a = task_in(&mut agenda, "Call Anna", None);
    let mut result = checked();
    result.changes = vec![change_item(ChangeKind::Done, "the call", None)];
    let verdicts = vec![Resolved {
        change: 0,
        verdict: Verdict::Ask {
            text: String::new(),
            candidates: vec![ItemRef::Task(a)],
        },
    }];
    let op = run(&mut agenda, &commit(result, verdicts));
    assert_eq!(outcome(&op).questions[0].text, "");
}

#[test]
fn a_withheld_series_and_a_reminder_question_point_at_what_they_are_about() {
    let mut agenda = Agenda::new();
    let mut result = checked();
    let mut series = item("Water the plants");
    series.due = dated(Some(date(2026, 11, 2)), None);
    result.questions = vec![
        QuestionDraft {
            kind: QuestionKind::SeriesEnd,
            text: "Until when?".into(),
            title: "Water the plants".into(),
            pending: DraftPending::Series {
                task: Box::new(series),
                rule: Some(Rule::Days(7)),
            },
        },
        QuestionDraft {
            kind: QuestionKind::ReminderTime,
            text: "At what time?".into(),
            title: "A task".into(),
            pending: DraftPending::Reminder {
                item: DraftItem::Task(0),
                phrase: Some("remind me".into()),
            },
        },
    ];
    let op = run(&mut agenda, &commit(result, Vec::new()));
    let questions = &outcome(&op).questions;
    assert_eq!(questions.len(), 2);
    assert!(matches!(
        &questions[0].pending,
        PendingRow::Series { rule: Some(_), .. }
    ));
    assert!(matches!(
        &questions[1].pending,
        PendingRow::Reminder {
            item: ItemRow::Task(1),
            ..
        }
    ));
    assert_eq!(
        outcome(&op).tasks.len(),
        1,
        "the withheld series is not a task yet"
    );
}

#[test]
fn no_more_questions_than_the_caps_leave_and_the_rest_is_noted() {
    let mut agenda = Agenda::new();
    let target = task_in(&mut agenda, "Target", None);
    let mut result = checked();
    result.changes = (0..P_QST_PER_MEMO + 2)
        .map(|i| change_item(ChangeKind::Done, &format!("phrase {i}"), None))
        .collect();
    let verdicts = (0..result.changes.len())
        .map(|change| Resolved {
            change,
            verdict: Verdict::Ask {
                text: "Which?".into(),
                candidates: vec![ItemRef::Task(target), ItemRef::Task(target)],
            },
        })
        .collect();
    let op = run(&mut agenda, &commit(result, verdicts));
    assert_eq!(
        outcome(&op).questions.len(),
        P_QST_PER_MEMO,
        "the memo asks no more than the caps allow"
    );
    let noted = memo_row(&op)
        .notes
        .iter()
        .filter(|n| n.starts_with("Question not asked"))
        .count();
    assert_eq!(noted, 2);
}

#[test]
fn the_notes_of_the_check_become_lines_of_the_memo() {
    let mut agenda = Agenda::new();
    let mut result = checked();
    result.notes = vec![
        Note {
            kind: NoteKind::DateDropped,
            count: 1,
            subject: "see you\nsometime".into(),
        },
        Note {
            kind: NoteKind::ItemsCut,
            count: 3,
            subject: String::new(),
        },
    ];
    let op = run(&mut agenda, &commit(result, Vec::new()));
    assert_eq!(
        memo_row(&op).notes,
        [
            "Date dropped, not certain: \"see you sometime\"",
            "Items beyond the limit cut (3)"
        ]
    );
}

#[test]
fn a_record_that_no_longer_fits_is_refused_whole_by_validate() {
    let mut agenda = Agenda::new();
    let r = rule();
    let mut result = checked();
    result.tasks[0].project = Some(name("Elsewhere", true));
    result.projects = vec![name("Elsewhere", true)];
    let op = build(&agenda, &commit(result, Vec::new()), &env(&r));
    // an older memo made the same project meanwhile, under another id: the record still validates
    // because the names were resolved against the agenda at build time; here it is built before
    agenda
        .add_project("Elsewhere", "", UnixSecs::new(5))
        .unwrap();
    assert!(
        validate(&agenda, &record(op)).is_err(),
        "a stale record is refused whole and the organiser queues the memo again"
    );
}

#[test]
fn the_record_prints_no_word_of_the_memo() {
    let mut agenda = Agenda::new();
    let mut result = checked();
    result.title = "Secret title".into();
    result.tasks[0].title = "Secret task".into();
    let r = rule();
    let op = build(&agenda, &commit(result, Vec::new()), &env(&r));
    let _ = &mut agenda;
    let printed = format!("{:?}", record(op));
    assert!(!printed.contains("Secret"), "{printed}");
}

#[test]
fn zone_symbols_are_not_needed_to_plan_a_change_in_an_agenda_with_no_zone() {
    // the placeholder symbol of `record_for` never reaches a row
    let mut agenda = Agenda::new();
    let title = agenda.add_text("No date yet").unwrap();
    let body = TaskBody::new(title, ProjectId::INBOX);
    let task = agenda
        .add_task(|id| Task::new(id, body, Source::Page, UnixSecs::new(1_000)))
        .unwrap();
    let mut result = checked();
    result.tasks.clear();
    result.changes = vec![change_item(
        ChangeKind::RescheduleTask,
        "it",
        Some(date(2026, 12, 1)),
    )];
    let verdicts = vec![Resolved {
        change: 0,
        verdict: Verdict::Apply(vec![ItemRef::Task(task)]),
    }];
    let op = run(&mut agenda, &commit(result, verdicts));
    let FieldsRow::Due(Some(after)) = &outcome(&op).changes[0].after else {
        panic!("a due moment");
    };
    assert_eq!(after.zone, "Europe/Berlin");
}

// --- No duplicates ------------------------------------------------

fn event_item(title: &str, day: Option<CivilDate>, clock: Option<Clock>) -> EventItem {
    EventItem {
        title: title.to_owned(),
        start: dated(day, clock),
        end: EventEnd::Point,
        place: None,
        people: Vec::new(),
        notes: None,
        reminders: Vec::new(),
    }
}

fn event_in(agenda: &mut Agenda, title: &str, start: Option<(CivilDate, Option<Clock>)>) -> u32 {
    let zone = agenda.intern_zone("Europe/Berlin").unwrap();
    let title = agenda.add_text(title).unwrap();
    agenda
        .add_event(|id| {
            let mut event = Event::new(id, title, Source::Page, UnixSecs::new(1_000));
            event.start = start.map(|(date, clock)| When { date, clock, zone });
            event
        })
        .unwrap()
        .get()
}

fn only_tasks(tasks: Vec<TaskItem>) -> Checked {
    Checked { tasks, ..checked() }
}

fn notes_of(op: &Op) -> Vec<&str> {
    memo_row(op).notes.iter().map(String::as_str).collect()
}

#[test]
fn a_task_equal_to_an_open_one_by_name_key_and_no_date_is_not_made() {
    let mut agenda = Agenda::new();
    let milk = task_in(&mut agenda, "Buy milk", None);
    let op = run(
        &mut agenda,
        &commit(only_tasks(vec![item("  buy   MILK")]), Vec::new()),
    );
    assert!(outcome(&op).tasks.is_empty());
    assert!(memo_row(&op).tasks.is_empty());
    assert_eq!(notes_of(&op), ["Already on the list: Buy milk"]);
    assert_eq!(agenda.tasks().count(), 1);
    assert!(agenda.task(milk).is_some());
}

#[test]
fn the_due_date_decides_a_task_with_a_date_needs_the_same_one() {
    let mut agenda = Agenda::new();
    let monday = date(2026, 11, 2);
    task_in(&mut agenda, "Buy milk", Some((monday, None)));
    let mut same = item("Buy milk");
    same.due = dated(Some(monday), Clock::new(17, 0));
    let mut other = item("Buy milk");
    other.due = dated(Some(date(2026, 11, 3)), None);
    let undated = item("Buy milk");
    let op = run(
        &mut agenda,
        &commit(only_tasks(vec![same, other, undated]), Vec::new()),
    );
    let made: Vec<_> = outcome(&op)
        .tasks
        .iter()
        .map(|t| t.body.due_date.clone())
        .collect();
    assert_eq!(
        made,
        [Some("2026-11-03".to_owned()), None],
        "the same day is the task, any other day or none is another"
    );
    assert_eq!(notes_of(&op), ["Already on the list: Buy milk"]);
}

#[test]
fn a_done_task_with_the_same_name_does_not_block_a_new_one() {
    let mut agenda = Agenda::new();
    let milk = task_in(&mut agenda, "Buy milk", None);
    agenda.task_mut(milk).unwrap().done = true;
    let op = run(
        &mut agenda,
        &commit(only_tasks(vec![item("Buy milk")]), Vec::new()),
    );
    assert_eq!(outcome(&op).tasks.len(), 1);
    assert!(notes_of(&op).is_empty());
}

#[test]
fn two_items_of_one_memo_with_one_name_and_date_are_one_task() {
    let mut agenda = Agenda::new();
    let op = run(
        &mut agenda,
        &commit(
            only_tasks(vec![item("Buy bread"), item("buy bread"), item("Buy milk")]),
            Vec::new(),
        ),
    );
    let titles: Vec<_> = outcome(&op).tasks.iter().map(|t| &t.body.title).collect();
    assert_eq!(titles, ["Buy bread", "Buy milk"]);
    assert_eq!(notes_of(&op), ["Already on the list: Buy bread"]);
}

#[test]
fn an_event_equal_in_name_and_start_is_not_made_but_another_start_is() {
    let mut agenda = Agenda::new();
    let day = date(2026, 11, 2);
    let existing = event_in(&mut agenda, "Dentist", Some((day, Clock::new(9, 0))));
    let mut result = checked();
    result.tasks.clear();
    result.events = vec![
        event_item("dentist", Some(day), Clock::new(9, 0)),
        event_item("Dentist", Some(day), Clock::new(10, 0)),
        event_item("Dentist", Some(day), None),
        event_item("Dentist", Some(date(2026, 11, 3)), Clock::new(9, 0)),
        event_item("Dentist", Some(day), Clock::new(10, 0)),
    ];
    let op = run(&mut agenda, &commit(result, Vec::new()));
    assert_eq!(outcome(&op).events.len(), 3, "10:00, all day, the next day");
    assert!(!memo_row(&op).events.contains(&existing));
    assert_eq!(
        notes_of(&op),
        [
            "Already on the list: Dentist",
            "Already on the list: Dentist"
        ],
        "the existing one and the 10:00 of this memo"
    );
}

#[test]
fn undated_events_with_one_name_are_one_event() {
    let mut agenda = Agenda::new();
    event_in(&mut agenda, "Visit the market", None);
    let mut result = checked();
    result.tasks.clear();
    result.events = vec![event_item("visit the market", None, None)];
    let op = run(&mut agenda, &commit(result, Vec::new()));
    assert!(outcome(&op).events.is_empty());
    assert_eq!(notes_of(&op), ["Already on the list: Visit the market"]);
}

#[test]
fn a_reminder_question_about_a_task_that_was_not_made_points_at_the_one_on_the_list() {
    let mut agenda = Agenda::new();
    let milk = task_in(&mut agenda, "Buy milk", None);
    let mut result = only_tasks(vec![item("Buy milk")]);
    result.questions = vec![QuestionDraft {
        kind: QuestionKind::ReminderTime,
        text: "When?".into(),
        title: "Buy milk".into(),
        pending: DraftPending::Reminder {
            item: DraftItem::Task(0),
            phrase: None,
        },
    }];
    let op = run(&mut agenda, &commit(result, Vec::new()));
    let [question] = &outcome(&op).questions[..] else {
        panic!("the question is kept");
    };
    assert!(matches!(
        &question.pending,
        PendingRow::Reminder { item: ItemRow::Task(id), .. } if *id == milk.get()
    ));
}

#[test]
fn the_note_is_flat_and_short() {
    let mut agenda = Agenda::new();
    let long = format!("Water\nthe {}", "plants ".repeat(20));
    task_in(&mut agenda, &long, None);
    let op = run(
        &mut agenda,
        &commit(only_tasks(vec![item(&long)]), Vec::new()),
    );
    let [note] = &memo_row(&op).notes[..] else {
        panic!("one note");
    };
    assert!(!note.contains('\n'));
    assert!(
        note.chars().count() <= "Already on the list: ".len() + 40,
        "{note}"
    );
}

// --- The memo's usage --------------------------------------------------------

#[test]
fn the_commit_records_what_the_memo_cost_and_the_agenda_keeps_it() {
    use crate::agenda::journal::{result_json, EstRow, MemoRow, UsageRow};
    use crate::usage::{Audio, MemoUsage, Usage};

    let mut c = commit(checked(), Vec::new());
    c.usage = Usage::tokens(1_480, 312);
    c.usage.add(&Usage::tokens_est(100, 0));
    let r = rule();
    let mut env = env(&r);
    env.audio = Some(Audio {
        secs: 95,
        estimated: false,
    });
    let mut agenda = Agenda::new();
    let op = build(&agenda, &c, &env);
    let want = UsageRow {
        tx_s: Some(95),
        tokens_in: 1_580,
        tokens_out: 312,
        est: vec![EstRow::In],
    };
    assert_eq!(memo_row(&op).usage, Some(want.clone()));
    apply(&mut agenda, &record(op)).expect("applies");

    let stored = agenda.memo(memo()).expect("the memo");
    assert_eq!(
        stored.usage,
        Some(MemoUsage {
            tx_s: Some(95),
            tok_in: 1_580,
            tok_out: 312,
            tx_est: false,
            in_est: true,
            out_est: false,
        })
    );
    // the snapshot's row and the `.ORG` copy say the same
    assert_eq!(MemoRow::of(&agenda, stored).usage, Some(want));
    let org = result_json(&agenda, memo()).expect("the open copy");
    assert!(
        org.contains(r#""usage": {"#)
            && org.contains(r#""tx_s": 95"#)
            && org.contains(r#""in": 1580"#),
        "{org}"
    );
}

#[test]
fn a_transcript_from_before_version_two_leaves_the_seconds_out() {
    use crate::usage::Usage;
    let mut c = commit(checked(), Vec::new());
    c.usage = Usage::tokens(10, 5);
    let r = rule();
    let op = build(&Agenda::new(), &c, &env(&r));
    let usage = memo_row(&op).usage.clone().expect("a usage");
    assert_eq!(
        (usage.tx_s, usage.tokens_in, usage.tokens_out),
        (None, 10, 5)
    );
    let json = serde_json::to_string(&usage).unwrap();
    assert_eq!(json, r#"{"in":10,"out":5}"#);
}

// --- the small hours' question -----------------------------------------------

fn clock(h: u8, m: u8) -> Clock {
    Clock::new(h, m).expect("a clock")
}

fn day_draft(items: Vec<DraftItem>) -> QuestionDraft {
    QuestionDraft {
        kind: QuestionKind::Day,
        text: String::new(),
        title: "Call Lambert".into(),
        pending: DraftPending::Day {
            word: DayWord::Tomorrow,
            began: date(2026, 11, 4),
            other: date(2026, 11, 5),
            items,
        },
    }
}

fn moved_task(title: &str, clock: Option<Clock>, reminder: Option<Clock>) -> TaskItem {
    TaskItem {
        due: dated(Some(date(2026, 11, 4)), clock),
        reminders: reminder
            .map(|clock| ReminderSpec::At {
                date: date(2026, 11, 4),
                clock,
            })
            .into_iter()
            .collect(),
        ..item(title)
    }
}

#[test]
fn the_day_question_points_at_the_items_the_memo_made_and_is_about_the_earliest_moment() {
    let mut agenda = Agenda::new();
    let mut result = checked();
    result.tasks = vec![moved_task("Call Lambert", None, Some(clock(8, 30)))];
    result.events = vec![EventItem {
        reminders: vec![ReminderSpec::At {
            date: date(2026, 11, 4),
            clock: clock(14, 0),
        }],
        ..event_item("Dentist", Some(date(2026, 11, 4)), Some(clock(15, 0)))
    }];
    result.questions = vec![day_draft(vec![DraftItem::Task(0), DraftItem::Event(0)])];
    let op = run(&mut agenda, &commit(result, Vec::new()));
    let [question] = &outcome(&op).questions[..] else {
        panic!("one question");
    };
    assert_eq!(question.text, "", "the device words it");
    assert!(matches!(
        &question.pending,
        PendingRow::Day { began, other, .. } if (began.as_str(), other.as_str()) == ("2026-11-04", "2026-11-05")
    ));
    assert_eq!(question.candidates, [ItemRow::Task(1), ItemRow::Event(1)]);
    let at = to_utc(date(2026, 11, 4), Some(clock(8, 30)), &rule()).get();
    assert_eq!(question.moment, Some(at), "the reminder at 08:30");
    let held = agenda.questions().next().expect("in the agenda");
    assert_eq!(held.moment, Some(UnixSecs::new(at)));
}

#[test]
fn an_item_with_no_time_is_about_its_whole_day() {
    let mut agenda = Agenda::new();
    let mut result = checked();
    result.tasks = vec![moved_task("Call Lambert", None, None)];
    result.questions = vec![day_draft(vec![DraftItem::Task(0)])];
    let op = run(&mut agenda, &commit(result, Vec::new()));
    let [question] = &outcome(&op).questions[..] else {
        panic!("one question");
    };
    let end_of_day = to_utc(date(2026, 11, 5), None, &rule()).get();
    assert_eq!(question.moment, Some(end_of_day));
}

#[test]
fn an_item_already_on_the_list_is_not_the_memos_to_move() {
    let mut agenda = Agenda::new();
    let _milk = task_in(&mut agenda, "Call Lambert", Some((date(2026, 11, 4), None)));
    let mut result = checked();
    result.tasks = vec![moved_task("Call Lambert", None, None)];
    result.questions = vec![day_draft(vec![DraftItem::Task(0)])];
    let op = run(&mut agenda, &commit(result, Vec::new()));
    assert_eq!(notes_of(&op), ["Already on the list: Call Lambert"]);
    assert!(
        outcome(&op).questions.is_empty(),
        "nothing of the memo's to ask about"
    );
}

#[test]
fn the_day_question_counts_against_the_memos_questions() {
    let mut agenda = Agenda::new();
    let target = task_in(&mut agenda, "Target", None);
    for _ in 0..P_QST_PER_MEMO {
        let new = Ask {
            memo: memo(),
            text: "Which?",
            pending: Pending::Day {
                word: DayWord::Tomorrow,
                began: date(2026, 11, 4),
                other: date(2026, 11, 5),
            },
            candidates: &[ItemRef::Task(target)],
            moment: None,
        };
        ask(&mut agenda, &new, Some(UnixSecs::new(NOW))).expect("room");
    }
    let mut result = checked();
    result.tasks = vec![moved_task("Call Lambert", None, None)];
    result.questions = vec![day_draft(vec![DraftItem::Task(0)])];
    let op = run(&mut agenda, &commit(result, Vec::new()));
    assert!(
        outcome(&op).questions.is_empty(),
        "the memo asks no more than the caps allow"
    );
    assert_eq!(
        notes_of(&op),
        ["Question not asked, too many waiting: \"Call Lambert\""]
    );
}

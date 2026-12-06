// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The plan of an import: restore and merge, over agendas made
//! from the fixture rows and files the export writes. Every plan is applied to a copy of the
//! agenda the way the application does (`apply`, which validates first) and the result compared.

use super::*;
use crate::agenda::journal::{apply, snapshot_lines, EndRow, Record, RuleRow, SeriesRow};
use crate::agenda::model::{Agenda, TaskId};
use crate::data::export::{front, tail, ExportSettings, Head, OutletChoices};
use crate::data::import::read;
use crate::outlet::settings::OutletForm;
use crate::outlet::wire::tests::fixture::{agenda, plain_event, plain_task};
use crate::outlet::wire::{EventRecord, QuestionRecord, TaskRecord};
use crate::settings::{SettingsChange, UiSettings, ZoneName};
use crate::usage::{Months, Prices};
use crate::volume::VolumeLevel;

const ME: &str = "nota-aaaa";
const OTHER: &str = "nota-bbbb";
const T0: i64 = 1_792_000_000;
const NOW: UnixSecs = UnixSecs::new(1_793_541_731);

fn settings() -> ExportSettings {
    ExportSettings {
        zone: ZoneName::parse("Europe/Berlin").ok(),
        volume: VolumeLevel::DEFAULT,
        ui: UiSettings::DEFAULT,
        transcribe: true,
        organise: false,
        outlet: OutletChoices::of(&OutletForm::DEFAULT),
        prices: Prices::REFERENCE,
        vocab: crate::vocab::Vocabulary::new(),
        connections: [None, None],
    }
}

/// The items a plan leaves out, made again from the plan's packed list.
fn skipped(p: &MergePlan) -> Vec<Skipped> {
    assert_eq!(p.skipped().count(), p.skipped_len());
    p.skipped().collect()
}

/// The agenda the rows make, one record each.
fn agenda_of(ops: Vec<Op>) -> Agenda {
    let mut a = Agenda::new();
    for (n, op) in ops.into_iter().enumerate() {
        let rec = Record::new(
            n as u64 + 1,
            T0 + n as i64,
            crate::agenda::journal::Src::Page,
            op,
        );
        apply(&mut a, &rec).expect("the rows apply");
    }
    a
}

/// What the export of `a` as device `device` reads back as.
fn checked(a: &Agenda, device: &str) -> Checked {
    let head = Head {
        device,
        exported: Some(NOW),
    };
    let mut bytes = front(&head, &settings(), a).expect("the front");
    bytes.extend(tail(&Months::new()).expect("the tail"));
    read(&bytes[..]).expect("the export reads back")
}

fn plan_for(
    a: &Agenda,
    file: &Checked,
    device: &str,
    on_card: &dyn Fn(RecordingId) -> bool,
) -> MergePlan {
    let env = MergeEnv {
        device,
        now: NOW,
        seq: 17,
        on_card,
    };
    plan_merge(a, file, &env).expect("a plan")
}

fn plan(a: &Agenda, file: &Checked, device: &str) -> MergePlan {
    plan_for(a, file, device, &|_| true)
}

/// `a` after the plan, as the application applies the record.
fn after(mut a: Agenda, plan: &MergePlan) -> Agenda {
    let rec = Record::new(
        100,
        T0 + 100,
        crate::agenda::journal::Src::Page,
        plan.op().clone(),
    );
    apply(&mut a, &rec).expect("the import applies");
    a
}

fn canon(a: &Agenda) -> String {
    snapshot_lines(a, 0)
        .collect::<Result<Vec<_>, _>>()
        .expect("a snapshot")
        .concat()
}

fn project(id: u32, title: &str) -> Op {
    Op::ProjectSet {
        project: ProjectRow {
            id,
            title: title.to_owned(),
            description: String::new(),
            aliases: Vec::new(),
            parent: None,
            archived: false,
            order: id,
            changed: T0,
            link: None,
        },
    }
}

fn tag(id: u32, title: &str) -> Op {
    Op::TagSet {
        tag: TagRow {
            id,
            title: title.to_owned(),
            changed: T0,
        },
    }
}

fn task_set(row: TaskRow) -> Op {
    Op::TaskSet { task: row }
}

fn event_set(row: EventRow) -> Op {
    Op::EventSet { event: row }
}

fn open(id: u32, title: &str, project: u32, due: Option<&str>) -> TaskRow {
    let mut t = plain_task(id, title, project);
    t.body.due_date = due.map(str::to_owned);
    t.body.zone = due.map(|_| "Europe/Berlin".to_owned());
    t
}

fn titles(a: &Agenda) -> Vec<String> {
    let mut all: Vec<String> = a.tasks().map(|t| a.text(t.body.title).to_owned()).collect();
    all.sort();
    all
}

fn task_by(a: &Agenda, title: &str) -> crate::agenda::model::Task {
    *a.tasks()
        .find(|t| a.text(t.body.title) == title)
        .unwrap_or_else(|| panic!("a task {title}"))
}

fn record_of(a: &Agenda, t: &crate::agenda::model::Task) -> TaskRecord {
    TaskRecord::of(a, t)
}

fn skipped_titles(p: &MergePlan) -> Vec<String> {
    skipped(p).iter().map(|s| s.title.clone()).collect()
}

fn counts(tasks: usize, events: usize, projects: usize, tags: usize, questions: usize) -> Counts {
    Counts {
        tasks,
        events,
        projects,
        tags,
        questions,
    }
}

// --- Restore ---------------------------------------------------

#[test]
fn a_restore_brings_every_item_back_with_its_id_and_moves_the_counters_above() {
    let source = agenda();
    let file = checked(&source, ME);
    let target = Agenda::new();
    let p = plan(&target, &file, ME);
    assert_eq!(p.mode(), Mode::Restore);
    assert_eq!(p.added().tasks, 3);
    assert_eq!(p.added().events, 3);
    assert_eq!(p.added().projects, 2);
    assert_eq!(p.added().tags, 3);
    assert_eq!(p.updated(), Counts::default());
    assert!(skipped(&p).is_empty());

    let a = after(target, &p);
    for t in source.tasks() {
        let back = a.task(t.id).expect("the task is back under its id");
        assert_eq!(
            record_of(&a, back),
            record_of(&source, t),
            "task {}",
            t.id.get()
        );
    }
    for e in source.events() {
        let back = a.event(e.id).expect("the event is back under its id");
        // a file brings no link
        let mut expected = EventRecord::of(&source, e);
        assert_eq!(expected.links.len(), usize::from(e.link.is_some()));
        expected.links.clear();
        assert_eq!(EventRecord::of(&a, back), expected);
        assert!(back.link.is_none());
    }
    let names = |a: &Agenda| {
        let mut all: Vec<String> = a.projects().map(|p| a.text(p.title).to_owned()).collect();
        all.sort();
        all
    };
    assert_eq!(names(&a), names(&source));
    assert_eq!(a.tags().len(), 3);
    let next = a.next_ids();
    assert!(
        next.task > 3 && next.event > 3,
        "counters are above the highest: {next:?}"
    );
    assert!(next.series > 3, "the series id 3 is not reused");
    assert!(
        a.memo(RecordingId::new(7).unwrap()).is_none(),
        "memos are not imported"
    );
    assert_eq!(p.settings(), &file.settings);
}

#[test]
fn a_restore_keeps_the_ids_it_had_gaps_and_all() {
    let source = agenda_of(vec![
        task_set(open(4, "Four", 1, None)),
        task_set(open(9, "Nine", 1, None)),
        event_set(plain_event(5, "Five")),
    ]);
    let p = plan(&Agenda::new(), &checked(&source, ME), ME);
    let a = after(Agenda::new(), &p);
    let ids: Vec<u32> = a.tasks().map(|t| t.id.get()).collect();
    assert_eq!(ids, [4, 9]);
    assert_eq!(a.events().next().map(|e| e.id.get()), Some(5));
    assert_eq!((a.next_ids().task, a.next_ids().event), (10, 6));
}

#[test]
fn a_restore_brings_a_question_back_only_when_its_memo_is_on_the_card() {
    let source = agenda();
    let file = checked(&source, ME);
    let with = plan_for(&Agenda::new(), &file, ME, &|id| id.number() == 7);
    assert_eq!(with.added().questions, 1);
    assert_eq!(with.questions_left_out(), 0);
    let a = after(Agenda::new(), &with);
    let (restored, original) = (
        a.questions().next().unwrap(),
        source.questions().next().unwrap(),
    );
    assert_eq!(
        QuestionRecord::of(&a, restored),
        QuestionRecord::of(&source, original)
    );

    let without = plan_for(&Agenda::new(), &file, ME, &|_| false);
    assert_eq!(without.added().questions, 0);
    assert_eq!(without.questions_left_out(), 1);
    assert_eq!(after(Agenda::new(), &without).questions().len(), 0);
}

#[test]
fn a_memo_link_survives_only_for_the_own_device_and_a_recording_on_the_card() {
    let file = checked(&agenda(), ME);
    let source_of = |device: &str, on_card: bool| {
        let p = plan_for(&Agenda::new(), &file, device, &|_| on_card);
        let a = after(Agenda::new(), &p);
        let source = a.tasks().find(|t| t.id.get() == 3).map(|t| t.source);
        source.expect("task 3")
    };
    let seven = crate::agenda::model::Source::Memo(RecordingId::new(7).unwrap());
    assert_eq!(source_of(ME, true), seven);
    assert_eq!(source_of(ME, false), crate::agenda::model::Source::Deleted);
    assert_eq!(
        source_of(OTHER, true),
        crate::agenda::model::Source::Deleted,
        "memo numbers of another device mean nothing here"
    );
}

#[test]
fn a_restore_keeps_a_reminder_state_and_a_series() {
    let file = checked(&agenda(), ME);
    let a = after(Agenda::new(), &plan(&Agenda::new(), &file, ME));
    let first = a.task(TaskId::new(1).unwrap()).unwrap();
    let reminders = a.reminders(first.body.reminders);
    assert!(matches!(
        reminders[0].state,
        crate::agenda::model::ReminderState::Snoozed(_)
    ));
    assert_eq!(first.series.unwrap().id.get(), 3);
}

// --- Merge by id, by reference, the later change ------------------------------------

fn base() -> Vec<Op> {
    vec![
        project(2, "Work"),
        task_set(open(1, "Alpha", 1, None)),
        task_set(open(2, "Beta", 2, None)),
        event_set(plain_event(1, "Standup")),
    ]
}

#[test]
fn a_file_of_this_device_matches_by_id_and_the_later_change_wins() {
    let older = agenda_of(base());
    let mut newer_ops = base();
    let mut renamed = open(1, "Alpha two", 1, None);
    renamed.changed = T0 + 500;
    newer_ops.push(task_set(renamed));
    let newer = agenda_of(newer_ops);

    // the newer file into the older list: task 1 is replaced, nothing else changes
    let into_old = plan(&older, &checked(&newer, ME), ME);
    assert_eq!(into_old.mode(), Mode::Merge);
    assert_eq!(into_old.updated(), counts(1, 0, 0, 0, 0));
    assert_eq!(into_old.added(), Counts::default());
    assert_eq!(skipped_titles(&into_old), ["Beta", "Standup"]);
    let a = after(agenda_of(base()), &into_old);
    assert_eq!(titles(&a), ["Alpha two", "Beta"]);
    assert_eq!(a.tasks().len(), 2, "same ids: nothing is added");

    // the older file into the newer list: the list's own stays
    let into_new = plan(&newer, &checked(&older, ME), ME);
    assert!(!into_new.changes_agenda());
    assert!(skipped(&into_new).iter().all(|s| s.why == Why::Kept));
    assert_eq!(skipped(&into_new).len(), 3);
}

/// The file shows a link, takes none in and takes none away: an item it replaces
/// keeps the link it had, one it adds has none, and a restore of an exported agenda brings none.
#[test]
fn a_merge_keeps_the_link_of_an_item_it_replaces_and_adds_none() {
    let link = |c, id: &str| crate::agenda::journal::LinkRow {
        c,
        e: crate::connect::Epoch::new(0x3f9a_1c22).unwrap(),
        id: id.to_owned(),
        v: "v1".to_owned(),
        ds: T0,
        h: String::new(),
        o: String::new(),
    };
    let linked = |a: &Agenda| {
        (
            a.task(TaskId::new(1).unwrap()).unwrap().link,
            a.event(crate::agenda::model::EventId::new(1).unwrap())
                .unwrap()
                .link,
        )
    };
    let mut held_ops = base();
    held_ops[1] = task_set({
        let mut t = open(1, "Alpha", 1, None);
        t.link = Some(link(2, "remote-1"));
        t
    });
    held_ops[3] = event_set({
        let mut e = plain_event(1, "Standup");
        e.link = Some(link(1, "remote-e1"));
        e
    });
    let held = agenda_of(held_ops);
    let (task_link, event_link) = linked(&held);
    assert!(task_link.is_some() && event_link.is_some());

    let mut newer_ops = base();
    for (n, title) in [(1, "Alpha two"), (3, "Gamma")] {
        let mut t = open(n, title, 1, None);
        t.changed = T0 + 500;
        newer_ops.push(task_set(t));
    }
    let mut e = plain_event(1, "Standup, moved");
    e.changed = T0 + 500;
    newer_ops.push(event_set(e));
    let file = checked(&agenda_of(newer_ops), ME);
    let p = plan(&held, &file, ME);
    assert_eq!(p.updated(), counts(1, 1, 0, 0, 0));
    assert_eq!(p.added().tasks, 1);

    let mut applied = agenda_of({
        let mut ops = base();
        ops[1] = task_set({
            let mut t = open(1, "Alpha", 1, None);
            t.link = Some(link(2, "remote-1"));
            t
        });
        ops[3] = event_set({
            let mut e = plain_event(1, "Standup");
            e.link = Some(link(1, "remote-e1"));
            e
        });
        ops
    });
    let rec = Record::new(
        100,
        T0 + 100,
        crate::agenda::journal::Src::Page,
        p.op().clone(),
    );
    apply(&mut applied, &rec).expect("the import applies");
    assert_eq!(titles(&applied), ["Alpha two", "Beta", "Gamma"]);
    let (task_now, event_now) = linked(&applied);
    assert_eq!(
        applied.text(task_now.expect("the task keeps its link").id),
        "remote-1"
    );
    assert_eq!(
        applied.text(event_now.expect("the event keeps its link").id),
        "remote-e1"
    );
    assert!(task_by(&applied, "Gamma").link.is_none());
}

#[test]
fn a_tie_keeps_the_list_and_an_update_keeps_the_ids_and_the_first_stamp() {
    let held = agenda_of(base());
    let tie = plan(&held, &checked(&held, ME), ME);
    assert!(!tie.changes_agenda(), "equal stamps: the list's own");

    let mut later = base();
    let mut moved = open(2, "Beta", 2, Some("2026-12-01"));
    moved.created = 5;
    moved.changed = T0 + 900;
    later.push(task_set(moved));
    let file = checked(&agenda_of(later), ME);
    let p = plan(&held, &file, ME);
    let a = after(agenda_of(base()), &p);
    let beta = task_by(&a, "Beta");
    assert_eq!(beta.id.get(), 2);
    assert!(beta.body.due.is_some(), "the file's version won");
    assert_eq!(beta.created.get(), T0, "the list's creation stamp stays");
}

#[test]
fn a_file_of_another_device_matches_by_reference_and_never_by_id() {
    let held = agenda_of(vec![
        project(2, "Work"),
        {
            let mut t = open(7, "Call Ann", 1, None);
            t.remote_id = "crm:9".to_owned();
            task_set(t)
        },
        task_set(open(8, "Local only", 1, None)),
    ]);
    let file_side = agenda_of(vec![
        {
            let mut t = open(1, "Call Ann back", 1, None);
            t.remote_id = "crm:9".to_owned();
            t.changed = T0 + 400;
            task_set(t)
        },
        // id 7 here is another device's number: it must not match this list's task 7
        task_set(open(7, "Different seven", 1, None)),
    ]);
    let p = plan(&held, &checked(&file_side, OTHER), ME);
    assert_eq!(p.updated(), counts(1, 0, 0, 0, 0));
    assert_eq!(p.added(), counts(1, 0, 0, 0, 0));
    let a = after(
        agenda_of(vec![
            project(2, "Work"),
            {
                let mut t = open(7, "Call Ann", 1, None);
                t.remote_id = "crm:9".to_owned();
                task_set(t)
            },
            task_set(open(8, "Local only", 1, None)),
        ]),
        &p,
    );
    assert_eq!(
        titles(&a),
        ["Call Ann back", "Different seven", "Local only"]
    );
    assert_eq!(task_by(&a, "Call Ann back").id.get(), 7, "the list's id");
    assert_eq!(
        task_by(&a, "Different seven").id.get(),
        9,
        "a new id, above 8"
    );
    assert_eq!(
        task_by(&a, "Call Ann back").remote_id,
        a.task(TaskId::new(7).unwrap()).unwrap().remote_id
    );
}

#[test]
fn a_reference_two_items_share_matches_nothing() {
    let held = agenda_of(vec![
        {
            let mut t = open(1, "One", 1, None);
            t.remote_id = "dup".to_owned();
            task_set(t)
        },
        {
            let mut t = open(2, "Two", 1, None);
            t.remote_id = "dup".to_owned();
            task_set(t)
        },
    ]);
    let file_side = agenda_of(vec![{
        let mut t = open(1, "Three", 1, None);
        t.remote_id = "dup".to_owned();
        t.changed = T0 + 10;
        task_set(t)
    }]);
    let p = plan(&held, &checked(&file_side, OTHER), ME);
    assert!(!p.changes_agenda());
    assert_eq!(skipped(&p)[0].why, Why::Reference);
}

#[test]
fn an_event_with_a_known_reference_is_updated_and_a_new_one_added() {
    let held = agenda_of(vec![event_set({
        let mut e = plain_event(1, "Dentist");
        e.remote_id = "uid-9".to_owned();
        e.start_date = Some("2026-10-27".to_owned());
        e.zone = Some("Europe/Berlin".to_owned());
        e
    })]);
    let file_side = agenda_of(vec![
        event_set({
            let mut e = plain_event(4, "Dentist (moved)");
            e.remote_id = "uid-9".to_owned();
            e.start_date = Some("2026-10-30".to_owned());
            e.start_time = Some("11:00".to_owned());
            e.zone = Some("Europe/Berlin".to_owned());
            e.end = EndRow::Length(45);
            e.changed = T0 + 60;
            e
        }),
        event_set(plain_event(5, "Brand new")),
    ]);
    let p = plan(&held, &checked(&file_side, OTHER), ME);
    assert_eq!(p.updated().events, 1);
    assert_eq!(p.added().events, 1);
    let a = after(
        agenda_of(vec![event_set({
            let mut e = plain_event(1, "Dentist");
            e.remote_id = "uid-9".to_owned();
            e.start_date = Some("2026-10-27".to_owned());
            e.zone = Some("Europe/Berlin".to_owned());
            e
        })]),
        &p,
    );
    assert_eq!(a.events().len(), 2);
    let moved = a
        .event(crate::agenda::model::EventId::new(1).unwrap())
        .unwrap();
    assert_eq!(a.text(moved.title), "Dentist (moved)");
    assert_eq!(a.text(moved.remote_id), "uid-9");
    assert_eq!(moved.created.get(), T0, "created stays");
    let fresh = a.events().find(|e| a.text(e.title) == "Brand new").unwrap();
    assert_eq!(fresh.id.get(), 2, "a new id");
}

// --- The duplicate key -------------------------------------------------------------

#[test]
fn an_unmatched_task_the_key_finds_on_the_list_is_left_out() {
    let held = agenda_of(vec![
        task_set(open(1, "Buy milk", 1, None)),
        task_set(open(2, "Pay rent", 1, Some("2026-11-03"))),
    ]);
    let file_side = agenda_of(vec![
        task_set(open(1, "  buy   MILK ", 1, None)),
        task_set(open(2, "Pay rent", 1, Some("2026-11-03"))),
        task_set(open(3, "Pay rent", 1, Some("2026-12-03"))),
        task_set(open(4, "Buy milk", 1, Some("2026-11-03"))),
    ]);
    let p = plan(&held, &checked(&file_side, OTHER), ME);
    assert_eq!(skipped_titles(&p), ["buy   MILK", "Pay rent"]);
    assert!(skipped(&p).iter().all(|s| s.why == Why::Listed));
    assert_eq!(
        p.added(),
        counts(2, 0, 0, 0, 0),
        "another date is another task"
    );
}

#[test]
fn a_done_task_blocks_only_a_done_one_and_merging_twice_adds_nothing() {
    let mut done_row = open(1, "Water", 1, None);
    done_row.done = true;
    done_row.done_at = Some(T0 + 5);
    let held = agenda_of(vec![task_set(done_row.clone())]);

    let open_in_file = agenda_of(vec![task_set(open(1, "Water", 1, None))]);
    assert_eq!(
        plan(&held, &checked(&open_in_file, OTHER), ME)
            .added()
            .tasks,
        1,
        "a done task never blocks an open one"
    );
    let done_in_file = agenda_of(vec![task_set(done_row)]);
    assert!(
        !plan(&held, &checked(&done_in_file, OTHER), ME).changes_agenda(),
        "done against done is the same task"
    );

    let first_file = checked(&agenda(), OTHER);
    let held = agenda_of(vec![task_set(open(1, "Other", 1, None))]);
    let first = plan(&held, &first_file, ME);
    assert!(first.added().tasks > 0);
    let merged = after(agenda_of(vec![task_set(open(1, "Other", 1, None))]), &first);
    let second = plan(&merged, &first_file, ME);
    assert_eq!(second.added().tasks, 0, "the same file again adds no task");
}

#[test]
fn the_new_project_and_tags_are_added_by_name_key_and_nothing_is_deleted() {
    let held = agenda_of(vec![
        project(2, "Work"),
        tag(1, "urgent"),
        task_set(open(1, "Mine", 2, None)),
    ]);
    let file_side = agenda_of(vec![
        project(2, "  WORK "),
        project(3, "Garden"),
        tag(1, "Urgent"),
        tag(2, "wet"),
        task_set({
            let mut t = open(1, "Dig", 3, None);
            t.body.labels = vec![1, 2];
            t
        }),
        task_set({
            let mut t = open(2, "File", 2, None);
            t.body.labels = vec![1];
            t
        }),
    ]);
    let file = checked(&file_side, OTHER);
    let p = plan(&held, &file, ME);
    assert_eq!(p.added(), counts(2, 0, 1, 1, 0), "Garden and wet are new");
    let a = after(
        agenda_of(vec![
            project(2, "Work"),
            tag(1, "urgent"),
            task_set(open(1, "Mine", 2, None)),
        ]),
        &p,
    );
    assert_eq!(a.projects().len(), 3, "Inbox, Work, Garden");
    assert_eq!(a.tags().len(), 2);
    let dig = task_by(&a, "Dig");
    assert_eq!(
        a.project(dig.body.project).map(|p| a.text(p.title)),
        Some("Garden")
    );
    let file_task = task_by(&a, "File");
    assert_eq!(
        file_task.body.project.get(),
        2,
        "Work by its name key, the list's id"
    );
    assert_eq!(
        a.ids(file_task.body.tags)
            .map(|t| t.get())
            .collect::<Vec<_>>(),
        [1]
    );
    assert!(
        titles(&a).contains(&"Mine".to_owned()),
        "nothing was deleted"
    );
}

// --- Series: whole or not at all -----------------------------------------------------------------

fn instance(id: u32, due: &str, series: u32) -> TaskRow {
    let mut t = open(id, "Water the plants", 1, Some(due));
    t.series = Some(SeriesRow {
        id: series,
        rule: RuleRow::Days(7),
    });
    t
}

fn series_file(first_ref: Option<&str>) -> Checked {
    let mut rows = vec![
        instance(1, "2026-11-02", 7),
        instance(2, "2026-11-09", 7),
        instance(3, "2026-11-16", 7),
    ];
    if let Some(r) = first_ref {
        rows[0].remote_id = r.to_owned();
        rows[0].changed = T0 + 50;
    }
    checked(&agenda_of(rows.into_iter().map(task_set).collect()), OTHER)
}

#[test]
fn a_series_with_no_match_is_added_whole_with_a_new_series_id() {
    let held = agenda_of(vec![task_set(open(1, "Mine", 1, None))]);
    let p = plan(&held, &series_file(None), ME);
    assert_eq!(p.added().tasks, 3);
    let a = after(agenda_of(vec![task_set(open(1, "Mine", 1, None))]), &p);
    let made: Vec<_> = a.tasks().filter(|t| t.series.is_some()).collect();
    assert_eq!(made.len(), 3);
    let series = made[0].series.unwrap();
    assert!(made.iter().all(|t| t.series == Some(series)));
    assert_eq!(
        series.id.get(),
        1,
        "the list's next series id, not the file's 7"
    );
    assert!(a.next_ids().series >= 2);
    assert_eq!(
        made.iter().map(|t| t.id.get()).collect::<Vec<_>>(),
        [2, 3, 4]
    );
}

#[test]
fn a_series_already_on_the_list_is_left_out_whole() {
    let held = agenda_of(vec![task_set(open(1, "Mine", 1, None))]);
    let first = plan(&held, &series_file(None), ME);
    let merged = after(agenda_of(vec![task_set(open(1, "Mine", 1, None))]), &first);
    let again = plan(&merged, &series_file(None), ME);
    assert!(!again.changes_agenda());
    assert_eq!(skipped(&again).len(), 3);
    assert!(skipped(&again).iter().all(|s| s.why == Why::Listed));
}

#[test]
fn an_instance_that_matches_makes_the_others_join_that_series() {
    let mut mine = instance(4, "2026-11-02", 2);
    mine.remote_id = "r1".to_owned();
    let ops = || vec![task_set(mine.clone())];
    let held = agenda_of(ops());
    let p = plan(&held, &series_file(Some("r1")), ME);
    assert_eq!(
        p.updated().tasks,
        1,
        "instance 1 by its reference, newer in the file"
    );
    assert_eq!(p.added().tasks, 2);
    let a = after(agenda_of(ops()), &p);
    let all: Vec<_> = a.tasks().collect();
    assert_eq!(all.len(), 3);
    assert!(
        all.iter().all(|t| t.series.map(|s| s.id.get()) == Some(2)),
        "all in the list's series 2"
    );
    assert!(
        all.iter().any(|t| t.id.get() == 4),
        "the matched instance keeps its id"
    );
}

#[test]
fn a_series_whose_match_is_not_in_a_series_is_left_out_whole() {
    let mut plain = open(4, "Water the plants", 1, Some("2026-11-02"));
    plain.remote_id = "r1".to_owned();
    let held = agenda_of(vec![task_set(plain)]);
    let p = plan(&held, &series_file(Some("r1")), ME);
    assert!(!p.changes_agenda());
    assert_eq!(skipped(&p).len(), 3);
    assert!(skipped(&p).iter().all(|s| s.why == Why::Series));
}

#[test]
fn a_series_whose_matches_are_in_two_series_of_the_list_is_left_out_whole() {
    let member = |id: u32, series: u32, reference: &str| {
        let mut t = instance(id, "2026-11-02", series);
        t.remote_id = reference.to_owned();
        task_set(t)
    };
    let held = agenda_of(vec![member(4, 1, "r1"), member(5, 2, "r2")]);
    let mut rows = vec![
        instance(1, "2026-11-02", 7),
        instance(2, "2026-11-09", 7),
        instance(3, "2026-11-16", 7),
    ];
    rows[0].remote_id = "r1".to_owned();
    rows[1].remote_id = "r2".to_owned();
    let file = checked(&agenda_of(rows.into_iter().map(task_set).collect()), OTHER);
    let p = plan(&held, &file, ME);
    assert!(!p.changes_agenda());
    assert!(skipped(&p).iter().all(|s| s.why == Why::Series));
    assert_eq!(skipped(&p).len(), 3);
}

#[test]
fn a_series_that_would_pass_the_repeat_cap_is_left_out_whole() {
    let mut rows: Vec<Op> = (1..=P_REPEAT_MAX as u32 - 1)
        .map(|n| {
            let mut t = instance(n, "2026-11-02", 2);
            if n == 1 {
                t.remote_id = "r1".to_owned();
            }
            task_set(t)
        })
        .collect();
    rows.push(task_set(open(500, "Mine", 1, None)));
    let held = agenda_of(rows);
    let p = plan(&held, &series_file(Some("r1")), ME);
    assert!(skipped(&p).iter().all(|s| s.why == Why::Series));
    assert_eq!(skipped(&p).len(), 3);
    assert!(!p.changes_agenda());
}

// --- Questions, capacity, the record --------------------------------------------------------------

#[test]
fn a_merge_never_adds_a_question() {
    let held = agenda_of(vec![task_set(open(1, "Mine", 1, None))]);
    let p = plan(&held, &checked(&agenda(), OTHER), ME);
    assert_eq!(p.mode(), Mode::Merge);
    assert_eq!(p.added().questions, 0);
    assert_eq!(p.questions_left_out(), 1);
    let a = after(agenda_of(vec![task_set(open(1, "Mine", 1, None))]), &p);
    assert_eq!(a.questions().len(), 0);
}

#[test]
fn a_plan_over_the_capacity_is_refused_before_anything_is_written() {
    let (held, _, _) = crate::agenda::tests::capacity::filled();
    assert_eq!(held.slots().tasks, 0);
    let file = checked(
        &agenda_of(vec![task_set(open(1, "One more", 1, None))]),
        OTHER,
    );
    let env = MergeEnv {
        device: ME,
        now: NOW,
        seq: 0,
        on_card: &|_| true,
    };
    assert_eq!(
        plan_merge(&held, &file, &env).err(),
        Some(MergeError::Full(Kind::Task))
    );
}

#[test]
fn the_record_carries_the_file_device_and_whether_it_is_this_one() {
    let held = agenda_of(vec![task_set(open(1, "Mine", 1, None))]);
    let p = plan(&held, &checked(&agenda(), OTHER), ME);
    match p.op() {
        Op::Import { from, same, .. } => {
            assert_eq!(from, OTHER);
            assert!(!same);
        }
        other => panic!("not an import: {}", other.name()),
    }
    assert_eq!(p.seq(), 17);
    let own = plan(&held, &checked(&agenda(), ME), ME);
    assert!(matches!(own.op(), Op::Import { same: true, .. }));
}

#[test]
fn a_plan_applies_the_same_live_and_in_the_fold() {
    let held = || agenda_of(vec![project(2, "Work"), task_set(open(1, "Mine", 2, None))]);
    let p = plan(&held(), &checked(&agenda(), OTHER), ME);
    let live = after(held(), &p);
    let rec = Record::new(
        100,
        T0 + 100,
        crate::agenda::journal::Src::Page,
        p.op().clone(),
    );
    let line = crate::agenda::journal::encode_record(&rec).expect("a line");
    let back = crate::agenda::journal::decode_record(line.trim_end()).expect("it decodes");
    assert_eq!(back, rec);
    let folded = {
        let mut a = held();
        apply(&mut a, &back).expect("applies");
        a
    };
    assert_eq!(canon(&live), canon(&folded));
}

#[test]
fn nothing_in_the_plan_or_its_record_names_a_secret_or_prints_a_word() {
    let mut file_side = agenda_of(vec![task_set(open(1, "Marked title MARK-1", 1, None))]);
    let _ = &mut file_side;
    let file = checked(&file_side, OTHER);
    let held = agenda_of(vec![task_set(open(9, "Mine", 1, None))]);
    let p = plan(&held, &file, ME);
    let shown = format!("{p:?} {:?} {:?}", skipped(&p), p.settings().changes);
    assert!(
        !shown.contains("MARK-1"),
        "no word of the file in a Debug: {shown}"
    );
    for change in &p.settings().changes {
        assert!(
            !matches!(
                change,
                SettingsChange::SetApiKey(_)
                    | SettingsChange::RemoveApiKey
                    | SettingsChange::SetOutletToken(_)
                    | SettingsChange::RemoveOutletToken
                    | SettingsChange::SetPassword(_)
                    | SettingsChange::RemovePassword
                    | SettingsChange::ApiTokens(_)
                    | SettingsChange::SaveNetwork(_)
                    | SettingsChange::RemoveNetwork(_)
            ),
            "the settings of a file carry no secret"
        );
    }
}

/// The restore of an agenda at `P_CAPACITY` is one journal line, and the card reads it back (its
/// reader takes a journal of up to 4 MiB, `JOURNAL_READ_MAX`); the times are the host's.
#[test]
fn a_restore_at_capacity_is_one_line_the_journal_reader_takes() {
    let (full, _, _) = crate::agenda::tests::capacity::filled();
    let file = checked(&full, ME);
    let t = std::time::Instant::now();
    let p = plan(&Agenda::new(), &file, ME);
    let planned = t.elapsed();
    assert_eq!(p.mode(), Mode::Restore);
    let record = Record::new(1, T0, crate::agenda::journal::Src::Page, p.op().clone());
    let line = crate::agenda::journal::encode_record(&record).expect("a line");
    let t = std::time::Instant::now();
    let mut a = Agenda::new();
    apply(&mut a, &record).expect("it applies");
    let applied = t.elapsed();
    eprintln!(
        "{} tasks, {} events: plan {planned:?}, line {} B, apply {applied:?}",
        full.tasks().len(),
        full.events().len(),
        line.len()
    );
    assert!(line.len() < 4 << 20, "{} B", line.len());
    assert_eq!(a.tasks().len(), full.tasks().len());
    assert_eq!(a.events().len(), full.events().len());
    assert_eq!(a.projects().len(), full.projects().len());
}

// --- Other names and sub-projects ------------------------------------------

/// What a project of `a` says about itself, by name: its other names and its parent's name.
fn project_facts(a: &Agenda) -> Vec<(String, Vec<String>, Option<String>)> {
    let mut all: Vec<_> = a
        .projects()
        .filter(|p| p.id != ProjectId::INBOX)
        .map(|p| {
            (
                a.text(p.title).to_owned(),
                a.aliases(p.id).map(str::to_owned).collect(),
                a.parent_of(p.id)
                    .and_then(|id| a.project(id))
                    .map(|q| a.text(q.title).to_owned()),
            )
        })
        .collect();
    all.sort();
    all
}

/// A file of device `OTHER` that holds only these projects.
fn file_of_projects(projects: serde_json::Value) -> Checked {
    let file = serde_json::json!({
        "format": 1, "kind": "nota-data", "device": OTHER, "exported": null,
        "agenda": {"tasks": [], "events": [], "projects": projects, "tags": []},
    });
    read(file.to_string().as_bytes()).expect("the file reads")
}

fn sub_project(id: u32, title: &str, parent: u32) -> Op {
    let Op::ProjectSet { mut project } = project(id, title) else {
        unreachable!("a project op");
    };
    project.parent = Some(parent);
    Op::ProjectSet { project }
}

#[test]
fn the_export_of_an_agenda_restores_with_its_other_names_and_parents_equal() {
    let source = agenda();
    let file = checked(&source, ME);
    let p = plan(&Agenda::new(), &file, ME);
    let a = after(Agenda::new(), &p);
    assert_eq!(project_facts(&a), project_facts(&source));
    assert_eq!(
        project_facts(&a),
        [
            ("Home & Garden".to_owned(), vec![], Some("Work".to_owned())),
            ("Work".to_owned(), vec!["Office".to_owned()], None),
        ]
    );
    let again = after(Agenda::new(), &plan(&Agenda::new(), &checked(&a, ME), ME));
    assert_eq!(project_facts(&again), project_facts(&source), "twice over");
}

#[test]
fn a_sub_project_listed_before_its_parent_still_goes_under_it() {
    let source = agenda_of(vec![
        project(2, "Beta"),
        project(3, "Alpha"),
        sub_project(2, "Beta", 3),
    ]);
    let file = checked(&source, ME);
    assert_eq!(
        file.projects.get(0).unwrap().name,
        "Beta",
        "the child comes first"
    );
    let a = after(Agenda::new(), &plan(&Agenda::new(), &file, ME));
    assert_eq!(
        project_facts(&a),
        [
            ("Alpha".to_owned(), vec![], None),
            ("Beta".to_owned(), vec![], Some("Alpha".to_owned())),
        ]
    );
}

#[test]
fn a_new_project_goes_under_a_top_level_project_the_list_has_and_a_parent_that_is_a_sub_project_there_is_ignored(
) {
    let list = agenda_of(vec![
        project(2, "Work"),
        sub_project(3, "Sub", 2),
        project(4, "Home"),
    ]);
    let file = file_of_projects(serde_json::json!([
        {"name": "work", "aliases": ["Office"]},
        {"name": "SUB"},
        {"name": "Alpha", "parent": "Work"},
        {"name": "Beta", "parent": "Sub"},
        {"name": "Gamma", "parent": "Delta"},
        {"name": "Delta", "aliases": ["D", "home", "Dee"]},
    ]));
    let p = plan(&list, &file, OTHER);
    assert_eq!(p.mode(), Mode::Merge);
    assert_eq!(p.added().projects, 4);
    let a = after(list, &p);
    assert_eq!(
        project_facts(&a),
        [
            ("Alpha".to_owned(), vec![], Some("Work".to_owned())),
            ("Beta".to_owned(), vec![], None),
            (
                "Delta".to_owned(),
                vec!["D".to_owned(), "Dee".to_owned()],
                None
            ),
            ("Gamma".to_owned(), vec![], Some("Delta".to_owned())),
            ("Home".to_owned(), vec![], None),
            ("Sub".to_owned(), vec![], Some("Work".to_owned())),
            ("Work".to_owned(), vec![], None),
        ],
        "Beta is top-level; Delta lost the names the list answers to; the list's Work is unchanged"
    );
}

#[test]
fn a_project_the_list_answers_to_by_an_other_name_is_that_project_and_is_not_changed() {
    let list = agenda_of(vec![Op::ProjectSet {
        project: ProjectRow {
            aliases: vec!["Office".to_owned()],
            ..match project(2, "Work") {
                Op::ProjectSet { project } => project,
                _ => unreachable!("a project op"),
            }
        },
    }]);
    let file = file_of_projects(serde_json::json!([
        {"name": "Office", "aliases": ["HQ"]},
        {"name": "Alpha", "parent": "Office"},
    ]));
    let p = plan(&list, &file, OTHER);
    assert_eq!(p.added().projects, 1, "Office is Work");
    let a = after(list, &p);
    assert_eq!(
        project_facts(&a),
        [
            ("Alpha".to_owned(), vec![], Some("Work".to_owned())),
            ("Work".to_owned(), vec!["Office".to_owned()], None),
        ]
    );
}

#[test]
fn a_file_of_today_without_the_new_keys_adds_projects_without_names_or_parents() {
    let file = file_of_projects(serde_json::json!([
        {"name": "Work", "description": "d", "archived": false},
        {"name": "Home", "description": "", "archived": true},
    ]));
    let a = after(Agenda::new(), &plan(&Agenda::new(), &file, ME));
    assert_eq!(
        project_facts(&a),
        [
            ("Home".to_owned(), vec![], None),
            ("Work".to_owned(), vec![], None)
        ]
    );
}

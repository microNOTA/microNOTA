// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The device's reads over an agenda built like the device builds one.

use nota_core::agenda::model::{
    Agenda, ChangeKind, ChangeRecord, Fields, ItemRef, MemoRecord, Origin, Part, Pending,
    ProjectId, Question, Reminder, ReminderSpec, Series, SeriesId, Source, TagId, Task, TaskBody,
    TaskId, When,
};
use nota_core::agenda::series::Rule;
use nota_core::connect::Remind;
use nota_core::date::{CivilDate, Clock};
use nota_core::organise::answer::OrgReason;
use nota_core::organise::queue::{Entry, OrgQueue, OrgState, StateFile};
use nota_core::recording::RecordingId;
use nota_core::time::UnixSecs;
use nota_core::transcribe::answer::Problem;
use nota_core::tz::UTC;

use super::memos::{self, OrgInputs};
use super::{projects, questions, tasks, Read};
use crate::backend::{
    ChangeValue, DoneFilter, DragEnd, IsoWeek, MemoFilter, NextReminder, OrgFailure,
    OrgFailureClass, PendingChange, TaskFilter, TaskGroup, WeekView,
};

/// Tuesday 27 October 2026, 12:00 UTC.
pub(crate) const NOW: i64 = 1_793_102_400;
const DAY: i64 = 86_400;

fn rec(n: u32) -> RecordingId {
    RecordingId::new(n).unwrap()
}

pub(crate) fn ts(secs: i64) -> UnixSecs {
    UnixSecs::new(secs)
}

pub(crate) fn day(text: &str) -> CivilDate {
    CivilDate::parse(text).unwrap()
}

pub(crate) struct World {
    pub(crate) agenda: Agenda,
    org: OrgQueue,
    answers: Vec<RecordingId>,
    kitchen: ProjectId,
    work: TagId,
}

impl World {
    fn read(&self, now: Option<i64>) -> Read<'_> {
        Read {
            agenda: &self.agenda,
            org: &self.org,
            rule: &UTC,
            now: now.map(ts),
            answers: &self.answers,
            remind: Remind::OFF,
        }
    }
}

pub(crate) fn when(a: &mut Agenda, date: &str, clock: Option<&str>) -> When {
    When {
        date: day(date),
        clock: clock.and_then(Clock::parse),
        zone: a.intern_zone("UTC").unwrap(),
    }
}

pub(crate) fn add_task(
    a: &mut Agenda,
    title: &str,
    project: ProjectId,
    due: Option<(&str, Option<&str>)>,
    source: Source,
) -> TaskId {
    let text = a.add_text(title).unwrap();
    let due = due.map(|(date, clock)| when(a, date, clock));
    a.add_task(|id| {
        let mut body = TaskBody::new(text, project);
        body.due = due;
        Task::new(id, body, source, ts(1_000))
    })
    .unwrap()
}

fn memo_record(a: &mut Agenda, n: u32, title: &str) -> MemoRecord {
    MemoRecord {
        memo: rec(n),
        title: a.add_text(title).unwrap(),
        summary: a.add_texts(&["First line", "Second line"]).unwrap(),
        tags: Default::default(),
        people: a.add_texts(&["Sam"]).unwrap(),
        projects: Default::default(),
        tasks: Default::default(),
        events: Default::default(),
        changes: Default::default(),
        notes: a.add_texts(&["A note"]).unwrap(),
        model: a.intern_model("gpt-test").unwrap(),
        schema: 2,
        at: ts(NOW - DAY),
        usage: None,
    }
}

/// Memo 1 is organised (a task, an event, a change, a question); memo 2 is not; memo 3 is the
/// answer to the question; memo 4 failed; memo 5 is organised in the other project.
pub(crate) fn world() -> World {
    let mut a = Agenda::new();
    let kitchen = a.add_project("Kitchen", "Remodel", ts(10)).unwrap();
    let garden = a.add_project("Garden", "", ts(10)).unwrap();
    let work = a.add_tag("Work", ts(10)).unwrap();
    let home = a.add_tag("Home", ts(10)).unwrap();

    let task = add_task(
        &mut a,
        "Order tiles",
        kitchen,
        Some(("2026-10-27", Some("09:30"))),
        Source::Memo(rec(1)),
    );
    a.task_mut(task).unwrap().body.tags = a.add_ids(&[work]).unwrap();
    let old = add_task(
        &mut a,
        "Call plumber",
        kitchen,
        Some(("2026-10-20", None)),
        Source::Page,
    );
    let _ = old;
    add_task(&mut a, "Plan beds", garden, None, Source::Page);
    let upcoming = add_task(
        &mut a,
        "Buy paint",
        kitchen,
        Some(("2026-10-30", None)),
        Source::Page,
    );
    let zone = a.intern_zone("UTC").unwrap();
    let reminder = a
        .add_reminders(&[Reminder::new(ReminderSpec::At {
            date: day("2026-10-30"),
            clock: Clock::parse("08:00").unwrap(),
            zone,
        })])
        .unwrap();
    a.task_mut(upcoming).unwrap().body.reminders = reminder;

    let title = a.add_text("Dinner").unwrap();
    let start = when(&mut a, "2026-10-28", Some("19:00"));
    let event = a
        .add_event(|id| {
            let mut event =
                nota_core::agenda::model::Event::new(id, title, Source::Memo(rec(1)), ts(1_000));
            event.start = Some(start);
            event
        })
        .unwrap();

    let change_title = a.add_text("Call plumber").unwrap();
    let phrase = a.add_text("the plumber call").unwrap();
    let after_due = when(&mut a, "2026-10-29", None);
    let change = a
        .add_change(|id| ChangeRecord {
            id,
            memo: rec(1),
            kind: ChangeKind::RescheduleTask,
            item: ItemRef::Task(old),
            title: change_title,
            phrase,
            before: Fields::Due(None),
            after: Fields::Due(Some(after_due)),
            at: ts(NOW - 60),
            stamp: ts(NOW - 60),
            undone: false,
        })
        .unwrap();

    let gone_title = a.add_text("Climbing").unwrap();
    let gone_phrase = a.add_text("today's climbing").unwrap();
    let deleted = a
        .add_change(|id| ChangeRecord {
            id,
            memo: rec(1),
            kind: ChangeKind::Delete,
            item: ItemRef::Event(event),
            title: gone_title,
            phrase: gone_phrase,
            before: Fields::Whole,
            after: Fields::Gone,
            at: ts(NOW - 50),
            stamp: ts(NOW - 50),
            undone: false,
        })
        .unwrap();
    a.add_part(Part {
        change: deleted,
        index: 1,
        item: ItemRef::Event(event),
        before: Fields::Whole,
        after: Fields::Gone,
        stamp: ts(NOW - 50),
    })
    .unwrap();

    let text = a.add_text("Which plumber?").unwrap();
    let new_phrase = a.add_text("the plumber").unwrap();
    let candidates = a.add_items(&[ItemRef::Task(old)]).unwrap();
    a.add_question(|id| Question {
        id,
        memo: rec(1),
        text,
        pending: Pending::Change {
            kind: ChangeKind::RescheduleTask,
            phrase: new_phrase,
            new_date: Some(day("2026-11-02")),
            new_clock: Clock::parse("08:00"),
            origin: Origin::Explicit,
        },
        candidates,
        answer: Some(rec(3)),
        asked: ts(NOW - 100),
        moment: None,
    })
    .unwrap();

    let mut first = memo_record(&mut a, 1, "Kitchen plans");
    first.tags = a.add_ids(&[work]).unwrap();
    first.projects = a.add_ids(&[kitchen]).unwrap();
    first.tasks = a.add_ids(&[task, TaskId::new(99).unwrap()]).unwrap();
    first.events = a.add_ids(&[event]).unwrap();
    first.changes = a.add_ids(&[change, deleted]).unwrap();
    a.add_memo(first).unwrap();
    let mut other = memo_record(&mut a, 5, "Garden notes");
    other.tags = a.add_ids(&[home, work]).unwrap();
    other.projects = a.add_ids(&[garden]).unwrap();
    other.at = ts(NOW - 2 * DAY);
    a.add_memo(other).unwrap();

    let entry = |n: u32, file: StateFile| Entry {
        id: rec(n),
        file,
        has_transcript: true,
    };
    let mut org = OrgQueue::new();
    org.rebuild(
        [
            entry(1, StateFile::Absent),
            entry(2, StateFile::Absent),
            entry(3, StateFile::Absent),
            entry(4, StateFile::Failed(OrgReason::TooLong)),
            entry(5, StateFile::Absent),
        ],
        &a,
    );
    World {
        agenda: a,
        org,
        answers: vec![rec(3)],
        kitchen,
        work,
    }
}

// --- memos -----------------------------------------------------------------------------------

#[test]
fn the_filter_matches_tags_and_projects_by_key_and_never_an_answer() {
    let w = world();
    let r = w.read(Some(NOW));
    let by = |tag: Option<&str>, project: Option<&str>| {
        memos::matching(
            &r,
            &MemoFilter {
                tag: tag.map(str::to_string),
                project: project.map(str::to_string),
                text: None,
            },
        )
    };
    assert_eq!(by(Some("WORK"), None), [rec(1), rec(5)]);
    assert_eq!(by(Some(" work "), Some("kitchen")), [rec(1)]);
    assert_eq!(by(None, Some("Garden")), [rec(5)]);
    assert!(by(Some("nothing"), None).is_empty());
    assert!(by(Some("home"), Some("kitchen")).is_empty());
}

#[test]
fn the_text_filter_looks_in_the_title_the_summary_and_the_tags_and_nowhere_else() {
    let w = world();
    let r = w.read(Some(NOW));
    let by = |text: &str| {
        memos::matching(
            &r,
            &MemoFilter {
                text: Some(text.to_string()),
                ..MemoFilter::default()
            },
        )
    };
    assert_eq!(by("kitchen PLANS"), [rec(1)], "the title");
    assert_eq!(by("second line"), [rec(1), rec(5)], "a line of the summary");
    assert_eq!(by("hom"), [rec(5)], "a tag, a part of its name");
    assert!(by("sam").is_empty(), "not the people");
    assert!(by("a note").is_empty(), "not the notes");
    assert!(by("remodel").is_empty(), "not a project's description");
    assert!(by("gpt-test").is_empty(), "not the model");
    assert_eq!(
        memos::matching(
            &r,
            &MemoFilter {
                text: Some("line".to_string()),
                tag: Some("home".to_string()),
                project: None,
            }
        ),
        [rec(5)],
        "with a tag it is an AND"
    );
}

#[test]
fn an_answer_recording_is_matched_by_no_filter_and_has_no_detail() {
    let mut w = world();
    let answer = memo_record(&mut w.agenda, 3, "Never shown");
    w.agenda.add_memo(answer).unwrap();
    let r = w.read(Some(NOW));
    assert!(memos::matching(&r, &MemoFilter::default())
        .iter()
        .all(|id| *id != rec(3)));
    assert_eq!(memos::memo(&r, rec(3)), None);
}

#[test]
fn a_row_shows_the_generated_title_only_of_an_organised_memo() {
    let w = world();
    let rows = memos::rows(&w.read(None), &[rec(1), rec(2), rec(4), rec(9)]);
    assert_eq!(rows[0].title.as_deref(), Some("Kitchen plans"));
    assert_eq!(rows[0].state, OrgState::Organised);
    assert_eq!(
        (rows[1].title.clone(), rows[1].state),
        (None, OrgState::NotOrganised)
    );
    assert_eq!(rows[2].state, OrgState::Failed(OrgReason::TooLong));
    assert_eq!(rows[3].state, OrgState::NotOrganised);
}

#[test]
fn an_organised_memos_result_lists_what_still_exists() {
    let w = world();
    let shown = memos::memo(&w.read(Some(NOW)), rec(1)).unwrap();
    assert_eq!(shown.state, OrgState::Organised);
    let result = shown.result.unwrap();
    assert_eq!(result.title, "Kitchen plans");
    assert_eq!(result.summary, ["First line", "Second line"]);
    assert_eq!(result.tags, ["Work"]);
    assert_eq!(result.projects, ["Kitchen"]);
    assert_eq!(result.people, ["Sam"]);
    assert_eq!(result.notes, ["A note"]);
    assert_eq!(result.model, "gpt-test");
    assert_eq!(result.at, Some(ts(NOW - DAY)));
    assert_eq!(
        result.tasks.len(),
        1,
        "the task that was deleted is left out"
    );
    assert_eq!(result.tasks[0].title, "Order tiles");
    assert_eq!(result.events[0].title, "Dinner");
    assert_eq!(result.questions.len(), 1);
    assert_eq!(result.questions[0].text, "Which plumber?");
    let change = &result.changes[0];
    assert_eq!(change.before, ChangeValue::NoDate);
    assert!(matches!(change.after, ChangeValue::Date { .. }));
    assert_eq!(
        (change.title.as_str(), change.phrase.as_str()),
        ("Call plumber", "the plumber call")
    );
    assert!(!change.undone);
    assert_eq!(change.more, 0);
}

/// A delete has its own value (no date to show) and counts its items.
#[test]
fn a_delete_in_a_memos_result_is_gone_and_counts_the_further_items() {
    let w = world();
    let result = memos::memo(&w.read(Some(NOW)), rec(1))
        .unwrap()
        .result
        .unwrap();
    let gone = &result.changes[1];
    assert_eq!(gone.kind, ChangeKind::Delete);
    assert_eq!(
        (gone.before, gone.after),
        (ChangeValue::Gone, ChangeValue::Gone)
    );
    assert_eq!((gone.title.as_str(), gone.more), ("Climbing", 1));
}

#[test]
fn a_memo_that_is_not_organised_has_no_result() {
    let w = world();
    let shown = memos::memo(&w.read(None), rec(2)).unwrap();
    assert_eq!(shown.state, OrgState::NotOrganised);
    assert!(shown.result.is_none());
}

#[test]
fn debug_of_a_result_prints_counts_and_never_the_words() {
    let w = world();
    let shown = memos::memo(&w.read(None), rec(1)).unwrap();
    let text = format!("{shown:?}");
    for word in ["Kitchen", "Order tiles", "plumber", "First line"] {
        assert!(!text.contains(word), "{word}: {text}");
    }
}

#[test]
fn the_status_counts_the_states_and_names_the_newest_organising() {
    let w = world();
    let input = OrgInputs {
        on: true,
        waiting: 1,
        problem: None,
        failure: None,
    };
    let status = memos::status(&w.read(Some(NOW)), input);
    assert!(status.on);
    assert_eq!(status.not_organised, 1);
    assert_eq!((status.counts.organised, status.counts.failed), (2, 1));
    let done = status.last_done.unwrap();
    assert_eq!(
        (done.at, done.model.as_str()),
        (Some(ts(NOW - DAY)), "gpt-test")
    );
    assert_eq!(status.questions, 1);
    assert_eq!(
        status.last_failure, None,
        "a failed memo on the card is no kept failure: a reboot clears it"
    );
}

#[test]
fn the_failure_the_application_kept_is_on_show_with_its_class_and_time() {
    let w = world();
    let kept = OrgFailure {
        class: OrgFailureClass::Memo(OrgReason::AgendaFull),
        at: Some(ts(NOW - 60)),
    };
    let input = OrgInputs {
        on: true,
        waiting: 0,
        problem: None,
        failure: Some(kept),
    };
    let status = memos::status(&w.read(Some(NOW)), input);
    assert_eq!(status.last_failure, Some(kept));
}

#[test]
fn a_pending_problem_is_on_show_with_the_time_of_the_same_kept_failure() {
    let kept = |class, at| Some(OrgFailure { class, at });
    let service = OrgFailureClass::Service(Problem::NoCredit);
    assert_eq!(
        memos::last_failure(kept(service, Some(ts(5))), Some(Problem::NoCredit)),
        kept(service, Some(ts(5)))
    );
    assert_eq!(
        memos::last_failure(
            kept(OrgFailureClass::Transient, Some(ts(5))),
            Some(Problem::NoCredit)
        ),
        kept(service, None),
        "another class does not lend its time"
    );
    assert_eq!(
        memos::last_failure(kept(service, Some(ts(5))), Some(Problem::KeyRejected)),
        kept(OrgFailureClass::Service(Problem::KeyRejected), None)
    );
    assert_eq!(memos::last_failure(None, None), None);
    assert_eq!(
        memos::last_failure(kept(OrgFailureClass::Transient, None), None),
        kept(OrgFailureClass::Transient, None),
        "a failure with no clock keeps its class"
    );
}

#[test]
fn debug_of_a_failure_prints_a_class_and_a_time_and_no_word() {
    let w = world();
    let input = OrgInputs {
        on: true,
        waiting: 1,
        problem: None,
        failure: Some(OrgFailure {
            class: OrgFailureClass::Memo(OrgReason::TooLong),
            at: Some(ts(NOW)),
        }),
    };
    let text = format!(
        "{:?}",
        memos::status(&w.read(Some(NOW)), input).last_failure
    );
    for word in [
        "Kitchen",
        "Order tiles",
        "plumber",
        "First line",
        "gpt-test",
    ] {
        assert!(!text.contains(word), "{word}: {text}");
    }
    assert!(text.contains("TooLong"), "{text}");
}

#[test]
fn a_service_problem_is_the_failure_on_show() {
    let w = world();
    let input = OrgInputs {
        on: true,
        waiting: 0,
        problem: Some(Problem::NoCredit),
        failure: None,
    };
    let status = memos::status(&w.read(Some(NOW)), input);
    assert_eq!(
        status.last_failure.unwrap().class,
        OrgFailureClass::Service(Problem::NoCredit)
    );
}

#[test]
fn the_next_reminder_is_the_time_or_why_there_is_none() {
    let w = world();
    let input = OrgInputs {
        on: true,
        waiting: 0,
        problem: None,
        failure: None,
    };
    let with_clock = memos::status(&w.read(Some(NOW)), input);
    assert!(matches!(with_clock.reminder, NextReminder::At(_)));
    let without = memos::status(&w.read(None), input);
    assert_eq!(without.reminder, NextReminder::NoClock);
    let empty = Agenda::new();
    let org = OrgQueue::new();
    let r = Read {
        agenda: &empty,
        org: &org,
        rule: &UTC,
        now: None,
        answers: &[],
        remind: Remind::OFF,
    };
    assert_eq!(memos::status(&r, input).reminder, NextReminder::None);
}

#[test]
fn the_next_reminder_counts_the_other_side_s_only_with_its_switch() {
    // The page names the alarm the device will set.
    let mut w = world();
    let input = OrgInputs {
        on: true,
        waiting: 0,
        problem: None,
        failure: None,
    };
    let next = |w: &World, remind| {
        let mut r = w.read(Some(NOW));
        r.remind = remind;
        memos::status(&r, input).reminder
    };
    let own = next(&w, Remind::OFF);
    assert!(matches!(own, NextReminder::At(_)));
    let ids: Vec<_> = w.agenda.tasks().map(|t| t.id).collect();
    let text = w.agenda.add_text("remote").unwrap();
    for id in ids {
        let task = w.agenda.task_mut(id).unwrap();
        task.link = Some(nota_core::connect::Link {
            slot: nota_core::connect::Slot::Task,
            epoch: nota_core::connect::Epoch::new(1).unwrap(),
            id: text,
            version: text,
            ds: ts(0),
            href: text,
            occ: text,
        });
        let list = task.body.reminders;
        for r in w.agenda.reminders_mut(list) {
            r.other = true;
        }
    }
    assert_eq!(
        next(&w, Remind::OFF),
        NextReminder::None,
        "off: the page names none"
    );
    assert_eq!(
        next(&w, Remind::new(false, true)),
        own,
        "on: the same alarm"
    );
}

// --- tasks -----------------------------------------------------------------------------------

#[test]
fn the_task_list_has_the_devices_groups_in_order() {
    let w = world();
    let page = tasks::page(&w.read(Some(NOW)), &TaskFilter::default(), 0, 50);
    let order: Vec<(&str, TaskGroup)> = page
        .rows
        .iter()
        .map(|row| (row.title.as_str(), row.group))
        .collect();
    assert_eq!(
        order,
        [
            ("Order tiles", TaskGroup::Today),
            ("Buy paint", TaskGroup::Upcoming),
            ("Plan beds", TaskGroup::NoDate),
            ("Call plumber", TaskGroup::Overdue),
        ]
    );
    assert_eq!((page.total, page.open), (4, 4));
    let paint = &page.rows[1];
    assert!(paint.bell, "a pending reminder");
    assert_eq!(paint.project, "Kitchen");
    let tiles = &page.rows[0];
    assert_eq!(tiles.tags, ["Work"]);
}

#[test]
fn the_week_carries_the_drag_data_of_its_events_and_the_open_tasks_due_on_each_day() {
    let w = world();
    let week = IsoWeek::containing(day("2026-10-27")).unwrap();
    let view = WeekView::build(&w.agenda, week, 50);
    // Dinner, Wednesday 19:00, a point: its own start, no end, no bottom edge.
    let [drag] = view.drags.as_slice() else {
        panic!("one event: {:?}", view.drags.len());
    };
    assert_eq!(drag.start, "2026-10-28T19:00");
    assert_eq!((drag.end.clone(), drag.resizable), (DragEnd::Point, false));
    assert_eq!(drag.changed, ts(1_000));
    // Tuesday's task has a time, Friday's none; last week's overdue task is not in this week.
    let titles =
        |day: usize| -> Vec<&str> { view.due[day].iter().map(|t| t.title.as_str()).collect() };
    assert_eq!(titles(1), ["Order tiles"]);
    assert_eq!(titles(4), ["Buy paint"]);
    assert_eq!(view.due.iter().map(Vec::len).sum::<usize>(), 2);
    let last = IsoWeek::containing(day("2026-10-20")).unwrap();
    let before = WeekView::build(&w.agenda, last, 50);
    assert_eq!(before.due[1].len(), 1, "Call plumber on 20 October");
    assert!(before.drags.is_empty());
}

#[test]
fn a_long_title_in_the_due_band_ends_at_a_word() {
    let mut w = world();
    add_task(
        &mut w.agenda,
        "Instagram-Klon-Entwicklung-Planung-Tattoo-App-Neu-Starten",
        ProjectId::INBOX,
        Some(("2026-10-29", None)),
        Source::Page,
    );
    let week = IsoWeek::containing(day("2026-10-27")).unwrap();
    let view = WeekView::build(&w.agenda, week, 50);
    assert_eq!(
        view.due[3][0].title,
        "Instagram-Klon-Entwicklung-Planung-\u{2026}"
    );
}

#[test]
fn a_done_task_and_the_cap_leave_the_due_band() {
    let mut w = world();
    let week = IsoWeek::containing(day("2026-10-27")).unwrap();
    let id = TaskId::new(1).unwrap();
    w.agenda.task_mut(id).unwrap().done = true;
    let view = WeekView::build(&w.agenda, week, 50);
    assert!(view.due[1].is_empty(), "Order tiles is done");
    // The cap counts the chips of the whole week, earliest first.
    let capped = WeekView::build(&w.agenda, week, 1);
    assert_eq!(capped.due.iter().map(Vec::len).sum::<usize>(), 1);
    assert_eq!(capped.due[4][0].title, "Buy paint");
}

#[test]
fn without_a_clock_no_task_is_overdue_or_due_today() {
    let w = world();
    let page = tasks::page(&w.read(None), &TaskFilter::default(), 0, 50);
    assert!(page
        .rows
        .iter()
        .all(|row| !matches!(row.group, TaskGroup::Overdue | TaskGroup::Today)));
}

#[test]
fn the_filters_match_by_the_normalised_name_and_the_done_filter_widens_or_narrows() {
    let mut w = world();
    let done = add_task(&mut w.agenda, "Old job", w.kitchen, None, Source::Page);
    let task = w.agenda.task_mut(done).unwrap();
    (task.done, task.done_at) = (true, Some(ts(NOW - 90 * DAY)));
    let r = w.read(Some(NOW));
    let rows = |filter: TaskFilter| -> Vec<String> {
        tasks::page(&r, &filter, 0, 50)
            .rows
            .into_iter()
            .map(|row| row.title)
            .collect()
    };
    let kitchen = TaskFilter {
        project: Some(" KITCHEN".into()),
        ..TaskFilter::default()
    };
    assert_eq!(
        rows(kitchen.clone()),
        ["Order tiles", "Buy paint", "Call plumber"]
    );
    let tagged = TaskFilter {
        tag: Some("work".into()),
        ..TaskFilter::default()
    };
    assert_eq!(rows(tagged), ["Order tiles"]);
    let done_only = TaskFilter {
        done: DoneFilter::Done,
        ..kitchen.clone()
    };
    assert_eq!(
        rows(done_only),
        ["Old job"],
        "the filter finds a task the list hides"
    );
    let open_only = TaskFilter {
        done: DoneFilter::Open,
        ..kitchen
    };
    assert_eq!(rows(open_only).len(), 3);
}

#[test]
fn a_page_is_cut_from_the_offset_and_the_open_count_ignores_the_cut() {
    let w = world();
    let page = tasks::page(&w.read(Some(NOW)), &TaskFilter::default(), 1, 2);
    assert_eq!((page.total, page.offset, page.open), (4, 1, 4));
    assert_eq!(page.rows.len(), 2);
    assert_eq!(page.rows[0].title, "Buy paint");
}

#[test]
fn every_page_of_a_long_list_is_the_same_slice_of_the_whole_order() {
    let mut a = Agenda::new();
    let project = a.add_project("Many", "", ts(10)).unwrap();
    for n in 0..120_u32 {
        let due = match n % 4 {
            0 => Some((format!("2026-10-{:02}", 1 + n % 26), Some("08:00"))),
            1 => Some((format!("2026-11-{:02}", 1 + n % 27), None)),
            2 => Some(("2026-10-27".to_owned(), Some("23:00"))),
            _ => None,
        };
        let id = add_task(
            &mut a,
            &format!("Task {n:03}"),
            project,
            due.as_ref().map(|(date, clock)| (date.as_str(), *clock)),
            Source::Page,
        );
        if n % 7 == 0 {
            let task = a.task_mut(id).unwrap();
            task.done = true;
            task.done_at = Some(ts(NOW - 3_600 * i64::from(n)));
        }
    }
    let work = a.add_tag("Work", ts(10)).unwrap();
    let w = World {
        agenda: a,
        org: OrgQueue::new(),
        answers: Vec::new(),
        kitchen: project,
        work,
    };
    let r = w.read(Some(NOW));
    let filter = TaskFilter::default();
    let whole = tasks::page(&r, &filter, 0, 1_000);
    assert_eq!(whole.total, whole.rows.len());
    assert!(whole.total > 100, "{}", whole.total);
    let titles = |page: &crate::backend::TaskPage| -> Vec<String> {
        page.rows.iter().map(|row| row.title.clone()).collect()
    };
    for (offset, count) in [
        (0, 25),
        (25, 25),
        (50, 25),
        (110, 25),
        (119, 1),
        (120, 25),
        (500, 5),
        (7, 0),
    ] {
        let page = tasks::page(&r, &filter, offset, count);
        let wanted: Vec<String> = titles(&whole)
            .into_iter()
            .skip(offset)
            .take(count)
            .collect();
        assert_eq!(titles(&page), wanted, "offset {offset}, count {count}");
        assert_eq!((page.total, page.open), (whole.total, whole.open));
    }
}

#[test]
fn a_task_comes_with_the_values_of_its_form_and_its_stamp() {
    let w = world();
    let id = w
        .agenda
        .tasks()
        .find(|t| t.done_at.is_none() && w.agenda.text(t.body.title) == "Order tiles")
        .unwrap()
        .id;
    let detail = tasks::detail(&w.read(Some(NOW)), id).unwrap();
    assert_eq!(detail.form.title, "Order tiles");
    assert_eq!(detail.form.project, w.kitchen.get());
    assert_eq!(detail.form.tags, [w.work.get()]);
    assert_eq!(detail.form.due_date.as_deref(), Some("2026-10-27"));
    assert_eq!(detail.form.due_time.as_deref(), Some("09:30"));
    assert_eq!(detail.changed, ts(1_000));
    assert!(detail.series.is_none());
    assert!(matches!(
        detail.source,
        crate::backend::TaskSource::Memo(memo) if memo == rec(1)
    ));
    assert!(tasks::detail(&w.read(None), TaskId::new(77).unwrap()).is_none());
}

#[test]
fn a_task_comes_with_the_reference_n8n_gave_it() {
    let mut w = world();
    let text = w.agenda.add_text("vk:42").unwrap();
    let title = w.agenda.add_text("Call Anna").unwrap();
    let project = w.kitchen;
    let id = w
        .agenda
        .add_task(|id| {
            let mut task = Task::new(id, TaskBody::new(title, project), Source::Page, ts(1_000));
            task.remote_id = text;
            task
        })
        .unwrap();
    assert_eq!(
        tasks::detail(&w.read(Some(NOW)), id).unwrap().reference,
        "vk:42"
    );
    let plain = w
        .agenda
        .tasks()
        .find(|t| w.agenda.text(t.remote_id).is_empty())
        .unwrap()
        .id;
    assert_eq!(
        tasks::detail(&w.read(Some(NOW)), plain).unwrap().reference,
        ""
    );
}

#[test]
fn a_series_shows_the_rule_of_its_first_open_instance_and_not_of_a_done_one() {
    let mut w = world();
    let (old, new) = (Rule::Days(7), Rule::Days(3));
    let mut ids = Vec::new();
    for (date, rule, done) in [
        ("2026-10-01", old, true),
        ("2026-10-20", new, false),
        ("2026-10-23", new, false),
    ] {
        let id = add_task(
            &mut w.agenda,
            "Water",
            w.kitchen,
            Some((date, None)),
            Source::Page,
        );
        let task = w.agenda.task_mut(id).unwrap();
        task.series = Some(Series {
            id: SeriesId::new(1).unwrap(),
            rule,
        });
        task.done = done;
        ids.push(id);
    }
    for id in ids {
        let info = tasks::detail(&w.read(Some(NOW)), id)
            .unwrap()
            .series
            .unwrap();
        assert_eq!(info.rule, new, "task {id:?}");
        assert_eq!((info.open, info.done), (2, 1));
        assert_eq!(info.first_open, Some(day("2026-10-20")));
        assert_eq!(info.last, day("2026-10-23"));
    }
}

#[test]
fn a_series_with_every_instance_done_shows_the_rule_it_has() {
    let mut w = world();
    let rule = Rule::Days(7);
    let id = add_task(
        &mut w.agenda,
        "Water",
        w.kitchen,
        Some(("2026-10-01", None)),
        Source::Page,
    );
    let task = w.agenda.task_mut(id).unwrap();
    task.series = Some(Series {
        id: SeriesId::new(1).unwrap(),
        rule,
    });
    task.done = true;
    let info = tasks::detail(&w.read(Some(NOW)), id)
        .unwrap()
        .series
        .unwrap();
    assert_eq!(
        (info.rule, info.first_open, info.open, info.done),
        (rule, None, 0, 1)
    );
}

#[test]
fn the_forms_selects_offer_inbox_first_and_mark_archived_projects() {
    let mut w = world();
    w.agenda.archive_project(w.kitchen, true, ts(20)).unwrap();
    let choices = tasks::choices(&w.read(None));
    let titles: Vec<&str> = choices.projects.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(titles, ["Inbox", "Kitchen", "Garden"]);
    assert!(choices.projects[1].archived);
    let tags: Vec<&str> = choices.tags.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(tags, ["Home", "Work"]);
}

// --- projects and tags -----------------------------------------------------------------------

#[test]
fn the_cards_count_tasks_and_memos_with_inbox_first() {
    let mut w = world();
    let done = add_task(&mut w.agenda, "Finished", w.kitchen, None, Source::Page);
    w.agenda.task_mut(done).unwrap().done = true;
    let cards = projects::cards(&w.read(None));
    let titles: Vec<&str> = cards.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(titles, ["Inbox", "Kitchen", "Garden"]);
    let kitchen = &cards[1];
    assert_eq!((kitchen.open, kitchen.done, kitchen.memos), (3, 1, 1));
    assert_eq!(kitchen.description, "Remodel");
    assert_eq!(cards[0].memos, 0);
    assert_eq!(
        projects::project(&w.read(None), w.kitchen).unwrap().title,
        "Kitchen"
    );
    assert!(projects::project(&w.read(None), ProjectId::new(60).unwrap()).is_none());
}

#[test]
fn the_chips_count_memos_and_tasks_and_a_tag_is_found_by_any_spelling() {
    let w = world();
    let r = w.read(None);
    let chips = projects::chips(&r);
    let names: Vec<(&str, u32, u32)> = chips
        .iter()
        .map(|c| (c.title.as_str(), c.memos, c.tasks))
        .collect();
    assert_eq!(names, [("Home", 1, 0), ("Work", 2, 1)]);
    assert_eq!(projects::tag(&r, " WORK ").unwrap().id, w.work);
    assert!(projects::tag(&r, "nothing").is_none());
}

#[test]
fn an_answer_recording_does_not_count_as_a_memo_of_a_tag() {
    let mut w = world();
    let mut answer = memo_record(&mut w.agenda, 3, "Hidden");
    answer.tags = w.agenda.add_ids(&[w.work]).unwrap();
    w.agenda.add_memo(answer).unwrap();
    let chips = projects::chips(&w.read(None));
    assert_eq!(chips.iter().find(|c| c.title == "Work").unwrap().memos, 2);
}

// --- questions -------------------------------------------------------------------------------

#[test]
fn a_question_comes_with_its_pending_change_candidates_and_answer() {
    let w = world();
    let all = questions::all(&w.read(Some(NOW)));
    assert_eq!(all.len(), 1);
    let q = &all[0];
    assert_eq!(q.text, "Which plumber?");
    assert_eq!(q.memo, rec(1));
    assert_eq!(q.memo_title, "Kitchen plans");
    assert_eq!(q.asked, Some(ts(NOW - 100)));
    assert_eq!(q.answer.map(|a| a.id), Some(rec(3)));
    assert!(q.yes_offered, "one candidate of a change");
    assert_eq!(q.candidates.len(), 1);
    assert_eq!(q.candidates[0].title, "Call plumber");
    assert_eq!(q.candidates[0].date, Some(day("2026-10-20")));
    assert!(matches!(
        &q.pending,
        PendingChange::Change { phrase, new_date: Some(date), .. }
            if phrase == "the plumber" && *date == day("2026-11-02")
    ));
    assert_eq!(questions::one(&w.read(None), q.id).as_ref(), Some(q));
}

#[test]
fn a_question_that_is_gone_is_none() {
    let w = world();
    let gone = nota_core::agenda::model::QuestionId::new(40).unwrap();
    assert!(questions::one(&w.read(None), gone).is_none());
}

#[test]
fn questions_are_listed_oldest_first() {
    let mut w = world();
    let text = w.agenda.add_text("Earlier one").unwrap();
    let phrase = w.agenda.add_text("x").unwrap();
    let candidates = w.agenda.add_items(&[]).unwrap();
    w.agenda
        .add_question(|id| Question {
            id,
            memo: rec(5),
            text,
            pending: Pending::Change {
                kind: ChangeKind::Done,
                phrase,
                new_date: None,
                new_clock: None,
                origin: Origin::Unknown,
            },
            candidates,
            answer: None,
            asked: ts(NOW - 500),
            moment: None,
        })
        .unwrap();
    let all = questions::all(&w.read(None));
    let texts: Vec<&str> = all.iter().map(|q| q.text.as_str()).collect();
    assert_eq!(texts, ["Earlier one", "Which plumber?"]);
    assert!(!all[0].yes_offered, "no candidate");
    assert!(all[0].answer.is_none());
}

#[test]
fn the_small_hours_question_reaches_the_page_with_its_two_days_and_no_text() {
    let mut w = world();
    let text = w.agenda.add_text("").unwrap();
    let candidates = w.agenda.add_items(&[]).unwrap();
    w.agenda
        .add_question(|id| Question {
            id,
            memo: rec(5),
            text,
            pending: Pending::Day {
                word: nota_core::agenda::model::DayWord::Tomorrow,
                began: day("2026-11-04"),
                other: day("2026-11-05"),
            },
            candidates,
            answer: None,
            asked: ts(NOW - 500),
            moment: None,
        })
        .unwrap();
    let all = questions::all(&w.read(None));
    let asked = &all[0];
    assert_eq!(asked.text, "");
    assert!(!asked.yes_offered, "YES is for a change");
    assert!(matches!(
        asked.pending,
        PendingChange::Day { began, other, .. }
            if (began, other) == (day("2026-11-04"), day("2026-11-05"))
    ));
    assert_eq!(
        crate::pages::strings::qst_pending(&asked.pending),
        "\"Tomorrow\": Wed 04 Nov or Thu 05 Nov?"
    );
    let question = w.agenda.question(asked.id).expect("the question");
    let line = super::memos::question_line(&w.read(None), question);
    assert_eq!(line.day, Some((day("2026-11-04"), day("2026-11-05"))));
}

#[test]
fn the_rails_count_is_the_waiting_questions() {
    let mut w = world();
    assert_eq!(questions::count(&w.read(None)), 1);
    let text = w.agenda.add_text("Earlier one").unwrap();
    let phrase = w.agenda.add_text("x").unwrap();
    let candidates = w.agenda.add_items(&[]).unwrap();
    w.agenda
        .add_question(|id| Question {
            id,
            memo: rec(5),
            text,
            pending: Pending::Change {
                kind: ChangeKind::Done,
                phrase,
                new_date: None,
                new_clock: None,
                origin: Origin::Unknown,
            },
            candidates,
            answer: None,
            asked: ts(NOW - 500),
            moment: None,
        })
        .unwrap();
    assert_eq!(questions::count(&w.read(None)), 2);
}

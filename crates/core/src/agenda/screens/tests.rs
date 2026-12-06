// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The rows of the screens: groups and their order, the window, the Calendar's day and its
//! neighbours, the detail, Projects, the questions, the Reminder and the workbench.

use super::*;
use crate::agenda::arena::TextRef;
use crate::agenda::model::{
    ChangeId, ChangeKind, ChangeRecord, DayWord, EventId, Fields, MemoRecord, Origin, Pending,
    Question, Reminder, ReminderSpec, ReminderState, Source, Sym, Task, TaskBody,
};
use crate::agenda::tests::capacity::filled;
use crate::battery::BatteryReading;
use crate::date::{Clock, LocalDateTime};
use crate::nav::Rail;
use crate::time::UnixSecs;
use crate::transcribe::session::Glyph;
use crate::transcribe::state::MemoState;
use crate::tz;
use crate::tzdb;

fn date(y: u16, m: u8, d: u8) -> CivilDate {
    CivilDate::new(y, m, d).unwrap()
}

fn clock(h: u8, m: u8) -> Clock {
    Clock::new(h, m).unwrap()
}

fn recording(n: u32) -> RecordingId {
    RecordingId::new(n).unwrap()
}

fn chrome() -> Chrome {
    Chrome {
        battery: BatteryReading::none(),
        web: None,
        rail: Rail::Expanded,
        glyph: Glyph::ABSENT,
    }
}

/// Thursday 2026-10-22 at `h:m`, local, in a zone with no offset.
fn today_at(h: u8, m: u8) -> Moment {
    at(date(2026, 10, 22), h, m)
}

fn at(day: CivilDate, h: u8, m: u8) -> Moment {
    Moment {
        utc: UnixSecs::new(day.days() * 86_400 + i64::from(h) * 3600 + i64::from(m) * 60),
        local: LocalDateTime {
            date: day,
            clock: clock(h, m),
        },
    }
}

fn utc_of(day: CivilDate, h: u8, m: u8) -> i64 {
    at(day, h, m).utc.get()
}

/// What a test puts in a task.
#[derive(Default, Clone, Copy)]
struct Spec<'a> {
    title: &'a str,
    due: Option<(CivilDate, Option<Clock>)>,
    done_at: Option<UnixSecs>,
    done: bool,
    priority: u8,
    project: Option<ProjectId>,
    reminder: Option<ReminderState>,
}

struct Fx {
    agenda: Agenda,
    zone: Sym,
}

impl Fx {
    fn new() -> Fx {
        let mut agenda = Agenda::new();
        let zone = agenda.intern_zone("UTC").unwrap();
        Fx { agenda, zone }
    }

    fn when(&self, due: (CivilDate, Option<Clock>)) -> When {
        When {
            date: due.0,
            clock: due.1,
            zone: self.zone,
        }
    }

    fn task(&mut self, spec: Spec) -> TaskId {
        let title = self.agenda.add_text(spec.title).unwrap();
        let mut body = TaskBody::new(title, spec.project.unwrap_or(ProjectId::INBOX));
        body.due = spec.due.map(|d| self.when(d));
        body.priority = spec.priority;
        if let Some(state) = spec.reminder {
            let mut reminder = Reminder::new(ReminderSpec::Before(10));
            reminder.state = state;
            body.reminders = self.agenda.add_reminders(&[reminder]).unwrap();
        }
        let done = spec.done || spec.done_at.is_some();
        self.agenda
            .add_task(|id| {
                let mut task = Task::new(id, body, Source::Page, UnixSecs::new(1));
                task.done = done;
                task.done_at = spec.done_at;
                task
            })
            .unwrap()
    }

    fn open(&mut self, title: &str, due: Option<(CivilDate, Option<Clock>)>) -> TaskId {
        self.task(Spec {
            title,
            due,
            ..Spec::default()
        })
    }

    fn event(
        &mut self,
        title: &str,
        start: Option<(CivilDate, Option<Clock>)>,
        end: End,
    ) -> EventId {
        let title = self.agenda.add_text(title).unwrap();
        let start = start.map(|s| self.when(s));
        self.agenda
            .add_event(|id| {
                let mut event = Event::new(id, title, Source::Page, UnixSecs::new(1));
                event.start = start;
                event.end = end;
                event
            })
            .unwrap()
    }
}

fn titles(view: &TasksView) -> Vec<&str> {
    view.rows.iter().map(|r| r.title.as_str()).collect()
}

// --- Tasks -------------------------------------------------------------------------------------

/// The Thursday of the tests: groups in order (the overdue ones after the undated), each sorted inside; a done task older than
/// `P_TASKS_DONE_DAYS` is not listed; the headings start at the first row of each group.
#[test]
fn a_task_title_over_the_name_limit_ends_at_a_word() {
    let now = today_at(10, 0);
    let mut fx = Fx::new();
    fx.open(
        "Instagram-Klon-Entwicklung-Planung-Tattoo-App-Neu-Starten",
        None,
    );
    let view = tasks_view(
        &fx.agenda,
        None,
        TasksFilter::All,
        Some(&now),
        0,
        50,
        chrome(),
    );
    assert_eq!(
        titles(&view),
        ["Instagram-Klon-Entwicklung-Planung-\u{2026}"]
    );
}

#[test]
fn tasks_come_in_the_groups_each_in_its_order() {
    let now = today_at(10, 0);
    let mut fx = Fx::new();
    let today = date(2026, 10, 22);
    fx.open("later today", Some((today, Some(clock(17, 0)))));
    fx.open("no date b", None);
    fx.open("far", Some((date(2026, 12, 24), None)));
    fx.open("yesterday", Some((date(2026, 10, 21), Some(clock(9, 0)))));
    fx.open("all day today", Some((today, None)));
    fx.open("morning", Some((today, Some(clock(8, 0)))));
    fx.open("last month", Some((date(2026, 9, 1), None)));
    fx.open("tomorrow", Some((date(2026, 10, 23), None)));
    fx.open("no date a", None);
    for (title, ago) in [
        ("done an hour ago", 3600),
        ("done yesterday", 86_400),
        ("done long ago", 8 * 86_400),
    ] {
        fx.task(Spec {
            title,
            done_at: Some(UnixSecs::new(now.utc.get() - ago)),
            ..Spec::default()
        });
    }

    let view = tasks_view(
        &fx.agenda,
        None,
        TasksFilter::All,
        Some(&now),
        0,
        50,
        chrome(),
    );
    assert_eq!(
        titles(&view),
        [
            "all day today",
            "morning",
            "later today",
            "tomorrow",
            "far",
            "no date b",
            "no date a",
            "last month",
            "yesterday",
            "done an hour ago",
            "done yesterday",
        ]
    );
    let groups: Vec<_> = view
        .rows
        .iter()
        .map(|r| (r.group, r.starts_group))
        .collect();
    assert_eq!(
        groups,
        [
            (TaskGroup::Today, true),
            (TaskGroup::Today, false),
            (TaskGroup::Today, false),
            (TaskGroup::Upcoming, true),
            (TaskGroup::Upcoming, false),
            (TaskGroup::NoDate, true),
            (TaskGroup::NoDate, false),
            (TaskGroup::Overdue, true),
            (TaskGroup::Overdue, false),
            (TaskGroup::Done, true),
            (TaskGroup::Done, false),
        ]
    );
    assert_eq!(view.window.total, 11);
    assert_eq!(view.open, 9, "the open tasks, whatever is listed");
    assert_eq!(view.scope, TasksScope::View(TasksFilter::All));
}

/// The due label: a time for today, `TODAY` for a whole day, a weekday within the week, else a date.
#[test]
fn the_due_label_is_a_time_a_weekday_or_a_date() {
    let today = Some(date(2026, 10, 22));
    let zone = Fx::new().zone;
    let on = |d: CivilDate, c: Option<Clock>| {
        due_label(
            Some(When {
                date: d,
                clock: c,
                zone,
            }),
            today,
        )
    };
    assert_eq!(
        on(date(2026, 10, 22), Some(clock(14, 5))),
        DueLabel::Time(845)
    );
    assert_eq!(on(date(2026, 10, 22), None), DueLabel::Today);
    assert_eq!(
        on(date(2026, 10, 23), None),
        DueLabel::Weekday(date(2026, 10, 23).weekday())
    );
    assert_eq!(
        on(date(2026, 10, 28), Some(clock(9, 0))),
        DueLabel::Weekday(date(2026, 10, 28).weekday())
    );
    assert_eq!(
        on(date(2026, 10, 29), None),
        DueLabel::Date(date(2026, 10, 29))
    );
    assert_eq!(
        on(date(2026, 10, 21), None),
        DueLabel::Date(date(2026, 10, 21))
    );
    assert_eq!(due_label(None, today), DueLabel::None);
}

/// The marks of a row: the priority number, a bell for a reminder still to come, the missed mark;
/// a done task has no bell.
#[test]
fn a_row_carries_priority_bell_and_the_missed_mark() {
    let now = today_at(10, 0);
    let mut fx = Fx::new();
    let plain = Spec {
        title: "plain",
        ..Spec::default()
    };
    fx.task(plain);
    fx.task(Spec {
        title: "urgent",
        priority: 4,
        ..plain
    });
    for (title, state) in [
        ("belled", ReminderState::Pending),
        ("snoozed", ReminderState::Snoozed(UnixSecs::new(5))),
        ("missed", ReminderState::Missed),
        ("dismissed", ReminderState::Dismissed),
    ] {
        fx.task(Spec {
            title,
            reminder: Some(state),
            ..plain
        });
    }

    let view = tasks_view(
        &fx.agenda,
        None,
        TasksFilter::All,
        Some(&now),
        0,
        10,
        chrome(),
    );
    let marks: Vec<_> = view
        .rows
        .iter()
        .map(|r| (r.title.as_str(), r.priority, r.bell, r.missed))
        .collect();
    assert_eq!(
        marks,
        [
            ("plain", 0, false, false),
            ("urgent", 4, false, false),
            ("belled", 0, true, false),
            ("snoozed", 0, true, false),
            ("missed", 0, false, true),
            ("dismissed", 0, false, false),
        ]
    );
    let finished = fx.task(Spec {
        title: "finished",
        done_at: Some(now.utc),
        reminder: Some(ReminderState::Pending),
        ..plain
    });
    let view = tasks_view(
        &fx.agenda,
        None,
        TasksFilter::All,
        Some(&now),
        0,
        10,
        chrome(),
    );
    let row = view.rows.iter().find(|r| r.id == finished).unwrap();
    assert!(row.done && !row.bell);
}

/// Without a clock nothing is overdue or due today: dated tasks are `UPCOMING` by date, and every
/// done task is listed (the clock is not set).
#[test]
fn without_a_moment_dated_tasks_are_upcoming_and_every_done_task_is_listed() {
    let mut fx = Fx::new();
    fx.open("b", Some((date(2026, 10, 25), None)));
    fx.open("a", Some((date(2020, 1, 1), None)));
    fx.open("none", None);
    fx.task(Spec {
        title: "done",
        done_at: Some(UnixSecs::new(1)),
        ..Spec::default()
    });
    let view = tasks_view(&fx.agenda, None, TasksFilter::All, None, 0, 10, chrome());
    assert_eq!(titles(&view), ["a", "b", "none", "done"]);
    assert_eq!(view.rows[0].group, TaskGroup::Upcoming);
    assert_eq!(view.rows[0].due, DueLabel::Date(date(2020, 1, 1)));
}

/// A project's tasks: the same groups, only that project, the header names it.
#[test]
fn a_project_lists_only_its_tasks_and_names_itself() {
    let mut fx = Fx::new();
    let home = fx.agenda.add_project("Home", "", UnixSecs::new(1)).unwrap();
    fx.task(Spec {
        title: "paint",
        project: Some(home),
        ..Spec::default()
    });
    fx.open("elsewhere", None);
    let view = tasks_view(
        &fx.agenda,
        Some(home),
        TasksFilter::All,
        None,
        0,
        10,
        chrome(),
    );
    assert_eq!(titles(&view), ["paint"]);
    assert_eq!(view.scope, TasksScope::Project("Home".into()));
    assert_eq!(view.open, 1);
}

/// Only the visible rows are built, around the cursor, and the cursor stays inside the window;
/// a heading is flagged on the first row of a window that starts inside a group.
#[test]
fn only_the_window_around_the_cursor_is_built() {
    let now = today_at(10, 0);
    let mut fx = Fx::new();
    for n in 0..30 {
        fx.open(&format!("task {n:02}"), None);
    }
    let rows = |cursor| {
        tasks_view(
            &fx.agenda,
            None,
            TasksFilter::All,
            Some(&now),
            cursor,
            5,
            chrome(),
        )
    };
    let top = rows(0);
    assert_eq!(top.rows.len(), 5);
    assert_eq!((top.window.first, top.window.cursor), (0, Some(0)));
    assert!(top.rows[0].starts_group);
    let mid = rows(14);
    assert_eq!((mid.window.first, mid.window.total), (12, 30));
    assert_eq!(mid.rows[2].title, "task 14");
    assert_eq!(mid.window.cursor, Some(14));
    assert!(!mid.rows[0].starts_group, "the heading is above the window");
    let end = rows(29);
    assert_eq!(end.window.first, 25);
    assert_eq!(end.rows.last().unwrap().title, "task 29");
    let past = rows(99);
    assert_eq!(past.window.cursor, Some(29), "the cursor is clamped");
    assert_eq!(
        task_at(&fx.agenda, None, Some(&now), 14),
        Some(mid.rows[2].id)
    );
    assert_eq!(task_at(&fx.agenda, None, Some(&now), 30), None);
}

#[test]
fn no_tasks_is_an_empty_window_without_a_cursor() {
    let fx = Fx::new();
    let view = tasks_view(&fx.agenda, None, TasksFilter::All, None, 3, 5, chrome());
    assert!(view.rows.is_empty());
    assert_eq!(view.window.cursor, None);
    assert_eq!((view.window.total, view.open), (0, 0));
}

// --- Tasks' four views -------------------------------------------------------

/// Thursday 2026-10-22 and the day `n` days on.
fn day_after(n: i64) -> CivilDate {
    date(2026, 10, 22).add_days(n).unwrap()
}

/// One of each kind of task, around the Thursday of the tests.
fn the_four_views_agenda() -> Fx {
    let mut fx = Fx::new();
    let home = fx.agenda.add_project("Home", "", UnixSecs::new(1)).unwrap();
    let done_now = Some(UnixSecs::new(today_at(9, 0).utc.get()));
    for (title, due) in [
        ("overdue", Some(day_after(-1))),
        ("today", Some(day_after(0))),
        ("tomorrow", Some(day_after(1))),
        ("day 7", Some(day_after(i64::from(P_TASKS_WEEK)))),
        ("day 8", Some(day_after(i64::from(P_TASKS_WEEK) + 1))),
        ("no date", None),
    ] {
        fx.open(title, due.map(|d| (d, None)));
    }
    fx.task(Spec {
        title: "home today",
        due: Some((day_after(0), None)),
        project: Some(home),
        ..Spec::default()
    });
    fx.task(Spec {
        title: "home day 8",
        due: Some((day_after(8), None)),
        project: Some(home),
        ..Spec::default()
    });
    fx.task(Spec {
        title: "done today",
        due: Some((day_after(0), None)),
        done_at: done_now,
        ..Spec::default()
    });
    fx
}

fn listed_in(fx: &Fx, filter: TasksFilter, now: Option<&Moment>) -> Vec<String> {
    let view = tasks_view(&fx.agenda, None, filter, now, 0, 20, chrome());
    assert_eq!(view.scope, TasksScope::View(filter));
    assert_eq!(view.window.total, view.rows.len());
    view.rows.iter().map(|r| r.title.clone()).collect()
}

#[test]
fn today_lists_the_open_tasks_overdue_or_due_today_of_every_project() {
    let fx = the_four_views_agenda();
    let now = today_at(10, 0);
    assert_eq!(
        listed_in(&fx, TasksFilter::Today, Some(&now)),
        ["today", "home today", "overdue"],
        "tomorrow, no date and the done task are not due now, the overdue one is last"
    );
}

#[test]
fn week_ends_with_the_seventh_day_after_today_and_has_no_overdue_task() {
    let fx = the_four_views_agenda();
    let now = today_at(23, 59);
    assert_eq!(
        listed_in(&fx, TasksFilter::Week, Some(&now)),
        ["today", "home today", "tomorrow", "day 7"],
        "day 8, no date, the overdue and a done task are out, day 7 is in"
    );
}

/// The `LATE` view lists only the open overdue tasks, the oldest due date first.
#[test]
fn overdue_lists_only_the_open_overdue_tasks_the_oldest_first() {
    let mut fx = the_four_views_agenda();
    fx.open("last week", Some((day_after(-7), None)));
    fx.open("two days ago", Some((day_after(-2), Some(clock(9, 0)))));
    fx.task(Spec {
        title: "done and late",
        due: Some((day_after(-3), None)),
        done_at: Some(UnixSecs::new(today_at(9, 0).utc.get())),
        ..Spec::default()
    });
    let now = today_at(10, 0);
    assert_eq!(
        listed_in(&fx, TasksFilter::Overdue, Some(&now)),
        ["last week", "two days ago", "overdue"],
        "today and later, undated and done tasks are not overdue"
    );
}

#[test]
fn inbox_lists_the_open_tasks_of_the_inbox_project_on_any_date() {
    let fx = the_four_views_agenda();
    let now = today_at(10, 0);
    assert_eq!(
        listed_in(&fx, TasksFilter::Inbox, Some(&now)),
        ["today", "tomorrow", "day 7", "day 8", "no date", "overdue"],
        "the Home project's tasks and the done one are not in it"
    );
}

#[test]
fn all_is_the_groups_with_the_recently_done() {
    let fx = the_four_views_agenda();
    let now = today_at(10, 0);
    let view = tasks_view(
        &fx.agenda,
        None,
        TasksFilter::All,
        Some(&now),
        0,
        20,
        chrome(),
    );
    assert_eq!(view.window.total, 9);
    assert_eq!(view.open, 8, "the done task is listed and not open");
    assert_eq!(
        view.rows.last().map(|r| r.title.as_str()),
        Some("done today")
    );
}

#[test]
fn a_view_counts_what_it_lists_in_its_header() {
    let fx = the_four_views_agenda();
    let now = today_at(10, 0);
    for (filter, open) in [
        (TasksFilter::Today, 3),
        (TasksFilter::Week, 4),
        (TasksFilter::Overdue, 1),
        (TasksFilter::Inbox, 6),
        (TasksFilter::All, 8),
    ] {
        let view = tasks_view(&fx.agenda, None, filter, Some(&now), 0, 20, chrome());
        assert_eq!(view.open, open, "{filter:?}");
        assert!(view.rows.iter().filter(|r| !r.done).count() as u32 <= view.open);
    }
}

#[test]
fn without_a_moment_today_week_and_overdue_list_nothing_and_inbox_and_all_do() {
    let fx = the_four_views_agenda();
    assert!(listed_in(&fx, TasksFilter::Today, None).is_empty());
    assert!(listed_in(&fx, TasksFilter::Week, None).is_empty());
    assert!(listed_in(&fx, TasksFilter::Overdue, None).is_empty());
    assert_eq!(listed_in(&fx, TasksFilter::Inbox, None).len(), 6);
    assert_eq!(listed_in(&fx, TasksFilter::All, None).len(), 9);
}

#[test]
fn a_projects_tasks_have_no_views_whatever_the_filter() {
    let fx = the_four_views_agenda();
    let now = today_at(10, 0);
    let home = fx
        .agenda
        .projects()
        .find(|p| p.id != ProjectId::INBOX)
        .unwrap()
        .id;
    for filter in [
        TasksFilter::Today,
        TasksFilter::Week,
        TasksFilter::Overdue,
        TasksFilter::Inbox,
    ] {
        let view = tasks_view(&fx.agenda, Some(home), filter, Some(&now), 0, 20, chrome());
        assert_eq!(view.scope, TasksScope::Project("Home".into()));
        assert_eq!(titles(&view), ["home today", "home day 8"], "{filter:?}");
    }
}

#[test]
fn the_views_follow_the_chord_in_order_and_name_themselves() {
    let order = [
        TasksFilter::Today,
        TasksFilter::Week,
        TasksFilter::Overdue,
        TasksFilter::Inbox,
        TasksFilter::All,
    ];
    for (at, filter) in order.into_iter().enumerate() {
        assert_eq!(filter.next(), order[(at + 1) % order.len()]);
    }
    assert_eq!(TasksFilter::default(), TasksFilter::Today);
    let words: Vec<_> = order.map(TasksFilter::label).to_vec();
    assert_eq!(
        words,
        [
            Label::Today,
            Label::Week,
            Label::Overdue,
            Label::Inbox,
            Label::All
        ]
    );
}

// --- Calendar ----------------------------------------------------------------------------------

#[test]
fn a_day_lists_all_day_events_first_then_by_start_and_never_the_undated() {
    let day = date(2026, 10, 22);
    let mut fx = Fx::new();
    fx.event("late", Some((day, Some(clock(15, 0)))), End::Length(60));
    fx.event("holiday", Some((day, None)), End::Point);
    fx.event("early", Some((day, Some(clock(9, 30)))), End::Length(30));
    fx.event("undated", None, End::Point);
    fx.event(
        "elsewhen",
        Some((date(2026, 10, 23), Some(clock(9, 0)))),
        End::Point,
    );
    fx.event("quick call", Some((day, Some(clock(12, 0)))), End::Point);

    let events = events_on(&fx.agenda, day);
    let seen: Vec<_> = events
        .iter()
        .map(|e| (e.title.as_str(), e.all_day, e.start_min, e.end_min, e.point))
        .collect();
    assert_eq!(
        seen,
        [
            ("holiday", true, 0, 1440, false),
            ("early", false, 570, 600, false),
            ("quick call", false, 720, 721, true),
            ("late", false, 900, 960, false),
        ]
    );
    assert_eq!(events_on(&fx.agenda, date(2026, 10, 23)).len(), 1);
    assert!(events_on(&fx.agenda, date(2026, 10, 24)).is_empty());
}

/// An event that runs over midnight and an all-day event of several days show on each of their
/// days, marked where they began before the day or go on after it.
#[test]
fn an_event_over_midnight_and_a_trip_show_on_each_day() {
    let mut fx = Fx::new();
    fx.event(
        "night shift",
        Some((date(2026, 10, 22), Some(clock(22, 0)))),
        End::Until {
            date: date(2026, 10, 23),
            clock: Some(clock(6, 0)),
        },
    );
    fx.event(
        "trip",
        Some((date(2026, 10, 22), None)),
        End::Until {
            date: date(2026, 10, 24),
            clock: None,
        },
    );
    let first = events_on(&fx.agenda, date(2026, 10, 22));
    let night = first.iter().find(|e| e.title == "night shift").unwrap();
    assert_eq!((night.start_min, night.end_min), (1320, 1440));
    assert!(!night.began_before && night.ends_after);
    let second = events_on(&fx.agenda, date(2026, 10, 23));
    let night = second.iter().find(|e| e.title == "night shift").unwrap();
    assert_eq!((night.start_min, night.end_min), (0, 360));
    assert!(night.began_before && !night.ends_after);
    let trip = second.iter().find(|e| e.title == "trip").unwrap();
    assert!(trip.all_day && trip.began_before && trip.ends_after);
    assert_eq!(events_on(&fx.agenda, date(2026, 10, 24)).len(), 1);
    assert!(events_on(&fx.agenda, date(2026, 10, 25)).is_empty());
}

#[test]
fn the_hours_are_p_cal_day_widened_to_the_first_start_and_the_last_end() {
    let block = |start: u16, end: u16| DayEvent {
        id: EventId::new(1).unwrap(),
        title: String::new(),
        all_day: false,
        start_min: start,
        end_min: end,
        point: false,
        began_before: false,
        ends_after: false,
    };
    assert_eq!(hours_of(&[]), (8, 18));
    assert_eq!(hours_of(&[block(9 * 60, 10 * 60)]), (8, 18));
    assert_eq!(hours_of(&[block(6 * 60 + 30, 7 * 60)]), (6, 18));
    assert_eq!(hours_of(&[block(17 * 60, 19 * 60 + 1)]), (8, 20));
    assert_eq!(hours_of(&[block(0, 1440)]), (0, 24));
    let mut all_day = block(0, 1440);
    all_day.all_day = true;
    assert_eq!(
        hours_of(&[all_day]),
        (8, 18),
        "an all-day event widens nothing"
    );
}

/// The Calendar opens on the next event that has not ended, or the last when all are past.
#[test]
fn the_calendar_opens_on_the_next_event_or_the_last_one() {
    let day = date(2026, 10, 22);
    let mut fx = Fx::new();
    fx.event("holiday", Some((day, None)), End::Point);
    fx.event("a", Some((day, Some(clock(9, 0)))), End::Length(60));
    fx.event("b", Some((day, Some(clock(14, 0)))), End::Length(60));
    let events = events_on(&fx.agenda, day);
    assert_eq!(events[0].title, "holiday");
    assert_eq!(opening_cursor(&events, Some(8 * 60)), 1);
    assert_eq!(
        opening_cursor(&events, Some(9 * 60 + 30)),
        1,
        "a is still on"
    );
    assert_eq!(opening_cursor(&events, Some(10 * 60)), 2);
    assert_eq!(
        opening_cursor(&events, Some(18 * 60)),
        2,
        "all past: the last"
    );
    assert_eq!(opening_cursor(&events, None), 2);
    assert_eq!(
        opening_cursor(&events[..1], Some(600)),
        0,
        "only an all-day event"
    );
    assert_eq!(opening_cursor(&[], Some(600)), 0);
}

/// B short past the last event goes to the next day with an event, A short before the first to the
/// previous one; days without events are skipped; no wrapping.
#[test]
fn the_neighbour_day_skips_days_without_events_and_does_not_wrap() {
    let mut fx = Fx::new();
    fx.event(
        "a",
        Some((date(2026, 10, 20), Some(clock(9, 0)))),
        End::Point,
    );
    fx.event(
        "b",
        Some((date(2026, 10, 25), Some(clock(9, 0)))),
        End::Point,
    );
    fx.event(
        "trip",
        Some((date(2026, 10, 27), None)),
        End::Until {
            date: date(2026, 10, 29),
            clock: None,
        },
    );
    fx.event("undated", None, End::Point);
    let step = |from, forward| event_day_beyond(&fx.agenda, from, forward);
    assert_eq!(step(date(2026, 10, 22), true), Some(date(2026, 10, 25)));
    assert_eq!(step(date(2026, 10, 22), false), Some(date(2026, 10, 20)));
    assert_eq!(step(date(2026, 10, 25), true), Some(date(2026, 10, 27)));
    assert_eq!(
        step(date(2026, 10, 27), true),
        Some(date(2026, 10, 28)),
        "the trip's days"
    );
    assert_eq!(step(date(2026, 10, 29), true), None, "no wrapping");
    assert_eq!(step(date(2026, 10, 20), false), None);
    assert_eq!(step(date(2026, 10, 28), false), Some(date(2026, 10, 27)));
    assert_eq!(step(date(2026, 10, 30), false), Some(date(2026, 10, 29)));
}

#[test]
fn the_calendar_view_has_the_now_line_only_today_and_counts_the_due_tasks() {
    let day = date(2026, 10, 22);
    let mut fx = Fx::new();
    fx.event("x", Some((day, Some(clock(9, 0)))), End::Length(30));
    fx.open("due", Some((day, None)));
    fx.open("due 2", Some((day, Some(clock(9, 0)))));
    fx.open("other day", Some((date(2026, 10, 23), None)));
    fx.task(Spec {
        title: "done",
        due: Some((day, None)),
        done: true,
        ..Spec::default()
    });
    let now = today_at(10, 5);
    let view = calendar_view(&fx.agenda, day, Some(&now), 7, chrome());
    assert!(view.is_today);
    assert_eq!(view.now_min, Some(605));
    assert_eq!(view.due, 2);
    assert_eq!(view.cursor, Some(0), "clamped to the one event");
    let tomorrow = calendar_view(&fx.agenda, date(2026, 10, 23), Some(&now), 0, chrome());
    assert!(!tomorrow.is_today);
    assert_eq!(tomorrow.now_min, None);
    assert_eq!(tomorrow.due, 1);
    assert_eq!(tomorrow.cursor, None);
    let unset = calendar_view(&fx.agenda, day, None, 0, chrome());
    assert!(!unset.is_today && unset.now_min.is_none());
}

#[test]
fn the_event_detail_says_what_is_set_and_where_the_event_came_from() {
    let mut fx = Fx::new();
    let title = fx.agenda.add_text("Dentist").unwrap();
    let place = fx.agenda.add_text("Main Street 4").unwrap();
    let notes = fx.agenda.add_text("Bring the card").unwrap();
    let people = fx.agenda.add_texts(&["Dr Ana", "Ben"]).unwrap();
    let reminders = fx
        .agenda
        .add_reminders(&[Reminder::new(ReminderSpec::Before(30))])
        .unwrap();
    let zone = fx.zone;
    let id = fx
        .agenda
        .add_event(|id| Event {
            start: Some(When {
                date: date(2026, 10, 22),
                clock: Some(clock(14, 0)),
                zone,
            }),
            end: End::Length(90),
            place,
            notes,
            people,
            reminders,
            ..Event::new(id, title, Source::Memo(recording(7)), UnixSecs::new(1))
        })
        .unwrap();
    let view = event_view(&fx.agenda, id, chrome()).unwrap();
    assert_eq!(view.title, "Dentist");
    assert_eq!(
        view.span,
        EventSpan::Timed {
            date: date(2026, 10, 22),
            start_min: 840,
            end: Some((date(2026, 10, 22), 930)),
        }
    );
    assert_eq!(view.place.as_deref(), Some("Main Street 4"));
    assert_eq!(view.people, ["Dr Ana", "Ben"]);
    assert_eq!(view.notes.as_deref(), Some("Bring the card"));
    assert_eq!(
        view.reminders,
        [ReminderLine {
            when: ReminderWhen::Before(30),
            state: ReminderState::Pending
        }]
    );
    assert_eq!(view.source, ItemSource::Memo(recording(7)));
    assert!(view.has_memo_item());

    let bare = fx.event("Bare", None, End::Point);
    let bare = event_view(&fx.agenda, bare, chrome()).unwrap();
    assert_eq!(bare.span, EventSpan::Undated);
    assert!(bare.place.is_none() && bare.notes.is_none() && bare.people.is_empty());
    assert!(!bare.has_memo_item(), "a page event has no MEMO item");

    let all_day = fx.event("Trip", Some((date(2026, 10, 22), None)), End::Point);
    assert_eq!(
        event_view(&fx.agenda, all_day, chrome()).unwrap().span,
        EventSpan::AllDay {
            first: date(2026, 10, 22),
            last: date(2026, 10, 22)
        }
    );
    assert!(event_view(&fx.agenda, EventId::new(99).unwrap(), chrome()).is_none());
}

// --- Projects ----------------------------------------------------------------------------------

#[test]
fn projects_list_inbox_first_with_the_bar_and_without_the_archived() {
    let mut fx = Fx::new();
    let zoo = fx.agenda.add_project("Zoo", "", UnixSecs::new(1)).unwrap();
    let ark = fx.agenda.add_project("Ark", "", UnixSecs::new(1)).unwrap();
    let old = fx.agenda.add_project("Old", "", UnixSecs::new(1)).unwrap();
    fx.agenda
        .archive_project(old, true, UnixSecs::new(2))
        .unwrap();
    for done in [true, true, true, false, false, false, false] {
        fx.task(Spec {
            title: "t",
            project: Some(ark),
            done,
            ..Spec::default()
        });
    }
    fx.task(Spec {
        title: "all done",
        project: Some(zoo),
        done: true,
        ..Spec::default()
    });
    fx.open("inbox task", None);
    let view = projects_view(&fx.agenda, 0, 10, chrome());
    let rows: Vec<_> = view
        .rows
        .iter()
        .map(|r| (r.title.as_str(), r.done, r.total, r.open, r.segments))
        .collect();
    assert_eq!(
        rows,
        [
            ("Inbox", 0, 1, 1, 0),
            ("Zoo", 1, 1, 0, 10),
            ("Ark", 3, 7, 4, 4),
        ],
        "Inbox first, then by the page's order; 3 of 7 rounds down"
    );
    assert_eq!(project_at(&fx.agenda, 2), Some(ark));
    assert_eq!(project_at(&fx.agenda, 3), None);
    let empty = fx
        .agenda
        .add_project("Empty", "", UnixSecs::new(3))
        .unwrap();
    let last = projects_view(&fx.agenda, 99, 2, chrome());
    assert_eq!(last.rows.last().unwrap().id, empty);
    assert_eq!(last.rows.last().unwrap().segments, 0, "no tasks, no bar");
    assert_eq!(last.window.total, 4);
}

// --- Sub-projects -----------------------------------------------------------

/// `Work` with the sub-projects `Alpha` and `Beta` (and `Home` after them), a task or two in each.
struct Tree {
    fx: Fx,
    work: ProjectId,
    alpha: ProjectId,
    beta: ProjectId,
}

fn tree() -> Tree {
    let mut fx = Fx::new();
    let now = UnixSecs::new(1);
    let work = fx.agenda.add_project("Work", "", now).unwrap();
    let alpha = fx.agenda.add_project("Alpha", "", now).unwrap();
    let beta = fx.agenda.add_project("Beta", "", now).unwrap();
    fx.agenda.add_project("Home", "", now).unwrap();
    fx.agenda.set_parent(alpha, Some(work)).unwrap();
    fx.agenda.set_parent(beta, Some(work)).unwrap();
    for (title, project, done) in [
        ("own open", work, false),
        ("own done", work, true),
        ("alpha open", alpha, false),
        ("beta open", beta, false),
        ("beta done", beta, true),
    ] {
        fx.task(Spec {
            title,
            project: Some(project),
            done,
            ..Spec::default()
        });
    }
    Tree {
        fx,
        work,
        alpha,
        beta,
    }
}

#[test]
fn a_parent_counts_its_own_tasks_and_its_sub_projects_and_they_stand_below_it() {
    let t = tree();
    let view = projects_view(&t.fx.agenda, 0, 10, chrome());
    let rows: Vec<_> = view
        .rows
        .iter()
        .map(|r| {
            (
                r.title.as_str(),
                r.child,
                r.done,
                r.total,
                r.open,
                r.segments,
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("Inbox", false, 0, 0, 0, 0),
            ("Work", false, 2, 5, 3, 4),
            ("Alpha", true, 0, 1, 1, 0),
            ("Beta", true, 1, 2, 1, 5),
            ("Home", false, 0, 0, 0, 0),
        ],
        "the parent counts all five, a sub-project only its own"
    );
    assert_eq!(project_count(&t.fx.agenda), 5);
    assert_eq!(project_at(&t.fx.agenda, 3), Some(t.beta));
}

#[test]
fn an_archived_sub_project_is_neither_listed_nor_counted_and_one_restored_under_an_archived_parent_stands_alone(
) {
    let mut t = tree();
    let at = UnixSecs::new(2);
    t.fx.agenda.archive_project(t.beta, true, at).unwrap();
    let view = projects_view(&t.fx.agenda, 0, 10, chrome());
    let rows: Vec<_> = view
        .rows
        .iter()
        .map(|r| (r.title.as_str(), r.total))
        .collect();
    assert_eq!(
        rows,
        [("Inbox", 0), ("Work", 3), ("Alpha", 1), ("Home", 0)],
        "Beta's two tasks are not Work's now"
    );
    t.fx.agenda.archive_project(t.work, true, at).unwrap();
    t.fx.agenda
        .archive_project(t.alpha, false, UnixSecs::new(3))
        .unwrap();
    let view = projects_view(&t.fx.agenda, 0, 10, chrome());
    let rows: Vec<_> = view
        .rows
        .iter()
        .map(|r| (r.title.as_str(), r.child))
        .collect();
    assert_eq!(
        rows,
        [("Inbox", false), ("Alpha", false), ("Home", false)],
        "a live sub-project of an archived parent is a top-level row"
    );
}

#[test]
fn the_sub_projects_keep_their_own_order_whatever_order_they_were_put_under_a_parent() {
    let mut t = tree();
    t.fx.agenda
        .add_project("Zed", "", UnixSecs::new(4))
        .unwrap();
    let now = UnixSecs::new(5);
    let gamma = t.fx.agenda.add_project("Gamma", "", now).unwrap();
    let delta = t.fx.agenda.add_project("Delta", "", now).unwrap();
    t.fx.agenda.set_parent(delta, Some(t.work)).unwrap();
    t.fx.agenda.set_parent(gamma, Some(t.work)).unwrap();
    let view = projects_view(&t.fx.agenda, 0, 10, chrome());
    let titles: Vec<_> = view.rows.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(
        titles,
        ["Inbox", "Work", "Alpha", "Beta", "Gamma", "Delta", "Home", "Zed"],
        "children in their own order (Gamma was made first), not in the order they were put under"
    );
}

#[test]
fn a_parent_lists_its_own_tasks_then_each_sub_projects_under_its_name() {
    let t = tree();
    let view = tasks_view(
        &t.fx.agenda,
        Some(t.work),
        TasksFilter::All,
        None,
        0,
        10,
        chrome(),
    );
    assert_eq!(
        titles(&view),
        [
            "own open",
            "own done",
            "alpha open",
            "beta open",
            "beta done"
        ]
    );
    let marks: Vec<_> = view
        .rows
        .iter()
        .map(|r| (r.starts_group, r.under.as_deref()))
        .collect();
    assert_eq!(
        marks,
        [
            (true, None),
            (true, None),
            (true, Some("Alpha")),
            (true, Some("Beta")),
            (false, Some("Beta")),
        ],
        "own tasks keep their groups' headings; a section has one heading, its name"
    );
    assert_eq!(view.open, 3);
    assert_eq!(view.scope, TasksScope::Project("Work".to_string()));
}

#[test]
fn a_window_inside_a_sub_projects_section_still_knows_its_name() {
    let t = tree();
    let view = tasks_view(
        &t.fx.agenda,
        Some(t.work),
        TasksFilter::All,
        None,
        4,
        2,
        chrome(),
    );
    assert_eq!(titles(&view), ["beta open", "beta done"]);
    assert!(view.rows.iter().all(|r| r.under.as_deref() == Some("Beta")));
    assert!(!view.rows[1].starts_group);
}

#[test]
fn a_sub_project_and_a_project_without_any_list_only_their_own_tasks() {
    let t = tree();
    let alpha = tasks_view(
        &t.fx.agenda,
        Some(t.alpha),
        TasksFilter::All,
        None,
        0,
        10,
        chrome(),
    );
    assert_eq!(titles(&alpha), ["alpha open"]);
    assert_eq!(alpha.rows[0].under, None);
    let all = tasks_view(&t.fx.agenda, None, TasksFilter::All, None, 0, 10, chrome());
    assert_eq!(all.rows.len(), 5);
    assert!(all.rows.iter().all(|r| r.under.is_none()));
}

#[test]
fn the_cursor_and_position_of_a_parents_list_follow_its_sections() {
    let t = tree();
    let order = TaskOrder::build(&t.fx.agenda, Some(t.work), TasksFilter::All, None);
    assert_eq!(order.len(), 5);
    let beta_open = order.at(3).unwrap();
    assert_eq!(order.position(beta_open), Some(3));
    assert_eq!(
        t.fx.agenda.task(beta_open).unwrap().body.project,
        t.beta,
        "the fourth row is Beta's"
    );
}

// --- Questions ---------------------------------------------------------------------------------

fn ask(
    fx: &mut Fx,
    memo: u32,
    text: &str,
    asked: i64,
    pending: Pending,
    candidates: &[ItemRef],
) -> QuestionId {
    let text = fx.agenda.add_text(text).unwrap();
    let candidates = fx.agenda.add_items(candidates).unwrap();
    fx.agenda
        .add_question(|id| Question {
            id,
            memo: recording(memo),
            text,
            pending,
            candidates,
            answer: None,
            asked: UnixSecs::new(asked),
            moment: None,
        })
        .unwrap()
}

fn change(kind: ChangeKind) -> Pending {
    Pending::Change {
        kind,
        phrase: TextRef::EMPTY,
        new_date: Some(date(2026, 10, 30)),
        new_clock: Some(clock(16, 0)),
        origin: Origin::Explicit,
    }
}

#[test]
fn questions_are_listed_oldest_first_with_the_day_asked_and_an_empty_text_stays_empty() {
    let mut fx = Fx::new();
    let asked = utc_of(date(2026, 10, 22), 9, 0);
    let newer = ask(
        &mut fx,
        2,
        "Which one?",
        asked,
        change(ChangeKind::Done),
        &[],
    );
    let asked = utc_of(date(2026, 10, 20), 9, 0);
    let older = ask(&mut fx, 1, "", asked, change(ChangeKind::Done), &[]);
    let rule = tzdb::lookup("Europe/Berlin").unwrap();
    let view = questions_view(&fx.agenda, &rule, 0, 5, chrome());
    assert_eq!(
        view.rows.iter().map(|r| r.id).collect::<Vec<_>>(),
        [older, newer]
    );
    assert_eq!(view.rows[0].text, None, "the device words it");
    assert_eq!(view.rows[1].text.as_deref(), Some("Which one?"));
    assert_eq!(view.rows[0].asked, Some(date(2026, 10, 20)));
    assert_eq!(question_at(&fx.agenda, 1), Some(newer));
    assert_eq!(question_at(&fx.agenda, 2), None);
}

#[test]
fn a_question_has_numbered_candidates_and_its_items_follow_the_answer_and_the_offer() {
    let mut fx = Fx::new();
    let a = fx.open("Call Ana", Some((date(2026, 10, 23), Some(clock(10, 0)))));
    let b = fx.open("Call Ben", None);
    let gone = fx.open("Call Carl", None);
    let meet = fx.event(
        "Call",
        Some((date(2026, 10, 24), Some(clock(9, 0)))),
        End::Point,
    );
    let candidates = [
        ItemRef::Task(a),
        ItemRef::Task(gone),
        ItemRef::Task(b),
        ItemRef::Event(meet),
    ];
    let q = ask(
        &mut fx,
        3,
        "Which call?",
        10,
        change(ChangeKind::RescheduleTask),
        &candidates,
    );
    fx.agenda.remove_task(gone);

    let view = question_view(&fx.agenda, q, AnswerState::None, 0, chrome()).unwrap();
    let numbered: Vec<_> = view
        .candidates
        .iter()
        .map(|c| (c.number, c.title.as_str(), c.is_event, c.minute))
        .collect();
    assert_eq!(
        numbered,
        [
            (1, "Call Ana", false, Some(600)),
            (3, "Call Ben", false, None),
            (4, "Call", true, Some(540)),
        ],
        "an item that is gone leaves its number unused, so \"the second\" stays what the model saw"
    );
    assert_eq!(
        view.pending,
        PendingView::Change {
            kind: ChangeKind::RescheduleTask,
            new_date: Some(date(2026, 10, 30)),
            new_minute: Some(960),
        }
    );
    assert_eq!(
        view.items,
        [QuestionItem::Answer, QuestionItem::Drop],
        "no YES with several"
    );
    let waiting = question_view(&fx.agenda, q, AnswerState::Waiting, 9, chrome()).unwrap();
    assert_eq!(waiting.items, [QuestionItem::Play, QuestionItem::Drop]);
    assert_eq!(waiting.cursor, 1, "clamped");
    let failed = question_view(&fx.agenda, q, AnswerState::Failed, 0, chrome()).unwrap();
    assert_eq!(failed.items[0], QuestionItem::Answer);

    let one = ask(
        &mut fx,
        3,
        "This one?",
        11,
        change(ChangeKind::Done),
        &[ItemRef::Task(a)],
    );
    let one = question_view(&fx.agenda, one, AnswerState::None, 0, chrome()).unwrap();
    assert_eq!(
        one.items,
        [QuestionItem::Answer, QuestionItem::Yes, QuestionItem::Drop],
        "YES is offered for exactly one candidate"
    );
    let missing = QuestionId::new(99).unwrap();
    assert!(question_view(&fx.agenda, missing, AnswerState::None, 0, chrome()).is_none());
}

#[test]
fn a_series_and_a_reminder_question_name_their_item() {
    let mut fx = Fx::new();
    let title = fx.agenda.add_text("Water the cactus").unwrap();
    let series = ask(
        &mut fx,
        1,
        "Until when?",
        1,
        Pending::Series {
            task: TaskBody::new(title, ProjectId::INBOX),
            rule: None,
        },
        &[],
    );
    let task = fx.open("Pay rent", None);
    let reminder = ask(
        &mut fx,
        1,
        "At what time?",
        2,
        Pending::Reminder {
            item: ItemRef::Task(task),
            phrase: TextRef::EMPTY,
        },
        &[],
    );
    let series = question_view(&fx.agenda, series, AnswerState::None, 0, chrome()).unwrap();
    assert_eq!(
        series.pending,
        PendingView::Series {
            title: "Water the cactus".into()
        }
    );
    let reminder = question_view(&fx.agenda, reminder, AnswerState::None, 0, chrome()).unwrap();
    assert_eq!(
        reminder.pending,
        PendingView::Reminder {
            title: "Pay rent".into()
        }
    );
}

#[test]
fn the_small_hours_question_is_worded_by_the_screen_from_the_two_days() {
    let mut fx = Fx::new();
    let task = fx.open("Call Lambert", Some((date(2026, 11, 4), None)));
    let pending = Pending::Day {
        word: DayWord::Tomorrow,
        began: date(2026, 11, 4),
        other: date(2026, 11, 5),
    };
    let id = ask(&mut fx, 1, "", 1, pending, &[ItemRef::Task(task)]);
    let ask = DayAsk {
        word: DayWord::Tomorrow,
        began: date(2026, 11, 4),
        other: date(2026, 11, 5),
    };
    let view = question_view(&fx.agenda, id, AnswerState::None, 0, chrome()).unwrap();
    assert_eq!(
        (view.text.as_deref(), view.pending),
        (None, PendingView::Day(ask))
    );
    assert_eq!(view.candidates.len(), 1);
    let rule = tzdb::lookup("Europe/Berlin").unwrap();
    let list = questions_view(&fx.agenda, &rule, 0, 5, chrome());
    assert_eq!(list.rows[0].day, Some(ask));
    assert_eq!(list.rows[0].text, None);
    assert!(
        !question_items(&fx.agenda, id, AnswerState::None).contains(&QuestionItem::Yes),
        "YES is for a change"
    );
}

// --- Reminder ----------------------------------------------------------------------------------

#[test]
fn the_reminder_names_its_item_its_time_and_its_place_among_several() {
    let berlin = tzdb::lookup("Europe/Berlin").unwrap();
    let mut fx = Fx::new();
    let task = fx.open("Pay rent", Some((date(2026, 10, 22), Some(clock(15, 0)))));
    let title = fx.agenda.add_text("Dentist").unwrap();
    let place = fx.agenda.add_text("Main Street").unwrap();
    let zone = fx.zone;
    let event = fx
        .agenda
        .add_event(|id| Event {
            place,
            start: Some(When {
                date: date(2026, 10, 22),
                clock: Some(clock(14, 30)),
                zone,
            }),
            ..Event::new(id, title, Source::Page, UnixSecs::new(1))
        })
        .unwrap();
    // 12:00 UTC is 14:00 in Berlin in October (summer time)
    let at = tz::unix_from_civil(&crate::time::LocalTime::new(2026, 10, 22, 12, 0, 0).unwrap());
    let item = ItemRef::Task(task);
    let view = reminder_view(&fx.agenda, item, at, (1, 2), &berlin, chrome()).unwrap();
    assert!(!view.event);
    assert_eq!(view.title, "Pay rent");
    assert_eq!(view.at, Some((date(2026, 10, 22), 840)));
    assert_eq!(
        (view.date, view.minute, view.place.clone()),
        (Some(date(2026, 10, 22)), Some(900), None)
    );
    assert!(view.several());
    let item = ItemRef::Event(event);
    let view = reminder_view(&fx.agenda, item, at, (2, 2), &berlin, chrome()).unwrap();
    assert!(view.event && view.place.as_deref() == Some("Main Street"));
    let one = reminder_view(&fx.agenda, item, at, (1, 1), &berlin, chrome()).unwrap();
    assert!(!one.several(), "`1/2` only when several are due");
    fx.agenda.remove_task(task);
    let gone = ItemRef::Task(task);
    assert!(reminder_view(&fx.agenda, gone, at, (1, 1), &berlin, chrome()).is_none());
}

// --- Workbench ---------------------------------------------------------------------------------

struct Memo {
    tasks: Vec<TaskId>,
    event: EventId,
    change: ChangeId,
    asked: QuestionId,
}

/// A memo with a result: two tasks, one event, one applied change, one change held as a question.
fn organised(fx: &mut Fx, memo: u32) -> Memo {
    let rec = recording(memo);
    let tasks: Vec<_> = ["Buy milk", "Call Ana"]
        .into_iter()
        .map(|t| {
            let title = fx.agenda.add_text(t).unwrap();
            let body = TaskBody::new(title, ProjectId::INBOX);
            fx.agenda
                .add_task(|id| Task::new(id, body, Source::Memo(rec), UnixSecs::new(1)))
                .unwrap()
        })
        .collect();
    let event = fx.event(
        "Dinner",
        Some((date(2026, 10, 25), Some(clock(19, 0)))),
        End::Point,
    );
    let item = fx.open("Pay rent", None);
    let title = fx.agenda.add_text("Pay rent").unwrap();
    let change = fx
        .agenda
        .add_change(|id| ChangeRecord {
            id,
            memo: rec,
            kind: ChangeKind::Done,
            item: ItemRef::Task(item),
            title,
            phrase: TextRef::EMPTY,
            before: Fields::Done {
                done: false,
                done_at: None,
            },
            after: Fields::Done {
                done: true,
                done_at: Some(UnixSecs::new(5)),
            },
            at: UnixSecs::new(5),
            stamp: UnixSecs::new(5),
            undone: false,
        })
        .unwrap();
    let asked = ask(fx, memo, "Which?", 1, change_pending(), &[]);
    let result = MemoRecord {
        memo: rec,
        title: fx.agenda.add_text("Errands").unwrap(),
        summary: fx
            .agenda
            .add_texts(&["Milk and Ana", "Dinner on Sunday"])
            .unwrap(),
        tags: Default::default(),
        people: Default::default(),
        projects: Default::default(),
        tasks: fx.agenda.add_ids(&tasks).unwrap(),
        events: fx.agenda.add_ids(&[event]).unwrap(),
        changes: fx.agenda.add_ids(&[change]).unwrap(),
        notes: Default::default(),
        model: fx.agenda.intern_model("m").unwrap(),
        schema: 1,
        at: UnixSecs::new(1),
        usage: None,
    };
    fx.agenda.add_memo(result).unwrap();
    Memo {
        tasks,
        event,
        change,
        asked,
    }
}

fn change_pending() -> Pending {
    Pending::Change {
        kind: ChangeKind::Reopen,
        phrase: TextRef::EMPTY,
        new_date: None,
        new_clock: None,
        origin: Origin::Unknown,
    }
}

fn bench(memo: u32) -> BenchInput {
    BenchInput {
        subject: Subject {
            id: recording(memo),
            recorded_at: None,
            tz: tz::UTC,
        },
        title: format!("Memo {memo:03}"),
        length_secs: 61,
        play: PlayState::Stopped,
        elapsed_secs: 0,
        preview: Preview::State(MemoState::NotQueued),
    }
}

#[test]
fn a_memo_without_a_result_has_the_preview_and_only_play_and_delete() {
    let fx = Fx::new();
    let view = workbench_view(
        Some(&fx.agenda),
        bench(4),
        None,
        Stop::Play.into(),
        chrome(),
    );
    assert_eq!(view.title, "Memo 004");
    assert!(view.pills.is_empty());
    assert_eq!(
        view.panel,
        Panel::Preview(Preview::State(MemoState::NotQueued))
    );
    assert_eq!(
        bench_places(Some(&fx.agenda), recording(4)),
        [Bench::Main(Stop::Play), Bench::Main(Stop::Delete)]
    );
    let unloaded = workbench_view(None, bench(4), None, Stop::Delete.into(), chrome());
    assert!(unloaded.pills.is_empty() && matches!(unloaded.panel, Panel::Preview(_)));
    assert_eq!(
        bench_places(None, recording(4)),
        [Bench::Main(Stop::Play), Bench::Main(Stop::Delete)]
    );
}

/// A memo that made nothing for an item says why under its summary, and only that
/// note: the cuts and drops stay on the page.
#[test]
fn the_summary_ends_with_the_already_on_the_list_notes_and_no_other() {
    let mut fx = Fx::new();
    organised(&mut fx, 5);
    let notes = fx
        .agenda
        .add_texts(&[
            "Text cut to its limit",
            "Already on the list: Buy milk",
            "No task found for \"the rent\"",
        ])
        .unwrap();
    fx.agenda.memo_mut(recording(5)).unwrap().notes = notes;
    let view = workbench_view(
        Some(&fx.agenda),
        bench(5),
        None,
        Stop::Play.into(),
        chrome(),
    );
    assert_eq!(
        view.panel,
        Panel::Summary(vec![
            "Milk and Ana".into(),
            "Dinner on Sunday".into(),
            "Already on the list: Buy milk".into()
        ])
    );
}

/// `PLAY`, each pill followed by its items, `DELETE`; the panel is the summary on `PLAY` and
/// `DELETE` and the pill's list on the pill and its items.
#[test]
fn the_workbench_walks_play_then_each_pill_with_its_items_then_delete() {
    let mut fx = Fx::new();
    let made = organised(&mut fx, 5);
    let places = bench_places(Some(&fx.agenda), recording(5));
    assert_eq!(
        places,
        [
            Bench::Main(Stop::Play),
            Bench::Main(Stop::Pill(Pill::Tasks)),
            Bench::List(Pill::Tasks, 0),
            Bench::List(Pill::Tasks, 1),
            Bench::Main(Stop::Pill(Pill::Events)),
            Bench::List(Pill::Events, 0),
            Bench::Main(Stop::Pill(Pill::Changes)),
            Bench::List(Pill::Changes, 0),
            Bench::List(Pill::Changes, 1),
            Bench::Main(Stop::Delete),
        ]
    );
    let now = today_at(9, 0);
    let on = |at: Bench| workbench_view(Some(&fx.agenda), bench(5), Some(&now), at, chrome());
    let play = on(Bench::Main(Stop::Play));
    assert_eq!(play.title, "Errands", "the generated title");
    assert_eq!(
        play.pills,
        [(Pill::Tasks, 2), (Pill::Events, 1), (Pill::Changes, 2)]
    );
    assert_eq!(
        play.panel,
        Panel::Summary(vec!["Milk and Ana".into(), "Dinner on Sunday".into()])
    );
    assert_eq!(on(Bench::Main(Stop::Delete)).panel, play.panel);
    let Panel::Tasks(tasks) = on(Bench::List(Pill::Tasks, 1)).panel else {
        panic!("the tasks")
    };
    assert_eq!(tasks.iter().map(|t| t.id).collect::<Vec<_>>(), made.tasks);
    let Panel::Events(events) = on(Bench::Main(Stop::Pill(Pill::Events))).panel else {
        panic!("the events")
    };
    assert_eq!((events[0].id, events[0].minute), (made.event, Some(1140)));
    let Panel::Changes(changes) = on(Bench::Main(Stop::Pill(Pill::Changes))).panel else {
        panic!("the changes")
    };
    assert_eq!(
        changes[0].what,
        ChangeWhat::Applied {
            id: made.change,
            undone: false
        }
    );
    assert_eq!(changes[0].title, "Pay rent");
    assert_eq!(
        changes[1].what,
        ChangeWhat::Asked(made.asked),
        "a change waiting as a question"
    );
}

/// The shorts wrap on each level : the main stops `PLAY`, the pills,
/// `DELETE` are one ring, the items of one pill another; B long on a pill says `OPEN`.
#[test]
fn the_shorts_wrap_on_the_main_stops_and_on_each_pills_items() {
    let mut fx = Fx::new();
    organised(&mut fx, 5);
    let places = bench_places(Some(&fx.agenda), recording(5));
    let index = |at: Bench| places.iter().position(|p| *p == at).expect("a place");
    let main = |stop| Bench::Main(stop);
    let ring = [
        main(Stop::Play),
        main(Stop::Pill(Pill::Tasks)),
        main(Stop::Pill(Pill::Events)),
        main(Stop::Pill(Pill::Changes)),
        main(Stop::Delete),
    ];
    for (i, here) in ring.iter().enumerate() {
        let next = ring[(i + 1) % ring.len()];
        let before = ring[(i + ring.len() - 1) % ring.len()];
        assert_eq!(
            bench_step(&places, index(*here), true),
            index(next),
            "{here:?}"
        );
        assert_eq!(
            bench_step(&places, index(*here), false),
            index(before),
            "{here:?}"
        );
    }
    let tasks = [Bench::List(Pill::Tasks, 0), Bench::List(Pill::Tasks, 1)];
    assert_eq!(bench_step(&places, index(tasks[0]), true), index(tasks[1]));
    assert_eq!(bench_step(&places, index(tasks[1]), true), index(tasks[0]));
    assert_eq!(bench_step(&places, index(tasks[0]), false), index(tasks[1]));
    let lone = Bench::List(Pill::Events, 0);
    assert_eq!(bench_step(&places, index(lone), true), index(lone));
    assert_eq!(bench_step(&places, index(lone), false), index(lone));
    let pill = main(Stop::Pill(Pill::Tasks));
    assert_eq!(
        bench_action(&fx.agenda, recording(5), pill),
        Action::Is(Label::Open)
    );
    assert_eq!(pill.pill(), Bench::List(Pill::Tasks, 1).pill());
}

/// A pill whose items are gone has no pill (a count of zero is not shown), and a deleted task is
/// skipped.
#[test]
fn a_pill_with_nothing_left_is_not_shown() {
    let mut fx = Fx::new();
    let made = organised(&mut fx, 5);
    fx.agenda.remove_event(made.event);
    fx.agenda.remove_task(made.tasks[0]);
    assert_eq!(
        pills_of(&fx.agenda, recording(5)),
        [(Pill::Tasks, 1), (Pill::Changes, 2)]
    );
    let at = Bench::Main(Stop::Pill(Pill::Events));
    let view = workbench_view(Some(&fx.agenda), bench(5), None, at, chrome());
    assert!(
        matches!(view.panel, Panel::Summary(_)),
        "a stop on a pill that is gone shows the summary"
    );
}

// --- undated events and the Calendar's walk --------------------------------------------

/// An event whose date was dropped is in no day: it is in the separate list, in id order, with the
/// window around the cursor.
#[test]
fn undated_events_are_their_own_list_in_id_order_and_in_no_day() {
    let day = date(2026, 10, 22);
    let mut fx = Fx::new();
    let first = fx.event("Dated", Some((day, Some(clock(9, 0)))), End::Point);
    let a = fx.event("Maybe the dentist", None, End::Point);
    let b = fx.event("Some party", None, End::Point);
    let c = fx.event("A train", None, End::Point);
    assert_eq!(
        (undated_count(&fx.agenda), undated_at(&fx.agenda, 1)),
        (3, Some(b))
    );
    assert_eq!(undated_at(&fx.agenda, 3), None);
    assert_ne!(Some(first), undated_at(&fx.agenda, 0));

    let view = undated_view(&fx.agenda, 0, 2, chrome());
    let titles: Vec<_> = view.rows.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(titles, ["Maybe the dentist", "Some party"]);
    assert_eq!(view.rows[0].id, a);
    assert_eq!(
        view.window,
        Window {
            first: 0,
            total: 3,
            cursor: Some(0)
        }
    );
    assert!(!view.alone, "three rows");
    let last = undated_view(&fx.agenda, 2, 2, chrome());
    assert_eq!(last.rows.last().map(|r| r.id), Some(c));
    assert_eq!((last.window.first, last.window.cursor), (1, Some(2)));
    let beyond = undated_view(&fx.agenda, 99, 2, chrome());
    assert_eq!(
        beyond.window.cursor,
        Some(2),
        "the cursor is put inside the list"
    );

    assert!(events_on(&fx.agenda, day).iter().all(|e| e.id == first));
    let none = undated_view(&Fx::new().agenda, 0, 5, chrome());
    assert!(none.rows.is_empty() && none.window.cursor.is_none());
}

/// A single undated row with no day to go back to has nowhere to walk to.
#[test]
fn a_lone_undated_row_is_alone_only_without_any_day_with_an_event() {
    let mut fx = Fx::new();
    fx.event("Maybe", None, End::Point);
    assert!(undated_view(&fx.agenda, 0, 5, chrome()).alone);
    fx.event("Dated", Some((date(2026, 10, 22), None)), End::Point);
    assert!(!undated_view(&fx.agenda, 0, 5, chrome()).alone);
}

/// A trip's last day, or the end of a night over midnight, is the last day with an event.
#[test]
fn the_last_event_day_is_where_the_last_event_ends() {
    let mut fx = Fx::new();
    assert_eq!(last_event_day(&fx.agenda), None);
    fx.event("Undated", None, End::Point);
    assert_eq!(
        last_event_day(&fx.agenda),
        None,
        "undated events have no day"
    );
    fx.event(
        "Lunch",
        Some((date(2026, 10, 22), Some(clock(12, 0)))),
        End::Length(60),
    );
    assert_eq!(last_event_day(&fx.agenda), Some(date(2026, 10, 22)));
    fx.event(
        "Trip",
        Some((date(2026, 10, 20), None)),
        End::Until {
            date: date(2026, 10, 25),
            clock: None,
        },
    );
    assert_eq!(last_event_day(&fx.agenda), Some(date(2026, 10, 25)));
    fx.event(
        "Night train",
        Some((date(2026, 10, 25), Some(clock(22, 30)))),
        End::Length(9 * 60),
    );
    assert_eq!(last_event_day(&fx.agenda), Some(date(2026, 10, 26)));
}

/// The undated list is somewhere to go from the last day (B short), so it takes the labels'
/// `still` and `alone` away; without it the walk is as before.
#[test]
fn the_calendar_walk_counts_the_undated_list_as_somewhere_to_go() {
    let day = date(2026, 10, 22);
    let mut fx = Fx::new();
    assert_eq!(
        calendar_walk(&fx.agenda, day, 0),
        (true, false),
        "nothing at all"
    );
    fx.event("Lunch", Some((day, Some(clock(12, 0)))), End::Point);
    assert_eq!(
        calendar_walk(&fx.agenda, day, 1),
        (false, true),
        "one event, alone"
    );
    assert_eq!(
        calendar_walk(&fx.agenda, date(2026, 10, 23), 0),
        (false, false),
        "a day before one"
    );
    fx.event("Maybe", None, End::Point);
    assert_eq!(
        calendar_walk(&fx.agenda, day, 1),
        (false, false),
        "the list is beyond"
    );
    assert_eq!(
        calendar_walk(&fx.agenda, date(2026, 10, 30), 0),
        (false, false)
    );
    let mut only_undated = Fx::new();
    only_undated.event("Maybe", None, End::Point);
    assert_eq!(calendar_walk(&only_undated.agenda, day, 0), (false, false));

    let view = calendar_view(&fx.agenda, day, None, 0, chrome());
    assert_eq!((view.still, view.alone), (false, false));
    let plain = Fx::new();
    let empty = calendar_view(&plain.agenda, day, None, 0, chrome());
    assert_eq!((empty.still, empty.alone), (true, false));
}

// --- at P_CAPACITY -----------------------------------------------------------------------------

/// A full agenda builds each list screen from a window and not from the whole list.
#[test]
fn a_full_agenda_builds_only_the_visible_rows() {
    let (agenda, ..) = filled();
    let now = today_at(9, 0);
    let started = std::time::Instant::now();
    let tasks = tasks_view(
        &agenda,
        None,
        TasksFilter::All,
        Some(&now),
        1_000,
        6,
        chrome(),
    );
    let projects = projects_view(&agenda, 50, 6, chrome());
    let calendar = calendar_view(&agenda, date(2026, 12, 5), Some(&now), 0, chrome());
    let spent = started.elapsed();
    eprintln!("the three views of a full agenda: {spent:?}");
    assert_eq!(tasks.rows.len(), 6);
    assert_eq!(tasks.window.total, agenda.tasks().len());
    assert_eq!(projects.rows.len(), 6);
    assert_eq!(
        projects.window.total,
        agenda.projects().filter(|p| !p.archived).count()
    );
    assert!(!calendar.events.is_empty());
    assert!(spent < std::time::Duration::from_secs(2), "{spent:?}");
}

/// Tasks and Projects at `P_CAPACITY` (2 000 tasks, 100 projects): the
/// view of a window, the label's row lookup and the view of the other end of the list, in
/// microseconds. The draw is `nota-ui-snapshots`'
/// `render_us_lists`.
#[test]
fn the_tasks_and_projects_views_of_a_full_agenda_are_timed() {
    use std::time::{Duration, Instant};

    use crate::params::P_CAPACITY;

    const RUNS: usize = 101;
    let (full, ..) = filled();
    let now = today_at(9, 0);
    let median = |work: &dyn Fn()| {
        let mut times: Vec<Duration> = (0..RUNS)
            .map(|_| {
                let started = Instant::now();
                work();
                started.elapsed()
            })
            .collect();
        times.sort();
        times[RUNS / 2]
    };
    let tasks = |cursor| {
        median(&|| {
            let view = tasks_view(
                &full,
                None,
                TasksFilter::All,
                Some(&now),
                cursor,
                5,
                chrome(),
            );
            assert_eq!(view.window.total, P_CAPACITY.tasks as usize);
            task_row(&full, None, Some(&now), cursor);
        })
    };
    let projects = |cursor| {
        median(&|| {
            let view = projects_view(&full, cursor, 5, chrome());
            assert_eq!(view.window.total, P_CAPACITY.projects as usize + 1);
        })
    };
    let (first, middle, last) = (tasks(0), tasks(1_000), tasks(1_999));
    let (projects_first, projects_last) = (projects(0), projects(100));
    eprintln!(
        "tasks view + label row at P_CAPACITY (host, median of {RUNS}): first {first:?}, middle {middle:?}, last {last:?}; projects view: first {projects_first:?}, last {projects_last:?}"
    );
    for spent in [first, middle, last, projects_first, projects_last] {
        assert!(spent < Duration::from_millis(5), "{spent:?}");
    }
}

/// The workbench of a memo is built from the memo's own items, so a full agenda costs no more than
/// a small one: the stops, the view of each stop and the label's action, timed at
/// `P_CAPACITY`. The draw is `nota-ui-snapshots`' `render_us`.
#[test]
fn the_workbench_of_a_memo_in_a_full_agenda_costs_what_its_own_items_cost() {
    use std::time::{Duration, Instant};

    use crate::params::P_CAPACITY;

    const RUNS: usize = 301;
    let (full, ..) = filled();
    let mut small = Fx::new();
    organised(&mut small, 5);
    let now = today_at(9, 0);
    let memo = P_CAPACITY.memos / 2;
    let median = |agenda: &Agenda, memo: u32| {
        let at = |place| {
            let view = workbench_view(Some(agenda), bench(memo), Some(&now), place, chrome());
            bench_action(agenda, recording(memo), place);
            view
        };
        let mut times: Vec<Duration> = (0..RUNS)
            .map(|_| {
                let started = Instant::now();
                let places = bench_places(Some(agenda), recording(memo));
                for place in [
                    Bench::Main(Stop::Play),
                    Bench::List(Pill::Tasks, 1),
                    Bench::List(Pill::Events, 0),
                ] {
                    assert!(places.contains(&place), "{place:?}");
                    assert_eq!(at(place).bench, place);
                }
                started.elapsed()
            })
            .collect();
        times.sort();
        times[RUNS / 2]
    };
    let (in_full, in_small) = (median(&full, memo), median(&small.agenda, 5));
    eprintln!(
        "workbench build, 3 stops (host, median of {RUNS}): {in_full:?} in an agenda of {} memos, {in_small:?} in one of 1",
        full.memos().len()
    );
    assert_eq!(full.memos().len(), P_CAPACITY.memos as usize);
    assert!(in_full < Duration::from_millis(5), "{in_full:?}");
}

/// The Calendar's day, the event detail and the undated list at `P_CAPACITY`: the
/// agenda of the capacity fixture (1 000 events over 28 days), and the worst day for the view, 1 000
/// events on one day and 1 000 undated ones. A day's events are all built (a day has few); the
/// undated list only its window. The draw is `render_us`.
#[test]
fn the_calendar_the_event_detail_and_the_undated_list_at_capacity_are_one_scan() {
    use std::time::{Duration, Instant};

    use crate::params::P_CAPACITY;

    const RUNS: usize = 101;
    let median = |what: &mut dyn FnMut()| {
        let mut times: Vec<Duration> = (0..RUNS)
            .map(|_| {
                let started = Instant::now();
                what();
                started.elapsed()
            })
            .collect();
        times.sort();
        times[RUNS / 2]
    };
    let now = today_at(9, 0);
    let (full, ..) = filled();
    let busy_day = date(2026, 12, 5);
    let mut spread = || {
        let view = calendar_view(&full, busy_day, Some(&now), 0, chrome());
        assert!(!view.events.is_empty());
        let event = view.events[0].id;
        assert!(event_view(&full, event, chrome()).is_some());
    };
    let in_full = median(&mut spread);

    let mut worst = Fx::new();
    for n in 0..P_CAPACITY.events {
        worst.event(
            &format!("Event number {n}"),
            Some((busy_day, Some(clock(8 + (n % 12) as u8, (n % 60) as u8)))),
            End::Length(30),
        );
    }
    let mut one_day = || {
        let view = calendar_view(&worst.agenda, busy_day, Some(&now), 500, chrome());
        assert_eq!(view.events.len(), P_CAPACITY.events as usize);
    };
    let on_one_day = median(&mut one_day);

    let mut lost = Fx::new();
    for n in 0..P_CAPACITY.events {
        lost.event(&format!("Undated event {n}"), None, End::Point);
    }
    let mut undated = || {
        let view = undated_view(&lost.agenda, 500, 5, chrome());
        assert_eq!(view.rows.len(), 5);
        assert_eq!(view.window.total, P_CAPACITY.events as usize);
        calendar_walk(&lost.agenda, busy_day, 0);
    };
    let in_list = median(&mut undated);
    eprintln!(
        "calendar build (host, median of {RUNS}): day of the spread agenda + its event detail {in_full:?}, \
         1 000 events on one day {on_one_day:?}, undated list of 1 000 (window of 5 + the walk) {in_list:?}"
    );
    for spent in [in_full, on_one_day, in_list] {
        assert!(spent < Duration::from_millis(10), "{spent:?}");
    }
}

/// Home's strip, the Menu's counts and Standby's line are one index built from the loaded agenda
/// (`App::day_summary`); at `P_CAPACITY` the figure decides whether it is cached.
#[test]
fn the_index_behind_home_and_standby_costs_one_pass_over_a_full_agenda() {
    use std::time::{Duration, Instant};

    use crate::agenda::index::Index;

    const RUNS: usize = 101;
    let (full, ..) = filled();
    let now = today_at(9, 0);
    let mut times: Vec<Duration> = (0..RUNS)
        .map(|_| {
            let started = Instant::now();
            let index = Index::build(&full, now.utc, &crate::tz::UTC).expect("an index");
            assert!(index.home(&now).is_some());
            assert!(index.standby(&now, crate::connect::Remind::OFF).is_some());
            assert!(index.menu(&now).is_some());
            started.elapsed()
        })
        .collect();
    times.sort();
    let median = times[RUNS / 2];
    eprintln!(
        "index build + home + menu + standby at P_CAPACITY (host, median of {RUNS}): {median:?}"
    );
    assert!(median < Duration::from_millis(20), "{median:?}");
}

// --- what the navigation asks ----------------------------------------------------------

/// B long on an item of the workbench acts on a task (with its state), an event, an applied change
/// (an undo, while it is offered) or a change held as a question.
#[test]
fn the_target_of_a_workbench_item_is_a_task_an_event_an_undo_or_a_question() {
    let mut fx = Fx::new();
    let made = organised(&mut fx, 5);
    let at = |pill, n| bench_target(&fx.agenda, recording(5), pill, n);
    assert_eq!(
        at(Pill::Tasks, 1),
        Some(BenchTarget::Task {
            id: made.tasks[1],
            done: false
        })
    );
    assert_eq!(at(Pill::Events, 0), Some(BenchTarget::Event(made.event)));
    assert_eq!(at(Pill::Changes, 0), Some(BenchTarget::Undo(made.change)));
    assert_eq!(
        at(Pill::Changes, 1),
        Some(BenchTarget::Question(made.asked))
    );
    assert_eq!(at(Pill::Changes, 2), None, "no such item");
    assert_eq!(
        bench_target(&fx.agenda, recording(9), Pill::Tasks, 0),
        None,
        "a memo without a result"
    );
}

/// An undone change and a change whose item was deleted offer no second undo.
#[test]
fn an_undone_change_and_a_change_of_a_deleted_item_are_settled() {
    let mut fx = Fx::new();
    let made = organised(&mut fx, 5);
    let change = *fx.agenda.change(made.change).unwrap();
    let ItemRef::Task(item) = change.item else {
        panic!("a task");
    };
    fx.agenda.remove_task(item);
    assert_eq!(
        bench_target(&fx.agenda, recording(5), Pill::Changes, 0),
        Some(BenchTarget::Settled)
    );
}

/// The cursor that follows a task finds it in its new group.
#[test]
fn a_task_is_found_again_where_its_group_put_it() {
    let mut fx = Fx::new();
    let now = today_at(9, 0);
    let overdue = fx.open("Overdue", Some((date(2026, 10, 20), None)));
    let today = fx.open("Today", Some((date(2026, 10, 22), None)));
    let nodate = fx.open("No date", None);
    let find = |fx: &Fx, id| task_cursor(&fx.agenda, None, Some(&now), id);
    assert_eq!(
        [find(&fx, overdue), find(&fx, today), find(&fx, nodate)],
        [Some(2), Some(0), Some(1)],
        "the overdue task comes after the undated one"
    );
    assert_eq!(task_row(&fx.agenda, None, Some(&now), 1), (3, Some(nodate)));
    assert_eq!(task_row(&fx.agenda, None, Some(&now), 3), (3, None));
    fx.agenda.task_mut(today).unwrap().done = true;
    fx.agenda.task_mut(today).unwrap().done_at = Some(now.utc);
    assert_eq!(find(&fx, today), Some(2), "DONE comes last");
    assert_eq!(find(&fx, nodate), Some(0));
    assert_eq!(find(&fx, overdue), Some(1));
}

#[test]
fn projects_count_without_the_archived() {
    let fx = Fx::new();
    assert_eq!(project_count(&fx.agenda), 1, "Inbox");
}

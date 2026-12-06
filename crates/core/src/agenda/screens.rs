// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The agenda's side of the screens: the rows each list screen shows, built from the sorted ids of
//! the master copy with **only the visible rows**: the lists, the Calendar, the detail, the
//! questions and the workbench.
//!
//! Pure functions of the [`Agenda`], the moment and the cursor: the `App` gives the chrome (battery,
//! rail, glyph) and keeps the cursor and the day. A list is ordered as ids (tuples of a sort key and
//! an id, 16 bytes a task), cut to the window around the cursor, and only then turned into rows with
//! text, so that `P_CAPACITY` costs a sort and not a draw. Titles are clipped to `K_NAME_MAX`.
//! Nothing here is logged: the views carry the user's words.
//!
//! The App side: the Tasks screens' order is `screens::TaskOrder`, kept in `AgendaBooks.order` and
//! made for one `TasksFilter` (`NavFlow.tasks_filter`, `App::with_task_order`);
//! `screens::task_row`, `task_at`, `task_cursor` and `tasks_view` build a fresh one (tests and one-
//! offs).
//!
//! Projects lists each parent with its live sub-projects below it and counts the
//! parent's own tasks and theirs; a parent's task list (`TaskOrder`, `family`) has a section for
//! its own tasks and one per sub-project (`TaskLine.under`).

use crate::agenda::days::{first_day, task_days, Why, FIRST_DAY};
use crate::agenda::index::{clock_minute, extent, local_minute, Moment, MIN_PER_DAY};
use crate::agenda::model::{
    Agenda, End, Event, ItemRef, MemoRecord, Pending, Project, ProjectId, Question, QuestionId,
    Reminder, ReminderSpec, ReminderState, Source, Task, TaskId, When, NOTE_ALREADY_LISTED,
};
use crate::agenda::question::yes_offered;
use crate::date::{local_date_time, CivilDate, Clock};
use crate::nav::{Action, Label};
use crate::params::{K_NAME_MAX, P_CAL_DAY, P_TASKS_DONE_DAYS, P_TASKS_WEEK};
use crate::recording::RecordingId;
use crate::text::clip_words;
use crate::time::UnixSecs;
use crate::tz::TzRule;
use crate::view::{
    AnswerState, Bench, CalendarView, CandidateLine, ChangeWhat, Chrome, DayAsk, DayEvent,
    DueLabel, EventSpan, EventView, ItemSource, PanelChange, PanelEvent, PanelTask, PendingView,
    Pill, ProjectLine, ProjectsView, QuestionItem, QuestionLine, QuestionView, QuestionsView,
    ReminderLine, ReminderView, ReminderWhen, Span, Stop, TaskGroup, TaskLine, TasksFilter,
    TasksScope, TasksView, Window,
};
use crate::view::{Panel, PlayState, Preview, Subject, WorkbenchView};
use crate::view::{UndatedLine, UndatedView};

mod span;
pub use span::{first_event_day, monday_of, month_view, viewable, week_view};

const SECS_PER_DAY: i64 = 86_400;
/// The Calendar shows tasks due on a day as `n DUE`; the due label names a weekday for this many
/// days after today (`Thu`), and a date from the next week on.
const WEEKDAY_DAYS: i64 = 6;

fn clip(text: &str) -> String {
    clip_words(text, K_NAME_MAX)
}

fn minute_of_day(clock: crate::date::Clock) -> u16 {
    clock_minute(clock) as u16
}

// --- windows -----------------------------------------------------------------------------------

/// The rows `first..end` of a list of `total` that `rows` visible rows show around `cursor`: the
/// cursor stays inside, the window stops at the ends of the list.
pub fn window_of(total: usize, cursor: usize, rows: usize) -> (usize, usize, Window) {
    let cursor = cursor.min(total.saturating_sub(1));
    let first = cursor
        .saturating_sub(rows / 2)
        .min(total.saturating_sub(rows));
    let end = (first + rows).min(total);
    let window = Window {
        first,
        total,
        cursor: (total > 0).then_some(cursor),
    };
    (first, end, window)
}

// --- Tasks -------------------------------------------------------------------------------------

/// The label of a due date: a time for today, a weekday within the week, else a date.
pub fn due_label(due: Option<When>, today: Option<CivilDate>) -> DueLabel {
    due.map_or(DueLabel::None, |when| {
        day_label(when.date, when.clock, today)
    })
}

fn day_label(
    date: CivilDate,
    clock: Option<crate::date::Clock>,
    today: Option<CivilDate>,
) -> DueLabel {
    let Some(today) = today else {
        return DueLabel::Date(date);
    };
    match (date.days() - today.days(), clock) {
        (0, Some(clock)) => DueLabel::Time(minute_of_day(clock)),
        (0, None) => DueLabel::Today,
        (1..=WEEKDAY_DAYS, _) => DueLabel::Weekday(date.weekday()),
        _ => DueLabel::Date(date),
    }
}

/// Whether the view `filter` lists a task of `group`: `TODAY` the
/// open tasks placed on today (`days::task_days`) and the overdue ones, `WEEK` those placed on
/// today or on a day within `P_TASKS_WEEK` days of it (the eighth day is out, no overdue one),
/// `OVERDUE` the open overdue ones, `INBOX` the open tasks of the `Inbox` project on any date,
/// `ALL` every task `classify` kept. `day` is where `classify` placed the task.
fn listed(
    task: &Task,
    group: TaskGroup,
    filter: TasksFilter,
    day: Option<CivilDate>,
    today: Option<CivilDate>,
) -> bool {
    match filter {
        TasksFilter::All => true,
        _ if task.done => false,
        TasksFilter::Today => matches!(group, TaskGroup::Overdue | TaskGroup::Today),
        TasksFilter::Overdue => group == TaskGroup::Overdue,
        TasksFilter::Week => {
            group == TaskGroup::Today
                || (group == TaskGroup::Upcoming
                    && today.zip(day).is_some_and(|(today, day)| {
                        day.days() - today.days() <= i64::from(P_TASKS_WEEK)
                    }))
        }
        TasksFilter::Inbox => task.body.project == ProjectId::INBOX,
    }
}

/// Where a task stands on the Tasks screen: its group, its sort key and the day it is placed on
/// (`days::first_day` from today; none for a done task, a task without a day or an overdue one).
pub type Placed = (TaskGroup, (i64, i64), Option<CivilDate>);

/// The group and the sort key of a task, `None` for a task the screen does not list (a done task
/// older than `P_TASKS_DONE_DAYS`). **One day rule**: overdue is the due date
/// before today alone; else the task is `TODAY` when `task_days` puts it on today (its due day or
/// a pending reminder's), `UPCOMING` at its first day after today, `NO DATE` without a day.
fn classify(agenda: &Agenda, task: &Task, now: Option<&Moment>) -> Option<Placed> {
    if task.done {
        let keep = match (now, task.done_at) {
            (Some(m), Some(at)) => {
                m.utc.get() - at.get() <= i64::from(P_TASKS_DONE_DAYS) * SECS_PER_DAY
            }
            (None, _) => true,
            (Some(_), None) => false,
        };
        let at = task.done_at.map_or(i64::MIN, UnixSecs::get);
        return keep.then_some((TaskGroup::Done, (at.saturating_neg(), 0), None));
    }
    let today = now.map(Moment::today);
    let first = first_day(agenda, task, today.unwrap_or(FIRST_DAY));
    Some(place_open(due_of(task), first, today))
}

/// Where an **open** task stands, from plain data (the page's fake has no `Agenda`): `due` is
/// its due date, `first` its first day from today (`days::first_day`, `first_day_of`).
pub fn place_open(
    due: Option<(CivilDate, Option<Clock>)>,
    first: Option<(CivilDate, Why)>,
    today: Option<CivilDate>,
) -> Placed {
    if let Some((date, clock)) = due.filter(|&(date, _)| today.is_some_and(|today| date < today)) {
        return (
            TaskGroup::Overdue,
            (date.days(), clock.map_or(-1, clock_minute)),
            None,
        );
    }
    let Some((day, why)) = first else {
        return (TaskGroup::NoDate, (0, 0), None);
    };
    let clock = due
        .filter(|_| why != Why::Reminder)
        .and_then(|(_, clock)| clock);
    let key = (day.days(), clock.map_or(-1, clock_minute));
    let group = match today {
        Some(today) if day == today => TaskGroup::Today,
        _ => TaskGroup::Upcoming,
    };
    (group, key, Some(day))
}

/// A task's due date and time as plain data, what [`place_open`] and [`placed_label`] take.
pub fn due_of(task: &Task) -> Option<(CivilDate, Option<Clock>)> {
    task.body.due.map(|when| (when.date, when.clock))
}

fn has_reminder(agenda: &Agenda, task: &Task, wanted: impl Fn(ReminderState) -> bool) -> bool {
    agenda
        .reminders(task.body.reminders)
        .iter()
        .any(|r: &Reminder| wanted(r.state))
}

/// The due label of a task row: the due date's, or for a task without one the day its first
/// pending reminder places it on; `first` is `None` for a done task.
pub fn placed_label(
    due: Option<(CivilDate, Option<Clock>)>,
    first: Option<(CivilDate, Why)>,
    today: Option<CivilDate>,
) -> DueLabel {
    if let Some((date, clock)) = due {
        return day_label(date, clock, today);
    }
    first.map_or(DueLabel::None, |(day, _)| day_label(day, None, today))
}

fn task_line(
    agenda: &Agenda,
    task: &Task,
    (group, starts, under): (TaskGroup, bool, Option<String>),
    today: Option<CivilDate>,
) -> TaskLine {
    let open = !task.done;
    TaskLine {
        id: task.id,
        title: clip(agenda.text(task.body.title)),
        done: task.done,
        group,
        starts_group: starts,
        under,
        due: placed_label(
            due_of(task),
            first_day(agenda, task, today.unwrap_or(FIRST_DAY)),
            today,
        ),
        priority: task.body.priority,
        bell: open
            && has_reminder(agenda, task, |s| {
                matches!(s, ReminderState::Pending | ReminderState::Snoozed(_))
            }),
        missed: has_reminder(agenda, task, |s| s == ReminderState::Missed),
    }
}

#[cfg(test)]
thread_local! {
    static ORDERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times a [`TaskOrder`] was built on this thread (a test counts them per press).
#[cfg(test)]
pub(crate) fn orders_made() -> usize {
    ORDERS.with(std::cell::Cell::get)
}

/// The tasks a screen lists, in the order of its groups, and how many of them are open. Making it
/// scans and sorts every task (the agenda at `P_CAPACITY` has 2 000), so the `App` keeps one for
/// as long as the agenda, the day and the scope are the same. A parent project's list
/// has a section for its own tasks (0) and one for each live sub-project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskOrder {
    filter: TasksFilter,
    entries: Vec<(u16, TaskGroup, (i64, i64), TaskId)>,
    open: u32,
}

impl TaskOrder {
    /// The tasks of `project`, or all in the view `filter` (a project's tasks have no views, they
    /// are listed as `All`), as the Tasks screen lists them. Without a moment (the clock is not
    /// set) no task is overdue or due today: dated ones are `UPCOMING`, and `TODAY` and `WEEK`
    /// list nothing.
    pub fn build(
        agenda: &Agenda,
        project: Option<ProjectId>,
        filter: TasksFilter,
        now: Option<&Moment>,
    ) -> TaskOrder {
        #[cfg(test)]
        ORDERS.with(|n| n.set(n.get() + 1));
        let filter = if project.is_some() {
            TasksFilter::All
        } else {
            filter
        };
        let today = now.map(Moment::today);
        let sections = project.map(|p| family(agenda, p));
        let mut entries = Vec::new();
        let mut open = 0;
        for task in agenda.tasks() {
            let section = match &sections {
                None => 0,
                Some(ids) => match ids.iter().position(|&p| p == task.body.project) {
                    Some(at) => at as u16,
                    None => continue,
                },
            };
            let Some((group, key, day)) = classify(agenda, task, now) else {
                continue;
            };
            if listed(task, group, filter, day, today) {
                open += u32::from(!task.done);
                entries.push((section, group, key, task.id));
            }
        }
        entries.sort_unstable();
        TaskOrder {
            filter,
            entries,
            open,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The task under `cursor` (B long toggles it).
    pub fn at(&self, cursor: usize) -> Option<TaskId> {
        self.entries.get(cursor).map(|&(_, _, _, id)| id)
    }

    /// Where a task stands in the list now: the cursor that stays on it after it changed group
    /// `None` when the screen does not list it.
    pub fn position(&self, id: TaskId) -> Option<usize> {
        self.entries.iter().position(|&(_, _, _, task)| task == id)
    }

    /// The window of rows around `cursor` (an index in the whole list).
    pub fn view(
        &self,
        agenda: &Agenda,
        project: Option<ProjectId>,
        now: Option<&Moment>,
        cursor: usize,
        rows: usize,
        chrome: Chrome,
    ) -> TasksView {
        let order = &self.entries;
        let (first, end, window) = window_of(order.len(), cursor, rows);
        let today = now.map(Moment::today);
        let sections = project.map(|p| family(agenda, p));
        let lines = (first..end)
            .filter_map(|at| {
                let (section, group, _, id) = order[at];
                let starts = at == 0
                    || order[at - 1].0 != section
                    || (section == 0 && order[at - 1].1 != group);
                let under = sections
                    .as_ref()
                    .filter(|_| section > 0)
                    .and_then(|ids| agenda.project(*ids.get(usize::from(section))?))
                    .map(|p| clip(agenda.text(p.title)));
                let task = agenda.task(id)?;
                Some(task_line(agenda, task, (group, starts, under), today))
            })
            .collect();
        let scope = match project.and_then(|p| agenda.project(p)) {
            Some(p) => TasksScope::Project(clip(agenda.text(p.title))),
            None => TasksScope::View(self.filter),
        };
        TasksView {
            scope,
            rows: lines,
            window,
            open: self.open,
            chrome,
        }
    }
}

/// The Tasks screen in the view `filter`, or one project's tasks (`project`): groups `OVERDUE`,
/// `TODAY`, `UPCOMING`, `NO DATE`, `DONE`; the rows of the window around `cursor` (an index in the whole list). Without
/// a moment (the clock is not set) no task is overdue or due today: dated ones are `UPCOMING`.
pub fn tasks_view(
    agenda: &Agenda,
    project: Option<ProjectId>,
    filter: TasksFilter,
    now: Option<&Moment>,
    cursor: usize,
    rows: usize,
    chrome: Chrome,
) -> TasksView {
    TaskOrder::build(agenda, project, filter, now).view(agenda, project, now, cursor, rows, chrome)
}

/// The task under the cursor of the Tasks screen in its `ALL` view (B long toggles it).
pub fn task_at(
    agenda: &Agenda,
    project: Option<ProjectId>,
    now: Option<&Moment>,
    cursor: usize,
) -> Option<TaskId> {
    TaskOrder::build(agenda, project, TasksFilter::All, now).at(cursor)
}

/// How many rows the screen lists and the task under `cursor` (the labels need both).
pub fn task_row(
    agenda: &Agenda,
    project: Option<ProjectId>,
    now: Option<&Moment>,
    cursor: usize,
) -> (usize, Option<TaskId>) {
    let order = TaskOrder::build(agenda, project, TasksFilter::All, now);
    (order.len(), order.at(cursor))
}

/// Where a task stands in the list now: the cursor that stays on it after it changed group
/// `None` when the screen does not list it.
pub fn task_cursor(
    agenda: &Agenda,
    project: Option<ProjectId>,
    now: Option<&Moment>,
    id: TaskId,
) -> Option<usize> {
    TaskOrder::build(agenda, project, TasksFilter::All, now).position(id)
}

// --- Calendar ----------------------------------------------------------------------------------

/// The events on `day` in the order the cursor walks them: all-day events first, then by start.
pub fn events_on(agenda: &Agenda, day: CivilDate) -> Vec<DayEvent> {
    let from = local_minute(day, 0);
    let to = from + MIN_PER_DAY;
    let mut found: Vec<(bool, i64, u32, DayEvent)> = agenda
        .events()
        .filter_map(|event| {
            let (start_day, minute, end) = extent(event)?;
            let start = local_minute(start_day, minute.map_or(0, i64::from));
            if start >= to || end <= from {
                return None;
            }
            let all_day = minute.is_none();
            let start_min = (start - from).clamp(0, MIN_PER_DAY) as u16;
            let end_min = (end - from).clamp(0, MIN_PER_DAY) as u16;
            let shown = DayEvent {
                id: event.id,
                title: clip(agenda.text(event.title)),
                all_day,
                start_min: if all_day { 0 } else { start_min },
                end_min: if all_day { MIN_PER_DAY as u16 } else { end_min },
                point: !all_day && event.end == End::Point,
                began_before: start < from,
                ends_after: end > to,
            };
            Some((!all_day, start, event.id.get(), shown))
        })
        .collect();
    crate::sorted::by_cached_key(&mut found, |(timed, start, id, _)| (*timed, *start, *id));
    found.into_iter().map(|(.., event)| event).collect()
}

/// The hours a day shows: `P_CAL_DAY` widened to the first start and the last end.
pub fn hours_of(events: &[DayEvent]) -> (u8, u8) {
    let timed = events.iter().filter(|e| !e.all_day);
    let first = timed.clone().map(|e| e.start_min / 60).min();
    let last = timed.map(|e| e.end_min.div_ceil(60)).max();
    widened(
        first
            .zip(last)
            .map(|(first, last)| (first as u8, last as u8)),
    )
}

/// The hours Home's and Standby's timeline shows: the same rule as [`hours_of`], over the spans
/// of the day's timed events.
pub fn hours_of_spans(spans: &[Span]) -> (u8, u8) {
    let first = spans.iter().map(|s| s.start / 60).min();
    let last = spans.iter().map(|s| s.end.div_ceil(60)).max();
    widened(
        first
            .zip(last)
            .map(|(first, last)| (first as u8, last as u8)),
    )
}

/// `P_CAL_DAY` widened to the first and the last hour that timed events reach, `None` for none
/// (the day's and the week's grid).
fn widened(reach: Option<(u8, u8)>) -> (u8, u8) {
    let (first, last) = reach.map_or(P_CAL_DAY, |(first, last)| {
        (P_CAL_DAY.0.min(first), P_CAL_DAY.1.max(last))
    });
    (first, last.min(24))
}

/// Where the cursor starts when the Calendar opens on today: the next timed event that has not
/// ended, else the last timed event of the day, else the first event (an all-day one).
pub fn opening_cursor(events: &[DayEvent], now_min: Option<u16>) -> usize {
    let timed = || events.iter().enumerate().filter(|(_, e)| !e.all_day);
    let next = now_min.and_then(|m| timed().find(|(_, e)| e.end_min > m));
    next.or_else(|| timed().next_back()).map_or(0, |(at, _)| at)
}

/// The next day with an event after `from` (`forward`) or the previous one before it, `None` at
/// the end of the agenda (days without events are skipped, no wrapping).
pub fn event_day_beyond(agenda: &Agenda, from: CivilDate, forward: bool) -> Option<CivilDate> {
    let from_day = from.days();
    let spans = agenda.events().filter_map(|event| {
        let (start_day, _, end) = extent(event)?;
        Some((start_day.days(), (end - 1).div_euclid(MIN_PER_DAY)))
    });
    let found = if forward {
        spans
            .filter(|&(_, last)| last > from_day)
            .map(|(first, _)| first.max(from_day + 1))
            .min()
    } else {
        spans
            .filter(|&(first, _)| first < from_day)
            .map(|(_, last)| last.min(from_day - 1))
            .max()
    };
    CivilDate::from_days(found?)
}

/// The Calendar's day view of `day` with the cursor on event `cursor`. The chord's
/// word is the navigation's to give (`CalendarView::chord`): it depends on the clock and the day
/// stepped to, so the builders leave it empty.
pub fn calendar_view(
    agenda: &Agenda,
    day: CivilDate,
    now: Option<&Moment>,
    cursor: usize,
    chrome: Chrome,
) -> CalendarView {
    let events = events_on(agenda, day);
    let is_today = now.is_some_and(|m| m.today() == day);
    let now_min = now
        .filter(|_| is_today)
        .map(|m| minute_of_day(m.local.clock));
    let due = agenda
        .tasks()
        .filter(|t| !task_days(agenda, t, day, day).is_empty())
        .count() as u32;
    let (still, alone) = calendar_walk(agenda, day, events.len());
    CalendarView {
        day: Some(day),
        is_today,
        cursor: (!events.is_empty()).then(|| cursor.min(events.len() - 1)),
        hours: hours_of(&events),
        events,
        now_min,
        due,
        still,
        alone,
        chord: None,
        chrome,
    }
}

/// The Calendar while no clock is set and no day was stepped to: an empty day with no name
/// (`CalendarView::day` is `None`); the only place to go is the undated list, one step on.
pub fn calendar_no_clock_view(agenda: &Agenda, chrome: Chrome) -> CalendarView {
    CalendarView {
        day: None,
        is_today: false,
        events: Vec::new(),
        cursor: None,
        hours: hours_of(&[]),
        now_min: None,
        due: 0,
        still: undated_count(agenda) == 0,
        alone: false,
        chord: None,
        chrome,
    }
}

fn reminder_lines(
    agenda: &Agenda,
    list: crate::agenda::arena::List<Reminder>,
) -> Vec<ReminderLine> {
    agenda
        .reminders(list)
        .iter()
        .map(|r| ReminderLine {
            when: match r.spec {
                ReminderSpec::At { date, clock, .. } => ReminderWhen::At {
                    date,
                    minute: minute_of_day(clock),
                },
                ReminderSpec::Before(minutes) => ReminderWhen::Before(minutes),
            },
            state: r.state,
        })
        .collect()
}

fn source_of(source: Source) -> ItemSource {
    match source {
        Source::Memo(id) => ItemSource::Memo(id),
        Source::Deleted => ItemSource::Deleted,
        Source::Page => ItemSource::Page,
    }
}

fn span_of(event: &Event) -> EventSpan {
    let Some(start) = event.start else {
        return EventSpan::Undated;
    };
    let Some(clock) = start.clock else {
        let last = match event.end {
            End::Until { date, .. } if date > start.date => date,
            _ => start.date,
        };
        return EventSpan::AllDay {
            first: start.date,
            last,
        };
    };
    let begin = local_minute(start.date, clock_minute(clock));
    let end = match event.end {
        End::Point => None,
        End::Length(n) => Some(begin + i64::from(n)),
        End::Until { date, clock: None } => Some(local_minute(date, MIN_PER_DAY)),
        End::Until {
            date,
            clock: Some(c),
        } => Some(local_minute(date, clock_minute(c))),
    };
    EventSpan::Timed {
        date: start.date,
        start_min: minute_of_day(clock),
        end: end.and_then(|end| {
            let date = CivilDate::from_days(end.div_euclid(MIN_PER_DAY))?;
            Some((date, end.rem_euclid(MIN_PER_DAY) as u16))
        }),
    }
}

/// The event detail; `None` when the event is gone.
pub fn event_view(
    agenda: &Agenda,
    id: crate::agenda::model::EventId,
    chrome: Chrome,
) -> Option<EventView> {
    let event = agenda.event(id)?;
    let text = |r| Some(agenda.text(r)).filter(|t| !t.is_empty());
    Some(EventView {
        id,
        title: clip(agenda.text(event.title)),
        span: span_of(event),
        place: text(event.place).map(clip),
        people: agenda.texts(event.people).map(clip).collect(),
        notes: text(event.notes).map(str::to_string),
        reminders: reminder_lines(agenda, event.reminders),
        source: source_of(event.source),
        chrome,
    })
}

// --- undated events and the Calendar's walk -------------------------------------------

/// The events whose date was dropped, in id order: they belong to no day.
fn undated_ids(agenda: &Agenda) -> impl Iterator<Item = crate::agenda::model::EventId> + '_ {
    agenda
        .events()
        .filter(|event| event.start.is_none())
        .map(|event| event.id)
}

/// How many events the undated list holds.
pub fn undated_count(agenda: &Agenda) -> usize {
    undated_ids(agenda).count()
}

/// The undated event under the cursor (B long opens it).
pub fn undated_at(agenda: &Agenda, cursor: usize) -> Option<crate::agenda::model::EventId> {
    undated_ids(agenda).nth(cursor)
}

/// The last day that has an event, where A short on the first undated row goes back to.
pub fn last_event_day(agenda: &Agenda) -> Option<CivilDate> {
    let last = agenda
        .events()
        .filter_map(|event| extent(event).map(|(_, _, end)| (end - 1).div_euclid(MIN_PER_DAY)))
        .max()?;
    CivilDate::from_days(last)
}

/// What the Calendar's day has to walk to: `(still, alone)` for its labels. Past the last event
/// the shorts reach the next day with an event or, after the last, the undated list (so that list
/// counts as somewhere to go); `events` is how many the day has.
pub fn calendar_walk(agenda: &Agenda, day: CivilDate, events: usize) -> (bool, bool) {
    let beyond = event_day_beyond(agenda, day, false).is_some()
        || event_day_beyond(agenda, day, true).is_some()
        || undated_count(agenda) > 0;
    (events == 0 && !beyond, events == 1 && !beyond)
}

/// The undated list with the cursor on row `cursor`: `rows` visible rows around it.
pub fn undated_view(agenda: &Agenda, cursor: usize, rows: usize, chrome: Chrome) -> UndatedView {
    let total = undated_count(agenda);
    let (first, end, window) = window_of(total, cursor, rows);
    let lines = undated_ids(agenda)
        .skip(first)
        .take(end - first)
        .filter_map(|id| {
            Some(UndatedLine {
                id,
                title: clip(agenda.text(agenda.event(id)?.title)),
            })
        })
        .collect();
    UndatedView {
        rows: lines,
        window,
        alone: total == 1 && last_event_day(agenda).is_none(),
        chord: None,
        chrome,
    }
}

// --- Projects ----------------------------------------------------------------------------------

/// The sub-projects of `id` that are not archived, in the projects' order.
fn live_children(agenda: &Agenda, id: ProjectId) -> Vec<&Project> {
    let mut list: Vec<&Project> = agenda.children_of(id).filter(|p| !p.archived).collect();
    crate::sorted::by_cached_key(&mut list, |p| (p.order, p.id));
    list
}

/// The project a live sub-project is listed under: its parent, if that is not archived (a
/// sub-project restored alone is listed as a top-level project, so no row goes missing).
fn shown_parent(agenda: &Agenda, project: &Project) -> Option<ProjectId> {
    project
        .parent
        .filter(|&parent| agenda.project(parent).is_some_and(|p| !p.archived))
}

/// What a project's list covers: itself, then its live sub-projects in order (a section each).
fn family(agenda: &Agenda, id: ProjectId) -> Vec<ProjectId> {
    let mut ids = vec![id];
    ids.extend(live_children(agenda, id).into_iter().map(|p| p.id));
    ids
}

/// The projects the screen lists: `Inbox` first, then by the page's order, each parent followed by
/// its sub-projects; archived ones absent. The flag says the row is a sub-project.
fn project_order(agenda: &Agenda) -> Vec<(ProjectId, bool)> {
    let mut list: Vec<&Project> = agenda.projects().filter(|p| !p.archived).collect();
    crate::sorted::by_cached_key(&mut list, |p| {
        let parent = shown_parent(agenda, p);
        let head = parent.and_then(|id| agenda.project(id)).unwrap_or(p);
        (
            head.id != ProjectId::INBOX,
            head.order,
            head.id,
            parent.is_some(),
            p.order,
            p.id,
        )
    });
    list.into_iter()
        .map(|p| (p.id, shown_parent(agenda, p).is_some()))
        .collect()
}

/// How many rows Projects lists.
pub fn project_count(agenda: &Agenda) -> usize {
    project_order(agenda).len()
}

/// The project under the cursor of Projects (B long opens its tasks).
pub fn project_at(agenda: &Agenda, cursor: usize) -> Option<ProjectId> {
    project_order(agenda).get(cursor).map(|&(id, _)| id)
}

/// The Projects screen: a parent counts its own tasks and its
/// live sub-projects', which stand below it.
pub fn projects_view(agenda: &Agenda, cursor: usize, rows: usize, chrome: Chrome) -> ProjectsView {
    let order = project_order(agenda);
    let (first, end, window) = window_of(order.len(), cursor, rows);
    let lines = order[first..end]
        .iter()
        .filter_map(|&(id, child)| {
            let project = agenda.project(id)?;
            let members = if child { vec![id] } else { family(agenda, id) };
            let (done, total) = members
                .into_iter()
                .flat_map(|member| agenda.tasks_in(member))
                .fold((0u32, 0u32), |(d, t), task| {
                    (d + u32::from(task.done), t + 1)
                });
            Some(ProjectLine {
                id,
                title: clip(agenda.text(project.title)),
                done,
                total,
                open: total - done,
                segments: (done * 10).checked_div(total).unwrap_or(0) as u8,
                child,
            })
        })
        .collect();
    ProjectsView {
        rows: lines,
        window,
        chrome,
    }
}

// --- Questions ---------------------------------------------------------------------------------

/// The waiting questions, oldest first.
fn question_order(agenda: &Agenda) -> Vec<QuestionId> {
    let mut list: Vec<&Question> = agenda.questions().collect();
    crate::sorted::by_cached_key(&mut list, |q| (q.asked, q.id));
    list.into_iter().map(|q| q.id).collect()
}

/// The question under the cursor of the Questions list.
pub fn question_at(agenda: &Agenda, cursor: usize) -> Option<QuestionId> {
    question_order(agenda).get(cursor).copied()
}

fn text_of(agenda: &Agenda, question: &Question) -> Option<String> {
    Some(agenda.text(question.text))
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

fn day_of(at: UnixSecs, rule: &TzRule) -> Option<CivilDate> {
    local_date_time(at, rule).map(|l| l.date)
}

/// The Questions list; `rule` gives the day a question was raised.
pub fn questions_view(
    agenda: &Agenda,
    rule: &TzRule,
    cursor: usize,
    rows: usize,
    chrome: Chrome,
) -> QuestionsView {
    let order = question_order(agenda);
    let (first, end, window) = window_of(order.len(), cursor, rows);
    let lines = order[first..end]
        .iter()
        .filter_map(|&id| {
            let question = agenda.question(id)?;
            Some(QuestionLine {
                id,
                text: text_of(agenda, question),
                asked: day_of(question.asked, rule),
                day: day_ask(&question.pending),
            })
        })
        .collect();
    QuestionsView {
        rows: lines,
        window,
        chrome,
    }
}

fn item_title(agenda: &Agenda, item: ItemRef) -> String {
    match item {
        ItemRef::Task(id) => agenda.task(id).map(|t| agenda.text(t.body.title)),
        ItemRef::Event(id) => agenda.event(id).map(|e| agenda.text(e.title)),
    }
    .map_or_else(String::new, clip)
}

fn candidate(agenda: &Agenda, number: usize, item: ItemRef) -> Option<CandidateLine> {
    let (title, is_event, when) = match item {
        ItemRef::Task(id) => {
            let task = agenda.task(id)?;
            (task.body.title, false, task.body.due)
        }
        ItemRef::Event(id) => {
            let event = agenda.event(id)?;
            (event.title, true, event.start)
        }
    };
    Some(CandidateLine {
        number: u8::try_from(number).unwrap_or(u8::MAX),
        title: clip(agenda.text(title)),
        is_event,
        day: when.map(|w| w.date),
        minute: when.and_then(|w| w.clock).map(minute_of_day),
    })
}

fn pending_view(agenda: &Agenda, pending: &Pending) -> PendingView {
    match pending {
        Pending::Change {
            kind,
            new_date,
            new_clock,
            ..
        } => PendingView::Change {
            kind: *kind,
            new_date: *new_date,
            new_minute: new_clock.map(minute_of_day),
        },
        Pending::Series { task, .. } => PendingView::Series {
            title: clip(agenda.text(task.title)),
        },
        Pending::Reminder { item, .. } => PendingView::Reminder {
            title: item_title(agenda, *item),
        },
        Pending::Day { word, began, other } => PendingView::Day(DayAsk {
            word: *word,
            began: *began,
            other: *other,
        }),
    }
}

/// The question to word from the tables, for the small hours' question only.
fn day_ask(pending: &Pending) -> Option<DayAsk> {
    match *pending {
        Pending::Day { word, began, other } => Some(DayAsk { word, began, other }),
        _ => None,
    }
}

/// The items of a question's cursor, in order.
pub fn question_items(agenda: &Agenda, id: QuestionId, answer: AnswerState) -> Vec<QuestionItem> {
    let first = match answer {
        AnswerState::Waiting => QuestionItem::Play,
        AnswerState::SetAside => QuestionItem::Retry,
        AnswerState::None | AnswerState::Failed => QuestionItem::Answer,
    };
    let mut items = vec![first];
    if yes_offered(agenda, id) {
        items.push(QuestionItem::Yes);
    }
    items.push(QuestionItem::Drop);
    items
}

/// One question with its items and the cursor on `cursor` (clamped); `answer` is the state of its
/// answer recording, which only the app knows. `None` when the question is gone.
pub fn question_view(
    agenda: &Agenda,
    id: QuestionId,
    answer: AnswerState,
    cursor: usize,
    chrome: Chrome,
) -> Option<QuestionView> {
    let question = agenda.question(id)?;
    let items = question_items(agenda, id, answer);
    Some(QuestionView {
        id,
        text: text_of(agenda, question),
        pending: pending_view(agenda, &question.pending),
        candidates: agenda
            .items(question.candidates)
            .iter()
            .enumerate()
            .filter_map(|(at, item)| candidate(agenda, at + 1, *item))
            .collect(),
        answer,
        cursor: cursor.min(items.len() - 1),
        items,
        playing: false,
        chrome,
    })
}

// --- Reminder ----------------------------------------------------------------------------------

/// What the Reminder screen shows of the reminder due at `at`: `position` is its place among those
/// that alerted together (1-based, of the total). `None` when the item is gone.
pub fn reminder_view(
    agenda: &Agenda,
    item: ItemRef,
    at: UnixSecs,
    position: (usize, usize),
    rule: &TzRule,
    chrome: Chrome,
) -> Option<ReminderView> {
    let (title, when, place) = match item {
        ItemRef::Task(id) => {
            let task = agenda.task(id)?;
            (task.body.title, task.body.due, None)
        }
        ItemRef::Event(id) => {
            let event = agenda.event(id)?;
            let place = Some(agenda.text(event.place)).filter(|p| !p.is_empty());
            (event.title, event.start, place)
        }
    };
    Some(ReminderView {
        event: matches!(item, ItemRef::Event(_)),
        title: clip(agenda.text(title)),
        at: local_date_time(at, rule).map(|l| (l.date, minute_of_day(l.clock))),
        date: when.map(|w| w.date),
        minute: when.and_then(|w| w.clock).map(minute_of_day),
        place: place.map(clip),
        position,
        chrome,
    })
}

// --- Workbench ---------------------------------------------------------------------------------

/// What the workbench needs from the app besides the agenda: the memo, its playback and the
/// transcript preview that stands in for the panel while it is not organised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchInput {
    pub subject: Subject,
    /// `Memo 048`: the title until the result gives one.
    pub title: String,
    pub length_secs: u64,
    pub play: PlayState,
    pub elapsed_secs: u64,
    pub preview: Preview,
}

fn bench_tasks(agenda: &Agenda, record: &MemoRecord) -> Vec<TaskId> {
    agenda
        .ids(record.tasks)
        .filter(|id| agenda.task(*id).is_some())
        .collect()
}

fn bench_events(agenda: &Agenda, record: &MemoRecord) -> Vec<crate::agenda::model::EventId> {
    agenda
        .ids(record.events)
        .filter(|id| agenda.event(*id).is_some())
        .collect()
}

/// A memo's changes: the ones it applied (with their undo), then the ones it holds as questions.
fn bench_changes(agenda: &Agenda, record: &MemoRecord) -> Vec<PanelChange> {
    let applied = agenda
        .ids(record.changes)
        .filter_map(|id| agenda.change(id))
        .map(|c| PanelChange {
            what: ChangeWhat::Applied {
                id: c.id,
                undone: c.undone,
            },
            kind: c.kind,
            title: clip(agenda.text(c.title)),
            more: u32::try_from(agenda.parts(c.id).len()).unwrap_or(u32::MAX),
        });
    let asked = agenda
        .questions()
        .filter(|q| q.memo == record.memo)
        .filter_map(|q| match q.pending {
            Pending::Change { kind, .. } => Some(PanelChange {
                what: ChangeWhat::Asked(q.id),
                kind,
                title: String::new(),
                more: 0,
            }),
            _ => None,
        });
    applied.chain(asked).collect()
}

/// The pills of a memo with the number of items behind each (a zero count has no pill).
pub fn pills_of(agenda: &Agenda, memo: RecordingId) -> Vec<(Pill, u32)> {
    let Some(record) = agenda.memo(memo) else {
        return Vec::new();
    };
    [
        (Pill::Tasks, bench_tasks(agenda, record).len()),
        (Pill::Events, bench_events(agenda, record).len()),
        (Pill::Changes, bench_changes(agenda, record).len()),
    ]
    .into_iter()
    .filter(|(_, n)| *n > 0)
    .map(|(pill, n)| (pill, n as u32))
    .collect()
}

/// The cursor's places on the workbench in the order the cursor index counts them:
/// `PLAY`, each pill followed by the items of its list, `DELETE`. The shorts walk
/// one level of it, the main stops or one pill's items, and wrap there (`bench_step`).
pub fn bench_places(agenda: Option<&Agenda>, memo: RecordingId) -> Vec<Bench> {
    let mut places = vec![Bench::Main(Stop::Play)];
    for (pill, n) in agenda.map_or_else(Vec::new, |a| pills_of(a, memo)) {
        places.push(Bench::Main(Stop::Pill(pill)));
        places.extend((0..n as usize).map(|at| Bench::List(pill, at)));
    }
    places.push(Bench::Main(Stop::Delete));
    places
}

/// Whether two places are on one level of the walk: the main stops, or the items of one pill.
fn same_level(a: Bench, b: Bench) -> bool {
    match (a, b) {
        (Bench::Main(_), Bench::Main(_)) => true,
        (Bench::List(x, _), Bench::List(y, _)) => x == y,
        _ => false,
    }
}

/// The index of the place a short press reaches from index `at` of `places`: the next one of its
/// level (A short: the previous one), wrapping; `at` itself when the level has one place.
pub fn bench_step(places: &[Bench], at: usize, forward: bool) -> usize {
    let Some(here) = places.get(at).copied() else {
        return at;
    };
    let level: Vec<usize> = (0..places.len())
        .filter(|i| same_level(places[*i], here))
        .collect();
    let Some(slot) = level.iter().position(|i| *i == at) else {
        return at;
    };
    let next = if forward {
        (slot + 1) % level.len()
    } else {
        (slot + level.len() - 1) % level.len()
    };
    level[next]
}

/// What B long on an item of the workbench acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BenchTarget {
    /// `DONE`, or `OPEN` when `done`.
    Task { id: TaskId, done: bool },
    /// `OPEN`: the event detail.
    Event(crate::agenda::model::EventId),
    /// `UNDO`, offered while the change is not undone and its item is still there.
    Undo(crate::agenda::model::ChangeId),
    /// A change already undone, or whose item is gone: no label.
    Settled,
    /// A change waiting as a question: `OPEN` the question.
    Question(QuestionId),
}

/// The target of item `at` of `pill` in a memo's workbench; `None` for an item that is not there.
pub fn bench_target(
    agenda: &Agenda,
    memo: RecordingId,
    pill: Pill,
    at: usize,
) -> Option<BenchTarget> {
    let record = agenda.memo(memo)?;
    match pill {
        Pill::Tasks => {
            let id = *bench_tasks(agenda, record).get(at)?;
            Some(BenchTarget::Task {
                id,
                done: agenda.task(id)?.done,
            })
        }
        Pill::Events => Some(BenchTarget::Event(*bench_events(agenda, record).get(at)?)),
        Pill::Changes => {
            let change = bench_changes(agenda, record).into_iter().nth(at)?;
            Some(match change.what {
                ChangeWhat::Asked(q) => BenchTarget::Question(q),
                ChangeWhat::Applied { id, undone } => {
                    let record = agenda.change(id)?;
                    let offered = !undone
                        && crate::agenda::change::undo_check(agenda, record)
                            != crate::agenda::change::UndoCheck::Gone;
                    if offered {
                        BenchTarget::Undo(id)
                    } else {
                        BenchTarget::Settled
                    }
                }
            })
        }
    }
}

/// What B long does at `at` on a memo's workbench, for the label: the usual action on `PLAY` and `DELETE`,
/// `OPEN` on a pill (it enters the list), `DONE` or
/// `OPEN` on a task, `OPEN` on an event and on a change held as a question, `UNDO` on a change that
/// can still be undone, nothing on one that cannot.
pub fn bench_action(agenda: &Agenda, memo: RecordingId, at: Bench) -> Action {
    match at {
        Bench::Main(Stop::Play | Stop::Delete) => Action::Usual,
        Bench::Main(Stop::Pill(_)) => Action::Is(Label::Open),
        Bench::List(pill, at) => match bench_target(agenda, memo, pill, at) {
            Some(BenchTarget::Task { done: true, .. }) => Action::Is(Label::Open),
            Some(BenchTarget::Task { .. }) => Action::Is(Label::Done),
            Some(BenchTarget::Event(_) | BenchTarget::Question(_)) => Action::Is(Label::Open),
            Some(BenchTarget::Undo(_)) => Action::Is(Label::Undo),
            Some(BenchTarget::Settled) | None => Action::Nothing,
        },
    }
}

/// The workbench with the cursor at `at`. Without a result (not organised, or the agenda not
/// loaded) there are no pills and the panel is the recording's preview.
pub fn workbench_view(
    agenda: Option<&Agenda>,
    bench: BenchInput,
    now: Option<&Moment>,
    at: Bench,
    chrome: Chrome,
) -> WorkbenchView {
    let record = agenda.and_then(|a| a.memo(bench.subject.id).map(|r| (a, r)));
    let action = record.map_or(Action::Usual, |(agenda, _)| {
        bench_action(agenda, bench.subject.id, at)
    });
    let (title, pills, panel) = match record {
        None => (bench.title, Vec::new(), Panel::Preview(bench.preview)),
        Some((agenda, record)) => {
            let pills = pills_of(agenda, record.memo);
            let panel = match at.pill() {
                Some(pill) if pills.iter().any(|(p, _)| *p == pill) => {
                    pill_panel(agenda, record, pill, now)
                }
                _ => Panel::Summary(summary_lines(agenda, record)),
            };
            let generated = clip(agenda.text(record.title));
            let title = if generated.is_empty() {
                bench.title
            } else {
                generated
            };
            (title, pills, panel)
        }
    };
    WorkbenchView {
        subject: bench.subject,
        title,
        length_secs: bench.length_secs,
        play: bench.play,
        elapsed_secs: bench.elapsed_secs,
        pills,
        panel,
        scroll: 0,
        bench: at,
        action,
        chord: Some(Label::Text),
        chrome,
    }
}

/// The summary bullets, then the memo's `Already on the list` notes: a memo
/// that made nothing for an item must say why.
fn summary_lines(agenda: &Agenda, record: &MemoRecord) -> Vec<String> {
    let listed = agenda
        .texts(record.notes)
        .filter(|note| note.starts_with(NOTE_ALREADY_LISTED));
    agenda
        .texts(record.summary)
        .chain(listed)
        .map(str::to_string)
        .collect()
}

fn pill_panel(agenda: &Agenda, record: &MemoRecord, pill: Pill, now: Option<&Moment>) -> Panel {
    let today = now.map(Moment::today);
    match pill {
        Pill::Tasks => Panel::Tasks(
            bench_tasks(agenda, record)
                .into_iter()
                .filter_map(|id| agenda.task(id))
                .map(|task| PanelTask {
                    id: task.id,
                    title: clip(agenda.text(task.body.title)),
                    done: task.done,
                    due: due_label(task.body.due, today),
                })
                .collect(),
        ),
        Pill::Events => Panel::Events(
            bench_events(agenda, record)
                .into_iter()
                .filter_map(|id| agenda.event(id))
                .map(|event| PanelEvent {
                    id: event.id,
                    title: clip(agenda.text(event.title)),
                    day: event.start.map(|w| w.date),
                    minute: event.start.and_then(|w| w.clock).map(minute_of_day),
                })
                .collect(),
        ),
        Pill::Changes => Panel::Changes(bench_changes(agenda, record)),
    }
}

#[cfg(test)]
mod tests;

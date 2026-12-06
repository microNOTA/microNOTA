// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The navigation of the agenda's screens (Tasks, Calendar, Projects, Questions, the workbench) inside the application.
//!
//! The Calendar has three views: the day, the week and the month, switched by the
//! short chord; [`CalView`] and the cursor's date are kept in [`NavFlow`] and the path's cursor stays
//! the day view's event index.
//!
//! The screens' cursors are what the path stores (`Place::cursor`): an index into the list the
//! builders (`App::*_screen`, `agenda::screens`) order, into the workbench's stops or into a
//! question's items. The Calendar's day and what must follow an edit are kept here ([`NavFlow`]).
//!
//! Where a press needs the agenda and it is not in memory, the screen has nothing to walk to: its
//! labels say so (`LabelState::still`) and the press is dropped before any handler runs. Every
//! change of the agenda while one of these screens is on show goes through [`App::nav_settle`]:
//! cursors are clamped, a cursor that follows a task finds it again, a screen whose item is gone
//! returns to the one below, and the picture is drawn once.
//!
//! The event detail has a view switch too: `nav::has_views(Calendar | Event(_))` is what
//! `App::is_labelled` asks, `EventView::{date, label_state}` give the chord word `Label::Cal` (none
//! for an undated event), and `App::event_chord_press` pushes the Calendar's day at the event's
//! date and sets `NavFlow.cal_anchored`, which makes `chord_landing` keep the date the Calendar is
//! on instead of today until `calendar_open` clears it. `nav::LabelState` has `action` (B long on
//! the item under the cursor: `Is(label)`, `Nothing`), `still` and `alone`, all computed by
//! `App::nav_labels`.

use super::playback::Play;
use super::{App, AudioCmd, Effect, Screen};
use crate::agenda::model::{ChangeId, EventId, ProjectId, QuestionId, TaskId};
use crate::agenda::screens::{self, BenchTarget};
use crate::date::CivilDate;
use crate::gesture::{Gesture, GestureKind, Target};
use crate::nav::{Action, DialogKind, Label, Place};
use crate::params::P_DIALOG_GUARD;
use crate::recording::RecordingId;
use crate::time::Millis;
use crate::view::{Bench, ItemSource, Pill, PlayState, QuestionItem, Stop, TasksFilter, ToastKind};

/// What a question dialog is about (the delete dialog's subject is `App::dialog_subject`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DialogTarget {
    Drop(QuestionId),
    Undo(ChangeId),
}

/// The view the Calendar shows.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum CalView {
    #[default]
    Day,
    Week,
    Month,
}

impl CalView {
    /// The view the short chord leads to: day, week, month, day.
    const fn next(self) -> CalView {
        match self {
            CalView::Day => CalView::Week,
            CalView::Week => CalView::Month,
            CalView::Month => CalView::Day,
        }
    }

    /// The chord's word while this view is on show: the view it leads to; the day is `Day` where
    /// the Calendar was opened at an event's date (`anchored`), else `Today`.
    const fn chord_word(self, anchored: bool) -> Label {
        match self.next() {
            CalView::Day if anchored => Label::Day,
            CalView::Day => Label::Today,
            CalView::Week => Label::Week,
            CalView::Month => Label::Month,
        }
    }
}

/// What the application keeps for the navigation of the agenda's screens.
#[derive(Debug, Default)]
pub(super) struct NavFlow {
    /// The day the Calendar shows; `None` is today.
    cal_day: Option<CivilDate>,
    /// Which view the Calendar shows; the week and the month have no events to walk, only dates.
    cal_view: CalView,
    /// The cursor's date in the week and the month view.
    cal_date: Option<CivilDate>,
    /// The view a day view was opened from by B long on a date: BACK returns to it, with the cursor
    /// on the day shown. `None` for the opening day view and any view the chord reached.
    cal_from: Option<CalView>,
    /// The Calendar was just opened and its cursor waits for the agenda (or the clock).
    cal_fresh: bool,
    /// The Calendar shows the list of undated events, stepped to past the last day; the day above is the one it was reached from.
    cal_undated: bool,
    /// The Calendar was opened at an event's date by the event detail's chord: the chord cycle
    /// stays on the date it is on instead of landing on today. Cleared when the
    /// Calendar is opened from the Menu or a shortcut.
    cal_anchored: bool,
    /// The task whose group changed: the cursor of Tasks goes where it is now.
    follow: Option<TaskId>,
    /// Tasks' view; `Today` at every open.
    pub(super) tasks_filter: TasksFilter,
    target: Option<DialogTarget>,
    /// The playback of the workbench below a question, while the question plays its answer: the
    /// one `play` slot is the answer's then, and BACK gives the workbench its own back.
    stash: Option<Play>,
    /// The agenda's state at the last settle: loaded or not, and the record number.
    seen: (bool, u64),
}

/// What the navigation adds to the labels of the screen on show (`nav::LabelState`).
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct NavLabels {
    pub action: Action,
    pub still: bool,
    pub alone: bool,
    /// The Calendar's chord word (`LabelState::chord`).
    pub chord: Option<Label>,
}

impl NavLabels {
    fn acting(action: Action) -> NavLabels {
        NavLabels {
            action,
            ..NavLabels::default()
        }
    }
}

impl NavFlow {
    pub(super) fn dialog_over(&mut self) {
        self.target = None;
    }
}

impl App {
    // --- labels ----------------------------------------------------------------------------

    /// What B long does on the item under the cursor and whether the screen has anything to
    /// walk to, for `nav::labels`.
    pub(super) fn nav_labels(&self) -> NavLabels {
        let cursor = self.path.current().cursor;
        let rows = |total: usize| NavLabels {
            still: total == 0,
            alone: total == 1,
            ..NavLabels::default()
        };
        match &self.screen {
            Screen::Tasks | Screen::ProjectTasks(_) => NavLabels {
                chord: (self.screen == Screen::Tasks).then(|| self.nav.tasks_filter.next().label()),
                ..self.task_labels(cursor)
            },
            Screen::Projects => rows(self.agenda().map_or(0, screens::project_count)),
            Screen::Questions => rows(self.agenda().map_or(0, |a| a.questions().count())),
            Screen::Calendar => self.calendar_labels(),
            Screen::Event(id) => {
                let state = self.event_screen(*id).map(|view| view.label_state());
                NavLabels {
                    still: state.is_none_or(|s| s.still),
                    chord: state.and_then(|s| s.chord),
                    ..NavLabels::default()
                }
            }
            Screen::Question(id) => NavLabels::acting(self.question_action(*id, cursor)),
            Screen::MemoDetail => NavLabels {
                chord: Some(self.memo.view.chord()),
                ..NavLabels::acting(self.bench_action(cursor))
            },
            _ => NavLabels::default(),
        }
    }

    fn task_labels(&self, cursor: usize) -> NavLabels {
        let Some(agenda) = self.agenda() else {
            return NavLabels {
                still: true,
                ..NavLabels::default()
            };
        };
        let (total, task) = self
            .with_task_order(self.tasks_scope(), |order| (order.len(), order.at(cursor)))
            .unwrap_or((0, None));
        let action = match task.and_then(|id| agenda.task(id)) {
            None => Action::Nothing,
            Some(task) if task.done => Action::Is(Label::Open),
            Some(_) => Action::Usual,
        };
        NavLabels {
            action,
            still: total == 0,
            alone: total == 1,
            ..NavLabels::default()
        }
    }

    fn calendar_labels(&self) -> NavLabels {
        let labels = match self.nav.cal_view {
            CalView::Day => self.day_labels(),
            CalView::Week | CalView::Month => NavLabels::default(),
        };
        NavLabels {
            chord: self.calendar_chord(),
            ..labels
        }
    }

    fn day_labels(&self) -> NavLabels {
        let Some(agenda) = self.agenda() else {
            return NavLabels {
                action: Action::Nothing,
                still: true,
                ..NavLabels::default()
            };
        };
        if self.calendar_undated() {
            let rows = screens::undated_count(agenda);
            return NavLabels {
                action: Action::Usual,
                still: rows == 0,
                alone: rows == 1 && screens::last_event_day(agenda).is_none(),
                ..NavLabels::default()
            };
        }
        let Some(day) = self.calendar_day() else {
            return NavLabels {
                action: Action::Nothing,
                still: screens::undated_count(agenda) == 0,
                ..NavLabels::default()
            };
        };
        let events = screens::events_on(agenda, day).len();
        let (still, alone) = screens::calendar_walk(agenda, day, events);
        NavLabels {
            action: if events == 0 {
                Action::Nothing
            } else {
                Action::Usual
            },
            still,
            alone,
            ..NavLabels::default()
        }
    }

    fn question_action(&self, id: QuestionId, cursor: usize) -> Action {
        self.question_screen(id, cursor)
            .map_or(Action::Nothing, |view| view.action())
    }

    fn bench_action(&self, cursor: usize) -> Action {
        let (Some((memo, at)), Some(agenda)) = (self.bench_at(cursor), self.agenda()) else {
            return Action::Usual;
        };
        screens::bench_action(agenda, memo, at)
    }

    // --- the workbench ---------------------------------------------------------------------

    /// The memo of the open detail when it has a result: the detail is then the workbench with its
    /// stops; a memo without one keeps the plain detail's items.
    pub(super) fn bench_memo(&self) -> Option<RecordingId> {
        if self.screen != Screen::MemoDetail {
            return None;
        }
        self.played_result()
    }

    /// The memo open for playback when the agenda holds its result: what a detail under a dialog
    /// is drawn as, whatever the screen on show.
    pub(super) fn played_result(&self) -> Option<RecordingId> {
        let id = self.play.as_ref()?.id;
        self.agenda()?.memo(id).map(|_| id)
    }

    /// The place the cursor is at, with the memo.
    pub(super) fn bench_at(&self, cursor: usize) -> Option<(RecordingId, Bench)> {
        let memo = self.bench_memo()?;
        let places = screens::bench_places(self.agenda(), memo);
        let at = *places.get(cursor.min(places.len().saturating_sub(1)))?;
        Some((memo, at))
    }

    /// The presses on the workbench: A short and B short walk
    /// one level, wrapping there, B long acts; A long in a list is [`App::bench_up`].
    pub(super) fn bench_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        let cursor = self.path.current().cursor;
        let Some((memo, at)) = self.bench_at(cursor) else {
            return;
        };
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => self.bench_walk(memo, cursor, false, fx),
            (Target::B, GestureKind::Short) => self.bench_walk(memo, cursor, true, fx),
            (Target::B, GestureKind::Long) => match at {
                Bench::Main(Stop::Play) => self.toggle_playback(now, fx),
                Bench::Main(Stop::Delete) => self.open_delete_dialog(now, fx),
                Bench::Main(Stop::Pill(pill)) => self.bench_enter(memo, pill, fx),
                Bench::List(pill, at) => {
                    let target = self
                        .agenda()
                        .and_then(|agenda| screens::bench_target(agenda, memo, pill, at));
                    if let Some(target) = target {
                        self.bench_act(now, memo, target, fx);
                    }
                }
            },
            _ => {}
        }
    }

    fn bench_walk(
        &mut self,
        memo: RecordingId,
        cursor: usize,
        forward: bool,
        fx: &mut Vec<Effect>,
    ) {
        let places = screens::bench_places(self.agenda(), memo);
        let cursor = cursor.min(places.len().saturating_sub(1));
        let next = screens::bench_step(&places, cursor, forward);
        if next != cursor {
            self.path.set_cursor(next);
            fx.push(Effect::Render);
        }
    }

    /// B long on a pill: the cursor goes to the first item of its list.
    fn bench_enter(&mut self, memo: RecordingId, pill: Pill, fx: &mut Vec<Effect>) {
        let places = screens::bench_places(self.agenda(), memo);
        if let Some(first) = places.iter().position(|p| *p == Bench::List(pill, 0)) {
            self.path.set_cursor(first);
            fx.push(Effect::Render);
        }
    }

    /// A long in a pill's list: back to the pill, the memo stays. `false` when the
    /// cursor is not in a list and BACK leaves the memo as it always did.
    pub(super) fn bench_up(&mut self, fx: &mut Vec<Effect>) -> bool {
        let Some((memo, Bench::List(pill, _))) = self.bench_at(self.path.current().cursor) else {
            return false;
        };
        let places = screens::bench_places(self.agenda(), memo);
        let Some(at) = places
            .iter()
            .position(|p| *p == Bench::Main(Stop::Pill(pill)))
        else {
            return false;
        };
        self.path.set_cursor(at);
        fx.push(Effect::Render);
        true
    }

    fn bench_act(
        &mut self,
        now: Millis,
        memo: RecordingId,
        target: BenchTarget,
        fx: &mut Vec<Effect>,
    ) {
        match target {
            BenchTarget::Task { id, done } => {
                self.task_done_toast(now, id, !done, fx);
            }
            BenchTarget::Event(id) => {
                self.stop_playback_audio(fx);
                self.open(now, Screen::Event(id), fx);
            }
            BenchTarget::Question(id) => {
                self.stop_playback_audio(fx);
                self.open(now, Screen::Question(id), fx);
            }
            BenchTarget::Undo(change) => match self.undo_change(change, false) {
                Ok(()) => self.show_toast(now, ToastKind::Undone, fx),
                Err(crate::agenda::edit::Rejected::ChangedSince) => {
                    let target = DialogTarget::Undo(change);
                    self.open_target_dialog(now, DialogKind::UndoAnyway, memo, target, fx);
                }
                Err(_) => {}
            },
            BenchTarget::Settled => {}
        }
    }

    /// Marks a task done or open and says so.
    fn task_done_toast(
        &mut self,
        now: Millis,
        id: TaskId,
        done: bool,
        fx: &mut Vec<Effect>,
    ) -> bool {
        if self.edit_task_done(id, done).is_err() {
            return false;
        }
        let kind = if done {
            ToastKind::Done
        } else {
            ToastKind::Reopened
        };
        self.show_toast(now, kind, fx);
        true
    }

    // --- Tasks, project tasks, Projects --------------------------------------------------------

    fn tasks_scope(&self) -> Option<ProjectId> {
        match self.screen {
            Screen::ProjectTasks(project) => Some(project),
            _ => None,
        }
    }

    /// The short chord on Tasks: today → week → inbox → all → today.
    /// Never HOME; the cursor starts the new view at its first row.
    pub(super) fn tasks_chord_press(&mut self, fx: &mut Vec<Effect>) {
        self.nav.tasks_filter = self.nav.tasks_filter.next();
        self.nav.follow = None;
        self.path.set_cursor(0);
        fx.push(Effect::Render);
    }

    /// Tasks and a project's tasks: the shorts walk the rows across the groups,
    /// wrapping; B long toggles the task under the cursor at once.
    pub(super) fn tasks_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        let scope = self.tasks_scope();
        let cursor = self.path.current().cursor;
        let Some(total) = self.with_task_order(scope, |order| order.len()) else {
            return;
        };
        self.nav.follow = None;
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => self.step_cursor_back(total, fx),
            (Target::B, GestureKind::Short) => self.step_cursor(total, fx),
            (Target::B, GestureKind::Long) => {
                let task = self.agenda().and_then(|agenda| {
                    let id = self.with_task_order(scope, |order| order.at(cursor))??;
                    Some((id, agenda.task(id)?.done))
                });
                if let Some((id, done)) = task {
                    if self.task_done_toast(now, id, !done, fx) {
                        self.nav.follow = Some(id);
                    }
                }
            }
            _ => {}
        }
    }

    /// Projects: B long opens the project's tasks.
    pub(super) fn projects_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        let cursor = self.path.current().cursor;
        let Some(total) = self.projects_screen(cursor).map(|v| v.window.total) else {
            return;
        };
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => self.step_cursor_back(total, fx),
            (Target::B, GestureKind::Short) => self.step_cursor(total, fx),
            (Target::B, GestureKind::Long) => {
                let project = self
                    .agenda()
                    .and_then(|agenda| screens::project_at(agenda, cursor));
                if let Some(project) = project {
                    self.open(now, Screen::ProjectTasks(project), fx);
                }
            }
            _ => {}
        }
    }

    // --- the Calendar and the event --------------------------------------------------------------

    /// The day the Calendar shows: the one stepped to, else today; `None` while the clock is not
    /// set and no day was stepped to.
    pub fn calendar_day(&self) -> Option<CivilDate> {
        self.nav
            .cal_day
            .or_else(|| self.moment().map(|moment| moment.today()))
    }

    /// The Calendar opens on today with the cursor on the next event; the cursor
    /// waits for the agenda when it is not in memory yet.
    pub(super) fn calendar_open(&mut self) {
        self.nav.cal_day = None;
        self.nav.cal_view = CalView::Day;
        self.nav.cal_date = None;
        self.nav.cal_from = None;
        self.nav.cal_undated = false;
        self.nav.cal_anchored = false;
        self.nav.cal_fresh = true;
        self.calendar_settle();
    }

    /// The event detail's short chord: the Calendar's day view of the event's
    /// date, pushed on top of the event (BACK returns to it), the cursor on the event. An undated
    /// event has no date to go to; its chord is not labelled and never gets here.
    pub(super) fn event_chord_press(&mut self, now: Millis, id: EventId, fx: &mut Vec<Effect>) {
        let Some(date) = self.event_screen(id).and_then(|view| view.date()) else {
            return;
        };
        let cursor = self
            .agenda()
            .and_then(|agenda| {
                screens::events_on(agenda, date)
                    .iter()
                    .position(|event| event.id == id)
            })
            .unwrap_or(0);
        self.path.push(Place::new(Screen::Calendar));
        self.nav.cal_day = Some(date);
        self.nav.cal_view = CalView::Day;
        self.nav.cal_date = None;
        self.nav.cal_from = None;
        self.nav.cal_undated = false;
        self.nav.cal_anchored = true;
        self.nav.cal_fresh = false;
        self.path.set_cursor(cursor);
        self.goto(now, Screen::Calendar, fx);
    }

    fn calendar_settle(&mut self) {
        if !self.nav.cal_fresh || self.path.current().screen != Screen::Calendar {
            return;
        }
        let (Some(agenda), Some(moment)) = (self.agenda(), self.moment()) else {
            return;
        };
        let events = screens::events_on(agenda, moment.today());
        let now_min = moment.local.clock.secs_of_day() / 60;
        let cursor = screens::opening_cursor(&events, u16::try_from(now_min).ok());
        self.nav.cal_fresh = false;
        self.path.set_cursor(cursor);
    }

    /// The Calendar: the shorts walk the day's events, past the ends they go to the
    /// next or the previous day with an event; B long opens the event.
    pub(super) fn calendar_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        let Some(agenda) = self.agenda() else {
            return;
        };
        if self.nav.cal_view != CalView::Day {
            return self.span_gesture(gesture, fx);
        }
        if self.calendar_undated() {
            return self.undated_gesture(now, gesture, fx);
        }
        let Some(day) = self.calendar_day() else {
            // no clock, no day: B short goes on to the undated list, the only place to go
            if (gesture.target, gesture.kind) == (Target::B, GestureKind::Short)
                && screens::undated_count(agenda) > 0
            {
                self.nav.cal_undated = true;
                self.path.set_cursor(0);
                fx.push(Effect::Render);
            }
            return;
        };
        let events = screens::events_on(agenda, day);
        let cursor = self
            .path
            .current()
            .cursor
            .min(events.len().saturating_sub(1));
        let (before, after) = (
            screens::event_day_beyond(agenda, day, false),
            screens::event_day_beyond(agenda, day, true),
        );
        let on = |date: CivilDate| screens::events_on(agenda, date).len();
        let step = match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) if cursor > 0 => Some((day, cursor - 1)),
            (Target::A, GestureKind::Short) => before.map(|d| (d, on(d).saturating_sub(1))),
            (Target::B, GestureKind::Short) if cursor + 1 < events.len() => Some((day, cursor + 1)),
            (Target::B, GestureKind::Short) => after.map(|d| (d, 0)),
            (Target::B, GestureKind::Long) => {
                if let Some(event) = events.get(cursor) {
                    let id = event.id;
                    self.open(now, Screen::Event(id), fx);
                }
                return;
            }
            _ => None,
        };
        if let Some((day, cursor)) = step {
            self.nav.cal_day = Some(day);
            self.path.set_cursor(cursor);
            fx.push(Effect::Render);
        } else if (gesture.target, gesture.kind) == (Target::B, GestureKind::Short)
            && screens::undated_count(agenda) > 0
        {
            // past the last day with an event: the undated list, after all the days
            self.nav.cal_undated = true;
            self.path.set_cursor(0);
            fx.push(Effect::Render);
        }
    }

    // --- the week and the month view, the chord ---------------------------------------

    /// The week or the month the Calendar shows and the cursor's date; `None` on the day view.
    pub(super) fn calendar_span(&self) -> Option<(CalView, CivilDate)> {
        match (self.nav.cal_view, self.nav.cal_date) {
            (CalView::Week, Some(date)) => Some((CalView::Week, date)),
            (CalView::Month, Some(date)) => Some((CalView::Month, date)),
            _ => None,
        }
    }

    /// The date the chord lands the next view on, and the view: with a clock today (the current
    /// day, week or month, the reached date is not kept); without one the date the Calendar is on
    /// (the stepped day, the cursor's date), else the first dated event; nowhere when the agenda is
    /// not in memory or has no dated event. A week or a month must lie inside the calendar. A
    /// Calendar opened at an event's date stays on the date it is on, clock or not.
    fn chord_landing(&self) -> Option<(CalView, CivilDate)> {
        let agenda = self.agenda()?;
        let next = self.nav.cal_view.next();
        let here = match self.nav.cal_view {
            CalView::Day => self.nav.cal_day,
            CalView::Week | CalView::Month => self.nav.cal_date,
        };
        let today = self.moment().map(|moment| moment.today());
        let first = if self.nav.cal_anchored {
            here.or(today)
        } else {
            today.or(here)
        };
        let date = first.or_else(|| screens::first_event_day(agenda))?;
        (next == CalView::Day || screens::viewable(date)).then_some((next, date))
    }

    /// The chord's word, the view it leads to; `None` where it does nothing (no clock and nothing
    /// dated, or the agenda not loaded yet).
    pub(super) fn calendar_chord(&self) -> Option<Label> {
        self.chord_landing()?;
        Some(self.nav.cal_view.chord_word(self.nav.cal_anchored))
    }

    /// The short chord on the Calendar: day → week → month → day. Never HOME.
    pub(super) fn calendar_chord_press(&mut self, fx: &mut Vec<Effect>) {
        let Some((view, date)) = self.chord_landing() else {
            return;
        };
        self.nav.cal_view = view;
        self.nav.cal_from = None;
        self.nav.cal_undated = false;
        self.path.set_cursor(0);
        if view == CalView::Day {
            if self.nav.cal_anchored {
                self.nav.cal_day = Some(date);
                self.path.set_cursor(self.day_cursor(date));
            } else if self.moment().is_some() {
                self.nav.cal_day = None;
                self.nav.cal_fresh = true;
                self.calendar_settle();
            } else {
                self.nav.cal_day = Some(date);
            }
        } else {
            self.nav.cal_date = Some(date);
        }
        fx.push(Effect::Render);
    }

    /// The week and the month view: the shorts walk the dates, no wrapping, and
    /// past the border the view moves on to the next or the previous week or month because it
    /// shows the week or month of the cursor's date; B long opens the date's day view.
    fn span_gesture(&mut self, gesture: Gesture, fx: &mut Vec<Effect>) {
        let Some((view, date)) = self.calendar_span() else {
            return;
        };
        let walk = |by: i64| date.add_days(by).filter(|&to| screens::viewable(to));
        let to = match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => walk(-1),
            (Target::B, GestureKind::Short) => walk(1),
            (Target::B, GestureKind::Long) => return self.open_day(view, date, fx),
            _ => None,
        };
        if let Some(to) = to {
            self.nav.cal_date = Some(to);
            fx.push(Effect::Render);
        }
    }

    /// The day view's opening cursor on `date`: the next event of today, else the first.
    fn day_cursor(&self, date: CivilDate) -> usize {
        match (self.agenda(), self.moment()) {
            (Some(agenda), Some(moment)) if moment.today() == date => {
                let now_min = u16::try_from(moment.local.clock.secs_of_day() / 60).ok();
                screens::opening_cursor(&screens::events_on(agenda, date), now_min)
            }
            _ => 0,
        }
    }

    /// B long on a date: its day view, with the cursor on the next event of today or the first of
    /// another day; a date without events shows `No events`.
    fn open_day(&mut self, from: CalView, date: CivilDate, fx: &mut Vec<Effect>) {
        let cursor = self.day_cursor(date);
        self.nav.cal_from = Some(from);
        self.nav.cal_view = CalView::Day;
        self.nav.cal_day = Some(date);
        self.nav.cal_undated = false;
        self.path.set_cursor(cursor);
        fx.push(Effect::Render);
    }

    /// BACK from a day view that B long opened on a date returns to the week or the month with
    /// the cursor on the day shown; `false` anywhere else, where BACK leaves the Calendar.
    pub(super) fn calendar_back(&mut self, fx: &mut Vec<Effect>) -> bool {
        if self.screen != Screen::Calendar {
            return false;
        }
        let Some(view) = self.nav.cal_from.take() else {
            return false;
        };
        self.nav.cal_view = view;
        self.nav.cal_undated = false;
        if let Some(day) = self.nav.cal_day.filter(|&day| screens::viewable(day)) {
            self.nav.cal_date = Some(day);
        }
        self.path.set_cursor(0);
        fx.push(Effect::Render);
        true
    }

    /// The Calendar on its list of undated events: the shorts walk the rows (A short on the first
    /// goes back to the last day with an event, B short on the last stays), B long opens the event.
    fn undated_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        let Some(agenda) = self.agenda() else {
            return;
        };
        let total = screens::undated_count(agenda);
        let cursor = self.path.current().cursor.min(total.saturating_sub(1));
        let back = screens::last_event_day(agenda)
            .map(|day| (day, screens::events_on(agenda, day).len().saturating_sub(1)));
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) if cursor > 0 => self.path.set_cursor(cursor - 1),
            (Target::A, GestureKind::Short) => {
                let Some((day, last)) = back else {
                    return;
                };
                self.nav.cal_undated = false;
                self.nav.cal_day = Some(day);
                self.path.set_cursor(last);
            }
            (Target::B, GestureKind::Short) if cursor + 1 < total => {
                self.path.set_cursor(cursor + 1);
            }
            (Target::B, GestureKind::Long) => {
                if let Some(id) = screens::undated_at(agenda, cursor) {
                    self.open(now, Screen::Event(id), fx);
                }
                return;
            }
            _ => return,
        }
        fx.push(Effect::Render);
    }

    /// The Calendar shows the undated list: it was stepped to and still has events.
    pub(super) fn calendar_undated(&self) -> bool {
        self.nav.cal_undated && self.agenda().is_some_and(|a| screens::undated_count(a) > 0)
    }

    /// The event detail: B long opens the source memo's workbench; BACK returns.
    pub(super) fn event_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        let Screen::Event(id) = self.screen else {
            return;
        };
        if (gesture.target, gesture.kind) != (Target::B, GestureKind::Long) {
            return;
        }
        let Some(ItemSource::Memo(memo)) = self.event_screen(id).map(|v| v.source) else {
            return;
        };
        // an event opened from its memo's workbench returns to it, as a second workbench on the
        // path would lose the first one's playback
        let below = self
            .path
            .places()
            .iter()
            .any(|p| p.screen == Screen::MemoDetail);
        if below {
            self.back(now, fx);
        } else {
            self.open_memo_id(now, memo, fx);
        }
    }

    // --- Questions ---------------------------------------------------------------------------

    /// The Questions list: B long opens the question.
    pub(super) fn questions_gesture(
        &mut self,
        now: Millis,
        gesture: Gesture,
        fx: &mut Vec<Effect>,
    ) {
        let cursor = self.path.current().cursor;
        let Some(total) = self.questions_screen(cursor).map(|v| v.window.total) else {
            return;
        };
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => self.step_cursor_back(total, fx),
            (Target::B, GestureKind::Short) => self.step_cursor(total, fx),
            (Target::B, GestureKind::Long) => {
                let question = self
                    .agenda()
                    .and_then(|agenda| screens::question_at(agenda, cursor));
                if let Some(question) = question {
                    self.open(now, Screen::Question(question), fx);
                }
            }
            _ => {}
        }
    }

    /// The answer recording of a question that plays now.
    pub(super) fn answer_is_playing(&self, question: QuestionId) -> bool {
        let answer = self
            .agenda()
            .and_then(|agenda| agenda.question(question))
            .and_then(|q| q.answer);
        answer.is_some()
            && self
                .play
                .as_ref()
                .is_some_and(|p| Some(p.id) == answer && p.state == PlayState::Playing)
    }

    /// One question: the shorts walk its items, B long acts on one.
    pub(super) fn question_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        let Screen::Question(question) = self.screen else {
            return;
        };
        let cursor = self.path.current().cursor;
        let Some(view) = self.question_screen(question, cursor) else {
            return;
        };
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => self.step_cursor_back(view.items.len(), fx),
            (Target::B, GestureKind::Short) => self.step_cursor(view.items.len(), fx),
            (Target::B, GestureKind::Long) => match view.items[view.cursor] {
                QuestionItem::Answer => {
                    self.stop_playback_audio(fx);
                    // a refusal has its toast; a question that is gone is left by the settle
                    let _ = self.answer_question(now, question, fx);
                }
                QuestionItem::Retry => self.question_retry(now, question, fx),
                QuestionItem::Play => self.play_or_pause_answer(now, question, fx),
                QuestionItem::Yes => {
                    self.stop_playback_audio(fx);
                    if self.yes_question(question).is_ok() {
                        self.leave_question(now, question, fx);
                    }
                }
                QuestionItem::Drop => {
                    let memo = self
                        .agenda()
                        .and_then(|agenda| agenda.question(question))
                        .map(|q| q.memo);
                    if let Some(memo) = memo {
                        let target = DialogTarget::Drop(question);
                        self.open_target_dialog(now, DialogKind::DropQuestion, memo, target, fx);
                    }
                }
            },
            _ => {}
        }
    }

    fn play_or_pause_answer(&mut self, now: Millis, question: QuestionId, fx: &mut Vec<Effect>) {
        let answer = self
            .agenda()
            .and_then(|agenda| agenda.question(question))
            .and_then(|q| q.answer);
        if answer.is_some() && self.play.as_ref().map(|p| p.id) == answer {
            self.toggle_playback(now, fx);
        } else {
            // a refusal leaves the question on show
            let _ = self.play_answer(now, question, fx);
        }
    }

    /// A question that ended (`YES`, a drop) is left for the list it was opened from.
    fn leave_question(&mut self, now: Millis, question: QuestionId, fx: &mut Vec<Effect>) {
        if self.path.current().screen == Screen::Question(question) {
            self.path.pop();
        }
        self.leave_question_playback(fx);
        self.show_current(now, fx);
    }

    /// The question was left (the place is popped): its answer's playback ends and a workbench
    /// below gets its own playback back.
    pub(super) fn leave_question_playback(&mut self, fx: &mut Vec<Effect>) {
        self.leave_playback(fx);
        if self.path.current().screen == Screen::MemoDetail {
            self.play = self.nav.stash.take();
        } else {
            self.nav.stash = None;
        }
    }

    /// `PLAY` on a question plays another recording than the workbench below holds.
    pub(super) fn stash_playback_for(&mut self, answer: RecordingId) {
        let below = self
            .path
            .places()
            .iter()
            .any(|p| p.screen == Screen::MemoDetail);
        if below && self.nav.stash.is_none() && self.play.as_ref().is_some_and(|p| p.id != answer) {
            self.nav.stash = self.play.take();
        }
    }

    // --- the dialogs of the questions and the undo ---------------------------------------------------

    /// Opens `Drop this question?` or `Changed since. Undo anyway?` over the screen on show.
    /// `memo` is the recording the dialog names, the question's or the change's.
    fn open_target_dialog(
        &mut self,
        now: Millis,
        kind: DialogKind,
        memo: RecordingId,
        target: DialogTarget,
        fx: &mut Vec<Effect>,
    ) {
        self.pause_for_dialog(now, fx);
        self.dialog_subject = Some(memo);
        self.nav.target = Some(target);
        let under = Box::new(self.path.current().clone());
        self.enter_with(now, Screen::Dialog { kind, under }, false, fx);
        fx.push(Effect::Render);
    }

    /// A playing playback is paused while a dialog is open.
    pub(super) fn pause_for_dialog(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let plays = matches!(self.screen, Screen::MemoDetail | Screen::Question(_))
            && self.play_state() == PlayState::Playing;
        if plays {
            fx.push(Effect::Audio(AudioCmd::Pause));
            if let Some(play) = self.play.as_mut() {
                play.pause(now);
            }
        }
    }

    /// The title of the item `Changed since. Undo anyway?` is about: the
    /// change's own copy, kept when the change was made.
    pub(super) fn dialog_item(&self, kind: DialogKind) -> Option<String> {
        let DialogTarget::Undo(change) = self.nav.target? else {
            return None;
        };
        if kind != DialogKind::UndoAnyway {
            return None;
        }
        let agenda = self.agenda()?;
        let record = agenda.change(change)?;
        Some(agenda.text(record.title).to_owned())
    }

    /// The target of the dialog on show, if it is one of these (the delete dialog has none).
    pub(super) fn dialog_target(&self) -> Option<DialogTarget> {
        self.nav.target
    }

    /// The presses on these dialogs, as the delete dialog's: A short is YES once
    /// `P_DIALOG_GUARD` has passed, B short and A long are NO.
    pub(super) fn target_dialog_gesture(
        &mut self,
        now: Millis,
        gesture: Gesture,
        target: DialogTarget,
        fx: &mut Vec<Effect>,
    ) {
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => {
                if gesture.pressed_at.saturating_since(self.entered) >= P_DIALOG_GUARD {
                    self.confirm_target(now, target, fx);
                }
            }
            (Target::B, GestureKind::Short) | (Target::A, GestureKind::Long) => {
                self.cancel_dialog(now, fx);
            }
            _ => {}
        }
    }

    fn confirm_target(&mut self, now: Millis, target: DialogTarget, fx: &mut Vec<Effect>) {
        let Screen::Dialog { under, .. } = self.screen.clone() else {
            return;
        };
        self.nav.target = None;
        self.dialog_subject = None;
        match target {
            DialogTarget::Drop(question) => {
                self.stop_playback_audio(fx);
                if self.drop_question(question).is_ok() {
                    self.leave_question(now, question, fx);
                    self.show_toast(now, ToastKind::Dropped, fx);
                    return;
                }
                self.back_under(now, &under.screen, fx);
            }
            DialogTarget::Undo(change) => {
                let done = self.undo_change(change, true).is_ok();
                self.back_under(now, &under.screen, fx);
                if done {
                    self.show_toast(now, ToastKind::Undone, fx);
                }
            }
        }
    }

    fn back_under(&mut self, now: Millis, under: &Screen, fx: &mut Vec<Effect>) {
        self.enter_with(now, under.clone(), false, fx);
        self.render_if_ready(now, fx);
    }

    // --- the agenda changed ----------------------------------------------------------------------

    /// Runs at the end of every event: when the agenda was loaded or a record applied while one of
    /// these screens is on show, the cursors are put right and the screen is drawn once.
    pub(super) fn nav_settle(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.calendar_settle();
        let key = (self.agenda().is_some(), self.agenda_seq());
        if key == self.nav.seen {
            return;
        }
        self.nav.seen = key;
        if self.agenda().is_none() {
            return;
        }
        let shown = match &self.screen {
            Screen::Tasks
            | Screen::ProjectTasks(_)
            | Screen::Calendar
            | Screen::Projects
            | Screen::Questions
            | Screen::Question(_)
            | Screen::Event(_) => true,
            Screen::MemoDetail => self.bench_memo().is_some(),
            _ => false,
        };
        if !shown {
            return;
        }
        if self.gone_from_screen() {
            self.path.pop();
            self.leave_question_playback(fx);
            return self.show_current(now, fx);
        }
        self.clamp_cursor();
        self.render_if_ready(now, fx);
    }

    /// The item of the screen on show is not in the agenda any more (a page edit, an answer).
    fn gone_from_screen(&self) -> bool {
        let Some(agenda) = self.agenda() else {
            return false;
        };
        let level = self.path.current().screen == self.screen && self.path.depth() > 1;
        level
            && match &self.screen {
                Screen::Question(id) => agenda.question(*id).is_none(),
                Screen::Event(id) => agenda.event(*id).is_none(),
                Screen::ProjectTasks(id) => agenda.project(*id).is_none_or(|p| p.archived),
                _ => false,
            }
    }

    /// Puts the cursor of the screen on show inside its list, or on the task it follows.
    fn clamp_cursor(&mut self) {
        let cursor = self.path.current().cursor;
        let Some(agenda) = self.agenda() else {
            return;
        };
        let last = |n: usize| cursor.min(n.saturating_sub(1));
        let clamped = match &self.screen {
            Screen::Tasks | Screen::ProjectTasks(_) => {
                let scope = self.tasks_scope();
                let followed = self
                    .nav
                    .follow
                    .and_then(|id| self.with_task_order(scope, |order| order.position(id))?);
                let total = self
                    .with_task_order(scope, |order| order.len())
                    .unwrap_or(0);
                followed.unwrap_or_else(|| last(total))
            }
            Screen::Projects => last(self.projects_screen(cursor).map_or(0, |v| v.window.total)),
            Screen::Questions => last(self.questions_screen(cursor).map_or(0, |v| v.window.total)),
            Screen::Question(id) => last(
                self.question_screen(*id, cursor)
                    .map_or(0, |v| v.items.len()),
            ),
            Screen::Calendar if self.nav.cal_view != CalView::Day => 0,
            Screen::Calendar if self.calendar_undated() => last(screens::undated_count(agenda)),
            Screen::Calendar => match self.calendar_day() {
                Some(day) => last(screens::events_on(agenda, day).len()),
                None => 0,
            },
            Screen::MemoDetail => match self.bench_memo() {
                Some(memo) => last(screens::bench_places(Some(agenda), memo).len()),
                None => cursor,
            },
            _ => cursor,
        };
        self.nav.follow = None;
        self.path.set_cursor(clamped);
    }
}

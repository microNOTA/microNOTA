// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The agenda's views in the application.
//!
//! **Two sources.** Home, the Menu and Standby are drawn on the wake path from the card's derived
//! index (`AgendaState::Index`), and from an index made on the spot once the agenda is loaded; a
//! missing index is "load the agenda" and the numbers are left out. The list
//! screens, the event detail, the questions, the reminder and the workbench need the loaded agenda
//! and answer `None` before it (the screen asks for the load, `Screen::needs_agenda`).
//!
//! The screens' **cursor and day belong to the navigation**: every builder here takes
//! them as arguments and returns plain data (`crate::view`), so the navigation decides what a press
//! changes and asks again for the view. The window of rows is [`ROWS`] (`K_WINDOW`).
//!
//! The `*_screen(..)` builders return `None` until the agenda is loaded and take the cursor, day or
//! stop as arguments. `menu_counts` and `next_event` read the card's index or one built from the
//! loaded agenda, and give `None` without either or without a clock (no sample numbers any more).
//! `Mark::of_both` and `App::waiting_memos` make a memo count once for transcribing and organising;
//! `ReminderFlow.unanswered` is what Standby names after a reminder was left on screen. Tests: `agenda/screens/tests.rs`, `app/tests/agenda_views.rs`,
//! `crates/sim/tests/app_views.rs`.

use std::borrow::Cow;

use super::agenda_nav::CalView;
use super::{AgendaState, App};
use crate::agenda::index::{Index, Moment, Standby};
use crate::agenda::model::{EventId, ProjectId, QuestionId};
use crate::agenda::screens::{self, BenchInput};
use crate::date::{local_date_time, CivilDate};
use crate::nav::{Label, Screen};
use crate::organise::queue::OrgState;
use crate::params::{K_WINDOW, P_ORG_TITLE_MAX};
use crate::recording::RecordingId;
use crate::text::clip_words;
use crate::time::ClockState;
use crate::transcribe::state::MemoState;
use crate::view::{
    AnswerState, Bench, CalendarView, Chrome, EventView, HomeStats, MenuCounts, NextEvent,
    ProjectsView, QuestionView, QuestionsView, ReminderView, Span, TasksView, UndatedView,
    ViewModel, WorkbenchView,
};

/// The rows a list screen builds around its cursor (`K_WINDOW`); a screen may ask for
/// another number.
pub const ROWS: usize = K_WINDOW.rows as usize;

impl App {
    /// Now as the screens need it: the UTC time of the last draw and the local date and time in the
    /// zone in force. `None` while the clock is not set.
    pub(super) fn moment(&self) -> Option<Moment> {
        if self.clock != ClockState::Set {
            return None;
        }
        Moment::at(self.utc?, &self.tz)
    }

    /// The summary Home, the Menu and Standby are drawn from: the card's index, or one made from
    /// the loaded agenda. `None` until either is at hand.
    pub(super) fn day_summary(&self) -> Option<Cow<'_, Index>> {
        match &self.agenda {
            AgendaState::Loaded(agenda) => {
                let moment = self.moment()?;
                match &self.agenda_books.summary {
                    Some(kept) if kept.serves(&moment, &self.tz) => {
                        Some(Cow::Borrowed(kept.index()))
                    }
                    _ => Index::build(agenda, moment.utc, &self.tz).map(Cow::Owned),
                }
            }
            AgendaState::Index(Some(index)) | AgendaState::Loading(Some(index)) => {
                Some(Cow::Borrowed(index))
            }
            _ => None,
        }
    }

    /// Home's strip and band: the numbers and today's timeline from one summary,
    /// which the wake path pays for once.
    pub(super) fn home_day(&self) -> Option<(HomeStats, Vec<Span>)> {
        let now = self.moment()?;
        let summary = self.day_summary()?;
        let home = summary.home(&now)?;
        let stats = HomeStats {
            tasks: home.tasks,
            events: home.events,
        };
        Some((stats, summary.timeline(&now)))
    }

    /// The Menu's counts.
    pub(super) fn menu_counts(&self) -> Option<MenuCounts> {
        let menu = self.day_summary()?.menu(&self.moment()?)?;
        Some(MenuCounts {
            tasks: menu.tasks,
            events: menu.events,
            projects: menu.projects,
            questions: menu.questions,
        })
    }

    /// Standby's line and band: the next-event line and today's
    /// timeline from one summary.
    pub(super) fn standby_day(&self) -> (Option<NextEvent>, Vec<Span>) {
        let Some(now) = self.moment() else {
            return (None, Vec::new());
        };
        let summary = self.day_summary();
        let timeline = summary
            .as_deref()
            .map_or_else(Vec::new, |index| index.timeline(&now));
        (self.next_event(&now, summary.as_deref()), timeline)
    }

    /// The line of what comes next: the reminder left unanswered when the screen went to sleep,
    /// else the next reminder, the next event today or tomorrow, or nothing.
    fn next_event(&self, now: &Moment, summary: Option<&Index>) -> Option<NextEvent> {
        let days_ahead =
            |date: CivilDate| u32::try_from(date.days() - now.today().days()).unwrap_or(0);
        let reminder = |at, title: String| {
            let local = local_date_time(at, &self.tz)?;
            Some(NextEvent::Reminder {
                days_ahead: days_ahead(local.date),
                minute: (local.clock.secs_of_day() / 60) as u16,
                title,
            })
        };
        if let (Some(due), Some(agenda)) = (self.reminder.unanswered, self.agenda()) {
            if let Some(title) =
                screens::reminder_view(agenda, due.item, due.at, (1, 1), &self.tz, self.chrome())
                    .map(|view| view.title)
            {
                return reminder(due.at, title);
            }
        }
        match summary?.standby(now, self.remind())? {
            Standby::Reminder { at, title } => reminder(at, title.to_string()),
            Standby::Event { day, clock, title } => Some(NextEvent::Event {
                days_ahead: days_ahead(day),
                minute: clock.map(|c| (c.secs_of_day() / 60) as u16),
                title: title.to_string(),
            }),
            Standby::Nothing => None,
        }
    }

    /// The generated title of a memo, once its result is known; the list and the
    /// workbench fall back to `Memo 048`.
    pub(super) fn memo_title_of(&self, id: RecordingId) -> Option<String> {
        let title = match &self.agenda {
            AgendaState::Loaded(agenda) => agenda.memo(id).map(|r| agenda.text(r.title)),
            AgendaState::Index(Some(index)) | AgendaState::Loading(Some(index)) => {
                index.memo_title(id)
            }
            _ => None,
        };
        title
            .filter(|t| !t.is_empty())
            .map(|t| clip_words(t, P_ORG_TITLE_MAX))
    }

    /// The memos that wait or are worked on for transcription or organising, each counted once. A waiting question does not count.
    pub(super) fn waiting_memos(&self) -> u32 {
        let transcribing =
            |state: MemoState| matches!(state, MemoState::Queued | MemoState::Working);
        let organising = self
            .org
            .states()
            .filter(|(_, state)| matches!(state, OrgState::Queued | OrgState::Working))
            .filter(|(id, _)| !transcribing(self.tx.queue().state(*id)))
            .count();
        self.tx.counts().pending() + organising as u32
    }

    // --- the screens that need the loaded agenda ----------------------------------------------

    /// The battery, the rail and the glyph of the screen on show.
    pub(super) fn chrome(&self) -> Chrome {
        Chrome {
            battery: self.shown_battery(),
            web: self.web.icon(),
            rail: self.rail,
            glyph: self.tx_glyph(),
        }
    }

    /// Tasks, or the tasks of `project`, the cursor an index into
    /// the whole list.
    pub fn tasks_screen(&self, project: Option<ProjectId>, cursor: usize) -> Option<TasksView> {
        let now = self.moment();
        let agenda = self.agenda()?;
        let chrome = self.chrome();
        self.with_task_order(project, |order| {
            order.view(agenda, project, now.as_ref(), cursor, ROWS, chrome)
        })
    }

    /// The Calendar's day view of `day`. `day` is today when the screen opens.
    pub fn calendar_screen(&self, day: CivilDate, cursor: usize) -> Option<CalendarView> {
        let now = self.moment();
        Some(screens::calendar_view(
            self.agenda()?,
            day,
            now.as_ref(),
            cursor,
            self.chrome(),
        ))
    }

    /// The Calendar's week or month view with the cursor on `date`;
    /// `view` is `Week` or `Month`.
    pub(super) fn span_screen(&self, view: CalView, date: CivilDate) -> Option<ViewModel> {
        let agenda = self.agenda()?;
        let today = self.moment().map(|moment| moment.today());
        Some(match view {
            CalView::Month => {
                let mut month = screens::month_view(agenda, date, today, self.chrome())?;
                month.chord = self.calendar_chord().unwrap_or(Label::Today);
                ViewModel::CalendarMonth(month)
            }
            _ => ViewModel::CalendarWeek(screens::week_view(agenda, date, today, self.chrome())?),
        })
    }

    /// The event detail.
    pub fn event_screen(&self, id: EventId) -> Option<EventView> {
        screens::event_view(self.agenda()?, id, self.chrome())
    }

    /// The Calendar's day, the list of undated events or the event detail as the screen on show
    /// draws it; `None` before the agenda is loaded. With no clock and nothing stepped
    /// to the Calendar is an empty day under `NO CLOCK`.
    pub(super) fn calendar_place_view(&self, screen: &Screen) -> Option<ViewModel> {
        match screen {
            Screen::Calendar => {
                let cursor = self.path_cursor_of(Screen::Calendar);
                if let Some((view, date)) = self.calendar_span() {
                    return self.span_screen(view, date);
                }
                let chord = self.calendar_chord();
                if self.calendar_undated() {
                    let mut view = self.undated_screen(cursor)?;
                    view.chord = chord;
                    return Some(ViewModel::Undated(view));
                }
                let Some(day) = self.calendar_day() else {
                    let mut view = screens::calendar_no_clock_view(self.agenda()?, self.chrome());
                    view.chord = chord;
                    return Some(ViewModel::CalendarDay(view));
                };
                let mut view = self.calendar_screen(day, cursor)?;
                view.chord = chord;
                Some(ViewModel::CalendarDay(view))
            }
            Screen::Event(id) => self.event_screen(*id).map(ViewModel::Event),
            _ => None,
        }
    }

    /// The list of undated events, the cursor an index into it.
    pub fn undated_screen(&self, cursor: usize) -> Option<UndatedView> {
        Some(screens::undated_view(
            self.agenda()?,
            cursor,
            ROWS,
            self.chrome(),
        ))
    }

    /// Projects.
    pub fn projects_screen(&self, cursor: usize) -> Option<ProjectsView> {
        Some(screens::projects_view(
            self.agenda()?,
            cursor,
            ROWS,
            self.chrome(),
        ))
    }

    /// Tasks or the project's tasks as a place of the path shows them: the cursor stored with
    /// the place; `None` before the agenda is loaded.
    pub(super) fn task_list_view(&self, place: &Screen) -> Option<ViewModel> {
        let project = match place {
            Screen::ProjectTasks(project) => Some(*project),
            _ => None,
        };
        let cursor = self.path_cursor_of(place.clone());
        self.tasks_screen(project, cursor).map(ViewModel::TaskList)
    }

    /// Projects as a place of the path shows it.
    pub(super) fn project_list_view(&self, place: &Screen) -> Option<ViewModel> {
        let cursor = self.path_cursor_of(place.clone());
        self.projects_screen(cursor).map(ViewModel::ProjectList)
    }

    /// The Questions list.
    pub fn questions_screen(&self, cursor: usize) -> Option<QuestionsView> {
        Some(screens::questions_view(
            self.agenda()?,
            &self.tz,
            cursor,
            ROWS,
            self.chrome(),
        ))
    }

    /// What the state of a question's answer recording is: recorded and not
    /// settled yet, failed in transcription or in organising, or set aside in either.
    pub fn answer_state(&self, id: QuestionId) -> AnswerState {
        let Some(answer) = self
            .agenda()
            .and_then(|a| a.question(id))
            .and_then(|q| q.answer)
        else {
            return AnswerState::None;
        };
        if self.set_aside_step(answer).is_some() {
            return AnswerState::SetAside;
        }
        let failed = matches!(self.tx.queue().state(answer), MemoState::Failed(_))
            || matches!(self.org.state(answer), OrgState::Failed(_));
        if failed {
            AnswerState::Failed
        } else {
            AnswerState::Waiting
        }
    }

    /// One question with the cursor on its item `cursor`.
    pub fn question_screen(&self, id: QuestionId, cursor: usize) -> Option<QuestionView> {
        let mut view = screens::question_view(
            self.agenda()?,
            id,
            self.answer_state(id),
            cursor,
            self.chrome(),
        )?;
        view.playing = self.answer_is_playing(id);
        Some(view)
    }

    /// Questions, a question or the Reminder as a place of the path shows it; `None` before the
    /// agenda is loaded.
    pub(super) fn question_place_view(&self, place: &Screen) -> Option<ViewModel> {
        match place {
            Screen::Questions => self
                .questions_screen(self.path_cursor_of(Screen::Questions))
                .map(ViewModel::QuestionList),
            Screen::Question(id) => self
                .question_screen(*id, self.path_cursor_of(place.clone()))
                .map(ViewModel::Question),
            Screen::Reminder { .. } => self.reminder_screen().map(ViewModel::Reminder),
            _ => None,
        }
    }

    /// The Reminder screen: the reminder on show and its place among those that
    /// alerted together.
    pub fn reminder_screen(&self) -> Option<ReminderView> {
        let shown = self.reminder_shown()?;
        screens::reminder_view(
            self.agenda()?,
            shown.item,
            shown.at,
            (shown.position, shown.total),
            &self.tz,
            self.chrome(),
        )
    }

    /// The memo detail as a workbench with the cursor at `at`; the
    /// memo is the one open for playback. Before the agenda is loaded, or for a memo that is not
    /// organised, there are no pills and the panel is the plain transcript preview.
    pub fn workbench_screen(&self, at: Bench) -> Option<WorkbenchView> {
        let play = self.play.as_ref()?;
        let meta = self.list.meta(play.id).copied();
        let subject = crate::view::Subject {
            id: play.id,
            recorded_at: meta.and_then(|m| m.recorded_at()),
            tz: self.tz,
        };
        let bench = BenchInput {
            title: self
                .memo_title_of(play.id)
                .unwrap_or_else(|| subject.title()),
            subject,
            length_secs: play.total_secs,
            play: play.state,
            elapsed_secs: play.elapsed_secs,
            preview: self.tx_preview_of(play.id),
        };
        let now = self.moment();
        Some(screens::workbench_view(
            self.agenda(),
            bench,
            now.as_ref(),
            at,
            self.chrome(),
        ))
    }

    /// The places of the open memo's workbench in cursor order.
    pub fn bench_places(&self) -> Vec<Bench> {
        let id = self.play.as_ref().map(|play| play.id);
        id.map_or_else(Vec::new, |id| screens::bench_places(self.agenda(), id))
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The view models of the agenda's screens: the workbench, Tasks, the Calendar's day, the event
//! detail, Projects, Questions, a question and the Reminder.
//!
//! Plain data like the rest of `view`: nothing here reads a clock or a card. Every list screen
//! holds **only the rows it can show** (a window around the cursor) with the position of the
//! window and the size of the whole list, so that `P_CAPACITY` does not change what a draw costs;
//! the builders are `agenda::screens`, the `App` fills the chrome and the cursor.
//! Texts are the user's own words (titles, places, names): the screens clip them, core does not
//! format them, and `Debug` of the views prints them (the views are never logged).
//!
//! Holds `TasksView`, `CalendarView`, `WorkbenchView` and the other view models of the agenda's screens.

use crate::agenda::model::{
    ChangeId, ChangeKind, DayWord, EventId, ProjectId, QuestionId, ReminderState, TaskId,
};
use crate::battery::BatteryReading;
use crate::date::CivilDate;
use crate::nav::{Action, Rail};
use crate::nav::{Label, LabelState};
use crate::recording::RecordingId;
use crate::time::Weekday;
use crate::transcribe::session::Glyph;
use crate::web::WebIcon;

use super::{PlayState, Preview, Subject};

/// What every screen of the shell carries beside its content: the battery and the web icon in the
/// header, the rail and the transcription glyph (set in one place, `App::view`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chrome {
    pub battery: BatteryReading,
    pub web: Option<WebIcon>,
    pub rail: Rail,
    pub glyph: Glyph,
}

/// The window of a list around its cursor: which rows of the whole list are built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    /// The index in the whole list of the first row built.
    pub first: usize,
    /// How many rows the whole list has.
    pub total: usize,
    /// The cursor's index in the whole list, `None` for an empty list.
    pub cursor: Option<usize>,
}

// --- Tasks -------------------------------------------------------------------------------------

/// The groups of the Tasks screen in their order (the overdue ones come after the
/// undated ones since the overdue ones moved).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TaskGroup {
    Today,
    Upcoming,
    NoDate,
    Overdue,
    /// Done in the last `P_TASKS_DONE_DAYS`, newest first.
    Done,
}

/// The due label right of a task: a time for today, a weekday within the week, else a date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DueLabel {
    None,
    /// Due today without a time.
    Today,
    /// Due today at this minute of the day.
    Time(u16),
    /// Due on this day of the coming week.
    Weekday(Weekday),
    Date(CivilDate),
}

/// One row of the Tasks screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskLine {
    pub id: TaskId,
    pub title: String,
    pub done: bool,
    pub group: TaskGroup,
    /// The row is the first of its group: the screen draws the group's heading above it (also
    /// above the first row of a window that starts inside a group).
    pub starts_group: bool,
    /// The sub-project's name when the row is one of a sub-project's tasks in its parent's list
    /// : the heading above the section says it instead of a group, and the
    /// section's rows are in the groups' order without group headings.
    pub under: Option<String>,
    pub due: DueLabel,
    /// Priority 0 to 5; the mark is drawn for 3 and above.
    pub priority: u8,
    /// The task has a reminder that is still to come.
    pub bell: bool,
    /// A reminder of the task was missed.
    pub missed: bool,
}

/// Tasks' five views, in the order of the short chord.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum TasksFilter {
    /// Open tasks due today, then the overdue ones.
    #[default]
    Today,
    /// Open tasks due from today to `P_TASKS_WEEK` days ahead, none overdue.
    Week,
    /// Open overdue tasks only.
    Overdue,
    /// Open tasks of the `Inbox` project, any date.
    Inbox,
    /// Every open task and the recently done ones.
    All,
}

impl TasksFilter {
    /// The view the short chord leads to: today, week, overdue, inbox, all, today.
    pub const fn next(self) -> TasksFilter {
        match self {
            TasksFilter::Today => TasksFilter::Week,
            TasksFilter::Week => TasksFilter::Overdue,
            TasksFilter::Overdue => TasksFilter::Inbox,
            TasksFilter::Inbox => TasksFilter::All,
            TasksFilter::All => TasksFilter::Today,
        }
    }

    /// The view's name, which is also its word on the rail and in the header.
    pub const fn label(self) -> Label {
        match self {
            TasksFilter::Today => Label::Today,
            TasksFilter::Week => Label::Week,
            TasksFilter::Overdue => Label::Overdue,
            TasksFilter::Inbox => Label::Inbox,
            TasksFilter::All => Label::All,
        }
    }
}

/// Which tasks the screen lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TasksScope {
    /// Tasks in one of its views; the header names the view and its open count.
    View(TasksFilter),
    /// One project's tasks; the header names the project.
    Project(String),
}

/// The Tasks screen and the project's tasks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TasksView {
    pub scope: TasksScope,
    /// The window's rows, in the order of the groups.
    pub rows: Vec<TaskLine>,
    pub window: Window,
    /// Open tasks in the scope: the header's right side.
    pub open: u32,
    pub chrome: Chrome,
}

impl TasksView {
    /// The labels' state of the screen as the navigation gives it: nothing to walk
    /// to in an empty list, one row alone, B long `OPEN` on a done task. The drawer labels the
    /// rail from this, so the picture cannot disagree with the gesture.
    pub fn label_state(&self) -> LabelState {
        let done = self
            .window
            .cursor
            .and_then(|at| self.rows.get(at.checked_sub(self.window.first)?))
            .is_some_and(|task| task.done);
        LabelState {
            action: if done {
                Action::Is(Label::Open)
            } else {
                Action::Usual
            },
            still: self.window.total == 0,
            alone: self.window.total == 1,
            chord: match self.scope {
                TasksScope::View(filter) => Some(filter.next().label()),
                TasksScope::Project(_) => None,
            },
            ..LabelState::default()
        }
    }
}

// --- Calendar ----------------------------------------------------------------------------------

/// One event of the Calendar's day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayEvent {
    pub id: EventId,
    pub title: String,
    pub all_day: bool,
    /// Minute of the day the block starts, 0 when it began on an earlier day; 0 for all-day.
    pub start_min: u16,
    /// Minute of the day the block ends, 1440 when it goes on past midnight.
    pub end_min: u16,
    /// No end and no length: a line, not a block.
    pub point: bool,
    pub began_before: bool,
    pub ends_after: bool,
}

/// One timed event of today on Home's and Standby's timeline band: the minutes of
/// the day it covers, cut at the day's edges. No title: the band has no text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// Minute of the day it starts, 0 when it began on an earlier day.
    pub start: u16,
    /// Minute of the day it ends, after `start`, 1440 when it goes on past midnight.
    pub end: u16,
}

/// The Calendar's day view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarView {
    /// `None` while the clock is not set and no day was stepped to: an empty day under the header
    /// `NO CLOCK`, the undated list one step on.
    pub day: Option<CivilDate>,
    pub is_today: bool,
    /// The day's events in the order the cursor walks them: all-day events first, then by start.
    pub events: Vec<DayEvent>,
    pub cursor: Option<usize>,
    /// The hours the day shows, `P_CAL_DAY` widened to the day's first start and last end.
    pub hours: (u8, u8),
    /// The now-line, only on today and with the clock set.
    pub now_min: Option<u16>,
    /// The day's open tasks that are due: the line `n DUE`.
    pub due: u32,
    /// Nothing to walk to (no event here, no other day with one, no undated list): only BACK is
    /// labelled (`LabelState::still`).
    pub still: bool,
    /// Exactly one event and nowhere else to go: the shorts are not labelled.
    pub alone: bool,
    /// What the short chord leads to (`Week`) and is labelled with, `None` where it does nothing:
    /// no clock, no stepped day and no dated event.
    pub chord: Option<Label>,
    pub chrome: Chrome,
}

/// One timed event of a day in the week view, as a block by its time. No title:
/// the week draws none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeekBlock {
    /// Minute of the day the block starts, 0 when it began on an earlier day.
    pub start_min: u16,
    /// Minute of the day the block ends, 1440 when it goes on past midnight.
    pub end_min: u16,
    /// No end and no length: a line, not a block.
    pub point: bool,
}

/// One date of the week or the month: how many events it has and what the week draws of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateCell {
    pub date: CivilDate,
    /// Every event on the date, all-day ones and the blocks beyond `WeekView::BLOCKS_MAX` included:
    /// the status line's `n EVENTS`, the month's squares.
    pub count: u32,
    /// An all-day event covers the date (the week's short bar under the date).
    pub all_day: bool,
    /// The week's timed events by start, at most `WeekView::BLOCKS_MAX`; empty in the month.
    pub blocks: Vec<WeekBlock>,
}

/// The Calendar's week view: Monday to Sunday as columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeekView {
    pub days: [DateCell; 7],
    /// The cursor's date: an index into `days`.
    pub cursor: usize,
    /// Today's index into `days`, `None` while the clock is not set or today is in another week.
    pub today: Option<usize>,
    /// The hours the grid shows, `P_CAL_DAY` widened to the week's first start and last end.
    pub hours: (u8, u8),
    pub chrome: Chrome,
}

impl WeekView {
    /// The blocks of one date that are kept; a busier date is counted in `DateCell::count`.
    pub const BLOCKS_MAX: usize = 12;

    /// The first date of the week, a Monday.
    pub fn monday(&self) -> CivilDate {
        self.days[0].date
    }

    /// The cursor's date.
    pub fn cursor_date(&self) -> CivilDate {
        self.days[self.cursor].date
    }

    /// The labels' state: the shorts walk the dates, B long opens the day, the chord
    /// leads to the month. The drawer labels the rail from this, so the picture cannot disagree
    /// with the gesture.
    pub fn label_state(&self) -> LabelState {
        LabelState {
            chord: Some(Label::Month),
            ..LabelState::default()
        }
    }
}

/// The Calendar's month view: the month's weeks as rows, Monday first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthView {
    /// The first of the month shown.
    pub first: CivilDate,
    /// The 28 to 42 dates of the grid, row by row: the days of the weeks the month touches, the
    /// neighbouring months' days included (`DateCell::blocks` is empty).
    pub cells: Vec<DateCell>,
    /// The cursor's date: an index into `cells`, always a date of the month.
    pub cursor: usize,
    /// Today's index into `cells`, `None` while the clock is not set or today is out of the grid.
    pub today: Option<usize>,
    /// The chord's word: `Today`, or `Day` where the Calendar was opened at an event's date and
    /// the chord leads back to that day.
    pub chord: Label,
    pub chrome: Chrome,
}

impl MonthView {
    /// How many rows of seven the grid has.
    pub fn weeks(&self) -> usize {
        self.cells.len() / 7
    }

    /// Whether the cell at `index` is a date of the month shown (the others are dimmed).
    pub fn in_month(&self, index: usize) -> bool {
        self.cells.get(index).is_some_and(|cell| {
            cell.date.month() == self.first.month() && cell.date.year() == self.first.year()
        })
    }

    /// The cursor's date.
    pub fn cursor_date(&self) -> CivilDate {
        self.cells[self.cursor].date
    }

    /// The labels' state: the chord leads to the day view, today's or the anchored
    /// date's (`chord`).
    pub fn label_state(&self) -> LabelState {
        LabelState {
            chord: Some(self.chord),
            ..LabelState::default()
        }
    }
}

/// One row of the undated-event list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndatedLine {
    pub id: EventId,
    pub title: String,
}

/// The separate list of events whose date was dropped: reached past the last
/// day with an event, never assigned to a day. A window of rows around the cursor, like every list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndatedView {
    pub rows: Vec<UndatedLine>,
    pub window: Window,
    /// Only one row and no day to go back to: the shorts are not labelled.
    pub alone: bool,
    /// The Calendar's chord word, as `CalendarView::chord`.
    pub chord: Option<Label>,
    pub chrome: Chrome,
}

/// How an event spans time, for the detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventSpan {
    /// No start: kept, listed apart.
    Undated,
    AllDay {
        first: CivilDate,
        last: CivilDate,
    },
    Timed {
        date: CivilDate,
        start_min: u16,
        /// The end when there is one (a point has none).
        end: Option<(CivilDate, u16)>,
    },
}

/// When a reminder goes off, as it was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReminderWhen {
    At {
        date: CivilDate,
        minute: u16,
    },
    /// This many minutes before the item's own time.
    Before(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReminderLine {
    pub when: ReminderWhen,
    pub state: ReminderState,
}

/// Where an item came from, as the detail and the workbench say it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemSource {
    Memo(RecordingId),
    /// The memo was deleted and the item kept: `source deleted`.
    Deleted,
    Page,
}

/// The event detail: read-only; the one cursor item is `MEMO` when the event has a
/// source memo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventView {
    pub id: EventId,
    pub title: String,
    pub span: EventSpan,
    pub place: Option<String>,
    pub people: Vec<String>,
    pub notes: Option<String>,
    pub reminders: Vec<ReminderLine>,
    pub source: ItemSource,
    pub chrome: Chrome,
}

impl EventView {
    /// The cursor item `MEMO` exists.
    pub fn has_memo_item(&self) -> bool {
        matches!(self.source, ItemSource::Memo(_))
    }

    /// The date the short chord opens the Calendar at: the start's day;
    /// `None` for an undated event.
    pub fn date(&self) -> Option<CivilDate> {
        match self.span {
            EventSpan::Undated => None,
            EventSpan::AllDay { first: date, .. } | EventSpan::Timed { date, .. } => Some(date),
        }
    }

    /// The labels' state of the screen: the one cursor item and the chord's word `Day` where the
    /// event has a date (the drawer and the dispatch read this one source).
    pub fn label_state(&self) -> LabelState {
        LabelState {
            still: !self.has_memo_item(),
            chord: self.date().map(|_| Label::Day),
            ..LabelState::default()
        }
    }
}

// --- Projects ----------------------------------------------------------------------------------

/// One row of Projects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectLine {
    pub id: ProjectId,
    pub title: String,
    pub done: u32,
    pub total: u32,
    pub open: u32,
    /// The filled segments of the 10-segment bar: done against all tasks, rounded down; 0 for a
    /// project without tasks.
    pub segments: u8,
    /// A sub-project, listed indented below its parent; its counts are its own,
    /// a parent's count its own tasks and its sub-projects'.
    pub child: bool,
}

/// The Projects screen: `Inbox` first, archived projects absent, each parent
/// followed by its sub-projects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectsView {
    pub rows: Vec<ProjectLine>,
    pub window: Window,
    pub chrome: Chrome,
}

impl ProjectsView {
    /// The labels' state of the screen as the navigation gives it.
    pub fn label_state(&self) -> LabelState {
        LabelState {
            still: self.window.total == 0,
            alone: self.window.total == 1,
            ..LabelState::default()
        }
    }
}

// --- Questions ---------------------------------------------------------------------------------

/// One row of the Questions list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionLine {
    pub id: QuestionId,
    /// The model's text; `None` where the question was raised with none and the device words it
    /// from the pending change.
    pub text: Option<String>,
    /// The day the question was raised; `None` without a plausible time.
    pub asked: Option<CivilDate>,
    /// Set for the small hours' question, which the device words from its string tables.
    pub day: Option<DayAsk>,
}

/// The small hours' question: which day the speaker's word meant; the screen
/// words it from its tables, `"Tomorrow": Wed 4 Nov or Thu 5 Nov?`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayAsk {
    pub word: DayWord,
    /// The day that has just begun, the first answer.
    pub began: CivilDate,
    /// The day after it, the second.
    pub other: CivilDate,
}

/// The Questions list, oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionsView {
    pub rows: Vec<QuestionLine>,
    pub window: Window,
    pub chrome: Chrome,
}

impl QuestionsView {
    /// The labels' state of the screen as the navigation gives it.
    pub fn label_state(&self) -> LabelState {
        LabelState {
            still: self.window.total == 0,
            alone: self.window.total == 1,
            ..LabelState::default()
        }
    }
}

/// A candidate of a question, numbered so that an answer can say "the second".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateLine {
    /// 1-based, as the model saw it.
    pub number: u8,
    pub title: String,
    pub is_event: bool,
    pub day: Option<CivilDate>,
    pub minute: Option<u16>,
}

/// What a question is waiting to do, in data the screen words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingView {
    /// A change to one of the candidates.
    Change {
        kind: ChangeKind,
        new_date: Option<CivilDate>,
        new_minute: Option<u16>,
    },
    /// A repeating task that is not created yet.
    Series { title: String },
    /// A task or event that has no such reminder yet.
    Reminder { title: String },
    /// Which of two days a word of the small hours meant.
    Day(DayAsk),
}

/// The state of the answer recording of a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerState {
    /// Nothing recorded.
    None,
    /// `Answer waiting`: recorded, not settled yet.
    Waiting,
    /// `Answer failed`: it could not be transcribed or organised.
    Failed,
    /// `Answer set aside`: it failed its sessions and waits for `RETRY`.
    SetAside,
}

/// The cursor items of a question, in order: `ANSWER` (label `REC`) or, while an
/// answer waits, `PLAY`; `YES` when offered; `DROP`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestionItem {
    Answer,
    /// An answer recording set aside: `RETRY` puts it back, in the place of `ANSWER` and `PLAY`.
    Retry,
    Play,
    Yes,
    Drop,
}

/// One question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionView {
    pub id: QuestionId,
    pub text: Option<String>,
    pub pending: PendingView,
    pub candidates: Vec<CandidateLine>,
    pub answer: AnswerState,
    /// The cursor's items in order, and the one the cursor is on.
    pub items: Vec<QuestionItem>,
    pub cursor: usize,
    /// The answer recording is playing: the `PLAY` item's B long says `PAUSE`.
    pub playing: bool,
    pub chrome: Chrome,
}

impl QuestionView {
    /// What B long does on the item under the cursor. The drawer labels the rail
    /// from this and the dispatch reads it, so the picture cannot disagree with the gesture.
    pub fn action(&self) -> Action {
        match self.items.get(self.cursor) {
            Some(QuestionItem::Answer) => Action::Usual,
            Some(QuestionItem::Retry) => Action::Is(Label::Retry),
            Some(QuestionItem::Play) if self.playing => Action::Is(Label::Pause),
            Some(QuestionItem::Play) => Action::Is(Label::Play),
            Some(QuestionItem::Yes) => Action::Is(Label::Yes),
            Some(QuestionItem::Drop) => Action::Is(Label::Drop),
            None => Action::Nothing,
        }
    }

    /// The labels' state of the screen.
    pub fn label_state(&self) -> LabelState {
        LabelState {
            action: self.action(),
            ..LabelState::default()
        }
    }
}

// --- Reminder ----------------------------------------------------------------------------------

/// The Reminder screen: inverted, no cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReminderView {
    /// An event: B long says `OK`; a task: `DONE`.
    pub event: bool,
    pub title: String,
    /// The local date and minute the reminder was due (`REMINDER 14:00`).
    pub at: Option<(CivilDate, u16)>,
    /// The item's due time or start and its place.
    pub date: Option<CivilDate>,
    pub minute: Option<u16>,
    pub place: Option<String>,
    /// `1/2` when several alerted together: the place of this one and their number.
    pub position: (usize, usize),
    pub chrome: Chrome,
}

impl ReminderView {
    /// The `1/2` is drawn only when several are due.
    pub fn several(&self) -> bool {
        self.position.1 > 1
    }
}

// --- Workbench ---------------------------------------------------------------------------------

/// The pills under the playback strip, each shown only when its count is not zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pill {
    Tasks,
    Events,
    Changes,
}

/// A main stop of the workbench's cursor: `PLAY`, each pill, `DELETE`. A set-aside
/// memo has no workbench, its `RETRY` is a row of the memo detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Play,
    Pill(Pill),
    Delete,
}

/// Where the workbench's cursor is: on a main stop, or on item `usize` of a
/// pill's list. The shorts wrap on each level; the pill's list is shown on its pill and in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bench {
    Main(Stop),
    List(Pill, usize),
}

impl Bench {
    /// The pill the cursor is on or in.
    pub fn pill(self) -> Option<Pill> {
        match self {
            Bench::Main(Stop::Pill(pill)) | Bench::List(pill, _) => Some(pill),
            Bench::Main(Stop::Play | Stop::Delete) => None,
        }
    }
}

impl From<Stop> for Bench {
    fn from(stop: Stop) -> Bench {
        Bench::Main(stop)
    }
}

/// A task the memo created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelTask {
    pub id: TaskId,
    pub title: String,
    pub done: bool,
    pub due: DueLabel,
}

/// An event the memo created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelEvent {
    pub id: EventId,
    pub title: String,
    pub day: Option<CivilDate>,
    pub minute: Option<u16>,
}

/// A change of the memo: applied (with an undo) or held as a question (B long opens it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeWhat {
    Applied { id: ChangeId, undone: bool },
    Asked(QuestionId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelChange {
    pub what: ChangeWhat,
    pub kind: ChangeKind,
    /// The changed item's title as it was when the change was made.
    pub title: String,
    /// The further items the change took in: the row shows the first title and
    /// `+n`; none for a change asked as a question.
    pub more: u32,
}

/// The one panel below the pills.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Panel {
    /// The summary bullets, while the cursor is on `PLAY` or `DELETE`.
    Summary(Vec<String>),
    /// A memo that is not organised: the transcript preview or state line, and no pills.
    Preview(Preview),
    Tasks(Vec<PanelTask>),
    Events(Vec<PanelEvent>),
    Changes(Vec<PanelChange>),
}

/// The memo detail as a workbench.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkbenchView {
    pub subject: Subject,
    /// The generated title, or `Memo 048`.
    pub title: String,
    pub length_secs: u64,
    pub play: PlayState,
    pub elapsed_secs: u64,
    /// The pills with a count above zero, in their order.
    pub pills: Vec<(Pill, u32)>,
    pub panel: Panel,
    /// The summary's first line shown (the scroll's step); 0 at rest and for every other panel.
    pub scroll: usize,
    pub bench: Bench,
    /// What B long does on the stop: the screen's usual action, a label of its own, or nothing.
    pub action: Action,
    /// The short chord's word, the view it leads to.
    pub chord: Option<Label>,
    pub chrome: Chrome,
}

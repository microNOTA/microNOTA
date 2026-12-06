// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Checking and clamping a round-1 answer.
//!
//! [`check`] turns the model's draft into a [`Checked`] result the device can store, in the seven steps
//! of §6.5: lengths and counts, dates, names, reminders, series, questions, events. It never invents
//! or moves a date the model wrote: a written date comes out exactly as written or not at all. A time
//! with no day, a part of the day and "the weekend" are worked out here, from the recording and
//! [`CheckCtx::defaults`]; the model never names
//! the day for those. Everything it cuts or drops is listed in [`Checked::notes`] and
//! nothing is silent.
//!
//! Names: a project written `Work › Alpha` finds the sub-project, or makes one under `Work` when
//! `Work` is an existing top-level project ([`NameRef::parent`]); anything else is a top-level name.
//!
//! The small hours: the items [`small_hours`] moved are the candidates of one
//! `QuestionKind::Day` question (`Pending::Day`, no text of the model's: the device words it), the
//! last question of the memo, so a full memo is the one that does not ask it.
//!
//! Every question carries the model's own text in the memo's language (schema version 2);
//! a question the device must ask for which the model gave no text makes the whole answer unusable
//! ([`MissingQuestion`], a transient bad answer), never an English fallback.
//!
//! The draft's texts are the model's words, so [`Checked`] prints counts only in `Debug`. The parts
//! are plain data for the tests and the agenda, and are not to be logged.
//!
//! `check(Round1, &CheckCtx, Limits) -> Result<Checked, MissingQuestion>` (the limits are the
//! memo's own, `Limits::of` its transcript); `MissingQuestion{kind}` has
//! `outcome(status)`. `Run::resolve(&When, origin) -> Said::{Nothing, Dropped, Placed}` is the one
//! place that works out a task's due, an event's start and a reminder: a written date goes through
//! `place`; no date and a time or a part of the day goes to `next_occurrence`; `weekend` to
//! `dayparts::weekend`; worked-out dates are `Relative` and need `recorded`. A reminder with a day
//! and no time is at `defaults.morning`; a timed event with no usable end gets
//! `EventEnd::Length(event_len minutes)` (a bad spoken end is still noted `EndDropped`, then the
//! default applies); a reschedule keeps "time alone = the item's own date" and takes `day_part` and
//! `weekend` as its time and date. A stored item is never touched by a changed setting: only the
//! next `check` reads it.

use std::fmt;

use crate::agenda::model::{DayWord, REMINDERS_MAX};
use crate::agenda::series::{self, Rule, WeekdaySet};
use crate::date::{CivilDate, Clock, LocalDateTime};
use crate::normalise;
use crate::organise::answer::{bad_answer, OrgOutcome};
use crate::organise::dayparts::{self, day_part_time, next_occurrence, Defaults};
use crate::organise::limits::Limits;
use crate::organise::schema::{
    ChangeDraft, ChangeKind, DateOrigin, DayPartName, EventDraft, ReminderDraft, RepeatDraft,
    RepeatUnit, Round1, TaskDraft,
};
use crate::organise::small_hours;
use crate::params::{
    K_NAME_MAX, K_QST_DAY_CANDIDATES, K_TEXT_MAX, P_ORG_TITLE_MAX, P_QST_MAX, P_QST_PER_MEMO,
    P_REPEAT_HORIZON_YEARS, P_REPEAT_MAX,
};
use crate::text::clip_words;

/// Longest list of tags, people or reminders taken from one item; more are cut and noted.
const LIST_MAX: usize = 20;
/// Longest "before" a reminder may be set, and longest event the length of which is believed.
const BEFORE_MAX_MINUTES: i64 = 7 * 24 * 60;
const EVENT_MAX_MINUTES: i64 = 7 * 24 * 60;
const INTERVAL_MAX: i64 = 999;
const NOTE_SUBJECT_MAX: usize = 40;

/// What the check needs to know besides the answer.
#[derive(Debug, Clone, Copy)]
pub struct CheckCtx<'a> {
    /// When the memo was recorded, in its zone; `None` when the clock was not set.
    pub recorded: Option<LocalDateTime>,
    /// The stored project names (`Inbox` need not be among them).
    pub projects: &'a [String],
    /// Each project's aliases as (alias, the project's stored name): a name the memo says that
    /// matches one finds that project.
    pub project_aliases: &'a [(String, String)],
    /// Each sub-project as (its stored name, its parent's stored name): the context shows it as
    /// `Work › Alpha`, and a name written that way finds it, or makes it under that parent.
    pub project_parents: &'a [(String, String)],
    pub tags: &'a [String],
    /// How many new projects and tags `P_CAPACITY` still allows.
    pub project_slots: usize,
    pub tag_slots: usize,
    /// Questions waiting now, against `P_QST_MAX`.
    pub questions_waiting: usize,
    /// The settings the date rules read, as they are when the round is checked.
    pub defaults: Defaults,
}

/// A project or tag the memo uses: an existing one under its stored spelling, or a new one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameRef {
    pub name: String,
    pub is_new: bool,
    /// For a new project only: the stored name of the existing top-level project it goes under,
    /// when the memo named it.
    pub parent: Option<String>,
}

/// A date the memo gave, as far as it survived the check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dated {
    pub date: Option<CivilDate>,
    /// Only with a date.
    pub clock: Option<Clock>,
    /// The speaker's words, kept even when the date was dropped.
    pub phrase: Option<String>,
    /// `Unknown` when there is no date.
    pub origin: DateOrigin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReminderSpec {
    At {
        date: CivilDate,
        clock: Clock,
    },
    /// Minutes before the item's time.
    Before(u32),
}

/// The instances of a repeating task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepeatPlan {
    pub rule: Rule,
    /// Every instance, in order; one task each, converted with `date::to_utc` on the item's clock.
    pub dates: Vec<CivilDate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskItem {
    pub title: String,
    pub description: Option<String>,
    /// `None` is `Inbox`.
    pub project: Option<NameRef>,
    pub tags: Vec<NameRef>,
    pub priority: u8,
    pub due: Dated,
    pub reminders: Vec<ReminderSpec>,
    pub repeat: Option<RepeatPlan>,
}

/// How an event ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventEnd {
    /// No end and no length: a point in the day, never an invented end.
    Point,
    Until {
        date: CivilDate,
        clock: Option<Clock>,
    },
    Length(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventItem {
    pub title: String,
    pub start: Dated,
    pub end: EventEnd,
    pub place: Option<String>,
    pub people: Vec<String>,
    pub notes: Option<String>,
    pub reminders: Vec<ReminderSpec>,
}

impl EventItem {
    /// An event without a start time is an all-day event.
    pub fn all_day(&self) -> bool {
        self.start.clock.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeItem {
    pub kind: ChangeKind,
    pub phrase: String,
    /// The speaker means every item that fits ("both", "all of them"): the follow-up may name
    /// several candidates and, when they are the same item twice, they are changed without a
    /// question.
    pub all: bool,
    /// Only for a reschedule: the new date, the new time, or both.
    pub new_date: Option<CivilDate>,
    pub new_time: Option<Clock>,
    pub origin: DateOrigin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemRef {
    /// An index into [`Checked::tasks`].
    Task(usize),
    Event(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestionKind {
    /// A repeating task has no end: the model's `until_question`.
    SeriesEnd,
    /// The series is over `P_REPEAT_MAX` or `P_REPEAT_HORIZON_YEARS`: the model's `until_question`
    /// and the numbers.
    SeriesCap,
    /// The series has no first date or a rule the device does not handle: the model's `rule_question`.
    SeriesRule,
    /// A reminder whose time cannot be placed: the model's reminder `question`.
    ReminderTime,
    /// Which day "tomorrow" meant in a memo recorded in the small hours: the
    /// device words it, the model gives no text.
    Day,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pending {
    /// The task is not created until the question is answered.
    Series {
        task: Box<TaskItem>,
        rule: Option<Rule>,
    },
    /// The item exists, without this reminder.
    Reminder {
        item: ItemRef,
        phrase: Option<String>,
    },
    /// The items placed on `began`, the day that has just begun, for the word they used; `other` is
    /// the day after it.
    Day {
        word: DayWord,
        began: CivilDate,
        other: CivilDate,
        items: Vec<ItemRef>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionDraft {
    pub kind: QuestionKind,
    /// The model's words in the memo's language, with the cap's numbers (`≤ 100 × · ≤ 2 y`) added for
    /// [`QuestionKind::SeriesCap`].
    pub text: String,
    /// The item's title, for the device's wording and the notes.
    pub title: String,
    pub pending: Pending,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteKind {
    /// A text or a list was cut to its limit.
    Cut,
    /// Tasks, events or changes beyond the memo's limit (`P_ITEMS_MAX` to `P_ITEMS_LONG`) were cut.
    ItemsCut,
    /// An item without a title was dropped.
    Untitled,
    /// A date (or a time without its date) could not be trusted and was dropped.
    DateDropped,
    /// An event's end or length could not be trusted and was dropped.
    EndDropped,
    /// A new project did not fit `P_CAPACITY`: the task went to `Inbox`.
    ProjectFull,
    TagFull,
    /// A change that could not be placed was dropped; nothing is changed.
    ChangeDropped,
    /// A question beyond `P_QST_PER_MEMO` or `P_QST_MAX` was not asked.
    QuestionDropped,
    PriorityClamped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub kind: NoteKind,
    pub count: usize,
    /// What it was about, at most 40 characters.
    pub subject: String,
}

/// The checked result of one memo's round 1.
#[derive(Clone, PartialEq, Eq)]
pub struct Checked {
    /// BCP 47, or `und`.
    pub language: String,
    pub title: String,
    pub summary: Vec<String>,
    pub tags: Vec<NameRef>,
    pub people: Vec<String>,
    pub projects: Vec<NameRef>,
    pub events: Vec<EventItem>,
    pub tasks: Vec<TaskItem>,
    pub changes: Vec<ChangeItem>,
    pub questions: Vec<QuestionDraft>,
    pub notes: Vec<Note>,
    /// How each task's and event's date was worked out (the field log's `k=date`).
    pub resolutions: Vec<DateRes>,
}

/// How a task's due date or an event's start was worked out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateKind {
    /// A full date, as the speaker said it.
    Explicit,
    /// A date the model worked out from a relative word.
    Relative,
    /// A date the model worked out from "tomorrow".
    Tomorrow,
    /// A date the model worked out from "the day after tomorrow".
    DayAfter,
    /// A part of the day with no date: its next occurrence.
    DayPart,
    Weekend,
    /// A time with no date: its next occurrence.
    Time,
    /// Said, but it could not be trusted or worked out.
    Dropped,
    /// Nothing about a moment.
    Nothing,
}

impl DateKind {
    pub const fn word(self) -> &'static str {
        match self {
            DateKind::Explicit => "explicit",
            DateKind::Relative => "rel",
            DateKind::Tomorrow => "tomorrow",
            DateKind::DayAfter => "day_after",
            DateKind::DayPart => "daypart",
            DateKind::Weekend => "weekend",
            DateKind::Time => "time",
            DateKind::Dropped => "dropped",
            DateKind::Nothing => "none",
        }
    }
}

/// One item's date resolution: the kind, the days from the recording's day to the result and whether the
/// small hours moved it one day back (`off` is then the moved day's).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateRes {
    pub kind: DateKind,
    pub off: Option<i64>,
    pub shifted: bool,
    /// The item is a candidate of the small hours' question the check drafted.
    pub asked: bool,
}

impl fmt::Debug for Checked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Checked(<{} tasks, {} events, {} changes, {} questions, {} notes>)",
            self.tasks.len(),
            self.events.len(),
            self.changes.len(),
            self.questions.len(),
            self.notes.len()
        )
    }
}

/// The answer cannot be used: the device must ask a question and the model gave it no text. It
/// never reaches a log with the answer's words, only the kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MissingQuestion {
    pub kind: QuestionKind,
}

impl MissingQuestion {
    /// The class the organiser acts on: a broken answer is transient, the memo stays queued and the
    /// try is counted.
    pub fn outcome<T>(self, status: u16) -> OrgOutcome<T> {
        bad_answer(status)
    }
}

/// The names of the project or tag kind: existing spellings win, new ones are made while slots last.
struct Book {
    /// Key, name, new in this memo, the parent it was made under.
    entries: Vec<(String, String, bool, Option<String>)>,
    /// The keys of the sub-projects, none of which can be a parent; `None` for tags, which have no
    /// parents.
    subs: Option<Vec<String>>,
    slots: usize,
}

enum Resolved {
    Empty,
    Found(NameRef),
    Full,
}

/// Between a parent's name and its sub-project's, as the context shows them.
pub const PARENT_SEP: char = '\u{203a}';

impl Book {
    /// The names first, then the aliases under their project's name, so a name wins over an alias.
    fn new(
        existing: &[String],
        aliases: &[(String, String)],
        parents: Option<&[(String, String)]>,
        slots: usize,
    ) -> Book {
        let entries = existing
            .iter()
            .map(|name| (normalise::key(name), name.clone(), false, None))
            .chain(
                aliases
                    .iter()
                    .map(|(alias, name)| (normalise::key(alias), name.clone(), false, None)),
            )
            .collect();
        let subs =
            parents.map(|parents| parents.iter().map(|(sub, _)| normalise::key(sub)).collect());
        Book {
            entries,
            subs,
            slots,
        }
    }

    fn resolve(&mut self, name: &str) -> Resolved {
        let key = normalise::key(name);
        if key.is_empty() {
            return Resolved::Empty;
        }
        if let Some(found) = self.found(&key) {
            return Resolved::Found(found);
        }
        let (parent, name) = self.split_parent(name);
        if let Some(found) = self.found(&normalise::key(name)) {
            return Resolved::Found(found);
        }
        if self.slots == 0 {
            return Resolved::Full;
        }
        self.slots -= 1;
        self.entries
            .push((normalise::key(name), name.to_string(), true, parent.clone()));
        Resolved::Found(NameRef {
            name: name.to_string(),
            is_new: true,
            parent,
        })
    }

    fn found(&self, key: &str) -> Option<NameRef> {
        let (_, stored, is_new, parent) = self.entries.iter().find(|(k, ..)| k == key)?;
        Some(NameRef {
            name: stored.clone(),
            is_new: *is_new,
            parent: parent.clone(),
        })
    }

    /// `Work › Alpha`: the stored name of an existing top-level project and the sub-project's name.
    /// Anything else is the whole name, top-level.
    fn split_parent<'n>(&self, name: &'n str) -> (Option<String>, &'n str) {
        let (Some(subs), Some((parent, sub))) = (&self.subs, name.split_once(PARENT_SEP)) else {
            return (None, name);
        };
        let (parent, sub) = (parent.trim(), sub.trim());
        let key = normalise::key(parent);
        let top = key != "inbox" && !subs.contains(&key);
        match self.found(&key) {
            Some(found) if top && !found.is_new && !sub.is_empty() => (Some(found.name), sub),
            _ if sub.is_empty() => (None, parent),
            _ => (None, sub),
        }
    }
}

/// Checks and clamps a round-1 answer (in its seven steps). Whatever the model wrote, the result
/// holds only values inside the limits, and no date the model did not write. A question the device
/// must ask without text from the model is an error (the first one found).
pub fn check(draft: Round1, ctx: &CheckCtx, limits: Limits) -> Result<Checked, MissingQuestion> {
    let mut run = Run::new(ctx, limits);
    let title = run.name(&draft.title, P_ORG_TITLE_MAX, "title");
    let summary = run.summary(&draft.summary);
    let tags = run.tag_list(&draft.tags, "tags");
    let people = run.people(&draft.people);
    let projects = run.project_list(&draft.projects);
    let mut tasks = Vec::new();
    for t in run.limit_items(&draft.tasks, "tasks") {
        if let Some(task) = run.task(t, tasks.len()) {
            tasks.push(task);
        }
    }
    let mut events = Vec::new();
    for e in run.limit_items(&draft.events, "events") {
        if let Some(event) = run.event(e, events.len()) {
            events.push(event);
        }
    }
    let changes = run
        .limit_items(&draft.changes, "changes")
        .iter()
        .filter_map(|c| run.change(c))
        .collect();
    if let Some(kind) = run.missing {
        return Err(MissingQuestion { kind });
    }
    run.day_question(&tasks, &events);
    run.cap_questions();
    Ok(Checked {
        language: language(&draft.language),
        title,
        summary,
        tags,
        people,
        projects,
        events,
        tasks,
        changes,
        questions: run.questions,
        notes: run.notes,
        resolutions: run.resolutions,
    })
}

fn language(raw: &str) -> String {
    let tag = raw.trim();
    let shaped = (2..=35).contains(&tag.len())
        && tag.starts_with(|c: char| c.is_ascii_alphabetic())
        && tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if shaped {
        tag.to_string()
    } else {
        "und".to_string()
    }
}

struct Run {
    limits: Limits,
    recorded: Option<LocalDateTime>,
    defaults: Defaults,
    notes: Vec<Note>,
    projects: Book,
    tags: Book,
    questions: Vec<QuestionDraft>,
    /// The first question the model gave no text for.
    missing: Option<QuestionKind>,
    waiting: usize,
    resolutions: Vec<DateRes>,
    /// The items the small hours moved, for the day question.
    moved: Vec<Moved>,
}

/// An item the small hours moved one day back: the word it used, the day it is on now and the number
/// of its resolution.
#[derive(Debug, Clone, Copy)]
struct Moved {
    word: DayWord,
    item: ItemRef,
    day: CivilDate,
    res: usize,
}

impl Run {
    fn new(ctx: &CheckCtx, limits: Limits) -> Run {
        Run {
            limits,
            recorded: ctx.recorded,
            defaults: ctx.defaults,
            notes: Vec::new(),
            projects: Book::new(
                ctx.projects,
                ctx.project_aliases,
                Some(ctx.project_parents),
                ctx.project_slots,
            ),
            tags: Book::new(ctx.tags, &[], None, ctx.tag_slots),
            questions: Vec::new(),
            missing: None,
            waiting: ctx.questions_waiting,
            resolutions: Vec::new(),
            moved: Vec::new(),
        }
    }

    fn note(&mut self, kind: NoteKind, count: usize, subject: &str) {
        let flat: String = subject
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(NOTE_SUBJECT_MAX)
            .collect();
        self.notes.push(Note {
            kind,
            count,
            subject: flat.trim().to_string(),
        });
    }

    // --- Step 1: lengths and counts ---------------------------------------------------------

    /// One line of text: control characters become spaces, the ends are trimmed, the text is cut to `max` characters.
    fn text(&mut self, raw: &str, max: usize, subject: &str) -> String {
        self.line(raw, max, subject, |flat| {
            flat.chars()
                .take(max)
                .collect::<String>()
                .trim_end()
                .to_string()
        })
    }

    /// A title or a name: as [`Run::text`], but a cut ends at a word with an ellipsis.
    fn name(&mut self, raw: &str, max: usize, subject: &str) -> String {
        self.line(raw, max, subject, |flat| clip_words(flat, max))
    }

    fn line(
        &mut self,
        raw: &str,
        max: usize,
        subject: &str,
        cut: impl FnOnce(&str) -> String,
    ) -> String {
        let flat: String = raw
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let flat = flat.trim();
        if flat.chars().count() > max {
            self.note(NoteKind::Cut, 1, subject);
            return cut(flat);
        }
        flat.to_string()
    }

    fn opt(&mut self, raw: Option<&String>, max: usize, subject: &str) -> Option<String> {
        let text = self.text(raw?, max, subject);
        (!text.is_empty()).then_some(text)
    }

    /// The first `max` of a list; the rest is cut and noted.
    fn limit<'a, T>(&mut self, items: &'a [T], max: usize, subject: &str) -> &'a [T] {
        if items.len() > max {
            self.note(NoteKind::Cut, items.len() - max, subject);
        }
        &items[..items.len().min(max)]
    }

    /// The first tasks, events or changes the memo's [`Limits`] allow; the rest is cut and noted.
    fn limit_items<'a, T>(&mut self, items: &'a [T], subject: &str) -> &'a [T] {
        let max = self.limits.items;
        if items.len() > max {
            self.note(NoteKind::ItemsCut, items.len() - max, subject);
        }
        &items[..items.len().min(max)]
    }

    fn summary(&mut self, bullets: &[String]) -> Vec<String> {
        let mut kept = Vec::new();
        for bullet in bullets {
            let text = self.text(bullet, K_TEXT_MAX, "summary");
            if text.is_empty() {
                continue;
            }
            if kept.len() == self.limits.summary {
                self.note(NoteKind::Cut, 1, "summary");
                break;
            }
            kept.push(text);
        }
        kept
    }

    fn people(&mut self, names: &[String]) -> Vec<String> {
        let mut people: Vec<String> = Vec::new();
        for raw in self.limit(names, LIST_MAX, "people") {
            let name = self.name(raw, K_NAME_MAX, "name");
            let key = normalise::key(&name);
            if !key.is_empty() && !people.iter().any(|p| normalise::key(p) == key) {
                people.push(name);
            }
        }
        people
    }

    fn priority(&mut self, raw: i64, subject: &str) -> u8 {
        match u8::try_from(raw) {
            Ok(p) if p <= 5 => p,
            _ => {
                self.note(NoteKind::PriorityClamped, 1, subject);
                if raw < 0 {
                    0
                } else {
                    5
                }
            }
        }
    }

    // --- Step 2: dates ----------------------------------------------------------------------

    /// A date exactly as written, when every rule lets it stand: it exists, it is a full date, its
    /// origin is not `none`, a relative one has a recording time, and it is no later than
    /// `P_REPEAT_HORIZON_YEARS` after the recording day. Never a different date.
    fn place(&self, text: &str, origin: DateOrigin) -> Option<CivilDate> {
        let date = CivilDate::parse(text)?;
        match origin {
            DateOrigin::Unknown => return None,
            DateOrigin::Explicit => {}
            _ if self.recorded.is_none() => return None,
            _ => {}
        }
        match self.recorded {
            Some(at) => (date <= series::horizon(at.date)?).then_some(date),
            None => Some(date),
        }
    }

    /// What the memo said about a day and a time, worked out:
    /// a written date is judged by [`Run::place`]; a time or a part of the day with no date is its next
    /// occurrence after the recording; "the weekend" is the coming `P_WEEKEND_DAY`. A part of the day
    /// is a time (the morning follows the setting). Worked-out dates have origin `Relative` and need
    /// the recording time.
    fn resolve(&self, when: &When, origin: DateOrigin) -> Said {
        let clock = match (when.time, when.part) {
            (Some(text), _) => match Clock::parse(text) {
                Some(clock) => Some(clock),
                None => return Said::Dropped,
            },
            (None, Some(part)) => Some(day_part_time(part.part(), &self.defaults)),
            (None, None) => None,
        };
        if let Some(text) = when.date {
            return match self.place(text, origin) {
                Some(date) => Said::Placed(date, clock, origin),
                None => Said::Dropped,
            };
        }
        let derived = if when.weekend {
            self.recorded
                .and_then(|at| dayparts::weekend(at, &self.defaults))
        } else {
            clock.and_then(|clock| self.recorded.and_then(|at| next_occurrence(clock, at)))
        };
        match derived {
            Some(date) => Said::Placed(date, clock, DateOrigin::Relative),
            None if when.weekend || clock.is_some() => Said::Dropped,
            None => Said::Nothing,
        }
    }

    fn dated(
        &mut self,
        when: &When,
        phrase: Option<&String>,
        origin: DateOrigin,
        subject: &str,
    ) -> Dated {
        let phrase = self.opt(phrase, K_TEXT_MAX, subject);
        let none = |phrase| Dated {
            date: None,
            clock: None,
            phrase,
            origin: DateOrigin::Unknown,
        };
        let said = self.resolve(when, origin);
        self.resolutions.push(self.resolution(when, &said));
        match said {
            Said::Nothing => none(phrase),
            Said::Dropped => {
                self.note(NoteKind::DateDropped, 1, subject);
                none(phrase)
            }
            Said::Placed(date, clock, origin) => Dated {
                date: Some(date),
                clock,
                phrase,
                origin,
            },
        }
    }

    /// The small hours: an item that used "tomorrow" or "the day after tomorrow" in a memo
    /// recorded between midnight and `P_SMALL_HOURS_END` moves one day back, and its resolution
    /// (number `at`) says so.
    fn small_hours(
        &mut self,
        at: usize,
        word: bool,
        date: &mut Option<CivilDate>,
        end: Option<&mut EventEnd>,
        reminders: &mut [ReminderSpec],
    ) {
        if !word || !small_hours::is_small_hours(self.recorded) {
            return;
        }
        if small_hours::shift(date, end, reminders) {
            if let Some(res) = self.resolutions.get_mut(at) {
                res.shifted = true;
                res.off = res.off.map(|off| off - 1);
            }
        }
    }

    /// Notes an item the small hours moved (its resolution `at` says so) as a candidate of the day
    /// question; `day` is where it is now.
    fn moved(&mut self, at: usize, origin: DateOrigin, item: ItemRef, day: Option<CivilDate>) {
        let shifted = self.resolutions.get(at).is_some_and(|res| res.shifted);
        let word = match origin {
            DateOrigin::Tomorrow => DayWord::Tomorrow,
            DateOrigin::DayAfterTomorrow => DayWord::DayAfter,
            _ => return,
        };
        if let (true, Some(day)) = (shifted, day) {
            self.moved.push(Moved {
                word,
                item,
                day,
                res: at,
            });
        }
    }

    /// The kind of a resolution and its distance from the recording's day, for the field log.
    fn resolution(&self, when: &When, said: &Said) -> DateRes {
        let (kind, date) = match said {
            Said::Nothing => (DateKind::Nothing, None),
            Said::Dropped => (DateKind::Dropped, None),
            Said::Placed(date, _, origin) => {
                let kind = if when.date.is_some() && *origin == DateOrigin::Explicit {
                    DateKind::Explicit
                } else if when.date.is_some() {
                    match origin {
                        DateOrigin::Tomorrow => DateKind::Tomorrow,
                        DateOrigin::DayAfterTomorrow => DateKind::DayAfter,
                        _ => DateKind::Relative,
                    }
                } else if when.weekend {
                    DateKind::Weekend
                } else if when.part.is_some() {
                    DateKind::DayPart
                } else {
                    DateKind::Time
                };
                (kind, Some(*date))
            }
        };
        let off = date
            .zip(self.recorded)
            .map(|(date, at)| date.days() - at.date.days());
        DateRes {
            kind,
            off,
            shifted: false,
            asked: false,
        }
    }

    // --- Step 3: names ----------------------------------------------------------------------

    fn project(&mut self, raw: &str) -> Option<NameRef> {
        let name = self.name(raw, K_NAME_MAX, "name");
        if normalise::key(&name) == "inbox" {
            return None;
        }
        match self.projects.resolve(&name) {
            Resolved::Found(found) => Some(found),
            Resolved::Empty => None,
            Resolved::Full => {
                self.note(NoteKind::ProjectFull, 1, &name);
                None
            }
        }
    }

    fn project_list(&mut self, names: &[String]) -> Vec<NameRef> {
        let mut projects: Vec<NameRef> = Vec::new();
        for raw in self.limit(names, LIST_MAX, "projects") {
            if let Some(found) = self.project(raw) {
                if !projects.contains(&found) {
                    projects.push(found);
                }
            }
        }
        projects
    }

    fn tag_list(&mut self, names: &[String], subject: &str) -> Vec<NameRef> {
        let mut tags: Vec<NameRef> = Vec::new();
        for raw in self.limit(names, LIST_MAX, subject) {
            let name = self.name(raw, K_NAME_MAX, "name");
            match self.tags.resolve(&name) {
                Resolved::Found(found) if !tags.contains(&found) => tags.push(found),
                Resolved::Full => self.note(NoteKind::TagFull, 1, &name),
                _ => {}
            }
        }
        tags
    }

    // --- Step 4: reminders ------------------------------------------------------------------

    /// A reminder at a local date and time, or minutes before an item that has a time; anything else
    /// cannot be placed. A time with no day is the next such time and a day with no time is
    /// at `P_MORNING`: neither is a question. A date needs a recording time
    /// to be judged.
    fn reminder(&self, r: &ReminderDraft, anchored: bool) -> Option<ReminderSpec> {
        let when = When {
            date: r.at_date.as_ref(),
            time: r.at_time.as_ref(),
            part: r.day_part,
            weekend: r.weekend,
        };
        if when.said() {
            self.recorded?;
            let Said::Placed(date, clock, _) = self.resolve(&when, DateOrigin::Explicit) else {
                return None;
            };
            let clock = clock.unwrap_or(self.defaults.morning);
            return Some(ReminderSpec::At { date, clock });
        }
        let minutes = r.before_minutes?;
        if !anchored || !(1..=BEFORE_MAX_MINUTES).contains(&minutes) {
            return None;
        }
        u32::try_from(minutes).ok().map(ReminderSpec::Before)
    }

    /// The reminders that can be placed, and the phrase and question of those that cannot.
    fn reminders(
        &mut self,
        drafts: &[ReminderDraft],
        anchored: bool,
    ) -> (Vec<ReminderSpec>, Vec<Unplaced>) {
        let mut placed = Vec::new();
        let mut unplaced = Vec::new();
        for draft in self.limit(drafts, REMINDERS_MAX, "reminders") {
            match self.reminder(draft, anchored) {
                Some(spec) => placed.push(spec),
                None => unplaced.push(Unplaced {
                    phrase: self.opt(draft.phrase.as_ref(), K_TEXT_MAX, "reminder"),
                    question: self.opt(draft.question.as_ref(), K_TEXT_MAX, "question"),
                }),
            }
        }
        (placed, unplaced)
    }

    // --- Step 5: series ---------------------------------------------------------------------

    fn series(&mut self, rep: &RepeatDraft, due: &Dated) -> Series {
        let rule = due
            .date
            .and_then(|first| Some((first, rule_of(rep, first)?)));
        let Some((first, rule)) = rule else {
            let ask = self.opt(rep.rule_question.as_ref(), K_TEXT_MAX, "question");
            return Series::Ask(QuestionKind::SeriesRule, ask, None);
        };
        let ask = self.opt(Some(&rep.until_question), K_TEXT_MAX, "question");
        let until = self
            .recorded
            .and(rep.until_date.as_deref())
            .and_then(CivilDate::parse);
        let Some(until) = until else {
            return Series::Ask(QuestionKind::SeriesEnd, ask, Some(rule));
        };
        match series::expand(rule, first, until) {
            Ok(dates) if dates.is_empty() => Series::Ask(QuestionKind::SeriesEnd, ask, Some(rule)),
            Ok(dates) => Series::Plan(RepeatPlan { rule, dates }),
            Err(_) => {
                let numbers = format!("≤ {P_REPEAT_MAX} × · ≤ {P_REPEAT_HORIZON_YEARS} y");
                let text = ask.map(|q| format!("{q} {numbers}"));
                Series::Ask(QuestionKind::SeriesCap, text, Some(rule))
            }
        }
    }

    // --- Tasks, events, changes -------------------------------------------------------------

    /// `index` is the position the task gets in the result.
    fn task(&mut self, t: &TaskDraft, index: usize) -> Option<TaskItem> {
        let title = self.text(&t.title, K_TEXT_MAX, "task");
        if title.is_empty() {
            self.note(NoteKind::Untitled, 1, "task");
            return None;
        }
        let description = self.opt(t.description.as_ref(), K_TEXT_MAX, &title);
        let project = t.project.as_deref().and_then(|p| self.project(p));
        let tags = self.tag_list(&t.tags, &title);
        let priority = self.priority(t.priority, &title);
        let when = When {
            date: t.due_date.as_ref(),
            time: t.due_time.as_ref(),
            part: t.day_part,
            weekend: t.weekend,
        };
        let at = self.resolutions.len();
        let due = self.dated(&when, t.date_phrase.as_ref(), t.date_origin, &title);
        let word = due.origin.is_word() || (!when.said() && t.date_origin.is_word());
        let anchored = due.date.is_some() && due.clock.is_some();
        let (reminders, unplaced) = self.reminders(&t.reminders, anchored);
        let mut task = TaskItem {
            title,
            description,
            project,
            tags,
            priority,
            due,
            reminders,
            repeat: None,
        };
        self.small_hours(at, word, &mut task.due.date, None, &mut task.reminders);
        if let Some(rep) = &t.repeat {
            match self.series(rep, &task.due) {
                Series::Plan(plan) => task.repeat = Some(plan),
                Series::Ask(kind, text, rule) => {
                    let title = task.title.clone();
                    self.ask(
                        kind,
                        text,
                        title,
                        Pending::Series {
                            task: Box::new(task),
                            rule,
                        },
                    );
                    return None;
                }
            }
        }
        if let (false, Some(day)) = (when.said(), day_of_reminders(&task.reminders)) {
            task.due.date = Some(day);
            task.due.origin = if t.date_origin.is_word() {
                t.date_origin
            } else {
                DateOrigin::Relative
            };
        }
        if task.repeat.is_none() {
            self.moved(at, t.date_origin, ItemRef::Task(index), task.due.date);
        }
        for Unplaced { phrase, question } in unplaced {
            let pending = Pending::Reminder {
                item: ItemRef::Task(index),
                phrase,
            };
            self.ask(
                QuestionKind::ReminderTime,
                question,
                task.title.clone(),
                pending,
            );
        }
        Some(task)
    }

    fn event(&mut self, e: &EventDraft, index: usize) -> Option<EventItem> {
        let title = self.text(&e.title, K_TEXT_MAX, "event");
        if title.is_empty() {
            self.note(NoteKind::Untitled, 1, "event");
            return None;
        }
        let when = When {
            date: e.start_date.as_ref(),
            time: e.start_time.as_ref(),
            part: e.day_part,
            weekend: e.weekend,
        };
        let at = self.resolutions.len();
        let mut start = self.dated(&when, e.date_phrase.as_ref(), e.date_origin, &title);
        let mut end = self.end(e, &start, &title);
        let place = self.opt(e.place.as_ref(), K_TEXT_MAX, &title);
        let people = self.people(&e.people);
        let notes = self.opt(e.notes.as_ref(), K_TEXT_MAX, &title);
        let anchored = start.date.is_some() && start.clock.is_some();
        let (mut reminders, unplaced) = self.reminders(&e.reminders, anchored);
        let word = start.origin.is_word();
        self.small_hours(at, word, &mut start.date, Some(&mut end), &mut reminders);
        self.moved(at, start.origin, ItemRef::Event(index), start.date);
        for Unplaced { phrase, question } in unplaced {
            let pending = Pending::Reminder {
                item: ItemRef::Event(index),
                phrase,
            };
            self.ask(QuestionKind::ReminderTime, question, title.clone(), pending);
        }
        Some(EventItem {
            title,
            start,
            end,
            place,
            people,
            notes,
            reminders,
        })
    }

    /// An event's end: the stated end if it is after the start, else the stated length, else for a
    /// timed event `P_EVT_LEN`, stored like a spoken length; an all-day event or one
    /// without a start has none.
    fn end(&mut self, e: &EventDraft, start: &Dated, title: &str) -> EventEnd {
        let stated = e.end_date.is_some() || e.end_time.is_some() || e.length_minutes.is_some();
        let (Some(first), true) = (start.date, stated) else {
            if stated {
                self.note(NoteKind::EndDropped, 1, title);
            }
            return self.default_end(start);
        };
        let end = self
            .stated_end(e, first, start)
            .or_else(|| self.stated_length(e, start));
        if end.is_none() {
            self.note(NoteKind::EndDropped, 1, title);
        }
        end.unwrap_or_else(|| self.default_end(start))
    }

    /// The length a timed event without a usable end gets; read when the round is checked, so a
    /// stored item keeps its own.
    fn default_end(&self, start: &Dated) -> EventEnd {
        if start.date.is_none() || start.clock.is_none() {
            return EventEnd::Point;
        }
        let minutes = self.defaults.event_len.get() / 60_000;
        EventEnd::Length(u32::try_from(minutes).unwrap_or(u32::MAX).max(1))
    }

    fn stated_end(&self, e: &EventDraft, first: CivilDate, start: &Dated) -> Option<EventEnd> {
        if e.end_date.is_none() && e.end_time.is_none() {
            return None;
        }
        let date = match &e.end_date {
            Some(text) => self.place(text, start.origin)?,
            None => first,
        };
        let clock = match &e.end_time {
            Some(text) => Some(Clock::parse(text)?),
            None => None,
        };
        let clock = clock.filter(|_| start.clock.is_some());
        let after = date > first
            || (date == first && matches!((start.clock, clock), (Some(s), Some(c)) if c > s));
        after.then_some(EventEnd::Until { date, clock })
    }

    fn stated_length(&self, e: &EventDraft, start: &Dated) -> Option<EventEnd> {
        let minutes = e.length_minutes?;
        if start.clock.is_none() || !(1..=EVENT_MAX_MINUTES).contains(&minutes) {
            return None;
        }
        u32::try_from(minutes).ok().map(EventEnd::Length)
    }

    /// A change is kept only when everything it says can be placed; otherwise nothing is changed.
    fn change(&mut self, c: &ChangeDraft) -> Option<ChangeItem> {
        let phrase = self.text(&c.phrase, K_TEXT_MAX, "change");
        let reschedule = matches!(
            c.kind,
            ChangeKind::RescheduleTask | ChangeKind::RescheduleEvent
        );
        let new_date = c.new_date.as_deref().filter(|_| reschedule);
        let new_time = c.new_time.as_deref().filter(|_| reschedule);
        let weekend = c.weekend && reschedule && new_date.is_none();
        let part = c.day_part.filter(|_| reschedule && new_time.is_none());
        let date = match new_date {
            Some(text) => self.place(text, c.date_origin),
            None if weekend => self
                .recorded
                .and_then(|at| dayparts::weekend(at, &self.defaults)),
            None => None,
        };
        let clock = match new_time {
            Some(text) => Clock::parse(text),
            None => part.map(|part| day_part_time(part.part(), &self.defaults)),
        };
        let placed = (new_date.is_none() && !weekend) || date.is_some();
        let timed = new_time.is_none() || clock.is_some();
        let something = date.is_some() || clock.is_some();
        let sound = !phrase.is_empty() && placed && timed && (!reschedule || something);
        if !sound {
            self.note(NoteKind::ChangeDropped, 1, &phrase);
            return None;
        }
        Some(ChangeItem {
            kind: c.kind,
            phrase,
            all: c.all,
            new_date: date,
            new_time: clock,
            origin: match (date, new_date) {
                (None, _) => DateOrigin::Unknown,
                (Some(_), Some(_)) => c.date_origin.stored(),
                (Some(_), None) => DateOrigin::Relative,
            },
        })
    }

    // --- Step 6: questions ------------------------------------------------------------------

    /// Raises a question with the model's text; without text the answer is unusable.
    fn ask(&mut self, kind: QuestionKind, text: Option<String>, title: String, pending: Pending) {
        let Some(text) = text else {
            self.missing.get_or_insert(kind);
            return;
        };
        self.questions.push(QuestionDraft {
            kind,
            text,
            title,
            pending,
        });
    }

    /// One question for the memo's moved items: the first word class found, the items
    /// on that class's day (at most `K_QST_DAY_CANDIDATES`; the rest keep the provisional day and
    /// show in the field log as `sh=1` lines without `q=1`). It counts against `P_QST_PER_MEMO` like
    /// the others and is the last of them, so it is the one a full memo does not ask.
    fn day_question(&mut self, tasks: &[TaskItem], events: &[EventItem]) {
        let Some(first) = self.moved.first().copied() else {
            return;
        };
        let Some(other) = first.day.add_days(1) else {
            return;
        };
        let same = |m: &&Moved| m.word == first.word && m.day == first.day;
        let items: Vec<Moved> = self
            .moved
            .iter()
            .filter(same)
            .take(K_QST_DAY_CANDIDATES)
            .copied()
            .collect();
        let title = match first.item {
            ItemRef::Task(i) => tasks.get(i).map(|t| t.title.clone()),
            ItemRef::Event(i) => events.get(i).map(|e| e.title.clone()),
        }
        .unwrap_or_default();
        let room = P_QST_MAX.saturating_sub(self.waiting).min(P_QST_PER_MEMO);
        if self.questions.len() >= room {
            self.note(NoteKind::QuestionDropped, 1, &title);
            return;
        }
        for m in &items {
            if let Some(res) = self.resolutions.get_mut(m.res) {
                res.asked = true;
            }
        }
        self.questions.push(QuestionDraft {
            kind: QuestionKind::Day,
            text: String::new(),
            title,
            pending: Pending::Day {
                word: first.word,
                began: first.day,
                other,
                items: items.iter().map(|m| m.item).collect(),
            },
        });
    }

    /// At most `P_QST_PER_MEMO` for this memo and `P_QST_MAX` waiting in all; the rest are not
    /// asked and noted. A series whose question is not asked is not created.
    fn cap_questions(&mut self) {
        let room = P_QST_MAX.saturating_sub(self.waiting).min(P_QST_PER_MEMO);
        if self.questions.len() <= room {
            return;
        }
        let dropped: Vec<QuestionDraft> = self.questions.drain(room..).collect();
        for question in dropped {
            self.note(NoteKind::QuestionDropped, 1, &question.title);
        }
    }
}

/// What a memo said about one moment: the model's date and time, a part of the day instead of the time,
/// "the weekend" instead of the date.
struct When<'a> {
    date: Option<&'a String>,
    time: Option<&'a String>,
    part: Option<DayPartName>,
    weekend: bool,
}

impl When<'_> {
    fn said(&self) -> bool {
        self.date.is_some() || self.time.is_some() || self.part.is_some() || self.weekend
    }
}

/// The outcome of [`Run::resolve`].
enum Said {
    /// The memo said nothing about a moment.
    Nothing,
    /// It said something that cannot be trusted or worked out.
    Dropped,
    Placed(CivilDate, Option<Clock>, DateOrigin),
}

/// The day a task without a due date gets from its reminders: the earliest `At` one's;
/// a `Before` reminder needs a due time, so it never gives a day.
fn day_of_reminders(reminders: &[ReminderSpec]) -> Option<CivilDate> {
    reminders
        .iter()
        .filter_map(|r| match r {
            ReminderSpec::At { date, .. } => Some(*date),
            ReminderSpec::Before(_) => None,
        })
        .min()
}

/// A reminder the device cannot place: the speaker's words and the model's question about it.
struct Unplaced {
    phrase: Option<String>,
    question: Option<String>,
}

enum Series {
    Plan(RepeatPlan),
    Ask(QuestionKind, Option<String>, Option<Rule>),
}

/// The device's rule for a repeat, or `None` when it is not one the device handles: a monthly repeat
/// every two or more months (knows only a day of the month).
fn rule_of(rep: &RepeatDraft, first: CivilDate) -> Option<Rule> {
    let n = u16::try_from(rep.interval.clamp(1, INTERVAL_MAX)).ok()?;
    Some(match rep.every {
        RepeatUnit::Day => Rule::Days(n),
        RepeatUnit::Week => {
            let days: Vec<_> = rep.weekdays.iter().map(|d| d.weekday()).collect();
            Rule::Weeks {
                n,
                weekdays: WeekdaySet::of(&days),
            }
        }
        RepeatUnit::Month if n > 1 => return None,
        RepeatUnit::Month => {
            let day = rep
                .month_day
                .and_then(|d| u8::try_from(d).ok())
                .filter(|d| (1..=31).contains(d));
            Rule::MonthDay(day.unwrap_or(first.day()))
        }
    })
}

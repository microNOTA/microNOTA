// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The derived summary a wake draws Home, Standby and the Menu from, without loading the agenda
//!
//! The index is **derived**: [`Index::build`] makes it from the [`Agenda`] and nothing else, so a
//! missing, damaged or unreadable file is rebuilt, never repaired ([`Index::decode`] fails closed).
//! It holds the counts, what is due or happening in the window of `K_INDEX_DAYS` days from the day
//! it was built for, the next reminders, the generated memo titles and the hidden answer ids.
//!
//! **Staleness.** The only thing time changes is "today". A day later the window still holds what
//! the screens need, so [`Index::home`], [`Index::menu`] and [`Index::standby`] answer for any day
//! inside it (a task due yesterday is overdue today) and return `None` outside it: the caller then
//! loads the agenda. [`Index::is_stale`] tells the caller to rebuild when it has the agenda.
//! A change of time zone moves every reminder instant and the day itself: rebuilding is the
//! caller's cue; the index does not know the zone it was built in.
//!
//! The words of a memo are private: `Debug` prints counts, never a title.
//!
//! `index::event_begins` and `index::event_between` are the calendar's rule for an event in a range of days

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::agenda::days::{visit_task_days, Why, LAST_DAY};
use crate::agenda::model::{Agenda, End, Event, ItemRef};
use crate::agenda::reminder;
use crate::connect::{Remind, Slot};
use crate::date::{local_date_time, CivilDate, Clock, LocalDateTime};
use crate::params::{K_INDEX_DAYS, K_NAME_MAX, P_ORG_TITLE_MAX};
use crate::recording::RecordingId;
use crate::text::clip_words;
use crate::time::UnixSecs;
use crate::tz::TzRule;
use crate::view::Span;

/// Raised with any change of the file's shape; another number is rebuilt, not read.
pub const SCHEMA: u32 = 2;
/// How many of the next reminders the index keeps.
pub const NEXT_REMINDERS: usize = 5;

pub(crate) const MIN_PER_DAY: i64 = 24 * 60;

#[cfg(test)]
thread_local! {
    static BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times [`Index::build`] ran on this thread (a test counts the builds an event makes).
#[cfg(test)]
pub(crate) fn builds_made() -> usize {
    BUILDS.with(std::cell::Cell::get)
}

/// The local minute (since 1970-01-01 00:00) of a date and time of day.
pub(crate) fn local_minute(date: CivilDate, minute_of_day: i64) -> i64 {
    date.days() * MIN_PER_DAY + minute_of_day
}

pub(crate) fn clock_minute(clock: Clock) -> i64 {
    clock.secs_of_day() / 60
}

/// Now, as the screens need it: the UTC instant (reminders) and the local date and time (the day,
/// events). The caller builds it with the zone rule in force.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    pub utc: UnixSecs,
    pub local: LocalDateTime,
}

impl Moment {
    /// `None` outside the years 1970 … 9999 local.
    pub fn at(utc: UnixSecs, rule: &TzRule) -> Option<Moment> {
        Some(Moment {
            utc,
            local: local_date_time(utc, rule)?,
        })
    }

    pub fn today(&self) -> CivilDate {
        self.local.date
    }

    fn minute(&self) -> i64 {
        local_minute(self.local.date, clock_minute(self.local.clock))
    }
}

/// The open tasks placed on one day of the window by `days::task_days`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayCount {
    #[serde(with = "civil")]
    pub day: CivilDate,
    /// Placed on the day, by the due date or a pending reminder, and not overdue on it.
    pub n: u32,
    /// Due on the day: late from the next day on, whether a reminder rings then or not.
    pub due: u32,
}

/// An event that overlaps the window. Undated events never appear.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventLine {
    pub id: u32,
    /// At most `K_NAME_MAX` characters.
    pub title: String,
    /// The day it starts.
    #[serde(with = "civil")]
    pub day: CivilDate,
    /// The start's minute of the day; `None` for an all-day event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minute: Option<u16>,
    /// The first local minute (since 1970-01-01 00:00) after it: an all-day event lasts to the end of
    /// its last day, a point in the day lasts its own minute.
    pub end: i64,
}

impl EventLine {
    pub fn clock(&self) -> Option<Clock> {
        let m = self.minute?;
        Clock::new((m / 60) as u8, (m % 60) as u8)
    }

    fn start(&self) -> i64 {
        local_minute(self.day, self.minute.map_or(0, i64::from))
    }

    fn on(&self, day: CivilDate) -> bool {
        self.start() < local_minute(day, MIN_PER_DAY) && self.end > local_minute(day, 0)
    }
}

/// A reminder to come: its UTC instant and its item's title.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReminderLine {
    pub at: i64,
    /// At most `K_NAME_MAX` characters.
    pub title: String,
    /// The connection's row number (`Slot::number`) of a reminder from the other side, 0 for the device's own:
    /// the file keeps both and the reader filters with the switches.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub o: u8,
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

impl ReminderLine {
    /// Whether this reminder may ring under the switches `remind`.
    pub fn rings(&self, remind: Remind) -> bool {
        self.o == 0 || Slot::from_number(self.o).is_some_and(|slot| remind.on(slot))
    }
}

/// A memo that has a result (it is organised: the list's square is neither hatched nor failed).
/// Queued and failed memos are known from the `.OGS` scan, not from here.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoLine {
    /// The recording's number.
    pub memo: u32,
    /// The generated title, at most `P_ORG_TITLE_MAX` characters; may be empty.
    pub title: String,
}

/// What Home's stat strip and idle band show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Home {
    /// Open tasks due today or overdue.
    pub tasks: u32,
    /// Today's events not yet ended.
    pub events: u32,
}

/// The Menu's counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Menu {
    /// Open tasks.
    pub tasks: u32,
    /// Today's events.
    pub events: u32,
    /// Projects that are not archived, `Inbox` included.
    pub projects: u32,
    /// Questions waiting.
    pub questions: u32,
}

/// Standby's next-event line, in the order it prefers: waiting questions are the
/// Menu's alone (rev 1.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standby<'a> {
    /// The next reminder, whatever its distance.
    Reminder {
        at: UnixSecs,
        title: &'a str,
    },
    /// The first event today or tomorrow that has not ended.
    Event {
        day: CivilDate,
        clock: Option<Clock>,
        title: &'a str,
    },
    Nothing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Not JSON of this shape.
    Syntax,
    /// Another `schema`: the file is rebuilt, not read.
    Schema,
    /// Readable, but the lists are out of order or a time is out of range.
    Damaged,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::Syntax => "not a valid index",
            Error::Schema => "an index of another schema",
            Error::Damaged => "the index is damaged",
        })
    }
}

impl std::error::Error for Error {}

/// The derived summary (see the module comment). Immutable once built.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Index {
    schema: u32,
    /// The day it was built for; the window is this day and the `K_INDEX_DAYS` after it.
    #[serde(with = "civil")]
    day: CivilDate,
    /// Open tasks.
    tasks: u32,
    projects: u32,
    questions: u32,
    /// Open tasks due before `day`.
    overdue: u32,
    /// Open tasks placed on each day of the window, ascending, days with none left out.
    due: Vec<DayCount>,
    /// By start, then id.
    events: Vec<EventLine>,
    /// Ascending by instant, at most [`NEXT_REMINDERS`].
    reminders: Vec<ReminderLine>,
    /// By recording number.
    memos: Vec<MemoLine>,
    /// Recordings of waiting questions' answers, ascending: not listed as memos.
    hidden: Vec<u32>,
}

impl fmt::Debug for Index {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Index")
            .field("day", &self.day)
            .field("tasks", &self.tasks)
            .field("events", &self.events.len())
            .field("reminders", &self.reminders.len())
            .field("memos", &self.memos.len())
            .finish_non_exhaustive()
    }
}

impl Index {
    /// Summarises `agenda` as of `now` in the zone `rule`. `None` where `now` has no local date
    /// (outside 1970 … 9999); the caller guarantees the clock is set.
    pub fn build(agenda: &Agenda, now: UnixSecs, rule: &TzRule) -> Option<Index> {
        #[cfg(test)]
        BUILDS.with(|builds| builds.set(builds.get() + 1));
        let day = local_date_time(now, rule)?.date;
        let last = day.add_days(i64::from(K_INDEX_DAYS));
        let (tasks, overdue, due) = task_counts(agenda, day, last);
        Some(Index {
            schema: SCHEMA,
            day,
            tasks,
            projects: agenda.projects().filter(|p| !p.archived).count() as u32,
            questions: agenda.questions().len() as u32,
            overdue,
            due,
            events: event_lines(agenda, day, last),
            reminders: reminder_lines(agenda, now, rule),
            memos: agenda
                .memos()
                .map(|m| MemoLine {
                    memo: m.memo.number(),
                    title: clip_words(agenda.text(m.title), P_ORG_TITLE_MAX),
                })
                .collect(),
            hidden: hidden_answers(agenda),
        })
    }

    /// The day it was built for.
    pub fn day(&self) -> CivilDate {
        self.day
    }

    /// The day changed since it was built: rebuild when the agenda is at hand.
    pub fn is_stale(&self, today: CivilDate) -> bool {
        self.day != today
    }

    /// Whether the window holds `day`: what the three views say is exact for it.
    fn covers(&self, day: CivilDate) -> bool {
        day >= self.day
            && self
                .day
                .add_days(i64::from(K_INDEX_DAYS))
                .is_none_or(|last| day <= last)
    }

    /// Home's numbers; `None` where the window does not hold today.
    pub fn home(&self, now: &Moment) -> Option<Home> {
        let today = now.today();
        if !self.covers(today) {
            return None;
        }
        let became_late: u32 = self
            .due
            .iter()
            .filter(|d| d.day < today)
            .map(|d| d.due)
            .sum();
        let on_today = self.due.iter().find(|d| d.day == today).map_or(0, |d| d.n);
        let minute = now.minute();
        Some(Home {
            tasks: self.overdue + became_late + on_today,
            events: self.on(today).filter(|e| e.end > minute).count() as u32,
        })
    }

    /// Today's timed events as minute spans for the timeline band: past ones too,
    /// cut at the day's edges, all-day events left out, ordered by start then end. Empty where the
    /// window does not hold today. One pass over the events, nothing allocated but the result.
    pub fn timeline(&self, now: &Moment) -> Vec<Span> {
        let today = now.today();
        if !self.covers(today) {
            return Vec::new();
        }
        let from = local_minute(today, 0);
        let mut spans: Vec<Span> = self
            .on(today)
            .filter(|e| e.minute.is_some())
            .map(|e| Span {
                start: (e.start() - from).clamp(0, MIN_PER_DAY) as u16,
                end: (e.end - from).clamp(0, MIN_PER_DAY) as u16,
            })
            .filter(|s| s.end > s.start)
            .collect();
        crate::sorted::by_key(&mut spans, |s| (s.start, s.end));
        spans
    }

    /// The Menu's counts; `None` where the window does not hold today.
    pub fn menu(&self, now: &Moment) -> Option<Menu> {
        let today = now.today();
        if !self.covers(today) {
            return None;
        }
        Some(Menu {
            tasks: self.tasks,
            events: self.on(today).count() as u32,
            projects: self.projects,
            questions: self.questions,
        })
    }

    /// Standby's line; `None` where the window does not hold both today and tomorrow. A reminder of the other side
    /// shows only with its connection's switch in `remind`.
    pub fn standby(&self, now: &Moment, remind: Remind) -> Option<Standby<'_>> {
        let today = now.today();
        let tomorrow = today.add_days(1).unwrap_or(today);
        if !self.covers(today) || !self.covers(tomorrow) {
            return None;
        }
        if let Some(r) = self
            .reminders
            .iter()
            .find(|r| r.at > now.utc.get() && r.rings(remind))
        {
            return Some(Standby::Reminder {
                at: UnixSecs::new(r.at),
                title: &r.title,
            });
        }
        let minute = now.minute();
        let event = self
            .events
            .iter()
            .find(|e| e.end > minute && e.day <= tomorrow);
        Some(match event {
            Some(e) => Standby::Event {
                day: e.day,
                clock: e.clock(),
                title: &e.title,
            },
            None => Standby::Nothing,
        })
    }

    fn on(&self, day: CivilDate) -> impl Iterator<Item = &EventLine> + '_ {
        self.events.iter().filter(move |e| e.on(day))
    }

    /// The memos that have a result, by recording number.
    pub fn memos(&self) -> &[MemoLine] {
        &self.memos
    }

    /// The generated title of an organised memo; `None` when it has no result or no title.
    pub fn memo_title(&self, id: RecordingId) -> Option<&str> {
        let at = self
            .memos
            .binary_search_by_key(&id.number(), |m| m.memo)
            .ok()?;
        Some(self.memos[at].title.as_str()).filter(|title| !title.is_empty())
    }

    /// An answer recording of a waiting question: left out of the memo list.
    pub fn is_hidden(&self, id: RecordingId) -> bool {
        self.hidden.binary_search(&id.number()).is_ok()
    }

    /// The next reminders, earliest first.
    pub fn reminders(&self) -> &[ReminderLine] {
        &self.reminders
    }

    /// The file's text.
    pub fn encode(&self) -> Result<String, Error> {
        serde_json::to_string(self).map_err(|_| Error::Syntax)
    }

    /// Reads the file; any error means the caller rebuilds.
    pub fn decode(text: &str) -> Result<Index, Error> {
        let index: Index = serde_json::from_str(text).map_err(|_| Error::Syntax)?;
        if index.schema != SCHEMA {
            return Err(Error::Schema);
        }
        index.check()?;
        Ok(index)
    }

    /// The order the lookups rely on, and the ranges the accessors rely on.
    fn check(&self) -> Result<(), Error> {
        let ok = self.due.is_sorted_by(|a, b| a.day < b.day)
            && self.events.is_sorted_by_key(|e| (e.start(), e.id))
            && self
                .events
                .iter()
                .all(|e| e.minute.is_none_or(|m| i64::from(m) < MIN_PER_DAY) && e.end > e.start())
            && self.reminders.len() <= NEXT_REMINDERS
            && self.reminders.is_sorted_by_key(|r| r.at)
            && self.memos.is_sorted_by(|a, b| a.memo < b.memo)
            && self.hidden.is_sorted_by(|a, b| a < b);
        ok.then_some(()).ok_or(Error::Damaged)
    }
}

/// Open tasks, those due before `day`, and those placed on each day up to `last` (the due day
/// and the pending reminders' days, once each, `days::task_days`).
fn task_counts(
    agenda: &Agenda,
    day: CivilDate,
    last: Option<CivilDate>,
) -> (u32, u32, Vec<DayCount>) {
    let mut open = 0;
    let mut overdue = 0;
    let mut by_day: BTreeMap<CivilDate, (u32, u32)> = BTreeMap::new();
    for task in agenda.tasks().filter(|t| !t.done) {
        open += 1;
        let due = task.body.due.map(|w| w.date);
        overdue += u32::from(due.is_some_and(|d| d < day));
        visit_task_days(agenda, task, day, last.unwrap_or(LAST_DAY), |d, why| {
            let (n, late) = by_day.entry(d).or_default();
            *n += u32::from(due.is_none_or(|due| d <= due));
            *late += u32::from(why != Why::Reminder);
        });
    }
    let due = by_day
        .into_iter()
        .map(|(day, (n, due))| DayCount { day, n, due })
        .collect();
    (open, overdue, due)
}

/// How an event is placed: its first day, its start's minute of the day (none for an all-day
/// event) and the first local minute after it. An end before the start is a point in the day.
pub(crate) fn extent(event: &Event) -> Option<(CivilDate, Option<u16>, i64)> {
    let start = event.start?;
    let first = local_minute(start.date, 0);
    let Some(clock) = start.clock else {
        let last = match event.end {
            End::Until { date, .. } if date > start.date => date,
            _ => start.date,
        };
        return Some((start.date, None, local_minute(last, MIN_PER_DAY)));
    };
    let minute = clock_minute(clock);
    let begin = first + minute;
    let end = match event.end {
        End::Point => begin + 1,
        End::Length(n) => begin + i64::from(n),
        End::Until { date, clock: None } => local_minute(date, MIN_PER_DAY),
        End::Until {
            date,
            clock: Some(c),
        } => local_minute(date, clock_minute(c)),
    };
    Some((start.date, Some(minute as u16), end.max(begin + 1)))
}

/// Where a dated event begins on the calendar (local minutes since 1970, an all-day event at its
/// day's start): the order the device API lists events in; `None` for an undated event.
pub fn event_begins(event: &Event) -> Option<i64> {
    let (day, minute, _) = extent(event)?;
    Some(local_minute(day, minute.map_or(0, i64::from)))
}

/// Whether the event is on a day of `from..=to` by the calendar's own rule: it begins before the
/// end of `to` and ends after the start of `from`. A bound that is `None` is open; an undated
/// event is in the range only when both are.
pub fn event_between(event: &Event, from: Option<CivilDate>, to: Option<CivilDate>) -> bool {
    let Some((day, minute, end)) = extent(event) else {
        return from.is_none() && to.is_none();
    };
    let begin = local_minute(day, minute.map_or(0, i64::from));
    from.is_none_or(|from| end > local_minute(from, 0))
        && to.is_none_or(|to| begin < local_minute(to, MIN_PER_DAY))
}

fn event_lines(agenda: &Agenda, day: CivilDate, last: Option<CivilDate>) -> Vec<EventLine> {
    let from = local_minute(day, 0);
    let to = last.map_or(i64::MAX, |l| local_minute(l, MIN_PER_DAY));
    let mut lines: Vec<EventLine> = agenda
        .events()
        .filter_map(|e| {
            let (start_day, minute, end) = extent(e)?;
            let start = local_minute(start_day, minute.map_or(0, i64::from));
            // Only the events of the window get a title (a string each).
            (end > from && start < to).then(|| EventLine {
                id: e.id.get(),
                title: clip_words(agenda.text(e.title), K_NAME_MAX),
                day: start_day,
                minute,
                end,
            })
        })
        .collect();
    crate::sorted::by_cached_key(&mut lines, |e| (e.start(), e.id));
    lines
}

fn reminder_lines(agenda: &Agenda, now: UnixSecs, rule: &TzRule) -> Vec<ReminderLine> {
    // The earliest `NEXT_REMINDERS`, kept as they come (an equal instant goes after the ones
    // already held: the item order).
    let mut next: Vec<reminder::Due> = Vec::with_capacity(NEXT_REMINDERS + 1);
    reminder::each_armed(agenda, rule, Remind::ALL, |d| {
        if d.at <= now {
            return;
        }
        let at = next.partition_point(|held| held.at <= d.at);
        if at < NEXT_REMINDERS {
            next.insert(at, d);
            next.truncate(NEXT_REMINDERS);
        }
    });
    next.into_iter()
        .map(|d| {
            let title = match d.item {
                ItemRef::Task(id) => agenda.task(id).map(|t| t.body.title),
                ItemRef::Event(id) => agenda.event(id).map(|e| e.title),
            };
            ReminderLine {
                at: d.at.get(),
                title: title.map_or_else(String::new, |t| clip_words(agenda.text(t), K_NAME_MAX)),
                o: reminder::other_slot(agenda, &d).map_or(0, Slot::number),
            }
        })
        .collect()
}

fn hidden_answers(agenda: &Agenda) -> Vec<u32> {
    let mut hidden: Vec<u32> = agenda
        .questions()
        .filter_map(|q| q.answer)
        .map(RecordingId::number)
        .collect();
    hidden.sort_unstable();
    hidden.dedup();
    hidden
}

/// A date as `YYYY-MM-DD` in the file.
mod civil {
    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::date::CivilDate;

    pub fn serialize<S: Serializer>(date: &CivilDate, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(date)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<CivilDate, D::Error> {
        let text = String::deserialize(d)?;
        CivilDate::parse(&text).ok_or_else(|| D::Error::custom("not a date"))
    }
}

#[cfg(test)]
mod tests;

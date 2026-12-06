// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The calendar and its events as the page sees them: an ISO week of days with their events, the
//! undated events apart, and one event with the values its form shows.
//!
//! The device builds a week from the agenda with the rule of its own Calendar screen
//! (`agenda::screens::events_on`: an event is on a day when it starts before the day's end and ends
//! after the day's start, so a trip shows on each day it covers). Everything is owned text and
//! plain ids; `Debug` prints counts, never the words.
//!
//! `WebBackend::{week(IsoWeek), month(YearMonth), event(EventId)}`: `IsoWeek`, `WeekView::build`
//! and `EventDetail::of` are the one rule of the device's Calendar screen, the fake's too;
//! `EventFields` and `reminder_text` are the form's text per input. `YearMonth` (`2026-10`, a grid
//! of 4 to 6 weeks, only months whose whole grid is in 1970 … 9999) and `MonthView::build`
//! (`events_on` per date of the grid; the titles of a date with at most `MONTH_TITLES` (3) events,
//! else its count); the firmware's `month` is the same `MonthView::build`. `EventDetail::in_range`
//! is `event_between`'s rule.

use std::fmt;

use nota_core::agenda::edit::EventForm;
use nota_core::agenda::index::{event_begins, event_between};
use nota_core::agenda::journal::{EndRow, EventRow, ReminderRow, ReminderSpecRow, SourceRow};
use nota_core::agenda::model::{Agenda, Event, EventId};
use nota_core::agenda::screens::events_on;
use nota_core::date::CivilDate;
use nota_core::params::K_WEB_ROWS;
use nota_core::recording::RecordingId;
use nota_core::time::UnixSecs;
use nota_core::view::DayEvent;

use super::drag::{drags_of, due_of, DueTask, EventDrag};
use super::organise::Linked;

/// A calendar week, Monday to Sunday, named the ISO way (`2026-W43`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IsoWeek {
    monday: CivilDate,
}

impl IsoWeek {
    /// The week that holds `date`; `None` when its Monday is before 1970.
    pub fn containing(date: CivilDate) -> Option<IsoWeek> {
        let back = i64::try_from(date.weekday().index()).ok()?;
        date.add_days(-back).map(|monday| IsoWeek { monday })
    }

    /// `YYYY-Www` of the `?week=` query: week 1 to 53 of an ISO year that has that week.
    pub fn parse(text: &str) -> Option<IsoWeek> {
        let [y0, y1, y2, y3, b'-', b'W', w0, w1] = text.as_bytes() else {
            return None;
        };
        let digit = |b: &u8| b.is_ascii_digit().then(|| u16::from(b - b'0'));
        let year = digit(y0)? * 1000 + digit(y1)? * 100 + digit(y2)? * 10 + digit(y3)?;
        let week = digit(w0)? * 10 + digit(w1)?;
        if week == 0 {
            return None;
        }
        // Week 1 is the one with January 4th.
        let first = IsoWeek::containing(CivilDate::new(year, 1, 4)?)?;
        let monday = first.monday.add_days(7 * (i64::from(week) - 1))?;
        let found = IsoWeek { monday };
        // Week 53 of a year with 52 weeks is week 1 of the next year.
        (found.number() == (year, week as u8)).then_some(found)
    }

    pub fn monday(self) -> CivilDate {
        self.monday
    }

    /// The first and the last day of the week.
    pub fn span(self) -> Option<(CivilDate, CivilDate)> {
        Some((self.monday, self.day(6)?))
    }

    /// Day `index` of the week, 0 = Monday … 6 = Sunday.
    pub fn day(self, index: usize) -> Option<CivilDate> {
        self.monday.add_days(i64::try_from(index).ok()?)
    }

    pub fn previous(self) -> Option<IsoWeek> {
        self.monday.add_days(-7).map(|monday| IsoWeek { monday })
    }

    pub fn next(self) -> Option<IsoWeek> {
        self.monday.add_days(7).map(|monday| IsoWeek { monday })
    }

    /// The ISO year and week number: the week belongs to the year of its Thursday.
    pub fn number(self) -> (u16, u8) {
        let thursday = self.monday.add_days(3).unwrap_or(self.monday);
        let year = thursday.year();
        let new_year = CivilDate::new(year, 1, 1).map_or(0, CivilDate::days);
        let week = (thursday.days() - new_year) / 7 + 1;
        (year, u8::try_from(week).unwrap_or(u8::MAX))
    }

    /// `2026-W43`.
    pub fn code(self) -> String {
        let (year, week) = self.number();
        format!("{year:04}-W{week:02}")
    }
}

/// A calendar month named the page's way (`2026-10`), with the grid of weeks it is drawn on: Monday
/// first, the neighbouring months' days included. Only months whose whole
/// grid lies inside the calendar (1970 … 9999) exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct YearMonth {
    first: CivilDate,
    start: CivilDate,
    weeks: usize,
}

impl YearMonth {
    /// The month `month` (1 to 12) of `year`; `None` when its grid leaves the calendar.
    pub fn new(year: u16, month: u8) -> Option<YearMonth> {
        let first = CivilDate::new(year, month, 1)?;
        let back = i64::try_from(first.weekday().index()).ok()?;
        let start = first.add_days(-back)?;
        let span = first.last_of_month().days() - start.days();
        let weeks = usize::try_from(span / 7 + 1).ok()?;
        start.add_days(i64::try_from(weeks * 7).ok()? - 1)?;
        Some(YearMonth {
            first,
            start,
            weeks,
        })
    }

    /// The month that holds `date`.
    pub fn containing(date: CivilDate) -> Option<YearMonth> {
        YearMonth::new(date.year(), date.month())
    }

    /// `YYYY-MM` of the `?month=` query.
    pub fn parse(text: &str) -> Option<YearMonth> {
        let [y0, y1, y2, y3, b'-', m0, m1] = text.as_bytes() else {
            return None;
        };
        let digit = |b: &u8| b.is_ascii_digit().then(|| u16::from(b - b'0'));
        let year = digit(y0)? * 1000 + digit(y1)? * 100 + digit(y2)? * 10 + digit(y3)?;
        let month = u8::try_from(digit(m0)? * 10 + digit(m1)?).ok()?;
        YearMonth::new(year, month)
    }

    /// The first of the month.
    pub fn first(self) -> CivilDate {
        self.first
    }

    pub fn year(self) -> u16 {
        self.first.year()
    }

    pub fn month(self) -> u8 {
        self.first.month()
    }

    /// The first and the last day of the month itself (not the grid's neighbours).
    pub fn span(self) -> (CivilDate, CivilDate) {
        (self.first, self.first.last_of_month())
    }

    /// The rows of the grid: 4 to 6.
    pub fn weeks(self) -> usize {
        self.weeks
    }

    /// Date `index` of the grid, row by row, 0 = the Monday of the first row.
    pub fn date_at(self, index: usize) -> Option<CivilDate> {
        self.start.add_days(i64::try_from(index).ok()?)
    }

    /// Whether `date` is a day of this month (the grid's other days are the neighbours').
    pub fn contains(self, date: CivilDate) -> bool {
        date.year() == self.year() && date.month() == self.month()
    }

    pub fn previous(self) -> Option<YearMonth> {
        match self.month() {
            1 => YearMonth::new(self.year().checked_sub(1)?, 12),
            month => YearMonth::new(self.year(), month - 1),
        }
    }

    pub fn next(self) -> Option<YearMonth> {
        match self.month() {
            12 => YearMonth::new(self.year().checked_add(1)?, 1),
            month => YearMonth::new(self.year(), month + 1),
        }
    }

    /// `2026-10`.
    pub fn code(self) -> String {
        format!("{:04}-{:02}", self.year(), self.month())
    }
}

/// The most events a date of the month shows by title; a busier date shows their count.
pub const MONTH_TITLES: usize = 3;

/// One date of the month grid.
#[derive(Clone, PartialEq, Eq)]
pub struct MonthDay {
    pub date: CivilDate,
    /// The events on the date (a trip counts on each day it covers).
    pub count: u32,
    /// Those events, in the order of the Calendar screen, when there are at most
    /// [`MONTH_TITLES`] of them; empty for a busier date (its count is shown instead).
    pub events: Vec<DayEvent>,
}

/// One month of the calendar: the dates of its grid with their events, and the undated ones apart.
#[derive(Clone, PartialEq, Eq)]
pub struct MonthView {
    /// Row by row, Monday first: `month.weeks() * 7` dates.
    pub days: Vec<MonthDay>,
    /// The events on the days of the month itself, each counted once.
    pub events: u32,
    pub undated: Vec<Linked<EventId>>,
    pub undated_total: u32,
}

impl MonthView {
    /// A month without events: a device without the agenda knows none.
    pub fn empty(month: YearMonth) -> MonthView {
        MonthView {
            days: (0..month.weeks() * 7)
                .filter_map(|index| month.date_at(index))
                .map(|date| MonthDay {
                    date,
                    count: 0,
                    events: Vec::new(),
                })
                .collect(),
            events: 0,
            undated: Vec::new(),
            undated_total: 0,
        }
    }

    /// The month of the agenda by the rule of the Calendar screen's day (`events_on`), with at
    /// most `undated_max` undated events (the firmware's body of [`super::WebBackend::month`] and
    /// the fake's: one rule).
    pub fn build(agenda: &Agenda, month: YearMonth, undated_max: usize) -> MonthView {
        let mut view = MonthView::empty(month);
        let mut ids: Vec<u32> = Vec::new();
        for day in &mut view.days {
            let events = events_on(agenda, day.date);
            day.count = u32::try_from(events.len()).unwrap_or(u32::MAX);
            if month.contains(day.date) {
                ids.extend(events.iter().map(|event| event.id.get()));
            }
            if events.len() <= MONTH_TITLES {
                day.events = events;
            }
        }
        ids.sort_unstable();
        ids.dedup();
        view.events = u32::try_from(ids.len()).unwrap_or(u32::MAX);
        (view.undated, view.undated_total) = undated_of(agenda, undated_max);
        view
    }
}

impl fmt::Debug for MonthView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MonthView")
            .field("days", &self.days.len())
            .field("events", &self.events)
            .field("undated", &self.undated_total)
            .finish_non_exhaustive()
    }
}

/// The events without a start date, newest first, at most `max` of them, and how many there are.
fn undated_of(agenda: &Agenda, max: usize) -> (Vec<Linked<EventId>>, u32) {
    let mut undated: Vec<&Event> = agenda.events().filter(|event| event.is_undated()).collect();
    nota_core::sorted::by_key(&mut undated, |event| {
        std::cmp::Reverse((event.created.get(), event.id.get()))
    });
    let total = u32::try_from(undated.len()).unwrap_or(u32::MAX);
    let shown = undated
        .into_iter()
        .take(max)
        .map(|event| Linked {
            id: event.id,
            title: agenda.text(event.title).to_string(),
        })
        .collect();
    (shown, total)
}

/// One week of the calendar: the events on each day, and the undated ones apart.
#[derive(Clone, PartialEq, Eq)]
pub struct WeekView {
    /// Monday first. A day's events are in the order of the device's Calendar screen: all-day
    /// first, then by start.
    pub days: [Vec<DayEvent>; 7],
    /// Events without a start date, newest first, at most `K_WEB_ROWS` of them; they belong to no
    /// week.
    pub undated: Vec<Linked<EventId>>,
    /// All of them.
    pub undated_total: u32,
    /// What a drag of each event of the week needs, one entry per event.
    pub drags: Vec<EventDrag>,
    /// The open tasks due on each day, Monday first: the DUE band, whose chips are dragged to
    /// another day.
    pub due: [Vec<DueTask>; 7],
}

impl WeekView {
    /// A week without events: a device without the agenda knows none.
    pub fn empty() -> WeekView {
        WeekView {
            days: Default::default(),
            undated: Vec::new(),
            undated_total: 0,
            drags: Vec::new(),
            due: Default::default(),
        }
    }

    /// The week of the agenda as the device's Calendar screen sees it, with at most
    /// `undated_max` undated events (the firmware's body of [`super::WebBackend::week`] and the
    /// fake's: one rule).
    pub fn build(agenda: &Agenda, week: IsoWeek, undated_max: usize) -> WeekView {
        let mut view = WeekView::empty();
        for (index, day) in view.days.iter_mut().enumerate() {
            if let Some(date) = week.day(index) {
                *day = events_on(agenda, date);
            }
        }
        (view.undated, view.undated_total) = undated_of(agenda, undated_max);
        view.drags = drags_of(agenda, &view.days);
        view.due = due_of(agenda, week, K_WEB_ROWS);
        view
    }

    /// The events of the week, each counted once however many days it covers.
    pub fn event_count(&self) -> u32 {
        let mut ids: Vec<u32> = self
            .days
            .iter()
            .flatten()
            .map(|event| event.id.get())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        u32::try_from(ids.len()).unwrap_or(u32::MAX)
    }
}

impl fmt::Debug for WeekView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WeekView")
            .field("events", &self.event_count())
            .field("undated", &self.undated_total)
            .finish_non_exhaustive()
    }
}

/// One event with what its form shows and the stamp the form carries back.
#[derive(Clone, PartialEq, Eq)]
pub struct EventDetail {
    pub id: EventId,
    /// The event's last-changed time: the `changed` field of the page's forms.
    pub changed: UnixSecs,
    pub form: EventForm,
    /// The memo that made the event; `None` for one made on the page.
    pub source: Option<RecordingId>,
    /// The external reference n8n gave the event, empty when it has none.
    pub reference: String,
    /// The zone the event's time was meant in; what its `.ics` is told in.
    pub zone: Option<String>,
    /// When the event was made (seconds); with its id it keeps the `.ics` `UID` unique.
    pub created: i64,
}

impl EventDetail {
    /// The event as the `.ics` writer reads it.
    pub fn ics(&self) -> nota_core::data::ics::Item<'_> {
        nota_core::data::ics::Item {
            id: self.id.get(),
            created: self.created,
            changed: self.changed.get(),
            title: &self.form.title,
            start_date: self.form.start_date.as_deref(),
            start_time: self.form.start_time.as_deref(),
            zone: self.zone.as_deref(),
            end: &self.form.end,
            place: &self.form.place,
            people: &self.form.people,
            notes: &self.form.notes,
            reminders: &self.form.reminders,
        }
    }

    /// The events on the days `from..=to` by the calendar's own rule (`event_between`), in the
    /// order they begin and then by number: what a week's or month's `.ics` holds (the firmware's
    /// body of [`super::WebBackend::calendar_events`] and the fake's: one rule).
    pub fn in_range(agenda: &Agenda, from: CivilDate, to: CivilDate) -> Vec<EventDetail> {
        let mut found: Vec<(i64, u32, &Event)> = agenda
            .events()
            .filter(|event| event_between(event, Some(from), Some(to)))
            .filter_map(|event| Some((event_begins(event)?, event.id.get(), event)))
            .collect();
        nota_core::sorted::by_key(&mut found, |&(begin, id, _)| (begin, id));
        found
            .into_iter()
            .map(|(.., event)| EventDetail::of(agenda, event))
            .collect()
    }

    /// The event with the values of its form, read from the agenda in memory.
    pub fn of(agenda: &Agenda, event: &Event) -> EventDetail {
        let row = EventRow::of(agenda, event);
        let source = match row.source {
            SourceRow::Memo(number) => RecordingId::new(number),
            SourceRow::Page | SourceRow::Deleted => None,
        };
        EventDetail {
            id: event.id,
            changed: event.changed,
            form: EventForm {
                title: row.title,
                start_date: row.start_date,
                start_time: row.start_time,
                end: row.end,
                place: row.place,
                people: row.people,
                notes: row.notes,
                reminders: row.reminders,
            },
            source,
            reference: row.remote_id,
            zone: row.zone,
            created: row.created,
        }
    }
}

impl fmt::Debug for EventDetail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventDetail")
            .field("id", &self.id)
            .field("changed", &self.changed)
            .finish_non_exhaustive()
    }
}

/// What the form shows: one text per input. `Debug` prints nothing of it.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct EventFields {
    pub title: String,
    pub start_date: String,
    pub start_time: String,
    pub end_date: String,
    pub end_time: String,
    /// Minutes, instead of an end.
    pub length: String,
    pub place: String,
    /// One name per line.
    pub people: String,
    pub notes: String,
    /// One text per reminder: the minutes before the start, or `YYYY-MM-DD HH:MM`.
    pub reminders: Vec<String>,
}

impl fmt::Debug for EventFields {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EventFields")
    }
}

impl EventFields {
    /// The values of an event (or of nothing: the empty form of a new one).
    pub fn of(form: &EventForm) -> EventFields {
        let (end_date, end_time, length) = match &form.end {
            EndRow::Point => (String::new(), String::new(), String::new()),
            EndRow::Until { date, time } => (
                date.clone(),
                time.clone().unwrap_or_default(),
                String::new(),
            ),
            EndRow::Length(minutes) => (String::new(), String::new(), minutes.to_string()),
        };
        EventFields {
            title: form.title.clone(),
            start_date: form.start_date.clone().unwrap_or_default(),
            start_time: form.start_time.clone().unwrap_or_default(),
            end_date,
            end_time,
            length,
            place: form.place.clone(),
            people: form.people.join("\n"),
            notes: form.notes.clone(),
            reminders: form.reminders.iter().map(reminder_text).collect(),
        }
    }
}

/// A reminder as its input shows it: `15` (minutes before the start) or `2026-10-21 09:00`.
pub fn reminder_text(row: &ReminderRow) -> String {
    match &row.spec {
        ReminderSpecRow::Before(minutes) => minutes.to_string(),
        ReminderSpecRow::At(when) => match &when.time {
            Some(time) => format!("{} {}", when.date, time),
            None => when.date.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: u16, m: u8, d: u8) -> CivilDate {
        CivilDate::new(y, m, d).expect("date")
    }

    #[test]
    fn a_week_is_named_after_the_year_of_its_thursday() {
        let week = |y, m, d| IsoWeek::containing(date(y, m, d)).expect("week").code();
        assert_eq!(week(2026, 10, 21), "2026-W43");
        assert_eq!(week(2026, 10, 19), "2026-W43");
        assert_eq!(week(2026, 10, 25), "2026-W43");
        assert_eq!(week(2026, 10, 26), "2026-W44");
        // 2027-01-01 is a Friday: the week still belongs to 2026 and has the number 53.
        assert_eq!(week(2027, 1, 1), "2026-W53");
        // 2024-12-30 is a Monday: its Thursday is in 2025.
        assert_eq!(week(2024, 12, 30), "2025-W01");
        assert_eq!(week(2026, 1, 1), "2026-W01");
    }

    #[test]
    fn the_query_names_a_week_that_exists() {
        let monday = |text| IsoWeek::parse(text).map(IsoWeek::monday);
        assert_eq!(monday("2026-W43"), Some(date(2026, 10, 19)));
        assert_eq!(monday("2026-W01"), Some(date(2025, 12, 29)));
        assert_eq!(monday("2026-W53"), Some(date(2026, 12, 28)));
        assert_eq!(monday("2025-W01"), Some(date(2024, 12, 30)));
        // A year of 52 weeks has no week 53 (it would be week 1 of the next year).
        assert_eq!(monday("2025-W53"), None);
        for bad in [
            "",
            "2026",
            "2026-W00",
            "2026-W54",
            "2026-43",
            "2026W43",
            "2026-w43",
            "26-W43",
            "2026-W4",
            "2026-W43 ",
            "+026-W43",
            "2026-W4x",
            "1969-W52",
            "1970-W01",
        ] {
            assert_eq!(IsoWeek::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn every_week_of_a_span_round_trips_and_steps() {
        let mut week = IsoWeek::parse("2020-W01").expect("week");
        for _ in 0..700 {
            assert_eq!(IsoWeek::parse(&week.code()), Some(week), "{}", week.code());
            let next = week.next().expect("next");
            assert_eq!(next.previous(), Some(week));
            assert_eq!(next.monday().days() - week.monday().days(), 7);
            week = next;
        }
    }

    #[test]
    fn a_day_of_the_week_counts_from_monday() {
        let week = IsoWeek::parse("2026-W43").expect("week");
        assert_eq!(week.day(0), Some(date(2026, 10, 19)));
        assert_eq!(week.day(6), Some(date(2026, 10, 25)));
    }

    #[test]
    fn a_month_is_named_yyyy_mm_and_has_its_grid() {
        let month = |text| YearMonth::parse(text).map(|m| (m.code(), m.weeks()));
        assert_eq!(month("2026-10"), Some(("2026-10".to_string(), 5)));
        assert_eq!(month("2026-08").map(|m| m.1), Some(6));
        assert_eq!(month("2027-02").map(|m| m.1), Some(4));
        assert_eq!(month("2028-02").map(|m| m.1), Some(5));
        for bad in [
            "", "2026", "2026-00", "2026-13", "2026-1", "2026/10", "2026-1a", "+026-10", "1969-12",
            "1970-01", "9999-12",
        ] {
            assert_eq!(YearMonth::parse(bad), None, "{bad:?}");
        }
        let october = YearMonth::parse("2026-10").expect("month");
        assert_eq!(october.date_at(0), Some(date(2026, 9, 28)));
        assert_eq!(october.date_at(34), Some(date(2026, 11, 1)));
        assert!(october.contains(date(2026, 10, 31)));
        assert!(!october.contains(date(2025, 10, 31)));
    }

    #[test]
    fn months_step_over_the_year_and_stop_at_the_edges_of_the_calendar() {
        let month = |text| YearMonth::parse(text).expect("month");
        assert_eq!(
            month("2026-12").next().map(YearMonth::code),
            Some("2027-01".to_string())
        );
        assert_eq!(
            month("2027-01").previous().map(YearMonth::code),
            Some("2026-12".to_string())
        );
        assert_eq!(month("1970-02").previous(), None);
        assert_eq!(month("9999-11").next(), None);
        let mut walk = month("2020-01");
        for _ in 0..600 {
            let next = walk.next().expect("next");
            assert_eq!(next.previous(), Some(walk));
            assert_eq!(YearMonth::parse(&next.code()), Some(next));
            walk = next;
        }
    }

    #[test]
    fn an_empty_month_has_every_date_of_its_grid_and_no_words_in_debug() {
        let month = YearMonth::parse("2026-10").expect("month");
        let view = MonthView::empty(month);
        assert_eq!(view.days.len(), 35);
        assert_eq!(view.days[0].date, date(2026, 9, 28));
        assert!(view
            .days
            .iter()
            .all(|day| day.count == 0 && day.events.is_empty()));
        assert_eq!(
            format!("{view:?}"),
            "MonthView { days: 35, events: 0, undated: 0, .. }"
        );
    }

    #[test]
    fn a_trip_counts_once() {
        let event = |id| DayEvent {
            id: EventId::new(id).expect("id"),
            title: "Trip".to_string(),
            all_day: true,
            start_min: 0,
            end_min: 1440,
            point: false,
            began_before: false,
            ends_after: false,
        };
        let mut view = WeekView::empty();
        view.days[1] = vec![event(3), event(4)];
        view.days[2] = vec![event(3)];
        assert_eq!(view.event_count(), 2);
        assert!(!format!("{view:?}").contains("Trip"));
    }
}

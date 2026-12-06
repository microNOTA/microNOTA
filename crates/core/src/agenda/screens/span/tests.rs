// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The week and the month view's dates: the grids, the counts and blocks of each date, the hours,
//! the borders of the calendar and the cost at `P_CAPACITY`.

use super::*;
use crate::agenda::model::{Event, Source};
use crate::agenda::tests::capacity::filled;
use crate::battery::BatteryReading;
use crate::date::Clock;
use crate::nav::Rail;
use crate::params::P_CAL_DAY;
use crate::time::UnixSecs;
use crate::transcribe::session::Glyph;

fn date(y: u16, m: u8, d: u8) -> CivilDate {
    CivilDate::new(y, m, d).unwrap()
}

fn chrome() -> Chrome {
    Chrome {
        battery: BatteryReading::none(),
        web: None,
        rail: Rail::Expanded,
        glyph: Glyph::ABSENT,
    }
}

fn at(h: u8, m: u8) -> Option<Clock> {
    Some(Clock::new(h, m).unwrap())
}

/// An agenda that is filled event by event.
struct Cal {
    agenda: Agenda,
    zone: crate::agenda::model::Sym,
}

impl Cal {
    fn new() -> Cal {
        let mut agenda = Agenda::new();
        let zone = agenda.intern_zone("UTC").unwrap();
        Cal { agenda, zone }
    }

    fn event(&mut self, start: Option<(CivilDate, Option<Clock>)>, end: End) {
        let title = self.agenda.add_text("An event").unwrap();
        let start = start.map(|(date, clock)| crate::agenda::model::When {
            date,
            clock,
            zone: self.zone,
        });
        self.agenda
            .add_event(|id| {
                let mut event = Event::new(id, title, Source::Page, UnixSecs::new(1));
                event.start = start;
                event.end = end;
                event
            })
            .unwrap();
    }

    fn timed(&mut self, day: CivilDate, h: u8, m: u8, minutes: u32) {
        self.event(Some((day, at(h, m))), End::Length(minutes));
    }

    fn week(&self, cursor: CivilDate, today: Option<CivilDate>) -> WeekView {
        week_view(&self.agenda, cursor, today, chrome()).unwrap()
    }

    fn month(&self, cursor: CivilDate, today: Option<CivilDate>) -> MonthView {
        month_view(&self.agenda, cursor, today, chrome()).unwrap()
    }
}

// --- the week ------------------------------------------------------------------------------------

/// Thursday the 22nd: Monday the 19th to Sunday the 25th, the cursor and today marked, and today
/// out of the week is no mark.
#[test]
fn a_week_runs_monday_to_sunday_around_the_cursors_date() {
    let cal = Cal::new();
    let thursday = date(2026, 10, 22);
    let view = cal.week(thursday, Some(thursday));
    assert_eq!(view.monday(), date(2026, 10, 19));
    assert_eq!(view.days[6].date, date(2026, 10, 25));
    assert_eq!((view.cursor, view.today), (3, Some(3)));
    assert_eq!(view.cursor_date(), thursday);

    let sunday = cal.week(date(2026, 10, 25), Some(date(2026, 10, 26)));
    assert_eq!(sunday.monday(), date(2026, 10, 19));
    assert_eq!(
        (sunday.cursor, sunday.today),
        (6, None),
        "Monday is next week"
    );
    let monday = cal.week(date(2026, 10, 26), None);
    assert_eq!((monday.monday(), monday.cursor), (date(2026, 10, 26), 0));
    assert_eq!(monday.today, None, "no clock, no today");
}

/// A date counts every event on it; a timed one is a block by its minutes, an all-day one a mark.
#[test]
fn a_date_counts_its_events_and_keeps_the_timed_ones_as_blocks_by_start() {
    let mut cal = Cal::new();
    let day = date(2026, 10, 22);
    cal.timed(day, 15, 0, 30);
    cal.timed(day, 10, 0, 60);
    cal.event(Some((day, at(17, 0))), End::Point);
    cal.event(Some((day, None)), End::Point);
    cal.event(None, End::Point);
    cal.timed(date(2026, 10, 23), 9, 0, 30);
    let view = cal.week(day, None);
    let thursday = &view.days[3];
    assert_eq!((thursday.count, thursday.all_day), (4, true));
    let blocks: Vec<_> = thursday
        .blocks
        .iter()
        .map(|b| (b.start_min, b.end_min, b.point))
        .collect();
    assert_eq!(
        blocks,
        [
            (10 * 60, 11 * 60, false),
            (15 * 60, 15 * 60 + 30, false),
            (17 * 60, 17 * 60 + 1, true)
        ]
    );
    let friday = &view.days[4];
    assert_eq!(
        (friday.count, friday.all_day, friday.blocks.len()),
        (1, false, 1)
    );
    assert_eq!(view.days[0].count, 0, "the undated event is on no date");
}

/// An event over midnight is on both dates, cut at the edge of each; an all-day event of several
/// days is on each of them and a long one reaching beyond the week is cut at its ends.
#[test]
fn an_event_over_midnight_and_an_all_day_event_of_several_days_cover_each_date() {
    let mut cal = Cal::new();
    cal.event(
        Some((date(2026, 10, 25), at(23, 0))),
        End::Until {
            date: date(2026, 10, 26),
            clock: at(1, 0),
        },
    );
    cal.event(
        Some((date(2026, 10, 17), None)),
        End::Until {
            date: date(2026, 10, 20),
            clock: None,
        },
    );
    let view = cal.week(date(2026, 10, 22), None);
    let sunday = &view.days[6];
    assert_eq!(sunday.count, 1);
    assert_eq!(
        (sunday.blocks[0].start_min, sunday.blocks[0].end_min),
        (23 * 60, 24 * 60),
        "cut at midnight"
    );
    let counts: Vec<u32> = view.days.iter().map(|d| d.count).collect();
    assert_eq!(
        counts,
        [1, 1, 0, 0, 0, 0, 1],
        "the trip covers Monday and Tuesday"
    );
    assert!(view.days[0].all_day && view.days[1].all_day && !view.days[2].all_day);

    let next = cal.week(date(2026, 10, 26), None);
    let monday = &next.days[0];
    assert_eq!(monday.count, 1);
    assert_eq!(
        (monday.blocks[0].start_min, monday.blocks[0].end_min),
        (0, 60),
        "the other half starts at midnight"
    );
}

/// The hours are `P_CAL_DAY` widened to the week's earliest start and latest end.
#[test]
fn the_hours_are_p_cal_day_widened_to_the_weeks_events() {
    let mut cal = Cal::new();
    let quiet = cal.week(date(2026, 10, 22), None);
    assert_eq!(quiet.hours, P_CAL_DAY);
    cal.timed(date(2026, 10, 20), 6, 30, 30);
    cal.timed(date(2026, 10, 24), 20, 15, 90);
    let view = cal.week(date(2026, 10, 22), None);
    assert_eq!(
        view.hours,
        (6, 22),
        "a block ending 21:45 reaches the hour 22"
    );
    let elsewhere = cal.week(date(2026, 11, 5), None);
    assert_eq!(elsewhere.hours, P_CAL_DAY, "other weeks are not widened");
}

/// A busy date keeps the earliest `BLOCKS_MAX` blocks in order and counts all of them.
#[test]
fn a_busy_date_keeps_its_earliest_blocks_and_counts_the_rest() {
    let mut cal = Cal::new();
    let day = date(2026, 10, 22);
    for n in (0..40u32).rev() {
        cal.timed(day, 8 + (n / 4) as u8, (n % 4) as u8 * 15, 10);
    }
    let view = cal.week(day, None);
    let busy = &view.days[3];
    assert_eq!(busy.count, 40);
    assert_eq!(busy.blocks.len(), WeekView::BLOCKS_MAX);
    let starts: Vec<u16> = busy.blocks.iter().map(|b| b.start_min).collect();
    let expected: Vec<u16> = (0..WeekView::BLOCKS_MAX as u16)
        .map(|n| 8 * 60 + n * 15)
        .collect();
    assert_eq!(starts, expected);
    assert_eq!(
        view.hours,
        (8, 18),
        "the hours count the blocks that were cut too"
    );
}

// --- the month -----------------------------------------------------------------------------------

#[test]
fn a_month_is_the_weeks_it_touches_with_the_neighbours_days_in_them() {
    let cal = Cal::new();
    let view = cal.month(date(2026, 10, 22), Some(date(2026, 10, 22)));
    assert_eq!(view.first, date(2026, 10, 1));
    assert_eq!((view.weeks(), view.cells.len()), (5, 35));
    assert_eq!(view.cells[0].date, date(2026, 9, 28));
    assert_eq!(view.cells[34].date, date(2026, 11, 1));
    assert_eq!(view.cursor_date(), date(2026, 10, 22));
    assert_eq!(view.today, Some(view.cursor));
    let inside: Vec<bool> = (0..35).map(|at| view.in_month(at)).collect();
    assert_eq!(inside.iter().filter(|&&x| x).count(), 31);
    assert!(!inside[0] && inside[3] && inside[33] && !inside[34]);
    assert!(
        !view.in_month(35),
        "outside the grid is no date of the month"
    );
    assert!(view.cells.iter().all(|cell| cell.blocks.is_empty()));
}

/// Four rows for a February that starts on a Monday, five for a leap one, six for a month that
/// starts late in the week.
#[test]
fn a_month_has_four_five_or_six_weeks_and_a_leap_february_its_29th() {
    let cal = Cal::new();
    let weeks = |y, m| cal.month(date(y, m, 1), None).weeks();
    assert_eq!(weeks(2027, 2), 4, "28 days from a Monday");
    assert_eq!(weeks(2028, 2), 5, "a leap February, Tuesday to Tuesday");
    assert_eq!(weeks(2026, 8), 6, "31 days from a Saturday");
    let leap = cal.month(date(2028, 2, 29), None);
    assert_eq!(leap.cursor_date(), date(2028, 2, 29));
    assert!(leap.in_month(leap.cursor));
    assert_eq!(leap.cells[leap.cursor + 1].date, date(2028, 3, 1));
    assert!(!leap.in_month(leap.cursor + 1));
    let common = cal.month(date(2027, 2, 28), None);
    assert_eq!(
        common.cursor,
        common.cells.len() - 1,
        "the 28th ends the grid"
    );
    assert_eq!(common.cells[0].date, date(2027, 2, 1));
}

#[test]
fn the_year_ends_and_begins_inside_one_grid() {
    let cal = Cal::new();
    let view = cal.month(date(2026, 12, 31), None);
    assert_eq!(view.cells[0].date, date(2026, 11, 30));
    let last = view.cells.last().unwrap().date;
    assert_eq!(last, date(2027, 1, 3));
    assert!(!view.in_month(view.cells.len() - 1));
    let january = cal.month(date(2027, 1, 1), None);
    assert_eq!(january.cells[0].date, date(2026, 12, 28));
    assert_eq!(january.cursor_date(), date(2027, 1, 1));
}

#[test]
fn a_month_counts_each_date_with_all_day_and_multi_day_events() {
    let mut cal = Cal::new();
    cal.timed(date(2026, 10, 22), 10, 0, 60);
    cal.timed(date(2026, 10, 22), 14, 0, 60);
    cal.event(
        Some((date(2026, 9, 30), None)),
        End::Until {
            date: date(2026, 10, 2),
            clock: None,
        },
    );
    cal.timed(date(2026, 11, 1), 9, 0, 30);
    let view = cal.month(date(2026, 10, 22), None);
    let count = |d: CivilDate| {
        view.cells
            .iter()
            .find(|cell| cell.date == d)
            .map(|cell| cell.count)
    };
    assert_eq!(count(date(2026, 10, 22)), Some(2));
    assert_eq!(
        count(date(2026, 9, 30)),
        Some(1),
        "a neighbour's day counts too"
    );
    assert_eq!(count(date(2026, 10, 1)), Some(1));
    assert_eq!(count(date(2026, 10, 2)), Some(1));
    assert_eq!(count(date(2026, 10, 3)), Some(0));
    assert_eq!(count(date(2026, 11, 1)), Some(1));
    assert_eq!(view.today, None);
}

// --- the borders of the calendar -----------------------------------------------------------------

/// A week or month that would leave 1970..9999 is not built and not viewable: the navigation does
/// not move there.
#[test]
fn a_date_whose_week_or_month_leaves_the_calendar_is_not_viewable() {
    let cal = Cal::new();
    assert!(viewable(date(2026, 10, 22)));
    assert!(!viewable(date(1970, 1, 1)), "its Monday is in 1969");
    assert!(week_view(&cal.agenda, date(1970, 1, 1), None, chrome()).is_none());
    assert!(month_view(&cal.agenda, date(1970, 1, 15), None, chrome()).is_none());
    assert!(!viewable(date(9999, 12, 31)), "its Sunday is past 9999");
    assert!(month_view(&cal.agenda, date(9999, 12, 1), None, chrome()).is_none());
    assert_eq!(monday_of(date(1970, 1, 1)), None);
}

#[test]
fn the_first_dated_event_is_where_the_chord_goes_without_a_clock() {
    let mut cal = Cal::new();
    assert_eq!(first_event_day(&cal.agenda), None);
    cal.event(None, End::Point);
    assert_eq!(
        first_event_day(&cal.agenda),
        None,
        "an undated event has no day"
    );
    cal.timed(date(2026, 11, 3), 9, 0, 30);
    cal.timed(date(2026, 10, 9), 9, 0, 30);
    assert_eq!(first_event_day(&cal.agenda), Some(date(2026, 10, 9)));
}

// --- at P_CAPACITY -------------------------------------------------------------------------------

/// The week and the month of a full agenda (1 000 events over 28 days) and of the worst one, 1 000
/// events on one date, are one pass: a bounded view and a time far under a draw's budget
/// (the host's medians are in the test's output).
#[test]
fn the_week_and_the_month_at_capacity_are_one_scan_and_a_bounded_view() {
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
    let (full, ..) = filled();
    let busy_day = date(2026, 12, 5);
    let mut spread = || {
        let week = week_view(&full, busy_day, None, chrome()).unwrap();
        let month = month_view(&full, busy_day, None, chrome()).unwrap();
        assert!(week.days.iter().any(|d| d.count > 0));
        assert!(month.cells.iter().any(|c| c.count > 0));
    };
    let in_full = median(&mut spread);

    let mut worst = Cal::new();
    for n in 0..P_CAPACITY.events {
        worst.timed(busy_day, 8 + (n % 12) as u8, (n % 60) as u8, 30);
    }
    let mut one_day = || {
        let week = worst.week(busy_day, None);
        assert_eq!(week.days[5].count, P_CAPACITY.events);
        assert_eq!(week.days[5].blocks.len(), WeekView::BLOCKS_MAX);
        assert_eq!(worst.month(busy_day, None).cells.len(), 35);
    };
    let on_one_day = median(&mut one_day);
    eprintln!(
        "week + month build (host, median of {RUNS}): the spread agenda {in_full:?}, \
         1 000 events on one date {on_one_day:?}"
    );
    for spent in [in_full, on_one_day] {
        assert!(spent < Duration::from_millis(10), "{spent:?}");
    }
}

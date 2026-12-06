// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Calendar's week and month views: the dates of a week or a month with their events,
//! built in **one pass over the events**.
//!
//! A date holds a count and, in the week, at most [`WeekView::BLOCKS_MAX`] blocks (the earliest by
//! start); the rest is counted and not kept, so what a build costs and holds does not grow with
//! `P_CAPACITY` beyond the one scan. No title is read: neither view draws one.

use crate::agenda::index::{extent, local_minute, MIN_PER_DAY};
use crate::agenda::model::{Agenda, End};
use crate::date::CivilDate;
use crate::nav::Label;
use crate::view::{Chrome, DateCell, MonthView, WeekBlock, WeekView};

use super::widened;

/// The days of a week.
const WEEK: usize = 7;

/// The Monday of the week `date` is in; `None` before the first Monday the calendar holds.
pub fn monday_of(date: CivilDate) -> Option<CivilDate> {
    date.add_days(-(date.weekday().index() as i64))
}

/// The first date of the month's grid and its number of weeks (Monday first), `None` where the
/// grid would leave the calendar.
fn month_grid(date: CivilDate) -> Option<(CivilDate, usize)> {
    let first = CivilDate::new(date.year(), date.month(), 1)?;
    let start = monday_of(first)?;
    let weeks = ((first.last_of_month().days() - start.days()) / WEEK as i64 + 1) as usize;
    start.add_days((weeks * WEEK) as i64 - 1)?;
    Some((start, weeks))
}

/// Whether the week and the month of `date` both lie inside the calendar: the views are built
/// only for such dates, and the navigation moves only to them.
pub fn viewable(date: CivilDate) -> bool {
    monday_of(date).is_some_and(|monday| monday.add_days(WEEK as i64 - 1).is_some())
        && month_grid(date).is_some()
}

/// The first date that has an event, where the chord goes without a clock.
pub fn first_event_day(agenda: &Agenda) -> Option<CivilDate> {
    let first = agenda
        .events()
        .filter_map(|event| extent(event).map(|(day, ..)| day.days()))
        .min()?;
    CivilDate::from_days(first)
}

/// The dates of a span and the hours its timed events reach.
type Spread = (Vec<DateCell>, Option<(u8, u8)>);

/// The `n` dates from `first` with their events: one pass, each event added to the dates it
/// covers inside the span. `blocks` keeps the week's timed blocks; `hours` gets the first and the
/// last hour any timed event reaches.
fn spread(agenda: &Agenda, first: CivilDate, n: usize, blocks: bool) -> Option<Spread> {
    let mut cells: Vec<DateCell> = (0..n)
        .map(|at| {
            Some(DateCell {
                date: first.add_days(at as i64)?,
                count: 0,
                all_day: false,
                blocks: Vec::new(),
            })
        })
        .collect::<Option<_>>()?;
    let (span_from, span_to) = (first.days(), first.days() + n as i64 - 1);
    let mut reach: Option<(u8, u8)> = None;
    for event in agenda.events() {
        let Some((start_day, minute, end)) = extent(event) else {
            continue;
        };
        let start = local_minute(start_day, minute.map_or(0, i64::from));
        let last_day = (end - 1).div_euclid(MIN_PER_DAY);
        for day in start_day.days().max(span_from)..=last_day.min(span_to) {
            let from = day * MIN_PER_DAY;
            let cell = &mut cells[(day - span_from) as usize];
            cell.count += 1;
            if minute.is_none() {
                cell.all_day = true;
                continue;
            }
            let block = WeekBlock {
                start_min: (start - from).clamp(0, MIN_PER_DAY) as u16,
                end_min: (end - from).clamp(0, MIN_PER_DAY) as u16,
                point: event.end == End::Point,
            };
            let (a, b) = (block.start_min / 60, block.end_min.div_ceil(60));
            reach = Some(reach.map_or((a as u8, b as u8), |(x, y)| {
                (x.min(a as u8), y.max(b as u8))
            }));
            if blocks {
                keep(&mut cell.blocks, block);
            }
        }
    }
    Some((cells, reach))
}

/// Adds `block` to the earliest `WeekView::BLOCKS_MAX`, ordered by start, then end.
fn keep(blocks: &mut Vec<WeekBlock>, block: WeekBlock) {
    let key = |b: &WeekBlock| (b.start_min, b.end_min, b.point);
    let at = blocks.partition_point(|kept| key(kept) <= key(&block));
    if at < WeekView::BLOCKS_MAX {
        blocks.insert(at, block);
        blocks.truncate(WeekView::BLOCKS_MAX);
    }
}

fn index_of(cells: &[DateCell], date: Option<CivilDate>) -> Option<usize> {
    let date = date?;
    cells.iter().position(|cell| cell.date == date)
}

/// The week of `cursor` (Monday to Sunday) with the cursor on that date; `today` marks the
/// current date when it is in the week. `None` where the week leaves the calendar.
pub fn week_view(
    agenda: &Agenda,
    cursor: CivilDate,
    today: Option<CivilDate>,
    chrome: Chrome,
) -> Option<WeekView> {
    let (cells, reach) = spread(agenda, monday_of(cursor)?, WEEK, true)?;
    Some(WeekView {
        cursor: index_of(&cells, Some(cursor))?,
        today: index_of(&cells, today),
        hours: widened(reach),
        days: cells.try_into().ok()?,
        chrome,
    })
}

/// The month of `cursor`: the weeks it touches, the neighbours' days included, with the cursor
/// on that date. `None` where the grid leaves the calendar.
pub fn month_view(
    agenda: &Agenda,
    cursor: CivilDate,
    today: Option<CivilDate>,
    chrome: Chrome,
) -> Option<MonthView> {
    let (start, weeks) = month_grid(cursor)?;
    let (cells, _) = spread(agenda, start, weeks * WEEK, false)?;
    Some(MonthView {
        first: CivilDate::new(cursor.year(), cursor.month(), 1)?,
        cursor: index_of(&cells, Some(cursor))?,
        today: index_of(&cells, today),
        cells,
        chord: Label::Today,
        chrome,
    })
}

#[cfg(test)]
mod tests;

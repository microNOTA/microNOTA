// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Calendar's week and month views and the chord's rail entry. The fixtures build the views of
//! `nota_core::view` from a small sample agenda and call the real `nota_ui::screens::{day,
//! week, month}`; the header's right side names the view by its form (the day `Thu 22 Oct`, the
//! week `19-25 Oct`, the month `Oct 2026`), the chord is labelled in the rail under the B pairs
//! (two squares and the word of the view it leads to, `WEEK` on the day,
//! `MONTH` on the week, `TODAY` on the month) and both views put the cursor's date and its count
//! in the status line.

use nota_core::agenda::model::EventId;
use nota_core::agenda::screens::hours_of;
use nota_core::date::CivilDate;
use nota_core::nav::{Label, Rail};
use nota_core::view::{Chrome, DateCell, DayEvent, MonthView, WeekBlock, WeekView};
use nota_core::Theme;
use nota_ui::screens::{day::day, month::month, week::week};
use nota_ui::{Scene, EN};

use crate::{need, Fallible, Fixture};

fn date(year: u16, month: u8, day: u8) -> Fallible<CivilDate> {
    need(CivilDate::new(year, month, day), "date")
}

fn hm(h: u16, m: u16) -> u16 {
    h * 60 + m
}

/// The sample agenda: a date's timed events and whether it has an all-day one.
fn on(day: CivilDate) -> (Vec<(u16, u16)>, bool) {
    let timed: &[(u16, u16)] = match (day.month(), day.day()) {
        (9, 29) | (10, 1) | (10, 14) | (10, 28) | (11, 1) | (11, 11) | (11, 30) | (12, 2) => {
            &[(hm(10, 0), hm(11, 0))]
        }
        (10, 5) | (10, 29) | (11, 3) => &[(hm(9, 0), hm(10, 0)), (hm(13, 0), hm(14, 0))],
        (10, 7) => &[(hm(11, 0), hm(12, 0))],
        (10, 12) => &[
            (hm(9, 0), hm(10, 0)),
            (hm(12, 0), hm(13, 0)),
            (hm(16, 0), hm(17, 0)),
        ],
        (10, 16) => &[
            (hm(8, 0), hm(9, 0)),
            (hm(10, 0), hm(11, 0)),
            (hm(12, 0), hm(12, 30)),
            (hm(14, 0), hm(15, 0)),
            (hm(16, 0), hm(17, 0)),
        ],
        (10, 19) => &[(hm(9, 0), hm(10, 0)), (hm(14, 0), hm(15, 0))],
        (10, 20) => &[(hm(10, 0), hm(11, 30)), (hm(11, 0), hm(12, 0))],
        (10, 22) => &[
            (hm(10, 0), hm(11, 0)),
            (hm(12, 30), hm(13, 30)),
            (hm(15, 0), hm(15, 30)),
            (hm(17, 0), hm(17, 0)),
        ],
        (10, 23) => &[(hm(8, 30), hm(9, 0)), (hm(16, 0), hm(17, 30))],
        (10, 25) => &[(hm(19, 0), hm(21, 0))],
        _ => &[],
    };
    let all_day = matches!(
        (day.month(), day.day()),
        (10, 7) | (10, 22) | (10, 24) | (10, 31)
    );
    (timed.to_vec(), all_day)
}

/// One date of the sample as the model builder gives it: the count of every event, the all-day
/// mark and the timed events as blocks (the month leaves the blocks out).
fn cell(day: CivilDate, blocks: bool) -> DateCell {
    let (timed, all_day) = on(day);
    DateCell {
        date: day,
        count: (timed.len() + usize::from(all_day)) as u32,
        all_day,
        blocks: if blocks {
            timed
                .into_iter()
                .map(|(start_min, end_min)| WeekBlock {
                    start_min,
                    end_min,
                    point: start_min == end_min,
                })
                .collect()
        } else {
            Vec::new()
        },
    }
}

fn day_events(day: CivilDate) -> Fallible<Vec<DayEvent>> {
    on(day)
        .0
        .into_iter()
        .enumerate()
        .map(|(i, (start, end))| {
            Ok(DayEvent {
                id: need(EventId::new(i as u32 + 1), "event id")?,
                title: String::new(),
                all_day: false,
                start_min: start,
                end_min: end,
                point: start == end,
                began_before: false,
                ends_after: false,
            })
        })
        .collect()
}

fn monday_of(day: CivilDate) -> Fallible<CivilDate> {
    need(day.add_days(-(day.weekday().index() as i64)), "monday")
}

/// What one sheet of the week or the month shows.
pub(super) struct Cal {
    pub cursor: CivilDate,
    pub today: Option<CivilDate>,
    pub rail: Rail,
}

impl Cal {
    fn chrome(&self) -> Chrome {
        Chrome {
            rail: self.rail,
            ..super::super::chrome()
        }
    }

    fn week_view(&self) -> Fallible<WeekView> {
        let monday = monday_of(self.cursor)?;
        let days: Vec<DateCell> = (0..7)
            .map(|i| Ok(cell(need(monday.add_days(i), "day")?, true)))
            .collect::<Fallible<_>>()?;
        let mut all: Vec<DayEvent> = Vec::new();
        for day in &days {
            all.extend(day_events(day.date)?);
        }
        let days: [DateCell; 7] = need(days.try_into().ok(), "seven days")?;
        Ok(WeekView {
            cursor: need(
                days.iter().position(|d| d.date == self.cursor),
                "cursor in week",
            )?,
            today: days.iter().position(|d| Some(d.date) == self.today),
            days,
            hours: hours_of(&all),
            chrome: self.chrome(),
        })
    }

    fn month_view(&self) -> Fallible<MonthView> {
        let first = date(self.cursor.year(), self.cursor.month(), 1)?;
        let start = monday_of(first)?;
        let weeks = (first.last_of_month().days() - start.days()) / 7 + 1;
        let cells: Vec<DateCell> = (0..weeks * 7)
            .map(|i| Ok(cell(need(start.add_days(i), "day")?, false)))
            .collect::<Fallible<_>>()?;
        Ok(MonthView {
            cursor: need(
                cells.iter().position(|c| c.date == self.cursor),
                "cursor in month",
            )?,
            today: cells.iter().position(|c| Some(c.date) == self.today),
            cells,
            first,
            chord: Label::Today,
            chrome: self.chrome(),
        })
    }

    pub(super) fn week(&self) -> Fallible<Scene> {
        Ok(week(&self.week_view()?, &EN))
    }

    pub(super) fn month(&self) -> Fallible<Scene> {
        Ok(month(&self.month_view()?, &EN))
    }
}

pub(super) fn fixtures() -> Fallible<Vec<Fixture>> {
    let today = Some(date(2026, 10, 22)?);
    let thu = Cal {
        cursor: date(2026, 10, 22)?,
        today,
        rail: Rail::Expanded,
    };
    let other = |y, m, d, rail| -> Fallible<Cal> {
        Ok(Cal {
            cursor: date(y, m, d)?,
            today,
            rail,
        })
    };
    let no_clock = Cal {
        today: None,
        ..other(2026, 10, 20, Rail::Expanded)?
    };
    let day_sheet = |rail| -> Fallible<Scene> {
        let mut view = super::super::calendar::day_view(
            super::super::calendar::usual_day()?,
            Some(3),
            (8, 18),
            Some(14 * 60 + 32),
        )?;
        view.chrome.rail = rail;
        view.chord = Some(Label::Week);
        Ok(day(&view, &EN))
    };
    let sheets: Vec<(&str, Scene, Theme)> = vec![
        ("rv_day", day_sheet(Rail::Expanded)?, Theme::NORMAL),
        ("rv_day_slim", day_sheet(Rail::Slim)?, Theme::NORMAL),
        ("rv_week", thu.week()?, Theme::NORMAL),
        (
            "rv_week_slim",
            other(2026, 10, 22, Rail::Slim)?.week()?,
            Theme::NORMAL,
        ),
        (
            "rv_week_cursor",
            other(2026, 10, 20, Rail::Expanded)?.week()?,
            Theme::NORMAL,
        ),
        (
            "rv_week_empty_day",
            other(2026, 10, 21, Rail::Expanded)?.week()?,
            Theme::NORMAL,
        ),
        (
            "rv_week_border",
            other(2026, 10, 26, Rail::Expanded)?.week()?,
            Theme::NORMAL,
        ),
        ("rv_week_no_clock", no_clock.week()?, Theme::NORMAL),
        ("rv_week_inverted", thu.week()?, Theme::INVERTED),
        ("rv_month", thu.month()?, Theme::NORMAL),
        (
            "rv_month_slim",
            other(2026, 10, 22, Rail::Slim)?.month()?,
            Theme::NORMAL,
        ),
        (
            "rv_month_cursor",
            other(2026, 10, 16, Rail::Expanded)?.month()?,
            Theme::NORMAL,
        ),
        (
            "rv_month_border",
            other(2026, 11, 1, Rail::Expanded)?.month()?,
            Theme::NORMAL,
        ),
        (
            "rv_month_four_weeks",
            other(2027, 2, 1, Rail::Expanded)?.month()?,
            Theme::NORMAL,
        ),
        ("rv_month_no_clock", no_clock.month()?, Theme::NORMAL),
        ("rv_month_inverted", thu.month()?, Theme::INVERTED),
    ];
    Ok(sheets
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(name, scene, theme))
        .collect())
}

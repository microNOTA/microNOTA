// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Calendar's month in a six-week month and the event detail's chord.
//! August 2026 starts on a Saturday and ends on a Monday: its grid has six weeks,
//! five days of July in the first and six of September in the last. The neighbouring months'
//! dot cells stood 2 px apart and ran together; the real drawer keeps 1 px more paper on their
//! sides and foot, 4 px between two cells. The event detail names
//! the Calendar's day in its chord entry (`DAY`); the Calendar opened there walks day → week →
//! month at the event's date, and the month's chord leads back to that day (`DAY`, not `TODAY`).

use nota_core::date::CivilDate;
use nota_core::nav::{Label, Rail};
use nota_core::view::{DateCell, EventSpan, MonthView};
use nota_core::Theme;
use nota_ui::screens::{event::event, month::month};
use nota_ui::{Scene, EN};

use super::super::calendar::dentist;
use super::super::chrome;
use super::Fallible;
use crate::{need, Fixture};

fn date(year: u16, month: u8, day: u8) -> Fallible<CivilDate> {
    need(CivilDate::new(year, month, day), "date")
}

/// Events on a date of the sample: a few on most weekdays.
fn count_on(day: CivilDate) -> u32 {
    match day.day() % 7 {
        0 => 2,
        2 => 1,
        3 => 4,
        5 | 6 => 1,
        _ => 0,
    }
}

fn month_view(
    cursor: CivilDate,
    today: Option<CivilDate>,
    rail: Rail,
    chord: Label,
) -> Fallible<MonthView> {
    let first = date(cursor.year(), cursor.month(), 1)?;
    let start = need(first.add_days(-(first.weekday().index() as i64)), "monday")?;
    let weeks = (first.last_of_month().days() - start.days()) / 7 + 1;
    let cells: Vec<DateCell> = (0..weeks * 7)
        .map(|i| {
            let day = need(start.add_days(i), "day")?;
            Ok(DateCell {
                date: day,
                count: count_on(day),
                all_day: false,
                blocks: Vec::new(),
            })
        })
        .collect::<Fallible<_>>()?;
    Ok(MonthView {
        cursor: need(cells.iter().position(|c| c.date == cursor), "cursor")?,
        today: cells.iter().position(|c| Some(c.date) == today),
        cells,
        first,
        chord,
        chrome: nota_core::view::Chrome { rail, ..chrome() },
    })
}

pub(super) fn fixtures() -> Fallible<Vec<Fixture>> {
    let mut out: Vec<(String, Scene, Theme)> = Vec::new();
    let today = Some(date(2026, 8, 19)?);
    let august = month_view(date(2026, 8, 19)?, today, Rail::Expanded, Label::Today)?;
    let slim = month_view(date(2026, 8, 3)?, today, Rail::Slim, Label::Today)?;
    out.push(("month".to_string(), month(&august, &EN), Theme::NORMAL));
    out.push((
        "month_inverted".to_string(),
        month(&august, &EN),
        Theme::INVERTED,
    ));
    out.push(("month_slim".to_string(), month(&slim, &EN), Theme::NORMAL));

    // The event detail of next Tuesday and the Calendar it opens.
    let tuesday = date(2026, 10, 27)?;
    let mut view = dentist()?;
    view.span = EventSpan::Timed {
        date: tuesday,
        start_min: 15 * 60,
        end: Some((tuesday, 15 * 60 + 30)),
    };
    out.push(("event_chord".to_string(), event(&view, &EN), Theme::NORMAL));
    view.chrome.rail = Rail::Slim;
    out.push((
        "event_chord_slim".to_string(),
        event(&view, &EN),
        Theme::NORMAL,
    ));
    let from_event = month_view(
        tuesday,
        Some(date(2026, 10, 22)?),
        Rail::Expanded,
        Label::Day,
    )?;
    out.push((
        "event_month".to_string(),
        month(&from_event, &EN),
        Theme::NORMAL,
    ));
    Ok(out
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(&format!("views_{name}"), scene, theme))
        .collect())
}

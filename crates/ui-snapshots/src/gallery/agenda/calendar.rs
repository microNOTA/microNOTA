// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Calendar's day view and the event detail. The day keeps the grid (hour labels left, a dotted rule per hour, boxes
//! with ROW titles, the now-line, the cursor inverted with a ring) and adds the all-day band
//! above the hours, hours widened to the day's events (the pitch shrinks from 14 px to fit), a
//! point event as a rule with its title on a chip, and `n DUE` in the status line.

use nota_core::agenda::model::{EventId, ReminderState};
use nota_core::agenda::screens::window_of;
use nota_core::date::CivilDate;
use nota_core::nav::Label;
use nota_core::view::{
    CalendarView, DayEvent, EventSpan, EventView, ItemSource, ReminderLine, ReminderWhen,
    UndatedLine, UndatedView,
};
use nota_core::Theme;
use nota_ui::screens;
use nota_ui::{Scene, EN};

use super::{chrome, date, slim_chrome};
use crate::{id, need, Fallible, Fixture};

// --- the sample day ----------------------------------------------------------------------------

fn event(n: u32, title: &str, start_min: u16, end_min: u16) -> Fallible<DayEvent> {
    Ok(DayEvent {
        id: need(EventId::new(n), "event id")?,
        title: title.to_string(),
        all_day: false,
        start_min,
        end_min,
        point: false,
        began_before: false,
        ends_after: false,
    })
}

fn all_day(n: u32, title: &str) -> Fallible<DayEvent> {
    Ok(DayEvent {
        all_day: true,
        ..event(n, title, 0, 24 * 60)?
    })
}

fn point(n: u32, title: &str, minute: u16) -> Fallible<DayEvent> {
    Ok(DayEvent {
        point: true,
        ..event(n, title, minute, minute)?
    })
}

fn thursday() -> Fallible<CivilDate> {
    date(10, 22)
}

pub(super) fn day_view(
    events: Vec<DayEvent>,
    cursor: Option<usize>,
    hours: (u8, u8),
    now: Option<u16>,
) -> Fallible<CalendarView> {
    Ok(CalendarView {
        day: Some(thursday()?),
        is_today: now.is_some(),
        events,
        cursor,
        hours,
        now_min: now,
        due: 2,
        still: false,
        alone: false,
        chord: None,
        chrome: chrome(),
    })
}

/// The Calendar with no clock and no day stepped to an empty day under the
/// header `NO CLOCK`; `nothing_else` is an agenda without an undated list too, so only BACK is
/// labelled.
fn no_clock_view(nothing_else: bool) -> Fallible<CalendarView> {
    Ok(CalendarView {
        day: None,
        is_today: false,
        events: Vec::new(),
        cursor: None,
        hours: (8, 18),
        now_min: None,
        due: 0,
        still: nothing_else,
        alone: false,
        chord: None,
        chrome: if nothing_else {
            slim_chrome()
        } else {
            chrome()
        },
    })
}

pub(super) fn usual_day() -> Fallible<Vec<DayEvent>> {
    Ok(vec![
        all_day(1, "Ana's birthday")?,
        event(2, "Sprint review", 10 * 60, 11 * 60)?,
        event(3, "Lunch with Ana", 12 * 60 + 30, 13 * 60 + 30)?,
        event(4, "Dentist", 15 * 60, 15 * 60 + 30)?,
        point(5, "Call Mum", 17 * 60)?,
    ])
}

fn crowded_day() -> Fallible<Vec<DayEvent>> {
    let titles = [
        "Standup",
        "Design review",
        "Ana 1:1",
        "Battery numbers",
        "Call Berger",
        "Lunch",
        "Dentist",
        "Pick up the parcel",
    ];
    titles
        .iter()
        .enumerate()
        .map(|(i, title)| {
            let start = 9 * 60 + i as u16 * 20;
            event(i as u32 + 1, title, start, start + 15)
        })
        .collect()
}

fn reminder(when: ReminderWhen, state: ReminderState) -> ReminderLine {
    ReminderLine { when, state }
}

pub(super) fn dentist() -> Fallible<EventView> {
    Ok(EventView {
        id: need(EventId::new(4), "event id")?,
        title: "Dentist".to_string(),
        span: EventSpan::Timed {
            date: thursday()?,
            start_min: 15 * 60,
            end: Some((thursday()?, 15 * 60 + 30)),
        },
        place: Some("Praxis Dr. Meier, Hauptstr. 12".to_string()),
        people: vec!["Ana".to_string()],
        notes: Some(
            "Bring the insurance card and ask about the night guard, the last one broke in \
             August and the new one should be ready."
                .to_string(),
        ),
        reminders: vec![
            reminder(ReminderWhen::Before(60), ReminderState::Pending),
            reminder(
                ReminderWhen::At {
                    date: date(10, 21)?,
                    minute: 18 * 60,
                },
                ReminderState::Missed,
            ),
        ],
        source: ItemSource::Memo(id(48)?),
        chrome: chrome(),
    })
}

type Sheet = (&'static str, Scene, Theme);

/// More than one all-day event: two side by side, and more than two in one box with `3/4`
/// (not on the approved sheet).
fn band_sheets() -> Fallible<Vec<Sheet>> {
    let now = Some(14 * 60 + 32);
    let band = |count: u32, cursor: usize| -> Fallible<Scene> {
        let titles = ["Holiday", "Ana's birthday", "Parents visit", "Conference"];
        let mut events: Vec<DayEvent> = (0..count)
            .map(|i| all_day(i + 1, titles[i as usize]))
            .collect::<Fallible<_>>()?;
        events.push(event(9, "Sprint review", 10 * 60, 11 * 60)?);
        Ok(screens::day::day(
            &day_view(events, Some(cursor), (8, 18), now)?,
            &EN,
        ))
    };
    Ok(vec![
        ("ag_calendar_all_day_two", band(2, 1)?, Theme::NORMAL),
        ("ag_calendar_all_day_many", band(4, 2)?, Theme::NORMAL),
        ("ag_calendar_all_day_many_below", band(4, 4)?, Theme::NORMAL),
    ])
}

/// The list of undated events (not on the approved sheet).
fn undated_sheets() -> Fallible<Vec<Sheet>> {
    let titles = [
        "Dentist, maybe next week",
        "Call the landlord",
        "Ana's party",
        "Train to Hamburg",
        "Concert with Jonas",
        "Parent evening at school",
        "Haircut",
        "Return the drill to Peter, long title",
    ];
    let view = |count: usize, cursor: usize, alone: bool| -> Fallible<UndatedView> {
        let all: Fallible<Vec<UndatedLine>> = titles
            .iter()
            .take(count)
            .enumerate()
            .map(|(i, title)| {
                Ok(UndatedLine {
                    id: need(EventId::new(i as u32 + 1), "event id")?,
                    title: title.to_string(),
                })
            })
            .collect();
        let all = all?;
        let (first, end, window) = window_of(all.len(), cursor, 5);
        Ok(UndatedView {
            rows: all[first..end].to_vec(),
            window,
            alone,
            chord: None,
            chrome: chrome(),
        })
    };
    Ok(vec![
        (
            "ag_calendar_undated",
            screens::undated::undated(&view(3, 0, false)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_calendar_undated_scrolled",
            screens::undated::undated(&view(8, 7, false)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_calendar_undated_alone",
            screens::undated::undated(&view(1, 0, true)?, &EN),
            Theme::NORMAL,
        ),
    ])
}

/// More faces of the event detail: no end, a trip, over midnight, an undated one with a place,
/// a title of two lines, an event of the page (no bottom row).
fn event_sheets() -> Fallible<Vec<Sheet>> {
    let bare = |n: u32, title: &str, span: EventSpan, source: ItemSource| -> Fallible<EventView> {
        Ok(EventView {
            id: need(EventId::new(n), "event id")?,
            title: title.to_string(),
            span,
            place: None,
            people: Vec::new(),
            notes: None,
            reminders: Vec::new(),
            // only an event from a memo has an item to open
            chrome: if matches!(source, ItemSource::Memo(_)) {
                chrome()
            } else {
                slim_chrome()
            },
            source,
        })
    };
    let point = bare(
        1,
        "Call Mum",
        EventSpan::Timed {
            date: thursday()?,
            start_min: 17 * 60,
            end: None,
        },
        ItemSource::Page,
    )?;
    let trip = bare(
        2,
        "Conference in Lisbon",
        EventSpan::AllDay {
            first: thursday()?,
            last: date(10, 25)?,
        },
        ItemSource::Memo(id(51)?),
    )?;
    let midnight = bare(
        3,
        "Night train to Vienna",
        EventSpan::Timed {
            date: thursday()?,
            start_min: 22 * 60 + 30,
            end: Some((date(10, 23)?, 6 * 60 + 45)),
        },
        ItemSource::Memo(id(52)?),
    )?;
    let undated = EventView {
        place: Some("Cafe Central".to_string()),
        people: vec!["Ana".to_string(), "Jonas".to_string()],
        ..bare(
            4,
            "Coffee with Ana and Jonas, the plan we made at the party",
            EventSpan::Undated,
            ItemSource::Memo(id(53)?),
        )?
    };
    Ok(vec![
        (
            "ag_event_point",
            screens::event::event(&point, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_event_trip",
            screens::event::event(&trip, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_event_over_midnight",
            screens::event::event(&midnight, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_event_undated",
            screens::event::event(&undated, &EN),
            Theme::NORMAL,
        ),
    ])
}

pub(super) fn fixtures() -> Fallible<Vec<Fixture>> {
    let now = Some(14 * 60 + 32);
    let birthday = EventView {
        id: need(EventId::new(1), "event id")?,
        title: "Ana's birthday, the long version of a title".to_string(),
        span: EventSpan::AllDay {
            first: thursday()?,
            last: thursday()?,
        },
        place: None,
        people: Vec::new(),
        notes: None,
        reminders: Vec::new(),
        source: ItemSource::Deleted,
        chrome: slim_chrome(),
    };
    let sheets = vec![
        (
            "ag_calendar",
            screens::day::day(&day_view(usual_day()?, Some(3), (8, 18), now)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_calendar_all_day_cursor",
            screens::day::day(&day_view(usual_day()?, Some(0), (8, 18), now)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_calendar_point_cursor",
            screens::day::day(&day_view(usual_day()?, Some(4), (8, 18), now)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_calendar_widened",
            screens::day::day(
                &day_view(
                    vec![
                        event(1, "Early flight", 6 * 60 + 15, 8 * 60 + 30)?,
                        event(2, "Dinner with the team", 19 * 60, 21 * 60 + 30)?,
                    ],
                    Some(1),
                    (6, 22),
                    now,
                )?,
                &EN,
            ),
            Theme::NORMAL,
        ),
        (
            "ag_calendar_crowded",
            screens::day::day(&day_view(crowded_day()?, Some(2), (8, 18), now)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_calendar_other_day",
            screens::day::day(
                &day_view(
                    vec![
                        event(1, "Sprint planning", 9 * 60, 10 * 60 + 30)?,
                        all_day(2, "Holiday")?,
                    ],
                    Some(1),
                    (8, 18),
                    None,
                )?,
                &EN,
            ),
            Theme::NORMAL,
        ),
        (
            "ag_calendar_empty",
            screens::day::day(&day_view(Vec::new(), None, (8, 18), now)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_calendar_no_clock",
            screens::day::day(&no_clock_view(false)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_calendar_no_clock_nothing_else",
            screens::day::day(&no_clock_view(true)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_calendar_nothing_else_chord",
            screens::day::day(
                &CalendarView {
                    still: true,
                    chord: Some(Label::Week),
                    chrome: slim_chrome(),
                    ..day_view(Vec::new(), None, (8, 18), now)?
                },
                &EN,
            ),
            Theme::NORMAL,
        ),
        (
            "ag_calendar_inverted",
            screens::day::day(&day_view(usual_day()?, Some(3), (8, 18), now)?, &EN),
            Theme::INVERTED,
        ),
        (
            "ag_event",
            screens::event::event(&dentist()?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_event_all_day",
            screens::event::event(&birthday, &EN),
            Theme::NORMAL,
        ),
    ];
    let mut sheets = sheets;
    sheets.extend(band_sheets()?);
    sheets.extend(undated_sheets()?);
    sheets.extend(event_sheets()?);
    Ok(sheets
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(name, scene, theme))
        .collect())
}

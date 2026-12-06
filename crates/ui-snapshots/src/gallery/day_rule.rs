// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one day rule on the device's views: the Tasks views `TODAY` and `WEEK`, the Calendar's `n DUE` and Home's
//! `TASKS` of Wednesday 4 Nov, over an agenda whose tasks are placed by the real `agenda::days` rule: a task due
//! Wednesday with its reminder, one due Friday with a reminder on Wednesday, one without a due date with a reminder on
//! Wednesday (a page edit), one overdue and one far away. Every picture is the real drawer's scene over the views the
//! core builds (`TaskOrder::view`, `calendar_view`, `Index::home`).

use nota_core::agenda::index::{Index, Moment};
use nota_core::agenda::model::{
    Agenda, End, Event, ProjectId, Reminder, ReminderSpec, Source, Sym, Task, TaskBody, When,
};
use nota_core::agenda::screens::{calendar_view, TaskOrder};
use nota_core::date::{CivilDate, Clock};
use nota_core::nav::{LabelState, Rail};
use nota_core::time::{LocalTime, UnixSecs};
use nota_core::tz::{unix_from_civil, UTC};
use nota_core::view::{Chrome, HomeStats, HomeView, MemoCount, TasksFilter};
use nota_core::{BatteryReading, Theme};
use nota_ui::screens::{day::day, home::home, task_list::task_list};
use nota_ui::EN;

use crate::{need, Fallible, Fixture};

fn chrome() -> Chrome {
    Chrome {
        battery: BatteryReading::new(3900, 80).unwrap_or_else(BatteryReading::none),
        web: None,
        rail: Rail::Expanded,
        glyph: Default::default(),
    }
}

fn date(month: u8, day: u8) -> Fallible<CivilDate> {
    need(CivilDate::new(2026, month, day), "date")
}

/// Wednesday 4 Nov at noon, local = UTC.
fn wednesday() -> Fallible<(LocalTime, UnixSecs)> {
    let local = need(LocalTime::new(2026, 11, 4, 12, 0, 0), "now")?;
    let utc = unix_from_civil(&local);
    Ok((local, utc))
}

fn add(
    agenda: &mut Agenda,
    zone: Sym,
    title: &str,
    due: Option<CivilDate>,
    ring: Option<(CivilDate, Clock)>,
) -> Fallible<()> {
    let title = need(agenda.add_text(title).ok(), "title")?;
    let mut body = TaskBody::new(title, ProjectId::INBOX);
    body.due = due.map(|date| When {
        date,
        clock: None,
        zone,
    });
    let rings: Vec<Reminder> = ring
        .map(|(date, clock)| Reminder::new(ReminderSpec::At { date, clock, zone }))
        .into_iter()
        .collect();
    body.reminders = need(agenda.add_reminders(&rings).ok(), "reminders")?;
    need(
        agenda
            .add_task(|id| Task::new(id, body, Source::Page, UnixSecs::new(1)))
            .ok(),
        "task",
    )?;
    Ok(())
}

fn agenda() -> Fallible<Agenda> {
    let mut agenda = Agenda::new();
    let zone = need(agenda.intern_zone("UTC").ok(), "zone")?;
    let clock = |h, m| need(Clock::new(h, m), "clock");
    let wed = date(11, 4)?;
    add(
        &mut agenda,
        zone,
        "Buy batteries",
        Some(wed),
        Some((wed, clock(9, 0)?)),
    )?;
    add(
        &mut agenda,
        zone,
        "Call Lambert",
        Some(date(11, 6)?),
        Some((wed, clock(8, 30)?)),
    )?;
    add(
        &mut agenda,
        zone,
        "Water the plants",
        None,
        Some((wed, clock(18, 0)?)),
    )?;
    add(
        &mut agenda,
        zone,
        "Send the invoice",
        Some(date(11, 2)?),
        None,
    )?;
    add(
        &mut agenda,
        zone,
        "Renew the passport",
        Some(date(11, 12)?),
        None,
    )?;
    let lunch = need(agenda.add_text("Lunch with Ana").ok(), "title")?;
    need(
        agenda
            .add_event(|id| {
                let mut event = Event::new(id, lunch, Source::Page, UnixSecs::new(1));
                event.start = Some(When {
                    date: wed,
                    clock: Clock::new(12, 30),
                    zone,
                });
                event.end = End::Length(60);
                event
            })
            .ok(),
        "event",
    )?;
    Ok(agenda)
}

pub(crate) fn fixtures() -> Fallible<Vec<Fixture>> {
    let agenda = agenda()?;
    let (local, utc) = wednesday()?;
    let now = need(Moment::at(utc, &UTC), "moment")?;
    let tasks = |filter| {
        let order = TaskOrder::build(&agenda, None, filter, Some(&now));
        task_list(&order.view(&agenda, None, Some(&now), 0, 8, chrome()), &EN)
    };
    let calendar = calendar_view(&agenda, now.today(), Some(&now), 0, chrome());
    let index = need(Index::build(&agenda, utc, &UTC), "index")?;
    let stats = need(index.home(&now), "home")?;
    let mut shortcuts = LabelState::default().shortcuts;
    shortcuts[0] = LabelState::default().shortcuts[0];
    let home_view = HomeView {
        now: Some(local),
        memos: MemoCount::Count(47),
        stats: Some(HomeStats {
            tasks: stats.tasks,
            events: stats.events,
        }),
        battery: chrome().battery,
        web: None,
        rail: Rail::Expanded,
        shortcuts,
        glyph: Default::default(),
        timeline: index.timeline(&now),
        zone_missing: false,
        plain_card: false,
        saver: false,
        update: false,
    };
    Ok(vec![
        Fixture::themed(
            "day_rule_tasks_today",
            tasks(TasksFilter::Today),
            Theme::NORMAL,
        ),
        Fixture::themed(
            "day_rule_tasks_week",
            tasks(TasksFilter::Week),
            Theme::NORMAL,
        ),
        Fixture::themed("day_rule_calendar", day(&calendar, &EN), Theme::NORMAL),
        Fixture::themed("day_rule_home", home(&home_view, &EN), Theme::NORMAL),
    ])
}

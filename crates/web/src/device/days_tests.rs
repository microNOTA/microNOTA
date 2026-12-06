// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One fixture, one day rule: the device's Tasks and Calendar screens, the page's list and DUE band
//! over an agenda, and the fake's over forms place the same tasks on the same days.

use nota_core::agenda::edit::TaskForm;
use nota_core::agenda::index::Moment;
use nota_core::agenda::journal::{ReminderRow, ReminderSpecRow, ReminderStateRow, WhenRow};
use nota_core::agenda::model::{
    Agenda, ProjectId, Reminder, ReminderSpec, Source, Task, TaskBody, When,
};
use nota_core::agenda::screens::{calendar_view, TaskOrder};
use nota_core::battery::BatteryReading;
use nota_core::connect::Remind;
use nota_core::date::{CivilDate, Clock};
use nota_core::nav::Rail;
use nota_core::time::UnixSecs;
use nota_core::transcribe::session::Glyph;
use nota_core::tz::UTC;
use nota_core::view::{Chrome, DueLabel, TaskGroup, TasksFilter};

use super::tasks;
use super::tests::day;
use crate::backend::{DoneFilter, IsoWeek, TaskFilter, WebBackend, WeekView};
use crate::fake::{blank_task, FakeBackend};

/// What a task of the fixture is: a due date and time, and the day of its pending reminder.
struct Fx {
    title: &'static str,
    due: Option<(&'static str, Option<&'static str>)>,
    ring: Option<&'static str>,
}

const fn fx(
    title: &'static str,
    due: Option<(&'static str, Option<&'static str>)>,
    ring: Option<&'static str>,
) -> Fx {
    Fx { title, due, ring }
}

/// Wednesday 4 November 2026 is today. A reminder alone, a due day with a reminder on it, a
/// reminder before the due day, a reminder after an overdue due date, a far reminder.
const FIXTURE: [Fx; 8] = [
    fx("batteries", Some(("2026-11-04", None)), Some("2026-11-04")),
    fx(
        "lambert",
        Some(("2026-11-06", Some("15:00"))),
        Some("2026-11-04"),
    ),
    fx("plants", None, Some("2026-11-04")),
    fx("invoice", Some(("2026-11-02", None)), Some("2026-11-05")),
    fx("ferns", None, Some("2026-11-10")),
    fx("passport", Some(("2026-11-14", None)), None),
    fx("nothing", None, None),
    fx(
        "morning",
        Some(("2026-11-04", Some("10:00"))),
        Some("2026-11-05"),
    ),
];

fn moment() -> Moment {
    let secs = day("2026-11-04").days() * 86_400 + 12 * 3600;
    Moment::at(UnixSecs::new(secs), &UTC).expect("a moment")
}

fn chrome() -> Chrome {
    Chrome {
        battery: BatteryReading::none(),
        web: None,
        rail: Rail::Expanded,
        glyph: Glyph::ABSENT,
    }
}

fn agenda() -> Agenda {
    let mut a = Agenda::new();
    let zone = a.intern_zone("UTC").expect("zone");
    for fx in &FIXTURE {
        let title = a.add_text(fx.title).expect("text");
        let mut body = TaskBody::new(title, ProjectId::INBOX);
        body.due = fx.due.map(|(date, clock)| When {
            date: day(date),
            clock: clock.and_then(Clock::parse),
            zone,
        });
        let rings: Vec<Reminder> = fx
            .ring
            .map(|date| {
                Reminder::new(ReminderSpec::At {
                    date: day(date),
                    clock: Clock::new(9, 0).expect("clock"),
                    zone,
                })
            })
            .into_iter()
            .collect();
        body.reminders = a.add_reminders(&rings).expect("reminders");
        a.add_task(|id| Task::new(id, body, Source::Page, UnixSecs::new(1)))
            .expect("task");
    }
    a
}

fn fake() -> FakeBackend {
    let fake = FakeBackend::new(0);
    fake.set_clock_state(Some(moment().utc));
    for fx in &FIXTURE {
        fake.add_task(TaskForm {
            due_date: fx.due.map(|(date, _)| date.to_string()),
            due_time: fx.due.and_then(|(_, time)| time).map(str::to_string),
            reminders: fx
                .ring
                .map(|date| ReminderRow {
                    spec: ReminderSpecRow::At(WhenRow {
                        date: date.to_string(),
                        time: Some("09:00".to_string()),
                        zone: "UTC".to_string(),
                    }),
                    state: ReminderStateRow::Pending,
                    o: false,
                })
                .into_iter()
                .collect(),
            ..blank_task(fx.title)
        });
    }
    fake
}

type Placed = Vec<(String, TaskGroup, DueLabel)>;

fn sorted(mut placed: Placed) -> Placed {
    placed.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    placed
}

fn titles(chips: &[crate::backend::DueTask]) -> Vec<String> {
    chips.iter().map(|chip| chip.title.clone()).collect()
}

#[test]
fn the_device_the_page_and_the_fake_place_one_fixture_on_the_same_days() {
    let now = moment();
    let a = agenda();
    let device: Placed = TaskOrder::build(&a, None, TasksFilter::All, Some(&now))
        .view(&a, None, Some(&now), 0, 50, chrome())
        .rows
        .into_iter()
        .map(|row| (row.title, row.group, row.due))
        .collect();
    let read = super::Read {
        agenda: &a,
        org: &nota_core::organise::queue::OrgQueue::default(),
        rule: &UTC,
        now: Some(now.utc),
        answers: &[],
        remind: Remind::OFF,
    };
    let filter = TaskFilter {
        done: DoneFilter::Open,
        ..TaskFilter::default()
    };
    let page = tasks::page(&read, &filter, 0, 50);
    let from_page: Placed = page
        .rows
        .into_iter()
        .map(|row| (row.title, row.group, row.due))
        .collect();
    let fake = fake();
    let from_fake: Placed = fake
        .tasks(&filter, 0, 50)
        .rows
        .into_iter()
        .map(|row| (row.title, row.group, row.due))
        .collect();
    let device = sorted(device);
    assert_eq!(device.len(), FIXTURE.len());
    assert_eq!(sorted(from_page), device, "the page's list");
    assert_eq!(sorted(from_fake), device, "the fake's list");

    let groups = |title: &str| device.iter().find(|row| row.0 == title).map(|row| row.1);
    assert_eq!(groups("plants"), Some(TaskGroup::Today));
    assert_eq!(groups("lambert"), Some(TaskGroup::Today), "reminded today");
    assert_eq!(groups("ferns"), Some(TaskGroup::Upcoming));
    assert_eq!(
        groups("invoice"),
        Some(TaskGroup::Overdue),
        "by the due date"
    );
    assert_eq!(groups("nothing"), Some(TaskGroup::NoDate));

    // The week: the Calendar's `n DUE` of each day is the length of the page's chips of the day.
    let week = IsoWeek::containing(day("2026-11-04")).expect("week");
    let view = WeekView::build(&a, week, 50);
    let fake_view = fake.week(week).expect("week");
    for index in 0..7 {
        let date: CivilDate = week.day(index).expect("day");
        let shown = calendar_view(&a, date, Some(&now), 0, chrome()).due;
        assert_eq!(view.due[index].len(), shown as usize, "{date}");
        assert_eq!(
            titles(&view.due[index]),
            titles(&fake_view.due[index]),
            "{date}"
        );
    }
    let chips = |index: usize| -> Vec<(&str, bool)> {
        let list = &view.due[index];
        list.iter().map(|c| (c.title.as_str(), c.bell)).collect()
    };
    assert_eq!(
        chips(2),
        [
            ("batteries", true),
            ("lambert", true),
            ("plants", true),
            ("morning", false)
        ],
        "Wednesday: the bell on a reminder's day, the timed one after"
    );
    assert_eq!(chips(3), [("invoice", true), ("morning", true)]);
    assert_eq!(chips(0), [("invoice", false)]);
    assert_eq!(chips(4), [("lambert", false)]);
    assert_eq!(fake_view.due[2].iter().filter(|c| c.bell).count(), 3);
}

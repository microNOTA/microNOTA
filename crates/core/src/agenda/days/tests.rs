// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one day rule: a task's days, and the device's views that use it.

use proptest::prelude::*;

use super::*;
use crate::agenda::index::{Index, Moment};
use crate::agenda::model::{ProjectId, Reminder, Source, Sym, TaskBody, TaskId, When};
use crate::agenda::screens::{calendar_view, TaskOrder};
use crate::battery::BatteryReading;
use crate::date::Clock;
use crate::nav::Rail;
use crate::time::UnixSecs;
use crate::transcribe::session::Glyph;
use crate::tz::UTC;
use crate::view::{Chrome, DueLabel, TaskGroup, TasksFilter};

/// Tuesday 2026-11-03.
fn tue() -> CivilDate {
    day(0)
}

/// The day `n` after Tuesday 2026-11-03.
fn day(n: i64) -> CivilDate {
    CivilDate::new(2026, 11, 3).unwrap().add_days(n).unwrap()
}

fn chrome() -> Chrome {
    Chrome {
        battery: BatteryReading::none(),
        web: None,
        rail: Rail::Expanded,
        glyph: Glyph::ABSENT,
    }
}

fn noon(d: CivilDate) -> Moment {
    Moment::at(UnixSecs::new(d.days() * 86_400 + 12 * 3600), &UTC).unwrap()
}

/// A reminder as a test states it: the day (offset from Tuesday) and its state.
#[derive(Clone, Copy, Debug)]
enum Ring {
    At(i64, ReminderState),
    Before,
}

struct Fx {
    agenda: Agenda,
    zone: Sym,
}

impl Fx {
    fn new() -> Fx {
        let mut agenda = Agenda::new();
        let zone = agenda.intern_zone("UTC").unwrap();
        Fx { agenda, zone }
    }

    fn task(&mut self, title: &str, due: Option<i64>, rings: &[Ring], done: bool) -> TaskId {
        let title = self.agenda.add_text(title).unwrap();
        let mut body = TaskBody::new(title, ProjectId::INBOX);
        body.due = due.map(|n| When {
            date: day(n),
            clock: None,
            zone: self.zone,
        });
        let list: Vec<Reminder> = rings
            .iter()
            .map(|ring| match *ring {
                Ring::At(n, state) => Reminder {
                    spec: ReminderSpec::At {
                        date: day(n),
                        clock: Clock::new(9, 0).unwrap(),
                        zone: self.zone,
                    },
                    state,
                    other: false,
                },
                Ring::Before => Reminder::new(ReminderSpec::Before(10)),
            })
            .collect();
        body.reminders = self.agenda.add_reminders(&list).unwrap();
        self.agenda
            .add_task(|id| {
                let mut task = Task::new(id, body, Source::Page, UnixSecs::new(1));
                task.done = done;
                task.done_at = done.then(|| UnixSecs::new(day(0).days() * 86_400));
                task
            })
            .unwrap()
    }

    fn days(&self, id: TaskId, from: i64, to: i64) -> Vec<(i64, Why)> {
        let task = self.agenda.task(id).unwrap();
        task_days(&self.agenda, task, day(from), day(to))
            .into_iter()
            .map(|(d, why)| (d.days() - tue().days(), why))
            .collect()
    }

    /// The titles the Tasks screen lists in `filter` on the day `n` after Tuesday.
    fn view(&self, filter: TasksFilter, n: i64) -> Vec<(String, TaskGroup, DueLabel, bool)> {
        let now = noon(day(n));
        let order = TaskOrder::build(&self.agenda, None, filter, Some(&now));
        order
            .view(&self.agenda, None, Some(&now), 0, 50, chrome())
            .rows
            .into_iter()
            .map(|row| (row.title, row.group, row.due, row.bell))
            .collect()
    }

    fn titles(&self, filter: TasksFilter, n: i64) -> Vec<String> {
        self.view(filter, n).into_iter().map(|row| row.0).collect()
    }

    fn calendar_due(&self, n: i64) -> u32 {
        calendar_view(&self.agenda, day(n), Some(&noon(day(n))), 0, chrome()).due
    }

    /// Home's `TASKS`, from an index built on the day `built` and asked on the day `n`.
    fn home(&self, built: i64, n: i64) -> Option<u32> {
        let index = Index::build(&self.agenda, noon(day(built)).utc, &UTC)?;
        Some(index.home(&noon(day(n)))?.tasks)
    }
}

const PENDING: ReminderState = ReminderState::Pending;

#[test]
fn a_task_has_its_due_day_and_a_day_for_each_pending_reminder_once() {
    let mut fx = Fx::new();
    let id = fx.task(
        "ring",
        Some(3),
        &[
            Ring::At(1, PENDING),
            Ring::At(1, ReminderState::Snoozed(UnixSecs::new(5))),
            Ring::At(3, PENDING),
            Ring::At(5, PENDING),
            Ring::At(2, ReminderState::Dismissed),
            Ring::At(2, ReminderState::Alerted),
            Ring::At(2, ReminderState::Missed),
            Ring::Before,
        ],
        false,
    );
    assert_eq!(
        fx.days(id, 0, 9),
        [(1, Why::Reminder), (3, Why::Both), (5, Why::Reminder)]
    );
    assert_eq!(fx.days(id, 2, 4), [(3, Why::Both)]);
    assert_eq!(fx.days(id, 4, 4), []);
}

#[test]
fn a_due_day_without_a_reminder_on_it_is_due_only() {
    let mut fx = Fx::new();
    let id = fx.task(
        "plain",
        Some(3),
        &[Ring::At(1, PENDING), Ring::Before],
        false,
    );
    assert_eq!(fx.days(id, 3, 3), [(3, Why::Due)]);
    assert_eq!(fx.days(id, 1, 1), [(1, Why::Reminder)]);
}

#[test]
fn a_task_without_a_due_date_has_the_days_of_its_pending_reminders() {
    let mut fx = Fx::new();
    let id = fx.task(
        "edited",
        None,
        &[
            Ring::At(4, PENDING),
            Ring::At(2, PENDING),
            Ring::At(1, ReminderState::Missed),
        ],
        false,
    );
    assert_eq!(fx.days(id, 0, 9), [(2, Why::Reminder), (4, Why::Reminder)]);
    let task = fx.agenda.task(id).unwrap();
    assert_eq!(
        first_day(&fx.agenda, task, day(0)),
        Some((day(2), Why::Reminder))
    );
    assert_eq!(
        first_day(&fx.agenda, task, day(3)),
        Some((day(4), Why::Reminder))
    );
    assert_eq!(first_day(&fx.agenda, task, day(5)), None);
}

#[test]
fn a_done_task_and_a_task_with_nothing_have_no_day() {
    let mut fx = Fx::new();
    let done = fx.task("done", Some(1), &[Ring::At(1, PENDING)], true);
    let bare = fx.task("bare", None, &[Ring::Before], false);
    assert_eq!(fx.days(done, 0, 9), []);
    assert_eq!(fx.days(bare, 0, 9), []);
}

/// "remind me tomorrow to buy batteries" recorded on Tuesday is due Wednesday without a
/// time; it is in Wednesday's `TODAY`, the Calendar's `1 DUE` and Home's `TASKS`.
#[test]
fn a_reminded_task_is_in_the_days_views() {
    let mut fx = Fx::new();
    fx.task("buy batteries", Some(1), &[Ring::At(1, PENDING)], false);
    assert_eq!(fx.titles(TasksFilter::Today, 1), ["buy batteries"]);
    assert_eq!(fx.calendar_due(1), 1);
    assert_eq!(fx.home(1, 1), Some(1));
    assert_eq!(
        fx.home(0, 1),
        Some(1),
        "an index of Tuesday, asked on Wednesday"
    );
    assert_eq!(fx.titles(TasksFilter::Today, 0), Vec::<String>::new());
    assert_eq!(fx.calendar_due(0), 0);
    assert_eq!(fx.home(0, 0), Some(0));
}

/// Second half: a task due Friday with a reminder on Wednesday shows on both days and is
/// overdue only after Friday.
#[test]
fn a_task_due_friday_with_a_reminder_wednesday_shows_on_both_days() {
    let mut fx = Fx::new();
    fx.task("call", Some(3), &[Ring::At(1, PENDING)], false);
    let [mon, wed, thu, fri, sat] = [-1, 1, 2, 3, 4];
    assert_eq!(fx.titles(TasksFilter::Today, mon), Vec::<String>::new());
    assert_eq!(fx.titles(TasksFilter::Today, wed), ["call"]);
    assert_eq!(fx.titles(TasksFilter::Today, thu), Vec::<String>::new());
    assert_eq!(fx.titles(TasksFilter::Today, fri), ["call"]);
    assert_eq!(fx.titles(TasksFilter::Today, sat), ["call"]);
    assert_eq!(fx.view(TasksFilter::Today, wed)[0].1, TaskGroup::Today);
    assert_eq!(fx.view(TasksFilter::Today, fri)[0].1, TaskGroup::Today);
    assert_eq!(fx.view(TasksFilter::Today, sat)[0].1, TaskGroup::Overdue);
    assert_eq!(fx.titles(TasksFilter::Overdue, fri), Vec::<String>::new());
    assert_eq!(fx.titles(TasksFilter::Overdue, sat), ["call"]);
    for (n, due) in [(mon, 0), (wed, 1), (thu, 0), (fri, 1)] {
        assert_eq!(fx.calendar_due(n), due, "Calendar {n}");
    }
    for (n, tasks) in [(mon, 0), (wed, 1), (thu, 0), (fri, 1), (sat, 1)] {
        assert_eq!(fx.home(n, n), Some(tasks), "Home {n}");
    }
}

#[test]
fn an_overdue_task_is_late_by_its_due_date_alone() {
    let mut fx = Fx::new();
    fx.task("late", Some(-2), &[Ring::At(1, PENDING)], false);
    fx.task("undated", None, &[Ring::At(-3, PENDING)], false);
    assert_eq!(fx.view(TasksFilter::Overdue, 0)[0].0, "late");
    assert_eq!(
        fx.titles(TasksFilter::Overdue, 0).len(),
        1,
        "a reminder's day is never late"
    );
    assert_eq!(fx.titles(TasksFilter::Today, 1).len(), 1);
    assert_eq!(fx.view(TasksFilter::Today, 1)[0].1, TaskGroup::Overdue);
    assert_eq!(
        fx.calendar_due(1),
        1,
        "its reminder's day counts in the Calendar"
    );
    assert_eq!(fx.home(1, 1), Some(1), "late and reminded today: once");
}

#[test]
fn a_task_without_a_due_date_is_on_its_next_reminders_day() {
    let mut fx = Fx::new();
    fx.task(
        "edited",
        None,
        &[Ring::At(1, PENDING), Ring::At(4, PENDING)],
        false,
    );
    let ahead = fx.view(TasksFilter::All, 0);
    assert_eq!(ahead.len(), 1);
    assert_eq!(ahead[0].1, TaskGroup::Upcoming);
    assert_eq!(ahead[0].2, DueLabel::Weekday(day(1).weekday()));
    assert!(ahead[0].3, "the bell");
    let today = fx.view(TasksFilter::Today, 1);
    assert_eq!(today[0].1, TaskGroup::Today);
    assert_eq!(today[0].2, DueLabel::Today);
    assert_eq!(
        fx.view(TasksFilter::All, 2)[0].2,
        DueLabel::Weekday(day(4).weekday())
    );
    assert_eq!(fx.titles(TasksFilter::Week, 0), ["edited"]);
    assert_eq!(
        fx.titles(TasksFilter::Week, -9),
        Vec::<String>::new(),
        "beyond the week"
    );
    assert_eq!(
        fx.view(TasksFilter::All, 5)[0].1,
        TaskGroup::NoDate,
        "all its reminders passed"
    );
}

#[test]
fn week_lists_a_task_on_the_day_of_its_reminder_and_not_an_overdue_one() {
    let mut fx = Fx::new();
    fx.task("far due", Some(20), &[Ring::At(3, PENDING)], false);
    fx.task("late", Some(-1), &[Ring::At(3, PENDING)], false);
    assert_eq!(fx.titles(TasksFilter::Week, 0), ["far due"]);
    assert_eq!(fx.titles(TasksFilter::Week, -20), Vec::<String>::new());
}

// --- the property: one rule, every view ----------------------------------------------------------

#[derive(Debug, Clone)]
struct Raw {
    due: Option<i64>,
    rings: Vec<Ring>,
    done: bool,
}

fn rings() -> impl Strategy<Value = Ring> {
    (0u8..7, 0i64..14).prop_map(|(state, n)| match state {
        0..=2 => Ring::At(n, PENDING),
        3 => Ring::At(n, ReminderState::Snoozed(UnixSecs::new(1))),
        4 => Ring::At(n, ReminderState::Dismissed),
        5 => Ring::At(n, ReminderState::Missed),
        _ => Ring::Before,
    })
}

fn raws() -> impl Strategy<Value = Vec<Raw>> {
    prop::collection::vec(
        (
            prop::option::of(0i64..14),
            prop::collection::vec(rings(), 0..4),
            0u8..6,
        )
            .prop_map(|(due, rings, done)| Raw {
                due,
                rings,
                done: done == 0,
            }),
        0..14,
    )
}

/// The rule stated again from the raw data: open and (late, due that day, or a pending `At` on it).
fn belongs(raw: &Raw, n: i64) -> (bool, bool) {
    let rings = raw
        .rings
        .iter()
        .any(|r| matches!(r, Ring::At(d, s) if *d == n && matches!(s, ReminderState::Pending | ReminderState::Snoozed(_))));
    let placed = !raw.done && (raw.due == Some(n) || rings);
    let late = !raw.done && raw.due.is_some_and(|due| due < n);
    (placed, late)
}

proptest! {
    #[test]
    fn each_task_once_per_day_and_every_count_equals_its_list(raws in raws(), built in 0i64..10) {
        let mut fx = Fx::new();
        let ids: Vec<TaskId> = raws
            .iter()
            .map(|raw| fx.task("t", raw.due, &raw.rings, raw.done))
            .collect();
        for n in 0..14 {
            let listed = ids.iter().zip(&raws).filter(|(id, _)| {
                let days = fx.days(**id, n, n);
                assert!(days.len() <= 1, "a task is on a day once: {days:?}");
                !days.is_empty()
            }).count();
            let placed = raws.iter().filter(|raw| belongs(raw, n).0).count();
            prop_assert_eq!(listed, placed, "the list of day {}", n);
            prop_assert_eq!(fx.calendar_due(n) as usize, placed, "Calendar {}", n);
            let today = raws.iter().filter(|raw| { let (p, l) = belongs(raw, n); p || l }).count();
            let order = TaskOrder::build(&fx.agenda, None, TasksFilter::Today, Some(&noon(day(n))));
            prop_assert_eq!(order.len(), today, "TODAY {}", n);
            if n >= built {
                prop_assert_eq!(fx.home(n, n), Some(today as u32), "Home {}", n);
                prop_assert_eq!(fx.home(built, n), Some(today as u32), "Home {} from an index of {}", n, built);
            }
        }
        let all: Vec<_> = ids.iter().map(|id| fx.days(*id, 0, 13)).collect();
        for days in all {
            prop_assert!(days.windows(2).all(|w| w[0].0 < w[1].0), "ascending, once each");
        }
    }
}

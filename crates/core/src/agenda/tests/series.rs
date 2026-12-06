// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A series made, changed and ended from the page as one `series.set` record: each plan is applied
//! with the journal's own `apply`, so what the tests see is what the fold would make.

use super::model::{date, ts};
use crate::agenda::edit::{plan_edit, Edit, Env, Planned, Rejected, TaskForm};
use crate::agenda::journal::{apply, validate, Op, Record, RuleRow, SourceRow};
use crate::agenda::model::{Agenda, Error, Kind, ProjectId, Source, TaskId};
use crate::agenda::series::{Cap, Rule, SeriesRule, WeekdaySet};
use crate::params::{P_CAPACITY, P_REPEAT_MAX};
use crate::recording::RecordingId;
use crate::settings::Invalid;
use crate::time::Weekday;

const ZONE: &str = "Europe/Berlin";

fn env(now: i64) -> Env<'static> {
    Env {
        now: Some(ts(now)),
        zone: ZONE,
    }
}

fn form(title: &str, due: &str) -> TaskForm {
    TaskForm {
        title: title.into(),
        description: "Every plant".into(),
        project: ProjectId::INBOX.get(),
        tags: Vec::new(),
        priority: 2,
        due_date: Some(due.into()),
        due_time: Some("09:30".into()),
        reminders: Vec::new(),
        done: false,
    }
}

fn weekly(day: Weekday, until: (u16, u8, u8)) -> SeriesRule {
    SeriesRule {
        rule: Rule::Weeks {
            n: 1,
            weekdays: WeekdaySet::of(&[day]),
        },
        until: date(until.0, until.1, until.2),
    }
}

/// Mondays from the 2nd of November 2026 to the 30th: five instances.
fn mondays() -> SeriesRule {
    weekly(Weekday::Mon, (2026, 11, 30))
}

fn store(a: &mut Agenda, planned: &Planned) {
    let record = Record {
        src: None,
        cmd: None,
        seq: 1,
        at: planned.at.get(),
        op: planned.op.clone(),
    };
    validate(a, &record).expect("the plan validates");
    apply(a, &record).expect("and applies");
}

fn new_series(a: &mut Agenda, series: SeriesRule, now: i64) -> Planned {
    let edit = Edit::NewSeries {
        form: form("  Water the plants ", "2026-11-02"),
        series,
    };
    let planned = plan_edit(a, &edit, &env(now)).expect("a series is planned");
    store(a, &planned);
    planned
}

fn change(
    a: &Agenda,
    id: u32,
    form: TaskForm,
    series: SeriesRule,
    now: i64,
) -> Result<Planned, Rejected> {
    let id = TaskId::new(id).unwrap();
    let seen = a.task(id).map_or(ts(0), |t| t.changed);
    let edit = Edit::ChangeSeries {
        id,
        seen,
        form,
        series,
    };
    plan_edit(a, &edit, &env(now))
}

/// `(id, due date, done)` of every task, by id.
fn tasks(a: &Agenda) -> Vec<(u32, String, bool)> {
    let mut all: Vec<_> = a
        .tasks()
        .map(|t| {
            let due = t.body.due.map(|d| d.date.to_string());
            (t.id.get(), due.unwrap_or_default(), t.done)
        })
        .collect();
    all.sort();
    all
}

fn dates(a: &Agenda) -> Vec<String> {
    tasks(a).into_iter().map(|t| t.1).collect()
}

fn done(a: &mut Agenda, id: u32, now: i64) {
    let id = TaskId::new(id).unwrap();
    let seen = a.task(id).unwrap().changed;
    let edit = Edit::TaskDone {
        id,
        seen,
        done: true,
    };
    let planned = plan_edit(a, &edit, &env(now)).unwrap();
    store(a, &planned);
}

fn rows(planned: &Planned) -> (&[crate::agenda::journal::TaskRow], &[u32]) {
    match &planned.op {
        Op::SeriesSet { tasks, delete } => (tasks, delete),
        other => panic!("not a series record: {other:?}"),
    }
}

// --- a new series ---------------------------------------------------------------------------

#[test]
fn a_new_series_is_every_instance_in_one_record() {
    let mut a = Agenda::new();
    let planned = new_series(&mut a, mondays(), 5_000);
    let (made, gone) = rows(&planned);
    assert!(gone.is_empty());
    assert_eq!(made.len(), 5, "every instance at once");
    assert_eq!(
        dates(&a),
        [
            "2026-11-02",
            "2026-11-09",
            "2026-11-16",
            "2026-11-23",
            "2026-11-30"
        ]
    );
    assert_eq!(
        made.iter().map(|r| r.id).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5]
    );
    let series = made[0].series.clone().unwrap();
    assert_eq!(series.id, 1);
    assert_eq!(
        series.rule,
        RuleRow::Weeks {
            n: 1,
            weekdays: vec![0]
        }
    );
    for row in made {
        assert_eq!(row.series.as_ref(), Some(&series), "one series");
        assert_eq!(row.body.title, "Water the plants", "trimmed");
        assert_eq!(row.body.due_time.as_deref(), Some("09:30"));
        assert_eq!(row.body.zone.as_deref(), Some(ZONE));
        assert_eq!(
            (row.source, row.created, row.changed),
            (SourceRow::Page, 5_000, 5_000)
        );
        assert!(!row.done);
    }
    assert!(planned.memos.is_empty() && planned.answers.is_empty());
    assert_eq!(planned.at, ts(5_000));
    assert_eq!(a.next_ids().series, 2, "the id is never used again");
    assert_eq!(a.next_ids().task, 6);
    let own = a.task(TaskId::new(3).unwrap()).unwrap().series.unwrap();
    assert_eq!(own.id.get(), 1);
    assert_eq!(
        own.rule,
        Rule::Weeks {
            n: 1,
            weekdays: WeekdaySet::of(&[Weekday::Mon])
        }
    );
}

#[test]
fn a_second_series_gets_the_next_series_id() {
    let mut a = Agenda::new();
    new_series(&mut a, mondays(), 5_000);
    let planned = new_series(&mut a, weekly(Weekday::Fri, (2026, 11, 30)), 5_001);
    let (made, _) = rows(&planned);
    assert_eq!(made[0].series.as_ref().map(|s| s.id), Some(2));
    assert_eq!(made[0].id, 6);
}

#[test]
fn a_monthly_series_on_the_31st_falls_on_each_months_last_day() {
    let mut a = Agenda::new();
    let series = SeriesRule {
        rule: Rule::MonthDay(31),
        until: date(2027, 2, 28),
    };
    let edit = Edit::NewSeries {
        form: form("Pay rent", "2026-11-30"),
        series,
    };
    let planned = plan_edit(&a, &edit, &env(5_000)).unwrap();
    store(&mut a, &planned);
    assert_eq!(
        dates(&a),
        ["2026-11-30", "2026-12-31", "2027-01-31", "2027-02-28"]
    );
}

#[test]
fn a_series_past_the_caps_is_refused_with_the_numbers_and_nothing_is_planned() {
    let a = Agenda::new();
    let ask = |series| {
        let edit = Edit::NewSeries {
            form: form("x", "2026-11-02"),
            series,
        };
        plan_edit(&a, &edit, &env(5_000))
    };
    let daily = |until| SeriesRule {
        rule: Rule::Days(1),
        until,
    };
    assert_eq!(
        ask(daily(date(2027, 2, 20))),
        Err(Rejected::Cap(Cap {
            count: P_REPEAT_MAX + 1,
            end: date(2027, 2, 20),
            too_many: true,
            too_far: false,
        })),
        "101 instances"
    );
    let far = ask(SeriesRule {
        rule: Rule::Days(30),
        until: date(2028, 11, 3),
    });
    assert!(matches!(far, Err(Rejected::Cap(cap)) if cap.too_far && !cap.too_many));
    let last = date(2026, 11, 2).add_days(99).unwrap();
    let edge = ask(daily(last)).expect("exactly P_REPEAT_MAX is allowed");
    assert_eq!(rows(&edge).0.len(), P_REPEAT_MAX);
}

#[test]
fn a_series_the_form_cannot_make_is_refused_as_an_invalid_field() {
    let a = Agenda::new();
    let plan = |form, series| plan_edit(&a, &Edit::NewSeries { form, series }, &env(1));
    let early = weekly(Weekday::Mon, (2026, 10, 1));
    assert_eq!(
        plan(form("x", "2026-11-02"), early),
        Err(Rejected::Invalid(Invalid::EndInvalid)),
        "an end before the first instance is no series"
    );
    let undated = TaskForm {
        due_date: None,
        due_time: None,
        ..form("x", "")
    };
    assert_eq!(
        plan(undated, mondays()),
        Err(Rejected::Invalid(Invalid::DateInvalid))
    );
    assert_eq!(
        plan(form("  ", "2026-11-02"), mondays()),
        Err(Rejected::Invalid(Invalid::TitleEmpty))
    );
    let elsewhere = TaskForm {
        project: 9,
        ..form("x", "2026-11-02")
    };
    assert_eq!(
        plan(elsewhere, mondays()),
        Err(Rejected::Invalid(Invalid::UnknownProject))
    );
    assert_eq!(
        plan(form("x", "2026-13-40"), mondays()),
        Err(Rejected::Invalid(Invalid::DateInvalid))
    );
}

#[test]
fn a_series_that_does_not_fit_the_list_is_refused_whole() {
    let mut a = Agenda::new();
    let fill = P_CAPACITY.tasks - 4;
    for n in 0..fill {
        let edit = Edit::NewTask(TaskForm {
            due_date: None,
            due_time: None,
            ..form(&format!("T{n}"), "")
        });
        let planned = plan_edit(&a, &edit, &env(1)).unwrap();
        store(&mut a, &planned);
    }
    let edit = Edit::NewSeries {
        form: form("x", "2026-11-02"),
        series: mondays(),
    };
    assert_eq!(
        plan_edit(&a, &edit, &env(2)),
        Err(Rejected::Refused(Error::Full(Kind::Task))),
        "five do not fit four places, not one is made"
    );
    let four = Edit::NewSeries {
        form: form("x", "2026-11-02"),
        series: weekly(Weekday::Mon, (2026, 11, 23)),
    };
    let planned = plan_edit(&a, &four, &env(2)).unwrap();
    store(&mut a, &planned);
    assert_eq!(a.slots().tasks, 0);
}

// --- a changed series -----------------------------------------------------------------------

fn instance_form(title: &str) -> TaskForm {
    TaskForm {
        due_date: Some("2000-01-01".into()),
        ..form(title, "")
    }
}

#[test]
fn a_changed_series_applies_the_form_to_every_open_instance_and_keeps_their_ids() {
    let mut a = Agenda::new();
    new_series(&mut a, mondays(), 5_000);
    let planned = change(&a, 2, instance_form("Water the herbs"), mondays(), 6_000).unwrap();
    let (changed, gone) = rows(&planned);
    assert!(gone.is_empty());
    assert_eq!(changed.len(), 5);
    store(&mut a, &planned);
    assert_eq!(
        dates(&a),
        [
            "2026-11-02",
            "2026-11-09",
            "2026-11-16",
            "2026-11-23",
            "2026-11-30"
        ],
        "the form's own date does not move the instance"
    );
    assert_eq!(
        tasks(&a).iter().map(|t| t.0).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5]
    );
    for task in a.tasks() {
        assert_eq!(a.text(task.body.title), "Water the herbs");
        assert_eq!(task.changed, ts(6_000), "stamped");
        assert_eq!(task.created, ts(5_000));
        assert_eq!(task.series.map(|s| s.id.get()), Some(1));
    }
}

#[test]
fn done_instances_stay_as_they_are_and_the_rule_starts_at_the_first_open_one() {
    let mut a = Agenda::new();
    new_series(&mut a, mondays(), 5_000);
    done(&mut a, 1, 5_500);
    let before = a.task(TaskId::new(1).unwrap()).copied().unwrap();
    let before_title = a.text(before.body.title).to_owned();
    let tuesdays = weekly(Weekday::Tue, (2026, 12, 8));
    let planned = change(&a, 3, instance_form("Water"), tuesdays, 6_000).unwrap();
    let (changed, gone) = rows(&planned);
    assert!(
        changed.iter().all(|r| r.id != 1),
        "the done one is not in the record"
    );
    store(&mut a, &planned);
    let after = a.task(TaskId::new(1).unwrap()).unwrap();
    assert!(after.done && after.changed == before.changed);
    assert_eq!(a.text(after.body.title), before_title);
    assert_eq!(after.body.due.map(|d| d.date), Some(date(2026, 11, 2)));
    assert_eq!(
        dates(&a),
        [
            "2026-11-02",
            "2026-11-10",
            "2026-11-17",
            "2026-11-24",
            "2026-12-01",
            "2026-12-08"
        ],
        "Tuesdays from the first open instance's date on; the first open ones keep their ids"
    );
    assert_eq!(gone.len(), 0);
    let ids: Vec<u32> = tasks(&a).iter().map(|t| t.0).collect();
    assert_eq!(
        ids,
        [1, 2, 3, 4, 5, 6],
        "the extra instance has the next id"
    );
}

#[test]
fn an_earlier_end_removes_the_instances_beyond_it_and_a_later_end_adds_new_ones() {
    let mut a = Agenda::new();
    new_series(&mut a, mondays(), 5_000);
    done(&mut a, 1, 5_500);
    let ended = weekly(Weekday::Mon, (2026, 11, 16));
    let planned = change(&a, 2, instance_form("Water the plants"), ended, 6_000).unwrap();
    let (changed, gone) = rows(&planned);
    assert!(
        changed.is_empty(),
        "nothing else differs, so no row is written"
    );
    assert_eq!(gone, [4, 5]);
    store(&mut a, &planned);
    assert_eq!(dates(&a), ["2026-11-02", "2026-11-09", "2026-11-16"]);
    assert!(a.task(TaskId::new(1).unwrap()).unwrap().done);

    let longer = weekly(Weekday::Mon, (2026, 12, 7));
    let planned = change(&a, 2, instance_form("Water the plants"), longer, 7_000).unwrap();
    let (changed, gone) = rows(&planned);
    assert!(gone.is_empty());
    assert_eq!(changed.iter().map(|r| r.id).collect::<Vec<_>>(), [6, 7, 8]);
    store(&mut a, &planned);
    assert_eq!(
        dates(&a),
        [
            "2026-11-02",
            "2026-11-09",
            "2026-11-16",
            "2026-11-23",
            "2026-11-30",
            "2026-12-07"
        ]
    );
    assert!(a.tasks().all(|t| t.series.map(|s| s.id.get()) == Some(1)));
}

#[test]
fn a_series_whose_instances_are_all_done_continues_the_day_after_the_last() {
    let mut a = Agenda::new();
    new_series(&mut a, weekly(Weekday::Mon, (2026, 11, 9)), 5_000);
    done(&mut a, 1, 5_100);
    done(&mut a, 2, 5_200);
    let longer = weekly(Weekday::Mon, (2026, 11, 23));
    let planned = change(&a, 2, instance_form("Water"), longer, 6_000).unwrap();
    store(&mut a, &planned);
    assert_eq!(
        tasks(&a),
        [
            (1, "2026-11-02".to_owned(), true),
            (2, "2026-11-09".to_owned(), true),
            (3, "2026-11-16".to_owned(), false),
            (4, "2026-11-23".to_owned(), false),
        ]
    );
}

#[test]
fn a_new_rule_moves_the_open_instances_and_keeps_a_time_and_the_other_fields() {
    let mut a = Agenda::new();
    new_series(&mut a, mondays(), 5_000);
    let every_three_days = SeriesRule {
        rule: Rule::Days(3),
        until: date(2026, 11, 11),
    };
    let new_form = TaskForm {
        priority: 5,
        due_time: Some("18:00".into()),
        ..instance_form("Water")
    };
    let planned = change(&a, 1, new_form, every_three_days, 6_000).unwrap();
    let (changed, gone) = rows(&planned);
    assert_eq!(gone, [5]);
    store(&mut a, &planned);
    assert_eq!(
        dates(&a),
        ["2026-11-02", "2026-11-05", "2026-11-08", "2026-11-11"]
    );
    assert!(changed.iter().all(|r| r.body.priority == 5));
    for task in a.tasks() {
        assert_eq!(
            task.body
                .due
                .and_then(|d| d.clock)
                .map(|c| c.to_string())
                .as_deref(),
            Some("18:00")
        );
        assert_eq!(task.series.unwrap().rule, Rule::Days(3));
    }
}

#[test]
fn a_change_that_changes_nothing_is_unchanged() {
    let mut a = Agenda::new();
    let first = form("Water the plants", "2026-11-02");
    let edit = Edit::NewSeries {
        form: first.clone(),
        series: mondays(),
    };
    let planned = plan_edit(&a, &edit, &env(5_000)).unwrap();
    store(&mut a, &planned);
    assert_eq!(
        change(&a, 3, first, mondays(), 6_000),
        Err(Rejected::Unchanged),
        "nothing is written, no stamp rises"
    );
}

#[test]
fn a_change_meets_a_stamp_it_did_not_see_a_missing_task_and_a_single_task() {
    let mut a = Agenda::new();
    new_series(&mut a, mondays(), 5_000);
    let stale = Edit::ChangeSeries {
        id: TaskId::new(2).unwrap(),
        seen: ts(1),
        form: instance_form("x"),
        series: mondays(),
    };
    assert_eq!(
        plan_edit(&a, &stale, &env(6_000)),
        Err(Rejected::ChangedSince),
        "a stale stamp is refused"
    );
    assert_eq!(
        change(&a, 99, instance_form("x"), mondays(), 6_000),
        Err(Rejected::Gone)
    );
    let single = plan_edit(&a, &Edit::NewTask(form("One", "2026-11-03")), &env(6_000)).unwrap();
    store(&mut a, &single);
    assert_eq!(
        change(&a, 6, instance_form("x"), mondays(), 6_001),
        Err(Rejected::Refused(Error::Missing)),
        "a single task is never made a series"
    );
    assert_eq!(
        change(&a, 2, instance_form(""), mondays(), 6_000),
        Err(Rejected::Invalid(Invalid::TitleEmpty))
    );
    let before = dates(&a).len();
    assert_eq!(before, 6, "nothing was written by the refusals");
}

#[test]
fn a_changed_series_of_a_memo_names_the_memos_whose_copy_changes() {
    let mut a = Agenda::new();
    new_series(&mut a, mondays(), 5_000);
    let memo = RecordingId::new(7).unwrap();
    for task in a.tasks_mut() {
        if task.id.get() <= 2 {
            task.source = Source::Memo(memo);
        }
    }
    let planned = change(&a, 1, instance_form("Water"), mondays(), 6_000).unwrap();
    assert_eq!(planned.memos, [memo], "once, however many instances");
}

#[test]
fn stamps_rise_strictly_even_on_a_clock_that_is_not_set_or_behind() {
    let mut a = Agenda::new();
    new_series(&mut a, mondays(), 5_000);
    let planned = change(&a, 1, instance_form("Water"), mondays(), 100).unwrap();
    let (changed, _) = rows(&planned);
    assert!(changed.iter().all(|r| r.changed == 5_001));
    assert_eq!(planned.at, ts(5_001));
}

#[test]
fn a_change_touches_only_its_own_series_and_never_another_series_or_a_single_task() {
    let mut a = Agenda::new();
    new_series(&mut a, mondays(), 5_000);
    new_series(&mut a, weekly(Weekday::Fri, (2026, 11, 20)), 5_001);
    let single = plan_edit(&a, &Edit::NewTask(form("One", "2026-11-03")), &env(5_002)).unwrap();
    store(&mut a, &single);
    let other = a
        .tasks()
        .find(|t| t.series.is_some_and(|s| s.id.get() == 2))
        .unwrap()
        .id;
    let before: Vec<_> = a
        .tasks()
        .filter(|t| t.series.map(|s| s.id.get()) != Some(1))
        .map(|t| (t.id, t.changed))
        .collect();
    let planned = change(&a, 1, instance_form("Water the herbs"), mondays(), 6_000).unwrap();
    let (changed, gone) = rows(&planned);
    assert!(gone.is_empty());
    assert_eq!(
        changed.iter().map(|r| r.id).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5]
    );
    assert!(changed
        .iter()
        .all(|r| r.series.as_ref().map(|s| s.id) == Some(1)));
    store(&mut a, &planned);
    let after: Vec<_> = a
        .tasks()
        .filter(|t| t.series.map(|s| s.id.get()) != Some(1))
        .map(|t| (t.id, t.changed))
        .collect();
    assert_eq!(
        after, before,
        "the other series and the single task are as they were"
    );
    assert!(a.task(other).is_some());
}

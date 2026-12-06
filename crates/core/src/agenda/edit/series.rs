// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A series made, changed or ended from the page, as one `series.set` record.
//!
//! Both plans are pure like the rest of `agenda::edit`: they read the agenda, check the form and the
//! caps (`P_REPEAT_MAX`, `P_REPEAT_HORIZON_YEARS`, again after the page's own check), and return the one
//! record that does it all. A power cut leaves the series as it was or as it is made whole.
//!
//! A **changed** series is applied to every instance that is not done and leaves the done ones as
//! they are. The rule starts at the first open instance (when none is open, the day after the last
//! done one); the open instances take its dates in order, so the ids of the first ones are kept;
//! instances that the new end leaves without a date go, and a later end adds new ones.

use super::{
    date_ok, first_stamp, planned, source_memo, task_body, task_form_ok, task_seen, Env, Planned,
    Rejected, TaskForm, R,
};
use crate::agenda::change::stamp_after;
use crate::agenda::journal::{rule_row, Op, SeriesRow, SourceRow, TaskRow};
use crate::agenda::model::{Agenda, Error, Kind, Task, TaskId};
use crate::agenda::series::{expand, SeriesRule};
use crate::date::CivilDate;
use crate::recording::RecordingId;
use crate::settings::Invalid;
use crate::time::UnixSecs;

/// The dates of the series from `first` to its end; none, or too many or too far, is refused.
/// An end before the first date would make nothing: it is no series.
fn dates_of(series: &SeriesRule, first: CivilDate) -> R<Vec<CivilDate>> {
    match expand(series.rule, first, series.until) {
        Ok(dates) if dates.is_empty() => Err(Invalid::EndInvalid.into()),
        Ok(dates) => Ok(dates),
        Err(cap) => Err(Rejected::Cap(cap)),
    }
}

/// The form for the instance on `date`: an instance is open until it is done.
fn on(form: &TaskForm, date: CivilDate) -> TaskForm {
    TaskForm {
        due_date: Some(date.to_string()),
        done: false,
        ..form.clone()
    }
}

/// The task's place in the order of its series: dated ones by date, then undated ones, then id.
fn order(task: &Task) -> (bool, Option<CivilDate>, TaskId) {
    let date = task.body.due.map(|due| due.date);
    (date.is_none(), date, task.id)
}

/// A new instance with the id `id`.
fn fresh(
    agenda: &Agenda,
    form: &TaskForm,
    title: &str,
    row: (u32, &SeriesRow),
    at: UnixSecs,
    env: &Env,
) -> TaskRow {
    TaskRow {
        id: row.0,
        body: task_body(agenda, form, title.to_owned(), None, env),
        done: false,
        done_at: None,
        series: Some(row.1.clone()),
        source: SourceRow::Page,
        created: at.get(),
        changed: at.get(),
        remote_id: String::new(),
        link: None,
    }
}

/// A new series from the form: its due date is the first instance.
pub(super) fn new_series(
    agenda: &Agenda,
    form: &TaskForm,
    series: &SeriesRule,
    env: &Env,
) -> R<Planned> {
    let title = task_form_ok(agenda, form)?;
    let first = date_ok(form.due_date.as_deref().ok_or(Invalid::DateInvalid)?)?;
    let dates = dates_of(series, first)?;
    if dates.len() > agenda.slots().tasks {
        return Err(Rejected::Refused(Error::Full(Kind::Task)));
    }
    let at = first_stamp(env);
    let next = agenda.next_ids();
    let row = SeriesRow {
        id: next.series,
        rule: rule_row(series.rule),
    };
    let tasks = (next.task..)
        .zip(&dates)
        .map(|(id, date)| fresh(agenda, &on(form, *date), &title, (id, &row), at, env))
        .collect();
    let op = Op::SeriesSet {
        tasks,
        delete: Vec::new(),
    };
    Ok(planned(op, at, Vec::new()))
}

/// The form's fields and the rule with its end for every open instance of the series of task `id`.
/// `seen` is the stamp of task `id`.
pub(super) fn change_series(
    agenda: &Agenda,
    id: TaskId,
    seen: UnixSecs,
    form: &TaskForm,
    series: &SeriesRule,
    env: &Env,
) -> R<Planned> {
    let task = task_seen(agenda, id, seen)?;
    let own = task.series.ok_or(Rejected::Refused(Error::Missing))?;
    let title = task_form_ok(agenda, form)?;
    let members = agenda
        .tasks()
        .filter(|t| t.series.is_some_and(|s| s.id == own.id));
    let (mut open, done): (Vec<&Task>, Vec<&Task>) = members.partition(|t| !t.done);
    crate::sorted::by_key(&mut open, |t| order(t));
    let from_done = || {
        let last = done.iter().filter_map(|t| t.body.due).map(|d| d.date).max();
        last.and_then(|date| date.add_days(1))
    };
    let first = open
        .iter()
        .find_map(|t| t.body.due.map(|due| due.date))
        .or_else(from_done)
        .ok_or(Invalid::DateInvalid)?;
    let dates = dates_of(series, first)?;
    let added = dates.len().saturating_sub(open.len());
    if added > agenda.slots().tasks {
        return Err(Rejected::Refused(Error::Full(Kind::Task)));
    }
    let row = SeriesRow {
        id: own.id.get(),
        rule: rule_row(series.rule),
    };
    let next = agenda.next_ids().task;
    let mut at = UnixSecs::new(0);
    let mut memos: Vec<RecordingId> = Vec::new();
    let mut rows = Vec::new();
    let mut kept = open.iter();
    for (date, task) in dates.iter().zip(kept.by_ref()) {
        let instance = on(form, *date);
        let mut changed = TaskRow::of(agenda, task);
        changed.body = task_body(agenda, &instance, title.clone(), Some(task), env);
        changed.series = Some(row.clone());
        if changed != TaskRow::of(agenda, task) {
            let stamp = stamp_after(task.changed, env.now);
            changed.changed = stamp.get();
            at = at.max(stamp);
            memos.extend(source_memo(task.source));
            rows.push(changed);
        }
    }
    let delete: Vec<u32> = kept
        .map(|task| {
            at = at.max(stamp_after(task.changed, env.now));
            memos.extend(source_memo(task.source));
            task.id.get()
        })
        .collect();
    let created = first_stamp(env);
    for (id, date) in (next..).zip(dates.iter().skip(open.len())) {
        let instance = on(form, *date);
        rows.push(fresh(agenda, &instance, &title, (id, &row), created, env));
        at = at.max(created);
    }
    if rows.is_empty() && delete.is_empty() {
        return Err(Rejected::Unchanged);
    }
    memos.sort_unstable();
    memos.dedup();
    Ok(planned(
        Op::SeriesSet {
            tasks: rows,
            delete,
        },
        at,
        memos,
    ))
}

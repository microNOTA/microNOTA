// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tasks on the page, built from the agenda: one page
//! of the list in the device's groups and order, a task with the values of its form, and what
//! the form's selects offer.

use nota_core::agenda::days::{first_day, FIRST_DAY};
use nota_core::agenda::edit::TaskForm;
use nota_core::agenda::journal::BodyRow;
use nota_core::agenda::model::{ReminderState, Source, Task, TaskId};
use nota_core::agenda::screens::{due_of, place_open, placed_label};
use nota_core::agenda::series::Rule;
use nota_core::date::CivilDate;
use nota_core::params::P_TASKS_DONE_DAYS;
use nota_core::time::UnixSecs;

use super::{same_name, Read};
use crate::backend::{
    Choice, DoneFilter, SeriesInfo, TaskChoices, TaskDetail, TaskFilter, TaskGroup, TaskLine,
    TaskPage, TaskSource,
};

const DAY: i64 = 86_400;

/// The group and the sort key of a task, `None` for one the list leaves out (a done task older
/// than `P_TASKS_DONE_DAYS` under the device's own list). An open task is placed by the device's
/// own rule (`screens::place_open`): a reminder gives a task without a due date its day.
fn classify(
    r: &Read,
    today: Option<CivilDate>,
    task: &Task,
    done: DoneFilter,
) -> Option<(TaskGroup, (i64, i64))> {
    if task.done {
        if done == DoneFilter::Open {
            return None;
        }
        let at = task.done_at.map_or(i64::MIN, UnixSecs::get);
        let recent = match (r.now, task.done_at) {
            (Some(now), Some(at)) => now.get() - at.get() <= i64::from(P_TASKS_DONE_DAYS) * DAY,
            (None, _) => true,
            (Some(_), None) => false,
        };
        return (done == DoneFilter::Done || recent)
            .then_some((TaskGroup::Done, (at.saturating_neg(), 0)));
    }
    if done == DoneFilter::Done {
        return None;
    }
    let first = first_day(r.agenda, task, today.unwrap_or(FIRST_DAY));
    let (group, key, _) = place_open(due_of(task), first, today);
    Some((group, key))
}

/// Whether the task is in the project and carries the tag the filter names.
pub(super) fn in_scope(r: &Read, task: &Task, filter: &TaskFilter) -> bool {
    let project = filter
        .project
        .as_ref()
        .is_none_or(|wanted| same_name(wanted, &r.project_title(task.body.project)));
    project
        && filter.tag.as_ref().is_none_or(|wanted| {
            r.agenda
                .ids(task.body.tags)
                .any(|tag| same_name(wanted, &r.tag_title(tag)))
        })
}

fn has_reminder(r: &Read, task: &Task, wanted: impl Fn(ReminderState) -> bool) -> bool {
    r.agenda
        .reminders(task.body.reminders)
        .iter()
        .any(|reminder| wanted(reminder.state))
}

fn line(r: &Read, today: Option<CivilDate>, task: &Task, group: TaskGroup) -> TaskLine {
    let a = r.agenda;
    TaskLine {
        id: task.id,
        title: a.text(task.body.title).to_string(),
        done: task.done,
        group,
        due: placed_label(
            due_of(task),
            first_day(a, task, today.unwrap_or(FIRST_DAY)),
            today,
        ),
        priority: task.body.priority,
        bell: !task.done
            && has_reminder(r, task, |s| {
                matches!(s, ReminderState::Pending | ReminderState::Snoozed(_))
            }),
        missed: has_reminder(r, task, |s| s == ReminderState::Missed),
        project: r.project_title(task.body.project),
        tags: a.ids(task.body.tags).map(|t| r.tag_title(t)).collect(),
        series: task.series.is_some(),
        changed: task.changed,
    }
}

/// `count` rows of the list from `offset` in the order of the device's groups:
/// Today, Upcoming, No date, Overdue, Done each by its key and then by id.
///
/// One pass over the tasks, today read once (it is a zone conversion) and only the rows of the
/// page ordered: the agenda at `P_CAPACITY` has 2 000 tasks.
pub fn page(r: &Read, filter: &TaskFilter, offset: usize, count: usize) -> TaskPage {
    let today = r.today();
    let mut open = 0_usize;
    let mut order: Vec<(TaskGroup, (i64, i64), TaskId)> = Vec::new();
    for task in r.agenda.tasks().filter(|task| in_scope(r, task, filter)) {
        open += usize::from(!task.done);
        if let Some((group, key)) = classify(r, today, task, filter.done) {
            order.push((group, key, task.id));
        }
    }
    let total = order.len();
    let end = offset.saturating_add(count).min(total);
    if end < total {
        order.select_nth_unstable(end);
    }
    order[..end].sort_unstable();
    let rows = order[..end]
        .iter()
        .skip(offset)
        .filter_map(|&(group, _, id)| Some(line(r, today, r.agenda.task(id)?, group)))
        .collect();
    TaskPage {
        total,
        offset,
        open: u32::try_from(open).unwrap_or(u32::MAX),
        rows,
    }
}

fn form_of(r: &Read, task: &Task) -> TaskForm {
    let body = BodyRow::of(r.agenda, &task.body);
    TaskForm {
        title: body.title,
        description: body.description,
        project: body.project_id,
        tags: body.labels,
        priority: body.priority,
        due_date: body.due_date,
        due_time: body.due_time,
        reminders: body.reminders,
        done: task.done,
    }
}

fn source_of(source: Source) -> TaskSource {
    match source {
        Source::Page => TaskSource::Page,
        Source::Memo(memo) => TaskSource::Memo(memo),
        Source::Deleted => TaskSource::Deleted,
    }
}

/// The order of a series' open instances: dated ones by date, undated last, then by id.
type OpenOrder = (bool, Option<CivilDate>, TaskId);

/// The instances of the task's series.
fn series_info(r: &Read, task: &Task) -> Option<SeriesInfo> {
    let series = task.series?;
    let mut last: Option<CivilDate> = None;
    let mut first_open: Option<CivilDate> = None;
    let (mut open, mut done) = (0, 0);
    let mut open_rule: Option<(OpenOrder, Rule)> = None;
    for member in r
        .agenda
        .tasks()
        .filter(|t| t.series.is_some_and(|s| s.id == series.id))
    {
        let due = member.body.due.map(|w| w.date);
        last = last.max(due);
        if member.done {
            done += 1;
        } else {
            open += 1;
            first_open = match (first_open, due) {
                (Some(first), Some(due)) => Some(first.min(due)),
                (first, due) => first.or(due),
            };
            let key = (due.is_none(), due, member.id);
            if open_rule.is_none_or(|(best, _)| key < best) {
                open_rule = member.series.map(|s| (key, s.rule));
            }
        }
    }
    Some(SeriesInfo {
        // The rule the next save applies: a done instance keeps the rule it was made under.
        rule: open_rule.map_or(series.rule, |(_, rule)| rule),
        first_open,
        last: last?,
        open,
        done,
    })
}

/// One task with the stamp its form carries back; `None` = not there.
pub fn detail(r: &Read, id: TaskId) -> Option<TaskDetail> {
    let task = r.agenda.task(id)?;
    Some(TaskDetail {
        id,
        form: form_of(r, task),
        done_at: task.done_at,
        changed: task.changed,
        source: source_of(task.source),
        series: series_info(r, task),
        reference: r.agenda.text(task.remote_id).to_string(),
    })
}

/// What the task form's selects offer: `Inbox` first, the other projects in the page's order,
/// archived ones marked, and the tags by name.
pub fn choices(r: &Read) -> TaskChoices {
    let projects = super::projects::ordered(r.agenda)
        .map(|p| Choice {
            id: p.id.get(),
            title: r.agenda.text(p.title).to_string(),
            archived: p.archived,
        })
        .collect();
    let mut tags: Vec<Choice> = r
        .agenda
        .tags()
        .map(|t| Choice {
            id: t.id.get(),
            title: r.agenda.text(t.name).to_string(),
            archived: false,
        })
        .collect();
    nota_core::sorted::by_cached_key(&mut tags, |choice| nota_core::normalise::key(&choice.title));
    TaskChoices { projects, tags }
}

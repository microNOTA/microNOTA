// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fake device's tasks: the list in the device's groups, one task, the
//! form's edits with the application's rules (`agenda::edit`'s checks, the stamp that must still
//! match), the projects and tags the form offers, and the series. A test puts tasks in with
//! [`FakeBackend::add_task`]; the rules are the application's (`app/edit.rs`), kept small.
//!
//! Setters: `add_task`, `add_project`, `add_tag`, `touch_task`, `set_tasks_full`; the groups and
//! series are the application's.

use std::collections::BTreeMap;

use nota_core::agenda::days::{first_day_of, visit_days, Why, FIRST_DAY};
use nota_core::agenda::edit::{plan_edit, Edit, Env, Rejected, TaskForm};
use nota_core::agenda::journal::{
    apply, rule_row, BodyRow, Op, OriginRow, ProjectRow, Record, ReminderSpecRow, ReminderStateRow,
    SeriesRow, SourceRow, Src, TagRow, TaskRow,
};
use nota_core::agenda::model::{Agenda, Error, NextIds, TaskId};
use nota_core::agenda::screens::{place_open, placed_label};
use nota_core::date::{local_date, CivilDate, Clock};
use nota_core::normalise;
use nota_core::params::{K_NAME_MAX, K_TEXT_MAX, P_TASKS_DONE_DAYS};
use nota_core::recording::RecordingId;
use nota_core::settings::{Invalid, ZoneName};
use nota_core::text::clip_words;
use nota_core::time::UnixSecs;
use nota_core::tz::UTC;

use super::{FakeBackend, State};
use crate::backend::{
    DoneFilter, DueTask, EditOutcome, IsoWeek, SeriesInfo, SeriesRule, TaskChoices, TaskDetail,
    TaskFilter, TaskGroup, TaskLine, TaskPage, TaskSource,
};

const DAY: i64 = 86_400;

fn record(op: Op) -> Record {
    Record {
        src: Some(Src::Page),
        cmd: None,
        seq: 1,
        at: 0,
        op,
    }
}

/// A form with a title and nothing else, in `Inbox`.
pub fn blank_task(title: &str) -> TaskForm {
    TaskForm {
        title: title.to_string(),
        description: String::new(),
        project: 1,
        tags: Vec::new(),
        priority: 0,
        due_date: None,
        due_time: None,
        reminders: Vec::new(),
        done: false,
    }
}

#[derive(Debug, Clone)]
pub(super) struct FakeTask {
    pub(super) form: TaskForm,
    done_at: Option<UnixSecs>,
    pub(super) changed: UnixSecs,
    source: TaskSource,
    series: Option<u32>,
    reference: String,
}

/// What a fake device knows of the tasks.
#[derive(Debug)]
pub(super) struct TaskFake {
    pub(super) tasks: BTreeMap<u32, FakeTask>,
    next: u32,
    next_series: u32,
    series: BTreeMap<u32, SeriesRule>,
    /// The agenda is full: every new task is refused as `EditOutcome::Full`.
    full: bool,
    /// Edits that reached the device, accepted or not.
    writes: u32,
}

impl Default for TaskFake {
    fn default() -> TaskFake {
        TaskFake {
            tasks: BTreeMap::new(),
            next: 1,
            next_series: 1,
            series: BTreeMap::new(),
            full: false,
            writes: 0,
        }
    }
}

fn due_of(form: &TaskForm) -> Option<CivilDate> {
    form.due_date.as_deref().and_then(CivilDate::parse)
}

/// The dates of the pending or snoozed `At` reminders of a form (the plain data of
/// `days::visit_days`: the fake holds no `Agenda` for its lists).
fn rings(form: &TaskForm) -> Vec<CivilDate> {
    form.reminders
        .iter()
        .filter_map(|reminder| match (&reminder.spec, &reminder.state) {
            (
                ReminderSpecRow::At(when),
                ReminderStateRow::Pending | ReminderStateRow::Snoozed(_),
            ) => CivilDate::parse(&when.date),
            _ => None,
        })
        .collect()
}

fn due_when(form: &TaskForm) -> Option<(CivilDate, Option<Clock>)> {
    let clock = form.due_time.as_deref().and_then(Clock::parse);
    Some((due_of(form)?, clock))
}

/// The task's first day from `today` by the one day rule (a done task has none).
fn first_of(form: &TaskForm, today: Option<CivilDate>) -> Option<(CivilDate, Why)> {
    (!form.done).then_some(())?;
    first_day_of(
        due_of(form),
        rings(form).into_iter(),
        today.unwrap_or(FIRST_DAY),
    )
}

impl State {
    fn today(&self) -> Option<CivilDate> {
        let rule = self.zone.map_or(UTC, ZoneName::rule);
        self.clock.and_then(|now| local_date(now, &rule))
    }

    /// The open tasks on each day of `week`, by date, time and number: the week page's DUE band
    /// (the device builds the same from its agenda, `backend::drag::due_of`).
    pub(super) fn due_in(&self, week: IsoWeek) -> [Vec<DueTask>; 7] {
        let mut days: [Vec<DueTask>; 7] = Default::default();
        let mut found: Vec<(i64, Option<Clock>, u32, usize, bool)> = Vec::new();
        let (Some(first), Some(last)) = (week.day(0), week.day(6)) else {
            return days;
        };
        for (&id, task) in &self.tasks.tasks {
            if task.form.done {
                continue;
            }
            let due = due_when(&task.form);
            visit_days(
                due.map(|(date, _)| date),
                rings(&task.form).into_iter(),
                first,
                last,
                |day, why| {
                    if let Some(index) = (0..7).find(|&index| week.day(index) == Some(day)) {
                        let clock = due
                            .filter(|_| why != Why::Reminder)
                            .and_then(|(_, clock)| clock);
                        found.push((day.days(), clock, id, index, why != Why::Due));
                    }
                },
            );
        }
        found.sort_unstable();
        for (_, _, id, index, bell) in found {
            let (Some(task), Some(task_id)) = (self.tasks.tasks.get(&id), TaskId::new(id)) else {
                continue;
            };
            days[index].push(DueTask {
                id: task_id,
                title: clip_words(&task.form.title, K_NAME_MAX),
                changed: task.changed,
                bell,
            });
        }
        days
    }

    /// `max(now, old + 1)`: a stamp rises strictly.
    pub(super) fn stamp(&self, old: Option<UnixSecs>) -> UnixSecs {
        let now = self.clock.map_or(0, UnixSecs::get);
        UnixSecs::new(old.map_or(now, |old| now.max(old.get() + 1)))
    }

    fn in_scope(&self, task: &FakeTask, filter: &TaskFilter) -> bool {
        let named = |wanted: &Option<String>, names: &[&str]| {
            wanted.as_ref().is_none_or(|wanted| {
                let wanted = normalise::key(wanted);
                names.iter().any(|name| normalise::key(name) == wanted)
            })
        };
        let project = self.projects.project_title(task.form.project);
        let tags: Vec<&str> = task
            .form
            .tags
            .iter()
            .map(|&tag| self.projects.tag_title(tag))
            .collect();
        named(&filter.project, &[project]) && named(&filter.tag, &tags)
    }

    /// The group and the sort key of a task, `None` for one the list leaves out (a done task older
    /// than `P_TASKS_DONE_DAYS` under the device's own list).
    fn classify(&self, task: &FakeTask, done: DoneFilter) -> Option<(TaskGroup, (i64, i64))> {
        if task.form.done {
            if done == DoneFilter::Open {
                return None;
            }
            let at = task.done_at.map_or(i64::MIN, UnixSecs::get);
            let recent = match (self.clock, task.done_at) {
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
        let today = self.today();
        let (group, key, _) = place_open(due_when(&task.form), first_of(&task.form, today), today);
        Some((group, key))
    }

    fn line(&self, id: u32, task: &FakeTask, group: TaskGroup) -> Option<TaskLine> {
        let reminders = &task.form.reminders;
        let has = |wanted: fn(&ReminderStateRow) -> bool| {
            reminders.iter().any(|reminder| wanted(&reminder.state))
        };
        Some(TaskLine {
            id: TaskId::new(id)?,
            title: task.form.title.clone(),
            done: task.form.done,
            group,
            due: placed_label(
                due_when(&task.form),
                first_of(&task.form, self.today()),
                self.today(),
            ),
            priority: task.form.priority,
            bell: !task.form.done
                && has(|state| {
                    matches!(
                        state,
                        ReminderStateRow::Pending | ReminderStateRow::Snoozed(_)
                    )
                }),
            missed: has(|state| matches!(state, ReminderStateRow::Missed)),
            project: self.projects.project_title(task.form.project).to_string(),
            tags: task
                .form
                .tags
                .iter()
                .map(|&tag| self.projects.tag_title(tag).to_string())
                .collect(),
            series: task.series.is_some(),
            changed: task.changed,
        })
    }

    pub(super) fn tasks(&self, filter: &TaskFilter, offset: usize, count: usize) -> TaskPage {
        let scoped: Vec<(u32, &FakeTask)> = self
            .tasks
            .tasks
            .iter()
            .filter(|(_, task)| self.in_scope(task, filter))
            .map(|(&id, task)| (id, task))
            .collect();
        let open = scoped.iter().filter(|(_, task)| !task.form.done).count();
        let mut order: Vec<(TaskGroup, (i64, i64), u32)> = scoped
            .iter()
            .filter_map(|&(id, task)| {
                self.classify(task, filter.done)
                    .map(|(group, key)| (group, key, id))
            })
            .collect();
        order.sort_unstable();
        let rows = order
            .iter()
            .skip(offset)
            .take(count)
            .filter_map(|&(group, _, id)| self.line(id, self.tasks.tasks.get(&id)?, group))
            .collect();
        TaskPage {
            total: order.len(),
            offset,
            open: u32::try_from(open).unwrap_or(u32::MAX),
            rows,
        }
    }

    pub(super) fn task(&self, id: TaskId) -> Option<TaskDetail> {
        let task = self.tasks.tasks.get(&id.get())?;
        let series = task.series.and_then(|sid| self.series_info(sid));
        Some(TaskDetail {
            id,
            form: task.form.clone(),
            done_at: task.done_at,
            changed: task.changed,
            source: task.source,
            series,
            reference: task.reference.clone(),
        })
    }

    fn series_info(&self, sid: u32) -> Option<SeriesInfo> {
        let rule = self.tasks.series.get(&sid)?.rule;
        let members = self
            .tasks
            .tasks
            .values()
            .filter(|task| task.series == Some(sid));
        let mut last = None;
        let mut first_open: Option<CivilDate> = None;
        let (mut open, mut done) = (0, 0);
        for task in members {
            let due = due_of(&task.form);
            last = last.max(due);
            if task.form.done {
                done += 1;
            } else {
                open += 1;
                first_open = match (first_open, due) {
                    (Some(first), Some(due)) => Some(first.min(due)),
                    (first, due) => first.or(due),
                };
            }
        }
        Some(SeriesInfo {
            rule,
            first_open,
            last: last?,
            open,
            done,
        })
    }

    pub(super) fn task_choices(&self) -> TaskChoices {
        TaskChoices {
            projects: self.projects.projects_offered(),
            tags: self.projects.tags_offered(),
        }
    }

    // --- the application's checks of a form (`agenda::edit`) -------------------------------

    fn check(&self, form: &TaskForm) -> Result<(), Invalid> {
        let title = form.title.trim();
        if title.is_empty() {
            return Err(Invalid::TitleEmpty);
        }
        for text in [title, form.description.as_str()] {
            let chars = text.chars().count();
            if chars > K_TEXT_MAX {
                return Err(Invalid::TextLong {
                    chars,
                    max: K_TEXT_MAX,
                });
            }
        }
        if form.priority > 5 {
            return Err(Invalid::PriorityRange);
        }
        match (&form.due_date, &form.due_time) {
            (Some(date), time) => {
                CivilDate::parse(date).ok_or(Invalid::DateInvalid)?;
                if let Some(time) = time {
                    Clock::parse(time).ok_or(Invalid::TimeInvalid)?;
                }
            }
            (None, Some(_)) => return Err(Invalid::TimeWithoutDate),
            (None, None) => {}
        }
        for reminder in &form.reminders {
            if let ReminderSpecRow::At(when) = &reminder.spec {
                CivilDate::parse(&when.date).ok_or(Invalid::DateInvalid)?;
                let time = when.time.as_deref().ok_or(Invalid::TimeInvalid)?;
                Clock::parse(time).ok_or(Invalid::TimeInvalid)?;
            }
        }
        if !self.projects.knows_project(form.project) {
            return Err(Invalid::UnknownProject);
        }
        if form.tags.iter().any(|&tag| !self.projects.knows_tag(tag)) {
            return Err(Invalid::UnknownTag);
        }
        Ok(())
    }

    fn trimmed(mut form: TaskForm) -> TaskForm {
        form.title = form.title.trim().to_string();
        form
    }

    fn insert(&mut self, form: TaskForm, series: Option<u32>, source: TaskSource) -> u32 {
        let id = self.tasks.next;
        self.tasks.next += 1;
        let stamp = self.stamp(None);
        let done_at = form.done.then_some(stamp).filter(|_| self.clock.is_some());
        self.tasks.tasks.insert(
            id,
            FakeTask {
                form,
                done_at,
                changed: stamp,
                source,
                series,
                reference: String::new(),
            },
        );
        id
    }

    pub(super) fn edit(&mut self, edit: Edit) -> EditOutcome {
        if !matches!(
            edit,
            Edit::NewTask(_)
                | Edit::Task { .. }
                | Edit::TaskDone { .. }
                | Edit::TaskDelete { .. }
                | Edit::NewSeries { .. }
                | Edit::ChangeSeries { .. }
        ) {
            return self.edit_agenda(edit);
        }
        self.tasks.writes += 1;
        match edit {
            Edit::NewTask(form) => self.new_task(form),
            Edit::Task { id, seen, form } => self.set_task(id, seen, form),
            Edit::TaskDone { id, seen, done } => self.task_done(id, seen, done),
            Edit::TaskDelete { id, seen } => self.delete_task(id, seen),
            series @ (Edit::NewSeries { .. } | Edit::ChangeSeries { .. }) => {
                self.series_edit(series)
            }
            _ => EditOutcome::Failed,
        }
    }

    fn new_task(&mut self, form: TaskForm) -> EditOutcome {
        if let Err(reason) = self.check(&form) {
            return EditOutcome::Invalid(reason);
        }
        if self.tasks.full {
            return EditOutcome::Full;
        }
        self.insert(State::trimmed(form), None, TaskSource::Page);
        EditOutcome::Saved
    }

    /// The task at the stamp the request saw, or why not.
    fn seen(&self, id: TaskId, seen: UnixSecs) -> Result<(), EditOutcome> {
        match self.tasks.tasks.get(&id.get()) {
            None => Err(EditOutcome::Gone),
            Some(task) if task.changed != seen => Err(EditOutcome::ChangedSince),
            Some(_) => Ok(()),
        }
    }

    fn set_task(&mut self, id: TaskId, seen: UnixSecs, form: TaskForm) -> EditOutcome {
        if let Err(outcome) = self.seen(id, seen) {
            return outcome;
        }
        if let Err(reason) = self.check(&form) {
            return EditOutcome::Invalid(reason);
        }
        let form = State::trimmed(form);
        let stamp = self.stamp(Some(seen));
        let clock = self.clock;
        let Some(task) = self.tasks.tasks.get_mut(&id.get()) else {
            return EditOutcome::Gone;
        };
        if form.done != task.form.done {
            task.done_at = form.done.then_some(stamp).filter(|_| clock.is_some());
        }
        task.form = form;
        task.changed = stamp;
        EditOutcome::Saved
    }

    fn task_done(&mut self, id: TaskId, seen: UnixSecs, done: bool) -> EditOutcome {
        if let Err(outcome) = self.seen(id, seen) {
            return outcome;
        }
        let stamp = self.stamp(Some(seen));
        let clock = self.clock;
        let Some(task) = self.tasks.tasks.get_mut(&id.get()) else {
            return EditOutcome::Gone;
        };
        if task.form.done != done {
            task.form.done = done;
            task.done_at = done.then_some(stamp).filter(|_| clock.is_some());
            task.changed = stamp;
        }
        EditOutcome::Saved
    }

    fn delete_task(&mut self, id: TaskId, seen: UnixSecs) -> EditOutcome {
        if let Err(outcome) = self.seen(id, seen) {
            return outcome;
        }
        self.tasks.tasks.remove(&id.get());
        EditOutcome::Saved
    }

    // --- series ----------------------------------------------------------------------------

    pub(super) fn new_series(&mut self, form: TaskForm, series: SeriesRule) -> EditOutcome {
        self.tasks.writes += 1;
        self.series_edit(Edit::NewSeries { form, series })
    }

    pub(super) fn change_series(
        &mut self,
        id: TaskId,
        seen: UnixSecs,
        form: TaskForm,
        series: SeriesRule,
    ) -> EditOutcome {
        self.tasks.writes += 1;
        self.series_edit(Edit::ChangeSeries {
            id,
            seen,
            form,
            series,
        })
    }

    /// A series edit is planned by the application's own planner on a copy of the agenda that
    /// holds the fake's tasks, and the record's rows are put back: the fake cannot
    /// word the rules differently from the device.
    fn series_edit(&mut self, edit: Edit) -> EditOutcome {
        if self.tasks.full && matches!(edit, Edit::NewSeries { .. }) {
            return EditOutcome::Full;
        }
        let Some(mut copy) = self.agenda_copy() else {
            return EditOutcome::Failed;
        };
        let (sid, series) = match &edit {
            Edit::ChangeSeries { id, series, .. } => (
                self.tasks.tasks.get(&id.get()).and_then(|t| t.series),
                *series,
            ),
            Edit::NewSeries { series, .. } => (Some(copy.next_ids().series), *series),
            _ => return EditOutcome::Failed,
        };
        let env = Env {
            now: self.clock,
            zone: self.zone.map_or("UTC", ZoneName::as_str),
        };
        let planned = match plan_edit(&copy, &edit, &env) {
            Ok(planned) => planned,
            Err(Rejected::Invalid(reason)) => return EditOutcome::Invalid(reason),
            Err(Rejected::Gone) => return EditOutcome::Gone,
            Err(Rejected::ChangedSince) => return EditOutcome::ChangedSince,
            Err(Rejected::Unchanged) => return EditOutcome::Saved,
            Err(Rejected::Refused(Error::Full(_))) => return EditOutcome::Full,
            Err(Rejected::NotOffered | Rejected::Refused(_) | Rejected::Cap(_)) => {
                return EditOutcome::Failed
            }
        };
        let record = Record {
            src: Some(Src::Page),
            cmd: None,
            seq: 1,
            at: planned.at.get(),
            op: planned.op,
        };
        if apply(&mut copy, &record).is_err() {
            return EditOutcome::Failed;
        }
        let Op::SeriesSet { tasks, delete } = record.op else {
            return EditOutcome::Failed;
        };
        for id in delete {
            self.tasks.tasks.remove(&id);
        }
        for row in tasks {
            self.put_row(&row);
        }
        if let Some(sid) = sid {
            self.tasks.series.insert(sid, series);
            self.tasks.next_series = self.tasks.next_series.max(sid + 1);
        }
        EditOutcome::Saved
    }

    /// The fake's tasks, projects and tags as an agenda the planners can read.
    fn agenda_copy(&self) -> Option<Agenda> {
        let mut copy = Agenda::new();
        let projects = self.projects.projects_offered().into_iter();
        for (order, choice) in (1..).zip(projects.filter(|p| p.id != 1)) {
            let project = ProjectRow {
                id: choice.id,
                title: choice.title,
                description: String::new(),
                aliases: Vec::new(),
                parent: None,
                archived: choice.archived,
                order,
                changed: 0,
                link: None,
            };
            apply(&mut copy, &record(Op::ProjectSet { project })).ok()?;
        }
        for choice in self.projects.tags_offered() {
            let tag = TagRow {
                id: choice.id,
                title: choice.title,
                changed: 0,
            };
            apply(&mut copy, &record(Op::TagSet { tag })).ok()?;
        }
        for (&id, task) in &self.tasks.tasks {
            let task = self.row_of(id, task);
            apply(&mut copy, &record(Op::TaskSet { task })).ok()?;
        }
        copy.set_next_ids(NextIds {
            task: self.tasks.next,
            series: self.tasks.next_series,
            ..NextIds::default()
        });
        Some(copy)
    }

    fn row_of(&self, id: u32, task: &FakeTask) -> TaskRow {
        let form = &task.form;
        let zone = self.zone.map_or("UTC", ZoneName::as_str);
        TaskRow {
            id,
            body: BodyRow {
                title: form.title.clone(),
                description: form.description.clone(),
                project_id: form.project,
                labels: form.tags.clone(),
                priority: form.priority,
                due_date: form.due_date.clone(),
                due_time: form.due_time.clone(),
                zone: form.due_date.as_ref().map(|_| zone.to_owned()),
                date_phrase: String::new(),
                date_origin: OriginRow::Explicit,
                reminders: form.reminders.clone(),
            },
            done: form.done,
            done_at: task.done_at.map(UnixSecs::get),
            series: task.series.and_then(|sid| {
                let series = self.tasks.series.get(&sid)?;
                Some(SeriesRow {
                    id: sid,
                    rule: rule_row(series.rule),
                })
            }),
            source: match task.source {
                TaskSource::Page => SourceRow::Page,
                TaskSource::Memo(memo) => SourceRow::Memo(memo.number()),
                TaskSource::Deleted => SourceRow::Deleted,
            },
            created: task.changed.get(),
            changed: task.changed.get(),
            remote_id: String::new(),
            link: None,
        }
    }

    /// A row of a series record put into the fake's tasks.
    fn put_row(&mut self, row: &TaskRow) {
        let body = &row.body;
        let form = TaskForm {
            title: body.title.clone(),
            description: body.description.clone(),
            project: body.project_id,
            tags: body.labels.clone(),
            priority: body.priority,
            due_date: body.due_date.clone(),
            due_time: body.due_time.clone(),
            reminders: body.reminders.clone(),
            done: row.done,
        };
        let source = match row.source {
            SourceRow::Page => TaskSource::Page,
            SourceRow::Memo(memo) => {
                RecordingId::new(memo).map_or(TaskSource::Deleted, TaskSource::Memo)
            }
            SourceRow::Deleted => TaskSource::Deleted,
        };
        let series = row.series.as_ref().map(|s| s.id);
        self.tasks.next = self.tasks.next.max(row.id + 1);
        self.tasks.tasks.insert(
            row.id,
            FakeTask {
                form,
                done_at: row.done_at.map(UnixSecs::new),
                changed: UnixSecs::new(row.changed),
                source,
                series,
                reference: row.remote_id.clone(),
            },
        );
    }
}

impl FakeBackend {
    /// A task made on the page; the form is taken as it is (a test puts in what the application
    /// would have refused too).
    pub fn add_task(&self, form: TaskForm) -> TaskId {
        self.add_task_from(form, TaskSource::Page)
    }

    pub fn add_task_from(&self, form: TaskForm, source: TaskSource) -> TaskId {
        let id = self.state().insert(form, None, source);
        TaskId::new(id).unwrap_or_else(|| unreachable!("ids start at 1"))
    }

    /// Marks a task done at `at` (or open), whatever the stamp.
    pub fn set_task_done(&self, id: TaskId, done: bool, at: Option<UnixSecs>) {
        if let Some(task) = self.state().tasks.tasks.get_mut(&id.get()) {
            task.form.done = done;
            task.done_at = at.filter(|_| done);
        }
    }

    /// The task carries n8n's external reference `reference`.
    pub fn set_task_reference(&self, id: TaskId, reference: &str) {
        if let Some(task) = self.state().tasks.tasks.get_mut(&id.get()) {
            task.reference = reference.to_owned();
        }
    }

    /// The task changes behind the page's back (a voice change, the device): its stamp rises.
    pub fn touch_task(&self, id: TaskId) {
        let mut state = self.state();
        let stamp = state.stamp(state.tasks.tasks.get(&id.get()).map(|task| task.changed));
        if let Some(task) = state.tasks.tasks.get_mut(&id.get()) {
            task.changed = stamp;
        }
    }

    pub fn task_form(&self, id: TaskId) -> Option<TaskForm> {
        self.state()
            .tasks
            .tasks
            .get(&id.get())
            .map(|task| task.form.clone())
    }

    pub fn task_stamp(&self, id: TaskId) -> Option<UnixSecs> {
        self.state()
            .tasks
            .tasks
            .get(&id.get())
            .map(|task| task.changed)
    }

    pub fn task_ids(&self) -> Vec<TaskId> {
        self.state()
            .tasks
            .tasks
            .keys()
            .filter_map(|&id| TaskId::new(id))
            .collect()
    }

    /// The agenda is full: a new task is refused with `Full`.
    pub fn set_tasks_full(&self, full: bool) {
        self.state().tasks.full = full;
    }

    /// How many task edits reached the device, accepted or not.
    pub fn task_writes(&self) -> u32 {
        self.state().tasks.writes
    }
}

#[cfg(test)]
mod tests {
    use nota_core::time::LocalTime;
    use nota_core::tz::unix_from_civil;

    use super::*;
    use crate::backend::WebBackend;

    fn fake() -> FakeBackend {
        let fake = FakeBackend::new(0);
        // Thursday 22 October 2026, 10:00 UTC: the same day in Berlin.
        let local = LocalTime::new(2026, 10, 22, 10, 0, 0).expect("time");
        fake.set_clock_state(Some(unix_from_civil(&local)));
        fake
    }

    fn dated(title: &str, date: &str) -> TaskForm {
        TaskForm {
            due_date: Some(date.to_string()),
            ..blank_task(title)
        }
    }

    fn id(n: u32) -> TaskId {
        TaskId::new(n).expect("id")
    }

    #[test]
    fn the_list_has_the_devices_groups_in_order() {
        let fake = fake();
        fake.add_task(blank_task("no date"));
        fake.add_task(dated("later", "2026-10-30"));
        fake.add_task(dated("today", "2026-10-22"));
        fake.add_task(dated("late", "2026-10-20"));
        let done = fake.add_task(blank_task("done now"));
        fake.set_task_done(done, true, fake.now());
        let old = fake.add_task(blank_task("done long ago"));
        fake.set_task_done(old, true, Some(UnixSecs::new(1_000)));
        let page = fake.tasks(&TaskFilter::default(), 0, 50);
        let titles: Vec<(&str, TaskGroup)> = page
            .rows
            .iter()
            .map(|row| (row.title.as_str(), row.group))
            .collect();
        assert_eq!(
            titles,
            [
                ("today", TaskGroup::Today),
                ("later", TaskGroup::Upcoming),
                ("no date", TaskGroup::NoDate),
                ("late", TaskGroup::Overdue),
                ("done now", TaskGroup::Done),
            ]
        );
        assert_eq!((page.total, page.open), (5, 4));
        let done = TaskFilter {
            done: DoneFilter::Done,
            ..TaskFilter::default()
        };
        assert_eq!(fake.tasks(&done, 0, 50).total, 2);
    }

    #[test]
    fn the_filters_match_by_the_normalised_name() {
        let fake = fake();
        fake.add_project(2, "Küche", false);
        fake.add_tag(1, "Home Stuff");
        fake.add_task(TaskForm {
            project: 2,
            tags: vec![1],
            ..blank_task("a")
        });
        fake.add_task(blank_task("b"));
        let by = |project: Option<&str>, tag: Option<&str>| TaskFilter {
            project: project.map(str::to_string),
            tag: tag.map(str::to_string),
            ..TaskFilter::default()
        };
        assert_eq!(fake.tasks(&by(Some("kuche"), None), 0, 50).total, 1);
        assert_eq!(fake.tasks(&by(None, Some("home-stuff")), 0, 50).total, 1);
        assert_eq!(
            fake.tasks(&by(Some("inbox"), Some("home stuff")), 0, 50)
                .total,
            0
        );
    }

    #[test]
    fn a_stale_stamp_changes_nothing() {
        let fake = fake();
        let task = fake.add_task(blank_task("a"));
        let seen = fake.task_stamp(task).expect("stamp");
        fake.touch_task(task);
        let outcome = fake.edit(Edit::Task {
            id: task,
            seen,
            form: blank_task("b"),
        });
        assert_eq!(outcome, EditOutcome::ChangedSince);
        assert_eq!(fake.task_form(task).expect("form").title, "a");
    }

    #[test]
    fn the_applications_checks_refuse_a_bad_form() {
        let fake = fake();
        let cases = [
            (blank_task("  "), Invalid::TitleEmpty),
            (dated("x", "2026-02-30"), Invalid::DateInvalid),
            (
                TaskForm {
                    due_time: Some("10:00".to_string()),
                    ..blank_task("x")
                },
                Invalid::TimeWithoutDate,
            ),
            (
                TaskForm {
                    priority: 6,
                    ..blank_task("x")
                },
                Invalid::PriorityRange,
            ),
            (
                TaskForm {
                    project: 9,
                    ..blank_task("x")
                },
                Invalid::UnknownProject,
            ),
            (
                TaskForm {
                    tags: vec![9],
                    ..blank_task("x")
                },
                Invalid::UnknownTag,
            ),
        ];
        for (form, reason) in cases {
            assert_eq!(
                fake.edit(Edit::NewTask(form)),
                EditOutcome::Invalid(reason),
                "{reason:?}"
            );
        }
        assert!(fake.task_ids().is_empty());
    }

    #[test]
    fn a_series_is_made_changed_and_ended_for_its_open_instances() {
        use nota_core::agenda::series::Rule;
        let fake = fake();
        let weekly = SeriesRule {
            rule: Rule::Days(7),
            until: CivilDate::new(2026, 11, 12).expect("date"),
        };
        assert_eq!(
            fake.new_series(dated("water", "2026-10-22"), weekly),
            EditOutcome::Saved
        );
        let first = fake.task_ids()[0];
        assert_eq!(fake.task_ids().len(), 4);
        let info = fake.task(first).expect("task").series.expect("series");
        assert_eq!((info.open, info.done), (4, 0));
        fake.set_task_done(first, true, fake.now());
        let seen = fake.task_stamp(id(2)).expect("stamp");
        let ended = SeriesRule {
            until: CivilDate::new(2026, 11, 5).expect("date"),
            ..weekly
        };
        let outcome = fake.change_series(id(2), seen, blank_task("water the plants"), ended);
        assert_eq!(outcome, EditOutcome::Saved);
        let titles: Vec<String> = fake
            .task_ids()
            .into_iter()
            .filter_map(|task| fake.task_form(task))
            .map(|form| form.title)
            .collect();
        assert_eq!(titles, ["water", "water the plants", "water the plants"]);
        assert!(fake.task(first).expect("task").form.done);
    }

    #[test]
    fn the_applications_planner_judges_a_series_the_fake_holds() {
        use nota_core::agenda::series::Rule;
        let fake = fake();
        let daily = SeriesRule {
            rule: Rule::Days(1),
            until: CivilDate::new(2027, 3, 1).expect("date"),
        };
        assert_eq!(
            fake.new_series(dated("water", "2026-10-22"), daily),
            EditOutcome::Failed,
            "past P_REPEAT_MAX the application refuses, whatever the page checked"
        );
        assert!(fake.task_ids().is_empty());
        let early = SeriesRule {
            rule: Rule::Days(7),
            until: CivilDate::new(2026, 10, 1).expect("date"),
        };
        assert_eq!(
            fake.new_series(dated("water", "2026-10-22"), early),
            EditOutcome::Invalid(Invalid::EndInvalid)
        );
        let weekly = SeriesRule {
            rule: Rule::Days(7),
            until: CivilDate::new(2026, 11, 5).expect("date"),
        };
        assert_eq!(
            fake.new_series(dated("water", "2026-10-22"), weekly),
            EditOutcome::Saved
        );
        let stale = fake.change_series(id(2), UnixSecs::new(1), blank_task("x"), weekly);
        assert_eq!(stale, EditOutcome::ChangedSince);
        let single = fake.add_task(blank_task("alone"));
        let seen = fake.task_stamp(single).expect("stamp");
        let refused = fake.change_series(single, seen, blank_task("x"), weekly);
        assert_eq!(refused, EditOutcome::Failed, "a single task has no series");
        assert_eq!(fake.task_ids().len(), 4);
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tasks' routes: `GET /tasks` (the list, `?project=`, `?tag=`, `?show=open|done`, `?page=`),
//! `/tasks/new`, `/t/{id}` (the form: `POST` saves), `POST /t/{id}/done` and `/t/{id}/delete` (a
//! confirmation, then `POST`). Every `POST` passes the cross-site rule first and carries the
//! `changed` stamp the form showed, except a new task: the device refuses a save whose stamp is not
//! the task's own (`Changed since`) and the page then shows the current values, never overwriting.
//! The fields are checked by the application (`agenda::edit`: the rules for lengths, dates that
//! exist, a priority in range); the page parses only what it must (numbers, the series and its
//! caps) and shows a refused form again as it was typed.

use nota_core::agenda::edit::{Edit, TaskForm};
use nota_core::agenda::journal::{ReminderRow, ReminderSpecRow, ReminderStateRow, WhenRow};
use nota_core::agenda::model::TaskId;
use nota_core::agenda::series::{expand, Rule, WeekdaySet};
use nota_core::date::CivilDate;
use nota_core::params::K_WEB_ROWS;
use nota_core::settings::{Invalid, ZoneName};
use nota_core::time::{UnixSecs, Weekday};

use super::super::settings::changing_form;
use super::super::{
    filter_of, not_allowed, notice_of, page, page_number, readouts, rejected, see_other, GET,
    GET_POST, POST,
};
use crate::backend::{DoneFilter, EditOutcome, SeriesRule, TaskDetail, TaskFilter, WebBackend};
use crate::guard::parse_number;
use crate::http::{Form, Method, Reject, Request, Response, StatusCode};
use crate::pages::card;
use crate::pages::tasks::{
    self as tasks_page, Banner, FormView, ListView, Paging, ReminderValue, RepeatKind, RepeatValue,
    Values,
};
use crate::pages::{problem, strings, Notice};

/// Digits of a stamp: seconds since 1970 fit twelve.
const STAMP_DIGITS: usize = 12;
/// The longest `back` link a form carries.
const BACK_MAX: usize = 400;
/// The most an interval of days or weeks may be.
const EVERY_MAX: u16 = 999;

/// `None` for a path that is not the tasks'.
pub(super) fn respond(request: &Request<'_>, backend: &dyn WebBackend) -> Option<Response> {
    let reads = matches!(request.method(), Method::Get | Method::Head);
    let posts = request.method() == Method::Post;
    let answer = match request.path() {
        "/tasks" if reads => list(request, backend),
        "/tasks" => not_allowed(GET),
        "/tasks/new" if reads => new_form(request, backend),
        "/tasks/new" if posts => create(request, backend),
        "/tasks/new" => not_allowed(GET_POST),
        path => {
            let (id, action) = task_target(path)?;
            match action {
                Action::Form if reads => show(request, backend, id),
                Action::Form if posts => save(request, backend, id),
                Action::Form => not_allowed(GET_POST),
                Action::Done if posts => toggle(request, backend, id),
                Action::Done => not_allowed(POST),
                Action::Delete if reads => confirm_delete(backend, id),
                Action::Delete if posts => delete(request, backend, id),
                Action::Delete => not_allowed(GET_POST),
            }
        }
    };
    Some(answer)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Form,
    Done,
    Delete,
}

/// `/t/{id}`, `/t/{id}/done` and `/t/{id}/delete`; anything else is not ours.
fn task_target(path: &str) -> Option<(TaskId, Action)> {
    let rest = path.strip_prefix("/t/")?;
    let (number, tail) = match rest.split_once('/') {
        Some((number, tail)) => (number, Some(tail)),
        None => (rest, None),
    };
    let id = TaskId::new(parse_number(number)?)?;
    let action = match tail {
        None => Action::Form,
        Some("done") => Action::Done,
        Some("delete") => Action::Delete,
        Some(_) => return None,
    };
    Some((id, action))
}

fn not_found() -> Response {
    page(StatusCode::NOT_FOUND, problem(strings::TASK_NOT_FOUND))
}

fn task_location(id: TaskId, notice: Notice) -> String {
    format!("/t/{}?msg={}", id.get(), notice.code())
}

fn list_location(notice: Notice) -> String {
    format!("/tasks?msg={}", notice.code())
}

// --- the list ---------------------------------------------------------------------------------

fn pages_of(total: usize) -> usize {
    total.div_ceil(K_WEB_ROWS).max(1)
}

fn rows_offset(page: usize) -> usize {
    page.saturating_sub(1).saturating_mul(K_WEB_ROWS)
}

/// `show=open` or `show=done`; absent or empty is the device's list.
fn done_of(value: Option<&str>) -> Option<DoneFilter> {
    match value {
        None | Some("") => Some(DoneFilter::Listed),
        Some(strings::Q_OPEN) => Some(DoneFilter::Open),
        Some(strings::Q_DONE) => Some(DoneFilter::Done),
        Some(_) => None,
    }
}

/// `edit=<id>` of the list's query: `None` without it, 400 when it is not a task number.
fn card_id(request: &Request<'_>) -> Result<Option<TaskId>, Reject> {
    let Some(text) = request.query().get(strings::Q_EDIT) else {
        return Ok(None);
    };
    match parse_number(text).and_then(TaskId::new) {
        Some(id) => Ok(Some(id)),
        None => Err(Reject::BadRequest),
    }
}

/// `GET /tasks`: the list in the device's groups, `K_WEB_ROWS` to a page.
/// `?edit=<id>` opens the task's card over it.
fn list(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let Ok(wanted) = page_number(request.query().get("page")) else {
        return rejected(Reject::BadRequest);
    };
    let (Ok(names), Some(done)) = (
        filter_of(request),
        done_of(request.query().get(strings::Q_SHOW)),
    ) else {
        return rejected(Reject::BadRequest);
    };
    let Ok(asked) = card_id(request) else {
        return rejected(Reject::BadRequest);
    };
    let card = asked.map(|id| backend.task(id));
    let filter = TaskFilter {
        project: names.project,
        tag: names.tag,
        done,
    };
    let mut shown = backend.tasks(&filter, rows_offset(wanted), K_WEB_ROWS);
    let mut at = wanted;
    // A page past the end (a delete emptied the last one) shows the last page.
    if wanted > pages_of(shown.total) {
        at = pages_of(shown.total);
        shown = backend.tasks(&filter, rows_offset(at), K_WEB_ROWS);
    }
    let view = ListView {
        paging: Paging {
            page: at,
            pages: pages_of(shown.total),
        },
        page: &shown,
        filter: &filter,
        notice: notice_of(request).or(matches!(card, Some(None)).then_some(Notice::TaskGone)),
    };
    let html = tasks_page::list(&view, &readouts(backend));
    let html = match card.flatten() {
        Some(task) => {
            let close = strings::tasks_link(view.paging.page, &filter);
            card::over(html, &card_body(backend, &task), &close)
        }
        None => html,
    };
    page(StatusCode::OK, html)
}

/// The task's form with its values and stamp, as the card holds it.
fn card_body(backend: &dyn WebBackend, task: &TaskDetail) -> crate::html::Html {
    let choices = backend.task_choices();
    tasks_page::form_body(&FormView {
        task: Some(task),
        values: &Values::of_task(task),
        choices: &choices,
        banner: Banner::None,
        notice: None,
    })
}

// --- the form ---------------------------------------------------------------------------------

/// Shows the form with `status`: a new task when `task` is `None`.
fn render_form(
    backend: &dyn WebBackend,
    status: StatusCode,
    task: Option<&TaskDetail>,
    values: &Values,
    banner: Banner<'_>,
    notice: Option<Notice>,
) -> Response {
    let choices = backend.task_choices();
    let view = FormView {
        task,
        values,
        choices: &choices,
        banner,
        notice,
    };
    page(status, tasks_page::form(&view, &readouts(backend)))
}

fn new_form(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    render_form(
        backend,
        StatusCode::OK,
        None,
        &Values::blank(),
        Banner::None,
        notice_of(request),
    )
}

fn show(request: &Request<'_>, backend: &dyn WebBackend, id: TaskId) -> Response {
    let Some(task) = backend.task(id) else {
        return not_found();
    };
    render_form(
        backend,
        StatusCode::OK,
        Some(&task),
        &Values::of_task(&task),
        Banner::None,
        notice_of(request),
    )
}

/// The task's form after `Changed since`: its current values and its current stamp, with nothing
/// saved.
fn changed_since(backend: &dyn WebBackend, id: TaskId) -> Response {
    let Some(task) = backend.task(id) else {
        return see_other(list_location(Notice::TaskGone));
    };
    render_form(
        backend,
        StatusCode::OK,
        Some(&task),
        &Values::of_task(&task),
        Banner::ChangedSince,
        None,
    )
}

/// The form as it was typed, with why it was refused (400), or not taken (503).
fn refused(
    backend: &dyn WebBackend,
    id: Option<TaskId>,
    seen: Option<UnixSecs>,
    values: &Values,
    outcome: &str,
    status: StatusCode,
) -> Response {
    let current = id.and_then(|id| backend.task(id));
    let shown = current.map(|task| TaskDetail {
        changed: seen.unwrap_or(task.changed),
        ..task
    });
    render_form(
        backend,
        status,
        shown.as_ref(),
        values,
        Banner::Error(outcome),
        None,
    )
}

fn invalid_text(reason: Invalid) -> String {
    strings::not_saved(&reason)
}

// --- reading the form -------------------------------------------------------------------------

/// The values of every field named `name`, in the order sent.
fn all<'a>(form: &'a Form, name: &str) -> Vec<&'a str> {
    form.pairs()
        .filter(|(field, _)| *field == name)
        .map(|(_, value)| value)
        .collect()
}

fn field(form: &Form, name: &str) -> String {
    form.get(name).unwrap_or_default().to_string()
}

/// The form as typed. Empty reminder slots are dropped: the page offers a fresh one each time.
fn values_of(form: &Form) -> Values {
    let dates = all(form, strings::F_REMINDER_DATE);
    let times = all(form, strings::F_REMINDER_TIME);
    let befores = all(form, strings::F_REMINDER_BEFORE);
    let slots = dates.len().max(times.len()).max(befores.len());
    let slot =
        |list: &[&str], at: usize| list.get(at).copied().unwrap_or_default().trim().to_string();
    let reminders = (0..slots)
        .map(|at| ReminderValue {
            date: slot(&dates, at),
            time: slot(&times, at),
            before: slot(&befores, at),
        })
        .filter(|value| !value.is_empty())
        .collect();
    Values {
        title: field(form, strings::F_TITLE),
        description: field(form, strings::F_DESCRIPTION),
        due_date: field(form, strings::F_DUE_DATE).trim().to_string(),
        due_time: field(form, strings::F_DUE_TIME).trim().to_string(),
        priority: field(form, strings::F_PRIORITY).trim().to_string(),
        project: field(form, strings::F_PROJECT).trim().to_string(),
        tags: all(form, strings::F_TAG)
            .into_iter()
            .map(|tag| tag.trim().parse().unwrap_or(0))
            .collect(),
        done: form.get(strings::F_DONE) == Some("1"),
        reminders,
        repeat: RepeatValue {
            kind: RepeatKind::parse(form.get(strings::F_REPEAT).unwrap_or(strings::CODE_NONE))
                .unwrap_or_default(),
            every: field(form, strings::F_EVERY).trim().to_string(),
            weekdays: all(form, strings::F_WEEKDAY)
                .into_iter()
                .filter_map(|day| day.trim().parse().ok())
                .collect(),
            month_day: field(form, strings::F_MONTH_DAY).trim().to_string(),
            until: field(form, strings::F_UNTIL).trim().to_string(),
        },
    }
}

fn some(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

/// A reminder slot: minutes before the due time, or a date and a time. The dates and times
/// themselves are the application's to judge (an empty one is not a date that exists).
fn reminder_of(value: &ReminderValue, zone: &str) -> Result<ReminderRow, Invalid> {
    let spec = if value.before.is_empty() {
        ReminderSpecRow::At(WhenRow {
            date: value.date.clone(),
            time: some(&value.time),
            zone: zone.to_string(),
        })
    } else if value.date.is_empty() && value.time.is_empty() {
        let minutes = value.before.parse().map_err(|_| Invalid::TimeInvalid)?;
        ReminderSpecRow::Before(minutes)
    } else {
        return Err(Invalid::TimeInvalid);
    };
    Ok(ReminderRow {
        spec,
        state: ReminderStateRow::Pending,
        o: false,
    })
}

/// The form's fields for the application; a number that is not one is the matching reason.
fn task_form(values: &Values, zone: &str) -> Result<TaskForm, Invalid> {
    Ok(TaskForm {
        title: values.title.clone(),
        description: values.description.clone(),
        project: values
            .project
            .parse()
            .map_err(|_| Invalid::UnknownProject)?,
        tags: values.tags.clone(),
        priority: values
            .priority
            .parse()
            .map_err(|_| Invalid::PriorityRange)?,
        due_date: some(&values.due_date),
        due_time: some(&values.due_time),
        reminders: values
            .reminders
            .iter()
            .map(|value| reminder_of(value, zone))
            .collect::<Result<_, _>>()?,
        done: values.done,
    })
}

fn zone_of(backend: &dyn WebBackend) -> String {
    backend
        .settings()
        .zone
        .map_or("UTC", ZoneName::as_str)
        .to_string()
}

/// `changed=<stamp>`: 1 to twelve digits.
pub(super) fn stamp_of(text: Option<&str>) -> Option<UnixSecs> {
    let text = text?;
    (!text.is_empty() && text.len() <= STAMP_DIGITS && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok().map(UnixSecs::new))
        .flatten()
}

/// Where the toggle returns to: a list link the page itself wrote (`/tasks`, then nothing or a
/// query), never anything else.
fn back_of(form: &Form) -> String {
    let back = form.get(strings::F_BACK).unwrap_or_default();
    let ours = back
        .strip_prefix("/tasks")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('?'));
    if ours && back.len() <= BACK_MAX && back.bytes().all(|b| b.is_ascii_graphic()) {
        back.to_string()
    } else {
        "/tasks".to_string()
    }
}

fn with_notice(back: &str, notice: Notice) -> String {
    let join = if back.contains('?') { '&' } else { '?' };
    format!("{back}{join}msg={}", notice.code())
}

// --- the series -------------------------------------------------------------------------------

/// The rule and the end of the series fields, checked against the caps: `first` is
/// the first instance. `Ok(None)` = the task does not repeat.
fn series_of(repeat: &RepeatValue, first: Option<CivilDate>) -> Result<Option<SeriesRule>, String> {
    if repeat.kind == RepeatKind::None {
        return Ok(None);
    }
    let first = first.ok_or(strings::SERIES_NEEDS_DATE)?;
    if repeat.until.is_empty() {
        return Err(strings::SERIES_NEEDS_END.to_string());
    }
    let until = CivilDate::parse(&repeat.until).ok_or(strings::SERIES_END_INVALID)?;
    let rule = rule_of(repeat)?;
    match expand(rule, first, until) {
        Ok(dates) if dates.is_empty() => Err(strings::SERIES_END_BEFORE.to_string()),
        Ok(_) => Ok(Some(SeriesRule { rule, until })),
        Err(cap) => Err(strings::series_cap(cap.count, cap.too_many, cap.too_far)),
    }
}

fn rule_of(repeat: &RepeatValue) -> Result<Rule, String> {
    let every = || -> Result<u16, String> {
        let text = if repeat.every.is_empty() {
            "1"
        } else {
            &repeat.every
        };
        text.parse()
            .ok()
            .filter(|n| (1..=EVERY_MAX).contains(n))
            .ok_or_else(|| strings::SERIES_NUMBER.to_string())
    };
    match repeat.kind {
        RepeatKind::None | RepeatKind::Days => Ok(Rule::Days(every()?)),
        RepeatKind::Weeks => {
            let mut days = Vec::new();
            for &index in &repeat.weekdays {
                let day = Weekday::ALL
                    .get(usize::from(index))
                    .ok_or(strings::SERIES_WEEKDAY)?;
                days.push(*day);
            }
            Ok(Rule::Weeks {
                n: every()?,
                weekdays: WeekdaySet::of(&days),
            })
        }
        RepeatKind::Month => repeat
            .month_day
            .parse()
            .ok()
            .filter(|day| (1..=31).contains(day))
            .map(Rule::MonthDay)
            .ok_or_else(|| strings::SERIES_MONTH_DAY.to_string()),
    }
}

// --- the posts --------------------------------------------------------------------------------

/// `POST /tasks/new`: one task, or a series when the form repeats.
fn create(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let values = values_of(&form);
    let zone = zone_of(backend);
    let task = match task_form(&values, &zone) {
        Ok(task) => task,
        Err(reason) => return refused_new(backend, &values, &invalid_text(reason)),
    };
    let first = task.due_date.as_deref().and_then(CivilDate::parse);
    let series = match series_of(&values.repeat, first) {
        Ok(series) => series,
        Err(problem) => return refused_new(backend, &values, &problem),
    };
    let outcome = match series {
        Some(series) => backend.new_series(task, series),
        None => backend.edit(Edit::NewTask(task)),
    };
    match outcome {
        EditOutcome::Saved => see_other(list_location(Notice::TaskSaved)),
        EditOutcome::Invalid(reason) => refused_new(backend, &values, &invalid_text(reason)),
        EditOutcome::Full => agenda_full(backend, None, None, &values),
        EditOutcome::ChangedSince | EditOutcome::Gone | EditOutcome::Failed => {
            not_taken(backend, None, None, &values)
        }
    }
}

fn refused_new(backend: &dyn WebBackend, values: &Values, text: &str) -> Response {
    refused(backend, None, None, values, text, StatusCode::BAD_REQUEST)
}

/// The device took nothing: no card, a busy device, a full list (a bare failure).
fn not_taken(
    backend: &dyn WebBackend,
    id: Option<TaskId>,
    seen: Option<UnixSecs>,
    values: &Values,
) -> Response {
    refused(
        backend,
        id,
        seen,
        values,
        strings::NOT_TAKEN,
        StatusCode::SERVICE_UNAVAILABLE,
    )
}

/// The agenda is at `P_CAPACITY`: the new item is refused with the reason, the form as typed.
fn agenda_full(
    backend: &dyn WebBackend,
    id: Option<TaskId>,
    seen: Option<UnixSecs>,
    values: &Values,
) -> Response {
    refused(
        backend,
        id,
        seen,
        values,
        strings::AGENDA_FULL,
        StatusCode::SERVICE_UNAVAILABLE,
    )
}

/// `POST /t/{id}` (`changed` = the stamp the form showed): saves this task, or with
/// `scope=series` the rule, the end and the fields for every instance not done.
fn save(request: &Request<'_>, backend: &dyn WebBackend, id: TaskId) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let Some(seen) = stamp_of(form.get(strings::F_CHANGED)) else {
        return rejected(Reject::BadRequest);
    };
    let Some(current) = backend.task(id) else {
        return see_other(list_location(Notice::TaskGone));
    };
    let values = values_of(&form);
    let task = match task_form(&values, &zone_of(backend)) {
        Ok(task) => task,
        Err(reason) => return refused_task(backend, id, seen, &values, &invalid_text(reason)),
    };
    let outcome = if form.get(strings::F_SCOPE) == Some(strings::CODE_SERIES) {
        let Some(info) = current.series else {
            return rejected(Reject::BadRequest);
        };
        let series = match series_of(&values.repeat, info.first_open) {
            Ok(Some(series)) => series,
            Ok(None) => {
                let text = strings::SERIES_KEEP_RULE;
                return refused_task(backend, id, seen, &values, text);
            }
            Err(problem) => return refused_task(backend, id, seen, &values, &problem),
        };
        backend.change_series(id, seen, task, series)
    } else {
        backend.edit(Edit::Task {
            id,
            seen,
            form: task,
        })
    };
    match outcome {
        EditOutcome::Saved => see_other(task_location(id, Notice::TaskSaved)),
        EditOutcome::ChangedSince => changed_since(backend, id),
        EditOutcome::Gone => see_other(list_location(Notice::TaskGone)),
        EditOutcome::Invalid(reason) => {
            refused_task(backend, id, seen, &values, &invalid_text(reason))
        }
        EditOutcome::Failed => not_taken(backend, Some(id), Some(seen), &values),
        EditOutcome::Full => agenda_full(backend, Some(id), Some(seen), &values),
    }
}

fn refused_task(
    backend: &dyn WebBackend,
    id: TaskId,
    seen: UnixSecs,
    values: &Values,
    text: &str,
) -> Response {
    refused(
        backend,
        Some(id),
        Some(seen),
        values,
        text,
        StatusCode::BAD_REQUEST,
    )
}

/// `POST /t/{id}/done` (`done` = `1` or `0`): the list's toggle and the device's B long.
fn toggle(request: &Request<'_>, backend: &dyn WebBackend, id: TaskId) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let (Some(seen), done) = (
        stamp_of(form.get(strings::F_CHANGED)),
        form.get(strings::F_DONE),
    ) else {
        return rejected(Reject::BadRequest);
    };
    let done = match done {
        Some("1") => true,
        Some("0") => false,
        _ => return rejected(Reject::BadRequest),
    };
    let back = back_of(&form);
    match backend.edit(Edit::TaskDone { id, seen, done }) {
        EditOutcome::Saved => see_other(with_notice(
            &back,
            if done {
                Notice::TaskDone
            } else {
                Notice::TaskReopened
            },
        )),
        EditOutcome::ChangedSince => changed_since(backend, id),
        EditOutcome::Gone => see_other(with_notice(&back, Notice::TaskGone)),
        EditOutcome::Invalid(_) | EditOutcome::Failed | EditOutcome::Full => match backend.task(id)
        {
            Some(task) => not_taken(backend, Some(id), Some(seen), &Values::of_task(&task)),
            None => see_other(with_notice(&back, Notice::TaskGone)),
        },
    }
}

/// `GET /t/{id}/delete`: the confirmation. A task that is gone sends the list.
fn confirm_delete(backend: &dyn WebBackend, id: TaskId) -> Response {
    match backend.task(id) {
        Some(task) => page(
            StatusCode::OK,
            tasks_page::confirm_delete(&task, &readouts(backend)),
        ),
        None => see_other(list_location(Notice::TaskGone)),
    }
}

/// `POST /t/{id}/delete` (`changed` = the stamp the confirmation showed).
fn delete(request: &Request<'_>, backend: &dyn WebBackend, id: TaskId) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let Some(seen) = stamp_of(form.get(strings::F_CHANGED)) else {
        return rejected(Reject::BadRequest);
    };
    match backend.edit(Edit::TaskDelete { id, seen }) {
        EditOutcome::Saved => see_other(list_location(Notice::TaskDeleted)),
        EditOutcome::ChangedSince => changed_since(backend, id),
        EditOutcome::Gone => see_other(list_location(Notice::TaskGone)),
        EditOutcome::Invalid(_) | EditOutcome::Failed | EditOutcome::Full => match backend.task(id)
        {
            Some(task) => not_taken(backend, Some(id), Some(seen), &Values::of_task(&task)),
            None => see_other(list_location(Notice::TaskGone)),
        },
    }
}

#[cfg(test)]
mod tests;

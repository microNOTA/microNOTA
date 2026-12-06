// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The move endpoints of the week view: `POST /calendar/e/{id}/move` (`start`, `end` or `length`,
//! `seen`) and `POST /tasks/{id}/move` (`date`, `seen`). A move is an ordinary edit built from the
//! item as it is plus the new values (`Edit::Event`, `Edit::Task`), so the checks, `Changed since`
//! and the write are the application's, and an instance of a series moves alone. Every answer is a
//! 303 to the week the item is in, with a notice; a drop that was made carries the old values in
//! the query, which the week page turns into the `Undo` bar ([`Undo`]): the undo is the same
//! endpoint with the old values, the new stamp and `undo=1`, which asks for no undo of its own.
//! Malformed fields are a 400, a post from another site a 403.
//!
//! The notices are `event-moved`, `task-moved`, `move-changed`, `move-invalid`, `move-failed`,
//! `move-undone` and the `…-gone` ones; `form::moved_form` reuses the event form's `end_of`; the
//! field and query names are consts in `pages/strings/calendar.rs`.

use nota_core::agenda::edit::{Edit, EventForm};
use nota_core::agenda::journal::EndRow;
use nota_core::agenda::model::{EventId, TaskId};
use nota_core::time::UnixSecs;

use super::super::settings::changing_form;
use super::super::{not_allowed, rejected, see_other, POST};
use super::calendar::{calendar_location, failed, form};
use crate::backend::{EditOutcome, WebBackend};
use crate::guard::parse_number;
use crate::http::{Form, Method, Reject, Request, Response};
use crate::pages::strings;
use crate::pages::undo::Undo;
use crate::pages::Notice;

/// Digits of a stamp, as the forms read it.
const STAMP_DIGITS: usize = 18;

#[derive(Debug, Clone, Copy)]
enum Target {
    Event(EventId),
    Task(TaskId),
}

/// `None` for a path that is not a move.
pub(super) fn respond(request: &Request<'_>, backend: &dyn WebBackend) -> Option<Response> {
    let target = target_of(request.path())?;
    if request.method() != Method::Post {
        return Some(not_allowed(POST));
    }
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return Some(refusal),
    };
    Some(match target {
        Target::Event(id) => move_event(&form, backend, id),
        Target::Task(id) => move_task(&form, backend, id),
    })
}

/// `/calendar/e/{id}/move` and `/tasks/{id}/move`.
fn target_of(path: &str) -> Option<Target> {
    if let Some(number) = path
        .strip_prefix("/calendar/e/")
        .and_then(|rest| rest.strip_suffix("/move"))
    {
        return Some(Target::Event(EventId::new(parse_number(number)?)?));
    }
    let number = path
        .strip_prefix("/tasks/")
        .and_then(|rest| rest.strip_suffix("/move"))?;
    Some(Target::Task(TaskId::new(parse_number(number)?)?))
}

/// The stamp the mover saw: digits only.
fn seen_of(form: &Form) -> Option<UnixSecs> {
    let text = form.get(strings::F_SEEN)?;
    (!text.is_empty() && text.len() <= STAMP_DIGITS && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok().map(UnixSecs::new))
        .flatten()
}

/// The date of a `start` (`YYYY-MM-DD` or with `THH:MM`).
fn date_of(when: &str) -> &str {
    when.split_once('T').map_or(when, |(date, _)| date)
}

/// The redirect: the week of `date` with the notice, and the undo when there is one.
fn back(date: Option<&str>, notice: Notice, undo: Option<&Undo>) -> Response {
    let mut location = calendar_location(date, notice);
    if let Some(undo) = undo {
        location.push('&');
        location.push_str(&undo.query());
    }
    see_other(location)
}

/// The notice of an edit that was not made.
fn refusal(outcome: EditOutcome, gone: Notice) -> Notice {
    match outcome {
        EditOutcome::ChangedSince => Notice::MoveChanged,
        EditOutcome::Gone => gone,
        EditOutcome::Invalid(_) => Notice::MoveInvalid,
        EditOutcome::Failed | EditOutcome::Full | EditOutcome::Saved => Notice::MoveFailed,
    }
}

/// How an event is written in a move's fields: its date, and `THH:MM` when it has a time.
fn when_text(date: &str, time: Option<&str>) -> String {
    match time {
        Some(time) => format!("{date}T{time}"),
        None => date.to_string(),
    }
}

/// The old start, end and length of an event as the undo posts them.
fn old_values(form: &EventForm) -> Option<(String, String, String)> {
    let start = when_text(form.start_date.as_deref()?, form.start_time.as_deref());
    let (end, length) = match &form.end {
        EndRow::Point => (String::new(), String::new()),
        EndRow::Length(minutes) => (String::new(), minutes.to_string()),
        EndRow::Until { date, time } => (when_text(date, time.as_deref()), String::new()),
    };
    Some((start, end, length))
}

fn move_event(form_in: &Form, backend: &dyn WebBackend, id: EventId) -> Response {
    let (Some(seen), Some(start)) = (
        seen_of(form_in),
        form_in
            .get(strings::F_START)
            .filter(|start| !start.is_empty()),
    ) else {
        return rejected(Reject::BadRequest);
    };
    let detail = match backend.event(id) {
        Ok(Some(detail)) => detail,
        Ok(None) => return back(None, Notice::EventGone, None),
        Err(error) => return failed(error, backend),
    };
    let shown = detail.form.start_date.clone();
    let end = form_in.get(strings::F_END).unwrap_or_default();
    let length = form_in.get(strings::F_LENGTH).unwrap_or_default();
    let Ok(moved) = form::moved_form(&detail.form, start, end, length) else {
        return back(shown.as_deref(), Notice::MoveInvalid, None);
    };
    let edit = Edit::Event {
        id,
        seen,
        form: moved,
    };
    let outcome = backend.edit(edit);
    if outcome != EditOutcome::Saved {
        return back(shown.as_deref(), refusal(outcome, Notice::EventGone), None);
    }
    if form_in.get(strings::Q_UNDO) == Some("1") {
        return back(Some(date_of(start)), Notice::MoveUndone, None);
    }
    let undo = old_values(&detail.form).and_then(|(start, end, length)| {
        let now = backend.event(id).ok().flatten()?;
        Some(Undo::Event {
            id: id.get(),
            start,
            end,
            length,
            seen: now.changed.get(),
        })
    });
    back(Some(date_of(start)), Notice::EventMoved, undo.as_ref())
}

fn move_task(form_in: &Form, backend: &dyn WebBackend, id: TaskId) -> Response {
    let (Some(seen), Some(date)) = (
        seen_of(form_in),
        form_in.get(strings::F_DATE).filter(|date| !date.is_empty()),
    ) else {
        return rejected(Reject::BadRequest);
    };
    let Some(detail) = backend.task(id) else {
        return back(None, Notice::TaskGone, None);
    };
    let old = detail.form.due_date.clone();
    let mut moved = detail.form;
    moved.due_date = Some(date.to_string());
    let outcome = backend.edit(Edit::Task {
        id,
        seen,
        form: moved,
    });
    if outcome != EditOutcome::Saved {
        return back(old.as_deref(), refusal(outcome, Notice::TaskGone), None);
    }
    if form_in.get(strings::Q_UNDO) == Some("1") {
        return back(Some(date), Notice::MoveUndone, None);
    }
    let undo = old.and_then(|old| {
        let now = backend.task(id)?;
        Some(Undo::Task {
            id: id.get(),
            date: old,
            seen: now.changed.get(),
        })
    });
    back(Some(date), Notice::TaskMoved, undo.as_ref())
}

#[cfg(test)]
mod tests;

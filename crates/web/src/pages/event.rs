// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The event form and the delete confirmation: every field as the text in its input, so a refused
//! form comes back with what was typed, and a save that met a changed event comes back with the
//! current values. Every value is typed or generated text and goes through [`Html::text`] only.

use nota_core::agenda::edit::EventForm;
use nota_core::agenda::model::EventId;
use nota_core::date::CivilDate;
use nota_core::format::fmt_memo_title;
use nota_core::recording::RecordingId;
use nota_core::settings::Invalid;
use nota_core::time::UnixSecs;

use super::{form_error, layout, strings, Readouts, Section};
use crate::backend::{EventFields as Fields, IsoWeek};
use crate::html::Html;

/// Why the form is shown again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// A field is refused, with the reason.
    Invalid(Invalid),
    /// The event was edited since the form was opened; the form shows its current values.
    ChangedSince,
    /// The device could not save it.
    Failed,
    /// The agenda is full.
    Full,
}

/// Whose form it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target<'a> {
    New,
    Edit {
        id: EventId,
        /// The stamp the form carries back.
        changed: UnixSecs,
        /// The memo that made the event.
        source: Option<RecordingId>,
        /// The external reference, empty when there is none: shown, never a field.
        reference: &'a str,
    },
}

fn problem_line(main: &mut Html, problem: Option<Problem>) {
    match problem {
        Some(Problem::Invalid(reason)) => form_error(main, &strings::not_saved(&reason)),
        Some(Problem::ChangedSince) => form_error(main, strings::EVENT_CHANGED_SINCE),
        Some(Problem::Failed) => form_error(main, strings::EVENT_FAILED),
        Some(Problem::Full) => form_error(main, strings::AGENDA_FULL),
        None => {}
    }
}

/// The week the form's event is in, for the way back.
fn back_to(main: &mut Html, start_date: &str) {
    main.raw("<a class=\"button\" href=\"/calendar");
    if let Some(week) = CivilDate::parse(start_date).and_then(IsoWeek::containing) {
        main.raw("?week=").text(&week.code());
    }
    main.raw("\">").text(strings::CANCEL).raw("</a>");
}

/// A label and its input: `label_open` is the label's tag, `input_open` the input's markup up to
/// the opening quote of its `value`.
fn field(
    main: &mut Html,
    (label_open, label): (&'static str, &str),
    input_open: &'static str,
    value: &str,
) {
    main.raw(label_open)
        .text(label)
        .raw("</label>")
        .raw(input_open)
        .text(value)
        .raw("\">");
}

/// A label and its text area: `area_open` is the whole opening tag.
fn area(
    main: &mut Html,
    (label_open, label): (&'static str, &str),
    area_open: &'static str,
    value: &str,
) {
    main.raw(label_open)
        .text(label)
        .raw("</label>")
        .raw(area_open)
        .text(value)
        .raw("</textarea>");
}

/// The form of a new event or of one event.
pub fn form(
    target: Target<'_>,
    fields: &Fields,
    problem: Option<Problem>,
    readouts: &Readouts,
) -> Html {
    layout(
        Some(Section::Calendar),
        match target {
            Target::New => strings::EVENT_NEW,
            Target::Edit { .. } => strings::EVENT_EDIT,
        },
        None,
        readouts,
        &form_body(target, fields, problem),
    )
}

/// What the form page shows inside the shell, and what the edit card holds.
pub fn form_body(target: Target<'_>, fields: &Fields, problem: Option<Problem>) -> Html {
    let mut main = Html::new();
    main.raw("<div class=\"ttl\"><h1>")
        .text(match target {
            Target::New => strings::EVENT_NEW,
            Target::Edit { .. } => strings::EVENT_EDIT,
        })
        .raw("</h1></div>");
    if let Target::Edit {
        source: Some(memo), ..
    } = target
    {
        main.raw("<p class=\"dim\">")
            .text(strings::EVENT_FROM_MEMO)
            .raw("<a href=\"/r/")
            .display(memo.number())
            .raw("\">")
            .text(&fmt_memo_title(memo))
            .raw("</a></p>");
    }
    if let Target::Edit { reference, .. } = target {
        if !reference.is_empty() {
            main.raw("<p class=\"dim\">")
                .text(&strings::reference_line(reference))
                .raw("</p>");
        }
    }
    problem_line(&mut main, problem);
    match target {
        Target::New => {
            main.raw("<form method=\"post\" class=\"fields\" action=\"/events/new\">");
        }
        Target::Edit { id, changed, .. } => {
            main.raw("<form method=\"post\" class=\"fields\" action=\"/e/")
                .display(id.get())
                .raw("\"><input type=\"hidden\" name=\"changed\" value=\"")
                .display(changed.get())
                .raw("\">");
        }
    }
    field(
        &mut main,
        ("<label for=\"ev-title\">", strings::FIELD_TITLE),
        "<input id=\"ev-title\" name=\"title\" type=\"text\" required value=\"",
        &fields.title,
    );
    field(
        &mut main,
        ("<label for=\"ev-start-date\">", strings::FIELD_START_DATE),
        "<input id=\"ev-start-date\" name=\"start_date\" type=\"date\" value=\"",
        &fields.start_date,
    );
    field(
        &mut main,
        ("<label for=\"ev-start-time\">", strings::FIELD_START_TIME),
        "<input id=\"ev-start-time\" name=\"start_time\" type=\"time\" value=\"",
        &fields.start_time,
    );
    field(
        &mut main,
        ("<label for=\"ev-end-date\">", strings::FIELD_END_DATE),
        "<input id=\"ev-end-date\" name=\"end_date\" type=\"date\" value=\"",
        &fields.end_date,
    );
    field(
        &mut main,
        ("<label for=\"ev-end-time\">", strings::FIELD_END_TIME),
        "<input id=\"ev-end-time\" name=\"end_time\" type=\"time\" value=\"",
        &fields.end_time,
    );
    field(
        &mut main,
        ("<label for=\"ev-length\">", strings::FIELD_LENGTH),
        "<input id=\"ev-length\" name=\"length\" type=\"number\" min=\"1\" value=\"",
        &fields.length,
    );
    main.raw("<p class=\"hint\">")
        .text(strings::HINT_START)
        .raw("</p>");
    field(
        &mut main,
        ("<label for=\"ev-place\">", strings::FIELD_PLACE),
        "<input id=\"ev-place\" name=\"place\" type=\"text\" value=\"",
        &fields.place,
    );
    area(
        &mut main,
        ("<label for=\"ev-people\">", strings::FIELD_PEOPLE),
        "<textarea id=\"ev-people\" name=\"people\" rows=\"3\">",
        &fields.people,
    );
    area(
        &mut main,
        ("<label for=\"ev-notes\">", strings::FIELD_NOTES),
        "<textarea id=\"ev-notes\" name=\"notes\" rows=\"4\">",
        &fields.notes,
    );
    main.raw("<label for=\"ev-rem0\">")
        .text(strings::FIELD_REMINDERS)
        .raw("</label>");
    for (at, text) in fields
        .reminders
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(""))
        .enumerate()
    {
        main.raw("<input id=\"ev-rem")
            .display(at)
            .raw("\" name=\"rem")
            .display(at)
            .raw("\" type=\"text\" value=\"")
            .text(text)
            .raw("\">");
    }
    main.raw("<p class=\"hint\">")
        .text(strings::HINT_REMINDERS)
        .raw("</p><div class=\"actions\"><button type=\"submit\">")
        .text(strings::EVENT_SAVE)
        .raw("</button>");
    back_to(&mut main, &fields.start_date);
    main.raw("</div></form>");
    if let Target::Edit { id, .. } = target {
        main.raw("<p>");
        if !fields.start_date.is_empty() {
            main.raw("<a class=\"button\" href=\"/e/")
                .display(id.get())
                .raw(".ics\">")
                .text(strings::EVENT_DOWNLOAD_ICS)
                .raw("</a> ");
        }
        main.raw("<a class=\"button danger\" href=\"/e/")
            .display(id.get())
            .raw("/delete\">")
            .text(strings::EVENT_DELETE)
            .raw("</a></p>");
    }
    main
}

/// The confirmation of a delete: the event named, the stamp it carries back.
pub fn confirm_delete(
    id: EventId,
    changed: UnixSecs,
    form: &EventForm,
    problem: Option<Problem>,
    readouts: &Readouts,
) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::EVENT_DELETE_TITLE)
        .raw("</h1>");
    problem_line(&mut main, problem);
    main.raw("<section class=\"card\"><p class=\"when\">")
        .text(&form.title)
        .raw("</p><p class=\"dim\">")
        .text(&strings::event_when(
            form.start_date.as_deref(),
            form.start_time.as_deref(),
        ))
        .raw("</p><p>")
        .text(strings::EVENT_DELETE_QUESTION)
        .raw("</p><form method=\"post\" action=\"/e/")
        .display(id.get())
        .raw("/delete\"><input type=\"hidden\" name=\"changed\" value=\"")
        .display(changed.get())
        .raw("\"><button type=\"submit\" class=\"danger\">")
        .text(strings::EVENT_DELETE_BUTTON)
        .raw("</button> <a class=\"button\" href=\"/e/")
        .display(id.get())
        .raw("\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Calendar),
        strings::EVENT_DELETE_TITLE,
        None,
        readouts,
        &main,
    )
}

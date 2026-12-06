// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The calendar's routes: `GET /calendar?week=YYYY-Www` or
//! `?month=YYYY-MM`, the event form (`/events/new`, `/e/{id}`), its delete
//! (`/e/{id}/delete`, a confirmation first) and its calendar file (`/e/{id}.ics`) and the week's or
//! month's (`/calendar.ics`). Every
//! `POST` passes the cross-site rule first and carries `changed=<stamp>` of the event it saw; an
//! event edited since is never overwritten: the form comes back with the current values.

use nota_core::agenda::edit::Edit;
use nota_core::agenda::model::EventId;
use nota_core::date::{local_date_time, CivilDate};
use nota_core::settings::ZoneName;
use nota_core::time::UnixSecs;

use super::super::settings::changing_form;
use super::super::{
    not_allowed, notice_of, page, readouts, rejected, see_other, unavailable, GET, GET_POST,
};
use crate::backend::{
    BackendError, EditOutcome, EventDetail, EventFields as Fields, IsoWeek, WebBackend, YearMonth,
};
use crate::guard::parse_number;
use crate::html::Html;
use crate::http::{Form, Method, Reject, Request, Response, StatusCode};
use crate::pages::calendar::{self, Today};
use crate::pages::card;
use crate::pages::event::{self, Problem, Target};
use crate::pages::strings::CalView;
use crate::pages::undo::{self, Undo};
use crate::pages::{problem, strings, Notice, Readouts};

pub(super) mod form;
mod ics;

/// What an `/e/{id}…` path asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Form,
    Delete,
    /// `/e/{id}.ics`.
    Ics,
}

/// `None` for a path that is not the calendar's.
pub(super) fn respond(request: &Request<'_>, backend: &dyn WebBackend) -> Option<Response> {
    let method = request.method();
    let reads = matches!(method, Method::Get | Method::Head);
    let posts = method == Method::Post;
    let answer = match request.path() {
        "/calendar" if reads && request.query().get("month").is_some() => {
            month_page(request, backend)
        }
        "/calendar" if reads => week_page(request, backend),
        "/calendar" => not_allowed(GET),
        "/calendar.ics" if reads => ics::span(request, backend),
        "/calendar.ics" => not_allowed(GET),
        "/events/new" if reads => new_form(backend),
        "/events/new" if posts => create(request, backend),
        "/events/new" => not_allowed(GET_POST),
        path => {
            let (id, part) = event_target(path)?;
            match (part, reads, posts) {
                (Part::Form, true, _) => edit_form(backend, id),
                (Part::Form, _, true) => save(request, backend, id),
                (Part::Delete, true, _) => confirm_delete(backend, id),
                (Part::Delete, _, true) => delete(request, backend, id),
                (Part::Ics, true, _) => ics::download(backend, id),
                (Part::Ics, _, _) => not_allowed(GET),
                _ => not_allowed(GET_POST),
            }
        }
    };
    Some(answer)
}

/// `/e/{id}`, `/e/{id}/delete` and `/e/{id}.ics`; anything else is not ours.
fn event_target(path: &str) -> Option<(EventId, Part)> {
    let rest = path.strip_prefix("/e/")?;
    let (number, part) = match rest.split_once('/') {
        None => match rest.strip_suffix(".ics") {
            Some(number) => (number, Part::Ics),
            None => (rest, Part::Form),
        },
        Some((number, "delete")) => (number, Part::Delete),
        Some(_) => return None,
    };
    Some((EventId::new(parse_number(number)?)?, part))
}

/// The stamp a form carries back: digits only.
fn stamp_of(form: &Form) -> Option<UnixSecs> {
    let text = form.get("changed")?;
    (!text.is_empty() && text.len() <= 18 && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok().map(UnixSecs::new))
        .flatten()
}

/// The calendar with a message, on the week of `date` when there is one.
pub(super) fn calendar_location(date: Option<&str>, notice: Notice) -> String {
    let week = date
        .and_then(CivilDate::parse)
        .and_then(IsoWeek::containing);
    match week {
        Some(week) => format!("/calendar?week={}&msg={}", week.code(), notice.code()),
        None => format!("/calendar?msg={}", notice.code()),
    }
}

/// A day that no event can be on, only used to ask for the undated list without a week.
fn any_week() -> Option<IsoWeek> {
    IsoWeek::containing(CivilDate::new(1970, 1, 8)?)
}

/// Today by the device's clock and zone.
fn today_of(clock: Option<UnixSecs>, backend: &dyn WebBackend) -> Option<Today> {
    let local = local_date_time(clock?, &backend.settings().tz())?;
    Some(Today {
        date: local.date,
        minute: u16::try_from(local.clock.secs_of_day() / 60).ok()?,
    })
}

fn zone_name(backend: &dyn WebBackend) -> &'static str {
    backend
        .settings()
        .zone
        .map_or(strings::UTC_ZONE, ZoneName::as_str)
}

/// The device did not answer, or has no card.
pub(super) fn failed(error: BackendError, backend: &dyn WebBackend) -> Response {
    match error {
        BackendError::NoCard => page(
            StatusCode::SERVICE_UNAVAILABLE,
            calendar::no_card(None, &readouts(backend)),
        ),
        BackendError::Unavailable => unavailable(),
    }
}

/// What `?edit=<id>` asks for on a view of the calendar.
enum Card {
    /// No `edit`.
    Closed,
    Open(Box<EventDetail>),
    /// The event is not there any more: the view shows the notice instead.
    Gone,
}

impl Card {
    /// The notice the view shows: the asked one, or "already gone" for a card that cannot open.
    fn notice(&self, request: &Request<'_>) -> Option<Notice> {
        notice_of(request).or(matches!(self, Card::Gone).then_some(Notice::EventGone))
    }

    /// The week the event is in, for a card opened without a view.
    fn week(&self) -> Option<IsoWeek> {
        let Card::Open(detail) = self else {
            return None;
        };
        let date = CivilDate::parse(detail.form.start_date.as_deref()?)?;
        IsoWeek::containing(date)
    }

    /// `view` with the card over it, closing to `shown`.
    fn over(&self, view: Html, shown: CalView) -> Html {
        match self {
            Card::Open(detail) => {
                let body = event::form_body(target_of(detail), &Fields::of(&detail.form), None);
                card::over(view, &body, &shown.link())
            }
            Card::Closed | Card::Gone => view,
        }
    }
}

/// `edit=<id>` of the query: 400 when it is not an event number, a card that cannot open when the
/// event is gone.
fn card_of(request: &Request<'_>, backend: &dyn WebBackend) -> Result<Card, Response> {
    let Some(text) = request.query().get(strings::Q_EDIT) else {
        return Ok(Card::Closed);
    };
    let Some(id) = parse_number(text).and_then(EventId::new) else {
        return Err(rejected(Reject::BadRequest));
    };
    match backend.event(id) {
        Ok(Some(detail)) => Ok(Card::Open(Box::new(detail))),
        Ok(None) => Ok(Card::Gone),
        Err(error) => Err(failed(error, backend)),
    }
}

/// `GET /calendar` (`?week=YYYY-Www`; this week by default). Without a clock and
/// without a week no week can be named: the page says so and still lists the undated events.
/// `?edit=<id>` opens the event's card over the week; without a week named it is the event's own.
fn week_page(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let asked = match request.query().get("week") {
        Some(text) => match IsoWeek::parse(text) {
            Some(week) => Some(week),
            None => return rejected(Reject::BadRequest),
        },
        None => None,
    };
    let card = match card_of(request, backend) {
        Ok(card) => card,
        Err(answer) => return answer,
    };
    let status = backend.status();
    let tz = backend.settings().tz();
    let today = today_of(status.clock, backend);
    let week = asked
        .or_else(|| card.week())
        .or_else(|| today.and_then(|t| IsoWeek::containing(t.date)));
    let Some(fetch) = week.or_else(any_week) else {
        return rejected(Reject::BadRequest);
    };
    let readouts = Readouts::of(&status, &tz);
    match backend.week(fetch) {
        Ok(view) => {
            let html = calendar::page(week, &view, today, card.notice(request), &readouts);
            let html = undo_bar(html, request);
            let shown = week.map_or(CalView::Default, CalView::Week);
            page(StatusCode::OK, card.over(html, shown))
        }
        Err(BackendError::NoCard) => page(
            StatusCode::OK,
            calendar::no_card(notice_of(request), &readouts),
        ),
        Err(BackendError::Unavailable) => unavailable(),
    }
}

/// The bar that undoes the move the redirect reports: only under the notice of
/// a move and only for an undo the query carries whole.
fn undo_bar(html: Html, request: &Request<'_>) -> Html {
    let moved = matches!(
        notice_of(request),
        Some(Notice::EventMoved | Notice::TaskMoved)
    );
    match Undo::of_query(request.query()).filter(|_| moved) {
        Some(undo) => undo::show(html, &undo),
        None => html,
    }
}

/// `GET /calendar?month=YYYY-MM`: the month's weeks as rows. The month is always
/// named, so the page needs no clock; with one it marks today and offers this month. A `week`
/// beside it is ignored.
fn month_page(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let Some(month) = request.query().get("month").and_then(YearMonth::parse) else {
        return rejected(Reject::BadRequest);
    };
    let card = match card_of(request, backend) {
        Ok(card) => card,
        Err(answer) => return answer,
    };
    let status = backend.status();
    let readouts = Readouts::of(&status, &backend.settings().tz());
    let today = today_of(status.clock, backend);
    match backend.month(month) {
        Ok(view) => {
            let html = calendar::month_page(month, &view, today, card.notice(request), &readouts);
            page(StatusCode::OK, card.over(html, CalView::Month(month)))
        }
        Err(BackendError::NoCard) => page(
            StatusCode::OK,
            calendar::no_card(notice_of(request), &readouts),
        ),
        Err(BackendError::Unavailable) => unavailable(),
    }
}

/// `GET /events/new`: the empty form.
fn new_form(backend: &dyn WebBackend) -> Response {
    page(
        StatusCode::OK,
        event::form(Target::New, &Fields::default(), None, &readouts(backend)),
    )
}

/// The event, or the answer that says it is not there.
fn found(backend: &dyn WebBackend, id: EventId) -> Result<EventDetail, Response> {
    match backend.event(id) {
        Ok(Some(detail)) => Ok(detail),
        Ok(None) => Err(page(
            StatusCode::NOT_FOUND,
            problem(strings::EVENT_NOT_FOUND),
        )),
        Err(error) => Err(failed(error, backend)),
    }
}

fn target_of(detail: &EventDetail) -> Target<'_> {
    Target::Edit {
        id: detail.id,
        changed: detail.changed,
        source: detail.source,
        reference: &detail.reference,
    }
}

/// `GET /e/{id}`: the form with the event's values and its stamp.
fn edit_form(backend: &dyn WebBackend, id: EventId) -> Response {
    let detail = match found(backend, id) {
        Ok(detail) => detail,
        Err(answer) => return answer,
    };
    page(
        StatusCode::OK,
        event::form(
            target_of(&detail),
            &Fields::of(&detail.form),
            None,
            &readouts(backend),
        ),
    )
}

/// The form again with what was typed and the reason it was not saved.
fn form_again(
    backend: &dyn WebBackend,
    target: Target<'_>,
    fields: &Fields,
    why: Problem,
) -> Response {
    let status = match why {
        Problem::Invalid(_) | Problem::ChangedSince => StatusCode::BAD_REQUEST,
        Problem::Failed | Problem::Full => StatusCode::SERVICE_UNAVAILABLE,
    };
    page(
        status,
        event::form(target, fields, Some(why), &readouts(backend)),
    )
}

/// `POST /events/new`: a new event made on the page.
fn create(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let fields = form::fields_of(&form);
    let event = match form::event_form(&fields, &[], zone_name(backend)) {
        Ok(event) => event,
        Err(reason) => {
            return form_again(backend, Target::New, &fields, Problem::Invalid(reason));
        }
    };
    let date = event.start_date.clone();
    match backend.edit(Edit::NewEvent(event)) {
        EditOutcome::Saved => see_other(calendar_location(date.as_deref(), Notice::EventSaved)),
        EditOutcome::Invalid(reason) => {
            form_again(backend, Target::New, &fields, Problem::Invalid(reason))
        }
        EditOutcome::Full => form_again(backend, Target::New, &fields, Problem::Full),
        EditOutcome::ChangedSince | EditOutcome::Gone | EditOutcome::Failed => {
            form_again(backend, Target::New, &fields, Problem::Failed)
        }
    }
}

/// The stamp and the event of a `POST` to `/e/{id}…`; a missing or unreadable stamp is a bad
/// request, an event that is gone sends the calendar with "already gone".
fn seen(
    form: &Form,
    backend: &dyn WebBackend,
    id: EventId,
) -> Result<(UnixSecs, EventDetail), Response> {
    let Some(stamp) = stamp_of(form) else {
        return Err(rejected(Reject::BadRequest));
    };
    match backend.event(id) {
        Ok(Some(detail)) => Ok((stamp, detail)),
        Ok(None) => Err(see_other(calendar_location(None, Notice::EventGone))),
        Err(error) => Err(failed(error, backend)),
    }
}

/// The form with the event's current values: it changed since the form was opened.
fn current_values(backend: &dyn WebBackend, id: EventId) -> Response {
    match backend.event(id) {
        Ok(Some(detail)) => page(
            StatusCode::OK,
            event::form(
                target_of(&detail),
                &Fields::of(&detail.form),
                Some(Problem::ChangedSince),
                &readouts(backend),
            ),
        ),
        Ok(None) => see_other(calendar_location(None, Notice::EventGone)),
        Err(error) => failed(error, backend),
    }
}

/// `POST /e/{id}`: saves the form unless the event changed since.
fn save(request: &Request<'_>, backend: &dyn WebBackend, id: EventId) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let (stamp, detail) = match seen(&form, backend, id) {
        Ok(found) => found,
        Err(answer) => return answer,
    };
    let fields = form::fields_of(&form);
    let target = Target::Edit {
        id,
        changed: stamp,
        source: detail.source,
        reference: &detail.reference,
    };
    let event = match form::event_form(&fields, &detail.form.reminders, zone_name(backend)) {
        Ok(event) => event,
        Err(reason) => return form_again(backend, target, &fields, Problem::Invalid(reason)),
    };
    let date = event.start_date.clone();
    let edit = Edit::Event {
        id,
        seen: stamp,
        form: event,
    };
    match backend.edit(edit) {
        EditOutcome::Saved => see_other(calendar_location(date.as_deref(), Notice::EventSaved)),
        EditOutcome::Invalid(reason) => {
            form_again(backend, target, &fields, Problem::Invalid(reason))
        }
        EditOutcome::ChangedSince => current_values(backend, id),
        EditOutcome::Gone => see_other(calendar_location(None, Notice::EventGone)),
        EditOutcome::Failed => form_again(backend, target, &fields, Problem::Failed),
        EditOutcome::Full => form_again(backend, target, &fields, Problem::Full),
    }
}

fn confirmation(
    backend: &dyn WebBackend,
    detail: &EventDetail,
    why: Option<Problem>,
    status: StatusCode,
) -> Response {
    page(
        status,
        event::confirm_delete(
            detail.id,
            detail.changed,
            &detail.form,
            why,
            &readouts(backend),
        ),
    )
}

/// `GET /e/{id}/delete`: the confirmation, naming the event.
fn confirm_delete(backend: &dyn WebBackend, id: EventId) -> Response {
    match found(backend, id) {
        Ok(detail) => confirmation(backend, &detail, None, StatusCode::OK),
        Err(answer) => answer,
    }
}

/// `POST /e/{id}/delete`: deletes the event unless it changed since the confirmation.
fn delete(request: &Request<'_>, backend: &dyn WebBackend, id: EventId) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let (stamp, detail) = match seen(&form, backend, id) {
        Ok(found) => found,
        Err(answer) => return answer,
    };
    match backend.edit(Edit::EventDelete { id, seen: stamp }) {
        EditOutcome::Saved => see_other(calendar_location(
            detail.form.start_date.as_deref(),
            Notice::EventDeleted,
        )),
        EditOutcome::Gone => see_other(calendar_location(None, Notice::EventGone)),
        EditOutcome::ChangedSince => match backend.event(id) {
            Ok(Some(now)) => {
                confirmation(backend, &now, Some(Problem::ChangedSince), StatusCode::OK)
            }
            Ok(None) => see_other(calendar_location(None, Notice::EventGone)),
            Err(error) => failed(error, backend),
        },
        EditOutcome::Invalid(_) | EditOutcome::Failed | EditOutcome::Full => confirmation(
            backend,
            &detail,
            Some(Problem::Failed),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
    }
}

#[cfg(test)]
mod tests;

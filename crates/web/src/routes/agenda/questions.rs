// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The questions' routes: `GET /questions` (the waiting questions), `/q/{id}` (one question),
//! `/q/{id}/drop` (a confirmation, then `POST`), `POST /q/{id}/yes` and `POST /q/{id}/pick/{1|2}`
//! (the small hours' two days). Every `POST` passes the cross-site rule first. A question has no
//! stamp to carry: its id is never reused, so a request names the question it was made for or finds
//! it gone. The typed answer (`/q/{id}/answer`, COULD) is not routed: the core has no event for it,
//! so that path is not ours and answers as any unknown page.

use nota_core::agenda::model::QuestionId;
use nota_core::web::WebReply;

use super::super::settings::changing_form;
use super::super::{
    not_allowed, notice_of, page, readouts, rejected, see_other, GET, GET_POST, POST,
};
use crate::backend::{PendingChange, WebBackend};
use crate::guard::parse_number;
use crate::http::{Method, Reject, Request, Response, StatusCode};
use crate::pages::card;
use crate::pages::questions as questions_page;
use crate::pages::{problem, strings, Notice};

/// `None` for a path that is not the questions'.
pub(super) fn respond(request: &Request<'_>, backend: &dyn WebBackend) -> Option<Response> {
    let reads = matches!(request.method(), Method::Get | Method::Head);
    let posts = request.method() == Method::Post;
    let answer = match request.path() {
        "/questions" if reads => list(request, backend),
        "/questions" => not_allowed(GET),
        path => {
            let (id, action) = question_target(path)?;
            match action {
                Action::Show if reads => show(request, backend, id),
                Action::Show => not_allowed(GET),
                Action::Drop if reads => confirm_drop(backend, id),
                Action::Drop if posts => drop_question(request, backend, id),
                Action::Drop => not_allowed(GET_POST),
                Action::Yes if posts => yes(request, backend, id),
                Action::Yes => not_allowed(POST),
                Action::Pick(n) if posts => pick(request, backend, id, n),
                Action::Pick(_) => not_allowed(POST),
            }
        }
    };
    Some(answer)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Show,
    Drop,
    Yes,
    /// The first or second day of the small hours' question.
    Pick(u8),
}

/// `/q/{id}`, `/q/{id}/drop`, `/q/{id}/yes` and `/q/{id}/pick/{1|2}`; anything else is not ours.
fn question_target(path: &str) -> Option<(QuestionId, Action)> {
    let rest = path.strip_prefix("/q/")?;
    let (number, tail) = match rest.split_once('/') {
        Some((number, tail)) => (number, Some(tail)),
        None => (rest, None),
    };
    let id = QuestionId::new(parse_number(number)?)?;
    let action = match tail {
        None => Action::Show,
        Some("drop") => Action::Drop,
        Some("yes") => Action::Yes,
        Some("pick/1") => Action::Pick(1),
        Some("pick/2") => Action::Pick(2),
        Some(_) => return None,
    };
    Some((id, action))
}

fn not_found() -> Response {
    page(StatusCode::NOT_FOUND, problem(strings::QST_NOT_FOUND))
}

fn list_location(notice: Notice) -> String {
    format!("/questions?msg={}", notice.code())
}

fn question_location(id: QuestionId, notice: Notice) -> String {
    format!("/q/{}?msg={}", id.get(), notice.code())
}

/// `edit=<id>` of the list's query: `None` without it, 400 when it is not a question number.
fn card_id(request: &Request<'_>) -> Result<Option<QuestionId>, Reject> {
    let Some(text) = request.query().get(strings::Q_EDIT) else {
        return Ok(None);
    };
    match parse_number(text).and_then(QuestionId::new) {
        Some(id) => Ok(Some(id)),
        None => Err(Reject::BadRequest),
    }
}

/// `GET /questions`: the waiting questions, oldest first; `?edit=<id>` opens the
/// question's card over them.
fn list(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let Ok(asked) = card_id(request) else {
        return rejected(Reject::BadRequest);
    };
    let card = asked.map(|id| backend.question(id));
    let questions = backend.questions();
    let tz = backend.settings().tz();
    let notice = notice_of(request).or(matches!(card, Some(None)).then_some(Notice::QuestionGone));
    let html = questions_page::list(&questions, &tz, notice, &readouts(backend));
    let html = match card.flatten() {
        Some(question) => {
            let transcription = question
                .answer
                .and_then(|answer| backend.transcript(answer.id).ok());
            let body = questions_page::detail_body(&question, transcription.as_ref(), &tz);
            card::over(html, &body, "/questions")
        }
        None => html,
    };
    page(StatusCode::OK, html)
}

/// `GET /q/{id}`: the question with its memo, pending change, candidates and answer recording.
fn show(request: &Request<'_>, backend: &dyn WebBackend, id: QuestionId) -> Response {
    let Some(question) = backend.question(id) else {
        return not_found();
    };
    let transcription = question
        .answer
        .and_then(|answer| backend.transcript(answer.id).ok());
    let tz = backend.settings().tz();
    page(
        StatusCode::OK,
        questions_page::detail(
            &question,
            transcription.as_ref(),
            &tz,
            notice_of(request),
            &readouts(backend),
        ),
    )
}

/// `GET /q/{id}/drop`: the confirmation. A question that is gone sends the list.
fn confirm_drop(backend: &dyn WebBackend, id: QuestionId) -> Response {
    match backend.question(id) {
        Some(question) => page(
            StatusCode::OK,
            questions_page::confirm_drop(&question, &readouts(backend)),
        ),
        None => see_other(list_location(Notice::QuestionGone)),
    }
}

/// `POST /q/{id}/drop`: the pending change is discarded and the answer recording deleted with the
/// question.
fn drop_question(request: &Request<'_>, backend: &dyn WebBackend, id: QuestionId) -> Response {
    if let Err(refusal) = changing_form(request) {
        return refusal;
    }
    match backend.drop_question(id) {
        WebReply::Saved => see_other(list_location(Notice::QuestionDropped)),
        WebReply::AlreadyGone => see_other(list_location(Notice::QuestionGone)),
        _ => see_other(question_location(id, Notice::QuestionNotTaken)),
    }
}

/// `POST /q/{id}/yes`: applies the pending change to the one candidate. The page
/// refuses a question that does not offer it before the device is asked.
fn yes(request: &Request<'_>, backend: &dyn WebBackend, id: QuestionId) -> Response {
    if let Err(refusal) = changing_form(request) {
        return refusal;
    }
    let Some(question) = backend.question(id) else {
        return see_other(list_location(Notice::QuestionGone));
    };
    if !question.yes_offered {
        return see_other(question_location(id, Notice::QuestionNotTaken));
    }
    match backend.yes_question(id) {
        WebReply::Saved => see_other(list_location(Notice::QuestionYes)),
        WebReply::AlreadyGone => see_other(list_location(Notice::QuestionGone)),
        _ => see_other(question_location(id, Notice::QuestionNotTaken)),
    }
}

/// `POST /q/{id}/pick/{1|2}`: the day the speaker meant. The page refuses a
/// question that is not the days' before the device is asked; one answered meanwhile is gone.
fn pick(request: &Request<'_>, backend: &dyn WebBackend, id: QuestionId, n: u8) -> Response {
    if let Err(refusal) = changing_form(request) {
        return refusal;
    }
    let Some(question) = backend.question(id) else {
        return see_other(list_location(Notice::QuestionGone));
    };
    if !matches!(question.pending, PendingChange::Day { .. }) {
        return see_other(question_location(id, Notice::QuestionNotTaken));
    }
    match backend.pick_question(id, n) {
        WebReply::Saved => see_other(list_location(Notice::QuestionPicked)),
        WebReply::AlreadyGone => see_other(list_location(Notice::QuestionGone)),
        _ => see_other(question_location(id, Notice::QuestionNotTaken)),
    }
}

#[cfg(test)]
mod tests;

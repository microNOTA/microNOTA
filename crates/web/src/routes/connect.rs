// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The browser's way back from a provider's sign-in: `GET /connect/back` (outside the page
//! password, the gate lets it through: it changes nothing and shows nothing of the device), whose
//! fixed script posts `code`, `state` or `error` to `POST /connect/finish` (behind the gate, from
//! the device's own page, so the login cookie comes with it), and `POST /connect/paste` for the
//! address the browser ended on. Both posts answer with the Connections group again: a refused
//! state says the sign-in expired or did not come from this device (nothing changed, Connect is
//! offered again). **Neither the code nor the state is ever echoed.**

use nota_core::connect::oauth::pasted;
use nota_core::connect::{Back, Kind};
use nota_core::settings::Secret;
use nota_core::web::WebReply;

use super::conn::back;
use super::settings::changing_form;
use super::{not_allowed, page, see_other, GET, POST};
use crate::backend::WebBackend;
use crate::http::{Method, Request, Response, StatusCode};
use crate::pages::{conn_sign, strings, Notice};

/// The longest `code`, `state` or `error` a post carries (the form is read whole before this).
const FIELD_MAX: usize = 4096;

/// `None` for a path that is not the sign-in's.
pub(super) fn respond(request: &Request<'_>, backend: &dyn WebBackend) -> Option<Response> {
    if !Kind::any_oauth_offered() {
        return None;
    }
    let reads = matches!(request.method(), Method::Get | Method::Head);
    let posts = request.method() == Method::Post;
    let answer = match request.path() {
        "/connect/back" if reads => back_page(),
        "/connect/back" => not_allowed(GET),
        "/connect/finish" if posts => finish(request, backend),
        "/connect/paste" if posts => paste(request, backend),
        "/connect/finish" | "/connect/paste" => not_allowed(POST),
        _ => return None,
    };
    Some(answer)
}

/// The fixed page: not kept, and the address it was opened with is not sent on as a referrer.
fn back_page() -> Response {
    page(StatusCode::OK, conn_sign::back_page()).header("Referrer-Policy", "no-referrer")
}

/// `POST /connect/finish` (`code` or `error`, and `state`), from the back page's script.
fn finish(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let field = |name: &str| {
        form.get(name)
            .filter(|value| !value.is_empty() && value.len() <= FIELD_MAX)
    };
    let (Some(state), code, error) = (
        field(strings::F_SIGN_STATE),
        field(strings::F_SIGN_CODE),
        field(strings::F_SIGN_ERROR),
    ) else {
        return see_other(back(Some(Notice::ConnPasteBad)));
    };
    let answer = match (code, error) {
        (Some(code), None) => Back::Code(Secret::new(code.to_owned())),
        (None, Some(error)) => Back::Error(error.to_owned()),
        _ => return see_other(back(Some(Notice::ConnPasteBad))),
    };
    came_back(backend, state, answer)
}

/// `POST /connect/paste` (`address`): the code and state read from the address the browser ended
/// on.
fn paste(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    match pasted(form.get(strings::F_SIGN_ADDRESS).unwrap_or("")) {
        Ok(found) => came_back(backend, &found.state, found.back),
        Err(_) => see_other(back(Some(Notice::ConnPasteBad))),
    }
}

/// The device's word on the state: used, it goes on to the group (a refusal of the provider shows there); else it says so.
fn came_back(backend: &dyn WebBackend, state: &str, answer: Back) -> Response {
    let error = matches!(answer, Back::Error(_));
    match backend.conn_finish(state, answer) {
        WebReply::Saved if error => see_other(back(None)),
        WebReply::Saved => see_other(back(Some(Notice::ConnSignBack))),
        _ => see_other(back(Some(Notice::ConnSignExpired))),
    }
}

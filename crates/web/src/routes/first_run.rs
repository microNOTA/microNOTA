// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The first run's step pages and their forms:
//! the page of the step `nota_core::setup::step` names, and the posts of the zone, networks and
//! key steps. The gate calls them (`gate/first_run.rs`: it holds the `Walk` of the page session and
//! sends a post only to the step it belongs to); the route table's `/setup` is the way on once no
//! step is left. Each post is behind the cross-site rule; a refused form is shown again with its
//! reason and never with a key or a password.

use nota_core::settings::{
    validate_key, Invalid, KeyState, NetworkInput, SettingsChange, ZoneName,
};
use nota_core::setup::{step, Facts, Step, Walk};
use nota_core::web::WebReply;

use super::settings::{changing_form, parse_ms};
use super::{not_allowed, page, see_other};
use crate::backend::{SettingsView, WebBackend};
use crate::http::{Method, Request, Response, StatusCode};
use crate::pages::{first_run, strings, Notice};

/// What the settings hold, as the step logic reads them. The key is not read here: asking for it
/// is a query of the card's thread (`tx_status`), so [`current`] asks only when the key's step is next.
pub(crate) fn facts(backend: &dyn WebBackend, view: &SettingsView) -> Facts {
    Facts {
        password: backend.password_set(),
        zone: view.zone.is_some(),
        networks: view.networks.len(),
        key: false,
        done: backend.setup_done(),
    }
}

/// The step the page shows now. A key that is set ends the key step, and `facts` then says so.
pub(crate) fn current(backend: &dyn WebBackend, facts: &mut Facts, walk: &Walk) -> Step {
    let next = step(facts, walk);
    if next == Step::Key && backend.tx_status().key != KeyState::NotSet {
        facts.key = true;
        return step(facts, walk);
    }
    next
}

/// `GET /setup` once no step is left: the normal page.
pub(super) fn show(_: &Request<'_>, _: &dyn WebBackend) -> Response {
    see_other("/".to_string())
}

/// `GET /setup` while a step is left: its page.
pub(crate) fn step_page(step: Step, backend: &dyn WebBackend) -> Response {
    let view = backend.settings();
    match step {
        Step::Password => page(StatusCode::OK, first_run::password_step(None)),
        Step::Zone => page(StatusCode::OK, zone_page(backend, &view, None)),
        Step::Networks => page(StatusCode::OK, networks_page(&view, None)),
        Step::Key => page(StatusCode::OK, first_run::key_step(None)),
        Step::Finished => see_other("/".to_string()),
    }
}

/// `POST /setup/password` once a password exists (the gate answers it before): nothing changes.
pub(super) fn already(_: &Request<'_>, _: &dyn WebBackend) -> Response {
    see_other("/setup".to_string())
}

fn zone_page(
    backend: &dyn WebBackend,
    view: &SettingsView,
    problem: Option<&str>,
) -> crate::html::Html {
    first_run::zone_step(view, backend.status().clock.is_none(), problem)
}

fn networks_page(view: &SettingsView, problem: Option<(&str, &str)>) -> crate::html::Html {
    first_run::networks_step(&view.networks, view.is_full(), problem)
}

fn not_saved() -> &'static str {
    Notice::NotSaved.text()
}

/// `POST /setup/zone` (`zone`, and `utc` while the device has no clock): saves the zone, then takes
/// the clock from the browser's time if the page offered it; the device refuses the
/// clock while it is set, and a clock that was not taken does not hold the step (it can be set
/// later). A zone the table does not know is shown again with its reason.
pub(crate) fn zone(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match posted(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let view = backend.settings();
    let again = |status, words: &str| page(status, zone_page(backend, &view, Some(words)));
    let zone = match ZoneName::parse(form.get("zone").unwrap_or_default()) {
        Ok(zone) => zone,
        Err(reason) => return again(StatusCode::BAD_REQUEST, &strings::not_saved(&reason)),
    };
    match backend.change(SettingsChange::SetZone(zone)) {
        WebReply::Saved => {}
        WebReply::Invalid(reason) => {
            return again(StatusCode::BAD_REQUEST, &strings::not_saved(&reason));
        }
        _ => return again(StatusCode::SERVICE_UNAVAILABLE, not_saved()),
    }
    if let (None, Some(utc)) = (backend.status().clock, form.get("utc").and_then(parse_ms)) {
        let _ = backend.set_clock(utc);
    }
    see_other("/setup".to_string())
}

/// `POST /setup/networks`: `skip=1` leaves the list as it is, else `ssid` and `pass` are saved as
/// in Settings (an empty password keeps the saved one of the same name). The second value says the
/// step is passed. In setup mode a saved network is joined at once.
pub(crate) fn networks(request: &Request<'_>, backend: &dyn WebBackend) -> (Response, bool) {
    let form = match posted(request) {
        Ok(form) => form,
        Err(refusal) => return (refusal, false),
    };
    if form.get(strings::F_SKIP).is_some() {
        return (see_other("/setup".to_string()), true);
    }
    let view = backend.settings();
    let ssid = form.get("ssid").unwrap_or_default();
    let again = |status, words: &str| {
        let shown = networks_page(&view, Some((ssid, words)));
        (page(status, shown), false)
    };
    let input = match NetworkInput::parse(ssid, form.get("pass").unwrap_or_default()) {
        Ok(input) => input,
        Err(reason) => return again(StatusCode::BAD_REQUEST, &strings::not_saved(&reason)),
    };
    if view.is_full() && !view.has_network(input.ssid()) {
        let words = strings::not_saved(&Invalid::NetworksFull);
        return again(StatusCode::BAD_REQUEST, &words);
    }
    match backend.change(SettingsChange::SaveNetwork(input)) {
        WebReply::Saved if view.setup => (see_other("/setup/join".to_string()), true),
        WebReply::Saved => (see_other("/setup".to_string()), true),
        WebReply::Invalid(reason) => again(StatusCode::BAD_REQUEST, &strings::not_saved(&reason)),
        _ => again(StatusCode::SERVICE_UNAVAILABLE, not_saved()),
    }
}

/// `POST /setup/key`: `skip=1` passes the step, else `key` is checked and saved as in Settings.
/// The key is in no answer.
pub(crate) fn key(request: &Request<'_>, backend: &dyn WebBackend) -> (Response, bool) {
    let form = match posted(request) {
        Ok(form) => form,
        Err(refusal) => return (refusal, false),
    };
    if form.get(strings::F_SKIP).is_some() {
        return (see_other("/setup".to_string()), true);
    }
    let again = |status, words: &str| (page(status, first_run::key_step(Some(words))), false);
    let key = match validate_key(form.get("key").unwrap_or_default()) {
        Ok(key) => key,
        Err(reason) => return again(StatusCode::BAD_REQUEST, &strings::not_saved(&reason)),
    };
    match backend.change(SettingsChange::SetApiKey(key)) {
        WebReply::Saved => (see_other("/setup".to_string()), true),
        WebReply::Invalid(reason) => again(StatusCode::BAD_REQUEST, &strings::not_saved(&reason)),
        _ => again(StatusCode::SERVICE_UNAVAILABLE, not_saved()),
    }
}

/// The form of a step's post: a `POST` from this page.
fn posted(request: &Request<'_>) -> Result<crate::http::Form, Response> {
    if request.method() != Method::Post {
        return Err(not_allowed("POST"));
    }
    changing_form(request)
}

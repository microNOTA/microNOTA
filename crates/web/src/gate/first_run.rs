// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The gate while no page password exists: the page answers the password step and nothing else, the
//! API and the MCP server answer 403 `setup required`. The step's page is `GET /setup` (the route
//! table renders it from `nota_core::setup::step`), its form posts to `/setup/password`, which the
//! gate answers itself because it holds the clock a session needs: the first password is set and
//! the visitor is logged in with it, so the next step does not ask for it again. Every other path
//! goes to `/setup` (assets pass). It holds on the hotspot too (setup mode and fallback): the
//! hotspot's page leads into the same steps; the API stays 404 there.
//!
//! One worker at a time sets the first password (`Gate.first`): the second visitor sees the
//! password already set and goes on to the login. A password that could not be read is never
//! "no password" (`closed`). Nothing here holds or prints the password.

use nota_core::settings::SettingsChange;
use nota_core::setup::{gate_open, to_store, Facts, Step, Walk};
use nota_core::web::WebReply;

use super::*;
use crate::pages::first_run;
use crate::pages::password::Refusal as PasswordRefusal;
use crate::routes::first_run as steps;

/// The step page.
pub(crate) const SETUP: &str = "/setup";
/// The password step's form.
const SETUP_PASSWORD: &str = "/setup/password";
const SETUP_ZONE: &str = "/setup/zone";
const SETUP_NETWORKS: &str = "/setup/networks";
const SETUP_KEY: &str = "/setup/key";
/// The setup join's progress page: the networks step leads to it in setup mode.
const SETUP_JOIN: &str = "/setup/join";
const SETUP_REQUIRED: &[u8] = br#"{"error":"setup required"}"#;

/// Whether the first run must still set the password (an unreadable one is not that case).
pub(super) fn needs_password(backend: &dyn WebBackend) -> bool {
    !backend.password_unreadable() && !gate_open(&password_facts(backend))
}

/// The gate's first question is the password alone.
fn password_facts(backend: &dyn WebBackend) -> Facts {
    Facts {
        password: backend.password_set(),
        ..Facts::default()
    }
}

/// The API and MCP before the password: nothing but the way to the step.
pub(super) fn setup_required() -> Response {
    json(StatusCode::FORBIDDEN, SETUP_REQUIRED)
}

impl Gate {
    /// No password yet. `None`: an asset goes on to the routes. `Some`: the gate's answer.
    pub(super) fn first_run(
        &self,
        request: &Request<'_>,
        backend: &dyn WebBackend,
    ) -> Option<Response> {
        let path = request.path();
        match path {
            _ if assets::find(path).is_some() => None,
            SETUP if reads(request) => Some(steps::step_page(Step::Password, backend)),
            SETUP => Some(not_allowed("GET, HEAD")),
            SETUP_PASSWORD => Some(self.first_password(request, backend)),
            _ => Some(see_other(SETUP.to_string())),
        }
    }

    /// The page session's walk, begun at the first page load.
    pub(super) fn walk(&self, backend: &dyn WebBackend, view: &SettingsView) -> Walk {
        let mut walk = self.walk.lock().unwrap_or_else(PoisonError::into_inner);
        *walk.get_or_insert_with(|| Walk::begin(&steps::facts(backend, view)))
    }

    /// Writes `setup.done` once the password and the zone are set; `facts.done`
    /// follows a write that was saved. A failed write is tried again by the next request.
    fn settle(&self, backend: &dyn WebBackend, facts: &mut Facts) {
        if to_store(facts) && backend.change(SettingsChange::SetupDone) == WebReply::Saved {
            facts.done = true;
        }
    }

    /// A password exists and the visitor may go on. `None`: the request goes on to the routes
    /// (the first run is over, or it is an asset, the join's progress or the password step's
    /// `already`). `Some`: the step's page, a post to it, or the way back to `/setup`.
    pub(super) fn steps(
        &self,
        request: &Request<'_>,
        backend: &dyn WebBackend,
        view: &SettingsView,
        walk: &Walk,
    ) -> Option<Response> {
        let path = request.path();
        // an unreadable password is no step: nobody may set one over it
        if self.open || backend.password_unreadable() || assets::find(path).is_some() {
            return None;
        }
        let mut facts = steps::facts(backend, view);
        self.settle(backend, &mut facts);
        let step = steps::current(backend, &mut facts, walk);
        if step == Step::Finished {
            return None;
        }
        match path {
            SETUP if reads(request) => Some(steps::step_page(step, backend)),
            SETUP => Some(not_allowed("GET, HEAD")),
            SETUP_ZONE if step == Step::Zone => {
                let answer = steps::zone(request, backend);
                self.settle(backend, &mut steps::facts(backend, &backend.settings()));
                Some(answer)
            }
            SETUP_NETWORKS if step == Step::Networks => {
                Some(self.passing(steps::networks(request, backend), Walk::pass_networks))
            }
            SETUP_KEY if step == Step::Key => {
                Some(self.passing(steps::key(request, backend), Walk::pass_key))
            }
            SETUP_PASSWORD | SETUP_JOIN => None,
            _ => Some(see_other(SETUP.to_string())),
        }
    }

    /// The answer of a step's post; the walk passes the step when the post says so.
    fn passing(&self, (answer, passed): (Response, bool), mark: fn(&mut Walk)) -> Response {
        if passed {
            let mut walk = self.walk.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(walk) = walk.as_mut() {
                mark(walk);
            }
        }
        answer
    }

    /// `POST /setup/password` (`password`, `again`): the first password, then a session.
    fn first_password(&self, request: &Request<'_>, backend: &dyn WebBackend) -> Response {
        if request.method() != Method::Post {
            return not_allowed("POST");
        }
        if !may_change(request.head()) {
            return forbidden();
        }
        let form = match request.form() {
            Ok(form) => form,
            Err(reject) => return rejected(reject),
        };
        let _turn = self.first.lock().unwrap_or_else(PoisonError::into_inner);
        if backend.password_set() {
            return see_other("/".to_string());
        }
        let new = form.get(strings::F_PW_NEW).unwrap_or_default();
        if form.get(strings::F_PW_AGAIN) != Some(new) {
            return step_page(StatusCode::BAD_REQUEST, PasswordRefusal::Mismatch);
        }
        match backend.set_password(new) {
            Ok(()) => {
                self.settle(backend, &mut steps::facts(backend, &backend.settings()));
                self.logged_in_to(backend)
            }
            Err(reason @ AuthError::Password(_)) => {
                step_page(StatusCode::BAD_REQUEST, PasswordRefusal::Password(reason))
            }
            Err(reason) => step_page(
                StatusCode::SERVICE_UNAVAILABLE,
                PasswordRefusal::Password(reason),
            ),
        }
    }

    /// The password is set: on to the next step with a session (the login, if none can be opened).
    fn logged_in_to(&self, backend: &dyn WebBackend) -> Response {
        match backend.open_session(self.now()) {
            Some(cookie) => see_other(SETUP.to_string())
                .header("Set-Cookie", format!("{COOKIE}={cookie}; {COOKIE_ATTRS}")),
            None => see_other("/login".to_string()),
        }
    }
}

fn step_page(status: StatusCode, refusal: PasswordRefusal<'_>) -> Response {
    page(status, first_run::password_step(Some(refusal)))
}

fn reads(request: &Request<'_>) -> bool {
    matches!(request.method(), Method::Get | Method::Head)
}

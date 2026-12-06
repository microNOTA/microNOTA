// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The gate every request passes after the `Host` check and before the routes: who may reach the
//! page and the API.
//!
//! - **No password yet (`first_run`):** the page is the password step and the API and MCP
//!   are 403 `setup required` (404 off the home network); everything below holds once one exists.
//! - **The steps after it (`first_run::Gate::steps`):** past the login every page but the
//!   step's own is held at `/setup` until the zone, networks and key steps are passed.
//! - **Setup mode:** no login applies; the API is off (404).
//! - **The hotspot fallback:** `/api/…` and `/mcp` answer 404 before any token is looked at; the
//!   page asks for the password when one is set.
//! - **The home network:** `/api/…` and `/mcp` need a bearer token (401 with `WWW-Authenticate:
//!   Bearer`, 429 with `Retry-After` while the token lockout waits), also with no password; the
//!   page needs a `nota_s` cookie of an open session when a password is set, else the login form
//!   (assets and the form pass).
//! - **A password that could not be read** keeps the page closed (fail closed).
//!
//! The two lockouts (logins, tokens) are shared by every client and live in RAM here; the
//! sessions and the password live in the backend, which ends every session when the password
//! changes. The slow password check runs outside the lock; two workers can therefore both pass
//! the lockout for their try before either fails (one extra try at most). Nothing here logs a
//! password, a token or a cookie.
//!
//! `Gate::check(&Request, &dyn WebBackend) -> Option<Response>` runs between the `Host` check and
//! `routes::respond` (`Service.gate`, `Service::with_clock`): setup has no password, the API
//! answers 404 on the hotspot before any token, bearer tokens give 401/429 (`Retry-After`) with two
//! `Lockout`s, then the `nota_s` cookie or `/login` (`POST /login`, `/logout`); an unreadable
//! password closes the page (503). `Service::with_open_gate` (cfg `fake`) is the developer tools'
//! ready device: no first-run step. `WebBackend::{password_unreadable, open_session, session_open,
//! close_session}`: sessions live in `AuthCell` and end with a password change.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use nota_core::auth::{AuthError, Locked, Lockout};
use nota_core::connect::Kind;
use nota_core::format::fmt_clock;
use nota_core::setup::Walk;
use nota_core::time::{Millis, UnixSecs};

use crate::assets;
use crate::backend::{SettingsView, WebBackend};
use crate::guard::may_change;
use crate::http::{percent_encode, Body, Method, Request, Response, StatusCode};
use crate::pages::login::{self, Refusal};
use crate::pages::strings;
use crate::routes::{forbidden, not_allowed, not_found, page, rejected, see_other};

/// The session cookie: 32 hex digits, no `Secure` (plain HTTP).
const COOKIE: &str = "nota_s";
const COOKIE_ATTRS: &str = "HttpOnly; SameSite=Strict; Path=/";
const JSON: &str = "application/json";
const UNAUTHORISED: &[u8] = br#"{"error":"unauthorised"}"#;
const LOCKED: &[u8] = br#"{"error":"locked"}"#;
/// The longest `next` the login form carries back.
const NEXT_MAX: usize = 512;

/// Where the page is served from, for the gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Setup,
    Hotspot,
    Home,
}

impl Reach {
    fn of(view: &SettingsView) -> Reach {
        if view.setup {
            Reach::Setup
        } else if view.joined.is_some() {
            Reach::Home
        } else {
            Reach::Hotspot
        }
    }
}

#[derive(Debug, Default)]
struct Locks {
    logins: Lockout,
    tokens: Lockout,
}

/// The gate of one web mode; a new one starts with zero failures and no session.
pub struct Gate {
    clock: Box<dyn Fn() -> Millis + Send + Sync>,
    locks: Mutex<Locks>,
    /// One visitor sets the first password at a time (`first_run`).
    first: Mutex<()>,
    /// What this page session has passed of the first run's steps, begun at the first page load;
    /// lost with the gate, that is with the web mode.
    walk: Mutex<Option<Walk>>,
    /// The developer tools' fakes: no first-run password step (`Service::with_open_gate`).
    open: bool,
}

impl Gate {
    /// Time from the monotonic clock, counted from now.
    pub fn new() -> Gate {
        let start = Instant::now();
        Gate::with_clock(move || {
            Millis::new(u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX))
        })
    }

    /// Time from `clock`, monotonic milliseconds (a test moves it by hand).
    pub fn with_clock(clock: impl Fn() -> Millis + Send + Sync + 'static) -> Gate {
        Gate {
            clock: Box::new(clock),
            locks: Mutex::new(Locks::default()),
            first: Mutex::new(()),
            walk: Mutex::new(None),
            open: false,
        }
    }

    /// A gate that never asks for the first password: the dev server's and the desk's fake device
    /// is a ready one (`--first-run` shows the steps). Not in a product build.
    #[cfg(any(test, feature = "fake"))]
    pub fn open(mut self) -> Gate {
        self.open = true;
        self
    }

    /// Whether the first run's password step closes the page and the API now.
    fn first_run_closed(&self, backend: &dyn WebBackend) -> bool {
        !(cfg!(any(test, feature = "fake")) && self.open) && first_run::needs_password(backend)
    }

    fn now(&self) -> Millis {
        (self.clock)()
    }

    fn locks(&self) -> MutexGuard<'_, Locks> {
        self.locks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `None`: the request goes on to the routes. `Some`: the gate's answer.
    pub fn check(&self, request: &Request<'_>, backend: &dyn WebBackend) -> Option<Response> {
        let path = request.path();
        let view = backend.settings();
        let reach = Reach::of(&view);
        if is_api(path) {
            return match reach {
                Reach::Home if self.first_run_closed(backend) => Some(first_run::setup_required()),
                Reach::Home => self.bearer(request, backend),
                Reach::Setup | Reach::Hotspot => Some(not_found()),
            };
        }
        let walk = self.walk(backend, &view);
        if self.first_run_closed(backend) {
            return self.first_run(request, backend);
        }
        self.admit(request, backend, reach)
            .or_else(|| self.steps(request, backend, &view, &walk))
    }

    /// Who may go on once a password exists (or the developer tools' gate is open): `None` lets
    /// the request on to the first run's steps and the routes.
    fn admit(
        &self,
        request: &Request<'_>,
        backend: &dyn WebBackend,
        reach: Reach,
    ) -> Option<Response> {
        let path = request.path();
        if reach == Reach::Setup {
            return without_password(path);
        }
        if backend.password_unreadable() {
            return (assets::find(path).is_none()).then(closed);
        }
        if !backend.password_set() {
            // only the developer tools' open gate gets here (`first_run_closed`)
            return without_password(path);
        }
        if assets::find(path).is_some() || is_back(request) {
            return None;
        }
        match path {
            "/login" => Some(self.login(request, backend)),
            "/logout" => Some(logout(request, backend)),
            _ if logged_in(request, backend) => None,
            _ => Some(to_login(request)),
        }
    }

    /// The bearer check of an API request: a token that was presented
    /// and is wrong counts as a failure; a request with none does not.
    fn bearer(&self, request: &Request<'_>, backend: &dyn WebBackend) -> Option<Response> {
        if let Err(locked) = self.locks().tokens.check(self.now()) {
            return Some(too_many(locked));
        }
        let Some(token) = bearer_of(request) else {
            return Some(unauthorised());
        };
        if let Some(scope) = backend.token_scope(token) {
            self.locks().tokens.success();
            request.set_scope(scope);
            return None;
        }
        let now = self.now();
        let mut locks = self.locks();
        locks.tokens.failure(now);
        Some(match locks.tokens.check(now) {
            Err(locked) => too_many(locked),
            Ok(()) => unauthorised(),
        })
    }

    fn login(&self, request: &Request<'_>, backend: &dyn WebBackend) -> Response {
        match request.method() {
            Method::Get | Method::Head => login_form(request, backend),
            Method::Post => self.try_login(request, backend),
            Method::Other => not_allowed("GET, HEAD, POST"),
        }
    }

    /// `POST /login`: one try at the password, judged unless the wait is on.
    fn try_login(&self, request: &Request<'_>, backend: &dyn WebBackend) -> Response {
        if !may_change(request.head()) {
            return forbidden();
        }
        let form = match request.form() {
            Ok(form) => form,
            Err(reject) => return rejected(reject),
        };
        let next = form.get(strings::F_NEXT).and_then(safe_next);
        if let Err(locked) = self.locks().logins.check(self.now()) {
            return refused(backend, next, locked);
        }
        let password = form.get(strings::F_PASSWORD).unwrap_or_default();
        if !backend.check_password(password) {
            let now = self.now();
            let mut locks = self.locks();
            locks.logins.failure(now);
            let locked = locks.logins.check(now).err();
            drop(locks);
            return match locked {
                Some(locked) => refused(backend, next, locked),
                None => form_page(StatusCode::UNAUTHORIZED, next, Refusal::Wrong),
            };
        }
        self.locks().logins.success();
        match backend.open_session(self.now()) {
            Some(cookie) => see_other(next.unwrap_or("/").to_string())
                .header("Set-Cookie", format!("{COOKIE}={cookie}; {COOKIE_ATTRS}")),
            None => form_page(StatusCode::SERVICE_UNAVAILABLE, next, Refusal::Failed),
        }
    }
}

impl Default for Gate {
    fn default() -> Gate {
        Gate::new()
    }
}

/// Whether a path belongs to the API or the MCP server.
fn is_api(path: &str) -> bool {
    path == "/api" || path.starts_with("/api/") || path == "/mcp" || path.starts_with("/mcp/")
}

/// The page a provider's sign-in comes back to: a read, fixed, with nothing in it; the
/// login cookie does not come with a navigation from another site, and the post that carries the
/// code is behind the gate.
fn is_back(request: &Request<'_>) -> bool {
    Kind::any_oauth_offered()
        && request.path() == "/connect/back"
        && matches!(request.method(), Method::Get | Method::Head)
}

/// In setup mode the login has nothing to do.
fn without_password(path: &str) -> Option<Response> {
    matches!(path, "/login" | "/logout").then(|| see_other("/".to_string()))
}

fn closed() -> Response {
    page(StatusCode::SERVICE_UNAVAILABLE, login::closed())
}

fn form_page(status: StatusCode, next: Option<&str>, refusal: Refusal) -> Response {
    page(status, login::page(next, Some(&refusal)))
}

/// `GET /login`: the form, or the way on for a browser that is logged in already.
fn login_form(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let next = request.query().get(strings::F_NEXT).and_then(safe_next);
    if logged_in(request, backend) {
        return see_other(next.unwrap_or("/").to_string());
    }
    page(StatusCode::OK, login::page(next, None))
}

/// The login form again for a try the wait refused or a failure that started it.
fn refused(backend: &dyn WebBackend, next: Option<&str>, locked: Locked) -> Response {
    let text = locked_text(backend, locked);
    form_page(StatusCode::TOO_MANY_REQUESTS, next, Refusal::Locked(text))
        .header("Retry-After", retry_after(locked))
}

/// "Try again after 14:37" when the clock is set, else the minutes left.
fn locked_text(backend: &dyn WebBackend, locked: Locked) -> String {
    let secs = i64::try_from(locked.remaining.get().div_ceil(1000)).unwrap_or(i64::MAX);
    let until = backend
        .status()
        .clock
        .and_then(|now| {
            let at = UnixSecs::new(now.get().saturating_add(secs));
            backend.settings().tz().local_from_utc(at)
        })
        .map(|local| fmt_clock(&local));
    strings::login_locked(until.as_deref(), locked.remaining.get().div_ceil(60_000))
}

fn retry_after(locked: Locked) -> String {
    locked.remaining.get().div_ceil(1000).to_string()
}

/// `POST /logout`: the session ends, here and in the cookie.
fn logout(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    if request.method() != Method::Post {
        return not_allowed("POST");
    }
    if !may_change(request.head()) {
        return forbidden();
    }
    if let Some(cookie) = cookie_of(request) {
        backend.close_session(cookie);
    }
    see_other("/login".to_string()).header(
        "Set-Cookie",
        format!("{COOKIE}=; Max-Age=0; {COOKIE_ATTRS}"),
    )
}

fn logged_in(request: &Request<'_>, backend: &dyn WebBackend) -> bool {
    cookie_of(request).is_some_and(|cookie| backend.session_open(cookie))
}

/// A page without a login goes to the form; a read comes back to where it was.
fn to_login(request: &Request<'_>) -> Response {
    let target = request.head().target();
    let back = matches!(request.method(), Method::Get | Method::Head)
        .then(|| safe_next(target))
        .flatten();
    see_other(match back {
        Some(next) => format!("/login?{}={}", strings::F_NEXT, percent_encode(next)),
        None => "/login".to_string(),
    })
}

/// `next` of the login: a path on this device, never another site (no `//`, no `\`, no control
/// character, not the login itself).
fn safe_next(text: &str) -> Option<&str> {
    let ok = text.starts_with('/')
        && !text.starts_with("//")
        && text.len() <= NEXT_MAX
        && !text.contains('\\')
        && !text.chars().any(char::is_control)
        && !text.starts_with("/login")
        && !text.starts_with("/logout");
    ok.then_some(text)
}

/// The value of the session cookie, if the `Cookie` header has one.
fn cookie_of<'a>(request: &Request<'a>) -> Option<&'a str> {
    request.header("cookie")?.split(';').find_map(|pair| {
        let (name, value) = pair.trim().split_once('=')?;
        (name == COOKIE).then_some(value)
    })
}

/// The token of `Authorization: Bearer <token>`.
fn bearer_of<'a>(request: &Request<'a>) -> Option<&'a str> {
    let (scheme, token) = request.header("authorization")?.split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

fn json(status: StatusCode, body: &'static [u8]) -> Response {
    Response::new(status)
        .header("Content-Type", JSON)
        .header("Cache-Control", "no-store")
        .body(Body::Static(body))
}

fn unauthorised() -> Response {
    json(StatusCode::UNAUTHORIZED, UNAUTHORISED).header("WWW-Authenticate", "Bearer")
}

fn too_many(locked: Locked) -> Response {
    json(StatusCode::TOO_MANY_REQUESTS, LOCKED).header("Retry-After", retry_after(locked))
}

mod first_run;
#[cfg(test)]
mod first_run_tests;
#[cfg(test)]
mod secrecy_tests;
#[cfg(test)]
mod steps_tests;
#[cfg(test)]
mod tests;

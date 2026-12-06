// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Google's token and revoke endpoints, the Calendar API and the Tasks API at the HTTP level:
//! [`FakeGoogle`] is a `conv::Transport` that answers the requests of `connect::google` and of the token calls as Google
//! documents them, from the reference pages of `calendarList.list`, `events.{list, get, insert, patch, delete}`, `tasklists.*`,
//! `tasks.*` and the OAuth 2.0 endpoints. **Provisional until real recordings confirm them: every shape below is the fake's reading of
//! those pages**; where the pages are silent the fake says what it chose in this text.
//!
//! **Hosts** (port 443, `FakeGoogle::new(token, api, tasks)`; the constants are [`TOKEN_HOST`], [`API_HOST`], [`TASKS_HOST`]):
//! `oauth2.googleapis.com` serves `/token` and `/revoke`; `www.googleapis.com` serves `/calendar/v3/…` and, unless
//! `set_tasks_on_api(false)`, `/tasks/v1/…`; `tasks.googleapis.com` serves `/tasks/v1/…` unless `set_tasks_on_tasks_host(false)`
//! (which host Tasks answers on is not settled). Any other host does not resolve; a path a host does not serve is
//! Google's HTML `404` page, not JSON. A request to an API host with `Auth::None`, after [`FakeGoogle::expire_access`] (or after
//! `set_access_requests(n)` requests) or after [`FakeGoogle::revoke_grants`] is `401 UNAUTHENTICATED` (`authError`); a token
//! whose granted `scope` lacks the one a call needs is `403 insufficientPermissions`.
//!
//! **Token endpoint** (`token`): `POST /token`, `application/x-www-form-urlencoded`, `Auth::None`; `client_id` the registered one
//! (else `401 invalid_client`); with a registered secret (`set_client(id, Some(secret))`) a request without `client_secret` is
//! `400 invalid_request` "client_secret is missing." and a wrong one `401 invalid_client`, with none registered a secret that is
//! sent is ignored (a test reads it from the record). `grant_type=authorization_code` needs `code` (one use, from
//! [`FakeGoogle::authorize`]), the same `redirect_uri` (`redirect_uri_mismatch`) and, when the authorize had a challenge, a
//! `code_verifier` (S256; `invalid_grant` "Missing code verifier." / "Invalid code verifier."); `grant_type=refresh_token` needs
//! `refresh_token`. The answer is `{access_token, expires_in: 3599, scope, token_type, refresh_token?, id_token?}`: a refresh
//! token only for an authorize with `access_type=offline` and **never in the answer to a refresh** ([`Rotation::Never`], Google's
//! way; `Strict` and `Lenient` model a rotating server), an `id_token` only with `openid` in the scope (claims `iss`, `aud`,
//! `sub`, and `email`, `email_verified` with the `email` scope). Errors are Google's `{error, error_description}` with 400
//! (`invalid_grant` with "Bad Request" for an unknown or used code or token and "Token has been expired or revoked." for one
//! that was revoked, `invalid_request`, `redirect_uri_mismatch`, `unsupported_grant_type`) or 401 (`invalid_client`).
//!
//! **Revoke endpoint** (`revoke`): `POST /revoke`, a form with `token=`; a live refresh token (or the live access token) ends
//! the grant with every token of it and answers `200` with an empty body; any other token is `400 invalid_token` "Token expired or
//! revoked". [`FakeGoogle::revoke_grants`] is the user taking the access back in their account (a test-mode grant expiring).
//!
//! **Calendar** (`/calendar/v3`; calendar ids are percent-encoded in a path, `primary` is the primary calendar):
//! * `GET users/me/calendarList` → `{kind, etag, items: [{kind, id, summary, timeZone, accessRole, primary?, hidden?, deleted?,
//!   defaultReminders, …}]}`; `minAccessRole`, `showHidden`, `showDeleted`, `maxResults` (default 100, at most 250), `pageToken`.
//!   `GET users/me/calendarList/{id}` is one entry.
//! * `GET calendars/{id}/events`: `singleEvents` (the fake holds series only as their instances, so a calendar with a series
//!   must be asked with `singleEvents=true`: otherwise `400`), `timeMin` (exclusive bound of an event's **end**) and `timeMax`
//!   (exclusive bound of its **start**), both RFC 3339 **with an offset** (`400` without; `timeRangeEmpty` when `timeMax` is not
//!   after `timeMin`), `updatedMin` (RFC 3339 with an offset; an event with `updated >= updatedMin`; **cancelled events are
//!   always included when it is given, whatever `showDeleted` says**), `showDeleted` (cancelled events as `{kind, etag, id,
//!   status: "cancelled"}` plus `recurringEventId` and `originalStartTime` for an instance; a cancelled event is matched against
//!   the window by the times it had), `orderBy` (`startTime` only with `singleEvents=true`, or `updated`), `timeZone`, `maxResults`
//!   (default 250, at most 2500), `pageToken`, `fields`, and `syncToken`: **not combined with `timeMin`, `timeMax`, `updatedMin`
//!   or `orderBy`** (`400`); a list without them ends with `nextSyncToken`, a request with one lists what changed since, cancelled
//!   events included, and a token older than [`FakeGoogle::expire_sync_tokens`] is `410 fullSyncRequired`. A list of
//!   `updatedMin` older than [`FakeGoogle::forget_before`] is `410 updatedMinTooLongAgo`. Pages may be empty with a
//!   `nextPageToken` (`set_empty_pages`). An event is `{kind, etag, id, status, htmlLink, created, updated, summary?,
//!   description?, location?, creator, organizer, start, end, recurringEventId?, originalStartTime?, iCalUID, sequence,
//!   attendees?, reminders, eventType}`: empty texts are left out, a timed `start` is `{dateTime: "2026-11-20T09:00:00+01:00",
//!   timeZone}` in the zone it was made in (the `timeZone` parameter converts), a whole day `{date}`.
//! * `POST calendars/{id}/events` (`200` + the event): `id` = the client's own (5 to 1 024 characters of `0-9a-v`, else `400
//!   invalid`; **any id the calendar holds, a cancelled event's included, is `409 duplicate`** "The requested identifier already
//!   exists."), `summary`, `description`, `location`, `start`, `end` (`{date}` or `{dateTime, timeZone?}`; a local time needs a
//!   `timeZone` or `400 required`; an end before the start `400 timeRangeEmpty`), `reminders {useDefault, overrides:[{method:
//!   popup|email, minutes}]}`, `attendees`; a name the resource does not have (and `recurrence`) is `400`.
//! * `GET|PATCH|DELETE calendars/{id}/events/{eid}`: `PATCH` replaces the fields it names and clears one set to `null`, keeping the
//!   rest (attendees, reminders, …); `If-Match: "<etag>"` that is not the current one is `412 conditionNotMet`; `DELETE` is `204`
//!   with no body and leaves a cancelled tombstone that keeps the id; a `GET` of a cancelled event is `200` in the short form, a
//!   `PATCH` or `DELETE` of one is `410 deleted`; an unknown id is `404 notFound`; a calendar the user cannot write (`accessRole`
//!   reader or below) is `403 forbidden`; an instance (`<master>_<start>`) is an event of its own, a `PATCH` keeps its id and
//!   its `recurringEventId`, a `DELETE` cancels it. No request body of another type than `application/json` (`415`), over
//!   `set_item_max` (`413`), or unparsable (`400`).
//!
//! **Tasks** (`/tasks/v1`; both hosts as above):
//! * `GET users/@me/lists` (`maxResults` default 20, at most 100, `pageToken`) → `{kind, etag, items: [{kind, id, etag, title,
//!   updated, selfLink}]}`; `POST users/@me/lists {title}`; `GET|PATCH|DELETE users/@me/lists/{id}` (`204`, the default list is
//!   not protected).
//! * `GET lists/{list}/tasks`: `updatedMin` (RFC 3339 with an offset; `task.updated >= updatedMin`), `showCompleted` (default
//!   true), `showDeleted` (default false: a deleted task is listed with `deleted: true` and its fields), `showHidden` (default
//!   false: a task completed in a first-party client is `hidden: true`, and is listed only with it), `maxResults`, `pageToken`,
//!   `fields`; `dueMin`, `dueMax`, `completedMin`, `completedMax` and `showAssigned` are not modelled (`400`).
//! * `POST lists/{list}/tasks` (`200` + the task; `parent` and `previous` as query): **no client id** (an `id` in the body is
//!   ignored; the same body twice is two tasks), `title` (at most `set_title_max`, 1 024 characters), `notes` (at most 8 192),
//!   `status` (`needsAction` or `completed`; becoming completed sets `completed`, leaving it clears it), `due` (RFC 3339: the
//!   **date part is kept** and the time dropped: it reads back as `YYYY-MM-DDT00:00:00.000Z`; a bare date is `400`). A task has
//!   no priority, tags or reminders. `notes` and `due` are left out when empty.
//! * `GET|PATCH|DELETE lists/{list}/tasks/{id}`: a `GET` of a deleted task is `200` with `deleted: true`, a `PATCH` or `DELETE`
//!   of one `404 notFound`; `DELETE` is `204`; `If-Match` as above. `move` and `clear` are not modelled (`404`).
//!
//! Every query parameter that is not modelled is `400 Unknown name … Cannot bind query parameter` (so a typo in a request is a
//! failing test); the system parameters `fields`, `alt`, `prettyPrint`, `quotaUser`, `key` and `access_token` are accepted (a test
//! checks that no request carries `access_token` or `key`). Errors have Google's `{"error": {"code", "message", "errors": [{"message",
//! "domain", "reason"}]}}`.
//!
//! **What a request can meet** ([`Fault`], one script per [`Target`], then `set_down`, then the server itself): a status with
//! Google's error body, `403 rateLimitExceeded` / `userRateLimitExceeded` and `429` / `503` with or without `Retry-After`, a body
//! of the script's own, a redirect, a carrier failure before anything happens (`Fail`), the same after the server applied the
//! request (`Lost`), an answer cut in the middle, a valid page over `K_CONN_BODY_MAX`, a `200` that is a sign-in page, an
//! OAuth error. Every request is kept as a [`Sent`] (host, verb, path, typed headers, body, how it ended).
//!
//! `wire` holds dates, forms and escapes (its own code on purpose), `store` the calendars, lists and the other user's side
//! (`add_calendar`, `add_event`, `add_series`, `edit_event`, `remove_event`, `add_list`, `add_task`, `edit_task`,
//! `remove_task`), `json` the shapes and the reading of bodies, `page` the paging, `fields` the partial responses, `calendar` and
//! `tasks` the endpoints, `token` the sign-in.

use std::collections::{BTreeMap, VecDeque};

use nota_core::connect::conv::{
    Answer, Auth, Flow, Head, HeaderName, Host, Request, Transport, Verb,
};
use nota_core::params::{K_CONN_BODY_MAX, K_CONN_ITEM_MAX, K_CONN_PIECE};
use nota_core::transcribe::answer::NetKind;
use nota_core::Millis;
use serde_json::{json, Value};

mod calendar;
mod fields;
mod json;
mod page;
mod store;
mod tasks;
mod token;
mod wire;

#[cfg(test)]
mod tests;

pub use store::{Event, Role, Series, Task};
pub use token::Rotation;

use store::{Cal, Events, Slot, TaskList};

pub const TOKEN_HOST: &str = "oauth2.googleapis.com";
pub const API_HOST: &str = "www.googleapis.com";
pub const TASKS_HOST: &str = "tasks.googleapis.com";

/// What an address names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// `oauth2.googleapis.com/token`.
    Token,
    /// `oauth2.googleapis.com/revoke`.
    Revoke,
    /// `GET calendar/v3/users/me/calendarList`.
    CalendarList,
    /// `GET calendar/v3/users/me/calendarList/{id}`.
    CalendarEntry,
    /// `GET` (list) or `POST` (insert) `calendar/v3/calendars/{id}/events`.
    Events,
    /// `calendar/v3/calendars/{id}/events/{eid}`.
    Event,
    TaskLists,
    TaskList,
    /// `GET` (list) or `POST` (insert) `tasks/v1/lists/{list}/tasks`.
    Tasks,
    Task,
    Unknown,
}

impl Route {
    pub fn is_calendar(self) -> bool {
        matches!(
            self,
            Route::CalendarList | Route::CalendarEntry | Route::Events | Route::Event
        )
    }

    pub fn is_tasks(self) -> bool {
        matches!(
            self,
            Route::TaskLists | Route::TaskList | Route::Tasks | Route::Task
        )
    }
}

/// What the fake does with `fields`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Select {
    Honour,
    /// The mask is left out of the answer's thinking: every property comes back.
    Ignore,
    /// `400`.
    Refuse,
}

/// Which requests a script is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Any,
    /// The sign-in host (token and revoke).
    Token,
    /// Both API hosts.
    Api,
    /// The Calendar API.
    Calendar,
    /// The Tasks API.
    Tasks,
    Route(Route),
    Verb(Verb),
    VerbRoute(Verb, Route),
    /// The path (percent-decoded, without its query) starts with this.
    Path(String),
}

/// What happens to a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// The server answers as it would (a way to let some requests of a script through).
    Ok,
    /// This status with Google's error body (`401 authError`, `403 forbidden`, `404 notFound`, `409 duplicate`, `410 deleted`,
    /// `412 conditionNotMet`, `500 backendError`, …); nothing is applied. On the sign-in host the body is empty.
    Status(u16),
    /// This status with this error `reason` in Google's error body.
    Error { status: u16, reason: String },
    /// `403` or `429` or `503` with this `reason` and, if given, `Retry-After` in seconds.
    Throttled {
        status: u16,
        reason: String,
        retry_after: Option<u32>,
    },
    /// This status and body, nothing applied (a captive portal's page, an error document).
    Body { status: u16, body: String },
    /// A redirect with its `Location`.
    Redirect { status: u16, location: String },
    /// An answer of the token endpoint's shape: `{error, error_description}`.
    OAuth {
        status: u16,
        error: String,
        description: String,
    },
    /// The carrier fails before the server sees the request (DNS, TLS, connect, timeout).
    Fail(NetKind),
    /// The server applies the request and the answer is lost (`NetKind::Lost`).
    Lost,
    /// The server answers, and the connection breaks after this many bytes of the body.
    Cut(usize),
    /// A `200` page of valid JSON of more than `K_CONN_BODY_MAX` bytes.
    Oversized,
    /// A `200` whose body is not JSON (a sign-in page).
    Garbage,
}

impl Fault {
    /// This fault after `delay` instead of the server's `think_time`.
    pub fn after(self, delay: Millis) -> Late {
        Late {
            fault: self,
            after: Some(delay),
        }
    }

    /// An error of the token endpoint: `invalid_client` is 401, the others 400.
    pub fn oauth(error: &str, description: &str) -> Fault {
        Fault::OAuth {
            status: if error == "invalid_client" { 401 } else { 400 },
            error: error.to_owned(),
            description: description.to_owned(),
        }
    }

    /// `403 rateLimitExceeded`, the Calendar API's usual throttle, with no `Retry-After`.
    pub fn rate_limited() -> Fault {
        Fault::Throttled {
            status: 403,
            reason: "rateLimitExceeded".to_owned(),
            retry_after: None,
        }
    }

    /// `403 userRateLimitExceeded`.
    pub fn user_rate_limited() -> Fault {
        Fault::Throttled {
            status: 403,
            reason: "userRateLimitExceeded".to_owned(),
            retry_after: None,
        }
    }

    /// `429` with a `Retry-After`.
    pub fn too_many(retry_after: u32) -> Fault {
        Fault::Throttled {
            status: 429,
            reason: "rateLimitExceeded".to_owned(),
            retry_after: Some(retry_after),
        }
    }

    /// `503 backendError`, optionally with a `Retry-After`.
    pub fn unavailable(retry_after: Option<u32>) -> Fault {
        Fault::Throttled {
            status: 503,
            reason: "backendError".to_owned(),
            retry_after,
        }
    }

    /// `410 fullSyncRequired`.
    pub fn full_sync_required() -> Fault {
        Fault::Error {
            status: 410,
            reason: "fullSyncRequired".to_owned(),
        }
    }
}

/// One scripted fault and, where it differs from the server's `think_time`, its delay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Late {
    pub fault: Fault,
    pub after: Option<Millis>,
}

impl From<Fault> for Late {
    fn from(fault: Fault) -> Late {
        Late { fault, after: None }
    }
}

/// One request the server got.
#[derive(Clone)]
pub struct Sent {
    pub verb: Verb,
    pub host: Host,
    pub auth: Auth,
    pub route: Route,
    /// As sent (percent-encoded, with its query).
    pub path: String,
    pub headers: Vec<(HeaderName, String)>,
    body: Vec<u8>,
    /// The status of the answer; `None` when the request failed before one.
    pub status: Option<u16>,
    /// The carrier failure it ended in, if any.
    pub failed: Option<NetKind>,
    /// Body bytes handed to the answer.
    pub delivered: usize,
    /// The delay of the answer on the virtual clock.
    pub after: Millis,
}

impl std::fmt::Debug for Sent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Sent({} {:?} {:?}, status {:?}, body {} B)",
            self.verb.name(),
            self.route,
            self.auth,
            self.status,
            self.body.len()
        )
    }
}

impl Sent {
    pub fn header(&self, name: HeaderName) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }

    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The body as JSON, when it is.
    pub fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }

    /// The body as a form (`+` is a space).
    pub fn form(&self) -> Vec<(String, String)> {
        wire::pairs(&self.body_text(), true)
    }

    pub fn form_get(&self, name: &str) -> Option<String> {
        wire::pair(&self.form(), name).map(str::to_owned)
    }

    /// The path's query as pairs (names and values percent-decoded).
    pub fn query(&self) -> Vec<(String, String)> {
        self.path
            .split_once('?')
            .map(|(_, q)| wire::pairs(q, false))
            .unwrap_or_default()
    }

    pub fn query_get(&self, name: &str) -> Option<String> {
        wire::pair(&self.query(), name).map(str::to_owned)
    }

    /// The path, percent-decoded and without its query.
    pub fn decoded_path(&self) -> String {
        wire::decode(self.path.split('?').next().unwrap_or_default(), false)
    }

    /// The path's segments, each percent-decoded (a calendar id with `@` and `#` is one).
    pub fn segments(&self) -> Vec<String> {
        segments_of(self.path.split('?').next().unwrap_or_default())
    }

    fn matches(&self, target: &Target, token: &Host) -> bool {
        match target {
            Target::Any => true,
            Target::Token => self.host == *token,
            Target::Api => self.host != *token,
            Target::Calendar => self.route.is_calendar(),
            Target::Tasks => self.route.is_tasks(),
            Target::Route(r) => self.route == *r,
            Target::Verb(v) => self.verb == *v,
            Target::VerbRoute(v, r) => self.verb == *v && self.route == *r,
            Target::Path(p) => self.decoded_path().starts_with(p.as_str()),
        }
    }
}

/// An answer before it is handed out.
pub(super) struct Out {
    pub status: u16,
    pub etag: Option<String>,
    pub location: Option<String>,
    pub retry_after: Option<u32>,
    pub body: String,
}

impl Out {
    pub fn status(status: u16) -> Out {
        Out {
            status,
            etag: None,
            location: None,
            retry_after: None,
            body: String::new(),
        }
    }

    pub fn json(status: u16, body: &Value) -> Out {
        Out {
            body: body.to_string(),
            ..Out::status(status)
        }
    }
}

/// Google's error body.
pub(super) fn gerr(status: u16, reason: &str, message: &str) -> Out {
    let mut body = json!({"error": {
        "code": status,
        "message": message,
        "errors": [{"message": message, "domain": "global", "reason": reason}],
    }});
    if status == 401 {
        body["error"]["errors"][0]["location"] = json!("Authorization");
        body["error"]["errors"][0]["locationType"] = json!("header");
        body["error"]["status"] = json!("UNAUTHENTICATED");
    }
    Out::json(status, &body)
}

pub(super) fn invalid(message: &str) -> Out {
    gerr(400, "invalid", message)
}

pub(super) fn required(message: &str) -> Out {
    gerr(400, "required", message)
}

pub(super) fn not_found() -> Out {
    gerr(404, "notFound", "Not Found")
}

/// A `true` or `false` query parameter.
pub(super) fn flag(call: &Call<'_>, name: &str, default: bool) -> Result<bool, Out> {
    match wire::pair(&call.query, name) {
        None => Ok(default),
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(_) => Err(invalid(&format!("Invalid value for: {name}"))),
    }
}

/// A timestamp query parameter (`timeMin`, `updatedMin`): RFC 3339 with an offset, as UTC seconds.
pub(super) fn instant(call: &Call<'_>, name: &str) -> Result<Option<i64>, Out> {
    match wire::pair(&call.query, name) {
        None => Ok(None),
        Some(text) => wire::parse_instant(text)
            .map(Some)
            .ok_or_else(|| invalid(&format!("Invalid value for: {name}"))),
    }
}

fn canonical(status: u16) -> (&'static str, &'static str) {
    match status {
        400 => ("badRequest", "Bad Request"),
        401 => (
            "authError",
            "Request had invalid authentication credentials. Expected OAuth 2 access token, login cookie or other valid authentication credential. See https://developers.google.com/identity/sign-in/web/devconsole-project.",
        ),
        403 => ("forbidden", "Forbidden"),
        404 => ("notFound", "Not Found"),
        405 => ("methodNotAllowed", "Method Not Allowed"),
        409 => ("duplicate", "The requested identifier already exists."),
        410 => ("deleted", "Resource has been deleted"),
        412 => ("conditionNotMet", "Precondition Failed"),
        413 => ("requestEntityTooLarge", "Request Entity Too Large"),
        415 => ("unsupportedMediaType", "Unsupported Media Type"),
        429 => ("rateLimitExceeded", "Rate Limit Exceeded"),
        500 => ("backendError", "Internal Error"),
        502 => ("backendError", "Bad Gateway"),
        503 => ("backendError", "Service Unavailable"),
        504 => ("backendError", "Gateway Timeout"),
        _ => ("backendError", "Unknown Error"),
    }
}

/// The Google server: sign-in, Calendar and Tasks. See the module's text.
#[derive(Debug, Clone)]
pub struct FakeGoogle {
    token: Host,
    api: Host,
    tasks_host: Host,
    tasks_on_api: bool,
    tasks_on_tasks: bool,
    seq: u64,
    ids: u64,
    /// The server's time in milliseconds since the epoch.
    now: i64,
    cals: Vec<Cal>,
    events: BTreeMap<String, Events>,
    lists: Vec<TaskList>,
    tasks: BTreeMap<String, BTreeMap<String, Slot<Task>>>,
    oauth: token::Oauth,
    scripts: Vec<(Target, VecDeque<Late>)>,
    down: Option<Late>,
    seen: Vec<Sent>,
    think: Millis,
    last_after: Millis,
    piece: usize,
    item_max: usize,
    title_max: usize,
    notes_max: usize,
    page: Option<usize>,
    empty_pages: u32,
    select: Select,
    /// An `updatedMin` before this (ms) is `410 updatedMinTooLongAgo`.
    updated_floor: Option<i64>,
}

impl FakeGoogle {
    /// A server for the sign-in host `token`, the API host `api` and the Tasks host `tasks` (`oauth2.googleapis.com`,
    /// `www.googleapis.com`, `tasks.googleapis.com`, port 443, as the connection's `Hosts` hold them) with no calendar and no
    /// list, a client `client-1.apps.googleusercontent.com` with no secret, no rotation, Tasks served on both hosts, and the time
    /// 2026-11-19 10:00 UTC.
    pub fn new(token: Host, api: Host, tasks: Host) -> FakeGoogle {
        FakeGoogle {
            token,
            api,
            tasks_host: tasks,
            tasks_on_api: true,
            tasks_on_tasks: true,
            seq: 0,
            ids: 0,
            now: wire::secs(2026, 11, 19, 10, 0, 0) * 1_000,
            cals: Vec::new(),
            events: BTreeMap::new(),
            lists: Vec::new(),
            tasks: BTreeMap::new(),
            oauth: token::Oauth::new(),
            scripts: Vec::new(),
            down: None,
            seen: Vec::new(),
            think: Millis::ZERO,
            last_after: Millis::ZERO,
            piece: K_CONN_PIECE,
            item_max: K_CONN_ITEM_MAX,
            title_max: 1_024,
            notes_max: 8_192,
            page: None,
            empty_pages: 0,
            select: Select::Honour,
            updated_floor: None,
        }
    }

    // ---- the server's settings

    /// The server's time (UTC seconds) for `created`, `updated` and `completed`.
    pub fn set_now(&mut self, now: i64) {
        self.now = now * 1_000;
    }

    /// The server's time in milliseconds.
    pub fn set_now_ms(&mut self, now: i64) {
        self.now = now;
    }

    /// The server's time moves on by this many seconds.
    pub fn advance(&mut self, seconds: i64) {
        self.now += seconds * 1_000;
    }

    pub fn now(&self) -> i64 {
        self.now / 1_000
    }

    /// The most items a page holds, whatever `maxResults` asks.
    pub fn set_page(&mut self, items: Option<usize>) {
        self.page = items;
    }

    /// The first request of every list is answered with this many pages that have no items and a `nextPageToken` (Google's pages
    /// may hold fewer results than asked, even none).
    pub fn set_empty_pages(&mut self, pages: u32) {
        self.empty_pages = pages;
    }

    /// The most a request body may be (`413` over it).
    pub fn set_item_max(&mut self, bytes: usize) {
        self.item_max = bytes;
    }

    /// The most characters of a task's or a list's title (Google: 1 024; `400` over it).
    pub fn set_title_max(&mut self, chars: usize) {
        self.title_max = chars;
    }

    /// The most characters of a task's notes (Google: 8 192; `400` over it).
    pub fn set_notes_max(&mut self, chars: usize) {
        self.notes_max = chars;
    }

    pub fn set_select(&mut self, select: Select) {
        self.select = select;
    }

    /// An `updatedMin` earlier than this time (UTC seconds) is `410 updatedMinTooLongAgo`.
    pub fn forget_before(&mut self, seconds: i64) {
        self.updated_floor = Some(seconds * 1_000);
    }

    /// Whether the Tasks API answers on the Calendar host (`www.googleapis.com`).
    pub fn set_tasks_on_api(&mut self, on: bool) {
        self.tasks_on_api = on;
    }

    /// Whether the Tasks API answers on `tasks.googleapis.com`.
    pub fn set_tasks_on_tasks_host(&mut self, on: bool) {
        self.tasks_on_tasks = on;
    }

    /// Body bytes per piece handed to the answer (at most `K_CONN_PIECE` in the real carrier; less to test splits).
    pub fn set_piece(&mut self, bytes: usize) {
        self.piece = bytes.clamp(1, K_CONN_PIECE);
    }

    /// The delay of an answer without a scripted one.
    pub fn set_think_time(&mut self, delay: Millis) {
        self.think = delay;
    }

    /// The delay of the answer given last.
    pub fn last_after(&self) -> Millis {
        self.last_after
    }

    // ---- scripts and the record

    /// The next requests that match `target` meet these faults, one each, in order; then the server answers as itself.
    pub fn script<I>(&mut self, target: Target, faults: I)
    where
        I: IntoIterator,
        I::Item: Into<Late>,
    {
        let queue = faults.into_iter().map(Into::into).collect();
        self.scripts.push((target, queue));
    }

    /// Every request meets this fault (after the scripts), until `set_up`.
    pub fn set_down(&mut self, fault: Fault) {
        self.down = Some(fault.into());
    }

    pub fn set_up(&mut self) {
        self.down = None;
    }

    /// Scripted faults no request has met.
    pub fn unused(&self) -> usize {
        self.scripts.iter().map(|(_, q)| q.len()).sum()
    }

    pub fn requests(&self) -> &[Sent] {
        &self.seen
    }

    /// The requests of this route, in order.
    pub fn of(&self, route: Route) -> Vec<&Sent> {
        self.seen.iter().filter(|s| s.route == route).collect()
    }

    /// The requests to the API hosts, in order.
    pub fn api_requests(&self) -> Vec<&Sent> {
        self.seen.iter().filter(|s| s.host != self.token).collect()
    }

    /// The requests to the sign-in host (token and revoke), in order.
    pub fn token_requests(&self) -> Vec<&Sent> {
        self.seen.iter().filter(|s| s.host == self.token).collect()
    }

    pub fn forget_requests(&mut self) {
        self.seen.clear();
    }

    fn pick(&mut self, sent: &Sent) -> Late {
        for (target, queue) in &mut self.scripts {
            if sent.matches(target, &self.token) {
                if let Some(late) = queue.pop_front() {
                    return late;
                }
            }
        }
        self.down.clone().unwrap_or(Fault::Ok.into())
    }

    fn deliver(
        &self,
        out: Out,
        cut: Option<usize>,
        answer: &mut dyn Answer,
        sent: &mut Sent,
    ) -> Result<(), NetKind> {
        let head = Head {
            status: out.status,
            location: out.location,
            etag: out.etag,
            retry_after: out.retry_after,
        };
        sent.status = Some(head.status);
        if answer.head(&head) == Flow::Stop {
            return Ok(());
        }
        let body = out.body.as_bytes();
        let shown = cut.map_or(body.len(), |n| n.min(body.len()));
        for piece in body[..shown].chunks(self.piece) {
            sent.delivered += piece.len();
            if answer.piece(piece) == Flow::Stop {
                return Ok(());
            }
        }
        if shown < body.len() {
            sent.failed = Some(NetKind::Lost);
            return Err(NetKind::Lost);
        }
        Ok(())
    }
}

/// The driver of the `tx` thread runs over it as over the board's carrier (no credentials, no TLS client to measure).
impl nota_core::connect::run::Carrier for FakeGoogle {}

fn segments_of(base: &str) -> Vec<String> {
    base.trim_start_matches('/')
        .split('/')
        .map(|s| wire::decode(s, false))
        .collect()
}

/// What an API path names (the verb tells a read from a write).
fn route_of(segs: &[&str]) -> Route {
    match segs {
        ["calendar", "v3", "users", "me", "calendarList"] => Route::CalendarList,
        ["calendar", "v3", "users", "me", "calendarList", _] => Route::CalendarEntry,
        ["calendar", "v3", "calendars", _, "events"] => Route::Events,
        ["calendar", "v3", "calendars", _, "events", _] => Route::Event,
        ["tasks", "v1", "users", "@me", "lists"] => Route::TaskLists,
        ["tasks", "v1", "users", "@me", "lists", _] => Route::TaskList,
        ["tasks", "v1", "lists", _, "tasks"] => Route::Tasks,
        ["tasks", "v1", "lists", _, "tasks", _] => Route::Task,
        _ => Route::Unknown,
    }
}

impl Transport for FakeGoogle {
    fn send(&mut self, request: &Request, answer: &mut dyn Answer) -> Result<(), NetKind> {
        let base = request
            .path()
            .split_once('?')
            .map_or(request.path(), |(b, _)| b);
        let route = if request.host == self.token {
            match base.trim_end_matches('/') {
                "/token" => Route::Token,
                "/revoke" => Route::Revoke,
                _ => Route::Unknown,
            }
        } else {
            let segs = segments_of(base);
            let parts: Vec<&str> = segs.iter().map(String::as_str).collect();
            route_of(&parts)
        };
        let mut sent = Sent {
            verb: request.verb,
            host: request.host.clone(),
            auth: request.auth,
            route,
            path: request.path().to_owned(),
            headers: request.headers().map(|(n, v)| (n, v.to_owned())).collect(),
            body: request_body(request),
            status: None,
            failed: None,
            delivered: 0,
            after: self.think,
        };
        let result = self.answer(request, &mut sent, answer);
        self.last_after = sent.after;
        self.seen.push(sent);
        result
    }
}

fn request_body(request: &Request) -> Vec<u8> {
    request
        .body()
        .pieces()
        .iter()
        .flat_map(|p| p.bytes().iter().copied())
        .collect()
}

impl FakeGoogle {
    fn answer(
        &mut self,
        request: &Request,
        sent: &mut Sent,
        answer: &mut dyn Answer,
    ) -> Result<(), NetKind> {
        if request.host != self.token && request.host != self.api && request.host != self.tasks_host
        {
            sent.failed = Some(NetKind::Dns);
            return Err(NetKind::Dns);
        }
        let late = self.pick(sent);
        sent.after = late.after.unwrap_or(self.think);
        let at_token = request.host == self.token;
        let mut cut = None;
        let mut lost = false;
        let out = match late.fault {
            Fault::Fail(kind) => {
                sent.failed = Some(kind);
                return Err(kind);
            }
            Fault::Status(status) if at_token => Out::status(status),
            Fault::Status(status) => {
                let (reason, message) = canonical(status);
                gerr(status, reason, message)
            }
            Fault::Error { status, reason } => gerr(status, &reason, canonical(status).1),
            Fault::Throttled {
                status,
                reason,
                retry_after,
            } => Out {
                retry_after,
                ..gerr(status, &reason, "Rate Limit Exceeded")
            },
            Fault::Body { status, body } => Out {
                body,
                ..Out::status(status)
            },
            Fault::Redirect { status, location } => Out {
                location: Some(location),
                ..Out::status(status)
            },
            Fault::OAuth {
                status,
                error,
                description,
            } => Out::json(
                status,
                &json!({"error": error, "error_description": description}),
            ),
            Fault::Oversized => Out::json(200, &oversized(sent.route)),
            Fault::Garbage => Out {
                body: "<html><body>Sign in - Google Accounts</body></html>".to_owned(),
                ..Out::status(200)
            },
            Fault::Ok => self.route(request, sent.route),
            Fault::Lost => {
                lost = true;
                self.route(request, sent.route)
            }
            Fault::Cut(n) => {
                cut = Some(n);
                self.route(request, sent.route)
            }
        };
        if lost {
            sent.failed = Some(NetKind::Lost);
            return Err(NetKind::Lost);
        }
        self.deliver(out, cut, answer, sent)
    }

    fn route(&mut self, request: &Request, route: Route) -> Out {
        let path = request.path();
        let (base, query) = path.split_once('?').unwrap_or((path, ""));
        let body = request_body(request);
        if request.host == self.token {
            let content = request.header(HeaderName::ContentType);
            return self.token_endpoint(request.verb, base, content, &body);
        }
        let segs = segments_of(base);
        let serves = match route {
            Route::CalendarList | Route::CalendarEntry | Route::Events | Route::Event => {
                request.host == self.api
            }
            Route::TaskLists | Route::TaskList | Route::Tasks | Route::Task => {
                (request.host == self.api && self.tasks_on_api)
                    || (request.host == self.tasks_host && self.tasks_on_tasks)
            }
            _ => false,
        };
        if !serves {
            return token::html_404();
        }
        let call = Call {
            verb: request.verb,
            segs: segs.iter().skip(2).cloned().collect(),
            query: wire::pairs(query, false),
            content_type: request.header(HeaderName::ContentType),
            if_match: request.header(HeaderName::IfMatch),
            body: &body,
        };
        self.api_call(&call, request.auth, route)
    }
}

/// A valid page that is over `K_CONN_BODY_MAX`.
fn oversized(route: Route) -> Value {
    let big = "x".repeat(K_CONN_BODY_MAX);
    if route.is_tasks() {
        json!({"kind": "tasks#tasks", "items": [{"id": "big", "title": big}]})
    } else {
        json!({"kind": "calendar#events", "items": [{"id": "big", "summary": big}]})
    }
}

/// One request to an API host as the handlers see it.
pub(super) struct Call<'a> {
    pub verb: Verb,
    /// The segments after `calendar/v3` or `tasks/v1`, percent-decoded.
    pub segs: Vec<String>,
    pub query: Vec<(String, String)>,
    pub content_type: Option<&'a str>,
    pub if_match: Option<&'a str>,
    pub body: &'a [u8],
}

const CALENDAR: &str = "https://www.googleapis.com/auth/calendar";
const CALENDAR_EVENTS: &str = "https://www.googleapis.com/auth/calendar.events";
const CALENDAR_EVENTS_RO: &str = "https://www.googleapis.com/auth/calendar.events.readonly";
const CALENDAR_RO: &str = "https://www.googleapis.com/auth/calendar.readonly";
const CALENDAR_LIST: &str = "https://www.googleapis.com/auth/calendar.calendarlist";
const CALENDAR_LIST_RO: &str = "https://www.googleapis.com/auth/calendar.calendarlist.readonly";
const TASKS: &str = "https://www.googleapis.com/auth/tasks";
const TASKS_RO: &str = "https://www.googleapis.com/auth/tasks.readonly";

/// The scopes of which one is enough for a call.
fn scopes_for(route: Route, verb: Verb) -> &'static [&'static str] {
    let read = verb == Verb::Get;
    match (route, read) {
        (Route::CalendarList | Route::CalendarEntry, _) => {
            &[CALENDAR, CALENDAR_RO, CALENDAR_LIST, CALENDAR_LIST_RO]
        }
        (Route::Events | Route::Event, true) => {
            &[CALENDAR, CALENDAR_RO, CALENDAR_EVENTS, CALENDAR_EVENTS_RO]
        }
        (Route::Events | Route::Event, false) => &[CALENDAR, CALENDAR_EVENTS],
        (_, true) => &[TASKS, TASKS_RO],
        (_, false) => &[TASKS],
    }
}

/// The query names every call accepts.
const SYSTEM: [&str; 6] = [
    "fields",
    "alt",
    "prettyPrint",
    "quotaUser",
    "key",
    "access_token",
];

impl FakeGoogle {
    fn check_token(&mut self, auth: Auth) -> Option<Out> {
        let why = if auth != Auth::Bearer || !self.oauth.access_ok {
            true
        } else {
            match self.oauth.access_left {
                Some(0) => {
                    self.oauth.access_ok = false;
                    true
                }
                Some(n) => {
                    self.oauth.access_left = Some(n - 1);
                    false
                }
                None => false,
            }
        };
        why.then(|| {
            let (reason, message) = canonical(401);
            gerr(401, reason, message)
        })
    }

    fn check_scope(&self, route: Route, verb: Verb) -> Option<Out> {
        let granted = self.oauth.access_scope.as_deref()?;
        let allowed = scopes_for(route, verb);
        if granted.split(' ').any(|s| allowed.contains(&s)) {
            return None;
        }
        Some(Out::json(
            403,
            &json!({"error": {
                "code": 403,
                "message": "Request had insufficient authentication scopes.",
                "errors": [{
                    "message": "Insufficient Permission",
                    "domain": "global",
                    "reason": "insufficientPermissions",
                }],
                "status": "PERMISSION_DENIED",
            }}),
        ))
    }

    pub(super) fn api_call(&mut self, call: &Call<'_>, auth: Auth, route: Route) -> Out {
        if let Some(out) = self.check_token(auth) {
            return out;
        }
        if let Some(out) = self.check_scope(route, call.verb) {
            return out;
        }
        let mask = match self.field_mask(call) {
            Ok(mask) => mask,
            Err(out) => return out,
        };
        let mut out = self.dispatch(call, route);
        if let (Some(nodes), 200..=299) = (mask, out.status) {
            if let Ok(value) = serde_json::from_str::<Value>(&out.body) {
                out.body = fields::apply(&value, &nodes).to_string();
            }
        }
        out
    }

    fn dispatch(&mut self, call: &Call<'_>, route: Route) -> Out {
        let s: Vec<&str> = call.segs.iter().map(String::as_str).collect();
        match (route, s.as_slice()) {
            (Route::CalendarList, _) => self.calendar_list(call),
            (Route::CalendarEntry, [.., id]) => self.calendar_entry(call, id),
            (Route::Events, [_, cal, _]) => self.events_op(call, cal),
            (Route::Event, [_, cal, _, id]) => self.event_op(call, cal, id),
            (Route::TaskLists, _) => self.lists_op(call),
            (Route::TaskList, [.., id]) => self.list_op(call, id),
            (Route::Tasks, [_, list, _]) => self.tasks_op(call, list),
            (Route::Task, [_, list, _, id]) => self.task_op(call, list, id),
            _ => token::html_404(),
        }
    }

    fn field_mask(&self, call: &Call<'_>) -> Result<Option<Vec<fields::Node>>, Out> {
        let Some(text) = wire::pair(&call.query, "fields") else {
            return Ok(None);
        };
        match self.select {
            Select::Ignore => Ok(None),
            Select::Refuse => Err(gerr(
                400,
                "invalidParameter",
                "Invalid field selection: fields is not accepted.",
            )),
            Select::Honour => fields::parse(text)
                .map(Some)
                .ok_or_else(|| gerr(400, "invalidParameter", "Invalid field selection.")),
        }
    }

    // ---- shared pieces of the endpoints

    /// `400` for a query name the call does not model.
    pub(super) fn only(call: &Call<'_>, names: &[&str]) -> Result<(), Out> {
        for (name, _) in &call.query {
            if !names.contains(&name.as_str()) && !SYSTEM.contains(&name.as_str()) {
                return Err(invalid(&format!(
                    "Unknown name \"{name}\": Cannot bind query parameter."
                )));
            }
        }
        Ok(())
    }

    pub(super) fn json_body(&self, call: &Call<'_>) -> Result<Value, Out> {
        if call.body.len() > self.item_max {
            let (reason, message) = canonical(413);
            return Err(gerr(413, reason, message));
        }
        if !call
            .content_type
            .is_some_and(|t| t.starts_with("application/json"))
        {
            let (reason, message) = canonical(415);
            return Err(gerr(415, reason, message));
        }
        serde_json::from_slice(call.body).map_err(|_| gerr(400, "parseError", "Parse Error"))
    }

    pub(super) fn method_not_allowed() -> Out {
        let (reason, message) = canonical(405);
        gerr(405, reason, message)
    }

    /// `412` when the request names another version than the entity has.
    pub(super) fn precondition(call: &Call<'_>, etag: &str) -> Option<Out> {
        call.if_match.filter(|tag| *tag != etag).map(|_| {
            let (reason, message) = canonical(412);
            gerr(412, reason, message)
        })
    }

    /// The page size of a request: its `maxResults` (default and top as the API has them) under the fake's own `set_page`.
    pub(super) fn page_size(
        &self,
        call: &Call<'_>,
        default: usize,
        top: usize,
    ) -> Result<usize, Out> {
        let asked = match wire::pair(&call.query, "maxResults") {
            None => default,
            Some(text) => text
                .parse::<usize>()
                .ok()
                .filter(|n| *n >= 1)
                .ok_or_else(|| invalid("Invalid value for: maxResults"))?,
        };
        Ok(self
            .page
            .map_or(asked.min(top), |p| asked.min(top).min(p))
            .max(1))
    }
}

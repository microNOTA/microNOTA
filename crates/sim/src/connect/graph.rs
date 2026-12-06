// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Microsoft's token endpoint and Graph at the HTTP level: [`FakeGraph`] is a
//! `conv::Transport` that answers the requests of `connect::graph` and of the token calls as Microsoft documents them, from the
//! reference pages of `event`, `calendarView: delta`, `todoTask`, `todoTaskList`, `linkedResource` and the v2.0 token endpoint
//! (provisional until real recordings confirm them: every shape below is the fake's reading of those pages).
//!
//! **Hosts.** `login.microsoftonline.com` is the token endpoint, `graph.microsoft.com` the API (port 443); any other host is a name
//! that does not resolve. A request to the API host with `Auth::None` is `401 InvalidAuthenticationToken`, as is one with
//! `Auth::Bearer` after [`FakeGraph::expire_access`] (or after `set_access_requests(n)` requests) until the next token is made.
//!
//! **The token endpoint** (`token`): `POST /{tenant}/oauth2/v2.0/token`, `application/x-www-form-urlencoded`, `Auth::None`; a
//! `client_id` that is the registered one (`set_client`); a public client (the default) refuses a `client_secret` (`invalid_client`
//! 401), a confidential one demands it. `grant_type=authorization_code` (`code`, `redirect_uri`, `code_verifier`: the code comes from
//! [`FakeGraph::authorize`] as the browser's redirect would give it, one use, PKCE S256 checked) and `grant_type=refresh_token`
//! (`refresh_token`, optional `scope` that must be a subset). The answer is `{token_type, scope, expires_in, ext_expires_in,
//! access_token, refresh_token, id_token}` (a refresh token only for a scope with `offline_access`, an `id_token` only with `openid`:
//! three base64url parts, claims `name`, `preferred_username`, `oid`, `tid`); [`Rotation`] says what a refresh does to the refresh
//! tokens (`Strict`: the old one is `invalid_grant`; `Lenient`: it keeps working; `Absent`: the answer has no new one).
//! Errors are Microsoft's `{error, error_description: "AADSTSnnn: …\r\nTrace ID: …", error_codes, …}` with 400 (`invalid_grant`,
//! `invalid_request`, `invalid_scope`, `unauthorized_client`, `unsupported_grant_type`) or 401 (`invalid_client`); [`FakeGraph::
//! revoke_grants`] makes every refresh `invalid_grant` (AADSTS50173).
//!
//! **Graph** (`/v1.0/me/…`; ids are `AAkA…` immutable, the mutable form `AAMk…` is answered unless `Prefer: IdType="ImmutableId"`
//! is sent, and both are accepted in a path; the request has one `Prefer` header, so the conversation joins its preferences with a
//! comma: `IdType="ImmutableId", outlook.timezone="UTC", outlook.body-content-type="text", odata.maxpagesize=50`):
//! * `GET calendars` → `{value: [{id, name, isDefaultCalendar, canEdit, canShare, owner…}]}`, paged by `$top`/`$skip` with
//!   `@odata.nextLink` when `set_page` or `$top` is smaller than the list.
//! * `GET calendars/{id}/calendarView/delta?startDateTime=…&endDateTime=…` (both required on the first request; ISO 8601, `Z` or
//!   an offset, none is UTC): events that overlap the window (`start < end` and `end > start`), a `singleInstance`, an `occurrence`
//!   or an `exception` (a series' master is never listed), `@odata.nextLink` while pages follow (`$skiptoken`), `@odata.deltaLink`
//!   on the last page (`$deltatoken`, carries the window). A request on a delta link (the whole `https://graph.microsoft.com/…`
//!   address is the carrier's, `Request::to_url`) lists what changed since: an event that changed and is in the window in full, a
//!   deleted one and one that changed out of the window as `{id, "@removed": {"reason": "deleted"}}` (also ids the device never
//!   saw). Page size: `set_page`, else `Prefer: odata.maxpagesize`, else `$top`, else 50. `$select` is honoured (`id` and the `@…`
//!   properties always stay), refused with 400 or ignored by `set_select`. A time zone other than UTC in `outlook.timezone` is 400.
//! * `POST calendars/{id}/events`, `GET|PATCH|DELETE calendars/{id}/events/{eid}` and `…/me/events/{eid}`: JSON `subject`, `body
//!   {contentType, content}` (HTML unless `outlook.body-content-type="text"` is asked: a text body is wrapped, an HTML one is
//!   stripped), `start`/`end {dateTime, timeZone}` (UTC, IANA or one of a few Windows names, converted; an all-day event must
//!   start and end at midnight and keeps its dates), `isAllDay`, `location.displayName`, `isReminderOn`, `reminderMinutesBeforeStart`,
//!   `transactionId` (a second `POST` with the same one in the calendar answers the held event, unless `set_dedupe(false)`),
//!   `categories`, `importance`. `201` with `Location` and the event, `200` for a `PATCH` (only the fields sent change; a `PATCH`
//!   of an occurrence makes it an `exception`), `204` for a `DELETE` (deleting an occurrence cancels it), `404 ErrorItemNotFound`,
//!   `403 ErrorAccessDenied` in a calendar with `canEdit` false, `412 PreconditionFailed` when `If-Match` is not `W/"<changeKey>"`
//!   (`@odata.etag` and the `ETag` header), `413` over `set_item_max`, `415` without `application/json`, `400` for a bad body, a
//!   subject over `set_title_max` (255) or an end before the start.
//! * `GET todo/lists`, `POST todo/lists {displayName}`, `GET|PATCH|DELETE todo/lists/{id}` (the first list is the `defaultList`,
//!   `isOwner`, `wellknownListName`; the default list cannot be deleted: 403), `GET todo/lists/delta` (the same delta rules).
//! * `POST todo/lists/{id}/tasks`, `GET|PATCH|DELETE todo/lists/{id}/tasks/{tid}`, `GET todo/lists/{id}/tasks/delta`: `title` (required
//!   on create), `body {content, contentType}`, `importance` (low, normal, high), `status` (notStarted, inProgress, completed,
//!   waitingOnOthers, deferred; `completedDateTime` is set when it becomes `completed` and cleared when it leaves it),
//!   `dueDateTime` (To Do keeps the date: the answer is that date at `T00:00:00.0000000`, `null` clears it), `isReminderOn` with
//!   `reminderDateTime` (a reminder needs both; one without `isReminderOn: true` is not kept), `categories`, `linkedResources
//!   [{webUrl, applicationName, displayName, externalId}]` in a create (dropped by `set_inline_linked(false)`) or by `POST …/tasks/
//!   {tid}/linkedResources` (`201`); `linkedResources` are in a read only with `$expand=linkedResources` (always in a create's
//!   answer; the links of a delta that began with the option carry it, as Graph encodes the query into them). A task made twice is two tasks (the device finds its key by `externalId`). A task another user moves to another list
//!   is a deleted task in the old one and a new one in the new one ([`FakeGraph::move_task`]).
//! * Errors have Graph's `{"error": {"code", "message", "innerError": {"date", "request-id", "client-request-id"}}}`; a delta link
//!   that expired ([`FakeGraph::expire_events`], `expire_lists`, `expire_tasks`) is `410 syncStateNotFound`, one that is none of
//!   ours or of another collection is `400 BadRequest`; a path the fake does not know is `400`.
//!
//! **What a request can meet** ([`Fault`], one script per [`Target`], then `set_down`, then the server itself): a status with
//! Graph's error body, `429`/`503` with `Retry-After`, a body of the script's own, a redirect, a carrier failure before anything
//! happens (`Fail`), the same after the server applied the request (`Lost`), an answer cut in the middle, a valid page over
//! `K_CONN_BODY_MAX`, a `200` that is a sign-in page, an OAuth error. Every request is kept as a [`Sent`] (host, verb, path,
//! typed headers, body, how it ended).
//!
//! `wire` holds dates, forms and escapes (its own code on purpose), `store` the calendars, lists and the other user's side
//! (`add_calendar`, `add_event`, `add_series`, `edit_event`, `remove_event`, `add_list`, `add_task`, `edit_task`, `move_task`),
//! `json` the shapes and the reading of bodies, `delta` the paging and links, `api` and `todo` the endpoints, `token` the sign-in.

use std::collections::{BTreeMap, VecDeque};

use nota_core::connect::conv::{
    Answer, Auth, Flow, Head, HeaderName, Host, Request, Transport, Verb,
};
use nota_core::params::{K_CONN_BODY_MAX, K_CONN_ITEM_MAX, K_CONN_PIECE};
use nota_core::transcribe::answer::NetKind;
use nota_core::Millis;
use serde_json::{json, Value};

mod api;
mod delta;
mod json;
mod store;
mod todo;
mod token;
mod wire;

#[cfg(test)]
mod tests;

pub use store::{Event, Linked, Task};
pub use token::Rotation;

use store::{Cal, Coll, ListMeta};

pub const GRAPH_HOST: &str = "graph.microsoft.com";
pub const LOGIN_HOST: &str = "login.microsoftonline.com";

/// What an address names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// `login.microsoftonline.com/{tenant}/oauth2/v2.0/token`.
    Token,
    Calendars,
    CalendarView,
    /// `POST calendars/{id}/events`.
    Events,
    /// `calendars/{id}/events/{eid}` or `events/{eid}`.
    Event,
    Lists,
    ListsDelta,
    List,
    /// `POST todo/lists/{id}/tasks`.
    Tasks,
    TasksDelta,
    Task,
    Linked,
    Unknown,
}

/// What the fake does with `$select`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Select {
    Honour,
    /// The property list is left out of the answer's thinking: every property comes back.
    Ignore,
    /// `400 BadRequest`.
    Refuse,
}

/// Which requests a script is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Any,
    /// The sign-in host.
    Token,
    /// The Graph host.
    Api,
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
    /// This status with Graph's error body (`401 InvalidAuthenticationToken`, `403 ErrorAccessDenied`, `404 ErrorItemNotFound`,
    /// `409 ErrorIrresolvableConflict`, `410 syncStateNotFound`, `412`, `413`, `500 generalException`, …); nothing is applied.
    Status(u16),
    /// This status with this error `code` in Graph's error body.
    Error { status: u16, code: String },
    /// `429` or `503` with `Retry-After` in seconds.
    Throttled { status: u16, retry_after: u32 },
    /// This status and body, nothing applied (a captive portal's page, an error document).
    Body { status: u16, body: String },
    /// A redirect with its `Location`.
    Redirect { status: u16, location: String },
    /// An answer of the token endpoint's shape: `{error, error_description: "AADSTS<code>: …", error_codes}`.
    OAuth {
        status: u16,
        error: String,
        code: u32,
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

    /// An error of the token endpoint: `invalid_grant` is 400, `invalid_client` 401.
    pub fn oauth(error: &str, code: u32) -> Fault {
        Fault::OAuth {
            status: if error == "invalid_client" { 401 } else { 400 },
            error: error.to_owned(),
            code,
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

    /// The path's query as pairs (names and values percent-decoded; `%24select` is `$select`).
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

    /// The entries of the `Prefer` header, as sent (`IdType="ImmutableId"`, `odata.maxpagesize=50`, …).
    pub fn prefer(&self) -> Vec<String> {
        self.header(HeaderName::Prefer)
            .map(|v| v.split(',').map(|e| e.trim().to_owned()).collect())
            .unwrap_or_default()
    }

    fn matches(&self, target: &Target, login: &Host) -> bool {
        match target {
            Target::Any => true,
            Target::Token => self.host == *login,
            Target::Api => self.host != *login,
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

/// Graph's error body.
pub(super) fn gerr(status: u16, code: &str, message: &str) -> Out {
    Out::json(
        status,
        &json!({"error": {
            "code": code,
            "message": message,
            "innerError": {
                "date": "2026-11-19T10:00:00",
                "request-id": "5b7d2f6e-0000-0000-0000-000000000001",
                "client-request-id": "5b7d2f6e-0000-0000-0000-000000000002",
            },
        }}),
    )
}

fn canonical(status: u16) -> &'static str {
    match status {
        400 => "BadRequest",
        401 => "InvalidAuthenticationToken",
        403 => "ErrorAccessDenied",
        404 => "ErrorItemNotFound",
        405 => "ErrorInvalidMethod",
        409 => "ErrorIrresolvableConflict",
        410 => "syncStateNotFound",
        412 => "PreconditionFailed",
        413 => "RequestEntityTooLarge",
        415 => "UnsupportedMediaType",
        429 => "TooManyRequests",
        500 => "generalException",
        502 => "BadGateway",
        503 => "ServiceNotAvailable",
        504 => "GatewayTimeout",
        _ => "UnknownError",
    }
}

/// The Graph and sign-in server. See the module's text.
#[derive(Debug, Clone)]
pub struct FakeGraph {
    graph: Host,
    login: Host,
    seq: u64,
    ids: u64,
    now: i64,
    cals: Vec<Cal>,
    events: BTreeMap<String, Coll<Event>>,
    lists: Coll<ListMeta>,
    tasks: BTreeMap<String, Coll<Task>>,
    oauth: token::Oauth,
    scripts: Vec<(Target, VecDeque<Late>)>,
    down: Option<Late>,
    seen: Vec<Sent>,
    think: Millis,
    last_after: Millis,
    piece: usize,
    item_max: usize,
    title_max: usize,
    page: Option<usize>,
    dedupe: bool,
    select: Select,
    link_pad: usize,
    inline_linked: bool,
}

impl FakeGraph {
    /// A server for the API host `graph` and the sign-in host `login` (`graph.microsoft.com` and `login.microsoftonline.com`, port
    /// 443, as the connection's `Hosts` hold them; the constants are [`GRAPH_HOST`] and [`LOGIN_HOST`]) with no calendar and no list,
    /// a public client `client-1`, the tenant `common`, strict rotation, and the time 2026-11-19 10:00 UTC.
    pub fn new(graph: Host, login: Host) -> FakeGraph {
        FakeGraph {
            graph,
            login,
            seq: 0,
            ids: 0,
            now: wire::secs(2026, 11, 19, 10, 0, 0),
            cals: Vec::new(),
            events: BTreeMap::new(),
            lists: Coll::default(),
            tasks: BTreeMap::new(),
            oauth: token::Oauth::new(),
            scripts: Vec::new(),
            down: None,
            seen: Vec::new(),
            think: Millis::ZERO,
            last_after: Millis::ZERO,
            piece: K_CONN_PIECE,
            item_max: K_CONN_ITEM_MAX,
            title_max: 255,
            page: None,
            dedupe: true,
            select: Select::Honour,
            link_pad: 0,
            inline_linked: true,
        }
    }

    // ---- the server's settings

    /// The server's time (UTC seconds) for `createdDateTime` and `completedDateTime`.
    pub fn set_now(&mut self, now: i64) {
        self.now = now;
    }

    /// The most items a delta page or a calendar list holds, whatever the request asks.
    pub fn set_page(&mut self, items: Option<usize>) {
        self.page = items;
    }

    /// The most a request body may be (`413` over it).
    pub fn set_item_max(&mut self, bytes: usize) {
        self.item_max = bytes;
    }

    /// The most characters of a subject, a title or a list name (`400` over it).
    pub fn set_title_max(&mut self, chars: usize) {
        self.title_max = chars;
    }

    /// Whether a second `POST` of an event with a `transactionId` already held answers the held event (otherwise it makes a
    /// duplicate).
    pub fn set_dedupe(&mut self, on: bool) {
        self.dedupe = on;
    }

    pub fn set_select(&mut self, select: Select) {
        self.select = select;
    }

    /// Delta and next links are at least this long (Graph's are long: the device's cursor bound is `CURSOR_MAX`).
    pub fn set_link_pad(&mut self, chars: usize) {
        self.link_pad = chars;
    }

    /// Whether a `linkedResources` array in a task's create is taken (off: it is dropped and the device must add the resource).
    pub fn set_inline_linked(&mut self, on: bool) {
        self.inline_linked = on;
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

    /// The requests to the Graph host, in order.
    pub fn api_requests(&self) -> Vec<&Sent> {
        self.seen.iter().filter(|s| s.host == self.graph).collect()
    }

    pub fn forget_requests(&mut self) {
        self.seen.clear();
    }

    fn pick(&mut self, sent: &Sent) -> Late {
        for (target, queue) in &mut self.scripts {
            if sent.matches(target, &self.login) {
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
impl nota_core::connect::run::Carrier for FakeGraph {}

impl Transport for FakeGraph {
    fn send(&mut self, request: &Request, answer: &mut dyn Answer) -> Result<(), NetKind> {
        let route = if request.host == self.login {
            Route::Token
        } else {
            let (base, _) = request
                .path()
                .split_once('?')
                .unwrap_or((request.path(), ""));
            let segs = decoded_segments(base);
            let parts: Vec<&str> = segs.iter().map(String::as_str).collect();
            match parts.as_slice() {
                ["v1.0", "me", rest @ ..] => api::route_of(rest),
                _ => Route::Unknown,
            }
        };
        let mut sent = Sent {
            verb: request.verb,
            host: request.host.clone(),
            auth: request.auth,
            route,
            path: request.path().to_owned(),
            headers: request.headers().map(|(n, v)| (n, v.to_owned())).collect(),
            body: request
                .body()
                .pieces()
                .iter()
                .flat_map(|p| p.bytes().iter().copied())
                .collect(),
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

fn decoded_segments(base: &str) -> Vec<String> {
    base.trim_start_matches('/')
        .split('/')
        .map(|s| wire::decode(s, false))
        .collect()
}

impl FakeGraph {
    fn answer(
        &mut self,
        request: &Request,
        sent: &mut Sent,
        answer: &mut dyn Answer,
    ) -> Result<(), NetKind> {
        if request.host != self.graph && request.host != self.login {
            sent.failed = Some(NetKind::Dns);
            return Err(NetKind::Dns);
        }
        let late = self.pick(sent);
        sent.after = late.after.unwrap_or(self.think);
        let login = request.host == self.login;
        let mut cut = None;
        let mut lost = false;
        let out = match late.fault {
            Fault::Fail(kind) => {
                sent.failed = Some(kind);
                return Err(kind);
            }
            Fault::Status(status) if login => Out::status(status),
            Fault::Status(status) => gerr(
                status,
                canonical(status),
                "The server answered with an error.",
            ),
            Fault::Error { status, code } => {
                gerr(status, &code, "The server answered with an error.")
            }
            Fault::Throttled {
                status,
                retry_after,
            } => Out {
                retry_after: Some(retry_after),
                ..gerr(status, canonical(status), "Too many requests. Retry later.")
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
                code,
            } => Out::json(
                status,
                &json!({
                    "error": error,
                    "error_description": format!("AADSTS{code}: The request was refused.\r\nTrace ID: 0b1c2d3e-0000-0000-0000-000000000001"),
                    "error_codes": [code],
                }),
            ),
            Fault::Oversized => Out::json(
                200,
                &json!({"value": [{"id": "big", "subject": "x".repeat(K_CONN_BODY_MAX)}]}),
            ),
            Fault::Garbage => Out {
                body: "<html><body>Sign in to your account</body></html>".to_owned(),
                ..Out::status(200)
            },
            Fault::Ok => self.route(request),
            Fault::Lost => {
                lost = true;
                self.route(request)
            }
            Fault::Cut(n) => {
                cut = Some(n);
                self.route(request)
            }
        };
        if lost {
            sent.failed = Some(NetKind::Lost);
            return Err(NetKind::Lost);
        }
        self.deliver(out, cut, answer, sent)
    }

    fn route(&mut self, request: &Request) -> Out {
        let path = request.path();
        let (base, query) = path.split_once('?').unwrap_or((path, ""));
        if request.host == self.login {
            let content = request.header(HeaderName::ContentType);
            let body: Vec<u8> = request
                .body()
                .pieces()
                .iter()
                .flat_map(|p| p.bytes().iter().copied())
                .collect();
            return self.token_endpoint(request.verb, base, content, &body);
        }
        let segs = decoded_segments(base);
        let body: Vec<u8> = request
            .body()
            .pieces()
            .iter()
            .flat_map(|p| p.bytes().iter().copied())
            .collect();
        let rest: Vec<String> = match segs
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice()
        {
            ["v1.0", "me", rest @ ..] => rest.iter().map(|s| (*s).to_owned()).collect(),
            _ => return Out::status(404),
        };
        let call = api::Call {
            verb: request.verb,
            base: base.to_owned(),
            segs: rest,
            query: wire::pairs(query, false),
            prefer: api::Prefer::parse(request.header(HeaderName::Prefer)),
            content_type: request.header(HeaderName::ContentType),
            if_match: request.header(HeaderName::IfMatch),
            body: &body,
        };
        self.api(&call, request.auth)
    }
}

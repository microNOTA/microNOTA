// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What every Google conversation shares: the API host and how a request to it is made ([`Api`]), the errors the table does
//! not know ([`Special`]: a quota that clears, an `updatedMin` that is too old, an item the user may not change), the answer
//! of one request held and bounded ([`Inbox`]), JSON pages ([`Page`]) and the output a read stages until its answer is whole
//! ([`Staged`]).
//!
//! * Every request is `Auth::Bearer` to the API's host ([`Api::new`] for Calendar, [`Api::tasks`] for Tasks: one host today).
//!   The path starts at the API's root (`/calendar/v3`, `/tasks/v1`); a query is written by the caller with [`escape`]d values.
//! * An answer is held whole in one buffer (at most `K_CONN_BODY_MAX`, counted by the [`Probe`]) and read with borrowed
//!   strings ([`Text`]). A request asks for the fields it reads (`fields=`), so what the device never uses (attendees,
//!   conference data) is never sent and never read.
//! * A page is `items` with the one `nextPageToken`; Google has no link to follow.
//!
//! The strings, dates and ids the Graph half reads with are the ones of `graph::wire`; they know nothing of Graph.

use std::cell::Cell;

use serde::Deserialize;

pub use crate::connect::graph::wire::{fit, iso, segment as escape, wall_secs, Text, Wall};

use crate::connect::conv::{
    Auth, Batcher, Body, Class, Ctx, Flow, Head, HeaderName, Hook, Host, Op, Probe, Refusal,
    RemoteItem, Request, RequestError, Step, Verb,
};
use crate::connect::{endpoints, Reason};

/// Google's API host for Calendar.
pub const API_HOST: &str = "www.googleapis.com";
/// Where Tasks is asked: the host Google's reference pages give for every Tasks method (read 2026-11-20); `www.googleapis.com`
/// is not documented for it. The row of Tasks is its own connection, so the second host costs no second connection. The one
/// place to change if the real service wants the other (`Hosts` lists both).
pub const TASKS_HOST: &str = "tasks.googleapis.com";
/// What a Calendar path starts with.
pub const CALENDAR: &str = "/calendar/v3";
/// What a Tasks path starts with.
pub const TASKS: &str = "/tasks/v1";

const JSON: &str = "application/json";

/// The host and the requests to it.
#[derive(Clone)]
pub struct Api {
    host: Host,
}

impl Api {
    /// The Calendar API's; `None` only if the host name does not parse (it does).
    pub fn new() -> Option<Api> {
        endpoints::google_calendar().map(|host| Api { host })
    }

    /// The Tasks API's (`TASKS_HOST`).
    pub fn tasks() -> Option<Api> {
        endpoints::google_tasks().map(|host| Api { host })
    }

    pub fn host(&self) -> &Host {
        &self.host
    }

    fn make(&self, verb: Verb, path: &str) -> Result<Request, RequestError> {
        Request::new(verb, self.host.clone(), path)?
            .with_auth(Auth::Bearer)
            .with_header(HeaderName::Accept, JSON)
    }

    /// `GET` of `path` (the API root included, the query too).
    pub fn get(&self, path: &str) -> Result<Request, RequestError> {
        self.make(Verb::Get, path)
    }

    /// A request with a JSON body (or none, for a `DELETE`) and, for a change, the `etag` it is conditional on, as Google
    /// gave it (quotes included).
    pub fn write(
        &self,
        verb: Verb,
        path: &str,
        body: Option<String>,
        version: Option<&str>,
    ) -> Result<Request, RequestError> {
        let mut request = self.make(verb, path)?;
        if let Some(version) = version.filter(|v| !v.is_empty()) {
            request = request.with_header(HeaderName::IfMatch, version)?;
        }
        match body {
            Some(text) => request
                .with_header(HeaderName::ContentType, JSON)?
                .with_body(Body::text(text)),
            None => Ok(request),
        }
    }
}

fn names(body: &[u8], word: &str) -> bool {
    body.windows(word.len())
        .any(|w| w.eq_ignore_ascii_case(word.as_bytes()))
}

/// What a body of an error answer said: the reason words Google puts in `error.errors[].reason`. The body is the start of
/// the answer only (a few KiB), so the words are looked for as text, not parsed.
#[derive(Default)]
pub struct Special {
    expired: Cell<bool>,
}

/// The reasons of a limit that clears by itself: a request rate, a user's rate, the calendar usage limits.
const LIMITS: [&str; 4] = [
    "rateLimitExceeded",
    "userRateLimitExceeded",
    "quotaExceeded",
    "dailyLimitExceeded",
];

/// The reasons of a `410` that says the `updatedMin` (or a token) is no good any more.
const EXPIRED: [&str; 2] = ["fullSyncRequired", "updatedMinTooLongAgo"];

impl Special {
    /// Whether the last classified answer said the `updatedMin` is too old.
    pub fn expired(&self) -> bool {
        self.expired.get()
    }

    pub fn reset(&self) {
        self.expired.set(false);
    }
}

impl Hook for Special {
    fn special(&self, ctx: &Ctx, head: &Head, body: &[u8]) -> Option<Class> {
        match head.status {
            403 | 429 if LIMITS.iter().any(|word| names(body, word)) => Some(Class::TryAgain {
                retry_after: head.retry_after,
            }),
            403 if ctx.op.is_item() && names(body, "forbiddenForNonOrganizer") => {
                Some(Class::ItemRefused(Reason::Rejected))
            }
            410 if ctx.op == Op::Read && EXPIRED.iter().any(|word| names(body, word)) => {
                self.expired.set(true);
                Some(Class::TRY_AGAIN)
            }
            _ => None,
        }
    }
}

/// One answer being received: its head, its bounded body, and the body kept when the status says it holds a resource.
pub struct Inbox {
    probe: Probe,
    head: Option<Head>,
    body: Vec<u8>,
}

impl Default for Inbox {
    fn default() -> Inbox {
        Inbox::new()
    }
}

impl Inbox {
    pub fn new() -> Inbox {
        Inbox {
            probe: Probe::new(),
            head: None,
            body: Vec::new(),
        }
    }

    /// Ready for the answer to the next request.
    pub fn reset(&mut self) {
        *self = Inbox::new();
    }

    pub fn head(&mut self, head: &Head) -> Flow {
        self.head = Some(head.clone());
        self.probe.head(head)
    }

    pub fn piece(&mut self, bytes: &[u8]) -> Flow {
        crate::pause::point();
        let flow = self.probe.piece(bytes);
        let ok = self
            .head
            .as_ref()
            .is_some_and(|h| (200..300).contains(&h.status));
        if ok && flow == Flow::Read {
            self.body.extend_from_slice(bytes);
        }
        flow
    }

    pub fn answered(&self) -> Option<&Head> {
        self.head.as_ref()
    }

    pub fn status(&self) -> Option<u16> {
        self.head.as_ref().map(|h| h.status)
    }

    /// The body went over `K_CONN_BODY_MAX`.
    pub fn exceeded(&self) -> bool {
        self.probe.exceeded()
    }

    pub fn class(&self, ctx: Ctx, hook: &dyn Hook) -> Class {
        self.probe.class(ctx, hook)
    }

    /// The body of a `2xx` answer, once.
    pub fn take(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.body)
    }
}

/// A collection: its items and the token of the page after.
#[derive(Deserialize)]
pub struct Page<'a, T> {
    #[serde(default = "Vec::new")]
    pub items: Vec<T>,
    #[serde(rename = "nextPageToken", borrow, default)]
    pub next: Option<Text<'a>>,
}

/// What the answer being dealt with hands on, staged until the answer is whole.
#[derive(Default)]
pub struct Staged {
    steps: Vec<Step>,
    batcher: Batcher,
}

impl Staged {
    pub fn item(&mut self, item: &RemoteItem) {
        match self.batcher.push(item) {
            Ok(Some(batch)) => self.steps.push(Step::Items(batch)),
            Ok(None) => {}
            Err(_) => self.refuse(fit(&item.link.id, 256), Reason::TooLong),
        }
    }

    pub fn refuse(&mut self, id: Option<String>, reason: Reason) {
        let Some(id) = id else { return };
        self.flush();
        self.steps.push(Step::Refused(Refusal { id, reason }));
    }

    pub fn flush(&mut self) {
        if let Some(batch) = std::mem::take(&mut self.batcher).finish() {
            self.steps.push(Step::Items(batch));
        }
    }

    /// Everything staged, the open batch included.
    pub fn take(&mut self) -> Vec<Step> {
        self.flush();
        std::mem::take(&mut self.steps)
    }

    /// Drops what was staged (the answer turned out to be no good).
    pub fn clear(&mut self) {
        *self = Staged::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read() -> Ctx {
        Ctx {
            kind: crate::connect::Kind::Google,
            op: Op::Read,
        }
    }

    #[test]
    fn a_request_is_bearer_to_the_one_host_and_a_change_carries_its_etag_as_given() {
        let api = Api::new().unwrap();
        let get = api.get("/calendar/v3/users/me/calendarList").unwrap();
        assert_eq!(get.auth, Auth::Bearer);
        assert_eq!(get.host.name(), API_HOST);
        assert_eq!(get.header(HeaderName::Accept), Some("application/json"));
        let patch = api
            .write(
                Verb::Patch,
                "/calendar/v3/calendars/c/events/e",
                Some("{}".to_owned()),
                Some("\"3181\""),
            )
            .unwrap();
        assert_eq!(patch.header(HeaderName::IfMatch), Some("\"3181\""));
        assert_eq!(
            patch.header(HeaderName::ContentType),
            Some("application/json")
        );
        let delete = api
            .write(
                Verb::Delete,
                "/calendar/v3/calendars/c/events/e",
                None,
                Some(""),
            )
            .unwrap();
        assert_eq!(delete.header(HeaderName::IfMatch), None);
        assert!(delete.body().is_empty());
    }

    #[test]
    fn a_limit_that_clears_is_try_again_with_the_servers_wait_on_either_status() {
        let hook = Special::default();
        let head = Head {
            status: 403,
            retry_after: Some(7),
            ..Head::default()
        };
        let body =
            br#"{"error":{"errors":[{"domain":"usageLimits","reason":"userRateLimitExceeded"}]}}"#;
        assert_eq!(
            hook.special(&read(), &head, body),
            Some(Class::TryAgain {
                retry_after: Some(7)
            })
        );
        let head = Head::status(429);
        assert_eq!(
            hook.special(
                &read(),
                &head,
                br#"{"error":{"errors":[{"reason":"rateLimitExceeded"}]}}"#
            ),
            Some(Class::TRY_AGAIN)
        );
        // any other 403 is the table's: a permission problem
        assert_eq!(
            hook.special(
                &read(),
                &Head::status(403),
                br#"{"error":{"errors":[{"reason":"forbidden"}]}}"#
            ),
            None
        );
    }

    #[test]
    fn an_updated_min_that_is_too_old_is_known_on_a_read_only() {
        let hook = Special::default();
        let body = br#"{"error":{"errors":[{"reason":"updatedMinTooLongAgo"}],"code":410}}"#;
        assert!(hook.special(&read(), &Head::status(410), body).is_some());
        assert!(hook.expired());
        hook.reset();
        assert!(!hook.expired());
        let delete = Ctx {
            kind: crate::connect::Kind::Google,
            op: Op::Delete,
        };
        assert!(hook.special(&delete, &Head::status(410), body).is_none());
        assert!(hook
            .special(
                &read(),
                &Head::status(410),
                br#"{"error":{"errors":[{"reason":"deleted"}]}}"#
            )
            .is_none());
        assert!(!hook.expired());
    }

    #[test]
    fn a_change_a_non_organizer_may_not_make_is_that_items_refusal() {
        let hook = Special::default();
        let update = Ctx {
            kind: crate::connect::Kind::Google,
            op: Op::Update,
        };
        let body = br#"{"error":{"errors":[{"reason":"forbiddenForNonOrganizer"}]}}"#;
        assert_eq!(
            hook.special(&update, &Head::status(403), body),
            Some(Class::ItemRefused(Reason::Rejected))
        );
        assert_eq!(hook.special(&read(), &Head::status(403), body), None);
    }
}

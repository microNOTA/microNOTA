// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Google's calendar against a scripted server. The shapes are Google's reference pages for `events.list`, `events.insert`, the
//! `Event` resource, `calendarList.list` and the errors guide (provisional until recorded answers exist, read 2026-11-20):
//! `fixtures/` holds the examples, the scenario tests build their answers from the same property names. The moving server
//! (events that change, an `updatedMin` that filters) is `FakeGoogle` in the simulation's tests.

mod calendars;
mod read;
mod serve;
mod tasks_read;
mod tasks_write;
mod write;

use std::collections::VecDeque;

use serde_json::{json, Value};

use super::calendar::{Read, ReadSpec};
use super::Api;
use crate::connect::conv::{
    exchange, Answer, Auth, Class, Conversation, Flow, Head, HeaderName, Hosts, RemoteItem,
    Request, Step, Transport, Verb,
};
use crate::connect::tests::epoch;
use crate::connect::{ConnSettings, Kind, ReadCursor, Reason, Window};
use crate::date::CivilDate;
use crate::params::P_CONN_TRIES;
use crate::time::UnixSecs;
use crate::transcribe::answer::NetKind;
use crate::tz::TzRule;
use crate::tzdb;

pub(super) const CAL: &str = "team@group.calendar.google.com";
pub(super) const CAL_PATH: &str = "/calendar/v3/calendars/team%40group.calendar.google.com/events";

/// 2026-11-19 12:00 UTC.
pub(super) const NOW: i64 = 1_795_089_600;

pub(super) fn today() -> CivilDate {
    CivilDate::new(2026, 11, 19).unwrap()
}

/// 2026-11-12 to 2027-02-17.
pub(super) fn window() -> Window {
    Window::around(today()).unwrap()
}

pub(super) fn berlin() -> TzRule {
    tzdb::lookup("Europe/Berlin").unwrap()
}

pub(super) fn hosts() -> Hosts {
    Hosts::of(&ConnSettings::new(Kind::Google, epoch()), None).unwrap()
}

pub(super) fn api() -> Api {
    Api::new().unwrap()
}

/// What the server answers to a request.
#[derive(Clone)]
pub(super) enum Reply {
    Json(u16, String),
    Plain(u16),
    Throttled(u16, u32, String),
    /// The status and the start of the body, then the connection breaks.
    Broken(String, usize),
    Net(NetKind),
}

pub(super) fn json(status: u16, value: &Value) -> Reply {
    Reply::Json(status, value.to_string())
}

pub(super) fn ok(value: &Value) -> Reply {
    json(200, value)
}

pub(super) fn fixture(status: u16, text: &str) -> Reply {
    Reply::Json(status, text.to_owned())
}

/// One request as the server saw it.
#[derive(Debug, Clone)]
pub(super) struct Sent {
    pub verb: Verb,
    pub path: String,
    pub auth: Auth,
    pub if_match: Option<String>,
    pub body: String,
}

impl Sent {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }

    /// The value of a query parameter, still escaped.
    pub fn param(&self, name: &str) -> Option<String> {
        let query = self.path.split_once('?')?.1;
        query
            .split('&')
            .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
            .map(str::to_owned)
    }
}

/// Rules are asked in order: the first whose verb is the request's and whose text is in its path answers; the last reply of a
/// rule repeats.
pub(super) struct Google {
    rules: Vec<(Verb, String, VecDeque<Reply>)>,
    pub sent: Vec<Sent>,
    pub piece: usize,
}

impl Google {
    pub fn new() -> Google {
        Google {
            rules: Vec::new(),
            sent: Vec::new(),
            piece: 900,
        }
    }

    pub fn on(self, verb: Verb, path: &str, reply: Reply) -> Google {
        self.then(verb, path, vec![reply])
    }

    pub fn then(mut self, verb: Verb, path: &str, replies: Vec<Reply>) -> Google {
        self.rules.push((verb, path.to_owned(), replies.into()));
        self
    }

    pub fn paths(&self) -> Vec<String> {
        self.sent.iter().map(|s| s.path.clone()).collect()
    }
}

impl Transport for Google {
    fn send(&mut self, request: &Request, answer: &mut dyn Answer) -> Result<(), NetKind> {
        let body: String = request
            .body()
            .pieces()
            .iter()
            .map(|p| String::from_utf8_lossy(p.bytes()).into_owned())
            .collect();
        self.sent.push(Sent {
            verb: request.verb,
            path: request.path().to_owned(),
            auth: request.auth,
            if_match: request.header(HeaderName::IfMatch).map(str::to_owned),
            body,
        });
        let rule = self.rules.iter_mut().find(|(verb, text, _)| {
            *verb == request.verb && request.path().contains(text.as_str())
        });
        let reply = match rule {
            Some((_, _, queue)) if queue.len() > 1 => queue.pop_front(),
            Some((_, _, queue)) => queue.front().cloned(),
            None => None,
        }
        .unwrap_or(Reply::Plain(404));
        let (head, text, cut) = match reply {
            Reply::Net(kind) => return Err(kind),
            Reply::Json(status, text) => (Head::status(status), text, None),
            Reply::Plain(status) => (Head::status(status), "{}".to_owned(), None),
            Reply::Throttled(status, secs, text) => (
                Head {
                    status,
                    retry_after: Some(secs),
                    ..Head::default()
                },
                text,
                None,
            ),
            Reply::Broken(text, at) => (Head::status(200), text, Some(at)),
        };
        if answer.head(&head) == Flow::Stop {
            return Ok(());
        }
        let bytes = text.as_bytes();
        let bytes = &bytes[..cut.map_or(bytes.len(), |at| at.min(bytes.len()))];
        for piece in bytes.chunks(self.piece.max(1)) {
            if answer.piece(piece) == Flow::Stop {
                return Ok(());
            }
        }
        if cut.is_some() {
            return Err(NetKind::Lost);
        }
        Ok(())
    }
}

/// What a phase saw of a read.
#[derive(Default)]
pub(super) struct Got {
    pub items: Vec<RemoteItem>,
    pub batches: Vec<usize>,
    pub refused: Vec<(String, Reason)>,
    pub failed: Vec<Class>,
    /// `resume()` after each batch of items.
    pub resumes: Vec<Option<ReadCursor>>,
    pub done: bool,
}

impl Got {
    pub fn live(&self) -> Vec<&RemoteItem> {
        self.items.iter().filter(|i| !i.deleted).collect()
    }

    pub fn gone(&self) -> Vec<&RemoteItem> {
        self.items.iter().filter(|i| i.deleted).collect()
    }

    pub fn titles(&self) -> Vec<String> {
        self.live().iter().map(|i| i.fields.title.clone()).collect()
    }

    pub fn item(&self, id: &str) -> &RemoteItem {
        self.live()
            .into_iter()
            .find(|i| i.link.id == id)
            .unwrap_or_else(|| panic!("no item {id}"))
    }
}

/// What the phase does: send, retry a `TryAgain` up to the tries, stop at a problem, collect what comes.
pub(super) fn drive(read: &mut Read, net: &mut Google) -> Got {
    let hosts = hosts();
    let mut got = Got::default();
    let mut tries = 0;
    loop {
        match read.step() {
            Step::Send(request) => exchange(read, &hosts, net, &request),
            Step::Items(batch) => {
                got.batches.push(batch.len());
                got.items.extend(batch.iter().map(|i| i.unwrap()));
                got.resumes.push(read.resume());
            }
            Step::Refused(r) => got.refused.push((r.id, r.reason)),
            Step::Failed(class @ Class::TryAgain { .. }) => {
                got.failed.push(class);
                tries += 1;
                if tries >= P_CONN_TRIES {
                    break;
                }
            }
            Step::Failed(class) => {
                got.failed.push(class);
                break;
            }
            Step::Done => {
                got.done = true;
                break;
            }
            Step::Pushed(_) => panic!("a read pushed"),
        }
    }
    got
}

pub(super) fn spec(cursor: Option<ReadCursor>) -> ReadSpec {
    ReadSpec {
        api: api(),
        calendar: CAL.to_owned(),
        cursor,
        epoch: epoch(),
        zone_name: "Europe/Berlin".to_owned(),
        zone: berlin(),
        window: window(),
        now: UnixSecs::new(NOW),
    }
}

pub(super) fn read(cursor: Option<ReadCursor>) -> Read {
    Read::new(spec(cursor)).unwrap()
}

/// The cursor a whole read leaves: the last day its window covered and the time it began.
pub(super) fn cursor(to: &str, since: i64) -> Option<ReadCursor> {
    Some(ReadCursor {
        token: Some(to.to_owned()),
        page: None,
        since: Some(since),
    })
}

pub(super) type Parts = Option<(Option<String>, Option<String>, Option<i64>)>;

/// A cursor as its three parts (a cursor has no `Debug`: it holds places).
pub(super) fn parts(cursor: &Option<ReadCursor>) -> Parts {
    cursor
        .as_ref()
        .map(|c| (c.token.clone(), c.page.clone(), c.since))
}

/// A timed event as Google writes it (the `Event` resource's property names), made in Berlin.
pub(super) fn event(id: &str, summary: &str, start: &str, end: &str) -> Value {
    json!({
        "kind": "calendar#event",
        "etag": format!("\"ek-{id}\""),
        "id": id,
        "status": "confirmed",
        "htmlLink": "https://www.google.com/calendar/event?eid=x",
        "created": "2026-10-01T08:00:00.000Z",
        "updated": "2026-11-01T10:15:30.250Z",
        "summary": summary,
        "creator": {"email": "me@example.com", "self": true},
        "organizer": {"email": "me@example.com", "self": true},
        "start": {"dateTime": start, "timeZone": "Europe/Berlin"},
        "end": {"dateTime": end, "timeZone": "Europe/Berlin"},
        "iCalUID": format!("{id}@google.com"),
        "sequence": 0,
        "attendees": [{"email": "samantha@example.com", "responseStatus": "accepted"}],
        "reminders": {"useDefault": false, "overrides": [{"method": "popup", "minutes": 15}]},
        "eventType": "default",
    })
}

pub(super) fn cancelled(id: &str) -> Value {
    json!({"kind": "calendar#event", "id": id, "status": "cancelled"})
}

/// A list answer: its events and the token of the page after.
pub(super) fn page(items: &[Value], next: Option<&str>) -> Reply {
    let mut page = json!({
        "kind": "calendar#events",
        "summary": "Team",
        "timeZone": "Europe/Berlin",
        "accessRole": "owner",
        "items": items,
    });
    if let Some(next) = next {
        page["nextPageToken"] = json!(next);
    } else {
        page["nextSyncToken"] = json!("CPDAlvWDx70CEPDAlvWDx70CGAU=");
    }
    ok(&page)
}

pub(super) fn throttled(status: u16, secs: u32) -> Reply {
    Reply::Throttled(
        status,
        secs,
        include_str!("fixtures/error_rate_limit.json").to_owned(),
    )
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Graph's calendar against a scripted server. The shapes are Microsoft's reference pages for the `event` resource, `event:
//! delta`, `calendar: list`, `event: create` and `dateTimeTimeZone` (provisional until recorded answers exist, read
//! 2026-11-20): `fixtures/graph/` holds the examples as the pages print them, the scenario tests build their answers from the
//! same property names; the To Do files (`todo_*`) rest on the `todoTask`, `todoTaskList` and `linkedResource` pages the same
//! way (`fixtures/README.md` names each page and the date). The moving server (links that advance, events and tasks that
//! change) is `FakeGraph` in the simulation's tests.

mod calendars;
mod read;
mod todo_lists;
mod todo_read;
mod todo_write;
mod write;

use std::collections::VecDeque;

use serde_json::{json, Value};

use super::calendar::{Read, ReadSpec};
use super::Api;
use crate::connect::conv::Hosts;
use crate::connect::conv::{
    exchange, Answer, Auth, Class, Conversation, Flow, Head, HeaderName, RemoteItem, Request, Step,
    Transport, Verb,
};
use crate::connect::tests::epoch;
use crate::connect::{ConnSettings, Kind, ReadCursor, Reason, Window};
use crate::date::CivilDate;
use crate::params::P_CONN_TRIES;
use crate::transcribe::answer::NetKind;
use crate::tz::TzRule;
use crate::tzdb;

pub(super) const CAL: &str = "AAMkAGI2TGuLAAA=";
pub(super) const LINK: &str = "https://graph.microsoft.com/v1.0/me/calendars/AAMkAGI2TGuLAAA=/calendarView/delta?$deltatoken=d1";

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
    Hosts::of(&ConnSettings::new(Kind::Microsoft, epoch()), None).unwrap()
}

pub(super) fn api() -> Api {
    Api::new().unwrap()
}

/// What the server answers to a request.
#[derive(Clone)]
pub(super) enum Reply {
    Json(u16, String),
    Plain(u16),
    Throttled(u16, u32),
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

/// One request as the server saw it.
#[derive(Debug, Clone)]
pub(super) struct Sent {
    pub verb: Verb,
    pub path: String,
    pub auth: Auth,
    pub prefer: Option<String>,
    pub if_match: Option<String>,
    pub body: String,
}

impl Sent {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

/// Rules are asked in order: the first whose verb is the request's and whose text is in its path answers; the last reply of a
/// rule repeats.
pub(super) struct Graph {
    rules: Vec<(Verb, String, VecDeque<Reply>)>,
    pub sent: Vec<Sent>,
    pub piece: usize,
}

impl Graph {
    pub fn new() -> Graph {
        Graph {
            rules: Vec::new(),
            sent: Vec::new(),
            piece: 900,
        }
    }

    pub fn on(self, verb: Verb, path: &str, reply: Reply) -> Graph {
        self.then(verb, path, vec![reply])
    }

    pub fn then(mut self, verb: Verb, path: &str, replies: Vec<Reply>) -> Graph {
        self.rules.push((verb, path.to_owned(), replies.into()));
        self
    }

    pub fn paths(&self) -> Vec<String> {
        self.sent.iter().map(|s| s.path.clone()).collect()
    }
}

impl Transport for Graph {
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
            prefer: request.header(HeaderName::Prefer).map(str::to_owned),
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
            Reply::Throttled(status, secs) => (
                Head {
                    status,
                    retry_after: Some(secs),
                    ..Head::default()
                },
                r#"{"error":{"code":"TooManyRequests","message":"slow down"}}"#.to_owned(),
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
pub(super) fn drive(read: &mut Read, net: &mut Graph) -> Got {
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

pub(super) fn spec(cursor: Option<ReadCursor>, margin: &[&str]) -> ReadSpec {
    ReadSpec {
        api: api(),
        calendar: CAL.to_owned(),
        cursor,
        epoch: epoch(),
        zone: berlin(),
        window: window(),
        margin: margin.iter().map(|m| (*m).to_owned()).collect(),
    }
}

pub(super) fn token(link: &str, since: Option<i64>) -> Option<ReadCursor> {
    Some(ReadCursor {
        token: Some(link.to_owned()),
        page: None,
        since,
    })
}

pub(super) fn page_cursor(
    token: Option<&str>,
    page: &str,
    since: Option<i64>,
) -> Option<ReadCursor> {
    Some(ReadCursor {
        token: token.map(str::to_owned),
        page: Some(page.to_owned()),
        since,
    })
}

pub(super) fn read(cursor: Option<ReadCursor>, margin: &[&str]) -> Read {
    Read::new(spec(cursor, margin)).unwrap()
}

/// An event as Graph writes it (the `event` resource's property names): UTC times, made in Berlin.
pub(super) fn event(id: &str, subject: &str, start: &str, end: &str) -> Value {
    json!({
        "@odata.etag": format!("W/\"ck-{id}\""),
        "id": id,
        "createdDateTime": "2026-10-01T08:00:00.1234567Z",
        "lastModifiedDateTime": "2026-11-01T10:15:30.2500000Z",
        "changeKey": format!("ck-{id}"),
        "categories": [],
        "originalStartTimeZone": "W. Europe Standard Time",
        "originalEndTimeZone": "W. Europe Standard Time",
        "iCalUId": "040000008200E00074C5B7101A82E008",
        "reminderMinutesBeforeStart": 15,
        "isReminderOn": true,
        "hasAttachments": false,
        "subject": subject,
        "bodyPreview": "",
        "importance": "normal",
        "isAllDay": false,
        "isCancelled": false,
        "seriesMasterId": null,
        "showAs": "busy",
        "type": "singleInstance",
        "body": {"contentType": "text", "content": ""},
        "start": {"dateTime": format!("{start}.0000000"), "timeZone": "UTC"},
        "end": {"dateTime": format!("{end}.0000000"), "timeZone": "UTC"},
        "location": {"displayName": "", "locationType": "default"},
        "attendees": [{"type": "required", "emailAddress": {"name": "Samantha Booth", "address": "samanthab@contoso.com"}}],
        "organizer": {"emailAddress": {"name": "Dana Swope", "address": "danas@contoso.com"}},
    })
}

/// A delta answer: its events and the link that continues or ends it.
pub(super) fn delta(events: &[Value], next: Option<&str>, done: Option<&str>) -> Reply {
    let mut page = json!({
        "@odata.context": "https://graph.microsoft.com/v1.0/$metadata#Collection(microsoft.graph.event)",
        "value": events,
    });
    if let Some(next) = next {
        page["@odata.nextLink"] = json!(next);
    }
    if let Some(done) = done {
        page["@odata.deltaLink"] = json!(done);
    }
    ok(&page)
}

pub(super) fn removed(id: &str) -> Value {
    json!({"id": id, "@removed": {"reason": "deleted"}})
}

pub(super) fn gone_error() -> Reply {
    json(
        410,
        &json!({"error": {"code": "syncStateNotFound", "message": "The sync state generation is not found. Reset your sync state and retry."}}),
    )
}

pub(super) type Parts = Option<(Option<String>, Option<String>, Option<i64>)>;

/// A cursor as its three parts (a cursor has no `Debug`: it holds links).
pub(super) fn parts(cursor: &Option<ReadCursor>) -> Parts {
    cursor
        .as_ref()
        .map(|c| (c.token.clone(), c.page.clone(), c.since))
}

pub(super) fn parts_all(cursors: &[Option<ReadCursor>]) -> Vec<Parts> {
    cursors.iter().map(parts).collect()
}

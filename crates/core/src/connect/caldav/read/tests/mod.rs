// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The read against a scripted server: recorded Radicale answers, the RFC and sabre shapes, and objects written for each case.
//! The server here answers by what a request says (verb and words of its body), in pieces, and notes what it was asked; the moving
//! server (tokens that advance, objects that change) is `FakeDav` in the simulation's tests.

mod flow;
mod known;
mod map;
mod nextcloud;
mod series;
mod tasks;

use std::collections::VecDeque;

use super::{Known, KnownLink, Read, ReadSpec, Versions};
use crate::connect::caldav::tests::hosts;
use crate::connect::caldav::Want;
use crate::connect::conv::{
    exchange, Answer, Class, Conversation, Flow, Head, HeaderName, Host, RemoteItem, Request, Step,
    Transport, Verb,
};
use crate::connect::tests::epoch;
use crate::connect::{ReadCursor, Reason, Seen, Window};
use crate::date::CivilDate;
use crate::params::P_CONN_TRIES;
use crate::transcribe::answer::NetKind;
use crate::tz::TzRule;
use crate::tzdb;

pub(super) const SITE: &str = "dav.example.test";
pub(super) const CAL: &str = "/user/calendar/";
pub(super) const TOKEN0: &str = "http://radicale.org/ns/sync/0001";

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

pub(super) fn host() -> Host {
    Host::new(SITE, 443).unwrap()
}

/// What the server answers to a request.
#[derive(Clone)]
pub(super) enum Reply {
    Xml(u16, String),
    Plain(u16),
    /// The status and the start of the body, then the connection breaks.
    Broken(String, usize),
    Net(NetKind),
}

pub(super) fn xml(body: &str) -> Reply {
    Reply::Xml(207, body.to_owned())
}

/// One request as the server saw it.
#[derive(Debug, Clone)]
pub(super) struct Sent {
    pub verb: Verb,
    pub depth: String,
    pub path: String,
    pub body: String,
}

pub(super) struct Dav {
    rules: Vec<(Verb, Vec<String>, VecDeque<Reply>)>,
    pub sent: Vec<Sent>,
    pub piece: usize,
}

impl Dav {
    pub fn new() -> Dav {
        Dav {
            rules: Vec::new(),
            sent: Vec::new(),
            piece: 700,
        }
    }

    /// The first rule whose verb is the request's and whose words are all in its body answers; the last reply of a rule repeats.
    pub fn on(self, verb: Verb, words: &[&str], reply: Reply) -> Dav {
        self.then(verb, words, vec![reply])
    }

    pub fn then(mut self, verb: Verb, words: &[&str], replies: Vec<Reply>) -> Dav {
        let words = words.iter().map(|w| (*w).to_owned()).collect();
        self.rules.push((verb, words, replies.into()));
        self
    }

    pub fn reports(&self, word: &str) -> Vec<&Sent> {
        self.sent
            .iter()
            .filter(|s| s.verb == Verb::Report && s.body.contains(word))
            .collect()
    }
}

impl Transport for Dav {
    fn send(&mut self, request: &Request, answer: &mut dyn Answer) -> Result<(), NetKind> {
        let body: String = request
            .body()
            .pieces()
            .iter()
            .map(|p| String::from_utf8_lossy(p.bytes()).into_owned())
            .collect();
        self.sent.push(Sent {
            verb: request.verb,
            depth: request.header(HeaderName::Depth).unwrap_or("-").to_owned(),
            path: request.path().to_owned(),
            body: body.clone(),
        });
        let rule = self.rules.iter_mut().find(|(verb, words, _)| {
            *verb == request.verb && words.iter().all(|w| body.contains(w))
        });
        let reply = match rule {
            Some((_, _, queue)) if queue.len() > 1 => queue.pop_front(),
            Some((_, _, queue)) => queue.front().cloned(),
            None => None,
        }
        .unwrap_or(Reply::Plain(404));
        let (status, text, cut) = match reply {
            Reply::Net(kind) => return Err(kind),
            Reply::Xml(status, text) => (status, text, None),
            Reply::Plain(status) => (status, "nothing here".to_owned(), None),
            Reply::Broken(text, at) => (207, text, Some(at)),
        };
        if answer.head(&Head::status(status)) == Flow::Stop {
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

/// What a page of the phase saw of a read.
#[derive(Default)]
pub(super) struct Got {
    pub items: Vec<RemoteItem>,
    pub batches: Vec<usize>,
    pub refused: Vec<(String, Reason)>,
    pub failed: Vec<Class>,
    pub listed: Vec<Seen>,
    /// `resume()` after each batch of items.
    pub resumes: Vec<Option<ReadCursor>>,
    pub done: bool,
}

impl Got {
    /// The live items (not deletions) as `(id, occurrence)`.
    pub fn live(&self) -> Vec<&RemoteItem> {
        self.items.iter().filter(|i| !i.deleted).collect()
    }

    pub fn gone(&self) -> Vec<&RemoteItem> {
        self.items.iter().filter(|i| i.deleted).collect()
    }

    pub fn item(&self, uid: &str) -> &RemoteItem {
        self.live()
            .into_iter()
            .find(|i| i.link.id == uid)
            .unwrap_or_else(|| panic!("no item {uid}"))
    }
}

/// What a phase does: send, retry a `TryAgain` up to the tries, stop at a problem, collect what comes.
pub(super) fn drive(read: &mut Read, dav: &mut Dav) -> Got {
    let hosts = hosts(&format!("https://{SITE}"), None);
    let mut got = Got::default();
    let mut tries = 0;
    loop {
        let step = read.step();
        got.listed.extend(read.take_listed());
        match step {
            Step::Send(request) => exchange(read, &hosts, dav, &request),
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

pub(super) fn spec(cursor: Option<ReadCursor>, known: Box<dyn Known>) -> ReadSpec {
    ReadSpec {
        host: host(),
        collection: CAL.to_owned(),
        want: Want::Events,
        cursor,
        epoch: epoch(),
        zone: berlin(),
        window: Some(window()),
        entered: None,
        known,
    }
}

pub(super) fn token(t: &str) -> Option<ReadCursor> {
    Some(ReadCursor {
        token: Some(t.to_owned()),
        page: None,
        since: None,
    })
}

pub(super) fn read(
    cursor: Option<ReadCursor>,
    known: Vec<(&str, &str, &str, Option<&str>)>,
) -> Read {
    Read::new(spec(cursor, Box::new(links(known)))).unwrap()
}

/// `(href, uid, etag, occurrence)`.
pub(super) fn links(known: Vec<(&str, &str, &str, Option<&str>)>) -> Versions {
    Versions::new(known.into_iter().map(|(href, id, version, occ)| {
        (
            href.to_owned(),
            KnownLink {
                id: id.to_owned(),
                version: if version.contains('"') {
                    version.to_owned()
                } else {
                    etag(version)
                },
                occ: occ.map(str::to_owned),
            },
        )
    }))
}

// ---- answers

const NS: &str = r#"xmlns="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav""#;

pub(super) fn etag(n: &str) -> String {
    format!("\"{n}\"")
}

pub(super) fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// A `sync-collection` or listing response of a member with its ETag.
pub(super) fn row(href: &str, tag: &str) -> String {
    format!(
        "<response><href>{href}</href><propstat><prop><getetag>{}</getetag></prop><status>HTTP/1.1 200 OK</status></propstat></response>",
        etag(tag)
    )
}

pub(super) fn deleted(href: &str) -> String {
    format!("<response><href>{href}</href><status>HTTP/1.1 404 Not Found</status></response>")
}

/// A `multistatus` with the token first (as Radicale writes it) when there is one.
pub(super) fn report(token: Option<&str>, rows: &[String]) -> String {
    let token = token.map_or(String::new(), |t| format!("<sync-token>{t}</sync-token>"));
    format!(
        "<?xml version='1.0'?><multistatus {NS}>{token}{}</multistatus>",
        rows.concat()
    )
}

/// A report cut at its limit: the collection's own `507` response and the token that continues.
pub(super) fn cut_report(token: &str, rows: &[String]) -> String {
    format!(
        "<?xml version='1.0'?><multistatus {NS}>{}<response><status>HTTP/1.1 507 Insufficient Storage</status><href>{CAL}</href></response><sync-token>{token}</sync-token></multistatus>",
        rows.concat()
    )
}

/// A multiget response of an object.
pub(super) fn object(href: &str, tag: &str, ics: &str) -> String {
    format!(
        "<response><href>{href}</href><propstat><prop><getetag>{}</getetag><C:calendar-data>{}</C:calendar-data></prop><status>HTTP/1.1 200 OK</status></propstat></response>",
        etag(tag),
        escape(ics)
    )
}

pub(super) fn multistatus(rows: &[String]) -> String {
    format!(
        "<?xml version='1.0'?><multistatus {NS}>{}</multistatus>",
        rows.concat()
    )
}

pub(super) fn multiget_words(hrefs: &[&str]) -> Vec<String> {
    let mut words = vec!["calendar-multiget".to_owned()];
    words.extend(hrefs.iter().map(|h| format!(">{h}<")));
    words
}

// ---- objects

pub(super) fn ics(components: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//test//EN\r\n{components}END:VCALENDAR\r\n")
}

pub(super) fn event(uid: &str, lines: &str) -> String {
    format!("BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20261101T120000Z\r\n{lines}\r\nEND:VEVENT\r\n")
}

pub(super) fn todo(uid: &str, lines: &str) -> String {
    format!("BEGIN:VTODO\r\nUID:{uid}\r\nDTSTAMP:20261101T120000Z\r\n{lines}\r\nEND:VTODO\r\n")
}

pub(super) fn href(name: &str) -> String {
    format!("{CAL}{name}.ics")
}

/// The first answers a read of a collection with objects needs: the report and the multiget for `names`.
pub(super) fn server(token: &str, objects: &[(&str, &str, String)]) -> Dav {
    let rows: Vec<String> = objects.iter().map(|(n, t, _)| row(&href(n), t)).collect();
    let datas: Vec<String> = objects
        .iter()
        .map(|(n, t, data)| object(&href(n), t, data))
        .collect();
    Dav::new()
        .on(
            Verb::Report,
            &["sync-collection"],
            xml(&report(Some(token), &rows)),
        )
        .on(
            Verb::Report,
            &["calendar-multiget"],
            xml(&multistatus(&datas)),
        )
}

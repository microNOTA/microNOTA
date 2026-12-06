// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The writes against a scripted server: each request is checked for its method, address and preconditions, the answers
//! are hand-written, and the steps the conversation hands on are collected.

mod faults;
mod items;
mod lists;
mod series;

use std::collections::VecDeque;

use super::{Layout, Write};
use crate::connect::conv::{
    exchange, Answer, Auth, Class, Conversation, Head, HeaderName, Host, Hosts, Pushed, Refusal,
    RemoteFields, Request, Step, Transport, Verb, When,
};
use crate::connect::phase::{Put, Puts};
use crate::connect::tests::epoch;
use crate::connect::{ConnSettings, Kind};
use crate::date::{CivilDate, Clock};
use crate::params::P_CONN_TRIES;
use crate::time::UnixSecs;
use crate::transcribe::answer::NetKind;

pub(super) const HOST: &str = "dav.example.test";
pub(super) const TASKS: &str = "/user/tasks/";
pub(super) const CAL: &str = "/user/cal/";
pub(super) const NOW: i64 = 1_800_000_000;

/// What the scripted server answers.
#[derive(Clone)]
pub(super) enum Reply {
    Status(u16),
    Tag(u16, &'static str),
    Object(&'static str, String),
    Multi(u16, &'static str),
    Net(NetKind),
}

/// One request as the server saw it.
#[derive(Debug, Clone)]
pub(super) struct Seen {
    pub auth: Auth,
    pub if_match: Option<String>,
    pub if_none_match: Option<String>,
    pub body: String,
}

/// A server that expects a list of requests in order.
pub(super) struct Script {
    expected: VecDeque<(Verb, String, Reply)>,
    pub seen: Vec<Seen>,
}

impl Script {
    pub fn new(expected: Vec<(Verb, &str, Reply)>) -> Script {
        Script {
            expected: expected
                .into_iter()
                .map(|(verb, path, reply)| (verb, path.to_owned(), reply))
                .collect(),
            seen: Vec::new(),
        }
    }

    pub fn finished(&self) -> bool {
        self.expected.is_empty()
    }
}

impl Transport for Script {
    fn send(&mut self, request: &Request, answer: &mut dyn Answer) -> Result<(), NetKind> {
        let body: String = request
            .body()
            .pieces()
            .iter()
            .map(|p| String::from_utf8_lossy(p.bytes()).into_owned())
            .collect();
        self.seen.push(Seen {
            auth: request.auth,
            if_match: request.header(HeaderName::IfMatch).map(str::to_owned),
            if_none_match: request.header(HeaderName::IfNoneMatch).map(str::to_owned),
            body,
        });
        let (verb, path, reply) = self
            .expected
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected {:?} {}", request.verb, request.path()));
        assert_eq!(
            (request.verb, request.path()),
            (verb, path.as_str()),
            "the request the script expects"
        );
        let (head, body) = match reply {
            Reply::Net(kind) => return Err(kind),
            Reply::Status(status) => (Head::status(status), "nothing".to_owned()),
            Reply::Tag(status, etag) => (tagged(status, etag), String::new()),
            Reply::Object(etag, text) => (tagged(200, etag), text),
            Reply::Multi(status, text) => (Head::status(status), text.to_owned()),
        };
        if answer.head(&head) == crate::connect::conv::Flow::Stop {
            return Ok(());
        }
        for piece in body.as_bytes().chunks(700) {
            if answer.piece(piece) == crate::connect::conv::Flow::Stop {
                break;
            }
        }
        Ok(())
    }
}

fn tagged(status: u16, etag: &str) -> Head {
    Head {
        etag: Some(etag.to_owned()),
        ..Head::status(status)
    }
}

/// What a push came to.
#[derive(Debug)]
pub(super) enum Out {
    Pushed(Pushed),
    Refused(Refusal),
    Failed(Class),
}

pub(super) fn hosts() -> Hosts {
    let mut settings = ConnSettings::new(Kind::CalDav, epoch());
    settings.url = format!("https://{HOST}");
    Hosts::of(&settings, None).unwrap()
}

pub(super) fn layout() -> Layout {
    Layout {
        events: Some(CAL.to_owned()),
        home: Some("/user/".to_owned()),
    }
}

pub(super) fn host() -> Host {
    Host::new(HOST, 443).unwrap()
}

/// What a phase does: send, retry a `TryAgain` up to the tries, stop at a problem; every step is kept.
pub(super) fn drive(puts: Vec<Put>, script: &mut Script) -> Vec<Out> {
    let mut write = Write::new(
        host(),
        layout(),
        Puts::from_slice(&puts).unwrap(),
        "Europe/Berlin",
        UnixSecs::new(NOW),
    );
    let hosts = hosts();
    let mut out = Vec::new();
    let mut tries = 0;
    loop {
        match write.step() {
            Step::Send(request) => exchange(&mut write, &hosts, script, &request),
            Step::Pushed(pushed) => out.push(Out::Pushed(pushed)),
            Step::Refused(refusal) => out.push(Out::Refused(refusal)),
            Step::Failed(class @ Class::TryAgain { .. }) => {
                out.push(Out::Failed(class));
                tries += 1;
                if tries >= P_CONN_TRIES {
                    break;
                }
            }
            Step::Failed(class) => out.push(Out::Failed(class)),
            Step::Done => break,
            Step::Items(_) => panic!("a write read items"),
        }
    }
    out
}

/// The same, and the script must have been used up.
pub(super) fn run(puts: Vec<Put>, mut script: Script) -> (Vec<Out>, Vec<Seen>) {
    let out = drive(puts, &mut script);
    assert!(script.finished(), "requests the script still expected");
    (out, script.seen)
}

pub(super) fn when(date: &str, time: Option<&str>) -> When {
    When {
        date: CivilDate::parse(date).unwrap(),
        time: time.map(|t| Clock::parse(t).unwrap()),
        zone: time.map(|_| "Europe/Berlin".to_owned()),
    }
}

pub(super) fn task(title: &str) -> RemoteFields {
    RemoteFields {
        list: Some(TASKS.to_owned()),
        title: title.to_owned(),
        priority: Some(0),
        ..RemoteFields::default()
    }
}

pub(super) fn event(title: &str, start: &str, end: &str) -> RemoteFields {
    let (day, from) = start.split_once(' ').unwrap();
    let (_, to) = end.split_once(' ').unwrap();
    RemoteFields {
        title: title.to_owned(),
        start: Some(when(day, Some(from))),
        end: Some(when(day, Some(to))),
        ..RemoteFields::default()
    }
}

pub(super) fn create(key: &str, fields: RemoteFields) -> Put {
    Put::Create {
        key: key.to_owned(),
        fields,
    }
}

/// An update of an item the device has no version of (the check against a change of the other side is not made).
pub(super) fn update(id: &str, href: &str, occ: Option<&str>, fields: RemoteFields) -> Put {
    update_from(id, href, occ, None, fields)
}

/// An update of an item the device linked at `version`.
pub(super) fn update_from(
    id: &str,
    href: &str,
    occ: Option<&str>,
    version: Option<&str>,
    fields: RemoteFields,
) -> Put {
    Put::Update {
        id: id.to_owned(),
        version: version.map(str::to_owned),
        occ: occ.map(str::to_owned),
        href: Some(href.to_owned()),
        fields,
    }
}

pub(super) fn delete(id: &str, href: &str, version: Option<&str>, occ: Option<&str>) -> Put {
    Put::Delete {
        id: id.to_owned(),
        version: version.map(str::to_owned),
        occ: occ.map(str::to_owned),
        href: Some(href.to_owned()),
    }
}

pub(super) fn crlf(text: &str) -> String {
    text.replace('\n', "\r\n")
}

pub(super) fn pushed(out: &[Out], at: usize) -> &Pushed {
    match &out[at] {
        Out::Pushed(p) => p,
        other => panic!("step {at} is {other:?}, not a push"),
    }
}

pub(super) fn refused(out: &[Out], at: usize) -> &Refusal {
    match &out[at] {
        Out::Refused(r) => r,
        other => panic!("step {at} is {other:?}, not a refusal"),
    }
}

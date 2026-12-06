// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Discovery against a scripted server: recorded Radicale answers, the RFC and sabre shapes, redirects, causes and bounds.

mod flow;
mod nextcloud;
mod probe;
mod rows;

use std::collections::VecDeque;

use super::{Cause, Discovery, Found, Want};
use crate::connect::conv::{
    exchange, Answer, Auth, Class, Conversation, Head, HeaderName, Host, Hosts, Request, Step,
    Transport, Verb,
};
use crate::connect::tests::epoch;
use crate::connect::{ConnSettings, Kind};
use crate::params::P_CONN_TRIES;
use crate::transcribe::answer::NetKind;

pub(super) const RADICALE_ROOT: &str =
    include_str!("../../tests/fixtures/caldav/radicale/probe_root.xml");
pub(super) const RADICALE_HOME: &str =
    include_str!("../../tests/fixtures/caldav/radicale/principal_home.xml");
pub(super) const RADICALE_LIST: &str =
    include_str!("../../tests/fixtures/caldav/radicale/home_listing.xml");
pub(super) const RADICALE_CALENDAR: &str =
    include_str!("../../tests/fixtures/caldav/radicale/probe_calendar.xml");
pub(super) const RFC_HOME_SET: &str = include_str!("../../../text/tests/fixtures/rfc/home_set.xml");
pub(super) const RFC_COLLECTIONS: &str =
    include_str!("../../../text/tests/fixtures/rfc/collections.xml");
pub(super) const SABRE_COLLECTIONS: &str =
    include_str!("../../../text/tests/fixtures/shapes/sabre_collections.xml");

pub(super) const SITE: &str = "dav.example.test";

/// What the scripted server answers to a request.
#[derive(Clone)]
pub(super) enum Reply {
    Xml(u16, String),
    Plain(u16),
    Redirect(u16, &'static str),
    Net(NetKind),
}

pub(super) fn xml(body: &str) -> Reply {
    Reply::Xml(207, body.to_owned())
}

/// One request as the server saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Seen {
    pub host: String,
    pub depth: String,
    pub path: String,
    pub auth: Auth,
    pub body: String,
}

/// A server that answers by host, depth and path, in pieces of `piece` bytes, and notes what it was asked.
pub(super) struct Site {
    routes: Vec<(String, VecDeque<Reply>)>,
    pub seen: Vec<Seen>,
    pub piece: usize,
}

impl Site {
    pub fn new() -> Site {
        Site {
            routes: Vec::new(),
            seen: Vec::new(),
            piece: 700,
        }
    }

    /// `on("0 /user/", …)`; the host is the site's. A route answers every time it is asked.
    pub fn on(self, route: &str, reply: Reply) -> Site {
        self.at(SITE, route, reply)
    }

    /// A route set again replaces the first.
    pub fn at(self, host: &str, route: &str, reply: Reply) -> Site {
        self.put(format!("{host} {route}"), VecDeque::from([reply]))
    }

    /// Answers the route with each reply once, then the last again.
    pub fn then(self, route: &str, replies: Vec<Reply>) -> Site {
        self.put(format!("{SITE} {route}"), replies.into())
    }

    fn put(mut self, key: String, queue: VecDeque<Reply>) -> Site {
        self.routes.retain(|(k, _)| *k != key);
        self.routes.push((key, queue));
        self
    }

    pub fn paths(&self) -> Vec<String> {
        self.seen
            .iter()
            .map(|s| format!("{} {} {}", s.host, s.depth, s.path))
            .collect()
    }
}

impl Transport for Site {
    fn send(&mut self, request: &Request, answer: &mut dyn Answer) -> Result<(), NetKind> {
        assert_eq!(request.verb, Verb::Propfind);
        let depth = request.header(HeaderName::Depth).unwrap_or("-").to_owned();
        let body: String = request
            .body()
            .pieces()
            .iter()
            .map(|p| String::from_utf8_lossy(p.bytes()).into_owned())
            .collect();
        self.seen.push(Seen {
            host: request.host.name().to_owned(),
            depth: depth.clone(),
            path: request.path().to_owned(),
            auth: request.auth,
            body,
        });
        let key = format!("{} {depth} {}", request.host.name(), request.path());
        let reply = match self.routes.iter_mut().find(|(k, _)| *k == key) {
            Some((_, queue)) if queue.len() > 1 => queue.pop_front(),
            Some((_, queue)) => queue.front().cloned(),
            None => Some(Reply::Plain(404)),
        };
        let (head, body) = match reply.unwrap_or(Reply::Plain(404)) {
            Reply::Net(kind) => return Err(kind),
            Reply::Xml(status, body) => (Head::status(status), body.into_bytes()),
            Reply::Plain(status) => (Head::status(status), b"nothing here".to_vec()),
            Reply::Redirect(status, to) => (
                Head {
                    status,
                    location: Some(to.to_owned()),
                    ..Head::default()
                },
                b"moved".to_vec(),
            ),
        };
        if answer.head(&head) == crate::connect::conv::Flow::Stop {
            return Ok(());
        }
        for piece in body.chunks(self.piece.max(1)) {
            if answer.piece(piece) == crate::connect::conv::Flow::Stop {
                break;
            }
        }
        Ok(())
    }
}

pub(super) fn hosts(address: &str, confirmed: Option<&Host>) -> Hosts {
    let mut settings = ConnSettings::new(Kind::CalDav, epoch());
    settings.url = address.to_owned();
    Hosts::of(&settings, confirmed).unwrap()
}

/// The classes `Failed` reported on the way, then the result.
pub(super) struct Run {
    pub result: Result<Found, Cause>,
    pub failed: Vec<Class>,
}

/// What a page does: send, retry a `TryAgain` up to the tries, stop at a problem.
pub(super) fn drive(discovery: &mut Discovery, hosts: &Hosts, site: &mut Site) -> Run {
    let mut failed = Vec::new();
    let mut tries = 0;
    loop {
        match discovery.step() {
            Step::Send(request) => exchange(discovery, hosts, site, &request),
            Step::Failed(class @ Class::TryAgain { .. }) => {
                failed.push(class);
                tries += 1;
                if tries >= P_CONN_TRIES {
                    break;
                }
            }
            Step::Failed(class) => {
                failed.push(class);
                break;
            }
            Step::Done => break,
            other => panic!("discovery asked for {other:?}"),
        }
    }
    Run {
        result: discovery.result(),
        failed,
    }
}

pub(super) fn discover(address: &str, want: Want, site: &mut Site) -> Run {
    let mut discovery = Discovery::new(address, want, None).unwrap();
    drive(&mut discovery, &hosts(address, None), site)
}

pub(super) fn radicale() -> Site {
    Site::new()
        .on("0 /.well-known/caldav", Reply::Redirect(301, "/"))
        .on("0 /", xml(RADICALE_ROOT))
        .on("0 /user/", xml(RADICALE_HOME))
        .on("1 /user/", xml(RADICALE_LIST))
}

pub(super) fn url() -> String {
    format!("https://{SITE}")
}

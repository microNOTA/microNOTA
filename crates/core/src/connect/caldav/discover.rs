// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! CalDAV discovery as a [`Conversation`]: from the address the user typed to the calendars and task lists they may choose.
//!
//! A bare address starts at `/.well-known/caldav`, an address with a path at that path. One `PROPFIND` of depth 0 asks for
//! everything at once, so an address that is a calendar ends there; otherwise the answer names the calendar home, or the
//! principal whose answer does, and a `PROPFIND` of depth 1 lists the home. Redirects are followed here (the carrier never
//! follows one), at most `K_CONN_REDIRECTS`, on the same host only: another host stops discovery with [`Found::Moved`] before
//! a request or a credential goes there. The same holds for a home that lives on another host.
//!
//! The driver calls [`Conversation::step`] until `Done` or a `Failed` that is a problem, retries a `Failed(TryAgain)` up to
//! `P_CONN_TRIES` times (asking again repeats the request), and then asks [`Discovery::result`].

use std::collections::VecDeque;

use super::found::{Cause, Collection, Found, Moved, Want};
use super::scan::{Row, Scan};
use crate::connect::conv::{
    Answer, Auth, Body, Class, Conversation, Ctx, Failure, Flow, Head, HeaderName, Host, NoHook,
    Op, Probe, Request, RequestError, Step, Verb,
};
use crate::connect::{Kind, Problem};
use crate::params::{K_CONN_BODY_MAX, K_CONN_REDIRECTS, P_CONN_URL_MAX};
use crate::text::xml::Scanner;

const XML: &str = "application/xml; charset=utf-8";
const WELL_KNOWN: &str = "/.well-known/caldav";

const HEAD: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop>"#;
const TAIL: &str = "</d:prop></d:propfind>";
const COLLECTION: &str = "<d:resourcetype/><d:displayname/><c:supported-calendar-component-set/><d:current-user-privilege-set/><d:sync-token/>";

/// The first look at an address: what it is, and where its principal and calendar home are.
fn probe_body() -> String {
    format!("{HEAD}{COLLECTION}<d:current-user-principal/><c:calendar-home-set/>{TAIL}")
}

fn home_body() -> String {
    format!("{HEAD}<c:calendar-home-set/>{TAIL}")
}

fn listing_body() -> String {
    format!("{HEAD}{COLLECTION}{TAIL}")
}

/// What the request in flight asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The well-known address; a missing one falls back to the address as typed.
    WellKnown,
    /// An address or a redirect's target: a calendar, a home, or a place with a principal.
    Probe,
    /// The principal: its calendar homes.
    Principal,
    /// A home: its calendars.
    Listing,
}

/// Where an `href` or a `Location` points, from the current host's side.
enum Target {
    Here(String),
    There(Host, String),
    Bad,
}

fn target(value: &str, here: &Host) -> Target {
    if value.starts_with('/') {
        return if value.starts_with("//") {
            Target::Bad
        } else {
            Target::Here(value.to_owned())
        };
    }
    match Host::split_url(value) {
        Some((host, path)) if host == *here => Target::Here(path),
        Some((host, path)) => Target::There(host, path),
        None => Target::Bad,
    }
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

/// The next step of a discovery.
enum Run {
    Send(Request),
    Waiting,
    /// The last request may clear by itself: reported once as `Failed`, then sent again.
    Retry(Class),
    Over,
}

/// How it ended, kept until the driver asks.
enum End {
    Found(Found),
    Cause(Cause),
    Failed(Class),
}

/// CalDAV discovery for one connection.
pub struct Discovery {
    want: Want,
    allowed: Vec<Host>,
    host: Host,
    /// The address as typed: where a missing well-known address falls back to.
    start: (Host, String),
    stage: Stage,
    redirects: u32,
    homes: VecDeque<String>,
    listed: Vec<Row>,
    run: Run,
    end: Option<End>,
    reported: bool,
    current: Option<Request>,
    scanner: Scanner,
    scan: Scan,
    probe: Probe,
    head: Option<Head>,
    broken: bool,
}

impl Discovery {
    /// Discovery from `address` (`https` only, at most `P_CONN_URL_MAX`). `confirmed` is the other host the user agreed to
    /// after an earlier discovery ended in [`Found::Moved`].
    pub fn new(
        address: &str,
        want: Want,
        confirmed: Option<&Host>,
    ) -> Result<Discovery, RequestError> {
        if address.len() > P_CONN_URL_MAX {
            return Err(RequestError::Address);
        }
        let (host, path) = Host::split_url(address).ok_or(RequestError::Address)?;
        let bare = matches!(path.as_str(), "/" | "");
        let (stage, first) = if bare {
            (Stage::WellKnown, WELL_KNOWN)
        } else {
            (Stage::Probe, path.as_str())
        };
        let request = Self::probe(&host, first)?;
        let allowed = std::iter::once(host.clone())
            .chain(confirmed.cloned())
            .collect();
        Ok(Discovery {
            want,
            allowed,
            start: (host.clone(), path),
            host,
            stage,
            redirects: 0,
            homes: VecDeque::new(),
            listed: Vec::new(),
            run: Run::Send(request),
            end: None,
            reported: false,
            current: None,
            scanner: Scanner::new(0),
            scan: Scan::default(),
            probe: Probe::new(),
            head: None,
            broken: false,
        })
    }

    /// The final word, after `Done`, after a `Failed` that is a problem, or when the retries are used up. Asked earlier it is
    /// [`Cause::Unreachable`].
    pub fn result(&mut self) -> Result<Found, Cause> {
        match self.end.take() {
            Some(End::Found(found)) => Ok(found),
            Some(End::Cause(cause)) => Err(cause),
            Some(End::Failed(class)) => Err(Cause::of(class)),
            None => Err(Cause::Unreachable),
        }
    }

    fn propfind(
        host: &Host,
        path: &str,
        depth: &str,
        body: String,
    ) -> Result<Request, RequestError> {
        Request::new(Verb::Propfind, host.clone(), path)?
            .with_auth(Auth::Basic)
            .with_header(HeaderName::Depth, depth)?
            .with_header(HeaderName::ContentType, XML)?
            .with_body(Body::text(body))
    }

    fn probe(host: &Host, path: &str) -> Result<Request, RequestError> {
        Self::propfind(host, path, "0", probe_body())
    }

    fn fail(&mut self, class: Class) {
        self.end = Some(End::Failed(class));
        self.run = Run::Over;
    }

    fn finish(&mut self, end: End) {
        self.end = Some(end);
        self.run = Run::Over;
    }

    fn send(&mut self, stage: Stage, built: Result<Request, RequestError>) {
        match built {
            Ok(request) => {
                self.stage = stage;
                self.run = Run::Send(request);
            }
            Err(_) => self.fail(Class::Problem(Problem::Server)),
        }
    }

    /// The answer was a redirect: same host and within the limit, or the user is asked.
    fn redirect(&mut self, head: &Head) {
        let Some(location) = head.location.as_deref() else {
            return self.fail(Class::Problem(Problem::Server));
        };
        match target(location, &self.host) {
            Target::Bad => self.fail(Class::Problem(Problem::Server)),
            Target::There(host, path) if !self.allowed.contains(&host) => {
                self.finish(End::Found(Found::Moved(Moved { host, path })));
            }
            _ if self.redirects >= K_CONN_REDIRECTS => self.fail(Class::Problem(Problem::Server)),
            Target::Here(path) => self.follow(self.host.clone(), &path),
            Target::There(host, path) => self.follow(host, &path),
        }
    }

    fn follow(&mut self, host: Host, path: &str) {
        self.redirects += 1;
        let built = Self::redirected(&host, path, self.stage);
        self.host = host;
        self.send(self.stage, built);
    }

    /// The request a redirect repeats, at its new address: the same question as the stage asks.
    fn redirected(host: &Host, path: &str, stage: Stage) -> Result<Request, RequestError> {
        match stage {
            Stage::WellKnown | Stage::Probe => Self::probe(host, path),
            Stage::Principal => Self::propfind(host, path, "0", home_body()),
            Stage::Listing => Self::propfind(host, path, "1", listing_body()),
        }
    }

    /// The scanned answer to the request of the current stage.
    fn advance(&mut self) {
        let scan = std::mem::take(&mut self.scan);
        match self.stage {
            Stage::WellKnown | Stage::Probe => self.after_probe(scan),
            Stage::Principal => {
                self.homes = self.homes_of(&scan).unwrap_or_default();
                if !self.homes.is_empty() || self.end.is_some() {
                    self.list_next();
                } else {
                    self.fail(Class::Problem(Problem::Server));
                }
            }
            Stage::Listing => {
                self.collect(scan.rows);
                self.list_next();
            }
        }
    }

    fn after_probe(&mut self, scan: Scan) {
        if !scan.rows.is_empty() {
            self.collect(scan.rows);
            return self.conclude();
        }
        if !scan.homes.is_empty() {
            self.homes = self.homes_of(&scan).unwrap_or_default();
            return self.list_next();
        }
        if let Some(principal) = scan.principal.as_deref() {
            return match target(principal, &self.host) {
                Target::Here(path) => {
                    let built = Self::propfind(&self.host, &path, "0", home_body());
                    self.send(Stage::Principal, built);
                }
                Target::There(host, path) => {
                    self.finish(End::Found(Found::Moved(Moved { host, path })));
                }
                Target::Bad => self.fail(Class::Problem(Problem::Server)),
            };
        }
        if scan.plain {
            let at = self.current.as_ref().map(|r| r.path().to_owned());
            self.homes = at.into_iter().collect();
            return self.list_next();
        }
        self.fail(Class::Problem(Problem::Server));
    }

    /// The homes of a scan on this host. A home on another host ends discovery for the user to confirm (and leaves `None`).
    fn homes_of(&mut self, scan: &Scan) -> Option<VecDeque<String>> {
        let mut homes = VecDeque::new();
        for value in &scan.homes {
            match target(value, &self.host) {
                Target::Here(path) => homes.push_back(path),
                Target::There(host, path) if self.allowed.contains(&host) => {
                    self.host = host;
                    homes.push_back(path);
                }
                Target::There(host, path) => {
                    self.finish(End::Found(Found::Moved(Moved { host, path })));
                    return None;
                }
                Target::Bad => {}
            }
        }
        Some(homes)
    }

    fn list_next(&mut self) {
        if self.end.is_some() {
            return;
        }
        match self.homes.pop_front() {
            Some(path) => {
                let built = Self::propfind(&self.host, &path, "1", listing_body());
                self.send(Stage::Listing, built);
            }
            None => self.conclude(),
        }
    }

    fn collect(&mut self, rows: Vec<Row>) {
        for row in rows {
            let here = match target(&row.href, &self.host) {
                Target::Here(path) => path,
                Target::There(..) | Target::Bad => continue,
            };
            self.listed.push(Row { href: here, ..row });
        }
    }

    /// The offered collections: of the kind asked for, writable, each once.
    fn conclude(&mut self) {
        let mut list: Vec<Collection> = Vec::new();
        for row in std::mem::take(&mut self.listed) {
            let Some(id) = row.id() else { continue };
            let collection = Collection {
                name: row.title(),
                events: row.events(),
                tasks: row.tasks(),
                token: row.token.clone(),
                id,
            };
            let twin = list
                .iter()
                .any(|c| crate::text::pct::eq_decoded(&c.id, &collection.id));
            if row.writable() && collection.holds(self.want) && !twin {
                list.push(collection);
            }
        }
        let end = if list.is_empty() {
            End::Cause(Cause::NoCollection)
        } else {
            End::Found(Found::Collections {
                host: self.host.clone(),
                list,
            })
        };
        self.finish(end);
    }

    fn well_known_missing(&mut self, status: u16) -> bool {
        if self.stage != Stage::WellKnown || !matches!(status, 404 | 405 | 410 | 501) {
            return false;
        }
        let (host, path) = self.start.clone();
        let built = Self::probe(&host, &path);
        self.host = host;
        self.send(Stage::Probe, built);
        true
    }
}

impl Answer for Discovery {
    fn head(&mut self, head: &Head) -> Flow {
        self.head = Some(head.clone());
        let flow = self.probe.head(head);
        if is_redirect(head.status) {
            Flow::Stop
        } else {
            flow
        }
    }

    fn piece(&mut self, bytes: &[u8]) -> Flow {
        crate::pause::point();
        let flow = self.probe.piece(bytes);
        let ok = self
            .head
            .as_ref()
            .is_some_and(|h| (200..300).contains(&h.status));
        if !ok || flow == Flow::Stop || self.broken {
            return flow;
        }
        let scan = &mut self.scan;
        if self
            .scanner
            .feed(bytes, &mut |event| scan.event(event))
            .is_err()
        {
            self.broken = true;
            return Flow::Stop;
        }
        flow
    }
}

impl Conversation for Discovery {
    fn step(&mut self) -> Step {
        match std::mem::replace(&mut self.run, Run::Waiting) {
            Run::Send(request) => {
                self.current = Some(request.clone());
                self.probe = Probe::new();
                self.scanner.reset();
                self.scan = Scan::default();
                self.head = None;
                self.broken = false;
                Step::Send(request)
            }
            Run::Retry(class) => {
                self.run = self.current.clone().map_or(Run::Over, Run::Send);
                Step::Failed(class)
            }
            Run::Waiting | Run::Over => {
                self.run = Run::Over;
                match (&self.end, self.reported) {
                    (Some(End::Failed(class)), false) => {
                        self.reported = true;
                        Step::Failed(*class)
                    }
                    _ => Step::Done,
                }
            }
        }
    }

    fn end(&mut self) {
        let Some(head) = self.head.clone() else {
            return self.failed(Failure::Malformed);
        };
        if is_redirect(head.status) {
            return self.redirect(&head);
        }
        let ctx = Ctx {
            kind: Kind::CalDav,
            op: Op::Discover,
        };
        if self.probe.seen() > K_CONN_BODY_MAX as u64 {
            return self.fail(Class::Problem(Problem::Server));
        }
        match self.probe.class(ctx, &NoHook) {
            Class::Ok if (200..300).contains(&head.status) => {
                let sound = !self.broken && self.scanner.finish().is_ok();
                if sound {
                    self.advance();
                } else {
                    self.fail(Class::Problem(Problem::Server));
                }
            }
            Class::TryAgain { retry_after } => {
                self.run = Run::Retry(Class::TryAgain { retry_after })
            }
            Class::Problem(problem) => {
                if !self.well_known_missing(head.status) {
                    self.fail(Class::Problem(problem));
                }
            }
            Class::Ok | Class::ItemRefused(_) => self.fail(Class::Problem(Problem::Server)),
        }
    }

    fn failed(&mut self, failure: Failure) {
        match failure.class(Op::Discover) {
            Class::TryAgain { .. } if matches!(failure, Failure::TooLarge | Failure::Malformed) => {
                self.fail(Class::Problem(Problem::Server));
            }
            class @ Class::TryAgain { .. } => self.run = Run::Retry(class),
            class => self.fail(class),
        }
    }
}

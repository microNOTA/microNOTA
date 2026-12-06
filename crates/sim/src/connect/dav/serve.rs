// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fake CalDAV server's answers: routing a request by verb and address, the properties of each kind of resource, the
//! reports, and the writes with their preconditions. XML is written in Radicale's style or sabre's (`Style`).

use nota_core::connect::conv::{Auth, HeaderName, Request, Verb};

use super::doc::{self, escape, Node};
use super::query;
use super::store::{self, Bad, Coll, Comp, Stored};
use super::{FakeDav, Style, Tokens};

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

    fn xml(status: u16, body: String) -> Out {
        Out {
            body,
            ..Out::status(status)
        }
    }
}

/// What an address names.
enum Res {
    Place {
        root: bool,
        principal: bool,
        home: bool,
    },
    /// Under the home: a collection (`name` is `None`) or an object, whether or not it exists.
    Child {
        id: String,
        name: Option<String>,
    },
    Other,
}

/// A resource to write properties of.
enum Prop<'a> {
    Place {
        root: bool,
        principal: bool,
        home: bool,
    },
    Coll(&'a Coll),
    Object(&'a Coll, &'a Stored),
}

const CALDAV_NAMES: [&str; 4] = [
    "calendar-home-set",
    "supported-calendar-component-set",
    "calendar-data",
    "calendar-description",
];

fn status_line(status: u16) -> &'static str {
    match status {
        200 => "HTTP/1.1 200 OK",
        403 => "HTTP/1.1 403 Forbidden",
        404 => "HTTP/1.1 404 Not Found",
        424 => "HTTP/1.1 424 Failed Dependency",
        507 => "HTTP/1.1 507 Insufficient Storage",
        _ => "HTTP/1.1 500 Internal Server Error",
    }
}

fn norm(path: &str) -> &str {
    path.trim_end_matches('/')
}

/// The list in an `If-Match` or `If-None-Match` value holds the tag (or is `*`).
fn lists(value: &str, etag: &str) -> bool {
    let value = value.trim();
    value == "*" || value.split(',').any(|t| t.trim() == etag)
}

impl FakeDav {
    pub(super) fn route(&mut self, req: &Request) -> Out {
        let path = doc::decode(req.path().split('?').next().unwrap_or_default());
        if let Some(out) = self.redirected(&path) {
            return out;
        }
        if !self.login || req.auth == Auth::None {
            return Out::status(401);
        }
        let res = self.resolve(&path);
        match req.verb {
            Verb::Propfind => self.propfind(req, &res),
            Verb::Report => self.report(req, &res),
            Verb::Get => self.get(&res),
            Verb::Put => self.put_object(req, &res),
            Verb::Delete => self.delete(req, &res),
            Verb::Mkcol => self.mkcol(req, &res),
            Verb::Proppatch => self.proppatch(req, &res),
            Verb::Post | Verb::Patch => Out::status(405),
        }
    }

    fn redirected(&self, path: &str) -> Option<Out> {
        self.redirects
            .iter()
            .find(|(from, _, _)| norm(from) == norm(path))
            .map(|(_, status, location)| Out {
                location: Some(location.clone()),
                ..Out::status(*status)
            })
    }

    fn resolve(&self, path: &str) -> Res {
        let p = norm(path);
        let root = p == norm(&self.layout.root);
        let principal = p == norm(&self.layout.principal);
        let home = p == norm(&self.layout.home);
        if root || principal || home {
            return Res::Place {
                root,
                principal,
                home,
            };
        }
        let rest = p
            .strip_prefix(norm(&self.layout.home))
            .and_then(|r| r.strip_prefix('/'));
        match rest.map(|r| r.split_once('/')) {
            Some(None) => Res::Child {
                id: rest.unwrap_or_default().to_owned(),
                name: None,
            },
            Some(Some((id, name))) if !name.contains('/') => Res::Child {
                id: id.to_owned(),
                name: Some(name.to_owned()),
            },
            _ => Res::Other,
        }
    }

    // ---- XML

    fn prefixes(&self) -> (&'static str, &'static str) {
        match self.style {
            Style::Default => ("", "C:"),
            Style::Prefixed => ("d:", "cal:"),
        }
    }

    fn d(&self, tag: &str, inner: &str) -> String {
        let (dav, _) = self.prefixes();
        format!("<{dav}{tag}>{inner}</{dav}{tag}>")
    }

    fn d0(&self, tag: &str) -> String {
        let (dav, _) = self.prefixes();
        format!("<{dav}{tag}/>")
    }

    fn c(&self, tag: &str, inner: &str) -> String {
        let (_, cal) = self.prefixes();
        format!("<{cal}{tag}>{inner}</{cal}{tag}>")
    }

    fn c0(&self, tag: &str) -> String {
        let (_, cal) = self.prefixes();
        format!("<{cal}{tag}/>")
    }

    /// An element of the right namespace with no content (a property asked for that the resource does not have).
    fn empty(&self, name: &str) -> String {
        if CALDAV_NAMES.contains(&name) {
            self.c0(name)
        } else {
            self.d0(name)
        }
    }

    fn document(&self, root: &str, inner: &str) -> String {
        match self.style {
            Style::Default => format!(
                "<?xml version='1.0' encoding='utf-8'?>\n<{root} xmlns=\"DAV:\" xmlns:C=\"urn:ietf:params:xml:ns:caldav\">{inner}</{root}>"
            ),
            Style::Prefixed => format!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<d:{root} xmlns:d=\"DAV:\" xmlns:s=\"http://sabredav.org/ns\" xmlns:cal=\"urn:ietf:params:xml:ns:caldav\">{inner}</d:{root}>"
            ),
        }
    }

    pub(super) fn multistatus(&self, inner: &str) -> String {
        self.document("multistatus", inner)
    }

    /// A precondition failure of WebDAV (`DAV:` condition).
    fn refused(&self, status: u16, condition: &str) -> Out {
        Out::xml(status, self.document("error", &self.d0(condition)))
    }

    /// Nextcloud's answer to a `limit` on a first report.
    fn unsupported_limit(&self) -> Out {
        let inner = format!(
            "{}{}{}",
            "<s:exception>OCA\\DAV\\Exception\\UnsupportedLimitOnInitialSyncException</s:exception>",
            "<s:message/>",
            self.d0("number-of-matches-within-limits")
        );
        Out::xml(507, self.document("error", &inner))
    }

    /// A precondition failure of CalDAV (RFC 4791 §1.3).
    fn refused_cal(&self, status: u16, condition: &str, inner: &str) -> Out {
        let body = if inner.is_empty() {
            self.c0(condition)
        } else {
            self.c(condition, inner)
        };
        Out::xml(status, self.document("error", &body))
    }

    fn href_of(&self, place: (bool, bool)) -> &str {
        match place {
            (_, true) => &self.layout.home,
            (true, false) => &self.layout.principal,
            _ => &self.layout.root,
        }
    }

    fn privileges(&self, full: bool) -> String {
        let mut inner = self.d("privilege", &self.d0("read"));
        inner.push_str(&self.d("privilege", &self.c0("read-free-busy")));
        if full {
            for name in ["all", "write", "write-properties", "write-content"] {
                inner.push_str(&self.d("privilege", &self.d0(name)));
            }
        }
        self.d("current-user-privilege-set", &inner)
    }

    /// The property `name` of a resource as XML, `None` when the resource does not have it.
    fn prop(&self, id: &str, res: &Prop<'_>, name: &str) -> Option<String> {
        let principal = || {
            self.d(
                "current-user-principal",
                &self.d("href", &self.layout.principal),
            )
        };
        match (res, name) {
            (Prop::Place { principal: p, .. }, "resourcetype") => {
                let mut inner = if *p {
                    self.d0("principal")
                } else {
                    String::new()
                };
                inner.push_str(&self.d0("collection"));
                Some(self.d("resourcetype", &inner))
            }
            (Prop::Place { .. } | Prop::Coll(_), "current-user-principal") => Some(principal()),
            (
                Prop::Place {
                    principal: true, ..
                },
                "calendar-home-set",
            ) => Some(self.c("calendar-home-set", &self.d("href", &self.layout.home))),
            (
                Prop::Place {
                    root,
                    principal,
                    home,
                },
                "current-user-privilege-set",
            ) => Some(self.privileges(*principal || *home || !*root)),
            (Prop::Coll(c), "resourcetype") => {
                let mut inner = if c.calendar {
                    self.c0("calendar")
                } else {
                    String::new()
                };
                inner.push_str(&self.d0("collection"));
                Some(self.d("resourcetype", &inner))
            }
            (Prop::Coll(c), "displayname") => Some(self.d("displayname", &escape(&c.name))),
            (Prop::Coll(c), "supported-calendar-component-set") if c.calendar => {
                let comps: String = c
                    .comps
                    .iter()
                    .map(|k| format!("<{}comp name=\"{}\"/>", self.prefixes().1, k.name()))
                    .collect();
                Some(self.c("supported-calendar-component-set", &comps))
            }
            (Prop::Coll(c), "current-user-privilege-set") => Some(self.privileges(c.writable)),
            (Prop::Coll(c), "sync-token") if c.calendar && self.tokens == Tokens::On => {
                Some(self.d("sync-token", &escape(&c.token(id))))
            }
            (Prop::Object(..), "resourcetype") => Some(self.d0("resourcetype")),
            (Prop::Object(_, s), "getetag") => Some(self.d("getetag", &escape(&s.etag))),
            (Prop::Object(c, s), "getcontenttype") => {
                let comp = c.comps.iter().find(|k| s.data.contains(k.name())).map_or(
                    "vevent",
                    |k| match k {
                        Comp::Event => "vevent",
                        Comp::Todo => "vtodo",
                    },
                );
                Some(self.d(
                    "getcontenttype",
                    &format!("text/calendar; charset=utf-8; component={comp}"),
                ))
            }
            (Prop::Object(_, s), "calendar-data") => {
                Some(self.c("calendar-data", &escape(&s.data)))
            }
            _ => None,
        }
    }

    fn defaults(res: &Prop<'_>) -> &'static [&'static str] {
        match res {
            Prop::Place { .. } => &[
                "resourcetype",
                "current-user-principal",
                "calendar-home-set",
                "current-user-privilege-set",
            ],
            Prop::Coll(_) => &[
                "resourcetype",
                "displayname",
                "supported-calendar-component-set",
                "current-user-privilege-set",
                "sync-token",
            ],
            Prop::Object(..) => &["getetag", "getcontenttype", "resourcetype"],
        }
    }

    /// One `response` with the asked properties found (`200`) and missing (`404`).
    fn response(&self, href: &str, id: &str, res: &Prop<'_>, asked: Option<&[String]>) -> String {
        let names: Vec<String> = asked.map_or_else(
            || {
                Self::defaults(res)
                    .iter()
                    .map(|n| (*n).to_owned())
                    .collect()
            },
            <[String]>::to_vec,
        );
        let (mut found, mut missing) = (String::new(), String::new());
        for name in &names {
            match self.prop(id, res, name) {
                Some(xml) => found.push_str(&xml),
                None => missing.push_str(&self.empty(name)),
            }
        }
        let mut inner = self.d0_text("href", href);
        for (props, status) in [(found, 200), (missing, 404)] {
            if !props.is_empty() {
                let body = format!(
                    "{}{}",
                    self.d("prop", &props),
                    self.d("status", status_line(status))
                );
                inner.push_str(&self.d("propstat", &body));
            }
        }
        self.d("response", &inner)
    }

    fn d0_text(&self, tag: &str, text: &str) -> String {
        self.d(tag, &escape(text))
    }

    fn gone_response(&self, href: &str) -> String {
        let inner = format!(
            "{}{}",
            self.d0_text("href", href),
            self.d("status", status_line(404))
        );
        self.d("response", &inner)
    }

    // ---- reads

    fn body_of(req: &Request) -> Result<Option<Node>, ()> {
        let text: String = req
            .body()
            .pieces()
            .iter()
            .map(|p| String::from_utf8_lossy(p.bytes()).into_owned())
            .collect();
        if text.trim().is_empty() {
            return Ok(None);
        }
        doc::parse(&text).map(Some).ok_or(())
    }

    fn propfind(&self, req: &Request, res: &Res) -> Out {
        let depth = match req.header(HeaderName::Depth) {
            Some("0") => 0,
            Some("1") => 1,
            _ => return self.refused(403, "propfind-finite-depth"),
        };
        let asked = match Self::body_of(req) {
            Ok(body) => body.and_then(|n| n.find("prop").map(Node::names)),
            Err(()) => return Out::status(400),
        };
        let asked = asked.as_deref();
        let mut rows = String::new();
        match res {
            Res::Place {
                root,
                principal,
                home,
            } => {
                let place = Prop::Place {
                    root: *root,
                    principal: *principal,
                    home: *home,
                };
                rows.push_str(&self.response(self.href_of((*principal, *home)), "", &place, asked));
                if depth == 1 && *home {
                    for (id, c) in &self.colls {
                        rows.push_str(&self.response(
                            &self.coll_path(id),
                            id,
                            &Prop::Coll(c),
                            asked,
                        ));
                    }
                }
            }
            Res::Child { id, name: None } => {
                let Some(c) = self.colls.get(id) else {
                    return Out::status(404);
                };
                rows.push_str(&self.response(&self.coll_path(id), id, &Prop::Coll(c), asked));
                if depth == 1 {
                    for (n, s) in &c.objects {
                        let href = self.object_path(id, n);
                        rows.push_str(&self.response(&href, id, &Prop::Object(c, s), asked));
                    }
                }
            }
            Res::Child { id, name: Some(n) } => {
                let Some((c, s)) = self
                    .colls
                    .get(id)
                    .and_then(|c| Some((c, c.objects.get(n)?)))
                else {
                    return Out::status(404);
                };
                rows.push_str(&self.response(
                    &self.object_path(id, n),
                    id,
                    &Prop::Object(c, s),
                    asked,
                ));
            }
            Res::Other => return Out::status(404),
        }
        Out::xml(207, self.multistatus(&rows))
    }

    fn report(&self, req: &Request, res: &Res) -> Out {
        let Res::Child { id, name: None } = res else {
            return Out::status(404);
        };
        let Some(coll) = self.colls.get(id).filter(|c| c.calendar) else {
            return Out::status(404);
        };
        let Ok(Some(body)) = Self::body_of(req) else {
            return Out::status(400);
        };
        let asked = body.find("prop").map(Node::names);
        match body.name.as_str() {
            "sync-collection" => self.sync_report(id, coll, &body, asked),
            "calendar-multiget" => self.multiget(id, coll, &body, asked),
            "calendar-query" => self.query_report(id, coll, &body, asked),
            _ => self.refused(403, "supported-report"),
        }
    }

    fn sync_report(&self, id: &str, coll: &Coll, body: &Node, asked: Option<Vec<String>>) -> Out {
        if self.tokens == Tokens::Off {
            return self.refused(403, "supported-report");
        }
        let token = body.find("sync-token").map_or("", Node::trimmed);
        let asked_limit = body
            .find("nresults")
            .and_then(|n| n.trimmed().parse::<usize>().ok());
        if self.nextcloud && token.is_empty() && asked_limit.is_some() {
            return self.unsupported_limit();
        }
        let since = if token.is_empty() {
            None
        } else if self.nextcloud && coll.is_future(id, token) {
            Some(coll.seq())
        } else {
            match coll.parse_token(id, token) {
                Some(since) => Some(since),
                None => return self.refused(self.expiry_status, "valid-sync-token"),
            }
        };
        let asked = asked.unwrap_or_else(|| vec!["getetag".to_owned()]);
        let mut changes = coll.changes(since);
        let limit = asked_limit
            .filter(|_| !self.nextcloud)
            .into_iter()
            .chain(self.page)
            .min();
        let mut cut = None;
        if let Some(limit) = limit.filter(|limit| changes.len() > *limit) {
            changes.truncate(limit);
            cut = changes.last().map(|c| c.0);
        }
        if let Some(limit) = asked_limit.filter(|_| self.nextcloud) {
            changes.truncate(limit);
        }
        let mut rows = String::new();
        for (_, name, alive) in &changes {
            match coll.objects.get(name).filter(|_| *alive) {
                Some(s) => rows.push_str(&self.response(
                    &self.object_path(id, name),
                    id,
                    &Prop::Object(coll, s),
                    Some(&asked),
                )),
                None => rows.push_str(&self.gone_response(&self.object_path(id, name))),
            }
        }
        if cut.is_some() {
            let inner = format!(
                "{}{}",
                self.d0_text("href", &self.coll_path(id)),
                self.d("status", status_line(507))
            );
            rows.push_str(&self.d("response", &inner));
        }
        let at = cut.unwrap_or(coll.seq());
        let token = self.d("sync-token", &escape(&coll.token_at(id, at)));
        let inner = if self.token_first {
            token + &rows
        } else {
            rows + &token
        };
        Out::xml(207, self.multistatus(&inner))
    }

    /// `calendar-query` over the events' time range (see `query`).
    fn query_report(&self, id: &str, coll: &Coll, body: &Node, asked: Option<Vec<String>>) -> Out {
        let Some(range) = body.find("time-range") else {
            return self.refused(403, "supported-filter");
        };
        let (Some(start), Some(end)) = (
            range.attr("start").and_then(query::instant),
            range.attr("end").and_then(query::instant),
        ) else {
            return Out::status(400);
        };
        let range = query::Range { start, end };
        let asked = asked.unwrap_or_else(|| vec!["getetag".to_owned()]);
        let mut rows = String::new();
        for (name, s) in &coll.objects {
            if query::touches(&s.data, range) {
                let href = self.object_path(id, name);
                rows.push_str(&self.response(&href, id, &Prop::Object(coll, s), Some(&asked)));
            }
        }
        Out::xml(207, self.multistatus(&rows))
    }

    fn multiget(&self, id: &str, coll: &Coll, body: &Node, asked: Option<Vec<String>>) -> Out {
        let asked = asked.unwrap_or_else(|| vec!["getetag".to_owned(), "calendar-data".to_owned()]);
        let mut hrefs = Vec::new();
        body.all("href", &mut hrefs);
        let mut rows = String::new();
        for href in hrefs {
            let raw = href.trimmed();
            let path = raw
                .split_once("://")
                .map_or(raw, |(_, rest)| rest.find('/').map_or("/", |i| &rest[i..]));
            let found = match self.resolve(&doc::decode(path)) {
                Res::Child {
                    id: i,
                    name: Some(n),
                } if i == *id => coll.objects.get(&n).map(|s| (n, s)),
                _ => None,
            };
            match found {
                Some((n, s)) => {
                    let href = self.object_path(id, &n);
                    rows.push_str(&self.response(&href, id, &Prop::Object(coll, s), Some(&asked)));
                }
                None if self.nextcloud => {}
                None => rows.push_str(&self.gone_response(raw)),
            }
        }
        Out::xml(207, self.multistatus(&rows))
    }

    fn get(&self, res: &Res) -> Out {
        match res {
            Res::Child { id, name: Some(n) } => {
                match self.colls.get(id).and_then(|c| c.objects.get(n)) {
                    Some(s) => Out {
                        etag: Some(s.etag.clone()),
                        body: s.data.clone(),
                        ..Out::status(200)
                    },
                    None => Out::status(404),
                }
            }
            Res::Child { id, name: None } if self.colls.contains_key(id) => Out::status(405),
            Res::Place { .. } => Out::status(405),
            _ => Out::status(404),
        }
    }

    // ---- writes

    /// The `UID` and whether it is a create, or the answer that refuses the `PUT`.
    fn admit(&self, req: &Request, id: &str, name: &str) -> Result<(String, bool), Out> {
        let Some(coll) = self.colls.get(id) else {
            return Err(Out::status(409));
        };
        if !coll.calendar || !coll.writable {
            return Err(Out::status(403));
        }
        let kind = req
            .header(HeaderName::ContentType)
            .map(|v| v.trim().to_ascii_lowercase());
        if kind.is_some_and(|k| !k.starts_with("text/calendar")) {
            return Err(Out::status(415));
        }
        let data: String = req
            .body()
            .pieces()
            .iter()
            .map(|p| String::from_utf8_lossy(p.bytes()).into_owned())
            .collect();
        if data.len() > self.item_max {
            return Err(self.refused_cal(413, "max-resource-size", ""));
        }
        let current = coll.objects.get(name).map(|s| s.etag.as_str());
        if let Some(v) = req.header(HeaderName::IfNoneMatch) {
            if current.is_some_and(|etag| lists(v, etag)) {
                return Err(Out::status(412));
            }
        }
        if let Some(v) = req.header(HeaderName::IfMatch) {
            if !current.is_some_and(|etag| lists(v, etag)) {
                return Err(Out::status(412));
            }
        }
        let uid = store::check(&data, &coll.comps).map_err(|bad| match bad {
            Bad::Data => self.refused_cal(403, "valid-calendar-data", ""),
            Bad::Component => self.refused_cal(403, "supported-calendar-component", ""),
        })?;
        if let Some(other) = coll.uid_elsewhere(&uid, name) {
            let href = self.d0_text("href", &self.object_path(id, other));
            return Err(self.refused_cal(409, "no-uid-conflict", &href));
        }
        Ok((uid, current.is_none()))
    }

    fn put_object(&mut self, req: &Request, res: &Res) -> Out {
        let Res::Child {
            id,
            name: Some(name),
        } = res
        else {
            return Out::status(405);
        };
        let (uid, created) = match self.admit(req, id, name) {
            Ok(ok) => ok,
            Err(out) => return out,
        };
        let etag = self.next_etag();
        let data = req
            .body()
            .pieces()
            .iter()
            .map(|p| String::from_utf8_lossy(p.bytes()).into_owned())
            .collect();
        if let Some(c) = self.colls.get_mut(id) {
            c.put(
                name,
                Stored {
                    etag: etag.clone(),
                    data,
                    uid,
                },
            );
        }
        Out {
            etag: self.put_etag.then_some(etag),
            ..Out::status(if created { 201 } else { 204 })
        }
    }

    fn delete(&mut self, req: &Request, res: &Res) -> Out {
        let Res::Child { id, name } = res else {
            return Out::status(403);
        };
        let Some(coll) = self.colls.get(id) else {
            return Out::status(404);
        };
        if !coll.writable {
            return Out::status(403);
        }
        let Some(name) = name else {
            self.colls.remove(id);
            return Out::status(204);
        };
        let Some(current) = coll.objects.get(name) else {
            return Out::status(self.delete_missing);
        };
        if req
            .header(HeaderName::IfMatch)
            .is_some_and(|v| !lists(v, &current.etag))
        {
            return Out::status(412);
        }
        if let Some(c) = self.colls.get_mut(id) {
            c.remove(name);
        }
        Out::status(204)
    }

    fn mkcol(&mut self, req: &Request, res: &Res) -> Out {
        let Res::Child { id, name: None } = res else {
            return match res {
                Res::Child { id, .. } if self.colls.contains_key(id) => Out::status(403),
                Res::Child { .. } => Out::status(409),
                Res::Place { .. } => Out::status(405),
                Res::Other => Out::status(403),
            };
        };
        if self.colls.contains_key(id) {
            return Out::status(405);
        }
        let Ok(body) = Self::body_of(req) else {
            return Out::status(400);
        };
        let Some(body) = body else {
            self.colls.insert(id.clone(), Coll::new(id, false, &[]));
            return Out::status(201);
        };
        let kinds = body
            .find("resourcetype")
            .map(Node::names)
            .unwrap_or_default();
        let calendar = kinds.iter().any(|k| k == "calendar");
        let foreign = kinds.iter().any(|k| k != "calendar" && k != "collection");
        if foreign || (calendar && !self.extended_mkcol) {
            return self.refused(403, "valid-resourcetype");
        }
        let mut comps: Vec<Comp> = Vec::new();
        if let Some(set) = body.find("supported-calendar-component-set") {
            let mut nodes = Vec::new();
            set.all("comp", &mut nodes);
            for node in nodes {
                match node.attr("name") {
                    Some("VEVENT") => comps.push(Comp::Event),
                    Some("VTODO") => comps.push(Comp::Todo),
                    _ => return self.refused_cal(403, "supported-calendar-component", ""),
                }
            }
        }
        if calendar && comps.is_empty() {
            comps = vec![Comp::Event, Comp::Todo];
        }
        let name = body.find("displayname").map_or(id.as_str(), Node::trimmed);
        self.colls
            .insert(id.clone(), Coll::new(name, calendar, &comps));
        Out::status(201)
    }

    fn proppatch(&mut self, req: &Request, res: &Res) -> Out {
        let id = match res {
            Res::Child { id, name: None } => id,
            Res::Place { .. } => return Out::status(403),
            _ => return Out::status(404),
        };
        let Some(coll) = self.colls.get(id) else {
            return Out::status(404);
        };
        if !coll.writable {
            return Out::status(403);
        }
        let Ok(Some(body)) = Self::body_of(req) else {
            return Out::status(400);
        };
        let mut changes: Vec<(String, Option<String>)> = Vec::new();
        for op in &body.kids {
            let value = |kid: &Node| (op.name == "set").then(|| kid.trimmed().to_owned());
            if op.name == "set" || op.name == "remove" {
                for prop in op.kids.iter().filter(|k| k.name == "prop") {
                    changes.extend(prop.kids.iter().map(|kid| (kid.name.clone(), value(kid))));
                }
            }
        }
        let known = |n: &str| {
            [
                "displayname",
                "calendar-description",
                "calendar-order",
                "calendar-color",
            ]
            .contains(&n)
        };
        let all_ok = changes.iter().all(|(n, _)| known(n));
        let mut groups: [String; 3] = Default::default();
        for (name, _) in &changes {
            let slot = match (all_ok, known(name)) {
                (true, _) => 0,
                (false, true) => 2,
                (false, false) => 1,
            };
            groups[slot].push_str(&self.empty(name));
        }
        if all_ok {
            for (name, value) in changes {
                if name != "displayname" {
                    continue;
                }
                if let Some(c) = self.colls.get_mut(id) {
                    c.name = value.unwrap_or_else(|| id.clone());
                }
            }
        }
        let mut inner = self.d0_text("href", &self.coll_path(id));
        for (props, status) in groups.iter().zip([200, 403, 424]) {
            if !props.is_empty() {
                let body = format!(
                    "{}{}",
                    self.d("prop", props),
                    self.d("status", status_line(status))
                );
                inner.push_str(&self.d("propstat", &body));
            }
        }
        Out::xml(207, self.multistatus(&self.d("response", &inner)))
    }
}

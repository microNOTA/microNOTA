// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A CalDAV server at the HTTP level: [`FakeDav`] is a `conv::Transport` that answers the
//! requests of `connect::caldav` as Radicale or sabre/Nextcloud would, from the standards (RFC 4918, 4791, 6578, 5689) and
//! Radicale's recorded answers, so discovery, reads and writes run against bytes before any device touches a server.
//!
//! **What it holds.** One user: a root, a principal and a calendar home (`Layout`; Radicale's are one place, sabre's three),
//! calendar collections of events or tasks (`add_calendar`) with a name, the components they hold and a write privilege, and
//! plain folders (`add_plain`: an inbox is not a calendar). Objects have ETags that change at every write. The test acts as
//! the other user through `put`, `remove`, `rename`, `set_read_only`, `remove_collection`; the device's requests change the
//! same state.
//!
//! **What it answers.** `PROPFIND` (depth 0 and 1; a missing or infinite `Depth` is `403 propfind-finite-depth`; asked
//! properties it does not have are a `404` propstat), `REPORT` `sync-collection` (an initial listing, then the changes after a
//! token, deletions as `404` responses; `Tokens::Off` has no `sync-token` and refuses the report; `expire_tokens` makes every
//! old token `valid-sync-token`) and `calendar-multiget`, `GET`, `PUT` (`If-None-Match: *` and `If-Match` preconditions, a
//! body that must be a `VCALENDAR` with a `UID` of a held component, one `UID` once per collection, a size limit),
//! `DELETE`, extended `MKCOL` (RFC 5689), `PROPPATCH` of `displayname` (atomic), and redirects.
//!
//! **What a request can meet** ([`Fault`], one script per [`Target`], then `set_down`, then the server itself): a status,
//! `Retry-After`, a body of the script's own, a redirect, a carrier failure before anything happens (`Fail`), the same after the
//! server applied the request (`Lost`), an answer cut in the middle, one over `K_CONN_BODY_MAX`, one that is not XML.
//! Every request is kept as a [`Sent`] (host, verb, path, typed headers, body, how it ended).
//!
//! `doc` reads request bodies, `store` holds the collections, `serve` answers. A request for another host is a name that
//! does not resolve unless `also_host` names it; a request without a credential (`Auth::None`) is `401`, as is any while
//! `refuse_login` is on (the password itself is the carrier's and never reaches the fake).

use std::collections::VecDeque;

use nota_core::connect::conv::{
    Answer, Auth, Flow, Head, HeaderName, Host, Request, Transport, Verb,
};
use nota_core::params::{K_CONN_BODY_MAX, K_CONN_ITEM_MAX, K_CONN_PIECE};
use nota_core::transcribe::answer::NetKind;
use nota_core::Millis;

mod doc;
mod query;
mod serve;
mod store;

#[cfg(test)]
mod tests;

pub use store::{sample_event, sample_todo, Comp, Stored};

use store::Coll;

/// How the XML of an answer is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// Radicale's: `DAV:` is the default namespace, `C:` is CalDAV.
    Default,
    /// sabre's: `d:` and `cal:` prefixes.
    Prefixed,
}

/// Whether the server has `sync-collection`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tokens {
    On,
    /// No `sync-token` property; the report is `403 supported-report`.
    Off,
}

/// Where things are on the server (paths with their slashes, as written in answers).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub root: String,
    pub principal: String,
    pub home: String,
}

/// The kind of report a request carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Report {
    SyncCollection,
    Multiget,
    CalendarQuery,
    Other,
}

/// Which requests a script is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Any,
    Verb(Verb),
    /// The path (percent-decoded) starts with this.
    Path(String),
    VerbPath(Verb, String),
    Report(Report),
}

/// What happens to a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// The server answers as it would (a way to let some requests of a script through).
    Ok,
    /// This status and no body (`401`, `403`, `404`, `409`, `412`, `413`, `500`, `507`, ...); nothing is applied.
    Status(u16),
    /// `429` or `503` with `Retry-After` in seconds.
    Throttled { status: u16, retry_after: u32 },
    /// This status and body, nothing applied (a captive portal's `200` page, an error document).
    Body { status: u16, body: String },
    /// A redirect with its `Location` (an address as sent: a path or an `https` URL).
    Redirect { status: u16, location: String },
    /// The carrier fails before the server sees the request (DNS, TLS, connect, timeout).
    Fail(NetKind),
    /// The server applies the request and the answer is lost (`NetKind::Lost`).
    Lost,
    /// The server answers, and the connection breaks after this many bytes of the body.
    Cut(usize),
    /// A `207` of more than `K_CONN_BODY_MAX` bytes.
    Oversized,
    /// A `207` whose body is not XML.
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
    /// As sent (still percent-encoded, with its query).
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
            "Sent({} {:?}, status {:?}, body {} B)",
            self.verb.name(),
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

    /// The path, percent-decoded and without its query.
    pub fn decoded_path(&self) -> String {
        let path = self.path.split('?').next().unwrap_or_default();
        doc::decode(path)
    }

    pub fn report(&self) -> Option<Report> {
        if self.verb != Verb::Report {
            return None;
        }
        let root = doc::parse(&self.body_text())?;
        Some(match root.name.as_str() {
            "sync-collection" => Report::SyncCollection,
            "calendar-multiget" => Report::Multiget,
            "calendar-query" => Report::CalendarQuery,
            _ => Report::Other,
        })
    }

    /// The `sync-token` a `sync-collection` report sent (empty for the first read).
    pub fn sync_token(&self) -> Option<String> {
        let root = doc::parse(&self.body_text())?;
        root.find("sync-token").map(|n| n.trimmed().to_owned())
    }

    /// The `href`s of a `calendar-multiget`, as sent.
    pub fn hrefs(&self) -> Vec<String> {
        let Some(root) = doc::parse(&self.body_text()) else {
            return Vec::new();
        };
        let mut nodes = Vec::new();
        root.all("href", &mut nodes);
        nodes.iter().map(|n| n.trimmed().to_owned()).collect()
    }

    /// The names of the properties asked for in the body's `prop`.
    pub fn props(&self) -> Vec<String> {
        doc::parse(&self.body_text())
            .and_then(|root| root.find("prop").map(doc::Node::names))
            .unwrap_or_default()
    }

    fn matches(&self, target: &Target) -> bool {
        match target {
            Target::Any => true,
            Target::Verb(v) => self.verb == *v,
            Target::Path(p) => self.decoded_path().starts_with(p.as_str()),
            Target::VerbPath(v, p) => {
                self.verb == *v && self.decoded_path().starts_with(p.as_str())
            }
            Target::Report(r) => self.report() == Some(*r),
        }
    }
}

/// The CalDAV server. See the module's text.
#[derive(Debug, Clone)]
pub struct FakeDav {
    hosts: Vec<Host>,
    layout: Layout,
    style: Style,
    tokens: Tokens,
    colls: std::collections::BTreeMap<String, Coll>,
    redirects: Vec<(String, u16, String)>,
    scripts: Vec<(Target, VecDeque<Late>)>,
    down: Option<Late>,
    seen: Vec<Sent>,
    think: Millis,
    last_after: Millis,
    piece: usize,
    item_max: usize,
    etags: u64,
    login: bool,
    put_etag: bool,
    token_first: bool,
    expiry_status: u16,
    extended_mkcol: bool,
    delete_missing: u16,
    page: Option<usize>,
    nextcloud: bool,
}

impl FakeDav {
    /// A server like Radicale at `host`: the user's place is `/user/` for root of the answer, principal and home alike,
    /// `/.well-known/caldav` redirects to `/`, the report puts the new token first (as recorded), a bad token is `403`.
    pub fn radicale(host: Host) -> FakeDav {
        let mut dav = FakeDav::bare(
            host,
            Layout {
                root: "/".to_owned(),
                principal: "/user/".to_owned(),
                home: "/user/".to_owned(),
            },
        );
        dav.redirect("/.well-known/caldav", 301, "/");
        dav.token_first = true;
        dav
    }

    /// A server like sabre/dav as Nextcloud 33 runs it (recorded) at `host`: root, principal and home are three
    /// places, the XML has prefixes, the new token comes last, an inbox, an outbox and a trash bin are in the home,
    /// `/.well-known/caldav` is a `308` to the root, a `PUT` has no `ETag` (the next `GET` has), the escapes of an address
    /// are lower-case, a `multiget` leaves a missing object out, a `limit` on a first report is a `507`, on a token it cuts
    /// the report without a marker and answers the last token, and a token from the future is an empty report
    /// ([`FakeDav::set_nextcloud`] turns those off).
    pub fn sabre(host: Host) -> FakeDav {
        let mut dav = FakeDav::bare(
            host,
            Layout {
                root: "/remote.php/dav/".to_owned(),
                principal: "/remote.php/dav/principals/users/user/".to_owned(),
                home: "/remote.php/dav/calendars/user/".to_owned(),
            },
        );
        dav.style = Style::Prefixed;
        dav.nextcloud = true;
        dav.put_etag = false;
        dav.redirect("/.well-known/caldav", 308, "/remote.php/dav/");
        dav.add_plain("inbox");
        dav.add_plain("outbox");
        dav.add_plain("trashbin");
        dav
    }

    fn bare(host: Host, layout: Layout) -> FakeDav {
        FakeDav {
            hosts: vec![host],
            layout,
            style: Style::Default,
            tokens: Tokens::On,
            colls: Default::default(),
            redirects: Vec::new(),
            scripts: Vec::new(),
            down: None,
            seen: Vec::new(),
            think: Millis::ZERO,
            last_after: Millis::ZERO,
            piece: K_CONN_PIECE,
            item_max: K_CONN_ITEM_MAX,
            etags: 0,
            login: true,
            put_etag: true,
            token_first: false,
            expiry_status: 403,
            extended_mkcol: true,
            delete_missing: 404,
            page: None,
            nextcloud: false,
        }
    }

    // ---- the server's settings

    /// The server also answers for this host (a redirect target the user confirmed).
    pub fn also_host(&mut self, host: Host) {
        self.hosts.push(host);
    }

    pub fn host(&self) -> &Host {
        &self.hosts[0]
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    pub fn set_layout(&mut self, layout: Layout) {
        self.layout = layout;
    }

    pub fn set_style(&mut self, style: Style) {
        self.style = style;
    }

    pub fn set_tokens(&mut self, tokens: Tokens) {
        self.tokens = tokens;
    }

    /// A redirect for a path (percent-decoded, slash at the end ignored), whichever the verb; `location` is sent as it is.
    pub fn redirect(&mut self, from: &str, status: u16, location: &str) {
        self.redirects.retain(|(f, _, _)| f != from);
        self.redirects
            .push((from.to_owned(), status, location.to_owned()));
    }

    pub fn clear_redirects(&mut self) {
        self.redirects.clear();
    }

    /// Every request is refused with `401` (the password is wrong or was revoked).
    pub fn refuse_login(&mut self, refuse: bool) {
        self.login = !refuse;
    }

    /// Whether a created or changed object's answer carries an `ETag` (a server that changed the body does not send one).
    pub fn set_put_etag(&mut self, sent: bool) {
        self.put_etag = sent;
    }

    /// Radicale sends the new `sync-token` before the responses, RFC 6578 after them.
    pub fn set_token_first(&mut self, first: bool) {
        self.token_first = first;
    }

    /// The status of a sync token the server forgot (`403` by RFC 6578 and Radicale, `409` seen elsewhere).
    pub fn set_expiry_status(&mut self, status: u16) {
        self.expiry_status = status;
    }

    /// Whether `MKCOL` with a body (RFC 5689) can make a calendar; without, it is `403 valid-resourcetype`.
    pub fn set_extended_mkcol(&mut self, on: bool) {
        self.extended_mkcol = on;
    }

    /// The status of a `DELETE` of an object that is not there (`404`, or `412` for a server that checks `If-Match` first).
    pub fn set_delete_missing(&mut self, status: u16) {
        self.delete_missing = status;
    }

    /// The most results a `sync-collection` report lists, whatever the request asks (more are cut with a `507` and a token
    /// that continues: Nextcloud's way).
    pub fn set_page(&mut self, results: Option<usize>) {
        self.page = results;
    }

    /// Nextcloud's own ways (see [`FakeDav::sabre`]); off, the server is plain sabre/dav.
    pub fn set_nextcloud(&mut self, on: bool) {
        self.nextcloud = on;
        self.put_etag = !on;
    }

    /// The most a `PUT` body may be (`413` over it).
    pub fn set_item_max(&mut self, bytes: usize) {
        self.item_max = bytes;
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

    // ---- the other user

    /// A calendar `id` (the last segment of its address) with the components it holds; returns its address.
    pub fn add_calendar(&mut self, id: &str, name: &str, comps: &[Comp]) -> String {
        self.colls
            .insert(id.to_owned(), Coll::new(name, true, comps));
        self.coll_path(id)
    }

    /// A folder that is not a calendar.
    pub fn add_plain(&mut self, id: &str) -> String {
        self.colls.insert(id.to_owned(), Coll::new(id, false, &[]));
        self.coll_path(id)
    }

    /// The address of a collection (percent-encoded, with its closing slash).
    pub fn coll_path(&self, id: &str) -> String {
        format!("{}{}/", self.layout.home, doc::encode(id, self.nextcloud))
    }

    /// The address of an object (percent-encoded).
    pub fn object_path(&self, id: &str, name: &str) -> String {
        format!(
            "{}{}",
            self.coll_path(id),
            doc::encode(name, self.nextcloud)
        )
    }

    /// The `displayname` of a collection.
    pub fn collection_name(&self, id: &str) -> Option<&str> {
        self.colls.get(id).map(|c| c.name.as_str())
    }

    pub fn has_collection(&self, id: &str) -> bool {
        self.colls.contains_key(id)
    }

    pub fn set_read_only(&mut self, id: &str, read_only: bool) {
        if let Some(c) = self.colls.get_mut(id) {
            c.writable = !read_only;
        }
    }

    pub fn rename(&mut self, id: &str, name: &str) {
        if let Some(c) = self.colls.get_mut(id) {
            c.name = name.to_owned();
        }
    }

    pub fn remove_collection(&mut self, id: &str) {
        self.colls.remove(id);
    }

    /// Makes or replaces an object as the other user; returns its new ETag. `data` must be what a `PUT` would accept (its `UID`
    /// is read from it; a body without one is stored with an empty `UID`).
    pub fn put(&mut self, id: &str, name: &str, data: &str) -> String {
        let etag = self.next_etag();
        let uid = store::check(data, &[Comp::Event, Comp::Todo]).unwrap_or_default();
        let stored = Stored {
            etag: etag.clone(),
            data: data.to_owned(),
            uid,
        };
        if let Some(c) = self.colls.get_mut(id) {
            c.put(name, stored);
        }
        etag
    }

    /// Deletes an object as the other user; whether it was there.
    pub fn remove(&mut self, id: &str, name: &str) -> bool {
        self.colls.get_mut(id).is_some_and(|c| c.remove(name))
    }

    pub fn object(&self, id: &str, name: &str) -> Option<&Stored> {
        self.colls.get(id)?.objects.get(name)
    }

    /// The names of a collection's objects, sorted.
    pub fn names(&self, id: &str) -> Vec<String> {
        self.colls
            .get(id)
            .map(|c| c.objects.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// The sync token the server would give now.
    pub fn token(&self, id: &str) -> Option<String> {
        self.colls.get(id).map(|c| c.token(id))
    }

    /// The server forgets its history: every token given so far is `valid-sync-token`.
    pub fn expire_tokens(&mut self, id: &str) {
        if let Some(c) = self.colls.get_mut(id) {
            c.expire();
        }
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

    /// The requests with this verb, in order.
    pub fn of(&self, verb: Verb) -> Vec<&Sent> {
        self.seen.iter().filter(|s| s.verb == verb).collect()
    }

    pub fn forget_requests(&mut self) {
        self.seen.clear();
    }

    fn next_etag(&mut self) -> String {
        self.etags += 1;
        format!("\"{:032x}\"", self.etags)
    }

    fn pick(&mut self, sent: &Sent) -> Late {
        for (target, queue) in &mut self.scripts {
            if sent.matches(target) {
                if let Some(late) = queue.pop_front() {
                    return late;
                }
            }
        }
        self.down.clone().unwrap_or(Fault::Ok.into())
    }

    fn deliver(
        &self,
        out: serve::Out,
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
impl nota_core::connect::run::Carrier for FakeDav {}

impl Transport for FakeDav {
    fn send(&mut self, request: &Request, answer: &mut dyn Answer) -> Result<(), NetKind> {
        let mut sent = Sent {
            verb: request.verb,
            host: request.host.clone(),
            auth: request.auth,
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

impl FakeDav {
    fn answer(
        &mut self,
        request: &Request,
        sent: &mut Sent,
        answer: &mut dyn Answer,
    ) -> Result<(), NetKind> {
        if !self.hosts.contains(&request.host) {
            sent.failed = Some(NetKind::Dns);
            return Err(NetKind::Dns);
        }
        let late = self.pick(sent);
        sent.after = late.after.unwrap_or(self.think);
        let mut cut = None;
        let mut lost = false;
        let out = match late.fault {
            Fault::Fail(kind) => {
                sent.failed = Some(kind);
                return Err(kind);
            }
            Fault::Status(status) => serve::Out::status(status),
            Fault::Throttled {
                status,
                retry_after,
            } => serve::Out {
                retry_after: Some(retry_after),
                ..serve::Out::status(status)
            },
            Fault::Body { status, body } => serve::Out {
                body,
                ..serve::Out::status(status)
            },
            Fault::Redirect { status, location } => serve::Out {
                location: Some(location),
                ..serve::Out::status(status)
            },
            Fault::Oversized => self.oversized(),
            Fault::Garbage => serve::Out {
                body: "<html><body>Sign in to continue</body></html>".to_owned(),
                ..serve::Out::status(207)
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

    fn oversized(&self) -> serve::Out {
        let filler = " ".repeat(K_CONN_BODY_MAX + 1);
        serve::Out {
            body: self.multistatus(&filler),
            ..serve::Out::status(207)
        }
    }
}

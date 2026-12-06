// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the fake CalDAV server: discovery with redirects, collections and privileges, objects and their preconditions,
//! sync tokens on and off and their expiry, multiget, extended `MKCOL`, `PROPPATCH`, every fault, and the record. Answers are also read by the device's own scanner, so the two agree on the shapes.

use nota_core::connect::conv::{
    Answer, Auth, Body, Flow, Head, HeaderName, Host, Request, Transport, Verb,
};
use nota_core::params::{K_CONN_BODY_MAX, K_CONN_PIECE};
use nota_core::text::xml::{Event, Scanner};
use nota_core::transcribe::answer::NetKind;
use nota_core::Millis;

use super::*;

const XML: &str = "application/xml; charset=utf-8";
const ICS: &str = "text/calendar; charset=utf-8";

fn host() -> Host {
    Host::new("dav.example", 443).expect("a host name")
}

fn dav() -> FakeDav {
    let mut dav = FakeDav::radicale(host());
    dav.add_calendar("calendar", "Seed calendar", &[Comp::Event]);
    dav.add_calendar("tasks", "Seed tasks", &[Comp::Todo]);
    dav
}

fn request(verb: Verb, path: &str, headers: &[(HeaderName, &str)], body: &str) -> Request {
    let mut req = Request::new(verb, host(), path)
        .expect("a path")
        .with_auth(Auth::Basic);
    for (name, value) in headers {
        req = req.with_header(*name, value).expect("a header");
    }
    if !body.is_empty() {
        req = req.with_body(Body::text(body)).expect("a body");
    }
    req
}

fn propfind(path: &str, depth: &str, props: &str) -> Request {
    let body = format!(
        "<?xml version=\"1.0\"?><d:propfind xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\"><d:prop>{props}</d:prop></d:propfind>"
    );
    request(
        Verb::Propfind,
        path,
        &[(HeaderName::Depth, depth), (HeaderName::ContentType, XML)],
        &body,
    )
}

fn sync_report(path: &str, token: &str) -> Request {
    let body = format!(
        "<?xml version=\"1.0\"?><d:sync-collection xmlns:d=\"DAV:\"><d:sync-token>{token}</d:sync-token><d:sync-level>1</d:sync-level><d:prop><d:getetag/></d:prop></d:sync-collection>"
    );
    request(
        Verb::Report,
        path,
        &[(HeaderName::Depth, "0"), (HeaderName::ContentType, XML)],
        &body,
    )
}

fn multiget(path: &str, hrefs: &[&str]) -> Request {
    let list: String = hrefs
        .iter()
        .map(|h| format!("<d:href>{h}</d:href>"))
        .collect();
    let body = format!(
        "<?xml version=\"1.0\"?><c:calendar-multiget xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\"><d:prop><d:getetag/><c:calendar-data/></d:prop>{list}</c:calendar-multiget>"
    );
    request(
        Verb::Report,
        path,
        &[(HeaderName::Depth, "1"), (HeaderName::ContentType, XML)],
        &body,
    )
}

fn put(path: &str, extra: &[(HeaderName, &str)], data: &str) -> Request {
    let mut headers = vec![(HeaderName::ContentType, ICS)];
    headers.extend_from_slice(extra);
    request(Verb::Put, path, &headers, data)
}

/// What came back.
#[derive(Default)]
struct Got {
    head: Option<Head>,
    body: Vec<u8>,
    pieces: Vec<usize>,
    stop_after: Option<usize>,
    err: Option<NetKind>,
}

impl Got {
    fn status(&self) -> u16 {
        self.head.as_ref().map_or(0, |h| h.status)
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    fn etag(&self) -> Option<&str> {
        self.head.as_ref().and_then(|h| h.etag.as_deref())
    }
}

impl Answer for Got {
    fn head(&mut self, head: &Head) -> Flow {
        self.head = Some(head.clone());
        Flow::Read
    }

    fn piece(&mut self, bytes: &[u8]) -> Flow {
        self.body.extend_from_slice(bytes);
        self.pieces.push(bytes.len());
        match self.stop_after {
            Some(n) if self.pieces.len() >= n => Flow::Stop,
            _ => Flow::Read,
        }
    }
}

fn call(dav: &mut FakeDav, req: Request) -> Got {
    let mut got = Got::default();
    got.err = dav.send(&req, &mut got).err();
    got
}

fn scan(body: &[u8], piece: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut scanner = Scanner::new(64 * 1024);
    for chunk in body.chunks(piece) {
        scanner
            .feed(chunk, &mut |event| {
                out.push(match event {
                    Event::Href(h) => format!("href {h}"),
                    Event::PropstatStatus(s) => format!("propstat {s}"),
                    Event::ResponseStatus(s) => format!("status {s}"),
                    Event::Text(prop, t) => format!("{prop:?} {t}"),
                    Event::ResourceType(r) => format!("type c={} cal={}", r.collection, r.calendar),
                    Event::Component(c) => format!("comp {c:?}"),
                    Event::Privilege(p) => format!("priv {p:?}"),
                    Event::Condition(c) => format!("cond {c:?}"),
                    _ => return Ok(()),
                });
                Ok(())
            })
            .expect("the scanner reads the answer");
    }
    scanner.finish().expect("the document ends");
    out
}

fn has(events: &[String], what: &str) -> bool {
    events.iter().any(|e| e == what)
}

// ---- discovery

#[test]
fn well_known_redirects_and_the_root_names_the_principal() {
    let mut dav = dav();
    let got = call(
        &mut dav,
        propfind("/.well-known/caldav", "0", "<d:current-user-principal/>"),
    );
    assert_eq!(got.status(), 301);
    assert_eq!(
        got.head.as_ref().and_then(|h| h.location.as_deref()),
        Some("/")
    );
    let got = call(
        &mut dav,
        propfind("/", "0", "<d:current-user-principal/><d:displayname/>"),
    );
    assert_eq!(got.status(), 207);
    let events = scan(&got.body, 7);
    assert!(has(&events, "CurrentUserPrincipal /user/"));
    assert!(has(&events, "propstat 200") && has(&events, "propstat 404"));
}

#[test]
fn principal_names_the_home_and_the_home_lists_its_collections() {
    let mut dav = dav();
    let got = call(&mut dav, propfind("/user/", "0", "<c:calendar-home-set/>"));
    assert!(has(&scan(&got.body, 64), "CalendarHomeSet /user/"));

    let all = "<d:resourcetype/><d:displayname/><c:supported-calendar-component-set/><d:current-user-privilege-set/><d:sync-token/>";
    let got = call(&mut dav, propfind("/user/", "1", all));
    let events = scan(&got.body, 5);
    for href in ["href /user/", "href /user/calendar/", "href /user/tasks/"] {
        assert!(has(&events, href), "{href} in {events:?}");
    }
    assert!(has(&events, "DisplayName Seed calendar"));
    assert!(has(&events, "comp VEvent") && has(&events, "comp VTodo"));
    assert!(has(&events, "type c=true cal=true"));
    let sync = events
        .iter()
        .filter(|e| e.starts_with("SyncToken http://"))
        .count();
    assert_eq!(sync, 2);
}

#[test]
fn sabre_has_three_places_prefixes_and_an_inbox_that_is_no_calendar() {
    let mut dav = FakeDav::sabre(host());
    dav.add_calendar("personal", "Personal", &[Comp::Event, Comp::Todo]);
    let got = call(&mut dav, propfind("/.well-known/caldav", "0", ""));
    assert_eq!(
        got.head.as_ref().and_then(|h| h.location.as_deref()),
        Some("/remote.php/dav/")
    );
    let got = call(
        &mut dav,
        propfind("/remote.php/dav/", "0", "<d:current-user-principal/>"),
    );
    assert!(got.text().contains("<d:multistatus"));
    assert!(has(
        &scan(&got.body, 9),
        "CurrentUserPrincipal /remote.php/dav/principals/users/user/"
    ));
    let got = call(
        &mut dav,
        propfind(
            "/remote.php/dav/principals/users/user/",
            "0",
            "<c:calendar-home-set/>",
        ),
    );
    assert!(has(
        &scan(&got.body, 9),
        "CalendarHomeSet /remote.php/dav/calendars/user/"
    ));
    let got = call(
        &mut dav,
        propfind(
            "/remote.php/dav/calendars/user/",
            "1",
            "<d:resourcetype/><d:displayname/>",
        ),
    );
    let events = scan(&got.body, 11);
    assert!(has(&events, "href /remote.php/dav/calendars/user/inbox/"));
    assert_eq!(
        events
            .iter()
            .filter(|e| *e == "type c=true cal=true")
            .count(),
        1
    );
}

#[test]
fn a_calendar_address_answers_for_itself_and_names_the_principal() {
    let mut dav = dav();
    let props = "<d:resourcetype/><d:current-user-principal/><c:calendar-home-set/>";
    let got = call(&mut dav, propfind("/user/calendar/", "0", props));
    let events = scan(&got.body, 64);
    assert!(has(&events, "type c=true cal=true"));
    assert!(has(&events, "CurrentUserPrincipal /user/"));
    assert!(has(&events, "propstat 404"));
}

#[test]
fn read_only_calendars_lack_the_write_privileges() {
    let mut dav = dav();
    dav.set_read_only("tasks", true);
    let privs = |dav: &mut FakeDav, path: &str| {
        let got = call(dav, propfind(path, "0", "<d:current-user-privilege-set/>"));
        scan(&got.body, 64)
    };
    let rw = privs(&mut dav, "/user/calendar/");
    assert!(has(&rw, "priv All") && has(&rw, "priv Write") && has(&rw, "priv WriteContent"));
    let ro = privs(&mut dav, "/user/tasks/");
    assert!(has(&ro, "priv Read"));
    assert!(!has(&ro, "priv All") && !has(&ro, "priv Write"));
}

#[test]
fn a_missing_or_infinite_depth_is_refused() {
    let mut dav = dav();
    for depth in [None, Some("infinity")] {
        let headers: Vec<_> = depth.map(|d| (HeaderName::Depth, d)).into_iter().collect();
        let got = call(&mut dav, request(Verb::Propfind, "/user/", &headers, ""));
        assert_eq!(got.status(), 403);
        assert!(got.text().contains("propfind-finite-depth"));
    }
}

#[test]
fn a_chain_of_redirects_and_a_redirect_to_another_host() {
    let mut dav = dav();
    dav.clear_redirects();
    dav.redirect("/.well-known/caldav", 302, "/a/");
    dav.redirect("/a/", 307, "https://other.example/dav/");
    let got = call(&mut dav, propfind("/.well-known/caldav", "0", ""));
    assert_eq!(
        (got.status(), got.head.and_then(|h| h.location)),
        (302, Some("/a/".to_owned()))
    );
    let got = call(&mut dav, propfind("/a", "0", ""));
    assert_eq!(
        got.head.and_then(|h| h.location).as_deref(),
        Some("https://other.example/dav/")
    );

    let other = Host::new("other.example", 443).expect("a host name");
    let req = Request::new(Verb::Propfind, other.clone(), "/dav/")
        .expect("a path")
        .with_auth(Auth::Basic)
        .with_header(HeaderName::Depth, "0")
        .expect("a header");
    assert_eq!(call(&mut dav, req.clone()).err, Some(NetKind::Dns));
    dav.also_host(other);
    assert_eq!(call(&mut dav, req).status(), 404);
}

#[test]
fn a_request_without_a_credential_or_with_a_refused_login_is_401() {
    let mut dav = dav();
    let bare = Request::new(Verb::Propfind, host(), "/user/")
        .expect("a path")
        .with_header(HeaderName::Depth, "0")
        .expect("a header");
    assert_eq!(call(&mut dav, bare).status(), 401);
    dav.refuse_login(true);
    assert_eq!(call(&mut dav, propfind("/user/", "0", "")).status(), 401);
    dav.refuse_login(false);
    assert_eq!(call(&mut dav, propfind("/user/", "0", "")).status(), 207);
}

// ---- objects and preconditions

#[test]
fn a_put_creates_with_if_none_match_and_the_second_is_412() {
    let mut dav = dav();
    let data = sample_event("u1", "Lunch", "20261120T120000Z");
    let path = "/user/calendar/u1.ics";
    let first = call(
        &mut dav,
        put(path, &[(HeaderName::IfNoneMatch, "*")], &data),
    );
    assert_eq!(first.status(), 201);
    let etag = first.etag().expect("an ETag").to_owned();
    assert_eq!(
        dav.object("calendar", "u1.ics").map(|s| s.etag.clone()),
        Some(etag)
    );
    let second = call(
        &mut dav,
        put(path, &[(HeaderName::IfNoneMatch, "*")], &data),
    );
    assert_eq!(second.status(), 412);
}

#[test]
fn a_put_with_if_match_updates_only_the_current_version() {
    let mut dav = dav();
    let old = dav.put(
        "calendar",
        "u1.ics",
        &sample_event("u1", "Lunch", "20261120T120000Z"),
    );
    let path = "/user/calendar/u1.ics";
    let data = sample_event("u1", "Dinner", "20261120T190000Z");
    let stale = call(
        &mut dav,
        put(path, &[(HeaderName::IfMatch, "\"nope\"")], &data),
    );
    assert_eq!(stale.status(), 412);
    assert!(dav
        .object("calendar", "u1.ics")
        .is_some_and(|s| s.data.contains("Lunch")));
    let fresh = call(&mut dav, put(path, &[(HeaderName::IfMatch, &old)], &data));
    assert_eq!(fresh.status(), 204);
    assert_ne!(fresh.etag(), Some(old.as_str()));
    assert!(dav
        .object("calendar", "u1.ics")
        .is_some_and(|s| s.data.contains("Dinner")));
    let missing = call(
        &mut dav,
        put(
            "/user/calendar/none.ics",
            &[(HeaderName::IfMatch, &old)],
            &data,
        ),
    );
    assert_eq!(missing.status(), 412);
}

#[test]
fn a_server_that_changed_the_body_sends_no_etag() {
    let mut dav = dav();
    dav.set_put_etag(false);
    let got = call(
        &mut dav,
        put(
            "/user/calendar/u1.ics",
            &[],
            &sample_event("u1", "x", "20261120T120000Z"),
        ),
    );
    assert_eq!((got.status(), got.etag()), (201, None));
}

#[test]
fn a_get_returns_the_object_with_its_etag() {
    let mut dav = dav();
    let etag = dav.put("tasks", "t1.ics", &sample_todo("t1", "Pay"));
    let got = call(&mut dav, request(Verb::Get, "/user/tasks/t1.ics", &[], ""));
    assert_eq!((got.status(), got.etag()), (200, Some(etag.as_str())));
    assert!(got.text().contains("SUMMARY:Pay"));
    assert_eq!(
        call(&mut dav, request(Verb::Get, "/user/tasks/zz.ics", &[], "")).status(),
        404
    );
}

#[test]
fn a_delete_checks_if_match_and_a_missing_object_is_404_or_412() {
    let mut dav = dav();
    let etag = dav.put(
        "calendar",
        "u1.ics",
        &sample_event("u1", "x", "20261120T120000Z"),
    );
    let path = "/user/calendar/u1.ics";
    let wrong = request(Verb::Delete, path, &[(HeaderName::IfMatch, "\"old\"")], "");
    assert_eq!(call(&mut dav, wrong).status(), 412);
    let right = request(Verb::Delete, path, &[(HeaderName::IfMatch, &etag)], "");
    assert_eq!(call(&mut dav, right.clone()).status(), 204);
    assert!(dav.object("calendar", "u1.ics").is_none());
    assert_eq!(call(&mut dav, right.clone()).status(), 404);
    dav.set_delete_missing(412);
    assert_eq!(call(&mut dav, right).status(), 412);
}

#[test]
fn a_put_must_be_a_calendar_of_a_held_component_with_one_uid() {
    let mut dav = dav();
    let path = "/user/calendar/";
    let refused = |dav: &mut FakeDav, name: &str, data: &str, status: u16, condition: &str| {
        let got = call(dav, put(&format!("{path}{name}"), &[], data));
        assert_eq!(got.status(), status, "{name}");
        assert!(got.text().contains(condition), "{name}: {}", got.text());
    };
    refused(
        &mut dav,
        "a.ics",
        "not a calendar",
        403,
        "valid-calendar-data",
    );
    refused(
        &mut dav,
        "b.ics",
        &sample_todo("b", "a task in a calendar of events"),
        403,
        "supported-calendar-component",
    );
    let no_uid = sample_event("", "x", "20261120T120000Z");
    refused(&mut dav, "c.ics", &no_uid, 403, "valid-calendar-data");
    assert_eq!(
        call(
            &mut dav,
            put(
                &format!("{path}d.ics"),
                &[],
                &sample_event("d", "x", "20261120T120000Z")
            )
        )
        .status(),
        201
    );
    refused(
        &mut dav,
        "e.ics",
        &sample_event("d", "again", "20261120T120000Z"),
        409,
        "no-uid-conflict",
    );
    let wrong_type = request(
        Verb::Put,
        &format!("{path}f.ics"),
        &[(HeaderName::ContentType, "text/plain")],
        &sample_event("f", "x", "20261120T120000Z"),
    );
    assert_eq!(call(&mut dav, wrong_type).status(), 415);
    assert_eq!(dav.names("calendar"), ["d.ics"]);
}

#[test]
fn a_put_into_a_read_only_calendar_or_a_missing_one_or_over_the_limit_is_refused() {
    let mut dav = dav();
    dav.set_read_only("calendar", true);
    let data = sample_event("u", "x", "20261120T120000Z");
    assert_eq!(
        call(&mut dav, put("/user/calendar/u.ics", &[], &data)).status(),
        403
    );
    assert_eq!(
        call(
            &mut dav,
            request(Verb::Delete, "/user/calendar/u.ics", &[], "")
        )
        .status(),
        403
    );
    assert_eq!(
        call(&mut dav, put("/user/nowhere/u.ics", &[], &data)).status(),
        409
    );
    dav.set_item_max(data.len() - 1);
    assert_eq!(
        call(&mut dav, put("/user/tasks/u.ics", &[], &data)).status(),
        413
    );
}

#[test]
fn names_with_spaces_and_accents_are_encoded_in_answers_and_decoded_in_requests() {
    let mut dav = dav();
    let data = sample_event("cafe", "Café & Bar <1>", "20261120T090000Z");
    let path = dav.object_path("calendar", "café x.ics");
    assert_eq!(path, "/user/calendar/caf%C3%A9%20x.ics");
    assert_eq!(call(&mut dav, put(&path, &[], &data)).status(), 201);
    assert_eq!(dav.names("calendar"), ["café x.ics"]);
    let got = call(&mut dav, propfind("/user/calendar/", "1", "<d:getetag/>"));
    assert!(has(
        &scan(&got.body, 13),
        "href /user/calendar/caf%C3%A9%20x.ics"
    ));
}

// ---- sync

fn names_in(events: &[String]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|e| e.strip_prefix("href /user/calendar/"))
        .filter(|n| !n.is_empty())
        .collect()
}

#[test]
fn a_report_without_a_token_lists_everything_and_the_token_gives_only_changes() {
    let mut dav = dav();
    dav.put(
        "calendar",
        "a.ics",
        &sample_event("a", "A", "20261120T090000Z"),
    );
    dav.put(
        "calendar",
        "b.ics",
        &sample_event("b", "B", "20261120T100000Z"),
    );
    let first = call(&mut dav, sync_report("/user/calendar/", ""));
    assert_eq!(first.status(), 207);
    let events = scan(&first.body, 17);
    assert_eq!(names_in(&events), ["a.ics", "b.ics"]);
    let token = events
        .iter()
        .find_map(|e| e.strip_prefix("SyncToken "))
        .expect("a token")
        .to_owned();
    assert_eq!(Some(token.clone()), dav.token("calendar"));
    assert!(
        events[0].starts_with("SyncToken "),
        "Radicale sends the token first"
    );

    let quiet = call(&mut dav, sync_report("/user/calendar/", &token));
    assert!(names_in(&scan(&quiet.body, 64)).is_empty());

    dav.put(
        "calendar",
        "b.ics",
        &sample_event("b", "B moved", "20261120T110000Z"),
    );
    dav.put(
        "calendar",
        "c.ics",
        &sample_event("c", "C", "20261120T120000Z"),
    );
    dav.remove("calendar", "a.ics");
    let next = call(&mut dav, sync_report("/user/calendar/", &token));
    let events = scan(&next.body, 64);
    assert_eq!(
        names_in(&events),
        ["b.ics", "c.ics", "a.ics"],
        "in the order of the changes"
    );
    assert!(
        has(&events, "status 404"),
        "a.ics is a deletion: {events:?}"
    );
    assert_eq!(events.iter().filter(|e| e.starts_with("Etag ")).count(), 2);
    let again = call(&mut dav, sync_report("/user/calendar/", &token));
    assert_eq!(
        again.text(),
        next.text(),
        "the same token reads the same changes"
    );
}

#[test]
fn the_token_comes_last_where_the_server_follows_the_rfc() {
    let mut dav = dav();
    dav.set_token_first(false);
    dav.put(
        "calendar",
        "a.ics",
        &sample_event("a", "A", "20261120T090000Z"),
    );
    let events = scan(&call(&mut dav, sync_report("/user/calendar/", "")).body, 64);
    assert!(
        events.last().is_some_and(|e| e.starts_with("SyncToken ")),
        "{events:?}"
    );
}

#[test]
fn an_expired_or_foreign_token_is_valid_sync_token() {
    let mut dav = dav();
    dav.put(
        "calendar",
        "a.ics",
        &sample_event("a", "A", "20261120T090000Z"),
    );
    let token = dav.token("calendar").expect("a token");
    dav.expire_tokens("calendar");
    let got = call(&mut dav, sync_report("/user/calendar/", &token));
    assert_eq!(got.status(), 403);
    assert!(has(&scan(&got.body, 64), "cond ValidSyncToken"));
    let fresh = dav.token("calendar").expect("a token");
    assert_ne!(fresh, token);
    assert_eq!(
        call(&mut dav, sync_report("/user/calendar/", &fresh)).status(),
        207
    );
    assert_eq!(
        call(&mut dav, sync_report("/user/tasks/", &fresh)).status(),
        403,
        "a token of another collection"
    );
    assert_eq!(
        call(&mut dav, sync_report("/user/calendar/", "garbage")).status(),
        403
    );
    dav.set_expiry_status(409);
    assert_eq!(
        call(&mut dav, sync_report("/user/calendar/", &token)).status(),
        409
    );
}

#[test]
fn a_server_without_sync_collection_has_no_token_and_refuses_the_report() {
    let mut dav = dav();
    dav.set_tokens(Tokens::Off);
    dav.put(
        "calendar",
        "a.ics",
        &sample_event("a", "A", "20261120T090000Z"),
    );
    let got = call(&mut dav, sync_report("/user/calendar/", ""));
    assert_eq!(got.status(), 403);
    assert!(got.text().contains("supported-report"));
    let listing = call(
        &mut dav,
        propfind("/user/", "1", "<d:sync-token/><d:displayname/>"),
    );
    let events = scan(&listing.body, 64);
    assert!(!events.iter().any(|e| e.starts_with("SyncToken http")));
    let etags = call(&mut dav, propfind("/user/calendar/", "1", "<d:getetag/>"));
    assert_eq!(
        names_in(&scan(&etags.body, 64)),
        ["a.ics"],
        "the listing by ETag still works"
    );
}

#[test]
fn a_multiget_answers_each_href_found_or_gone() {
    let mut dav = dav();
    dav.put(
        "calendar",
        "a.ics",
        &sample_event("a", "A & B", "20261120T090000Z"),
    );
    dav.put(
        "calendar",
        "café x.ics",
        &sample_event("c", "C", "20261120T100000Z"),
    );
    let got = call(
        &mut dav,
        multiget(
            "/user/calendar/",
            &[
                "/user/calendar/a.ics",
                "/user/calendar/caf%C3%A9%20x.ics",
                "/user/calendar/gone.ics",
                "/user/tasks/t.ics",
            ],
        ),
    );
    assert_eq!(got.status(), 207);
    let events = scan(&got.body, 3);
    assert_eq!(
        names_in(&events),
        ["a.ics", "caf%C3%A9%20x.ics", "gone.ics"]
    );
    assert_eq!(events.iter().filter(|e| *e == "status 404").count(), 2);
    assert_eq!(events.iter().filter(|e| e.starts_with("Etag ")).count(), 2);
    assert!(
        got.text().contains("SUMMARY:A &amp; B"),
        "calendar-data is escaped"
    );
    let seen = dav.requests().last().expect("a record");
    assert_eq!(seen.report(), Some(Report::Multiget));
    assert_eq!(seen.hrefs().len(), 4);
}

// ---- collections

fn mkcol(path: &str, body: &str) -> Request {
    request(Verb::Mkcol, path, &[(HeaderName::ContentType, XML)], body)
}

const TASK_LIST: &str = "<d:mkcol xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\"><d:set><d:prop><d:resourcetype><d:collection/><c:calendar/></d:resourcetype><d:displayname>Groceries &amp; more</d:displayname><c:supported-calendar-component-set><c:comp name=\"VTODO\"/></c:supported-calendar-component-set></d:prop></d:set></d:mkcol>";

#[test]
fn an_extended_mkcol_makes_a_task_list_a_plain_one_a_folder() {
    let mut dav = dav();
    assert_eq!(
        call(&mut dav, mkcol("/user/groceries/", TASK_LIST)).status(),
        201
    );
    let got = call(
        &mut dav,
        propfind(
            "/user/",
            "1",
            "<d:displayname/><c:supported-calendar-component-set/><d:resourcetype/>",
        ),
    );
    let events = scan(&got.body, 64);
    assert!(has(&events, "DisplayName Groceries & more"));
    assert_eq!(
        call(
            &mut dav,
            put("/user/groceries/t.ics", &[], &sample_todo("t", "Milk"))
        )
        .status(),
        201
    );
    assert_eq!(call(&mut dav, mkcol("/user/folder/", "")).status(), 201);
    assert_eq!(
        call(
            &mut dav,
            put("/user/folder/t.ics", &[], &sample_todo("t", "Milk"))
        )
        .status(),
        403
    );
    assert_eq!(
        call(&mut dav, mkcol("/user/groceries/", TASK_LIST)).status(),
        405,
        "it exists"
    );
    assert_eq!(
        call(&mut dav, mkcol("/user/groceries/inner/", TASK_LIST)).status(),
        403
    );
    assert_eq!(
        call(&mut dav, mkcol("/user/nowhere/inner/", TASK_LIST)).status(),
        409
    );
}

#[test]
fn a_server_without_extended_mkcol_refuses_a_calendar_with_valid_resourcetype() {
    let mut dav = dav();
    dav.set_extended_mkcol(false);
    let got = call(&mut dav, mkcol("/user/groceries/", TASK_LIST));
    assert_eq!(got.status(), 403);
    assert!(got.text().contains("valid-resourcetype"));
    assert!(!dav.has_collection("groceries"));
    let book = TASK_LIST.replace("<c:calendar/>", "<c:addressbook/>");
    assert_eq!(call(&mut dav, mkcol("/user/book/", &book)).status(), 403);
}

fn proppatch(path: &str, props: &str) -> Request {
    let body = format!("<d:propertyupdate xmlns:d=\"DAV:\"><d:set><d:prop>{props}</d:prop></d:set></d:propertyupdate>");
    request(
        Verb::Proppatch,
        path,
        &[(HeaderName::ContentType, XML)],
        &body,
    )
}

#[test]
fn a_proppatch_renames_atomically() {
    let mut dav = dav();
    let got = call(
        &mut dav,
        proppatch("/user/tasks/", "<d:displayname>Chores</d:displayname>"),
    );
    assert_eq!(got.status(), 207);
    assert!(has(&scan(&got.body, 64), "propstat 200"));
    let name = |dav: &mut FakeDav| {
        let got = call(dav, propfind("/user/tasks/", "0", "<d:displayname/>"));
        scan(&got.body, 64)
            .into_iter()
            .find_map(|e| e.strip_prefix("DisplayName ").map(str::to_owned))
    };
    assert_eq!(name(&mut dav).as_deref(), Some("Chores"));

    let mixed = proppatch(
        "/user/tasks/",
        "<d:displayname>Lost</d:displayname><d:getetag>x</d:getetag>",
    );
    let got = call(&mut dav, mixed);
    let events = scan(&got.body, 64);
    assert!(
        has(&events, "propstat 403") && !has(&events, "propstat 200"),
        "{events:?}"
    );
    assert!(got.text().contains("Failed Dependency"));
    assert_eq!(name(&mut dav).as_deref(), Some("Chores"), "nothing applied");

    dav.set_read_only("tasks", true);
    assert_eq!(
        call(
            &mut dav,
            proppatch("/user/tasks/", "<d:displayname>X</d:displayname>")
        )
        .status(),
        403
    );
    assert_eq!(
        call(
            &mut dav,
            proppatch("/user/none/", "<d:displayname>X</d:displayname>")
        )
        .status(),
        404
    );
}

#[test]
fn deleting_a_collection_removes_its_objects() {
    let mut dav = dav();
    dav.put("tasks", "t.ics", &sample_todo("t", "x"));
    assert_eq!(
        call(&mut dav, request(Verb::Delete, "/user/tasks/", &[], "")).status(),
        204
    );
    assert!(!dav.has_collection("tasks"));
    assert_eq!(
        call(&mut dav, propfind("/user/tasks/", "0", "")).status(),
        404
    );
}

// ---- faults

#[test]
fn scripts_run_in_order_for_the_matching_requests_then_the_server_answers() {
    let mut dav = dav();
    dav.script(
        Target::Verb(Verb::Put),
        [
            Fault::Status(500),
            Fault::Throttled {
                status: 429,
                retry_after: 30,
            },
            Fault::Ok,
        ],
    );
    let data = sample_event("u", "x", "20261120T120000Z");
    let path = "/user/calendar/u.ics";
    assert_eq!(
        call(&mut dav, propfind("/user/", "0", "")).status(),
        207,
        "another verb is not scripted"
    );
    assert_eq!(call(&mut dav, put(path, &[], &data)).status(), 500);
    let throttled = call(&mut dav, put(path, &[], &data));
    assert_eq!(
        (
            throttled.status(),
            throttled.head.and_then(|h| h.retry_after)
        ),
        (429, Some(30))
    );
    assert!(
        dav.names("calendar").is_empty(),
        "a faulted request is not applied"
    );
    assert_eq!(call(&mut dav, put(path, &[], &data)).status(), 201);
    assert_eq!(
        call(
            &mut dav,
            put(
                "/user/calendar/v.ics",
                &[],
                &sample_event("v", "y", "20261120T120000Z")
            )
        )
        .status(),
        201
    );
    assert_eq!(dav.unused(), 0);
}

#[test]
fn a_target_can_name_a_path_a_verb_with_a_path_or_a_report() {
    let mut dav = dav();
    dav.script(Target::Path("/user/tasks".to_owned()), [Fault::Status(503)]);
    dav.script(
        Target::VerbPath(Verb::Delete, "/user/calendar/".to_owned()),
        [Fault::Status(409)],
    );
    dav.script(Target::Report(Report::Multiget), [Fault::Status(507)]);
    assert_eq!(
        call(&mut dav, propfind("/user/calendar/", "0", "")).status(),
        207
    );
    assert_eq!(
        call(&mut dav, propfind("/user/tasks/", "0", "")).status(),
        503
    );
    assert_eq!(
        call(&mut dav, sync_report("/user/calendar/", "")).status(),
        207,
        "a sync report is no multiget"
    );
    assert_eq!(
        call(&mut dav, multiget("/user/calendar/", &[])).status(),
        507
    );
    assert_eq!(
        call(
            &mut dav,
            request(Verb::Delete, "/user/calendar/x.ics", &[], "")
        )
        .status(),
        409
    );
    assert_eq!(dav.unused(), 0);
}

#[test]
fn a_failure_before_the_server_and_a_lost_answer_after_it_differ_in_what_was_applied() {
    let mut dav = dav();
    let data = sample_event("u", "x", "20261120T120000Z");
    dav.script(Target::Any, [Fault::Fail(NetKind::CertVerify), Fault::Lost]);
    let failed = call(&mut dav, put("/user/calendar/u.ics", &[], &data));
    assert_eq!(
        (failed.err, failed.head.is_none()),
        (Some(NetKind::CertVerify), true)
    );
    assert!(dav.names("calendar").is_empty());
    let lost = call(&mut dav, put("/user/calendar/u.ics", &[], &data));
    assert_eq!((lost.err, lost.head.is_none()), (Some(NetKind::Lost), true));
    assert_eq!(dav.names("calendar"), ["u.ics"], "applied, never answered");
    let sent = dav.requests();
    assert_eq!(
        (sent[0].failed, sent[0].status),
        (Some(NetKind::CertVerify), None)
    );
    assert_eq!(
        (sent[1].failed, sent[1].status),
        (Some(NetKind::Lost), None)
    );
}

#[test]
fn a_down_server_fails_every_request_until_it_is_up() {
    let mut dav = dav();
    dav.set_down(Fault::Fail(NetKind::Connect));
    assert_eq!(
        call(&mut dav, propfind("/user/", "0", "")).err,
        Some(NetKind::Connect)
    );
    dav.set_up();
    assert_eq!(call(&mut dav, propfind("/user/", "0", "")).status(), 207);
}

#[test]
fn bodies_of_the_scripts_own_and_redirects() {
    let mut dav = dav();
    dav.script(
        Target::Any,
        [
            Fault::Body {
                status: 200,
                body: "<html>captive portal</html>".to_owned(),
            },
            Fault::Redirect {
                status: 308,
                location: "https://dav.example/new/".to_owned(),
            },
            Fault::Garbage,
        ],
    );
    let page = call(&mut dav, propfind("/user/", "0", ""));
    assert_eq!(
        (page.status(), page.text()),
        (200, "<html>captive portal</html>".to_owned())
    );
    let moved = call(&mut dav, propfind("/user/", "0", ""));
    assert_eq!(
        moved.head.and_then(|h| h.location).as_deref(),
        Some("https://dav.example/new/")
    );
    let junk = call(&mut dav, propfind("/user/", "0", ""));
    assert_eq!(junk.status(), 207);
    assert!(!junk.text().contains("multistatus"));
}

#[test]
fn an_answer_cut_in_the_middle_delivers_the_start_and_then_fails() {
    let mut dav = dav();
    dav.put(
        "calendar",
        "a.ics",
        &sample_event("a", "A", "20261120T090000Z"),
    );
    dav.script(Target::Any, [Fault::Cut(40)]);
    let got = call(&mut dav, sync_report("/user/calendar/", ""));
    assert_eq!(
        (got.status(), got.body.len(), got.err),
        (207, 40, Some(NetKind::Lost))
    );
    assert_eq!(dav.requests()[0].delivered, 40);
}

#[test]
fn an_oversized_answer_is_over_the_limit_and_stops_when_the_reader_stops() {
    let mut dav = dav();
    dav.script(Target::Any, [Fault::Oversized, Fault::Oversized]);
    let whole = call(&mut dav, propfind("/user/", "1", ""));
    assert!(whole.body.len() > K_CONN_BODY_MAX);
    assert!(whole.pieces.iter().all(|&n| n <= K_CONN_PIECE));
    let mut stopper = Got {
        stop_after: Some(1),
        ..Got::default()
    };
    dav.send(&propfind("/user/", "1", ""), &mut stopper)
        .expect("a stop is no failure");
    assert_eq!(stopper.body.len(), K_CONN_PIECE);
    assert_eq!(dav.requests()[1].delivered, K_CONN_PIECE);
}

#[test]
fn pieces_never_exceed_the_set_size() {
    let mut dav = dav();
    dav.set_piece(10);
    let got = call(&mut dav, propfind("/user/", "1", ""));
    assert!(got.pieces.len() > 5 && got.pieces.iter().all(|&n| n <= 10));
    dav.set_piece(1 << 20);
    let got = call(&mut dav, propfind("/user/", "1", ""));
    assert!(got.pieces.iter().all(|&n| n <= K_CONN_PIECE));
}

#[test]
fn delays_are_the_scripts_or_the_think_time() {
    let mut dav = dav();
    dav.set_think_time(Millis::new(30));
    dav.script(Target::Any, [Fault::Status(500).after(Millis::new(900))]);
    call(&mut dav, propfind("/user/", "0", ""));
    assert_eq!(dav.last_after(), Millis::new(900));
    call(&mut dav, propfind("/user/", "0", ""));
    assert_eq!(dav.last_after(), Millis::new(30));
    assert_eq!(dav.requests()[0].after, Millis::new(900));
}

// ---- the record

#[test]
fn every_request_is_kept_with_its_host_verb_path_headers_and_body() {
    let mut dav = dav();
    call(&mut dav, propfind("/user/", "1", "<d:displayname/>"));
    call(
        &mut dav,
        put(
            "/user/calendar/a%20b.ics",
            &[(HeaderName::IfNoneMatch, "*")],
            &sample_event("a", "A", "20261120T090000Z"),
        ),
    );
    call(
        &mut dav,
        sync_report(
            "/user/calendar/",
            "http://fakedav.invalid/sync/calendar/0-0",
        ),
    );
    let sent = dav.requests();
    assert_eq!(sent.len(), 3);
    assert_eq!(
        (sent[0].verb, &sent[0].host, sent[0].auth),
        (Verb::Propfind, &host(), Auth::Basic)
    );
    assert_eq!(sent[0].header(HeaderName::Depth), Some("1"));
    assert_eq!(sent[0].props(), ["displayname"]);
    assert_eq!(sent[1].decoded_path(), "/user/calendar/a b.ics");
    assert_eq!(sent[1].header(HeaderName::IfNoneMatch), Some("*"));
    assert_eq!(sent[1].header(HeaderName::ContentType), Some(ICS));
    assert!(sent[1].body_text().contains("UID:a"));
    assert_eq!(sent[2].report(), Some(Report::SyncCollection));
    assert_eq!(
        sent[2].sync_token().as_deref(),
        Some("http://fakedav.invalid/sync/calendar/0-0")
    );
    assert_eq!(
        sent.iter().map(|s| s.status).collect::<Vec<_>>(),
        [Some(207), Some(201), Some(207)]
    );
    assert_eq!(dav.of(Verb::Put).len(), 1);
    assert!(
        format!("{:?}", sent[1]).find("UID").is_none(),
        "Debug prints no body"
    );
    dav.forget_requests();
    assert!(dav.requests().is_empty());
}

#[test]
fn a_request_for_another_host_is_a_name_that_does_not_resolve_and_is_kept() {
    let mut dav = dav();
    let other = Host::new("evil.example", 443).expect("a host name");
    let req = Request::new(Verb::Propfind, other.clone(), "/")
        .expect("a path")
        .with_auth(Auth::Basic);
    assert_eq!(call(&mut dav, req).err, Some(NetKind::Dns));
    assert_eq!(dav.requests()[0].host, other);
}

#[test]
fn other_verbs_and_unknown_addresses() {
    let mut dav = dav();
    assert_eq!(
        call(&mut dav, request(Verb::Post, "/user/", &[], "")).status(),
        405
    );
    assert_eq!(
        call(&mut dav, request(Verb::Patch, "/user/", &[], "")).status(),
        405
    );
    assert_eq!(
        call(&mut dav, propfind("/elsewhere/", "0", "")).status(),
        404
    );
    assert_eq!(
        call(
            &mut dav,
            request(
                Verb::Propfind,
                "/user/",
                &[(HeaderName::Depth, "0")],
                "<broken"
            )
        )
        .status(),
        400
    );
    let other_report = request(
        Verb::Report,
        "/user/calendar/",
        &[(HeaderName::Depth, "1")],
        "<d:calendar-query xmlns:d=\"DAV:\"/>",
    );
    assert_eq!(call(&mut dav, other_report).status(), 403);
}

fn query_report(path: &str, start: &str, end: &str) -> Request {
    let body = format!(
        "<?xml version=\"1.0\"?><c:calendar-query xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\"><d:prop><d:getetag/></d:prop><c:filter><c:comp-filter name=\"VCALENDAR\"><c:comp-filter name=\"VEVENT\"><c:time-range start=\"{start}\" end=\"{end}\"/></c:comp-filter></c:comp-filter></c:filter></c:calendar-query>"
    );
    request(
        Verb::Report,
        path,
        &[(HeaderName::Depth, "1"), (HeaderName::ContentType, XML)],
        &body,
    )
}

fn series(uid: &str, start: &str, rule: &str) -> String {
    sample_event(uid, "S", start).replace("SUMMARY:S", &format!("RRULE:{rule}\r\nSUMMARY:S"))
}

#[test]
fn a_calendar_query_lists_the_objects_whose_events_touch_the_range() {
    let mut dav = dav();
    dav.put(
        "calendar",
        "in.ics",
        &sample_event("in", "In", "20261125T080000Z"),
    );
    dav.put(
        "calendar",
        "out.ics",
        &sample_event("out", "Out", "20261225T080000Z"),
    );
    dav.put(
        "calendar",
        "old.ics",
        &sample_event("old", "Old", "20261001T080000Z"),
    );
    dav.put(
        "calendar",
        "open.ics",
        &series("open", "20260101T080000Z", "FREQ=WEEKLY"),
    );
    dav.put(
        "calendar",
        "ended.ics",
        &series("ended", "20260101T080000Z", "FREQ=WEEKLY;COUNT=4"),
    );
    dav.put(
        "calendar",
        "until.ics",
        &series(
            "until",
            "20260101T080000Z",
            "FREQ=DAILY;UNTIL=20261201T000000Z",
        ),
    );
    let path = dav.coll_path("calendar");
    let got = call(
        &mut dav,
        query_report(&path, "20261120T000000Z", "20261201T000000Z"),
    );
    assert_eq!(got.status(), 207, "{}", got.text());
    let text = got.text();
    for name in ["in.ics", "open.ics", "until.ics"] {
        assert!(text.contains(name), "{name} touches: {text}");
    }
    for name in ["out.ics", "old.ics", "ended.ics"] {
        assert!(!text.contains(name), "{name} does not: {text}");
    }
    assert!(text.contains("getetag"), "the tags the request asked for");
    assert!(!text.contains("calendar-data"), "and nothing else");
}

#[test]
fn a_calendar_query_reads_the_zone_of_a_time() {
    let mut dav = dav();
    // 23:30 in Berlin on the 30th is 22:30 UTC: before the range that starts at 23:00 UTC on the 30th? no: touches only its own hour
    let event = sample_event("late", "Late", "20261130T233000").replace(
        "DTSTART:20261130T233000",
        "DTSTART;TZID=Europe/Berlin:20261130T233000",
    );
    dav.put("calendar", "late.ics", &event);
    let path = dav.coll_path("calendar");
    let touches = |dav: &mut FakeDav, start: &str, end: &str| {
        call(dav, query_report(&path, start, end))
            .text()
            .contains("late.ics")
    };
    assert!(touches(&mut dav, "20261130T220000Z", "20261130T223100Z"));
    assert!(
        !touches(&mut dav, "20261130T223100Z", "20261201T000000Z"),
        "the event is a point at 22:30Z"
    );
}

#[test]
fn a_sync_report_is_cut_at_the_servers_page_with_a_507_and_a_token_that_continues() {
    let mut dav = dav();
    for n in 0..5 {
        dav.put(
            "calendar",
            &format!("e{n}.ics"),
            &sample_event(&format!("u{n}"), "E", "20261125T080000Z"),
        );
    }
    dav.remove("calendar", "e1.ics");
    dav.set_page(Some(2));
    let path = dav.coll_path("calendar");
    let mut seen = Vec::new();
    let mut token = String::new();
    for _ in 0..6 {
        let got = call(&mut dav, sync_report(&path, &token));
        assert_eq!(got.status(), 207);
        let text = got.text();
        for n in 0..5 {
            if text.contains(&format!("e{n}.ics")) {
                seen.push(n);
            }
        }
        let cut = text.contains("507");
        let start = text.find("<sync-token>").expect("a token") + "<sync-token>".len();
        token = text[start..text[start..].find('<').unwrap() + start].to_owned();
        if !cut {
            break;
        }
        assert!(
            text.matches("<response>").count() == 3,
            "two results and the 507: {text}"
        );
    }
    assert_eq!(
        seen,
        [0, 2, 3, 4, 1],
        "every object once, the deleted one last as a deletion"
    );
    // the last token is the collection's own now
    assert_eq!(Some(token), dav.token("calendar"));
    // a request's smaller limit wins
    dav.set_page(None);
    let body = "<?xml version=\"1.0\"?><d:sync-collection xmlns:d=\"DAV:\"><d:sync-token/><d:sync-level>1</d:sync-level><d:limit><d:nresults>1</d:nresults></d:limit><d:prop><d:getetag/></d:prop></d:sync-collection>";
    let got = call(
        &mut dav,
        request(
            Verb::Report,
            &path,
            &[(HeaderName::Depth, "0"), (HeaderName::ContentType, XML)],
            body,
        ),
    );
    assert!(got.text().contains("507") && got.text().matches(".ics").count() == 1);
}

// ---- Nextcloud's ways, as recorded

fn nextcloud() -> FakeDav {
    let mut dav = FakeDav::sabre(host());
    dav.add_calendar("cal", "Calendar", &[Comp::Event]);
    for (n, name) in ["a.ics", "b.ics", "c.ics"].into_iter().enumerate() {
        dav.put(
            "cal",
            name,
            &sample_event(&format!("u{n}"), "E", "20261125T080000Z"),
        );
    }
    dav
}

fn limited(path: &str, token: &str, n: usize) -> Request {
    let t = if token.is_empty() {
        "<d:sync-token/>".to_owned()
    } else {
        format!("<d:sync-token>{token}</d:sync-token>")
    };
    let body = format!(
        "<?xml version=\"1.0\"?><d:sync-collection xmlns:d=\"DAV:\">{t}<d:sync-level>1</d:sync-level><d:limit><d:nresults>{n}</d:nresults></d:limit><d:prop><d:getetag/></d:prop></d:sync-collection>"
    );
    request(
        Verb::Report,
        path,
        &[(HeaderName::Depth, "0"), (HeaderName::ContentType, XML)],
        &body,
    )
}

fn token_in(text: &str) -> String {
    let start = text.find("<d:sync-token>").expect("a token") + "<d:sync-token>".len();
    text[start..start + text[start..].find('<').unwrap()].to_owned()
}

#[test]
fn nextcloud_answers_the_well_known_address_with_308_and_has_a_trash_bin() {
    let mut dav = nextcloud();
    let got = call(&mut dav, propfind("/.well-known/caldav", "0", ""));
    assert_eq!(got.status(), 308);
    let home = dav.layout().home.clone();
    let got = call(&mut dav, propfind(&home, "1", "<d:resourcetype/>"));
    let events = scan(&got.body, 64);
    assert!(has(&events, &format!("href {home}trashbin/")));
    assert!(has(&events, &format!("href {home}inbox/")));
}

#[test]
fn a_limit_on_a_first_report_is_a_507_that_names_the_exception() {
    let mut dav = nextcloud();
    let path = dav.coll_path("cal");
    let got = call(&mut dav, limited(&path, "", 100));
    assert_eq!(got.status(), 507);
    let text = got.text();
    assert!(
        text.contains("UnsupportedLimitOnInitialSyncException"),
        "{text}"
    );
    assert!(!text.contains(".ics"));
    let plain = call(&mut dav, sync_report(&path, ""));
    assert_eq!(plain.status(), 207);
    assert_eq!(plain.text().matches(".ics").count(), 3);
}

#[test]
fn a_limit_on_a_token_cuts_the_report_without_a_marker_and_answers_the_last_token() {
    let mut dav = nextcloud();
    let path = dav.coll_path("cal");
    let first = call(&mut dav, sync_report(&path, ""));
    let token = token_in(&first.text());
    for name in ["d.ics", "e.ics", "f.ics"] {
        dav.put("cal", name, &sample_event(name, "E", "20261125T080000Z"));
    }
    let cut = call(&mut dav, limited(&path, &token, 1));
    assert_eq!(cut.status(), 207);
    let text = cut.text();
    assert_eq!(text.matches(".ics").count(), 1, "{text}");
    assert!(!text.contains("507"));
    assert_eq!(
        Some(token_in(&text)),
        dav.token("cal"),
        "the last token, not the one after the cut"
    );
    let next = call(&mut dav, sync_report(&path, &token_in(&text)));
    assert_eq!(
        next.text().matches(".ics").count(),
        0,
        "the rest of the changes is lost"
    );
}

#[test]
fn a_token_from_the_future_is_an_empty_report_with_the_current_token() {
    let mut dav = nextcloud();
    let path = dav.coll_path("cal");
    let ahead = dav.token("cal").unwrap().replace("-3", "-98765");
    let got = call(&mut dav, sync_report(&path, &ahead));
    assert_eq!(got.status(), 207);
    assert_eq!(got.text().matches(".ics").count(), 0);
    assert_eq!(Some(token_in(&got.text())), dav.token("cal"));
    let garbage = call(&mut dav, sync_report(&path, "bogus"));
    assert_eq!(garbage.status(), 403);
}

#[test]
fn a_multiget_leaves_a_missing_object_out_and_hrefs_have_lower_case_escapes_and_a_put_has_no_etag()
{
    let mut dav = nextcloud();
    let path = dav.coll_path("cal");
    let created = call(
        &mut dav,
        put(
            &format!("{path}caf%C3%A9%20x.ics"),
            &[(HeaderName::IfNoneMatch, "*")],
            &sample_event("cafe", "Caf\u{e9}", "20261125T090000Z"),
        ),
    );
    assert_eq!(created.status(), 201);
    assert_eq!(created.etag(), None, "Nextcloud's PUT answers OC-ETag only");
    let got = call(
        &mut dav,
        multiget(
            &path,
            &[
                &format!("{path}caf%c3%a9%20x.ics"),
                &format!("{path}nothing.ics"),
            ],
        ),
    );
    assert_eq!(got.status(), 207);
    let events = scan(&got.body, 33);
    assert!(
        has(&events, &format!("href {path}caf%c3%a9%20x.ics")),
        "{events:?}"
    );
    assert!(!has(&events, "status 404"), "{events:?}");
    let plain = {
        let mut dav = FakeDav::radicale(host());
        dav.add_calendar("calendar", "Seed calendar", &[Comp::Event]);
        let path = dav.coll_path("calendar");
        let got = call(&mut dav, multiget(&path, &[&format!("{path}nothing.ics")]));
        scan(&got.body, 64)
    };
    assert!(
        has(&plain, "status 404"),
        "Radicale lists it as a 404: {plain:?}"
    );
}

#[test]
fn plain_sabre_keeps_the_standard_ways_when_nextcloud_is_off() {
    let mut dav = nextcloud();
    dav.set_nextcloud(false);
    let path = dav.coll_path("cal");
    let cut = call(&mut dav, limited(&path, "", 1));
    assert_eq!(cut.status(), 207);
    assert!(cut.text().contains("507") && cut.text().matches(".ics").count() == 1);
}

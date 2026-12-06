// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the fake Graph: the token endpoint (code, PKCE, refresh, rotation, every error), the access token's life, calendars,
//! the calendar view's delta (window, pages, `@removed`, expiry), events (create, `transactionId`, `PATCH`, `DELETE`, `Prefer`,
//! zones, series), To Do (lists, tasks, linked resources, moves), every fault and the record.

use nota_core::auth::hash::sha256;
use nota_core::connect::conv::{
    Answer, Auth, Body, Flow, Head, HeaderName, Host, Request, Transport, Verb,
};
use nota_core::params::{K_CONN_BODY_MAX, K_CONN_PIECE};
use nota_core::transcribe::answer::NetKind;
use nota_core::Millis;
use serde_json::{json, Value};

use super::wire::{b64url, secs};
use super::*;

const FORM: &str = "application/x-www-form-urlencoded";
const JSON: &str = "application/json";
const TOKEN: &str = "/common/oauth2/v2.0/token";
const REDIRECT: &str = "https://micronota.io/connect/";
const SCOPE: &str = "openid profile offline_access Calendars.ReadWrite Tasks.ReadWrite";

fn graph() -> FakeGraph {
    FakeGraph::new(
        Host::new(GRAPH_HOST, 443).expect("a host name"),
        Host::new(LOGIN_HOST, 443).expect("a host name"),
    )
}

fn at(host: &str, verb: Verb, path: &str, headers: &[(HeaderName, &str)], body: &str) -> Request {
    let mut req = Request::new(verb, Host::new(host, 443).expect("a host"), path).expect("a path");
    for (name, value) in headers {
        req = req.with_header(*name, value).expect("a header");
    }
    if !body.is_empty() {
        req = req.with_body(Body::text(body)).expect("a body");
    }
    req
}

fn api(verb: Verb, path: &str, headers: &[(HeaderName, &str)], body: &str) -> Request {
    let mut all = headers.to_vec();
    if !body.is_empty() {
        all.push((HeaderName::ContentType, JSON));
    }
    at(GRAPH_HOST, verb, path, &all, body).with_auth(Auth::Bearer)
}

fn get(path: &str) -> Request {
    api(Verb::Get, path, &[], "")
}

fn post(path: &str, body: &Value) -> Request {
    api(Verb::Post, path, &[], &body.to_string())
}

fn patch(path: &str, body: &Value) -> Request {
    api(Verb::Patch, path, &[], &body.to_string())
}

fn token(form: &str) -> Request {
    at(
        LOGIN_HOST,
        Verb::Post,
        TOKEN,
        &[(HeaderName::ContentType, FORM)],
        form,
    )
}

#[derive(Default)]
struct Got {
    head: Option<Head>,
    body: Vec<u8>,
    pieces: Vec<usize>,
    err: Option<NetKind>,
}

impl Got {
    fn status(&self) -> u16 {
        self.head.as_ref().map_or(0, |h| h.status)
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("a JSON body")
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    fn at(&self, pointer: &str) -> Value {
        self.json().pointer(pointer).cloned().unwrap_or(Value::Null)
    }

    fn ids(&self) -> Vec<String> {
        self.json()["value"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|v| v["id"].as_str().unwrap_or("").to_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn removed(&self) -> Vec<String> {
        self.json()["value"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|v| v.get("@removed").is_some())
                    .map(|v| v["id"].as_str().unwrap_or("").to_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn next(&self) -> Option<String> {
        self.json()["@odata.nextLink"].as_str().map(str::to_owned)
    }

    fn delta(&self) -> Option<String> {
        self.json()["@odata.deltaLink"].as_str().map(str::to_owned)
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
        Flow::Read
    }
}

fn call(g: &mut FakeGraph, req: Request) -> Got {
    let mut got = Got::default();
    got.err = g.send(&req, &mut got).err();
    got
}

fn follow(g: &mut FakeGraph, url: &str) -> Got {
    follow_with(g, url, &[])
}

fn follow_with(g: &mut FakeGraph, url: &str, headers: &[(HeaderName, &str)]) -> Got {
    let mut req = Request::to_url(Verb::Get, url).expect("an https address");
    for (name, value) in headers {
        req = req.with_header(*name, value).expect("a header");
    }
    call(g, req.with_auth(Auth::Bearer))
}

fn view_path(cal: &str) -> String {
    format!("/v1.0/me/calendars/{cal}/calendarView/delta?startDateTime=2026-11-01T00:00:00Z&endDateTime=2026-12-01T00:00:00Z")
}

fn day(d: i64, h: i64) -> i64 {
    secs(2026, 11, d, h, 0, 0)
}

// ---- the token endpoint

const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

fn redeem_form(code: &str, verifier: &str, redirect: &str) -> String {
    format!(
        "client_id=client-1&grant_type=authorization_code&code={code}&redirect_uri={}&code_verifier={verifier}",
        redirect.replace(':', "%3A").replace('/', "%2F")
    )
}

fn signed_in(g: &mut FakeGraph) -> Got {
    let code = g.authorize(REDIRECT, SCOPE, CHALLENGE);
    call(g, token(&redeem_form(&code, VERIFIER, REDIRECT)))
}

fn refresh_form(refresh: &str) -> String {
    format!("client_id=client-1&grant_type=refresh_token&refresh_token={refresh}")
}

#[test]
fn the_pkce_challenge_is_rfc_7636s() {
    assert_eq!(b64url(&sha256(VERIFIER.as_bytes())), CHALLENGE);
}

#[test]
fn a_code_with_its_verifier_gives_the_tokens_and_the_label() {
    let mut g = graph();
    let got = signed_in(&mut g);
    assert_eq!(got.status(), 200, "{}", got.text());
    let body = got.json();
    assert_eq!(body["token_type"], "Bearer");
    assert_eq!(body["expires_in"], 3599);
    assert!(body["access_token"]
        .as_str()
        .is_some_and(|t| t.len() >= 1_200));
    assert!(body["refresh_token"]
        .as_str()
        .is_some_and(|t| t.len() >= 800));
    assert_eq!(body["scope"], SCOPE);
    let claims = body["id_token"]
        .as_str()
        .expect("an id_token")
        .split('.')
        .nth(1)
        .expect("claims")
        .to_owned();
    let decoded = unb64(&claims);
    assert_eq!(decoded["name"], "Ada Lovelace");
    assert_eq!(decoded["preferred_username"], "ada@example.com");
    assert_eq!(g.redeemed(), 1);
    assert_eq!(g.refresh_token(), body["refresh_token"].as_str());
}

fn unb64(text: &str) -> Value {
    const A: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut bits = 0u32;
    let mut n = 0;
    let mut out = Vec::new();
    for c in text.chars() {
        bits = bits << 6 | u32::try_from(A.find(c).expect("base64url")).expect("small");
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push(u8::try_from(bits >> n & 255).expect("a byte"));
        }
    }
    serde_json::from_slice(&out).expect("claims are JSON")
}

#[test]
fn a_code_is_used_once_and_must_match_its_redirect_and_verifier() {
    let mut g = graph();
    let code = g.authorize(REDIRECT, SCOPE, CHALLENGE);
    let wrong = call(
        &mut g,
        token(&redeem_form(
            &code,
            "not-the-verifier-not-the-verifier-not-the",
            REDIRECT,
        )),
    );
    assert_eq!(
        (wrong.status(), wrong.at("/error")),
        (400, json!("invalid_grant"))
    );
    assert_eq!(wrong.at("/error_codes/0"), json!(50_148));
    assert!(wrong
        .at("/error_description")
        .as_str()
        .is_some_and(|d| d.starts_with("AADSTS50148: ") && d.contains("\r\nTrace ID: ")));

    let code = g.authorize(REDIRECT, SCOPE, CHALLENGE);
    let moved = call(
        &mut g,
        token(&redeem_form(&code, VERIFIER, "https://evil.example/")),
    );
    assert_eq!(moved.at("/error"), json!("invalid_grant"));

    let code = g.authorize(REDIRECT, SCOPE, CHALLENGE);
    assert_eq!(
        call(&mut g, token(&redeem_form(&code, VERIFIER, REDIRECT))).status(),
        200
    );
    let again = call(&mut g, token(&redeem_form(&code, VERIFIER, REDIRECT)));
    assert_eq!(
        (again.status(), again.at("/error_codes/0")),
        (400, json!(54_005))
    );

    let unknown = call(&mut g, token(&redeem_form("nope", VERIFIER, REDIRECT)));
    assert_eq!(unknown.at("/error"), json!("invalid_grant"));
}

#[test]
fn the_client_the_tenant_and_the_form_are_checked() {
    let mut g = graph();
    let code = g.authorize(REDIRECT, SCOPE, CHALLENGE);
    let form = redeem_form(&code, VERIFIER, REDIRECT);
    let secret = call(&mut g, token(&format!("{form}&client_secret=s3cret")));
    assert_eq!(
        (secret.status(), secret.at("/error")),
        (401, json!("invalid_client"))
    );
    assert_eq!(secret.at("/error_codes/0"), json!(700_025));

    let other = call(&mut g, token(&form.replace("client-1", "client-2")));
    assert_eq!(
        (other.status(), other.at("/error")),
        (400, json!("unauthorized_client"))
    );

    let wrong_tenant = call(
        &mut g,
        at(
            LOGIN_HOST,
            Verb::Post,
            "/contoso/oauth2/v2.0/token",
            &[(HeaderName::ContentType, FORM)],
            &form,
        ),
    );
    assert_eq!(wrong_tenant.at("/error"), json!("invalid_request"));
    g.set_tenant("contoso");
    let right = call(
        &mut g,
        at(
            LOGIN_HOST,
            Verb::Post,
            "/contoso/oauth2/v2.0/token",
            &[(HeaderName::ContentType, FORM)],
            &form,
        ),
    );
    assert_eq!(right.status(), 200, "{}", right.text());

    let no_type = call(
        &mut g,
        at(
            LOGIN_HOST,
            Verb::Post,
            "/contoso/oauth2/v2.0/token",
            &[],
            &form,
        ),
    );
    assert_eq!(no_type.at("/error"), json!("invalid_request"));
    let grant = call(
        &mut g,
        at(
            LOGIN_HOST,
            Verb::Post,
            "/contoso/oauth2/v2.0/token",
            &[(HeaderName::ContentType, FORM)],
            "client_id=client-1&grant_type=password",
        ),
    );
    assert_eq!(grant.at("/error"), json!("unsupported_grant_type"));
    let get = call(
        &mut g,
        at(LOGIN_HOST, Verb::Get, "/contoso/oauth2/v2.0/token", &[], ""),
    );
    assert_eq!(get.status(), 405);

    g.set_client("client-1", Some("s3cret"));
    let code = g.authorize(REDIRECT, SCOPE, CHALLENGE);
    let form = redeem_form(&code, VERIFIER, REDIRECT);
    let missing = call(
        &mut g,
        at(
            LOGIN_HOST,
            Verb::Post,
            "/contoso/oauth2/v2.0/token",
            &[(HeaderName::ContentType, FORM)],
            &form,
        ),
    );
    assert_eq!(
        (missing.status(), missing.at("/error")),
        (401, json!("invalid_client"))
    );
    let given = call(
        &mut g,
        at(
            LOGIN_HOST,
            Verb::Post,
            "/contoso/oauth2/v2.0/token",
            &[(HeaderName::ContentType, FORM)],
            &format!("{form}&client_secret=s3cret"),
        ),
    );
    assert_eq!(given.status(), 200);
}

#[test]
fn scopes_decide_what_the_answer_holds() {
    let mut g = graph();
    let code = g.authorize(REDIRECT, "Calendars.ReadWrite", CHALLENGE);
    let got = call(&mut g, token(&redeem_form(&code, VERIFIER, REDIRECT)));
    let body = got.json();
    assert!(
        body.get("refresh_token").is_none(),
        "no offline_access, no refresh token"
    );
    assert!(body.get("id_token").is_none(), "no openid, no id_token");
    assert_eq!(g.live_refresh_tokens(), 0);
}

#[test]
fn a_strict_refresh_replaces_the_token_and_the_old_one_dies() {
    let mut g = graph();
    let first = signed_in(&mut g).json()["refresh_token"]
        .as_str()
        .expect("a token")
        .to_owned();
    let got = call(&mut g, token(&refresh_form(&first)));
    assert_eq!(got.status(), 200);
    let second = got.json()["refresh_token"]
        .as_str()
        .expect("a token")
        .to_owned();
    assert_ne!(first, second);
    assert_eq!(g.live_refresh_tokens(), 1);
    let old = call(&mut g, token(&refresh_form(&first)));
    assert_eq!(
        (old.status(), old.at("/error")),
        (400, json!("invalid_grant"))
    );
    assert_eq!(call(&mut g, token(&refresh_form(&second))).status(), 200);
    assert_eq!(g.refreshed(), 2);
}

#[test]
fn a_lenient_refresh_keeps_the_old_token_and_an_absent_one_sends_none() {
    let mut g = graph();
    g.set_rotation(Rotation::Lenient);
    let first = signed_in(&mut g).json()["refresh_token"]
        .as_str()
        .expect("a token")
        .to_owned();
    let second = call(&mut g, token(&refresh_form(&first))).json()["refresh_token"]
        .as_str()
        .expect("a token")
        .to_owned();
    assert_ne!(first, second);
    assert_eq!(call(&mut g, token(&refresh_form(&first))).status(), 200);
    assert_eq!(g.live_refresh_tokens(), 3);

    let mut g = graph();
    g.set_rotation(Rotation::Absent);
    let first = signed_in(&mut g).json()["refresh_token"]
        .as_str()
        .expect("a token")
        .to_owned();
    let got = call(&mut g, token(&refresh_form(&first)));
    assert_eq!(got.status(), 200);
    assert!(got.json().get("refresh_token").is_none());
    assert_eq!(call(&mut g, token(&refresh_form(&first))).status(), 200);
}

#[test]
fn a_revoked_grant_and_a_scope_beyond_the_grant_are_refused() {
    let mut g = graph();
    let first = signed_in(&mut g).json()["refresh_token"]
        .as_str()
        .expect("a token")
        .to_owned();
    let wide = call(
        &mut g,
        token(&format!("{}&scope=Mail.Read", refresh_form(&first))),
    );
    assert_eq!(wide.at("/error"), json!("invalid_scope"));
    let narrow = call(
        &mut g,
        token(&format!(
            "{}&scope=Calendars.ReadWrite",
            refresh_form(&first)
        )),
    );
    assert_eq!(narrow.at("/scope"), json!("Calendars.ReadWrite"));
    let latest = g.refresh_token().expect("a token").to_owned();
    g.revoke_grants();
    let revoked = call(&mut g, token(&refresh_form(&latest)));
    assert_eq!(
        (revoked.status(), revoked.at("/error")),
        (400, json!("invalid_grant"))
    );
    assert_eq!(revoked.at("/error_codes/0"), json!(50_173));
    g.restore_grants();
    assert_eq!(call(&mut g, token(&refresh_form(&latest))).status(), 200);
}

#[test]
fn the_access_token_expires_until_the_next_refresh() {
    let mut g = graph();
    let none = call(
        &mut g,
        at(GRAPH_HOST, Verb::Get, "/v1.0/me/calendars", &[], ""),
    );
    assert_eq!(
        (none.status(), none.at("/error/code")),
        (401, json!("InvalidAuthenticationToken"))
    );
    assert_eq!(call(&mut g, get("/v1.0/me/calendars")).status(), 200);
    g.expire_access();
    assert_eq!(call(&mut g, get("/v1.0/me/calendars")).status(), 401);
    let first = signed_in(&mut g).json()["refresh_token"]
        .as_str()
        .expect("a token")
        .to_owned();
    assert_eq!(call(&mut g, get("/v1.0/me/calendars")).status(), 200);
    g.set_access_requests(Some(2));
    call(&mut g, token(&refresh_form(&first)));
    assert_eq!(call(&mut g, get("/v1.0/me/calendars")).status(), 200);
    assert_eq!(call(&mut g, get("/v1.0/me/calendars")).status(), 200);
    assert_eq!(call(&mut g, get("/v1.0/me/calendars")).status(), 401);
    assert_eq!(call(&mut g, get("/v1.0/me/calendars")).status(), 401);
}

// ---- calendars and the view

#[test]
fn calendars_are_listed_and_paged() {
    let mut g = graph();
    let a = g.add_calendar("Calendar", true);
    let b = g.add_calendar("Birthdays", false);
    g.add_calendar("Holidays", false);
    let got = call(&mut g, get("/v1.0/me/calendars"));
    assert_eq!(got.ids(), vec![a.clone(), b.clone(), got.ids()[2].clone()]);
    let first = &got.json()["value"][0];
    assert_eq!(
        (first["isDefaultCalendar"].clone(), first["canEdit"].clone()),
        (json!(true), json!(true))
    );
    assert_eq!(got.json()["value"][1]["canEdit"], json!(false));

    g.set_page(Some(2));
    let page = call(&mut g, get("/v1.0/me/calendars"));
    assert_eq!(page.ids().len(), 2);
    let next = page.next().expect("a next link");
    let rest = follow(&mut g, &next);
    assert_eq!(rest.ids().len(), 1);
    assert!(rest.next().is_none());
}

fn seeded() -> (FakeGraph, String) {
    let mut g = graph();
    let cal = g.add_calendar("Calendar", true);
    g.add_event(&cal, Event::new("in", day(20, 9), day(20, 10)));
    g.add_event(
        &cal,
        Event::new("edge in", secs(2026, 10, 31, 23, 0, 0), day(1, 1)),
    );
    g.add_event(
        &cal,
        Event::new(
            "after",
            secs(2026, 12, 5, 9, 0, 0),
            secs(2026, 12, 5, 10, 0, 0),
        ),
    );
    g.add_event(
        &cal,
        Event::new(
            "before",
            secs(2026, 10, 30, 9, 0, 0),
            secs(2026, 10, 30, 10, 0, 0),
        ),
    );
    g.add_event(
        &cal,
        Event::new("ends at the start", secs(2026, 10, 31, 23, 0, 0), day(1, 0)),
    );
    (g, cal)
}

fn subjects(got: &Got) -> Vec<String> {
    let mut v: Vec<String> = got.json()["value"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|e| e["subject"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

#[test]
fn the_view_lists_the_events_that_overlap_the_window() {
    let (mut g, cal) = seeded();
    let got = call(&mut g, get(&view_path(&cal)));
    assert_eq!(got.status(), 200, "{}", got.text());
    assert_eq!(subjects(&got), vec!["edge in", "in"]);
    assert!(got.next().is_none());
    let delta = got.delta().expect("a delta link");
    assert!(delta.starts_with("https://graph.microsoft.com/v1.0/me/calendars/"));
    assert!(delta.contains("?$deltatoken="));
    let e = &got.json()["value"][0];
    assert_eq!(e["type"], "singleInstance");
    assert!(e["@odata.etag"]
        .as_str()
        .is_some_and(|t| t.starts_with("W/\"")));
}

#[test]
fn the_window_is_required_and_read_with_its_offset() {
    let (mut g, cal) = seeded();
    let bare = call(
        &mut g,
        get(&format!("/v1.0/me/calendars/{cal}/calendarView/delta")),
    );
    assert_eq!(bare.status(), 400);
    let one = call(
        &mut g,
        get(&format!(
            "/v1.0/me/calendars/{cal}/calendarView/delta?startDateTime=2026-11-01T00:00:00Z"
        )),
    );
    assert_eq!(one.status(), 400);
    let junk = call(
        &mut g,
        get(&format!(
            "/v1.0/me/calendars/{cal}/calendarView/delta?startDateTime=soon&endDateTime=later"
        )),
    );
    assert_eq!(junk.status(), 400);
    // 2026-11-20T10:00:00+02:00 is 08:00Z: a window of one hour around "in" (09:00Z to 10:00Z) misses it, one hour later hits.
    let miss = call(&mut g, get(&format!("/v1.0/me/calendars/{cal}/calendarView/delta?startDateTime=2026-11-20T06:00:00%2B02:00&endDateTime=2026-11-20T10:59:00%2B02:00")));
    assert!(subjects(&miss).is_empty(), "{}", miss.text());
    let hit = call(&mut g, get(&format!("/v1.0/me/calendars/{cal}/calendarView/delta?startDateTime=2026-11-20T06:00:00%2B02:00&endDateTime=2026-11-20T11:01:00%2B02:00")));
    assert_eq!(subjects(&hit), vec!["in"]);
    let none = call(&mut g, get("/v1.0/me/calendars/missing/calendarView/delta?startDateTime=2026-11-01T00:00:00Z&endDateTime=2026-12-01T00:00:00Z"));
    assert_eq!(
        (none.status(), none.at("/error/code")),
        (404, json!("ErrorItemNotFound"))
    );
}

#[test]
fn pages_follow_their_next_links_and_the_last_one_has_the_delta_link() {
    let mut g = graph();
    let cal = g.add_calendar("Calendar", true);
    for n in 0..7 {
        g.add_event(
            &cal,
            Event::new(&format!("e{n}"), day(2 + n, 9), day(2 + n, 10)),
        );
    }
    let mut got = call(
        &mut g,
        api(
            Verb::Get,
            &view_path(&cal),
            &[(HeaderName::Prefer, "odata.maxpagesize=3")],
            "",
        ),
    );
    let mut seen = subjects(&got);
    assert_eq!(seen.len(), 3);
    let mut pages = 1;
    while let Some(next) = got.next() {
        assert!(next.contains("$skiptoken="));
        assert!(got.delta().is_none(), "a delta link only on the last page");
        got = follow_with(
            &mut g,
            &next,
            &[(HeaderName::Prefer, "odata.maxpagesize=3")],
        );
        seen.extend(subjects(&got));
        pages += 1;
    }
    assert_eq!(pages, 3);
    seen.sort();
    assert_eq!(seen, ["e0", "e1", "e2", "e3", "e4", "e5", "e6"]);
    assert!(got.delta().is_some());
    g.set_page(Some(2));
    let again = call(&mut g, get(&view_path(&cal)));
    assert_eq!(subjects(&again).len(), 2, "set_page beats the request");
}

#[test]
fn a_delta_link_lists_what_changed_and_what_went() {
    let (mut g, cal) = seeded();
    let first = call(&mut g, get(&view_path(&cal)));
    let ids = first.ids();
    let delta = first.delta().expect("a delta link");

    let quiet = follow(&mut g, &delta);
    assert_eq!(quiet.status(), 200);
    assert!(quiet.ids().is_empty());
    let delta = quiet.delta().expect("a new delta link");

    let inside = ids[0].clone();
    g.edit_event(&cal, &inside, |e| e.subject = "renamed".to_owned());
    let added = g.add_event(&cal, Event::new("new", day(25, 9), day(25, 10)));
    g.add_event(
        &cal,
        Event::new("far", secs(2027, 3, 1, 9, 0, 0), secs(2027, 3, 1, 10, 0, 0)),
    );
    g.remove_event(&cal, &ids[1]);
    let got = follow(&mut g, &delta);
    assert_eq!(subjects(&got), vec!["new", "renamed"]);
    assert_eq!(got.removed(), vec![ids[1].clone()]);
    assert!(got.ids().contains(&wire_mutable(&added)));
    let removed = got.json()["value"]
        .as_array()
        .expect("values")
        .iter()
        .find(|v| v.get("@removed").is_some())
        .cloned()
        .expect("a removed entry");
    assert_eq!(removed["@removed"]["reason"], "deleted");

    let delta = got.delta().expect("a new delta link");
    g.edit_event(&cal, &added, |e| {
        e.start = secs(2027, 4, 1, 9, 0, 0);
        e.end = secs(2027, 4, 1, 10, 0, 0);
    });
    let moved_out = follow(&mut g, &delta);
    assert_eq!(
        moved_out.removed(),
        vec![wire_mutable(&added)],
        "an event that left the window is told as removed"
    );
    assert!(follow(&mut g, &moved_out.delta().expect("a link"))
        .ids()
        .is_empty());
}

#[test]
fn a_delta_link_carries_its_window_and_a_new_window_starts_again() {
    let (mut g, cal) = seeded();
    let delta = call(&mut g, get(&view_path(&cal)))
        .delta()
        .expect("a delta link");
    g.add_event(
        &cal,
        Event::new(
            "december",
            secs(2026, 12, 5, 12, 0, 0),
            secs(2026, 12, 5, 13, 0, 0),
        ),
    );
    assert!(
        follow(&mut g, &delta).ids().is_empty(),
        "the link's window is November"
    );
    let december = call(&mut g, get(&format!("/v1.0/me/calendars/{cal}/calendarView/delta?startDateTime=2026-12-01T00:00:00Z&endDateTime=2027-01-01T00:00:00Z")));
    assert_eq!(subjects(&december), vec!["after", "december"]);
}

#[test]
fn an_expired_link_is_gone_and_a_foreign_one_is_refused() {
    let (mut g, cal) = seeded();
    let delta = call(&mut g, get(&view_path(&cal)))
        .delta()
        .expect("a delta link");
    let other = g.add_calendar("Other", true);
    g.expire_events(&cal);
    let gone = follow(&mut g, &delta);
    assert_eq!(
        (gone.status(), gone.at("/error/code")),
        (410, json!("syncStateNotFound"))
    );
    let fresh = call(&mut g, get(&view_path(&cal)));
    let link = fresh.delta().expect("a link made after the expiry");
    assert_eq!(follow(&mut g, &link).status(), 200);

    let foreign = follow(&mut g, &link.replace(&cal, &other));
    assert_eq!(foreign.status(), 400);
    let junk = follow(&mut g, &format!("https://graph.microsoft.com/v1.0/me/calendars/{cal}/calendarView/delta?$deltatoken=garbage"));
    assert_eq!(junk.status(), 400);
}

#[test]
fn links_can_be_made_as_long_as_graphs() {
    let (mut g, cal) = seeded();
    g.set_link_pad(1_800);
    let delta = call(&mut g, get(&view_path(&cal)))
        .delta()
        .expect("a delta link");
    assert!(delta.len() >= 1_800, "{}", delta.len());
    assert_eq!(follow(&mut g, &delta).status(), 200);
}

#[test]
fn select_is_honoured_ignored_or_refused() {
    let (mut g, cal) = seeded();
    let path = format!("{}&$select=subject,start", view_path(&cal));
    let got = call(&mut g, get(&path));
    let e = got.json()["value"][0]
        .as_object()
        .cloned()
        .expect("an event");
    let mut keys: Vec<&str> = e.keys().map(String::as_str).collect();
    keys.sort();
    assert_eq!(keys, ["@odata.etag", "id", "start", "subject"]);
    g.set_select(Select::Ignore);
    assert!(call(&mut g, get(&path)).json()["value"][0]
        .get("body")
        .is_some());
    g.set_select(Select::Refuse);
    assert_eq!(call(&mut g, get(&path)).status(), 400);
    let encoded = view_path(&cal) + "&%24select=subject";
    g.set_select(Select::Honour);
    assert!(call(&mut g, get(&encoded)).json()["value"][0]
        .get("body")
        .is_none());
}

// ---- events

fn event_body() -> Value {
    json!({
        "subject": "Dentist",
        "body": {"contentType": "text", "content": "Bring the card"},
        "start": {"dateTime": "2026-11-20T09:00:00", "timeZone": "Europe/Berlin"},
        "end": {"dateTime": "2026-11-20T10:00:00", "timeZone": "Europe/Berlin"},
        "location": {"displayName": "Main street 1"},
        "isReminderOn": true,
        "reminderMinutesBeforeStart": 30,
        "transactionId": "key-1",
    })
}

fn events_path(cal: &str) -> String {
    format!("/v1.0/me/calendars/{cal}/events")
}

#[test]
fn an_event_is_created_read_changed_and_deleted() {
    let mut g = graph();
    let cal = g.add_calendar("Calendar", true);
    let made = call(&mut g, post(&events_path(&cal), &event_body()));
    assert_eq!(made.status(), 201, "{}", made.text());
    let e = made.json();
    assert_eq!(
        e["start"]["dateTime"], "2026-11-20T08:00:00.0000000",
        "Berlin in winter is UTC+1"
    );
    assert_eq!(e["start"]["timeZone"], "UTC");
    assert_eq!(e["originalStartTimeZone"], "Europe/Berlin");
    assert_eq!(e["location"]["displayName"], "Main street 1");
    assert_eq!(
        (
            e["isReminderOn"].clone(),
            e["reminderMinutesBeforeStart"].clone()
        ),
        (json!(true), json!(30))
    );
    assert_eq!(e["transactionId"], "key-1");
    let id = e["id"].as_str().expect("an id").to_owned();
    assert!(id.starts_with("AAMk"), "the mutable form without Prefer");
    let head = made.head.as_ref().expect("a head");
    assert!(head
        .location
        .as_deref()
        .is_some_and(|l| l.starts_with("https://graph.microsoft.com/v1.0/me/events/")));
    assert!(head.etag.as_deref().is_some_and(|t| t.starts_with("W/\"")));

    let read = call(&mut g, get(&format!("/v1.0/me/events/{id}")));
    assert_eq!(read.at("/subject"), json!("Dentist"));
    let nested = call(&mut g, get(&format!("{}/{id}", events_path(&cal))));
    assert_eq!(nested.status(), 200);

    let key = read.at("/@odata.etag");
    let changed = call(
        &mut g,
        patch(
            &format!("/v1.0/me/events/{id}"),
            &json!({"subject": "Dentist (moved)", "start": {"dateTime": "2026-11-20T11:00:00", "timeZone": "UTC"}, "end": {"dateTime": "2026-11-20T12:00:00", "timeZone": "UTC"}}),
        ),
    );
    assert_eq!(changed.status(), 200, "{}", changed.text());
    assert_eq!(changed.at("/subject"), json!("Dentist (moved)"));
    assert_eq!(
        changed.at("/location/displayName"),
        json!("Main street 1"),
        "only the fields sent change"
    );
    assert_ne!(changed.at("/@odata.etag"), key);
    let stale = call(
        &mut g,
        api(
            Verb::Patch,
            &format!("/v1.0/me/events/{id}"),
            &[(HeaderName::IfMatch, key.as_str().expect("a tag"))],
            "{\"subject\":\"x\"}",
        ),
    );
    assert_eq!(
        (stale.status(), stale.at("/error/code")),
        (412, json!("PreconditionFailed"))
    );
    let current = changed.at("/@odata.etag");
    let fine = call(
        &mut g,
        api(
            Verb::Patch,
            &format!("/v1.0/me/events/{id}"),
            &[(HeaderName::IfMatch, current.as_str().expect("a tag"))],
            "{\"subject\":\"y\"}",
        ),
    );
    assert_eq!(fine.status(), 200);

    assert_eq!(
        call(
            &mut g,
            api(Verb::Delete, &format!("/v1.0/me/events/{id}"), &[], "")
        )
        .status(),
        204
    );
    let gone = call(
        &mut g,
        api(Verb::Delete, &format!("/v1.0/me/events/{id}"), &[], ""),
    );
    assert_eq!(
        (gone.status(), gone.at("/error/code")),
        (404, json!("ErrorItemNotFound"))
    );
    assert_eq!(
        call(&mut g, get(&format!("/v1.0/me/events/{id}"))).status(),
        404
    );
}

#[test]
fn a_transaction_id_makes_a_retry_find_the_event_unless_the_server_does_not_care() {
    let mut g = graph();
    let cal = g.add_calendar("Calendar", true);
    let first = call(&mut g, post(&events_path(&cal), &event_body()));
    let second = call(&mut g, post(&events_path(&cal), &event_body()));
    assert_eq!(second.status(), 201);
    assert_eq!(first.at("/id"), second.at("/id"));
    assert_eq!(g.event_ids(&cal).len(), 1);
    g.set_dedupe(false);
    call(&mut g, post(&events_path(&cal), &event_body()));
    assert_eq!(g.event_ids(&cal).len(), 2);
}

#[test]
fn prefer_decides_the_id_form_and_the_body_type() {
    let mut g = graph();
    let cal = g.add_calendar("Calendar", true);
    let id = g.add_event(
        &cal,
        Event::new("Outlook's", day(20, 9), day(20, 10)).with_notes("<p>hello &amp; bye</p>", true),
    );
    let plain = call(&mut g, get(&format!("/v1.0/me/events/{id}")));
    assert!(plain
        .at("/id")
        .as_str()
        .is_some_and(|i| i.starts_with("AAMk")));
    assert_eq!(plain.at("/body/contentType"), json!("html"));
    let prefer = "IdType=\"ImmutableId\", outlook.timezone=\"UTC\", outlook.body-content-type=\"text\", odata.maxpagesize=5";
    let wanted = call(
        &mut g,
        api(
            Verb::Get,
            &format!("/v1.0/me/events/{id}"),
            &[(HeaderName::Prefer, prefer)],
            "",
        ),
    );
    assert_eq!(wanted.at("/id"), json!(id));
    assert_eq!(wanted.at("/body/contentType"), json!("text"));
    assert_eq!(wanted.at("/body/content"), json!("hello &amp; bye"));
    assert_eq!(wanted.at("/bodyPreview"), json!("hello &amp; bye"));

    let own = g.add_event(
        &cal,
        Event::new("Ours", day(21, 9), day(21, 10)).with_notes("a < b", false),
    );
    let html = call(&mut g, get(&format!("/v1.0/me/events/{own}")));
    assert!(html
        .at("/body/content")
        .as_str()
        .is_some_and(|c| c.contains("<body>a &lt; b</body>")));
    let text = call(
        &mut g,
        api(
            Verb::Get,
            &format!("/v1.0/me/events/{own}"),
            &[(HeaderName::Prefer, "outlook.body-content-type=\"text\"")],
            "",
        ),
    );
    assert_eq!(text.at("/body/content"), json!("a < b"));

    let zone = call(
        &mut g,
        api(
            Verb::Get,
            &format!("/v1.0/me/events/{id}"),
            &[(HeaderName::Prefer, "outlook.timezone=\"Europe/Berlin\"")],
            "",
        ),
    );
    assert_eq!(zone.at("/error/code"), json!("ErrorInvalidTimeZone"));
}

#[test]
fn an_event_is_checked_as_graph_checks_it() {
    let mut g = graph();
    let cal = g.add_calendar("Calendar", true);
    let ro = g.add_calendar("Birthdays", false);
    let path = events_path(&cal);
    let status = |g: &mut FakeGraph, req| call(g, req).status();

    let mut body = event_body();
    body["subject"] = json!("x".repeat(256));
    assert_eq!(
        status(&mut g, post(&path, &body)),
        400,
        "a subject over 255"
    );
    g.set_title_max(300);
    body["transactionId"] = json!("long");
    assert_eq!(status(&mut g, post(&path, &body)), 201);

    let mut all_day = event_body();
    all_day["isAllDay"] = json!(true);
    all_day["transactionId"] = json!("a");
    assert_eq!(
        status(&mut g, post(&path, &all_day)),
        400,
        "not at midnight"
    );
    all_day["start"] = json!({"dateTime": "2026-11-21T00:00:00", "timeZone": "UTC"});
    all_day["end"] = json!({"dateTime": "2026-11-22T00:00:00", "timeZone": "UTC"});
    let made = call(&mut g, post(&path, &all_day));
    assert_eq!(made.status(), 201, "{}", made.text());
    assert_eq!(made.at("/isAllDay"), json!(true));
    assert_eq!(
        made.at("/end/dateTime"),
        json!("2026-11-22T00:00:00.0000000")
    );

    let mut backwards = event_body();
    backwards["transactionId"] = json!("b");
    backwards["end"] = json!({"dateTime": "2026-11-20T08:00:00", "timeZone": "Europe/Berlin"});
    assert_eq!(status(&mut g, post(&path, &backwards)), 400);
    let mut zone = event_body();
    zone["start"]["timeZone"] = json!("Mars/Olympus");
    assert_eq!(
        call(&mut g, post(&path, &zone)).at("/error/code"),
        json!("ErrorInvalidTimeZone")
    );
    let mut windows = event_body();
    windows["transactionId"] = json!("w");
    windows["start"]["timeZone"] = json!("W. Europe Standard Time");
    windows["end"]["timeZone"] = json!("W. Europe Standard Time");
    assert_eq!(
        call(&mut g, post(&path, &windows)).at("/start/dateTime"),
        json!("2026-11-20T08:00:00.0000000")
    );
    assert_eq!(
        status(&mut g, post(&path, &json!({"subject": "no times"}))),
        400
    );

    assert_eq!(
        status(
            &mut g,
            at(GRAPH_HOST, Verb::Post, &path, &[], "{}").with_auth(Auth::Bearer)
        ),
        415,
        "no content type of JSON"
    );
    let garbled = at(
        GRAPH_HOST,
        Verb::Post,
        &path,
        &[(HeaderName::ContentType, JSON)],
        "{",
    )
    .with_auth(Auth::Bearer);
    assert_eq!(status(&mut g, garbled), 400);
    g.set_item_max(100);
    assert_eq!(call(&mut g, post(&path, &event_body())).status(), 413);
    g.set_item_max(64 * 1024);

    assert_eq!(
        call(&mut g, post(&events_path(&ro), &event_body())).at("/error/code"),
        json!("ErrorAccessDenied")
    );
    let id = g.add_event(&ro, Event::new("birthday", day(3, 0), day(4, 0)));
    assert_eq!(
        status(
            &mut g,
            patch(&format!("/v1.0/me/events/{id}"), &json!({"subject": "x"}))
        ),
        403
    );
    assert_eq!(
        status(
            &mut g,
            api(Verb::Delete, &format!("/v1.0/me/events/{id}"), &[], "")
        ),
        403
    );
    assert_eq!(
        call(
            &mut g,
            post("/v1.0/me/calendars/none/events", &event_body())
        )
        .status(),
        404
    );
}

#[test]
fn what_the_device_never_sends_is_not_in_the_record_and_attendees_come_back_as_held() {
    let mut g = graph();
    let cal = g.add_calendar("Calendar", true);
    let id = g.add_event(
        &cal,
        Event::new("Meeting", day(20, 9), day(20, 10)).with_attendee("bob@example.com"),
    );
    let got = call(&mut g, get(&format!("/v1.0/me/events/{id}")));
    assert_eq!(
        got.at("/attendees/0/emailAddress/address"),
        json!("bob@example.com")
    );
    let sent = g.requests().last().expect("a request");
    assert_eq!(sent.json(), None);
    assert!(!sent.body_text().contains("attendees"));
}

#[test]
fn a_series_is_listed_as_occurrences_and_an_occurrence_is_changed_or_cancelled_on_its_own() {
    let mut g = graph();
    let cal = g.add_calendar("Calendar", true);
    let ids = g.add_series(&cal, &Event::new("Standup", day(2, 9), day(2, 10)), 7, 4);
    let got = call(&mut g, get(&view_path(&cal)));
    assert_eq!(got.ids().len(), 4);
    let v = got.json()["value"].clone();
    assert!(v
        .as_array()
        .expect("values")
        .iter()
        .all(|e| e["type"] == "occurrence" && e["seriesMasterId"].is_string()));
    assert_eq!(v[0]["seriesMasterId"], v[3]["seriesMasterId"]);
    let delta = got.delta().expect("a link");

    let moved = call(
        &mut g,
        patch(
            &format!("/v1.0/me/events/{}", ids[1]),
            &json!({"subject": "Standup (late)"}),
        ),
    );
    assert_eq!(moved.at("/type"), json!("exception"));
    assert_eq!(
        call(
            &mut g,
            api(
                Verb::Delete,
                &format!("/v1.0/me/events/{}", ids[2]),
                &[],
                ""
            )
        )
        .status(),
        204
    );
    let after = follow(&mut g, &delta);
    assert_eq!(subjects(&after), vec!["Standup (late)"]);
    assert_eq!(after.removed(), vec![wire_mutable(&ids[2])]);
}

fn wire_mutable(id: &str) -> String {
    json::mutable_id(id)
}

// ---- To Do

fn tasks_path(list: &str) -> String {
    format!("/v1.0/me/todo/lists/{list}/tasks")
}

#[test]
fn lists_are_made_renamed_listed_and_deleted() {
    let mut g = graph();
    let tasks = g.add_list("Tasks");
    let made = call(
        &mut g,
        post("/v1.0/me/todo/lists", &json!({"displayName": "Shopping"})),
    );
    assert_eq!(made.status(), 201);
    assert_eq!(made.at("/wellknownListName"), json!("none"));
    let id = made.at("/id").as_str().expect("an id").to_owned();
    assert_eq!(
        call(&mut g, post("/v1.0/me/todo/lists", &json!({}))).status(),
        400
    );

    let delta = call(&mut g, get("/v1.0/me/todo/lists/delta"));
    assert_eq!(delta.ids().len(), 2);
    assert_eq!(delta.json()["value"][0]["wellknownListName"], "defaultList");
    let link = delta.delta().expect("a delta link");

    let renamed = call(
        &mut g,
        patch(
            &format!("/v1.0/me/todo/lists/{id}"),
            &json!({"displayName": "Groceries"}),
        ),
    );
    assert_eq!(renamed.at("/displayName"), json!("Groceries"));
    assert_eq!(g.list_name(&id), Some("Groceries"));
    assert_eq!(
        call(
            &mut g,
            api(
                Verb::Delete,
                &format!("/v1.0/me/todo/lists/{tasks}"),
                &[],
                ""
            )
        )
        .status(),
        403,
        "the default list stays"
    );
    assert_eq!(
        call(
            &mut g,
            api(Verb::Delete, &format!("/v1.0/me/todo/lists/{id}"), &[], "")
        )
        .status(),
        204
    );
    let changes = follow(&mut g, &link);
    assert_eq!(changes.ids(), vec![id.clone()]);
    assert_eq!(changes.removed(), vec![id.clone()]);
    assert_eq!(call(&mut g, get(&tasks_path(&id))).status(), 404);
    assert_eq!(
        call(&mut g, get(&format!("{}/delta", tasks_path(&id)))).status(),
        404
    );
}

#[test]
fn a_task_is_created_with_its_key_and_read_with_the_expansion_only() {
    let mut g = graph();
    let list = g.add_list("Tasks");
    let body = json!({
        "title": "Buy milk",
        "body": {"content": "2 litres", "contentType": "text"},
        "importance": "high",
        "dueDateTime": {"dateTime": "2026-11-25T17:30:00", "timeZone": "Europe/Berlin"},
        "isReminderOn": true,
        "reminderDateTime": {"dateTime": "2026-11-25T08:00:00", "timeZone": "Europe/Berlin"},
        "categories": ["errand"],
        "linkedResources": [{"webUrl": "https://micronota.io/", "applicationName": "microNOTA", "displayName": "memo", "externalId": "key-7"}],
    });
    let made = call(&mut g, post(&tasks_path(&list), &body));
    assert_eq!(made.status(), 201, "{}", made.text());
    assert_eq!(made.at("/importance"), json!("high"));
    assert_eq!(
        made.at("/dueDateTime/dateTime"),
        json!("2026-11-25T00:00:00.0000000"),
        "To Do keeps the date"
    );
    assert_eq!(made.at("/dueDateTime/timeZone"), json!("Europe/Berlin"));
    assert_eq!(
        made.at("/reminderDateTime/dateTime"),
        json!("2026-11-25T08:00:00.0000000")
    );
    assert_eq!(made.at("/linkedResources/0/externalId"), json!("key-7"));
    let id = made.at("/id").as_str().expect("an id").to_owned();

    let plain = call(&mut g, get(&format!("{}/{id}", tasks_path(&list))));
    assert!(plain.json().get("linkedResources").is_none());
    let expanded = call(
        &mut g,
        get(&format!(
            "{}/{id}?$expand=linkedResources",
            tasks_path(&list)
        )),
    );
    assert_eq!(expanded.at("/linkedResources/0/externalId"), json!("key-7"));

    let delta = call(&mut g, get(&format!("{}/delta", tasks_path(&list))));
    assert!(delta.json()["value"][0].get("linkedResources").is_none());
    let delta = call(
        &mut g,
        get(&format!(
            "{}/delta?$expand=linkedResources",
            tasks_path(&list)
        )),
    );
    assert_eq!(
        delta.at("/value/0/linkedResources/0/externalId"),
        json!("key-7")
    );
    assert_eq!(
        g.task(&list, &id).and_then(Task::external_id),
        Some("key-7")
    );

    let twice = call(&mut g, post(&tasks_path(&list), &body));
    assert_ne!(
        twice.at("/id"),
        made.at("/id"),
        "a task made twice is two tasks"
    );
    assert_eq!(
        call(
            &mut g,
            post(&tasks_path(&list), &json!({"importance": "low"}))
        )
        .status(),
        400,
        "a title is required"
    );
}

#[test]
fn a_task_delta_link_carries_the_expansion_of_the_request_it_began_with() {
    let mut g = graph();
    let list = g.add_list("Tasks");
    let mut task = Task::new("Buy milk");
    task.linked.push(Linked {
        id: String::new(),
        web_url: String::new(),
        app: "microNOTA".to_owned(),
        display: "memo".to_owned(),
        external_id: "key-7".to_owned(),
    });
    g.add_task(&list, task);
    g.add_task(&list, Task::new("Second"));
    g.set_page(Some(1));
    let first = call(
        &mut g,
        get(&format!(
            "{}/delta?$expand=linkedResources",
            tasks_path(&list)
        )),
    );
    let next = first.next().expect("a second page");
    let second = follow(&mut g, &next);
    assert_eq!(second.json()["value"].as_array().map(Vec::len), Some(1));
    let done = second.delta().expect("the delta link");
    g.add_task(&list, {
        let mut t = Task::new("Third");
        t.linked.push(Linked {
            id: String::new(),
            web_url: String::new(),
            app: "microNOTA".to_owned(),
            display: "memo".to_owned(),
            external_id: "key-9".to_owned(),
        });
        t
    });
    let changed = follow(&mut g, &done);
    assert_eq!(
        changed.at("/value/0/linkedResources/0/externalId"),
        json!("key-9"),
        "the link was made from a request that expanded"
    );
    g.set_page(None);
    let bare = call(&mut g, get(&format!("{}/delta", tasks_path(&list))));
    let bare_done = bare.delta().expect("the delta link");
    g.add_task(&list, Task::new("Fourth"));
    let changed = follow(&mut g, &bare_done);
    assert!(
        changed.json()["value"][0].get("linkedResources").is_none(),
        "a link of a request that did not expand does not"
    );
}

#[test]
fn a_task_changes_completes_and_goes() {
    let mut g = graph();
    let list = g.add_list("Tasks");
    let id = g.add_task(&list, Task::new("Write").with_due("2026-11-30"));
    let path = format!("{}/{id}", tasks_path(&list));
    let done = call(&mut g, patch(&path, &json!({"status": "completed"})));
    assert_eq!(done.at("/status"), json!("completed"));
    assert_eq!(
        done.at("/completedDateTime/dateTime"),
        json!("2026-11-19T10:00:00.0000000")
    );
    assert_eq!(
        done.at("/title"),
        json!("Write"),
        "only the fields sent change"
    );
    let reopened = call(&mut g, patch(&path, &json!({"status": "notStarted"})));
    assert!(reopened.json().get("completedDateTime").is_none());
    let cleared = call(&mut g, patch(&path, &json!({"dueDateTime": null})));
    assert!(cleared.json().get("dueDateTime").is_none());
    assert_eq!(
        call(&mut g, patch(&path, &json!({"status": "finished"}))).status(),
        400
    );
    assert_eq!(
        call(&mut g, patch(&path, &json!({"importance": "urgent"}))).status(),
        400
    );

    let key = cleared.at("/@odata.etag");
    let stale = call(
        &mut g,
        api(
            Verb::Patch,
            &path,
            &[(HeaderName::IfMatch, "W/\"old\"")],
            "{\"title\":\"x\"}",
        ),
    );
    assert_eq!(stale.status(), 412);
    assert_ne!(key, Value::Null);

    let delta = call(&mut g, get(&format!("{}/delta", tasks_path(&list))));
    let link = delta.delta().expect("a link");
    assert_eq!(
        call(&mut g, api(Verb::Delete, &path, &[], "")).status(),
        204
    );
    let after = follow(&mut g, &link);
    assert_eq!(after.removed(), vec![id.clone()]);
    assert_eq!(call(&mut g, get(&path)).status(), 404);
}

#[test]
fn a_reminder_needs_both_fields() {
    let mut g = graph();
    let list = g.add_list("Tasks");
    let at_time = json!({"dateTime": "2026-11-25T08:00:00", "timeZone": "UTC"});
    let no_flag = call(
        &mut g,
        post(
            &tasks_path(&list),
            &json!({"title": "a", "reminderDateTime": at_time}),
        ),
    );
    assert_eq!(no_flag.at("/isReminderOn"), json!(false));
    assert!(
        no_flag.json().get("reminderDateTime").is_none(),
        "a reminder without isReminderOn is not kept"
    );
    let no_time = call(
        &mut g,
        post(
            &tasks_path(&list),
            &json!({"title": "b", "isReminderOn": true}),
        ),
    );
    assert_eq!(no_time.status(), 400);
    let both = call(
        &mut g,
        post(
            &tasks_path(&list),
            &json!({"title": "c", "isReminderOn": true, "reminderDateTime": at_time}),
        ),
    );
    let path = format!(
        "{}/{}",
        tasks_path(&list),
        both.at("/id").as_str().expect("an id")
    );
    let off = call(&mut g, patch(&path, &json!({"isReminderOn": false})));
    assert!(off.json().get("reminderDateTime").is_none());
}

#[test]
fn linked_resources_can_be_added_on_their_own_and_a_move_is_a_delete_and_a_create() {
    let mut g = graph();
    let a = g.add_list("Tasks");
    let b = g.add_list("Work");
    g.set_inline_linked(false);
    let linked = json!({"webUrl": "https://micronota.io/", "applicationName": "microNOTA", "displayName": "m", "externalId": "k-1"});
    let made = call(
        &mut g,
        post(
            &tasks_path(&a),
            &json!({"title": "t", "linkedResources": [linked.clone()]}),
        ),
    );
    assert_eq!(made.at("/linkedResources"), json!([]), "dropped");
    let id = made.at("/id").as_str().expect("an id").to_owned();
    let link = call(
        &mut g,
        post(&format!("{}/{id}/linkedResources", tasks_path(&a)), &linked),
    );
    assert_eq!(link.status(), 201);
    assert_eq!(link.at("/externalId"), json!("k-1"));
    assert_eq!(
        call(
            &mut g,
            get(&format!("{}/{id}/linkedResources", tasks_path(&a)))
        )
        .at("/value/0/externalId"),
        json!("k-1")
    );

    let start = call(
        &mut g,
        get(&format!("{}/delta?$expand=linkedResources", tasks_path(&a))),
    );
    let link_a = start.delta().expect("a link");
    let new = g.move_task(&a, &b, &id).expect("a new id");
    assert_ne!(new, id);
    let old = follow(&mut g, &link_a);
    assert_eq!(old.removed(), vec![id]);
    let there = call(
        &mut g,
        get(&format!("{}/delta?$expand=linkedResources", tasks_path(&b))),
    );
    assert_eq!(there.at("/value/0/id"), json!(new));
    assert_eq!(
        there.at("/value/0/linkedResources/0/externalId"),
        json!("k-1"),
        "the move keeps the key"
    );
}

#[test]
fn task_pages_and_expiry_work_as_the_view_does() {
    let mut g = graph();
    let list = g.add_list("Tasks");
    for n in 0..5 {
        g.add_task(&list, Task::new(&format!("t{n}")));
    }
    g.set_page(Some(2));
    let mut got = call(&mut g, get(&format!("{}/delta", tasks_path(&list))));
    let mut count = got.ids().len();
    while let Some(next) = got.next() {
        got = follow(&mut g, &next);
        count += got.ids().len();
    }
    assert_eq!(count, 5);
    let link = got.delta().expect("a link");
    g.expire_tasks(&list);
    assert_eq!(follow(&mut g, &link).status(), 410);
    let lists = call(&mut g, get("/v1.0/me/todo/lists/delta"))
        .delta()
        .expect("a link");
    g.expire_lists();
    assert_eq!(
        follow(&mut g, &lists).at("/error/code"),
        json!("syncStateNotFound")
    );
}

// ---- faults and the record

#[test]
fn a_scripted_fault_meets_the_next_request_that_matches() {
    let mut g = graph();
    let cal = g.add_calendar("Calendar", true);
    g.script(
        Target::Route(Route::Calendars),
        [Fault::Status(500), Fault::Ok, Fault::Status(503)],
    );
    g.script(
        Target::Verb(Verb::Post),
        [Fault::Error {
            status: 409,
            code: "ErrorIrresolvableConflict".into(),
        }],
    );
    assert_eq!(
        call(&mut g, get("/v1.0/me/calendars")).at("/error/code"),
        json!("generalException")
    );
    assert_eq!(
        call(&mut g, get(&view_path(&cal))).status(),
        200,
        "another route is not met"
    );
    assert_eq!(call(&mut g, get("/v1.0/me/calendars")).status(), 200);
    assert_eq!(
        call(&mut g, get("/v1.0/me/calendars")).at("/error/code"),
        json!("ServiceNotAvailable")
    );
    assert_eq!(
        call(&mut g, post(&events_path(&cal), &event_body())).status(),
        409
    );
    assert_eq!(g.event_ids(&cal).len(), 0, "a fault applies nothing");
    assert_eq!(g.unused(), 0);
    g.set_down(Fault::Status(504));
    assert_eq!(call(&mut g, get("/v1.0/me/calendars")).status(), 504);
    g.set_up();
    assert_eq!(call(&mut g, get("/v1.0/me/calendars")).status(), 200);
}

#[test]
fn every_class_of_failure_can_be_scripted() {
    let mut g = graph();
    let cal = g.add_calendar("Calendar", true);
    g.script(
        Target::Any,
        [
            Fault::Throttled {
                status: 429,
                retry_after: 7,
            },
            Fault::Throttled {
                status: 503,
                retry_after: 30,
            },
            Fault::Fail(NetKind::Tls),
            Fault::Garbage,
            Fault::Redirect {
                status: 302,
                location: "https://login.example/".into(),
            },
            Fault::Body {
                status: 200,
                body: "<html>portal</html>".into(),
            },
            Fault::Status(401),
            Fault::Status(403),
            Fault::Status(404),
            Fault::Status(410),
            Fault::Status(412),
            Fault::Status(413),
        ],
    );
    let throttled = call(&mut g, get("/v1.0/me/calendars"));
    assert_eq!(
        (
            throttled.status(),
            throttled.head.as_ref().and_then(|h| h.retry_after)
        ),
        (429, Some(7))
    );
    assert_eq!(throttled.at("/error/code"), json!("TooManyRequests"));
    let busy = call(&mut g, get("/v1.0/me/calendars"));
    assert_eq!(
        (
            busy.status(),
            busy.head.as_ref().and_then(|h| h.retry_after)
        ),
        (503, Some(30))
    );
    assert_eq!(
        call(&mut g, get("/v1.0/me/calendars")).err,
        Some(NetKind::Tls)
    );
    let garbage = call(&mut g, get("/v1.0/me/calendars"));
    assert_eq!(garbage.status(), 200);
    assert!(serde_json::from_slice::<Value>(&garbage.body).is_err());
    let redirect = call(&mut g, get("/v1.0/me/calendars"));
    assert_eq!(
        (redirect.status(), redirect.head.and_then(|h| h.location)),
        (302, Some("https://login.example/".to_owned()))
    );
    assert_eq!(
        call(&mut g, get("/v1.0/me/calendars")).text(),
        "<html>portal</html>"
    );
    for (status, code) in [
        (401, "InvalidAuthenticationToken"),
        (403, "ErrorAccessDenied"),
        (404, "ErrorItemNotFound"),
        (410, "syncStateNotFound"),
        (412, "PreconditionFailed"),
        (413, "RequestEntityTooLarge"),
    ] {
        let got = call(&mut g, get(&view_path(&cal)));
        assert_eq!((got.status(), got.at("/error/code")), (status, json!(code)));
        assert_eq!(
            got.at("/error/innerError/request-id")
                .as_str()
                .map(str::len),
            Some(36)
        );
    }
    assert_eq!(g.unused(), 0);
}

#[test]
fn the_token_endpoint_meets_faults_too() {
    let mut g = graph();
    g.script(
        Target::Token,
        [
            Fault::oauth("invalid_grant", 70_008),
            Fault::oauth("invalid_client", 7_000_218),
            Fault::Status(500),
        ],
    );
    let first = signed_in(&mut g);
    assert_eq!(
        (first.status(), first.at("/error")),
        (400, json!("invalid_grant"))
    );
    assert_eq!(first.at("/error_codes/0"), json!(70_008));
    let second = signed_in(&mut g);
    assert_eq!(
        (second.status(), second.at("/error")),
        (401, json!("invalid_client"))
    );
    assert_eq!(signed_in(&mut g).status(), 500);
    assert_eq!(g.redeemed(), 0, "a fault applies nothing");
    assert_eq!(signed_in(&mut g).status(), 200);
}

#[test]
fn a_lost_answer_was_applied_and_a_cut_one_breaks_the_body() {
    let mut g = graph();
    let cal = g.add_calendar("Calendar", true);
    g.script(Target::Verb(Verb::Post), [Fault::Lost]);
    let lost = call(&mut g, post(&events_path(&cal), &event_body()));
    assert_eq!(lost.err, Some(NetKind::Lost));
    assert!(lost.head.is_none());
    assert_eq!(g.event_ids(&cal).len(), 1, "the server applied it");
    let retry = call(&mut g, post(&events_path(&cal), &event_body()));
    assert_eq!(retry.status(), 201);
    assert_eq!(g.event_ids(&cal).len(), 1, "the transactionId found it");

    g.script(Target::Route(Route::Calendars), [Fault::Cut(20)]);
    let cut = call(&mut g, get("/v1.0/me/calendars"));
    assert_eq!(
        (cut.status(), cut.err, cut.body.len()),
        (200, Some(NetKind::Lost), 20)
    );
    assert_eq!(
        g.requests().last().and_then(|s| s.failed),
        Some(NetKind::Lost)
    );
}

#[test]
fn an_oversized_page_is_valid_json_over_the_bound_and_pieces_are_bounded() {
    let mut g = graph();
    g.script(Target::Any, [Fault::Oversized]);
    let big = call(&mut g, get("/v1.0/me/calendars"));
    assert!(big.body.len() > K_CONN_BODY_MAX);
    assert!(serde_json::from_slice::<Value>(&big.body).is_ok());
    assert!(big.pieces.iter().all(|p| *p <= K_CONN_PIECE));
    g.set_piece(7);
    g.add_calendar("Calendar", true);
    let small = call(&mut g, get("/v1.0/me/calendars"));
    assert!(small.pieces.iter().all(|p| *p <= 7) && small.pieces.len() > 3);
}

#[test]
fn an_unknown_host_does_not_resolve_and_an_unknown_path_is_refused() {
    let mut g = graph();
    let other = call(
        &mut g,
        at(
            "graph.example.com",
            Verb::Get,
            "/v1.0/me/calendars",
            &[],
            "",
        )
        .with_auth(Auth::Bearer),
    );
    assert_eq!(other.err, Some(NetKind::Dns));
    assert_eq!(call(&mut g, get("/v1.0/me/messages")).status(), 400);
    assert_eq!(call(&mut g, get("/beta/me/calendars")).status(), 404);
    assert_eq!(g.requests().last().map(|s| s.route), Some(Route::Unknown));
}

#[test]
fn every_request_is_recorded_with_its_route_headers_and_body() {
    let mut g = graph();
    g.set_think_time(Millis::new(40));
    let cal = g.add_calendar("Calendar", true);
    let prefer = "IdType=\"ImmutableId\", odata.maxpagesize=50";
    call(
        &mut g,
        api(
            Verb::Get,
            &view_path(&cal),
            &[(HeaderName::Prefer, prefer)],
            "",
        ),
    );
    call(&mut g, post(&events_path(&cal), &event_body()));
    call(&mut g, signed_form());
    let seen = g.requests();
    assert_eq!(seen.len(), 3);
    assert_eq!(
        (seen[0].route, seen[1].route, seen[2].route),
        (Route::CalendarView, Route::Events, Route::Token)
    );
    assert_eq!(
        seen[0].prefer(),
        vec![
            "IdType=\"ImmutableId\"".to_owned(),
            "odata.maxpagesize=50".to_owned()
        ]
    );
    assert_eq!(
        seen[0].query_get("startDateTime").as_deref(),
        Some("2026-11-01T00:00:00Z")
    );
    assert_eq!(seen[1].json().expect("a body")["transactionId"], "key-1");
    assert_eq!(seen[1].header(HeaderName::ContentType), Some(JSON));
    assert_eq!((seen[1].auth, seen[2].auth), (Auth::Bearer, Auth::None));
    assert_eq!(
        seen[2].form_get("grant_type").as_deref(),
        Some("authorization_code")
    );
    assert_eq!(
        seen[2].form_get("redirect_uri").as_deref(),
        Some(REDIRECT),
        "the form is decoded"
    );
    assert_eq!(seen[0].status, Some(200));
    assert_eq!(seen[0].after, Millis::new(40));
    assert_eq!(g.of(Route::Events).len(), 1);
    assert_eq!(g.api_requests().len(), 2);
    g.forget_requests();
    assert!(g.requests().is_empty());
}

fn signed_form() -> Request {
    token(&redeem_form("x", VERIFIER, REDIRECT))
}

#[test]
fn a_script_can_delay_one_answer() {
    let mut g = graph();
    g.script(Target::Any, [Fault::Ok.after(Millis::new(900))]);
    call(&mut g, get("/v1.0/me/calendars"));
    assert_eq!(g.last_after(), Millis::new(900));
    call(&mut g, get("/v1.0/me/calendars"));
    assert_eq!(g.last_after(), Millis::ZERO);
}

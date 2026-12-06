// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the fake Google: the token and revoke endpoints (code, PKCE, secret, refresh, rotation, revocation, scopes), calendars
//! and events (window, `updatedMin`, `showDeleted`, `singleEvents`, zones, pages, sync tokens, `fields`, own ids and `409`,
//! `PATCH`, `DELETE`), Tasks (lists, `updatedMin`, deleted and hidden tasks, creates without a key, the date-only `due`), every fault
//! and the record.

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
const REDIRECT: &str = "https://micronota.io/connect/";
const CLIENT: &str = "client-1.apps.googleusercontent.com";
const S_EVENTS: &str = "https://www.googleapis.com/auth/calendar.events";
const S_LIST_RO: &str = "https://www.googleapis.com/auth/calendar.calendarlist.readonly";
const S_TASKS: &str = "https://www.googleapis.com/auth/tasks";
const SCOPE_CAL: &str = "openid email https://www.googleapis.com/auth/calendar.events https://www.googleapis.com/auth/calendar.calendarlist.readonly";
const SCOPE_ALL: &str = "openid email https://www.googleapis.com/auth/calendar.events https://www.googleapis.com/auth/calendar.calendarlist.readonly https://www.googleapis.com/auth/tasks";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
const CAL: &str = "ada@example.com";
const EVENTS: &str = "/calendar/v3/calendars/ada%40example.com/events";

fn google() -> FakeGoogle {
    FakeGoogle::new(
        Host::new(TOKEN_HOST, 443).expect("a host name"),
        Host::new(API_HOST, 443).expect("a host name"),
        Host::new(TASKS_HOST, 443).expect("a host name"),
    )
}

fn with_calendar() -> FakeGoogle {
    let mut g = google();
    g.add_calendar(CAL, CAL, Role::Owner);
    g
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
    at(API_HOST, verb, path, &all, body).with_auth(Auth::Bearer)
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

fn delete(path: &str) -> Request {
    api(Verb::Delete, path, &[], "")
}

fn token_req(path: &str, form: &str) -> Request {
    at(
        TOKEN_HOST,
        Verb::Post,
        path,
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

    fn items(&self) -> Vec<Value> {
        self.json()["items"].as_array().cloned().unwrap_or_default()
    }

    fn ids(&self) -> Vec<String> {
        self.items()
            .iter()
            .map(|v| v["id"].as_str().unwrap_or("").to_owned())
            .collect()
    }

    fn titles(&self) -> Vec<String> {
        self.items()
            .iter()
            .map(|v| {
                v["summary"]
                    .as_str()
                    .or_else(|| v["title"].as_str())
                    .unwrap_or("")
                    .to_owned()
            })
            .collect()
    }

    fn next(&self) -> Option<String> {
        self.json()["nextPageToken"].as_str().map(str::to_owned)
    }

    fn sync(&self) -> Option<String> {
        self.json()["nextSyncToken"].as_str().map(str::to_owned)
    }

    fn reason(&self) -> String {
        self.at("/error/errors/0/reason")
            .as_str()
            .unwrap_or("")
            .to_owned()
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

fn call(g: &mut FakeGoogle, req: Request) -> Got {
    let mut got = Got::default();
    got.err = g.send(&req, &mut got).err();
    got
}

fn day(d: i64, h: i64) -> i64 {
    secs(2026, 11, d, h, 0, 0)
}

/// A timed event of one hour on the day `d`, in UTC, at `h` o'clock.
fn hour(summary: &str, d: i64, h: i64) -> Event {
    Event::new(summary, day(d, h), day(d, h + 1))
}

fn rfc(d: i64, h: i64) -> String {
    format!("2026-11-{d:02}T{h:02}:00:00Z")
}

fn window(d1: i64, d2: i64) -> String {
    format!(
        "{EVENTS}?singleEvents=true&timeMin={}&timeMax={}",
        rfc(d1, 0),
        rfc(d2, 0)
    )
}

fn insert(g: &mut FakeGoogle, id: &str, summary: &str, d: i64, h: i64) -> Got {
    let body = json!({
        "id": id,
        "summary": summary,
        "start": {"dateTime": rfc(d, h), "timeZone": "UTC"},
        "end": {"dateTime": rfc(d, h + 1), "timeZone": "UTC"},
    });
    call(g, post(EVENTS, &body))
}

// ---- the token endpoint

fn redeem_form(code: &str, verifier: &str, redirect: &str) -> String {
    format!(
        "client_id={CLIENT}&grant_type=authorization_code&code={code}&redirect_uri={}&code_verifier={verifier}",
        redirect.replace(':', "%3A").replace('/', "%2F")
    )
}

fn signed_in(g: &mut FakeGoogle) -> Got {
    signed_in_for(g, SCOPE_ALL)
}

fn signed_in_for(g: &mut FakeGoogle, scope: &str) -> Got {
    let code = g.authorize(REDIRECT, scope, CHALLENGE);
    call(
        g,
        token_req("/token", &redeem_form(&code, VERIFIER, REDIRECT)),
    )
}

fn refresh_form(refresh: &str) -> String {
    format!("client_id={CLIENT}&grant_type=refresh_token&refresh_token={refresh}")
}

fn refreshed(g: &mut FakeGoogle, refresh: &str) -> Got {
    call(g, token_req("/token", &refresh_form(refresh)))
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
fn the_pkce_challenge_is_rfc_7636s() {
    assert_eq!(b64url(&sha256(VERIFIER.as_bytes())), CHALLENGE);
}

#[test]
fn a_code_with_its_verifier_gives_the_tokens_and_the_label() {
    let mut g = google();
    let got = signed_in(&mut g);
    assert_eq!(got.status(), 200, "{}", got.text());
    let body = got.json();
    assert_eq!(body["token_type"], "Bearer");
    assert_eq!(body["expires_in"], 3599);
    assert_eq!(body["scope"], SCOPE_ALL);
    assert!(body["access_token"]
        .as_str()
        .is_some_and(|t| t.len() >= 220));
    assert!(body["refresh_token"]
        .as_str()
        .is_some_and(|t| t.len() >= 103));
    let claims = unb64(
        body["id_token"]
            .as_str()
            .expect("an id_token")
            .split('.')
            .nth(1)
            .expect("claims"),
    );
    assert_eq!(claims["email"], "ada@example.com");
    assert_eq!(claims["iss"], "https://accounts.google.com");
    assert_eq!(g.redeemed(), 1);
    assert_eq!(g.refresh_token(), body["refresh_token"].as_str());
    assert_eq!(g.access_token(), body["access_token"].as_str());
}

#[test]
fn the_id_token_and_the_refresh_token_follow_the_scope_and_the_access_type() {
    let mut g = google();
    let code = g.authorize(REDIRECT, "https://www.googleapis.com/auth/tasks", "");
    let got = call(
        &mut g,
        token_req(
            "/token",
            &redeem_form(&code, "", REDIRECT).replace("&code_verifier=", ""),
        ),
    );
    assert_eq!(got.status(), 200, "{}", got.text());
    assert_eq!(got.at("/id_token"), Value::Null, "no openid, no id_token");
    assert!(got.at("/refresh_token").is_string());

    let code = g.authorize_with(REDIRECT, "openid", CHALLENGE, false);
    let got = call(
        &mut g,
        token_req("/token", &redeem_form(&code, VERIFIER, REDIRECT)),
    );
    assert_eq!(got.status(), 200);
    assert_eq!(got.at("/refresh_token"), Value::Null, "online access");
    let claims = unb64(
        got.at("/id_token")
            .as_str()
            .expect("an id_token")
            .split('.')
            .nth(1)
            .expect("claims"),
    );
    assert_eq!(claims["email"], Value::Null, "no email scope, no email");
}

#[test]
fn a_code_is_used_once_and_must_match_its_redirect_and_verifier() {
    let mut g = google();
    let code = g.authorize(REDIRECT, SCOPE_CAL, CHALLENGE);
    let wrong = call(
        &mut g,
        token_req(
            "/token",
            &redeem_form(&code, "not-the-verifier-not-the-verifier-not-the", REDIRECT),
        ),
    );
    assert_eq!(
        (wrong.status(), wrong.at("/error")),
        (400, json!("invalid_grant"))
    );
    assert_eq!(
        wrong.at("/error_description"),
        json!("Invalid code verifier.")
    );

    let code = g.authorize(REDIRECT, SCOPE_CAL, CHALLENGE);
    let missing = call(
        &mut g,
        token_req(
            "/token",
            &redeem_form(&code, "", REDIRECT).replace("&code_verifier=", ""),
        ),
    );
    assert_eq!(
        missing.at("/error_description"),
        json!("Missing code verifier.")
    );

    let code = g.authorize(REDIRECT, SCOPE_CAL, CHALLENGE);
    let other = call(
        &mut g,
        token_req(
            "/token",
            &redeem_form(&code, VERIFIER, "https://evil.example/connect/"),
        ),
    );
    assert_eq!(other.at("/error"), json!("redirect_uri_mismatch"));

    let code = g.authorize(REDIRECT, SCOPE_CAL, CHALLENGE);
    let form = redeem_form(&code, VERIFIER, REDIRECT);
    assert_eq!(call(&mut g, token_req("/token", &form)).status(), 200);
    let again = call(&mut g, token_req("/token", &form));
    assert_eq!(
        (again.status(), again.at("/error_description")),
        (400, json!("Bad Request")),
        "a code is used once"
    );
    let unknown = call(
        &mut g,
        token_req("/token", &redeem_form("nope", VERIFIER, REDIRECT)),
    );
    assert_eq!(unknown.at("/error"), json!("invalid_grant"));
    assert_eq!(g.redeemed(), 1);
}

#[test]
fn the_client_and_its_secret_are_checked_as_registered() {
    let mut g = google();
    let code = g.authorize(REDIRECT, SCOPE_CAL, CHALLENGE);
    let form = redeem_form(&code, VERIFIER, REDIRECT);
    let stranger = call(
        &mut g,
        token_req("/token", &form.replace(CLIENT, "someone-else")),
    );
    assert_eq!(
        (stranger.status(), stranger.at("/error")),
        (401, json!("invalid_client"))
    );

    g.set_client(CLIENT, Some("s3cret"));
    let missing = call(&mut g, token_req("/token", &form));
    assert_eq!(
        (missing.status(), missing.at("/error")),
        (400, json!("invalid_request"))
    );
    assert_eq!(
        missing.at("/error_description"),
        json!("client_secret is missing.")
    );
    let wrong = call(
        &mut g,
        token_req("/token", &format!("{form}&client_secret=nope")),
    );
    assert_eq!(
        (wrong.status(), wrong.at("/error")),
        (401, json!("invalid_client"))
    );
    let right = call(
        &mut g,
        token_req("/token", &format!("{form}&client_secret=s3cret")),
    );
    assert_eq!(right.status(), 200, "{}", right.text());
    assert_eq!(g.redeemed(), 1, "only the right request counted");

    g.set_client(CLIENT, None);
    let code = g.authorize(REDIRECT, SCOPE_CAL, CHALLENGE);
    let form = format!(
        "{}&client_secret=sent-anyway",
        redeem_form(&code, VERIFIER, REDIRECT)
    );
    assert_eq!(call(&mut g, token_req("/token", &form)).status(), 200);
    let last = g
        .token_requests()
        .last()
        .map(|s| s.form_get("client_secret"));
    assert_eq!(
        last,
        Some(Some("sent-anyway".to_owned())),
        "the record shows it"
    );
}

#[test]
fn a_token_request_needs_a_form_and_a_known_grant() {
    let mut g = google();
    let json = at(
        TOKEN_HOST,
        Verb::Post,
        "/token",
        &[(HeaderName::ContentType, JSON)],
        "{}",
    );
    assert_eq!(call(&mut g, json).at("/error"), json!("invalid_request"));
    let kind = call(
        &mut g,
        token_req("/token", &format!("client_id={CLIENT}&grant_type=password")),
    );
    assert_eq!(kind.at("/error"), json!("unsupported_grant_type"));
    let none = call(&mut g, token_req("/token", &format!("client_id={CLIENT}")));
    assert_eq!(none.at("/error"), json!("invalid_request"));
    let code = call(
        &mut g,
        token_req(
            "/token",
            &format!("client_id={CLIENT}&grant_type=authorization_code"),
        ),
    );
    assert_eq!(code.at("/error"), json!("invalid_request"));
    let refresh = call(
        &mut g,
        token_req(
            "/token",
            &format!("client_id={CLIENT}&grant_type=refresh_token"),
        ),
    );
    assert_eq!(refresh.at("/error"), json!("invalid_request"));
    let get = at(TOKEN_HOST, Verb::Get, "/token", &[], "");
    assert_eq!(call(&mut g, get).status(), 405);
    let page = call(&mut g, token_req("/other", ""));
    assert_eq!(page.status(), 404);
    assert!(page.text().starts_with("<!DOCTYPE html>"));
}

#[test]
fn a_refresh_gives_an_access_token_and_no_new_refresh_token() {
    let mut g = google();
    let first = signed_in(&mut g).json();
    let old = first["refresh_token"].as_str().expect("refresh").to_owned();
    let got = refreshed(&mut g, &old);
    assert_eq!(got.status(), 200, "{}", got.text());
    assert_eq!(got.at("/refresh_token"), Value::Null);
    assert_eq!(got.at("/scope"), json!(SCOPE_ALL));
    assert!(got.at("/id_token").is_string());
    assert_ne!(got.at("/access_token"), first["access_token"]);
    assert_eq!(
        refreshed(&mut g, &old).status(),
        200,
        "the same token again"
    );
    assert_eq!((g.refreshed(), g.live_refresh_tokens()), (2, 1));
}

#[test]
fn a_strict_rotation_replaces_the_token_and_the_old_one_dies() {
    let mut g = google();
    g.set_rotation(Rotation::Strict);
    let first = signed_in(&mut g).json();
    let old = first["refresh_token"].as_str().expect("refresh").to_owned();
    let got = refreshed(&mut g, &old);
    let new = got
        .at("/refresh_token")
        .as_str()
        .expect("a new one")
        .to_owned();
    assert_ne!(new, old);
    assert_eq!(g.refresh_token(), Some(new.as_str()));
    let dead = refreshed(&mut g, &old);
    assert_eq!(
        (dead.status(), dead.at("/error_description")),
        (400, json!("Token has been expired or revoked."))
    );
    assert_eq!(refreshed(&mut g, &new).status(), 200);
    assert_eq!(g.live_refresh_tokens(), 1, "each refresh swaps the token");
}

#[test]
fn a_lenient_rotation_keeps_the_old_token_working() {
    let mut g = google();
    g.set_rotation(Rotation::Lenient);
    let first = signed_in(&mut g).json();
    let old = first["refresh_token"].as_str().expect("refresh").to_owned();
    let new = refreshed(&mut g, &old)
        .at("/refresh_token")
        .as_str()
        .expect("a new one")
        .to_owned();
    assert_ne!(new, old);
    assert_eq!(refreshed(&mut g, &old).status(), 200);
    assert_eq!(refreshed(&mut g, &new).status(), 200);
}

#[test]
fn a_token_that_was_never_given_is_bad_request() {
    let mut g = google();
    let got = refreshed(&mut g, "1//0gnever");
    assert_eq!(
        (got.status(), got.at("/error"), got.at("/error_description")),
        (400, json!("invalid_grant"), json!("Bad Request"))
    );
}

#[test]
fn the_user_revoking_the_grant_stops_the_refresh_and_the_api() {
    let mut g = with_calendar();
    let first = signed_in(&mut g).json();
    let refresh = first["refresh_token"].as_str().expect("refresh").to_owned();
    assert_eq!(call(&mut g, get(EVENTS)).status(), 200);
    g.revoke_grants();
    let got = refreshed(&mut g, &refresh);
    assert_eq!(
        (got.status(), got.at("/error"), got.at("/error_description")),
        (
            400,
            json!("invalid_grant"),
            json!("Token has been expired or revoked.")
        )
    );
    assert_eq!(call(&mut g, get(EVENTS)).status(), 401);
    g.restore_grants();
    assert_eq!(refreshed(&mut g, &refresh).status(), 200);
    assert_eq!(call(&mut g, get(EVENTS)).status(), 200);
}

fn revoke(g: &mut FakeGoogle, token: &str) -> Got {
    call(g, token_req("/revoke", &format!("token={token}")))
}

#[test]
fn revoking_the_refresh_token_ends_the_grant() {
    let mut g = with_calendar();
    let first = signed_in(&mut g).json();
    let refresh = first["refresh_token"].as_str().expect("refresh").to_owned();
    let got = revoke(&mut g, &refresh);
    assert_eq!((got.status(), got.text().as_str()), (200, ""));
    assert_eq!(g.revocations(), 1);
    let after = refreshed(&mut g, &refresh);
    assert_eq!(
        after.at("/error_description"),
        json!("Token has been expired or revoked.")
    );
    assert_eq!(
        call(&mut g, get(EVENTS)).status(),
        401,
        "the access token stopped too"
    );
    let twice = revoke(&mut g, &refresh);
    assert_eq!(
        (
            twice.status(),
            twice.at("/error"),
            twice.at("/error_description")
        ),
        (
            400,
            json!("invalid_token"),
            json!("Token expired or revoked")
        )
    );
    assert_eq!(g.revocations(), 1);
    assert_eq!(g.live_refresh_tokens(), 0);
}

#[test]
fn revoking_the_access_token_ends_the_grant_too_and_odd_requests_are_refused() {
    let mut g = google();
    let first = signed_in(&mut g).json();
    let access = first["access_token"].as_str().expect("access").to_owned();
    let refresh = first["refresh_token"].as_str().expect("refresh").to_owned();
    let unknown = revoke(&mut g, "not-a-token");
    assert_eq!(
        (unknown.status(), unknown.at("/error")),
        (400, json!("invalid_token"))
    );
    let none = call(&mut g, token_req("/revoke", ""));
    assert_eq!(none.at("/error"), json!("invalid_request"));
    let json = at(
        TOKEN_HOST,
        Verb::Post,
        "/revoke",
        &[(HeaderName::ContentType, JSON)],
        "{\"token\":\"x\"}",
    );
    assert_eq!(call(&mut g, json).status(), 400);
    assert_eq!(g.revocations(), 0);
    assert_eq!(revoke(&mut g, &access).status(), 200);
    assert_eq!(refreshed(&mut g, &refresh).status(), 400);
}

#[test]
fn the_api_wants_a_live_access_token() {
    let mut g = with_calendar();
    let none = call(&mut g, at(API_HOST, Verb::Get, EVENTS, &[], ""));
    assert_eq!(none.status(), 401);
    assert_eq!(none.at("/error/status"), json!("UNAUTHENTICATED"));
    assert_eq!(none.reason(), "authError");
    assert_eq!(call(&mut g, get(EVENTS)).status(), 200);
    g.expire_access();
    assert_eq!(call(&mut g, get(EVENTS)).status(), 401);
    signed_in(&mut g);
    assert_eq!(call(&mut g, get(EVENTS)).status(), 200);
    g.set_access_requests(Some(2));
    signed_in(&mut g);
    let seen: Vec<u16> = (0..4).map(|_| call(&mut g, get(EVENTS)).status()).collect();
    assert_eq!(seen, [200, 200, 401, 401]);
}

#[test]
fn a_call_needs_a_scope_that_was_granted() {
    let mut g = with_calendar();
    g.add_list("My Tasks");
    signed_in_for(&mut g, &format!("openid {S_TASKS}"));
    let cal = call(&mut g, get(EVENTS));
    assert_eq!(
        (cal.status(), cal.reason()),
        (403, "insufficientPermissions".to_owned())
    );
    assert_eq!(cal.at("/error/status"), json!("PERMISSION_DENIED"));
    let listing = call(&mut g, get("/calendar/v3/users/me/calendarList"));
    assert_eq!(listing.status(), 403);
    assert_eq!(call(&mut g, get("/tasks/v1/users/@me/lists")).status(), 200);

    signed_in_for(&mut g, &format!("openid {S_EVENTS}"));
    assert_eq!(call(&mut g, get(EVENTS)).status(), 200);
    assert_eq!(
        call(&mut g, get("/calendar/v3/users/me/calendarList")).status(),
        403,
        "events do not make the calendar list readable"
    );
    assert_eq!(call(&mut g, get("/tasks/v1/users/@me/lists")).status(), 403);

    signed_in_for(&mut g, &format!("openid {S_LIST_RO}"));
    assert_eq!(
        call(&mut g, get("/calendar/v3/users/me/calendarList")).status(),
        200
    );
    assert_eq!(call(&mut g, get(EVENTS)).status(), 403);
}

#[test]
fn the_tokens_have_the_lengths_the_test_sets() {
    let mut g = google();
    g.set_token_lengths(2_000, 300);
    let body = signed_in(&mut g).json();
    assert_eq!(body["access_token"].as_str().map(str::len), Some(2_000));
    assert_eq!(body["refresh_token"].as_str().map(str::len), Some(300));
}

// ---- hosts

#[test]
fn the_hosts_serve_what_they_are_asked_to() {
    let mut g = with_calendar();
    g.add_list("My Tasks");
    let other = call(
        &mut g,
        at("example.com", Verb::Get, EVENTS, &[], "").with_auth(Auth::Bearer),
    );
    assert_eq!(other.err, Some(NetKind::Dns));
    let tasks_on_tasks = |g: &mut FakeGoogle, path: &str| {
        call(
            g,
            at(TASKS_HOST, Verb::Get, path, &[], "").with_auth(Auth::Bearer),
        )
    };
    assert_eq!(call(&mut g, get("/tasks/v1/users/@me/lists")).status(), 200);
    assert_eq!(
        tasks_on_tasks(&mut g, "/tasks/v1/users/@me/lists").status(),
        200
    );
    let wrong = tasks_on_tasks(&mut g, EVENTS);
    assert_eq!(wrong.status(), 404, "Calendar is not on the Tasks host");
    assert!(
        wrong.text().starts_with("<!DOCTYPE html>"),
        "an HTML page, not JSON"
    );

    g.set_tasks_on_api(false);
    let off = call(&mut g, get("/tasks/v1/users/@me/lists"));
    assert_eq!(off.status(), 404);
    assert!(off.text().starts_with("<!DOCTYPE html>"));
    assert_eq!(
        tasks_on_tasks(&mut g, "/tasks/v1/users/@me/lists").status(),
        200
    );
    g.set_tasks_on_api(true);
    g.set_tasks_on_tasks_host(false);
    assert_eq!(
        tasks_on_tasks(&mut g, "/tasks/v1/users/@me/lists").status(),
        404
    );
    assert_eq!(call(&mut g, get("/tasks/v1/users/@me/lists")).status(), 200);
    assert_eq!(call(&mut g, get("/nothing/here")).status(), 404);
}

// ---- calendarList

#[test]
fn the_calendar_list_has_roles_and_the_primary() {
    let mut g = google();
    g.add_calendar(CAL, CAL, Role::Owner);
    g.add_calendar("team@group.calendar.google.com", "Team", Role::Writer);
    g.add_calendar(
        "en.usa#holiday@group.v.calendar.google.com",
        "Holidays",
        Role::Reader,
    );
    g.set_calendar_zone(CAL, "Europe/Berlin");
    let got = call(&mut g, get("/calendar/v3/users/me/calendarList"));
    assert_eq!(got.status(), 200);
    assert_eq!(got.at("/kind"), json!("calendar#calendarList"));
    let roles: Vec<Value> = got
        .items()
        .iter()
        .map(|c| c["accessRole"].clone())
        .collect();
    assert_eq!(roles, [json!("owner"), json!("writer"), json!("reader")]);
    assert_eq!(got.at("/items/0/primary"), json!(true));
    assert_eq!(got.at("/items/1/primary"), Value::Null);
    assert_eq!(got.at("/items/0/timeZone"), json!("Europe/Berlin"));

    let writable = call(
        &mut g,
        get("/calendar/v3/users/me/calendarList?minAccessRole=writer"),
    );
    assert_eq!(writable.ids(), [CAL, "team@group.calendar.google.com"]);
    let bad = call(
        &mut g,
        get("/calendar/v3/users/me/calendarList?minAccessRole=boss"),
    );
    assert_eq!(bad.status(), 400);

    let one = call(
        &mut g,
        get("/calendar/v3/users/me/calendarList/en.usa%23holiday%40group.v.calendar.google.com"),
    );
    assert_eq!(one.at("/summary"), json!("Holidays"));
    let missing = call(
        &mut g,
        get("/calendar/v3/users/me/calendarList/nobody%40example.com"),
    );
    assert_eq!(
        (missing.status(), missing.reason()),
        (404, "notFound".to_owned())
    );
}

#[test]
fn hidden_and_removed_calendars_and_pages_of_the_list() {
    let mut g = with_calendar();
    g.add_calendar("a@group.calendar.google.com", "A", Role::Writer);
    g.add_calendar("b@group.calendar.google.com", "B", Role::Writer);
    g.hide_calendar("a@group.calendar.google.com", true);
    let list = |g: &mut FakeGoogle, q: &str| {
        call(g, get(&format!("/calendar/v3/users/me/calendarList{q}")))
    };
    assert_eq!(list(&mut g, "").ids(), [CAL, "b@group.calendar.google.com"]);
    assert_eq!(list(&mut g, "?showHidden=true").ids().len(), 3);
    g.remove_calendar("b@group.calendar.google.com");
    assert_eq!(list(&mut g, "").ids(), [CAL]);
    assert_eq!(
        list(&mut g, "?showDeleted=true&showHidden=true")
            .ids()
            .len(),
        3
    );
    let missing = call(
        &mut g,
        get("/calendar/v3/calendars/b%40group.calendar.google.com/events"),
    );
    assert_eq!(missing.status(), 404);

    g.add_calendar("c@group.calendar.google.com", "C", Role::Reader);
    let first = list(&mut g, "?maxResults=1");
    assert_eq!(first.ids(), [CAL]);
    let token = first.next().expect("a next page");
    let second = list(&mut g, &format!("?maxResults=1&pageToken={token}"));
    assert_eq!(second.ids(), ["c@group.calendar.google.com"]);
    assert_eq!(second.next(), None);
    assert_eq!(list(&mut g, "?maxResults=0").status(), 400);
    assert_eq!(list(&mut g, "?nope=1").status(), 400);
}

// ---- events: the window

#[test]
fn the_window_is_exclusive_at_both_ends_and_lists_what_overlaps() {
    let mut g = with_calendar();
    g.add_event(CAL, hour("ends at the start", 10, 8));
    g.add_event(CAL, hour("inside", 12, 9));
    g.add_event(CAL, Event::new("spans the start", day(10, 8), day(10, 10)));
    g.add_event(CAL, hour("starts at the end", 20, 0));
    g.add_event(CAL, hour("after", 25, 9));
    g.add_event(CAL, Event::new("spans the end", day(19, 23), day(20, 3)));
    let got = call(
        &mut g,
        get(&format!(
            "{EVENTS}?timeMin={}&timeMax={}&singleEvents=true",
            rfc(10, 9),
            rfc(20, 0)
        )),
    );
    assert_eq!(got.status(), 200, "{}", got.text());
    let mut found = got.titles();
    found.sort();
    assert_eq!(found, ["inside", "spans the end", "spans the start"]);
    assert_eq!(got.at("/kind"), json!("calendar#events"));
    assert_eq!(got.at("/accessRole"), json!("owner"));
}

#[test]
fn a_time_bound_needs_its_offset_and_a_range_that_is_not_empty() {
    let mut g = with_calendar();
    let bare = call(
        &mut g,
        get(&format!(
            "{EVENTS}?timeMin=2026-11-10T00:00:00&singleEvents=true"
        )),
    );
    assert_eq!((bare.status(), bare.reason()), (400, "invalid".to_owned()));
    let empty = call(
        &mut g,
        get(&format!(
            "{EVENTS}?timeMin={}&timeMax={}&singleEvents=true",
            rfc(10, 0),
            rfc(10, 0)
        )),
    );
    assert_eq!(
        (empty.status(), empty.reason()),
        (400, "timeRangeEmpty".to_owned())
    );
    let offset = call(
        &mut g,
        get(&format!(
            "{EVENTS}?timeMin=2026-11-10T00:00:00%2B01:00&singleEvents=true"
        )),
    );
    assert_eq!(offset.status(), 200, "{}", offset.text());
    let typo = call(&mut g, get(&format!("{EVENTS}?timeMn={}", rfc(10, 0))));
    assert_eq!(typo.status(), 400);
    assert!(typo
        .at("/error/message")
        .as_str()
        .is_some_and(|m| m.contains("timeMn")));
    let plus = call(&mut g, get(&format!("{EVENTS}?q=lunch")));
    assert_eq!(plus.status(), 400, "a parameter the fake does not model");
}

#[test]
fn all_day_events_are_dates_in_the_calendars_zone() {
    let mut g = with_calendar();
    g.set_calendar_zone(CAL, "America/New_York");
    let id = g.add_event(CAL, Event::all_day("Holiday", day(12, 0), 1));
    let got = call(&mut g, get(&window(12, 13)));
    assert_eq!(got.ids(), std::slice::from_ref(&id));
    assert_eq!(got.at("/items/0/start"), json!({"date": "2026-11-12"}));
    assert_eq!(got.at("/items/0/end"), json!({"date": "2026-11-13"}));
    // New York midnight is 05:00 UTC: a window that ends at 04:00 UTC on the 12th misses it, one that ends at 06:00 meets it.
    let early = call(
        &mut g,
        get(&format!(
            "{EVENTS}?singleEvents=true&timeMin={}&timeMax=2026-11-12T04:00:00Z",
            rfc(11, 0)
        )),
    );
    assert!(early.ids().is_empty(), "{}", early.text());
    let late = call(
        &mut g,
        get(&format!(
            "{EVENTS}?singleEvents=true&timeMin={}&timeMax=2026-11-12T06:00:00Z",
            rfc(11, 0)
        )),
    );
    assert_eq!(late.ids(), [id]);
}

#[test]
fn a_timed_event_is_written_in_the_zone_it_was_made_in_and_a_parameter_converts() {
    let mut g = with_calendar();
    g.add_event(CAL, hour("Berlin", 12, 9).with_zone("Europe/Berlin"));
    g.add_event(CAL, hour("UTC", 12, 12));
    let got = call(&mut g, get(&window(12, 13)));
    let by: std::collections::BTreeMap<String, Value> = got
        .items()
        .into_iter()
        .map(|e| {
            (
                e["summary"].as_str().unwrap_or("").to_owned(),
                e["start"].clone(),
            )
        })
        .collect();
    assert_eq!(
        by["Berlin"],
        json!({"dateTime": "2026-11-12T10:00:00+01:00", "timeZone": "Europe/Berlin"})
    );
    assert_eq!(
        by["UTC"],
        json!({"dateTime": "2026-11-12T12:00:00Z", "timeZone": "UTC"})
    );
    let converted = call(
        &mut g,
        get(&format!("{}&timeZone=America/New_York", window(12, 13))),
    );
    assert_eq!(
        converted.at("/items/0/start/dateTime"),
        json!("2026-11-12T04:00:00-05:00")
    );
    assert_eq!(
        converted.at("/items/0/start/timeZone"),
        json!("America/New_York")
    );
    let bad = call(
        &mut g,
        get(&format!("{}&timeZone=Mars/Base", window(12, 13))),
    );
    assert_eq!(bad.status(), 400);
}

// ---- events: what changed

#[test]
fn updated_min_keeps_what_changed_since_and_always_tells_the_cancelled() {
    let mut g = with_calendar();
    let old = g.add_event(CAL, hour("old", 12, 9));
    let doomed = g.add_event(CAL, hour("doomed", 12, 10));
    let gone_early = g.add_event(CAL, hour("gone early", 12, 11));
    g.remove_event(CAL, &gone_early);
    g.advance(3_600);
    let edited = g.add_event(CAL, hour("edited", 12, 12));
    g.edit_event(CAL, &old, |_| {});
    g.advance(3_600);
    g.remove_event(CAL, &doomed);
    let since = |g: &mut FakeGoogle, t: &str, extra: &str| {
        let got = call(g, get(&format!("{}&updatedMin={t}{extra}", window(12, 13))));
        assert_eq!(got.status(), 200, "{}", got.text());
        got
    };
    let all = since(&mut g, "2026-11-19T00:00:00Z", "");
    let mut ids = all.ids();
    ids.sort();
    let mut want = vec![
        old.clone(),
        doomed.clone(),
        gone_early.clone(),
        edited.clone(),
    ];
    want.sort();
    assert_eq!(
        ids, want,
        "everything changed since a day before, cancelled included"
    );

    let recent = since(&mut g, "2026-11-19T11:00:00Z", "");
    let mut ids = recent.ids();
    ids.sort();
    let mut want = vec![old, doomed.clone(), edited];
    want.sort();
    assert_eq!(
        ids, want,
        "an event the edit touched at 11:00 is inside: the bound is inclusive"
    );
    assert!(!ids.contains(&gone_early));
    let cancelled = recent
        .items()
        .into_iter()
        .find(|e| e["id"] == json!(doomed))
        .expect("the doomed event");
    assert_eq!(cancelled["status"], json!("cancelled"));
    assert_eq!(cancelled.get("summary"), None, "the short form");

    let late = since(&mut g, "2026-11-19T11:30:00Z", "&showDeleted=false");
    assert_eq!(
        late.ids(),
        [doomed],
        "only the cancelled one is newer: updatedMin overrides showDeleted=false"
    );
    let none = since(&mut g, "2026-11-19T13:00:00Z", "");
    assert!(none.ids().is_empty());
}

#[test]
fn show_deleted_decides_whether_a_list_without_updated_min_has_the_cancelled() {
    let mut g = with_calendar();
    let live = g.add_event(CAL, hour("live", 12, 9));
    let dead = g.add_event(CAL, hour("dead", 12, 10));
    g.remove_event(CAL, &dead);
    let plain = call(&mut g, get(&window(12, 13)));
    assert_eq!(plain.ids(), std::slice::from_ref(&live));
    let shown = call(&mut g, get(&format!("{}&showDeleted=true", window(12, 13))));
    assert_eq!(shown.ids().len(), 2);
    let tomb = shown
        .items()
        .into_iter()
        .find(|e| e["id"] == json!(dead))
        .expect("the tombstone");
    assert_eq!(tomb["status"], json!("cancelled"));
    assert!(tomb.get("start").is_none());
    let outside = call(&mut g, get(&format!("{}&showDeleted=true", window(14, 15))));
    assert!(
        outside.ids().is_empty(),
        "a cancelled event is matched by the times it had"
    );
    assert_eq!(
        call(&mut g, get(&format!("{EVENTS}?showDeleted=maybe"))).status(),
        400
    );
}

#[test]
fn a_series_is_listed_as_its_instances_and_only_with_single_events() {
    let mut g = with_calendar();
    let ids = g.add_series(CAL, &hour("Standup", 9, 9), 1, 5);
    assert_eq!(ids.len(), 5);
    assert!(ids[0].ends_with("_20261109T090000Z"), "{}", ids[0]);
    let master = ids[0].split('_').next().expect("a master id").to_owned();
    let flat = call(
        &mut g,
        get(&window(9, 30).replace("singleEvents=true", "singleEvents=false")),
    );
    assert_eq!(flat.status(), 400, "{}", flat.text());
    let omitted = call(&mut g, get(EVENTS));
    assert_eq!(omitted.status(), 400);
    let got = call(&mut g, get(&window(10, 12)));
    assert_eq!(got.status(), 200);
    assert_eq!(got.ids(), &ids[1..3]);
    assert_eq!(got.at("/items/0/recurringEventId"), json!(master));
    assert_eq!(
        got.at("/items/0/originalStartTime/dateTime"),
        json!("2026-11-10T09:00:00Z")
    );
    let alone = call(&mut g, get(&format!("{EVENTS}/{}", ids[2])));
    assert_eq!(alone.at("/id"), json!(ids[2]));
    assert_eq!(
        call(&mut g, get(&format!("{EVENTS}/{master}"))).status(),
        404
    );
}

#[test]
fn an_instance_is_changed_or_cancelled_by_its_own_id() {
    let mut g = with_calendar();
    let ids = g.add_series(CAL, &hour("Standup", 9, 9), 1, 4);
    let moved = call(
        &mut g,
        patch(
            &format!("{EVENTS}/{}", ids[1]),
            &json!({"summary": "Standup (moved)", "start": {"dateTime": rfc(10, 14), "timeZone": "UTC"}, "end": {"dateTime": rfc(10, 15), "timeZone": "UTC"}}),
        ),
    );
    assert_eq!(moved.status(), 200, "{}", moved.text());
    assert_eq!(moved.at("/id"), json!(ids[1]));
    assert_eq!(
        moved.at("/recurringEventId"),
        json!(ids[1].split('_').next().unwrap_or(""))
    );
    assert_eq!(
        moved.at("/originalStartTime/dateTime"),
        json!("2026-11-10T09:00:00Z"),
        "the original start stays"
    );
    assert_eq!(
        call(&mut g, delete(&format!("{EVENTS}/{}", ids[2]))).status(),
        204
    );
    let shown = call(&mut g, get(&format!("{}&showDeleted=true", window(9, 30))));
    assert_eq!(shown.items().len(), 4);
    let cancelled = shown
        .items()
        .into_iter()
        .find(|e| e["id"] == json!(ids[2]))
        .expect("the cancelled instance");
    assert_eq!(cancelled["status"], json!("cancelled"));
    assert!(cancelled["recurringEventId"].is_string());
    assert!(cancelled["originalStartTime"].is_object());
    assert!(g.is_cancelled(CAL, &ids[2]));
}

// ---- events: pages, order, sync tokens, partial answers

#[test]
fn pages_follow_the_token_and_the_last_one_has_the_sync_token() {
    let mut g = with_calendar();
    for h in 0..5 {
        g.add_event(CAL, hour(&format!("e{h}"), 12, h));
    }
    let first = call(&mut g, get(&format!("{EVENTS}?maxResults=2")));
    assert_eq!(first.titles(), ["e0", "e1"]);
    assert_eq!(first.sync(), None, "only the last page has it");
    let t1 = first.next().expect("a token");
    let second = call(
        &mut g,
        get(&format!("{EVENTS}?maxResults=2&pageToken={t1}")),
    );
    assert_eq!(second.titles(), ["e2", "e3"]);
    g.add_event(CAL, hour("e5", 12, 1));
    let t2 = second.next().expect("a token");
    let third = call(
        &mut g,
        get(&format!("{EVENTS}?maxResults=2&pageToken={t2}")),
    );
    assert_eq!(third.titles(), ["e4"]);
    assert_eq!(third.next(), None);
    assert!(third.sync().is_some());
    let foreign = call(
        &mut g,
        get(&format!(
            "{EVENTS}?maxResults=3&showDeleted=true&pageToken={t1}"
        )),
    );
    assert_eq!(foreign.status(), 400, "a token of another query");
    assert_eq!(
        call(&mut g, get(&format!("{EVENTS}?pageToken=garbage"))).status(),
        400
    );
    g.set_page(Some(1));
    let capped = call(&mut g, get(&format!("{EVENTS}?maxResults=100")));
    assert_eq!(capped.items().len(), 1);
    assert!(capped.next().is_some());
    assert_eq!(
        call(&mut g, get(&format!("{EVENTS}?maxResults=0"))).status(),
        400
    );
    assert_eq!(
        call(&mut g, get(&format!("{EVENTS}?maxResults=two"))).status(),
        400
    );
}

#[test]
fn empty_pages_with_a_token_are_part_of_the_protocol() {
    let mut g = with_calendar();
    g.add_event(CAL, hour("only", 12, 9));
    g.set_empty_pages(2);
    let mut got = call(&mut g, get(EVENTS));
    let mut empties = 0;
    let mut found = Vec::new();
    loop {
        if got.items().is_empty() {
            empties += 1;
        }
        found.extend(got.titles());
        let Some(token) = got.next() else { break };
        got = call(&mut g, get(&format!("{EVENTS}?pageToken={token}")));
    }
    assert_eq!((empties, found), (2, vec!["only".to_owned()]));
}

#[test]
fn events_come_in_start_order_or_by_update() {
    let mut g = with_calendar();
    let late = g.add_event(CAL, hour("late", 12, 15));
    g.advance(60);
    g.add_event(CAL, hour("early", 12, 8));
    g.advance(60);
    g.edit_event(CAL, &late, |_| {});
    let by_start = call(
        &mut g,
        get(&format!("{}&orderBy=startTime", window(12, 13))),
    );
    assert_eq!(by_start.titles(), ["early", "late"]);
    let by_update = call(&mut g, get(&format!("{EVENTS}?orderBy=updated")));
    assert_eq!(by_update.titles(), ["early", "late"]);
    let loose = call(&mut g, get(&format!("{EVENTS}?orderBy=startTime")));
    assert_eq!(loose.status(), 400, "startTime needs singleEvents=true");
    assert_eq!(
        call(&mut g, get(&format!("{EVENTS}?orderBy=size"))).status(),
        400
    );
}

#[test]
fn a_sync_token_lists_what_changed_and_expires() {
    let mut g = with_calendar();
    let a = g.add_event(CAL, hour("a", 12, 9));
    let b = g.add_event(CAL, hour("b", 12, 10));
    let first = call(&mut g, get(&format!("{EVENTS}?singleEvents=true")));
    let token = first.sync().expect("a sync token");
    g.edit_event(CAL, &a, |e| e.summary = "a2".to_owned());
    g.remove_event(CAL, &b);
    let c = g.add_event(CAL, hour("c", 13, 9));
    let changes = call(
        &mut g,
        get(&format!("{EVENTS}?singleEvents=true&syncToken={token}")),
    );
    assert_eq!(changes.status(), 200, "{}", changes.text());
    assert_eq!(changes.ids(), [a, b.clone(), c]);
    let tomb = &changes.items()[1];
    assert_eq!(
        tomb["status"],
        json!("cancelled"),
        "cancelled events come with a sync token"
    );
    let next = changes.sync().expect("a new token");
    let none = call(
        &mut g,
        get(&format!("{EVENTS}?singleEvents=true&syncToken={next}")),
    );
    assert!(none.ids().is_empty());

    let combined = call(
        &mut g,
        get(&format!(
            "{EVENTS}?singleEvents=true&syncToken={token}&updatedMin={}",
            rfc(1, 0)
        )),
    );
    assert_eq!(
        (combined.status(), combined.reason()),
        (400, "invalid".to_owned())
    );
    let windowed = call(&mut g, get(&format!("{}&syncToken={token}", window(1, 30))));
    assert_eq!(windowed.status(), 400);
    let windowed_first = call(&mut g, get(&window(1, 30)));
    assert_eq!(
        windowed_first.sync(),
        None,
        "a windowed list has no sync token"
    );

    g.expire_sync_tokens(CAL);
    let gone = call(
        &mut g,
        get(&format!("{EVENTS}?singleEvents=true&syncToken={token}")),
    );
    assert_eq!(
        (gone.status(), gone.reason()),
        (410, "fullSyncRequired".to_owned())
    );
    assert_eq!(
        call(&mut g, get(&format!("{EVENTS}?syncToken=junk"))).status(),
        400
    );
}

#[test]
fn an_updated_min_that_is_too_old_is_gone() {
    let mut g = with_calendar();
    g.add_event(CAL, hour("a", 12, 9));
    g.forget_before(day(18, 0));
    let old = call(&mut g, get(&format!("{EVENTS}?updatedMin={}", rfc(10, 0))));
    assert_eq!(
        (old.status(), old.reason()),
        (410, "updatedMinTooLongAgo".to_owned())
    );
    let fresh = call(&mut g, get(&format!("{EVENTS}?updatedMin={}", rfc(18, 0))));
    assert_eq!(fresh.status(), 200);
    assert_eq!(fresh.ids().len(), 1);
}

#[test]
fn fields_keeps_only_what_is_named() {
    let mut g = with_calendar();
    g.add_event(CAL, hour("a", 12, 9).with_description("notes"));
    g.add_event(CAL, hour("b", 12, 10));
    g.set_page(Some(1));
    let got = call(
        &mut g,
        get(&format!(
            "{EVENTS}?fields=items(id,summary,start/dateTime),nextPageToken"
        )),
    );
    assert_eq!(got.status(), 200, "{}", got.text());
    let item = &got.items()[0];
    let mut names: Vec<&String> = item.as_object().expect("an object").keys().collect();
    names.sort();
    assert_eq!(names, ["id", "start", "summary"]);
    assert_eq!(item["start"], json!({"dateTime": "2026-11-12T09:00:00Z"}));
    assert!(got.next().is_some());
    assert!(got.json().get("kind").is_none());

    let star = call(&mut g, get(&format!("{EVENTS}?fields=items/*")));
    assert!(star.items()[0].get("kind").is_some());
    assert_eq!(
        call(&mut g, get(&format!("{EVENTS}?fields=items(id"))).status(),
        400
    );
    assert_eq!(
        call(&mut g, get(&format!("{EVENTS}?fields="))).status(),
        400
    );

    g.set_select(Select::Ignore);
    let ignored = call(&mut g, get(&format!("{EVENTS}?fields=items(id)")));
    assert!(ignored.items()[0].get("summary").is_some());
    g.set_select(Select::Refuse);
    assert_eq!(
        call(&mut g, get(&format!("{EVENTS}?fields=items(id)"))).status(),
        400
    );
    assert_eq!(call(&mut g, get(EVENTS)).status(), 200);
}

#[test]
fn empty_texts_are_left_out_and_reminders_are_the_defaults_or_overrides() {
    let mut g = with_calendar();
    g.add_event(CAL, Event::new("", day(12, 9), day(12, 10)));
    g.add_event(
        CAL,
        hour("Pill", 12, 11)
            .with_reminder(30)
            .with_attendee("bob@example.com"),
    );
    let got = call(&mut g, get(&window(12, 13)));
    let untitled = &got.items()[0];
    for name in ["summary", "description", "location", "attendees"] {
        assert!(
            untitled.get(name).is_none(),
            "{name} is left out when empty"
        );
    }
    assert_eq!(untitled["reminders"], json!({"useDefault": true}));
    let pill = &got.items()[1];
    assert_eq!(
        pill["reminders"],
        json!({"useDefault": false, "overrides": [{"method": "popup", "minutes": 30}]})
    );
    assert_eq!(pill["attendees"][0]["email"], json!("bob@example.com"));
    assert_eq!(pill["eventType"], json!("default"));
}

// ---- events: insert, patch, delete

#[test]
fn an_insert_with_our_own_id_makes_the_event_and_answers_it() {
    let mut g = with_calendar();
    let body = json!({
        "id": "n0000002a0e00000001",
        "summary": "Dentist",
        "description": "Bring the card",
        "location": "Main St 1",
        "start": {"dateTime": "2026-11-20T09:00:00+01:00", "timeZone": "Europe/Berlin"},
        "end": {"dateTime": "2026-11-20T10:00:00+01:00", "timeZone": "Europe/Berlin"},
        "reminders": {"useDefault": false, "overrides": [{"method": "popup", "minutes": 15}]},
    });
    let got = call(&mut g, post(EVENTS, &body));
    assert_eq!(got.status(), 200, "{}", got.text());
    assert_eq!(got.at("/id"), json!("n0000002a0e00000001"));
    assert_eq!(got.at("/status"), json!("confirmed"));
    assert_eq!(
        got.at("/start/dateTime"),
        json!("2026-11-20T09:00:00+01:00")
    );
    assert_eq!(got.at("/created"), json!("2026-11-19T10:00:00.000Z"));
    assert!(got.head.as_ref().and_then(|h| h.etag.clone()).is_some());
    let stored = g.event(CAL, "n0000002a0e00000001").expect("stored");
    assert_eq!(stored.start, day(20, 8));
    assert_eq!(
        (stored.summary.as_str(), stored.location.as_str()),
        ("Dentist", "Main St 1")
    );
    assert_eq!(stored.reminders, [("popup".to_owned(), 15)]);
    assert!(!stored.default_reminders);
    let read = call(&mut g, get(&format!("{EVENTS}/n0000002a0e00000001")));
    assert_eq!(read.at("/summary"), json!("Dentist"));
}

#[test]
fn an_insert_without_an_id_gets_one_and_a_bad_id_is_refused() {
    let mut g = with_calendar();
    let body =
        json!({"summary": "x", "start": {"date": "2026-11-20"}, "end": {"date": "2026-11-21"}});
    let got = call(&mut g, post(EVENTS, &body));
    assert_eq!(got.status(), 200, "{}", got.text());
    assert!(got.at("/id").as_str().is_some_and(|id| id.len() >= 20));
    assert_eq!(got.at("/start"), json!({"date": "2026-11-20"}));
    for bad in [
        "abc",
        "UPPERCASE00",
        "has-dash-id",
        "wxyz1234",
        &"a".repeat(1_025),
    ] {
        let mut with = body.clone();
        with["id"] = json!(bad);
        let refused = call(&mut g, post(EVENTS, &with));
        assert_eq!(
            (refused.status(), refused.reason()),
            (400, "invalid".to_owned()),
            "{bad}"
        );
    }
    let mut longest = body.clone();
    longest["id"] = json!("a".repeat(1_024));
    assert_eq!(call(&mut g, post(EVENTS, &longest)).status(), 200);
    let mut shortest = body;
    shortest["id"] = json!("abcde");
    assert_eq!(call(&mut g, post(EVENTS, &shortest)).status(), 200);
}

#[test]
fn an_id_that_exists_is_a_conflict_a_cancelled_one_too() {
    let mut g = with_calendar();
    assert_eq!(insert(&mut g, "n00000001e", "first", 20, 9).status(), 200);
    let again = insert(&mut g, "n00000001e", "again", 20, 11);
    assert_eq!(
        (again.status(), again.reason()),
        (409, "duplicate".to_owned())
    );
    assert_eq!(
        again.at("/error/message"),
        json!("The requested identifier already exists.")
    );
    assert_eq!(
        g.event(CAL, "n00000001e").map(|e| e.summary.as_str()),
        Some("first")
    );
    assert_eq!(
        call(&mut g, delete(&format!("{EVENTS}/n00000001e"))).status(),
        204
    );
    let reused = insert(&mut g, "n00000001e", "after the delete", 20, 12);
    assert_eq!(
        reused.status(),
        409,
        "the id of a deleted event stays taken"
    );
    g.purge_cancelled(CAL);
    assert_eq!(
        insert(&mut g, "n00000001e", "after the purge", 20, 12).status(),
        200
    );
    g.add_calendar("other@group.calendar.google.com", "Other", Role::Owner);
    let elsewhere = call(
        &mut g,
        post(
            "/calendar/v3/calendars/other%40group.calendar.google.com/events",
            &json!({"id": "n00000001e", "start": {"date": "2026-11-20"}, "end": {"date": "2026-11-21"}}),
        ),
    );
    assert_eq!(elsewhere.status(), 200, "ids are per calendar");
}

#[test]
fn an_insert_is_checked_like_googles() {
    let mut g = with_calendar();
    let start = json!({"dateTime": rfc(20, 9), "timeZone": "UTC"});
    let end = json!({"dateTime": rfc(20, 10), "timeZone": "UTC"});
    let refused = |g: &mut FakeGoogle, body: Value, status: u16, reason: &str| {
        let got = call(g, post(EVENTS, &body));
        assert_eq!(
            (got.status(), got.reason()),
            (status, reason.to_owned()),
            "{}",
            got.text()
        );
    };
    refused(&mut g, json!({"start": start}), 400, "required");
    refused(&mut g, json!({"end": end}), 400, "required");
    refused(
        &mut g,
        json!({"start": {"dateTime": "2026-11-20T09:00:00"}, "end": end}),
        400,
        "required",
    );
    refused(
        &mut g,
        json!({"start": end, "end": start}),
        400,
        "timeRangeEmpty",
    );
    refused(
        &mut g,
        json!({"start": {"date": "2026-11-20"}, "end": {"date": "2026-11-20"}}),
        400,
        "timeRangeEmpty",
    );
    refused(
        &mut g,
        json!({"start": {"date": "2026-11-20"}, "end": end}),
        400,
        "invalid",
    );
    refused(
        &mut g,
        json!({"start": {"date": "2026-11-20", "dateTime": rfc(20, 9)}, "end": end}),
        400,
        "invalid",
    );
    refused(
        &mut g,
        json!({"start": {"dateTime": rfc(20, 9), "timeZone": "Mars/Base"}, "end": end}),
        400,
        "invalid",
    );
    refused(
        &mut g,
        json!({"start": start, "end": end, "colour": "red"}),
        400,
        "invalid",
    );
    refused(
        &mut g,
        json!({"start": start, "end": end, "recurrence": ["RRULE:FREQ=DAILY"]}),
        400,
        "invalid",
    );
    refused(
        &mut g,
        json!({"start": start, "end": end, "reminders": {"useDefault": true, "overrides": [{"method": "popup", "minutes": 5}]}}),
        400,
        "cannotUseDefaultRemindersAndSpecifyOverride",
    );
    refused(
        &mut g,
        json!({"start": start, "end": end, "reminders": {"useDefault": false, "overrides": [{"method": "sms", "minutes": 5}]}}),
        400,
        "invalid",
    );
    refused(
        &mut g,
        json!({"start": start, "end": end, "summary": 5}),
        400,
        "invalid",
    );
    let zero = call(&mut g, post(EVENTS, &json!({"start": start, "end": start})));
    assert_eq!(zero.status(), 200, "a timed event may have no length");
    assert!(g.event_ids(CAL).len() == 1);
}

#[test]
fn a_request_body_must_be_json_of_a_fit_size() {
    let mut g = with_calendar();
    let body = json!({"start": {"date": "2026-11-20"}, "end": {"date": "2026-11-21"}}).to_string();
    let bare = call(
        &mut g,
        at(
            API_HOST,
            Verb::Post,
            EVENTS,
            &[(HeaderName::ContentType, "text/plain")],
            &body,
        )
        .with_auth(Auth::Bearer),
    );
    assert_eq!(
        (bare.status(), bare.reason()),
        (415, "unsupportedMediaType".to_owned())
    );
    let no_type = at(API_HOST, Verb::Post, EVENTS, &[], &body).with_auth(Auth::Bearer);
    assert_eq!(call(&mut g, no_type).status(), 415);
    let junk = call(&mut g, api(Verb::Post, EVENTS, &[], "{not json"));
    assert_eq!(junk.status(), 400);
    g.set_item_max(40);
    let big = call(&mut g, api(Verb::Post, EVENTS, &[], &body));
    assert_eq!(big.status(), 413);
    assert!(g.event_ids(CAL).is_empty());
}

#[test]
fn a_patch_changes_what_it_names_and_leaves_the_rest() {
    let mut g = with_calendar();
    let id = g.add_event(
        CAL,
        hour("Dentist", 20, 9)
            .with_description("Bring the card")
            .with_location("Main St 1")
            .with_reminder(15)
            .with_attendee("bob@example.com"),
    );
    g.advance(60);
    let before = g.etag(CAL, &id).expect("an etag");
    let got = call(
        &mut g,
        patch(
            &format!("{EVENTS}/{id}"),
            &json!({"summary": "Dentist (new)", "location": null}),
        ),
    );
    assert_eq!(got.status(), 200, "{}", got.text());
    assert_eq!(got.at("/summary"), json!("Dentist (new)"));
    assert!(got.at("/location").is_null(), "null clears");
    assert_eq!(got.at("/description"), json!("Bring the card"));
    assert_eq!(got.at("/attendees/0/email"), json!("bob@example.com"));
    assert_eq!(got.at("/reminders/overrides/0/minutes"), json!(15));
    assert_eq!(got.at("/updated"), json!("2026-11-19T10:01:00.000Z"));
    assert_ne!(g.etag(CAL, &id).expect("an etag"), before);
    assert_eq!(
        got.head.as_ref().and_then(|h| h.etag.clone()),
        g.etag(CAL, &id)
    );
    let times = call(
        &mut g,
        patch(
            &format!("{EVENTS}/{id}"),
            &json!({"start": {"dateTime": rfc(20, 14), "timeZone": "UTC"}, "end": {"dateTime": rfc(20, 15), "timeZone": "UTC"}}),
        ),
    );
    assert_eq!(times.at("/start/dateTime"), json!("2026-11-20T14:00:00Z"));
    let backwards = call(
        &mut g,
        patch(
            &format!("{EVENTS}/{id}"),
            &json!({"end": {"dateTime": rfc(20, 8), "timeZone": "UTC"}}),
        ),
    );
    assert_eq!(
        (backwards.status(), backwards.reason()),
        (400, "timeRangeEmpty".to_owned())
    );
    let other_id = call(
        &mut g,
        patch(&format!("{EVENTS}/{id}"), &json!({"id": "something"})),
    );
    assert_eq!(other_id.status(), 400);
    let whole_day = call(
        &mut g,
        patch(
            &format!("{EVENTS}/{id}"),
            &json!({"start": {"date": "2026-11-20"}}),
        ),
    );
    assert_eq!(whole_day.status(), 400, "a date start with a timed end");
    let both = call(
        &mut g,
        patch(
            &format!("{EVENTS}/{id}"),
            &json!({"start": {"date": "2026-11-20"}, "end": {"date": "2026-11-21"}}),
        ),
    );
    assert_eq!(both.at("/start"), json!({"date": "2026-11-20"}));
}

#[test]
fn an_etag_that_is_not_current_is_a_precondition_failure() {
    let mut g = with_calendar();
    let id = g.add_event(CAL, hour("a", 20, 9));
    let stale = g.etag(CAL, &id).expect("an etag");
    g.edit_event(CAL, &id, |e| e.summary = "changed by someone".to_owned());
    let path = format!("{EVENTS}/{id}");
    let hdr = |tag: &str| {
        api(
            Verb::Patch,
            &path,
            &[(HeaderName::IfMatch, tag)],
            "{\"summary\":\"mine\"}",
        )
    };
    let failed = call(&mut g, hdr(&stale));
    assert_eq!(
        (failed.status(), failed.reason()),
        (412, "conditionNotMet".to_owned())
    );
    assert_eq!(
        g.event(CAL, &id).map(|e| e.summary.as_str()),
        Some("changed by someone")
    );
    let current = g.etag(CAL, &id).expect("an etag");
    assert_eq!(call(&mut g, hdr(&current)).status(), 200);
    let gone = api(Verb::Delete, &path, &[(HeaderName::IfMatch, &stale)], "");
    assert_eq!(call(&mut g, gone).status(), 412);
    assert!(g.event(CAL, &id).is_some());
}

#[test]
fn a_delete_leaves_a_tombstone_and_a_second_one_is_gone() {
    let mut g = with_calendar();
    let id = g.add_event(CAL, hour("a", 20, 9));
    let path = format!("{EVENTS}/{id}");
    let got = call(&mut g, delete(&path));
    assert_eq!((got.status(), got.text().as_str()), (204, ""));
    assert!(g.event(CAL, &id).is_none() && g.is_cancelled(CAL, &id));
    let again = call(&mut g, delete(&path));
    assert_eq!(
        (again.status(), again.reason()),
        (410, "deleted".to_owned())
    );
    let touch = call(&mut g, patch(&path, &json!({"summary": "x"})));
    assert_eq!(touch.status(), 410);
    let read = call(&mut g, get(&path));
    assert_eq!(read.status(), 200);
    assert_eq!(read.at("/status"), json!("cancelled"));
    let unknown = call(&mut g, delete(&format!("{EVENTS}/nothere")));
    assert_eq!(
        (unknown.status(), unknown.reason()),
        (404, "notFound".to_owned())
    );
    assert_eq!(call(&mut g, api(Verb::Put, &path, &[], "{}")).status(), 405);
}

#[test]
fn a_calendar_the_user_cannot_write_refuses_writes() {
    let mut g = with_calendar();
    g.add_calendar("ro@group.calendar.google.com", "Holidays", Role::Reader);
    let ro = "/calendar/v3/calendars/ro%40group.calendar.google.com/events";
    let id = g.add_event("ro@group.calendar.google.com", hour("holiday", 20, 9));
    let body = json!({"start": {"date": "2026-11-20"}, "end": {"date": "2026-11-21"}});
    let made = call(&mut g, post(ro, &body));
    assert_eq!(
        (made.status(), made.reason()),
        (403, "forbidden".to_owned())
    );
    assert_eq!(
        call(
            &mut g,
            patch(&format!("{ro}/{id}"), &json!({"summary": "x"}))
        )
        .status(),
        403
    );
    assert_eq!(call(&mut g, delete(&format!("{ro}/{id}"))).status(), 403);
    assert_eq!(call(&mut g, get(&format!("{ro}/{id}"))).status(), 200);
    g.set_role("ro@group.calendar.google.com", Role::Writer);
    assert_eq!(call(&mut g, delete(&format!("{ro}/{id}"))).status(), 204);
    let primary = call(&mut g, get("/calendar/v3/calendars/primary/events"));
    assert_eq!(primary.status(), 200, "primary names the primary calendar");
}

// ---- Tasks

const LISTS: &str = "/tasks/v1/users/@me/lists";

fn tasks_path(list: &str) -> String {
    format!("/tasks/v1/lists/{list}/tasks")
}

fn with_list() -> (FakeGoogle, String) {
    let mut g = google();
    let list = g.add_list("My Tasks");
    (g, list)
}

#[test]
fn task_lists_are_listed_made_renamed_and_deleted() {
    let (mut g, list) = with_list();
    let got = call(&mut g, get(LISTS));
    assert_eq!(got.status(), 200);
    assert_eq!(got.at("/kind"), json!("tasks#taskLists"));
    assert_eq!(got.titles(), ["My Tasks"]);
    assert_eq!(got.ids(), std::slice::from_ref(&list));
    let made = call(&mut g, post(LISTS, &json!({"title": "Shopping"})));
    assert_eq!(made.status(), 200, "{}", made.text());
    let id = made.at("/id").as_str().expect("an id").to_owned();
    assert_eq!(made.at("/kind"), json!("tasks#taskList"));
    assert_eq!(g.list_title(&id), Some("Shopping"));
    let renamed = call(
        &mut g,
        patch(&format!("{LISTS}/{id}"), &json!({"title": "Groceries"})),
    );
    assert_eq!(renamed.at("/title"), json!("Groceries"));
    assert_eq!(g.list_title(&id), Some("Groceries"));
    let one = call(&mut g, get(&format!("/tasks/v1/users/%40me/lists/{id}")));
    assert_eq!(one.at("/title"), json!("Groceries"));
    let first = call(&mut g, get(&format!("{LISTS}?maxResults=1")));
    let token = first.next().expect("a token");
    let second = call(
        &mut g,
        get(&format!("{LISTS}?maxResults=1&pageToken={token}")),
    );
    assert_eq!(second.ids(), std::slice::from_ref(&id));
    assert_eq!(call(&mut g, delete(&format!("{LISTS}/{id}"))).status(), 204);
    assert_eq!(call(&mut g, get(&format!("{LISTS}/{id}"))).status(), 404);
    assert_eq!(g.list_ids(), [list]);
    let untitled = call(&mut g, post(LISTS, &json!({})));
    assert_eq!(
        (untitled.status(), untitled.reason()),
        (400, "required".to_owned())
    );
    let long = call(&mut g, post(LISTS, &json!({"title": "x".repeat(1_025)})));
    assert_eq!(long.status(), 400);
}

#[test]
fn tasks_are_listed_in_order_with_empty_texts_left_out() {
    let (mut g, list) = with_list();
    g.add_task(
        &list,
        Task::new("first")
            .with_due("2026-11-25")
            .with_notes("with notes"),
    );
    g.add_task(&list, Task::new("second"));
    let got = call(&mut g, get(&tasks_path(&list)));
    assert_eq!(got.status(), 200, "{}", got.text());
    assert_eq!(got.at("/kind"), json!("tasks#tasks"));
    assert_eq!(got.titles(), ["first", "second"]);
    let first = &got.items()[0];
    assert_eq!(first["due"], json!("2026-11-25T00:00:00.000Z"));
    assert_eq!(first["status"], json!("needsAction"));
    assert_eq!(first["notes"], json!("with notes"));
    assert!(first["updated"].is_string() && first["etag"].is_string());
    let second = &got.items()[1];
    assert!(second.get("notes").is_none() && second.get("due").is_none());
    assert!(second.get("deleted").is_none() && second.get("hidden").is_none());
    assert_eq!(call(&mut g, get(&tasks_path("nolist"))).status(), 404);
}

#[test]
fn tasks_page_by_twenty_and_by_the_token() {
    let (mut g, list) = with_list();
    for n in 0..45 {
        g.add_task(&list, Task::new(&format!("t{n:02}")));
    }
    let mut got = call(&mut g, get(&tasks_path(&list)));
    let mut titles = got.titles();
    assert_eq!(titles.len(), 20, "the default page");
    let mut pages = 1;
    while let Some(token) = got.next() {
        got = call(
            &mut g,
            get(&format!("{}?pageToken={token}", tasks_path(&list))),
        );
        titles.extend(got.titles());
        pages += 1;
    }
    assert_eq!(pages, 3);
    assert_eq!(titles.len(), 45);
    assert_eq!(titles[44], "t44");
    let big = call(
        &mut g,
        get(&format!("{}?maxResults=100", tasks_path(&list))),
    );
    assert_eq!(big.items().len(), 45);
    assert_eq!(
        call(&mut g, get(&format!("{}?maxResults=0", tasks_path(&list)))).status(),
        400
    );
}

#[test]
fn updated_min_keeps_the_tasks_changed_since() {
    let (mut g, list) = with_list();
    let old = g.add_task(&list, Task::new("old"));
    g.advance(3_600);
    let edited = g.add_task(&list, Task::new("edited"));
    g.advance(3_600);
    g.edit_task(&list, &old, |t| t.notes = "touched".to_owned());
    let since = |g: &mut FakeGoogle, t: &str| {
        let got = call(
            g,
            get(&format!(
                "{}?updatedMin={t}&showDeleted=true&showHidden=true",
                tasks_path(&list)
            )),
        );
        assert_eq!(got.status(), 200, "{}", got.text());
        got.ids()
    };
    assert_eq!(since(&mut g, "2026-11-19T00:00:00Z").len(), 2);
    assert_eq!(since(&mut g, "2026-11-19T11:00:00Z"), [old.clone(), edited]);
    assert_eq!(since(&mut g, "2026-11-19T12:00:00Z"), [old]);
    assert!(since(&mut g, "2026-11-19T12:00:01Z").is_empty());
    let bare = call(
        &mut g,
        get(&format!("{}?updatedMin=2026-11-19", tasks_path(&list))),
    );
    assert_eq!(bare.status(), 400);
}

#[test]
fn a_deleted_task_is_listed_only_when_asked_and_until_it_is_purged() {
    let (mut g, list) = with_list();
    let keep = g.add_task(&list, Task::new("keep"));
    let gone = g.add_task(&list, Task::new("gone"));
    assert_eq!(
        call(&mut g, delete(&format!("{}/{gone}", tasks_path(&list)))).status(),
        204
    );
    let plain = call(&mut g, get(&tasks_path(&list)));
    assert_eq!(plain.ids(), std::slice::from_ref(&keep));
    let shown = call(
        &mut g,
        get(&format!("{}?showDeleted=true", tasks_path(&list))),
    );
    assert_eq!(shown.ids(), [keep, gone.clone()]);
    assert_eq!(shown.at("/items/1/deleted"), json!(true));
    assert_eq!(shown.at("/items/1/title"), json!("gone"));
    assert!(g.is_deleted_task(&list, &gone));
    g.purge_deleted_tasks(&list);
    let after = call(
        &mut g,
        get(&format!("{}?showDeleted=true", tasks_path(&list))),
    );
    assert_eq!(after.ids().len(), 1);
    assert_eq!(
        call(&mut g, get(&format!("{}/{gone}", tasks_path(&list)))).status(),
        404
    );
}

#[test]
fn completed_hidden_and_visible_tasks() {
    let (mut g, list) = with_list();
    let open = g.add_task(&list, Task::new("open"));
    let by_api = g.add_task(&list, Task::new("done by us"));
    let by_app = g.add_task(&list, Task::new("done in the app"));
    let done = call(
        &mut g,
        patch(
            &format!("{}/{by_api}", tasks_path(&list)),
            &json!({"status": "completed"}),
        ),
    );
    assert_eq!(done.at("/status"), json!("completed"));
    assert!(done.at("/completed").is_string());
    assert!(
        done.at("/hidden").is_null(),
        "a task completed through the API is not hidden"
    );
    assert!(g.complete_task_first_party(&list, &by_app));
    let path = tasks_path(&list);
    let list_ids = |g: &mut FakeGoogle, q: &str| call(g, get(&format!("{path}{q}"))).ids();
    assert_eq!(list_ids(&mut g, ""), [open.clone(), by_api.clone()]);
    assert_eq!(
        list_ids(&mut g, "?showHidden=true"),
        [open.clone(), by_api, by_app.clone()]
    );
    assert_eq!(
        list_ids(&mut g, "?showCompleted=false&showHidden=true"),
        [open]
    );
    let hidden = call(&mut g, get(&format!("{path}?showHidden=true")));
    assert_eq!(hidden.at("/items/2/hidden"), json!(true));
    assert_eq!(hidden.at("/items/2/status"), json!("completed"));
}

#[test]
fn a_task_is_made_without_a_key_so_the_same_create_twice_is_two_tasks() {
    let (mut g, list) = with_list();
    let body = json!({"id": "ours-0001", "title": "Buy milk", "notes": "2 l", "due": "2026-11-25T00:00:00.000Z"});
    let one = call(&mut g, post(&tasks_path(&list), &body));
    assert_eq!(one.status(), 200, "{}", one.text());
    let two = call(&mut g, post(&tasks_path(&list), &body));
    assert_eq!(two.status(), 200);
    assert_ne!(one.at("/id"), two.at("/id"));
    assert_ne!(
        one.at("/id"),
        json!("ours-0001"),
        "an id in the body is ignored"
    );
    assert_eq!(g.task_ids(&list).len(), 2);
    assert_eq!(one.at("/due"), json!("2026-11-25T00:00:00.000Z"));
    assert_eq!(one.at("/notes"), json!("2 l"));
    assert_eq!(one.at("/kind"), json!("tasks#task"));
    assert!(one
        .at("/selfLink")
        .as_str()
        .is_some_and(|l| l.contains("/tasks/v1/lists/")));
    let first = g
        .task(&list, one.at("/id").as_str().expect("an id"))
        .expect("stored");
    assert_eq!(first.due.as_deref(), Some("2026-11-25"));
}

#[test]
fn due_keeps_the_date_and_drops_the_time() {
    let (mut g, list) = with_list();
    let path = tasks_path(&list);
    let made =
        |g: &mut FakeGoogle, due: Value| call(g, post(&path, &json!({"title": "t", "due": due})));
    assert_eq!(
        made(&mut g, json!("2026-11-25T17:30:00.000Z")).at("/due"),
        json!("2026-11-25T00:00:00.000Z")
    );
    assert_eq!(
        made(&mut g, json!("2026-11-25T23:30:00-05:00")).at("/due"),
        json!("2026-11-25T00:00:00.000Z"),
        "the date as written, not converted"
    );
    let bare = made(&mut g, json!("2026-11-25"));
    assert_eq!((bare.status(), bare.reason()), (400, "invalid".to_owned()));
    assert_eq!(made(&mut g, json!(20_261_125)).status(), 400);
    let id = made(&mut g, json!("2026-11-25T00:00:00Z"))
        .at("/id")
        .as_str()
        .expect("an id")
        .to_owned();
    let cleared = call(
        &mut g,
        patch(&format!("{path}/{id}"), &json!({"due": null})),
    );
    assert!(cleared.at("/due").is_null());
    let moved = call(
        &mut g,
        patch(
            &format!("{path}/{id}"),
            &json!({"due": "2026-12-01T09:00:00.000Z"}),
        ),
    );
    assert_eq!(moved.at("/due"), json!("2026-12-01T00:00:00.000Z"));
}

#[test]
fn a_task_is_checked_like_googles() {
    let (mut g, list) = with_list();
    let path = tasks_path(&list);
    let refused = |g: &mut FakeGoogle, body: Value| {
        let got = call(g, post(&path, &body));
        assert_eq!(
            (got.status(), got.reason()),
            (400, "invalid".to_owned()),
            "{}",
            got.text()
        );
    };
    refused(&mut g, json!({"title": "t".repeat(1_025)}));
    refused(&mut g, json!({"title": "t", "notes": "n".repeat(8_193)}));
    refused(&mut g, json!({"title": "t", "status": "inProgress"}));
    refused(&mut g, json!({"title": "t", "priority": 5}));
    refused(&mut g, json!({"title": "t", "reminders": []}));
    refused(&mut g, json!({"title": "t", "deleted": true}));
    let top = call(
        &mut g,
        post(
            &path,
            &json!({"title": "t".repeat(1_024), "notes": "n".repeat(8_192)}),
        ),
    );
    assert_eq!(top.status(), 200);
    let unmodelled = call(&mut g, get(&format!("{path}?dueMin=2026-11-01T00:00:00Z")));
    assert_eq!(unmodelled.status(), 400);
    let parent = call(
        &mut g,
        post(&format!("{path}?parent=nope"), &json!({"title": "child"})),
    );
    assert_eq!(parent.status(), 400);
    let id = top.at("/id").as_str().expect("an id").to_owned();
    let child = call(
        &mut g,
        post(&format!("{path}?parent={id}"), &json!({"title": "child"})),
    );
    assert_eq!(child.at("/parent"), json!(id));
    g.set_title_max(5);
    g.set_notes_max(5);
    refused(&mut g, json!({"title": "sixsix"}));
    refused(&mut g, json!({"notes": "sixsix"}));
    assert_eq!(
        call(&mut g, post(&path, &json!({"title": "short"}))).status(),
        200
    );
    let untitled = call(&mut g, post(&path, &json!({})));
    assert_eq!(untitled.status(), 200, "a task may have no title");
    assert_eq!(untitled.at("/title"), json!(""));
}

#[test]
fn completing_a_task_sets_the_time_and_reopening_clears_it() {
    let (mut g, list) = with_list();
    let path = tasks_path(&list);
    let id = call(&mut g, post(&path, &json!({"title": "t"})))
        .at("/id")
        .as_str()
        .expect("an id")
        .to_owned();
    g.advance(120);
    let done = call(
        &mut g,
        patch(&format!("{path}/{id}"), &json!({"status": "completed"})),
    );
    assert_eq!(done.at("/completed"), json!("2026-11-19T10:02:00.000Z"));
    let again = call(
        &mut g,
        patch(&format!("{path}/{id}"), &json!({"status": "completed"})),
    );
    assert_eq!(
        again.at("/completed"),
        json!("2026-11-19T10:02:00.000Z"),
        "no new time"
    );
    let reopened = call(
        &mut g,
        patch(&format!("{path}/{id}"), &json!({"status": "needsAction"})),
    );
    assert_eq!(reopened.at("/status"), json!("needsAction"));
    assert!(reopened.at("/completed").is_null());
    let at_once = call(
        &mut g,
        post(
            &path,
            &json!({"title": "done", "status": "completed", "completed": "2026-11-18T08:00:00.000Z"}),
        ),
    );
    assert_eq!(at_once.at("/completed"), json!("2026-11-18T08:00:00.000Z"));
    let stored = g
        .task(&list, at_once.at("/id").as_str().expect("an id"))
        .expect("stored");
    assert_eq!(stored.completed, Some(day(18, 8) * 1_000));
}

#[test]
fn a_task_is_read_changed_and_deleted_by_its_id() {
    let (mut g, list) = with_list();
    let id = g.add_task(&list, Task::new("a").with_notes("keep"));
    let path = format!("{}/{id}", tasks_path(&list));
    assert_eq!(call(&mut g, get(&path)).at("/title"), json!("a"));
    let changed = call(&mut g, patch(&path, &json!({"title": "b"})));
    assert_eq!(changed.at("/title"), json!("b"));
    assert_eq!(
        changed.at("/notes"),
        json!("keep"),
        "what is not named stays"
    );
    let cleared = call(&mut g, patch(&path, &json!({"notes": null})));
    assert!(cleared.at("/notes").is_null());
    let stale = changed
        .head
        .as_ref()
        .and_then(|h| h.etag.clone())
        .expect("an etag");
    let failed = call(
        &mut g,
        api(
            Verb::Patch,
            &path,
            &[(HeaderName::IfMatch, &stale)],
            "{\"title\":\"c\"}",
        ),
    );
    assert_eq!(
        (failed.status(), failed.reason()),
        (412, "conditionNotMet".to_owned())
    );
    assert_eq!(g.task(&list, &id).map(|t| t.title.as_str()), Some("b"));
    assert_eq!(call(&mut g, delete(&path)).status(), 204);
    let read = call(&mut g, get(&path));
    assert_eq!((read.status(), read.at("/deleted")), (200, json!(true)));
    assert_eq!(
        call(&mut g, patch(&path, &json!({"title": "z"}))).status(),
        404
    );
    assert_eq!(call(&mut g, delete(&path)).status(), 404);
    assert_eq!(
        call(&mut g, get(&format!("{}/nothing", tasks_path(&list)))).status(),
        404
    );
    assert_eq!(call(&mut g, api(Verb::Put, &path, &[], "{}")).status(), 405);
    let moved = call(&mut g, post(&format!("{path}/move"), &json!({})));
    assert_eq!(moved.status(), 404, "move is not modelled");
}

// ---- faults and the record

#[test]
fn a_status_fault_has_googles_error_body_and_nothing_is_applied() {
    let mut g = with_calendar();
    g.script(
        Target::Calendar,
        [
            Fault::Status(500),
            Fault::Status(404),
            Fault::Status(412),
            Fault::Status(410),
            Fault::Status(409),
        ],
    );
    let id = format!("{EVENTS}/x");
    let seen: Vec<(u16, String)> = (0..5)
        .map(|_| {
            let got = call(&mut g, patch(&id, &json!({"summary": "x"})));
            (got.status(), got.reason())
        })
        .collect();
    assert_eq!(
        seen,
        [
            (500, "backendError".to_owned()),
            (404, "notFound".to_owned()),
            (412, "conditionNotMet".to_owned()),
            (410, "deleted".to_owned()),
            (409, "duplicate".to_owned()),
        ]
    );
    assert_eq!(g.unused(), 0);
    let ok = call(&mut g, get(EVENTS));
    assert_eq!(ok.status(), 200, "then the server answers as itself");
    g.script(Target::Token, [Fault::Status(503)]);
    let at_token = call(&mut g, token_req("/token", &refresh_form("x")));
    assert_eq!((at_token.status(), at_token.text().as_str()), (503, ""));
    g.script(
        Target::Calendar,
        [Fault::Error {
            status: 403,
            reason: "accessNotConfigured".to_owned(),
        }],
    );
    assert_eq!(call(&mut g, get(EVENTS)).reason(), "accessNotConfigured");
}

#[test]
fn throttling_is_a_403_or_a_429_with_or_without_retry_after() {
    let mut g = with_calendar();
    g.script(
        Target::Api,
        [
            Fault::rate_limited(),
            Fault::user_rate_limited(),
            Fault::too_many(30),
            Fault::unavailable(Some(7)),
            Fault::unavailable(None),
        ],
    );
    let heads: Vec<(u16, String, Option<u32>)> = (0..5)
        .map(|_| {
            let got = call(&mut g, get(EVENTS));
            let retry = got.head.as_ref().and_then(|h| h.retry_after);
            (got.status(), got.reason(), retry)
        })
        .collect();
    assert_eq!(
        heads,
        [
            (403, "rateLimitExceeded".to_owned(), None),
            (403, "userRateLimitExceeded".to_owned(), None),
            (429, "rateLimitExceeded".to_owned(), Some(30)),
            (503, "backendError".to_owned(), Some(7)),
            (503, "backendError".to_owned(), None),
        ]
    );
    assert_eq!(
        Fault::full_sync_required(),
        Fault::Error {
            status: 410,
            reason: "fullSyncRequired".to_owned()
        }
    );
    g.script(Target::Calendar, [Fault::full_sync_required()]);
    let got = call(&mut g, get(EVENTS));
    assert_eq!(
        (got.status(), got.reason()),
        (410, "fullSyncRequired".to_owned())
    );
}

#[test]
fn oauth_errors_bodies_and_redirects_are_what_the_script_says() {
    let mut g = with_calendar();
    g.script(
        Target::Token,
        [
            Fault::oauth("invalid_grant", "Token has been expired or revoked."),
            Fault::oauth("invalid_client", "Unauthorized"),
            Fault::Body {
                status: 200,
                body: "<html>captive</html>".to_owned(),
            },
        ],
    );
    let a = call(&mut g, token_req("/token", &refresh_form("x")));
    assert_eq!((a.status(), a.at("/error")), (400, json!("invalid_grant")));
    let b = call(&mut g, token_req("/token", &refresh_form("x")));
    assert_eq!((b.status(), b.at("/error")), (401, json!("invalid_client")));
    assert_eq!(
        call(&mut g, token_req("/token", &refresh_form("x"))).text(),
        "<html>captive</html>"
    );
    g.script(
        Target::Path("/calendar/v3/calendars/ada@example.com".to_owned()),
        [Fault::Redirect {
            status: 302,
            location: "https://accounts.google.com/signin".to_owned(),
        }],
    );
    let moved = call(&mut g, get(EVENTS));
    assert_eq!(moved.status(), 302);
    assert_eq!(
        moved
            .head
            .as_ref()
            .and_then(|h| h.location.clone())
            .as_deref(),
        Some("https://accounts.google.com/signin")
    );
    g.script(Target::Any, [Fault::Garbage]);
    let page = call(&mut g, get(EVENTS));
    assert_eq!(page.status(), 200);
    assert!(page.text().contains("Sign in"));
}

#[test]
fn a_lost_answer_leaves_the_server_having_applied_the_request() {
    let mut g = with_calendar();
    g.script(Target::Verb(Verb::Post), [Fault::Lost]);
    let lost = insert(&mut g, "n00000002e", "kept", 20, 9);
    assert_eq!(lost.err, Some(NetKind::Lost));
    assert!(g.event(CAL, "n00000002e").is_some(), "applied");
    let again = insert(&mut g, "n00000002e", "kept", 20, 9);
    assert_eq!(again.status(), 409, "the retry finds the id: read and link");
    g.script(Target::Verb(Verb::Post), [Fault::Fail(NetKind::Dns)]);
    let failed = insert(&mut g, "n00000003e", "never", 20, 9);
    assert_eq!(failed.err, Some(NetKind::Dns));
    assert!(g.event(CAL, "n00000003e").is_none(), "not applied");
    let last = g.requests().last().expect("a request");
    assert_eq!((last.failed, last.status), (Some(NetKind::Dns), None));
}

#[test]
fn a_cut_answer_stops_after_its_bytes_and_a_large_page_is_over_the_bound() {
    let mut g = with_calendar();
    g.add_event(CAL, hour("a", 12, 9));
    g.script(Target::Calendar, [Fault::Cut(30)]);
    let cut = call(&mut g, get(EVENTS));
    assert_eq!(
        (cut.status(), cut.body.len(), cut.err),
        (200, 30, Some(NetKind::Lost))
    );
    assert_eq!(g.requests().last().map(|s| s.delivered), Some(30));
    g.script(Target::Calendar, [Fault::Oversized]);
    let big = call(&mut g, get(EVENTS));
    assert!(big.body.len() > K_CONN_BODY_MAX);
    assert_eq!(big.json()["kind"], json!("calendar#events"));
    g.add_list("L");
    g.script(Target::Tasks, [Fault::Oversized]);
    let list = g.list_ids()[0].clone();
    let tasks = call(&mut g, get(&tasks_path(&list)));
    assert!(tasks.body.len() > K_CONN_BODY_MAX);
    assert_eq!(tasks.json()["kind"], json!("tasks#tasks"));
    g.set_piece(10);
    let pieces = call(&mut g, get(EVENTS));
    assert!(pieces.pieces.len() > 5 && pieces.pieces.iter().all(|n| *n <= 10));
    g.set_piece(usize::MAX);
    let whole = call(&mut g, get(EVENTS));
    assert!(whole.pieces.iter().all(|n| *n <= K_CONN_PIECE));
}

#[test]
fn scripts_match_by_target_and_the_down_state_comes_after_them() {
    let mut g = with_calendar();
    g.add_list("L");
    g.script(
        Target::VerbRoute(Verb::Post, Route::Events),
        [Fault::Status(500)],
    );
    g.script(Target::Route(Route::TaskLists), [Fault::Status(503)]);
    assert_eq!(
        call(&mut g, get(EVENTS)).status(),
        200,
        "a read is not the script's"
    );
    assert_eq!(call(&mut g, get(LISTS)).status(), 503);
    assert_eq!(insert(&mut g, "n00000004e", "x", 20, 9).status(), 500);
    assert_eq!(g.unused(), 0);
    g.set_down(Fault::Status(503));
    g.script(Target::Calendar, [Fault::Ok]);
    assert_eq!(
        call(&mut g, get(EVENTS)).status(),
        200,
        "a script first, `Ok` lets one through"
    );
    assert_eq!(call(&mut g, get(EVENTS)).status(), 503);
    g.set_up();
    assert_eq!(call(&mut g, get(EVENTS)).status(), 200);
    g.set_think_time(Millis::new(40));
    g.script(Target::Any, [Fault::Status(500).after(Millis::new(900))]);
    call(&mut g, get(EVENTS));
    assert_eq!(g.last_after(), Millis::new(900));
    call(&mut g, get(EVENTS));
    assert_eq!(g.last_after(), Millis::new(40));
}

#[test]
fn every_request_is_kept_with_its_shape() {
    let mut g = with_calendar();
    signed_in(&mut g);
    insert(&mut g, "n00000005e", "x", 20, 9);
    call(
        &mut g,
        api(
            Verb::Patch,
            &format!("{EVENTS}/n00000005e?sendUpdates=none"),
            &[(HeaderName::IfMatch, "\"1\"")],
            "{\"summary\":\"y\"}",
        ),
    );
    call(&mut g, get("/calendar/v3/calendars/en.usa%23holiday%40group.v.calendar.google.com/events?maxResults=5"));
    assert_eq!(g.requests().len(), 4);
    assert_eq!(g.token_requests().len(), 1);
    assert_eq!(g.api_requests().len(), 3);
    assert_eq!(g.of(Route::Token).len(), 1);
    let token = g.token_requests()[0];
    assert_eq!(
        (token.verb, token.auth, token.status),
        (Verb::Post, Auth::None, Some(200))
    );
    assert_eq!(
        token.form_get("grant_type").as_deref(),
        Some("authorization_code")
    );
    let made = g.of(Route::Events)[0];
    assert_eq!(made.verb, Verb::Post);
    assert_eq!(made.header(HeaderName::ContentType), Some(JSON));
    assert_eq!(made.json().expect("JSON")["id"], json!("n00000005e"));
    assert_eq!(made.auth, Auth::Bearer);
    let changed = g.of(Route::Event)[0];
    assert_eq!(changed.header(HeaderName::IfMatch), Some("\"1\""));
    assert_eq!(changed.query_get("sendUpdates").as_deref(), Some("none"));
    assert_eq!(
        changed.decoded_path(),
        format!("{}/n00000005e", EVENTS.replace("%40", "@"))
    );
    assert_eq!(changed.status, Some(412));
    let odd = g.api_requests()[2];
    assert_eq!(
        odd.segments(),
        [
            "calendar",
            "v3",
            "calendars",
            "en.usa#holiday@group.v.calendar.google.com",
            "events"
        ]
    );
    assert_eq!(odd.query_get("maxResults").as_deref(), Some("5"));
    assert!(g
        .requests()
        .iter()
        .all(|s| s.query_get("access_token").is_none() && s.query_get("key").is_none()));
    g.forget_requests();
    assert!(g.requests().is_empty());
}

#[test]
fn the_other_users_edits_move_etag_and_updated() {
    let mut g = with_calendar();
    let id = g.add_event(CAL, hour("a", 12, 9));
    let before = g.etag(CAL, &id).expect("an etag");
    g.advance(30);
    assert!(g.edit_event(CAL, &id, |e| e.location = "there".to_owned()));
    assert_ne!(g.etag(CAL, &id).expect("an etag"), before);
    assert_eq!(g.event(CAL, &id).map(|e| e.updated), Some(g.now() * 1_000));
    assert!(!g.edit_event(CAL, "nothere", |_| {}));
    assert!(g.remove_event(CAL, &id));
    assert!(!g.remove_event(CAL, &id));
    assert!(!g.edit_event(CAL, &id, |_| {}));
    assert_eq!(g.event_ids(CAL).len(), 0);
    let list = g.add_list("L");
    assert!(g.rename_list(&list, "M"));
    assert!(g.remove_list(&list));
    assert!(!g.remove_list(&list));
    assert!(!g.rename_list(&list, "N"));
}

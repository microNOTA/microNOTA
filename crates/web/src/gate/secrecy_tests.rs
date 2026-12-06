// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The secrecy sweep of the password, the API tokens, the API and MCP: a device with a **marked
//! page password** and an **API token** is asked everything over real sockets, through the gate —
//! every page, every post of the Password and API group, the login in each of its states, the
//! lockouts, every API route (the memos' and the export included) and every MCP tool in both
//! versions — and no answer, head or body, holds the password (the one set, the one typed wrongly,
//! the new one), the token, any of their hashes (hex, in either case, or as a `Debug` byte list),
//! the salt or the session cookie. The only places a secret may be are named here, each with its
//! reason: the token on the one page that makes it, the cookie in the `Set-Cookie` header of the
//! answer that opens the session. The logs are the source scan of
//! `nota-core/tests/outlet_secrecy.rs` (this crate has no logging macro) and the `Debug` forms are
//! swept there and in `nota-sim/tests/outlet_secrecy.rs`.
//!
//! `forms`, `secrets` and `Allowed`: the made token on its own page and the cookie in the login's
//! `Set-Cookie` are the only places a secret may be. `crates/core/tests/outlet_secrecy.rs` also
//! scans `crates/web/src` and `crates/core/src/auth` for logging calls (`BANNED` has `password`,
//! `cookie`, `session`, …) and `crates/sim/tests/outlet_secrecy.rs` runs the password and tokens
//! through the sim.

use nota_core::agenda::edit::EventForm;
use nota_core::agenda::journal::EndRow;
use nota_core::auth::{make_token, token_hash, PasswordHash, Tokens};
use nota_core::outlet::wire::json::{json, Value};
use nota_core::params::P_AUTH_TRIES;

use super::tests::ap;
use crate::backend::{MemoResult, Transcript};
use crate::device::tests::{ts, world, NOW};
use crate::fake::FakeBackend;
use crate::http::{percent_encode, BODY_MAX};
use crate::routes::test_http::dechunk;
use crate::service::tests::{answer, connect, header, run, Running};

/// The page password the device holds, a wrong one typed at the login, and the one a change sets.
const PASSWORD: &str = "MARKPW-3b9e correct horse";
const TYPED: &str = "MARKTYPED-0c52 wrong guess";
const NEW: &str = "MARKNEW-71d4 another phrase";
const SALT: [u8; 16] = [5; 16];
/// The text of an API token no device holds, typed in an `Authorization` header.
const FOREIGN: [u8; 20] = [9; 20];
const SAME: &str = "Sec-Fetch-Site: same-origin";

const NINE: [&str; 9] = [
    "get_status",
    "list_memos",
    "get_memo",
    "get_transcript",
    "list_tasks",
    "list_events",
    "list_projects",
    "list_tags",
    "list_questions",
];

fn token() -> String {
    make_token([7; 20])
}

fn hash() -> PasswordHash {
    PasswordHash::new(PASSWORD, SALT, 3).expect("a password")
}

/// The forms a byte string may take when something prints it.
fn forms(bytes: &[u8]) -> Vec<String> {
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let list = bytes
        .iter()
        .take(6)
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    vec![hex.to_uppercase(), hex, list]
}

/// Everything that is in no answer, with what it is (for the message).
fn secrets() -> Vec<(&'static str, String)> {
    let mut found: Vec<(&'static str, String)> = vec![
        ("the password", PASSWORD.to_owned()),
        ("the password's mark", "MARKPW".to_owned()),
        ("the password's tail", "3b9e".to_owned()),
        ("the wrong password typed", "MARKTYPED".to_owned()),
        ("the new password", "MARKNEW".to_owned()),
        ("the token", token()),
        ("the token's body", token()["nota_".len()..].to_owned()),
        ("a token typed", make_token(FOREIGN)),
    ];
    for form in forms(&token_hash(&token())) {
        found.push(("the token's hash", form));
    }
    let stored = hash().encode();
    for form in forms(&stored) {
        found.push(("the stored password", form));
    }
    for form in forms(&stored[5..21]) {
        found.push(("the salt", form));
    }
    for form in forms(&stored[21..]) {
        found.push(("the password's hash", form));
    }
    found
}

/// One answer, whole (a chunked body put together).
struct Seen {
    what: String,
    code: u16,
    head: String,
    body: String,
}

fn exchange(running: &Running, what: &str, request: &str, body: &str) -> Seen {
    let text = format!(
        "{request}\r\nHost: {}\r\nContent-Length: {}\r\n\r\n{body}",
        running.host(),
        body.len()
    );
    let (code, head, bytes) = answer(connect(running.addr(), text.as_bytes()));
    let bytes = if header(&head, "transfer-encoding") == Some("chunked") {
        dechunk(&bytes)
    } else {
        bytes
    };
    Seen {
        what: what.to_owned(),
        code,
        head,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

fn pick(extra: &[String]) -> String {
    extra.iter().map(|h| format!("\r\n{h}")).collect()
}

fn request(running: &Running, method: &str, target: &str, extra: &[String], body: &str) -> Seen {
    let line = format!("{method} {target} HTTP/1.1{}", pick(extra));
    exchange(running, &format!("{method} {target}"), &line, body)
}

fn form(running: &Running, target: &str, extra: &[String], pairs: &[(&str, &str)]) -> Seen {
    let body = pairs
        .iter()
        .map(|(n, v)| format!("{n}={}", percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let mut headers = vec!["Content-Type: application/x-www-form-urlencoded".to_owned()];
    headers.extend_from_slice(extra);
    let mut seen = request(running, "POST", target, &headers, &body);
    seen.what = format!(
        "POST {target} {}",
        pairs.iter().map(|p| p.0).collect::<Vec<_>>().join("+")
    );
    seen
}

fn cookie_of(seen: &Seen) -> String {
    let line = header(&seen.head, "set-cookie").expect("a session cookie");
    line.strip_prefix("nota_s=")
        .and_then(|rest| rest.split(';').next())
        .expect("the cookie's value")
        .to_owned()
}

fn bearer(token: &str) -> Vec<String> {
    vec![format!("Authorization: Bearer {token}")]
}

fn five_recordings() -> FakeBackend {
    let fake = FakeBackend::new(5);
    fake.set_api_agenda(Some(world().agenda), Some(ts(NOW)));
    fake.set_result(
        nota_core::recording::RecordingId::new(1).expect("an id"),
        MemoResult {
            summary: vec!["First line".to_owned()],
            tags: vec!["Work".to_owned()],
            projects: vec!["Kitchen".to_owned()],
            ..MemoResult::titled("Kitchen plans")
        },
    );
    fake.set_transcript(
        nota_core::recording::RecordingId::new(1).expect("an id"),
        Transcript {
            text: "Buy paint and a brush, then call Sam".to_owned(),
            at: Some(ts(NOW)),
            model: "whisper-test".to_owned(),
        },
    );
    // A crash record, for the crash page and its download.
    let mut crashes = nota_core::crash::Records::new();
    crashes.push(nota_core::crash::Record::new(
        Some(ts(NOW)),
        "0.1.0",
        nota_core::crash::Reason::Panic,
        Some(nota_core::crash::Location::new("crates/core/src/lib.rs", 5)),
        &[0x4200_0010],
    ));
    fake.set_crash_blob(Some(crashes.encode()));
    fake.set_update_sample();
    fake.set_card_encrypted(false);
    // The page's own calendar, for the event form and its `.ics`.
    fake.add_event(EventForm {
        title: "Dentist".to_owned(),
        start_date: Some("2026-11-03".to_owned()),
        start_time: Some("14:30".to_owned()),
        end: EndRow::Length(45),
        place: "Praxis".to_owned(),
        people: vec!["Anna".to_owned()],
        notes: "Bring the card".to_owned(),
        reminders: Vec::new(),
    })
    .expect("an event");
    fake
}

/// A device on the home network with the password and one token, loaded as the board loads them.
fn protected() -> Running {
    let fake = five_recordings();
    let mut tokens = Tokens::new();
    tokens
        .add("laptop", token_hash(&token()), 1_000)
        .expect("a token");
    fake.load_auth(Some(hash()), tokens);
    run(fake, |service| service)
}

// --- the requests ----------------------------------------------------------------------------

/// The pages of the site, read with the session.
const PAGES: [&str; 56] = [
    "/",
    "/r/1",
    "/r/1.txt",
    "/settings",
    "/settings/device",
    "/settings/wifi",
    "/settings/transcription",
    "/settings/connections",
    "/settings/access",
    "/settings/data",
    "/settings/advanced",
    "/settings/access?msg=password-saved",
    "/settings/access?msg=password-removed",
    "/settings/access?msg=token-revoked",
    "/settings/password/remove",
    "/settings/outlet/clear",
    "/settings/conn",
    "/settings/conn/2/disconnect",
    "/settings/conn/1/caldav",
    "/settings/conn/2/choose",
    "/settings/key/remove",
    "/settings/reset",
    "/status",
    "/data",
    "/data/export.tar",
    "/stats",
    "/crashes",
    "/crashes.txt",
    "/settings/card",
    "/settings/card?msg=card-started",
    "/settings/card/on",
    "/settings/card/off",
    "/settings/update",
    "/settings/update?msg=upd-started",
    "/settings/update/install?from=release&version=0.3.0",
    "/settings/update/install?from=release&version=0.1.0",
    "/settings/update/install?from=previous",
    "/settings/update/key",
    "/settings/update/key/remove",
    "/data/import",
    "/data/import/preview",
    "/tasks",
    "/tasks/new",
    "/calendar",
    "/events/new",
    "/e/1",
    "/e/1.ics",
    "/calendar.ics?week=2026-W45",
    "/calendar.ics?month=2026-11",
    "/projects",
    "/tags",
    "/questions",
    "/org/all",
    "/tx/all",
    "/login",
    "/nothing-here",
];

const API: [&str; 25] = [
    "/api/v1/status",
    "/api/v1/tasks",
    "/api/v1/tasks?state=all&page=1&project=Kitchen&tag=Work",
    "/api/v1/events",
    "/api/v1/events?from=2026-10-01&to=2026-12-31",
    "/api/v1/projects",
    "/api/v1/tags",
    "/api/v1/questions",
    "/api/v1/memos",
    "/api/v1/memos?q=Kitchen&tag=Work&project=Kitchen&page=1",
    "/api/v1/memos?from=2026-01-01&to=2026-12-31",
    "/api/v1/memos/1",
    "/api/v1/memos/5",
    "/api/v1/memos/99",
    "/api/v1/memos/..%2f..%2fsettings",
    "/api/v1/memos/1/audio",
    "/api/v1/memos/99/audio",
    "/api/v1/export",
    "/api/v1/usage",
    "/api/v1/nothing",
    "/api/v2/status",
    "/api",
    "/api/",
    "/api/v1/status?token=x",
    "/mcp",
];

fn mcp(running: &Running, extra: &[String], body: &Value) -> Seen {
    let mut headers = vec!["Content-Type: application/json".to_owned()];
    headers.extend_from_slice(extra);
    let mut seen = request(running, "POST", "/mcp", &headers, &body.to_string());
    seen.what = format!("POST /mcp {}", body["method"]);
    seen
}

/// The ways to ask MCP: both versions, every tool, the errors.
fn mcp_calls(running: &Running, token: &str) -> Vec<Seen> {
    let mut seen = Vec::new();
    let new_version = |method: &str, params: Value, name: Option<&str>| {
        let mut params = params;
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {}
        });
        let mut headers = bearer(token);
        headers.push("MCP-Protocol-Version: 2026-07-28".to_owned());
        headers.push(format!("Mcp-Method: {method}"));
        if let Some(name) = name {
            headers.push(format!("Mcp-Name: {name}"));
        }
        let body = json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params});
        mcp(running, &headers, &body)
    };
    seen.push(new_version("server/discover", json!({}), None));
    seen.push(new_version("tools/list", json!({}), None));
    let arguments = |name: &str| match name {
        "get_memo" | "get_transcript" => json!({"id": 1}),
        "list_memos" => json!({"text": "Kitchen", "tag": "Work", "page": 1}),
        "list_tasks" => json!({"state": "all"}),
        "list_events" => json!({"from": "2026-10-01", "to": "2026-12-31"}),
        _ => json!({}),
    };
    for name in NINE {
        let params = json!({"name": name, "arguments": arguments(name)});
        seen.push(new_version("tools/call", params, Some(name)));
    }
    for (name, arguments) in [
        ("get_memo", json!({"id": 99})),
        ("get_memo", json!({"id": "../../x"})),
        ("list_tasks", json!({"state": "bogus"})),
        ("delete_everything", json!({})),
    ] {
        let params = json!({"name": name, "arguments": arguments});
        seen.push(new_version("tools/call", params, Some(name)));
    }
    let mut old = bearer(token);
    old.push("MCP-Protocol-Version: 2025-11-25".to_owned());
    for (method, params) in [
        (
            "initialize",
            json!({"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "x", "version": "1"}}),
        ),
        ("ping", json!({})),
        ("tools/list", json!({})),
        (
            "tools/call",
            json!({"name": "get_memo", "arguments": {"id": 1}}),
        ),
    ] {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        seen.push(mcp(running, &old, &body));
    }
    let mut unknown = bearer(token);
    unknown.push("MCP-Protocol-Version: 1999-01-01".to_owned());
    seen.push(mcp(
        running,
        &unknown,
        &json!({"jsonrpc":"2.0","id":1,"method":"ping"}),
    ));
    let mut foreign = bearer(token);
    foreign.push("Origin: http://evil.example".to_owned());
    seen.push(mcp(
        running,
        &foreign,
        &json!({"jsonrpc":"2.0","id":1,"method":"ping"}),
    ));
    seen.push(request(running, "GET", "/mcp", &bearer(token), ""));
    seen.push(request(running, "DELETE", "/mcp", &bearer(token), ""));
    seen
}

// --- the verdict -----------------------------------------------------------------------------

/// What an answer may hold, with the reason: the token on the page that makes it; the cookie in the
/// head of the answer that opens the session (and nowhere else of it).
#[derive(Default)]
struct Allowed {
    /// The answers (by `what`) whose body shows the token `.1`.
    token_page: Option<(String, String)>,
    cookies: Vec<String>,
}

fn verdict(seen: &[Seen], allowed: &Allowed, more: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    for one in seen {
        let mut head = one.head.clone();
        let mut body = one.body.clone();
        if let Some((what, token)) = &allowed.token_page {
            if &one.what == what {
                body = body.replace(token, "");
                head = head.replace(token, "");
            }
        }
        for cookie in &allowed.cookies {
            if one.what == "POST /login" || one.what.starts_with("POST /login ") {
                head = head.replace(&format!("nota_s={cookie}"), "");
            }
        }
        let mut pieces = secrets();
        pieces.extend(more.iter().map(|m| ("a secret of the run", m.clone())));
        pieces.extend(
            allowed
                .cookies
                .iter()
                .map(|c| ("the session cookie", c.clone())),
        );
        if let Some((_, token)) = &allowed.token_page {
            // the made token is a secret everywhere else
            pieces.push(("the made token", token.clone()));
            for form in forms(&token_hash(token)) {
                pieces.push(("the made token's hash", form));
            }
        }
        for (name, piece) in pieces {
            if head.contains(&piece) {
                found.push(format!(
                    "{} ({}): the head shows {name}: {head}",
                    one.what, one.code
                ));
            }
            if body.contains(&piece) {
                found.push(format!(
                    "{} ({}): the body shows {name}",
                    one.what, one.code
                ));
            }
        }
    }
    found
}

fn clean(seen: &[Seen], allowed: &Allowed) {
    let found = verdict(seen, allowed, &[]);
    assert!(found.is_empty(), "\n{}", found.join("\n"));
}

// --- the sweeps ------------------------------------------------------------------------------

#[test]
fn nothing_the_device_answers_to_a_logged_in_page_or_a_token_holds_a_secret() {
    let running = protected();
    let mut all = Vec::new();
    // the login: wrong, typed password never echoed; the right one opens the session
    all.push(request(&running, "GET", "/", &[], ""));
    all.push(request(
        &running,
        "GET",
        "/login?next=%2Fsettings%3Fmsg%3Dx",
        &[],
        "",
    ));
    all.push(form(&running, "/login", &[], &[("password", TYPED)]));
    let opened = form(
        &running,
        "/login",
        &[],
        &[("password", PASSWORD), ("next", "/status")],
    );
    assert_eq!(
        opened.code, 303,
        "control: the right password opens the session"
    );
    let cookie = cookie_of(&opened);
    all.push(opened);
    let session = vec![format!("Cookie: nota_s={cookie}"), SAME.to_owned()];
    // every page, with the session
    for path in PAGES {
        let seen = request(&running, "GET", path, &session, "");
        if path.starts_with("/calendar.ics") {
            assert_eq!(
                seen.code, 200,
                "control: the span's calendar file is served"
            );
            assert!(
                seen.body.contains("BEGIN:VEVENT"),
                "control: and it holds the event"
            );
        }
        if path == "/e/1.ics" {
            assert_eq!(
                seen.code, 200,
                "control: the event's calendar file is served"
            );
            assert!(
                seen.body.contains("BEGIN:VEVENT"),
                "control: and it holds the event"
            );
        }
        if path == "/crashes.txt" {
            assert_eq!(seen.code, 200, "control: the records are served");
            assert!(
                seen.body.contains("42000010"),
                "control: and hold the record"
            );
        }
        if path == "/data/export.tar" {
            assert_eq!(seen.code, 200, "control: the archive is served");
            assert!(
                seen.body.starts_with("DATA.JSON")
                    && seen.body.contains(nota_core::card_path!("R0000001.WAV")),
                "control: and it holds the data file and the recordings"
            );
        }
        all.push(seen);
    }
    // the import: the device's own file, a file it refuses, a newer one, and no session
    let export = request(&running, "GET", "/data/export", &session, "");
    assert_eq!(export.code, 200, "control: the file is exported");
    let json = vec!["Content-Type: application/json".to_owned()];
    let with_session: Vec<String> = json.iter().chain(&session).cloned().collect();
    let at = export.body.find("\"priority\":").expect("a priority") + "\"priority\":".len();
    let broken = format!("{}9{}", &export.body[..at], &export.body[at + 1..]);
    let refused = [
        export.body.clone(),
        broken,
        r#"{"format":2,"kind":"nota-data"}"#.to_owned(),
        "not json".to_owned(),
    ];
    for (n, file) in refused.iter().enumerate() {
        let seen = request(&running, "POST", "/data/import", &with_session, file);
        let expected = [200, 422, 422, 400][n];
        assert_eq!(seen.code, expected, "control: upload {n}: {}", seen.body);
        all.push(seen);
    }
    all.push(request(
        &running,
        "POST",
        "/data/import",
        &json,
        &refused[0],
    ));
    // the preview of the file just uploaded and its apply: without a session, with
    // one, and again once the plan is used up
    let preview = request(&running, "GET", "/data/import/preview", &session, "");
    assert!(
        preview.code == 200 && preview.body.contains("Import preview"),
        "control: the plan is shown: {}",
        preview.body
    );
    all.push(preview);
    let apply = |extra: &[String]| {
        form(
            &running,
            "/data/import/apply",
            extra,
            &[("plan", "1"), ("settings", "1")],
        )
    };
    let nobody = apply(&[SAME.to_owned()]);
    assert_eq!(nobody.code, 303, "control: the password comes first");
    all.push(nobody);
    let done = apply(&session);
    assert!(
        done.code == 200 && done.body.contains("/settings/transcription#transcription"),
        "control: the apply asks for the secrets: {}",
        done.body
    );
    all.push(done);
    let stale = apply(&session);
    assert_eq!(stale.code, 409, "control: a plan is used once");
    all.push(stale);
    all.push(export);
    // the API and MCP with the token: control that they answer
    let token = token();
    let mut ok_api = 0;
    for path in API {
        let seen = request(&running, "GET", path, &bearer(&token), "");
        ok_api += usize::from(seen.code == 200);
        all.push(seen);
    }
    assert!(
        ok_api >= 14,
        "control: the API answers ({ok_api} of {})",
        API.len()
    );
    let called = mcp_calls(&running, &token);
    assert!(
        called.iter().filter(|s| s.code == 200).count() >= 15,
        "control: MCP answers"
    );
    all.extend(called);
    // the API's other methods and a request with no or a foreign token
    for method in ["POST", "PUT", "DELETE"] {
        all.push(request(
            &running,
            method,
            "/api/v1/memos",
            &bearer(&token),
            "x=1",
        ));
    }
    all.push(request(&running, "GET", "/api/v1/memos", &[], ""));
    all.push(request(
        &running,
        "GET",
        "/api/v1/memos",
        &bearer(&make_token(FOREIGN)),
        "",
    ));
    all.push(request(
        &running,
        "POST",
        "/mcp",
        &[format!("Authorization: Bearer {}", make_token(FOREIGN))],
        "{}",
    ));
    // the group's posts: every refusal, the token made, one revoked, the password changed
    let url = "/settings/password";
    let (cur, new, again) = ("current", "password", "again");
    all.push(form(
        &running,
        url,
        &session,
        &[(cur, TYPED), (new, NEW), (again, NEW)],
    ));
    all.push(form(
        &running,
        url,
        &session,
        &[(cur, PASSWORD), (new, NEW), (again, TYPED)],
    ));
    all.push(form(
        &running,
        url,
        &session,
        &[(cur, PASSWORD), (new, "MARK"), (again, "MARK")],
    ));
    let made = form(&running, "/settings/tokens", &session, &[("name", "phone")]);
    assert_eq!(made.code, 200, "control: the token is made");
    let made_token = made
        .body
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .find(|word| nota_core::auth::is_token(word))
        .expect("the token on its page")
        .to_owned();
    assert_ne!(made_token, token, "control: a second token");
    let made_what = made.what.clone();
    all.push(made);
    all.push(form(
        &running,
        "/settings/tokens",
        &session,
        &[("name", "phone")],
    ));
    for path in ["/settings", "/settings?msg=token-made", "/status", "/"] {
        all.push(request(&running, "GET", path, &session, ""));
    }
    all.push(form(
        &running,
        "/settings/tokens/revoke",
        &session,
        &[("name", "phone")],
    ));
    all.push(form(
        &running,
        "/settings/tokens/revoke",
        &session,
        &[("name", "nope")],
    ));
    // the API with the revoked token, and the first token still
    all.push(request(
        &running,
        "GET",
        "/api/v1/status",
        &bearer(&made_token),
        "",
    ));
    all.push(request(
        &running,
        "GET",
        "/api/v1/status",
        &bearer(&token),
        "",
    ));
    // the change ends every login; the new password opens one
    let changed = form(
        &running,
        url,
        &session,
        &[(cur, PASSWORD), (new, NEW), (again, NEW)],
    );
    assert_eq!(changed.code, 303, "control: the password changed");
    all.push(changed);
    all.push(request(&running, "GET", "/settings", &session, ""));
    let second = form(&running, "/login", &[], &[("password", NEW)]);
    assert_eq!(
        second.code, 303,
        "control: the new password opens a session"
    );
    let cookie2 = cookie_of(&second);
    all.push(second);
    let session2 = vec![format!("Cookie: nota_s={cookie2}"), SAME.to_owned()];
    all.push(request(&running, "GET", "/settings", &session2, ""));
    all.push(form(&running, "/logout", &session2, &[]));
    let again2 = form(&running, "/login", &[], &[("password", NEW)]);
    let cookie3 = cookie_of(&again2);
    all.push(again2);
    let session3 = vec![format!("Cookie: nota_s={cookie3}"), SAME.to_owned()];
    all.push(form(&running, "/settings/password/remove", &session3, &[]));
    all.push(request(&running, "GET", "/settings", &session3, ""));
    all.push(request(
        &running,
        "GET",
        "/api/v1/status",
        &bearer(&token),
        "",
    ));

    assert!(all.len() > 100, "control: {} answers swept", all.len());
    let allowed = Allowed {
        token_page: Some((made_what, made_token)),
        cookies: vec![cookie, cookie2, cookie3],
    };
    clean(&all, &allowed);
}

#[test]
fn the_lockouts_and_their_answers_hold_nothing_either() {
    let running = protected();
    let mut all = Vec::new();
    for _ in 0..=P_AUTH_TRIES {
        all.push(form(&running, "/login", &[], &[("password", TYPED)]));
    }
    all.push(form(&running, "/login", &[], &[("password", PASSWORD)]));
    for _ in 0..=P_AUTH_TRIES {
        all.push(request(
            &running,
            "GET",
            "/api/v1/status",
            &bearer(&make_token(FOREIGN)),
            "",
        ));
    }
    all.push(request(
        &running,
        "GET",
        "/api/v1/status",
        &bearer(&token()),
        "",
    ));
    all.push(request(&running, "POST", "/mcp", &bearer(&token()), "{}"));
    let locked = all.iter().filter(|s| s.code == 429).count();
    assert!(
        locked >= 4,
        "control: both lockouts answered 429 ({locked})"
    );
    assert!(all.iter().any(|s| s.code == 401));
    clean(&all, &Allowed::default());
}

#[test]
fn the_hotspot_the_closed_page_and_setup_mode_hold_nothing_either() {
    // on the hotspot fallback: the API is 404, the page asks for the password
    let running = protected();
    running.fake.set_hotspot(ap(), false);
    let mut all = Vec::new();
    for path in ["/api/v1/status", "/mcp", "/api", "/", "/settings", "/login"] {
        all.push(request(&running, "GET", path, &bearer(&token()), ""));
    }
    let opened = form(&running, "/login", &[], &[("password", PASSWORD)]);
    let cookie = cookie_of(&opened);
    all.push(opened);
    let session = vec![format!("Cookie: nota_s={cookie}")];
    all.push(request(&running, "GET", "/settings", &session, ""));
    // setup mode: no password applies
    running.fake.set_hotspot(ap(), true);
    for path in ["/", "/settings", "/api/v1/status", "/login"] {
        all.push(request(&running, "GET", path, &bearer(&token()), ""));
    }
    // an unreadable password closes the page
    let closed = five_recordings();
    closed.load_auth_unreadable();
    let closed = run(closed, |service| service);
    for path in ["/", "/login", "/settings", "/api/v1/status"] {
        all.push(request(&closed, "GET", path, &bearer(&token()), ""));
    }
    all.push(form(&closed, "/login", &[], &[("password", PASSWORD)]));
    let allowed = Allowed {
        cookies: vec![cookie],
        ..Allowed::default()
    };
    clean(&all, &allowed);
}

/// The sweep finds a secret wherever it looks: each place is fed one (a sweep that cannot fail
/// proves nothing), and the allowed places let only their own secret through.
#[test]
fn the_sweep_finds_each_secret_in_the_head_and_the_body_and_the_allowed_places_are_narrow() {
    let seen = |what: &str, head: &str, body: &str| Seen {
        what: what.to_owned(),
        code: 200,
        head: format!("HTTP/1.1 200 OK\r\n{head}\r\n\r\n"),
        body: body.to_owned(),
    };
    let count = |seen: Seen, allowed: &Allowed| verdict(&[seen], allowed, &[]).len();
    let none = Allowed::default();
    assert_eq!(count(seen("GET /", "A: b", "<p>fine"), &none), 0);
    assert!(count(seen("GET /", "A: b", &format!("<p>{PASSWORD}")), &none) >= 2);
    assert!(count(seen("GET /", "A: b", &format!("<p>{TYPED}")), &none) >= 1);
    assert!(count(seen("GET /", "A: b", &format!("<p>{}", token())), &none) >= 2);
    assert!(
        count(
            seen("GET /", &format!("Location: /x?t={}", token()), ""),
            &none
        ) >= 2
    );
    for hashed in [token_hash(&token()).to_vec(), hash().encode().to_vec()] {
        for form in forms(&hashed) {
            assert!(
                count(seen("GET /", "A: b", &format!("<p>{form}")), &none) >= 1,
                "{form}"
            );
        }
    }
    for form in forms(&hash().encode()[5..21]) {
        assert!(
            count(seen("GET /", "A: b", &form), &none) >= 1,
            "the salt: {form}"
        );
    }
    // the made token: allowed on its own page, nowhere else, and its hash never
    let other = make_token([3; 20]);
    let page = Allowed {
        token_page: Some(("POST /settings/tokens name".to_owned(), other.clone())),
        cookies: vec!["0123456789abcdef0123456789abcdef".to_owned()],
    };
    assert_eq!(
        count(
            seen("POST /settings/tokens name", "A: b", &format!("<p>{other}")),
            &page
        ),
        0
    );
    assert!(count(seen("GET /settings", "A: b", &format!("<p>{other}")), &page) >= 1);
    assert!(
        count(
            seen(
                "POST /settings/tokens name",
                "A: b",
                &forms(&token_hash(&other))[1]
            ),
            &page
        ) >= 1
    );
    // the cookie: allowed in the login answer's Set-Cookie header only
    let set = "Set-Cookie: nota_s=0123456789abcdef0123456789abcdef; HttpOnly";
    assert_eq!(count(seen("POST /login password", set, ""), &page), 0);
    assert!(
        count(
            seen(
                "POST /login password",
                "A: b",
                "0123456789abcdef0123456789abcdef"
            ),
            &page
        ) >= 1
    );
    assert!(count(seen("GET /settings", set, ""), &page) >= 1);
}

/// The data file's upload is the one body above `K_WEB_BODY_MAX`. A `Content-Length`
/// up to `K_IMP_MAX` without a session is read in full (dropped, never parsed) and then sent to
/// the login; a larger one is 413 at once. As with the form bodies, no login is needed to make a
/// worker read it: the cost is bounded by the size and `K_WEB_WORKERS`, not by the gate.
#[test]
fn an_upload_is_read_before_the_gate_answers_and_a_larger_one_is_413() {
    let running = protected();
    let json = vec!["Content-Type: application/json".to_owned()];
    let big = " ".repeat(1024 * 1024);
    let read = request(&running, "POST", "/data/import", &json, &big);
    assert_eq!(read.code, 303, "the body was read, then the login asked");
    let over = format!(
        "POST /data/import HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        running.host(),
        nota_core::params::K_IMP_MAX.get() + 1
    );
    let (code, head, body) = answer(connect(running.addr(), over.as_bytes()));
    assert_eq!(code, 413);
    let refused = Seen {
        what: "POST /data/import over the limit".to_owned(),
        code,
        head,
        body: String::from_utf8_lossy(&body).into_owned(),
    };
    clean(&[read, refused], &Allowed::default());
}

/// An observation kept as a test: the request layer reads a body (at most `K_WEB_BODY_MAX`)
/// **before** the gate judges the token, on every route; a larger `Content-Length` is 413 at once.
/// Neither answer holds a secret, and the 401 still comes after the body (no token is needed to
/// make a worker read it: bounded by the size and by `K_WEB_WORKERS`, not by the gate).
#[test]
fn a_body_is_read_before_the_gate_answers_and_a_larger_one_is_413() {
    let running = protected();
    let at_limit = "x".repeat(BODY_MAX);
    let read = request(&running, "POST", "/api/v1/memos", &[], &at_limit);
    assert_eq!(read.code, 401, "the body was read, then the token judged");
    let over = format!(
        "POST /api/v1/memos HTTP/1.1\r\nHost: {}\r\nContent-Length: {}\r\n\r\n",
        running.host(),
        BODY_MAX + 1
    );
    let (code, head, body) = answer(connect(running.addr(), over.as_bytes()));
    assert_eq!(code, 413);
    let refused = Seen {
        what: "POST over the limit".to_owned(),
        code,
        head,
        body: String::from_utf8_lossy(&body).into_owned(),
    };
    clean(&[read, refused], &Allowed::default());
}

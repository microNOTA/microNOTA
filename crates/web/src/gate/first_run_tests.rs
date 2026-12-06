// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The gate before the first password:
//! the route table's answers before and after the password, the API and MCP, the hotspot, the
//! password step's form (its refusals, the session it opens, the race of two first visitors) and
//! the secrecy of what is typed. Over real sockets, through the gate.

use std::fs;
use std::path::Path;
use std::thread;

use nota_core::params::P_AUTH_MIN;

use super::tests::{ap, api, get, login, send, started, with_cookie, Reply, PASSWORD};
use crate::backend::WebBackend;
use crate::fake::FakeBackend;
use crate::http::percent_encode;
use crate::service::tests::{answer, connect, header, Running};

/// A device on the home network that has no page password.
fn blank() -> Running {
    started(FakeBackend::new(3)).0
}

fn form(password: &str, again: &str) -> String {
    format!(
        "password={}&again={}",
        percent_encode(password),
        percent_encode(again)
    )
}

fn set_first(running: &Running, password: &str) -> Reply {
    send(
        running,
        "POST",
        "/setup/password",
        &[],
        &form(password, password),
    )
}

/// Every path of the URL table with an example for the ones that carry an id, and the paths that
/// are asked with a query. `every_route_of_the_table_is_listed` keeps the list whole.
const PATHS: &[&str] = &[
    "/",
    "/settings",
    "/settings/wifi",
    "/settings/device",
    "/settings/network",
    "/settings/network/remove",
    "/settings/zone",
    "/settings/zone/undo",
    "/settings/transcribe",
    "/settings/key",
    "/settings/key/remove",
    "/settings/key/check",
    "/settings/reset",
    "/settings/outlet",
    "/settings/outlet/token",
    "/settings/outlet/token/remove",
    "/settings/outlet/clear",
    "/settings/outlet/test",
    "/settings/outlet/existing",
    "/settings/outlet/undo",
    "/settings/conn",
    "/settings/conn/sync",
    "/settings/conn/1/remind",
    "/settings/conn/1/first",
    "/settings/conn/1/connect",
    "/settings/conn/1/caldav",
    "/settings/conn/2/choose",
    "/settings/conn/2/disconnect",
    "/settings/password",
    "/settings/password/remove",
    "/settings/tokens",
    "/settings/tokens/revoke",
    "/settings/prices",
    "/settings/prices/reset",
    "/settings/vocab",
    "/settings/vocab/remove",
    "/settings/card",
    "/settings/card/on",
    "/settings/card/off",
    "/settings/card/confirm",
    "/settings/card/cancel",
    "/settings/card/adopt",
    "/settings/update",
    "/settings/update/check",
    "/settings/update/channel",
    "/settings/update/install",
    "/settings/update/key",
    "/settings/update/key/remove",
    "/settings/organise",
    "/tx/all",
    "/tx/retry",
    "/org/all",
    "/clock",
    "/status",
    "/data",
    "/data/export",
    "/data/export.tar",
    "/data/import",
    "/data/import/preview",
    "/data/import/apply",
    "/stats",
    "/crashes",
    "/crashes.txt",
    "/setup/join",
    "/projects",
    "/questions",
    "/tasks",
    "/tasks/new",
    "/calendar",
    "/calendar.ics",
    "/events/new",
    "/tags",
    "/r/1",
    "/r/1.wav",
    "/r/1.txt",
    "/r/1/again",
    "/r/1/delete",
    "/e/1",
    "/e/1.ics",
    "/t/1",
    "/p/1",
    "/q/1",
    "/tag/work",
    "/notes",
    "/nothing-here",
    "/login",
    "/logout",
];

/// The paths the URL table's source names (`"/…" … =>` arms), found by reading it.
fn table_arms() -> Vec<String> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/routes");
    let mut files = vec![src.join("../routes.rs"), src.join("agenda.rs")];
    for entry in fs::read_dir(src.join("agenda")).expect("the agenda routes") {
        let path = entry.expect("an entry").path();
        if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
    let mut arms = Vec::new();
    for file in files {
        for line in fs::read_to_string(&file).expect("a source").lines() {
            let line = line.trim_start();
            let Some(rest) = line.strip_prefix("\"/") else {
                continue;
            };
            let Some((path, after)) = rest.split_once('"') else {
                continue;
            };
            if after.contains("=>") || after.starts_with(" if ") {
                arms.push(format!("/{path}"));
            }
        }
    }
    arms
}

#[test]
fn every_route_of_the_table_is_listed() {
    let arms = table_arms();
    assert!(arms.len() > 60, "the scan found the table: {}", arms.len());
    for arm in &arms {
        assert!(
            PATHS.contains(&arm.as_str()) || arm.starts_with("/setup"),
            "{arm} is a route: add it to PATHS"
        );
    }
}

/// The networks and key steps left as they are: the first run is over (a blank fake has a zone).
fn pass_steps(running: &Running, cookie: &str) {
    for path in ["/setup/networks", "/setup/key"] {
        let reply = send(
            running,
            "POST",
            path,
            &[("Cookie", &format!("nota_s={cookie}"))],
            "skip=1",
        );
        assert_eq!(
            (reply.code, reply.header("location")),
            (303, Some("/setup")),
            "{path}"
        );
    }
}

/// `cookie` while its session is open; else a new one (a post of the table may log out or remove the
/// password).
fn session(running: &Running, cookie: String) -> String {
    if running.fake.session_open(&cookie) {
        cookie
    } else if running.fake.password_set() {
        login(running, PASSWORD, None).cookie().expect("a cookie")
    } else {
        set_first(running, PASSWORD).cookie().expect("a cookie")
    }
}

// --- the page ---

#[test]
fn without_a_password_every_path_but_the_step_and_the_assets_answers_the_step() {
    let running = blank();
    for method in ["GET", "POST"] {
        for path in PATHS {
            // an upload is read before the gate answers it: its own test below
            if method == "POST" && *path == "/data/import" {
                continue;
            }
            let reply = send(&running, method, path, &[], "");
            assert_eq!(
                (reply.code, reply.header("location")),
                (303, Some("/setup")),
                "{method} {path}"
            );
            assert!(!reply.text.contains("memo"), "{method} {path}: no page");
        }
    }
    let step = get(&running, "/setup", &[]);
    assert_eq!(step.code, 200);
    assert!(step.text.contains("Step 1 of 4"), "{}", step.text);
    for asset in ["/a/style.css", "/a/app.js", "/favicon.svg"] {
        assert_eq!(get(&running, asset, &[]).code, 200, "{asset}");
    }
}

#[test]
fn an_upload_without_a_password_is_read_and_answered_with_the_step() {
    let running = blank();
    let request = format!(
        "POST /data/import HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}",
        running.host()
    );
    let (code, head, _) = answer(connect(running.addr(), request.as_bytes()));
    assert_eq!(code, 303);
    assert_eq!(header(&head, "location"), Some("/setup"));
}

#[test]
fn after_the_password_every_listed_path_is_the_route_s_own_answer() {
    let running = blank();
    let mut cookie = set_first(&running, PASSWORD).cookie().expect("a cookie");
    pass_steps(&running, &cookie);
    for method in ["GET", "POST"] {
        for path in PATHS {
            // some posts remove the password: the next request starts from a set one again
            cookie = session(&running, cookie);
            let reply = send(
                &running,
                method,
                path,
                &[("Cookie", &format!("nota_s={cookie}"))],
                "",
            );
            assert_ne!(
                reply.header("location"),
                Some("/setup"),
                "{method} {path}: the gate is open"
            );
        }
    }
    cookie = session(&running, cookie);
    assert_eq!(with_cookie(&running, "/", &cookie).code, 200);
    assert_eq!(with_cookie(&running, "/settings", &cookie).code, 200);
    // the password is set: without the cookie the page is the login, as it was
    let page = get(&running, "/", &[]);
    assert_eq!(page.code, 303);
    assert_eq!(page.header("location"), Some("/login?next=%2F"));
}

#[test]
fn a_device_updated_from_a_version_without_a_password_asks_for_it_first() {
    // the zone and a network are saved, as an updated device's are; there is no password
    let fake = FakeBackend::new(3);
    fake.set_zone(Some(
        nota_core::settings::ZoneName::parse("Europe/Berlin").expect("a zone"),
    ));
    let running = started(fake).0;
    assert!(running.fake.settings().zone.is_some());
    let reply = get(&running, "/settings", &[]);
    assert_eq!(
        (reply.code, reply.header("location")),
        (303, Some("/setup"))
    );
    let step = get(&running, "/setup", &[]);
    assert_eq!(step.code, 200);
    assert!(
        step.text.contains("Step 1 of 4"),
        "the password first, whatever else is set"
    );
}

// --- the API and MCP ---

#[test]
fn the_api_and_mcp_answer_403_setup_required_until_the_password_is_set() {
    let running = blank();
    for method in ["GET", "POST", "DELETE"] {
        for path in ["/api", "/api/v1/status", "/api/v1/memos", "/mcp", "/mcp/x"] {
            let reply = send(&running, method, path, &[], "");
            assert_eq!(reply.code, 403, "{method} {path}");
            assert_eq!(reply.text, r#"{"error":"setup required"}"#);
            assert_eq!(reply.header("content-type"), Some("application/json"));
            assert_eq!(reply.header("www-authenticate"), None);
        }
    }
    // a token does not help: none can exist, and none is judged (no lockout either)
    for _ in 0..10 {
        assert_eq!(api(&running, "/api/v1/status", "nota_wrong").code, 403);
    }
    let cookie = set_first(&running, PASSWORD).cookie().expect("a cookie");
    assert_eq!(get(&running, "/api/v1/status", &[]).code, 401, "bearer now");
    let token = running.fake.add_token("laptop").expect("a token");
    assert_eq!(api(&running, "/api/v1/status", &token).code, 200);
    pass_steps(&running, &cookie);
    assert_eq!(with_cookie(&running, "/", &cookie).code, 200);
}

#[test]
fn off_the_home_network_the_api_stays_404_and_the_page_leads_into_the_steps() {
    for setup in [true, false] {
        let running = blank();
        running.fake.set_hotspot(ap(), setup);
        for path in ["/api/v1/status", "/mcp"] {
            assert_eq!(get(&running, path, &[]).code, 404, "{path} setup {setup}");
        }
        for path in ["/", "/settings", "/login", "/setup/join"] {
            let reply = get(&running, path, &[]);
            assert_eq!(
                (reply.code, reply.header("location")),
                (303, Some("/setup")),
                "{path} setup {setup}"
            );
        }
        let step = get(&running, "/setup", &[]);
        assert_eq!(step.code, 200);
        assert!(step.text.contains("Step 1 of 4"));
        let cookie = set_first(&running, PASSWORD).cookie().expect("a cookie");
        pass_steps(&running, &cookie);
        assert_eq!(
            with_cookie(&running, "/", &cookie).code,
            200,
            "setup {setup}"
        );
        assert_eq!(get(&running, "/api/v1/status", &[]).code, 404);
    }
}

// --- the password step ---

#[test]
fn the_step_page_is_a_bare_form_with_no_script() {
    let step = get(&blank(), "/setup", &[]);
    for want in [
        "action=\"/setup/password\"",
        "name=\"password\"",
        "name=\"again\"",
        "type=\"password\"",
        &format!("At least {P_AUTH_MIN} characters."),
    ] {
        assert!(step.text.contains(want), "{want}");
    }
    assert!(!step.text.contains("<script"));
    assert!(
        !step.text.contains("class=\"rail\""),
        "no rail, no device data"
    );
    assert_eq!(step.header("cache-control"), Some("no-store"));
}

#[test]
fn the_first_password_is_set_and_opens_a_session_for_the_next_step() {
    let running = blank();
    let reply = set_first(&running, PASSWORD);
    assert_eq!(
        (reply.code, reply.header("location")),
        (303, Some("/setup"))
    );
    let cookie = reply.cookie().expect("a cookie");
    let line = reply.header("set-cookie").expect("a header");
    assert!(
        line.contains("HttpOnly") && line.contains("SameSite=Strict"),
        "{line}"
    );
    assert!(running.fake.password_set());
    assert!(running.fake.check_password(PASSWORD));
    assert!(running.fake.session_open(&cookie));
    // a blank fake has a zone, so the networks are the next step (their page: `steps_tests`)
    let next = with_cookie(&running, "/setup", &cookie);
    assert_eq!(next.code, 200);
    assert!(next.text.contains("Step 3 of 4"), "{}", next.text);
}

#[test]
fn a_refused_password_is_shown_again_with_the_reason_and_nothing_is_set() {
    let running = blank();
    let wrong = send(
        &running,
        "POST",
        "/setup/password",
        &[],
        &form(PASSWORD, "another"),
    );
    assert_eq!(wrong.code, 400);
    assert!(wrong.text.contains("the two new passwords differ"));
    assert!(wrong.text.contains("Step 1 of 4"));
    let short = send(
        &running,
        "POST",
        "/setup/password",
        &[],
        &form("abc", "abc"),
    );
    assert_eq!(short.code, 400);
    assert!(short
        .text
        .contains(&format!("at least {P_AUTH_MIN} characters")));
    let none = send(&running, "POST", "/setup/password", &[], "");
    assert_eq!(
        none.code, 400,
        "an empty form: the passwords are both missing"
    );
    assert!(!running.fake.password_set());
    for reply in [wrong, short, none] {
        assert_eq!(reply.cookie(), None);
        assert!(!reply.text.contains(PASSWORD));
    }
}

#[test]
fn only_a_post_from_this_page_sets_it() {
    let running = blank();
    let get = get(&running, "/setup/password", &[]);
    assert_eq!(get.code, 405);
    assert_eq!(get.header("allow"), Some("POST"));
    let cross = send(
        &running,
        "POST",
        "/setup/password",
        &[("Origin", "http://evil.example")],
        &form(PASSWORD, PASSWORD),
    );
    assert_eq!(cross.code, 403);
    let site = send(
        &running,
        "POST",
        "/setup/password",
        &[("Sec-Fetch-Site", "cross-site")],
        &form(PASSWORD, PASSWORD),
    );
    assert_eq!(site.code, 403);
    assert!(!running.fake.password_set());
    let own = send(
        &running,
        "POST",
        "/setup/password",
        &[("Sec-Fetch-Site", "same-origin")],
        &form(PASSWORD, PASSWORD),
    );
    assert_eq!(own.code, 303);
    assert!(running.fake.password_set());
}

#[test]
fn a_password_that_is_set_is_never_replaced_through_the_step() {
    let running = blank();
    let cookie = set_first(&running, PASSWORD).cookie().expect("a cookie");
    // without the session the gate sends the post to the login: the route is not reached
    let second = set_first(&running, "an attacker's password");
    assert_eq!(
        (second.code, second.header("location")),
        (303, Some("/login"))
    );
    assert!(running.fake.check_password(PASSWORD));
    // with the session (a double click) the post is answered with the step, and changes nothing
    let again = send(
        &running,
        "POST",
        "/setup/password",
        &[("Cookie", &format!("nota_s={cookie}"))],
        &form("a different password", "a different password"),
    );
    assert_eq!(
        (again.code, again.header("location")),
        (303, Some("/setup"))
    );
    assert!(running.fake.check_password(PASSWORD));
}

#[test]
fn two_first_visitors_at_once_leave_one_password_and_one_winner() {
    for round in 0..8 {
        let running = blank();
        let first = format!("first visitor {round}");
        let second = format!("second visitor {round}");
        let (a, b) = thread::scope(|scope| {
            let a = scope.spawn(|| set_first(&running, &first));
            let b = scope.spawn(|| set_first(&running, &second));
            (a.join().expect("a"), b.join().expect("b"))
        });
        let winners = [&a, &b].iter().filter(|r| r.cookie().is_some()).count();
        assert_eq!(winners, 1, "round {round}: {} {}", a.code, b.code);
        let (won, lost) = if a.cookie().is_some() {
            (&first, &b)
        } else {
            (&second, &a)
        };
        assert!(running.fake.check_password(won), "round {round}");
        // in the turn: the password is set already; just after: the page asks for the login
        let went = lost.header("location");
        assert!(went == Some("/") || went == Some("/login"), "{went:?}");
    }
}

#[test]
fn an_unreadable_password_is_not_a_missing_one() {
    let running = blank();
    running.fake.load_auth_unreadable();
    for (method, path) in [("GET", "/"), ("GET", "/setup"), ("POST", "/setup/password")] {
        let reply = send(&running, method, path, &[], &form(PASSWORD, PASSWORD));
        assert_eq!(reply.code, 503, "{method} {path}");
        assert!(reply.text.contains("Page closed"));
    }
    assert!(!running.fake.password_set(), "nothing was set over it");
    assert_eq!(
        get(&running, "/api/v1/status", &[]).code,
        401,
        "no tokens, no setup"
    );
}

#[test]
fn the_step_counts_as_a_visitor() {
    let running = blank();
    let before = running.activity.requests();
    get(&running, "/setup", &[]);
    get(&running, "/", &[]);
    assert_eq!(running.activity.requests(), before + 2);
}

// --- secrecy ---

#[test]
fn what_is_typed_in_the_step_is_in_no_answer_but_the_cookie_header() {
    const MARK: &str = "MARKFIRST-5e1c unique phrase";
    let running = blank();
    let bodies = [
        send(
            &running,
            "POST",
            "/setup/password",
            &[],
            &form(MARK, "MARKSECOND-9a"),
        ),
        send(
            &running,
            "POST",
            "/setup/password",
            &[],
            &form("MKS-1", "MKS-1"),
        ),
        send(
            &running,
            "POST",
            "/setup/password",
            &[("Origin", "http://evil.example")],
            &form(MARK, MARK),
        ),
        get(&running, "/setup", &[]),
        set_first(&running, MARK),
        set_first(&running, "MARKLATE-77 other"),
        get(&running, "/setup", &[]),
        get(&running, "/", &[]),
    ];
    let cookie = bodies[4].cookie().expect("the session");
    let secrets = [MARK, "MARKFIRST", "MARKSECOND", "MKS-1", "MARKLATE", "5e1c"];
    for reply in &bodies {
        for secret in secrets {
            assert!(!reply.text.contains(secret), "{secret} in {}", reply.text);
            let head = reply.head.replace(&format!("nota_s={cookie}"), "");
            assert!(!head.contains(secret), "{secret} in {head}");
        }
    }
    // the stored form is a hash: the settings hold no clear text either
    assert!(!format!("{:?}", running.fake.settings()).contains("MARKFIRST"));
}

#[test]
fn the_developer_tools_fake_is_a_ready_device_with_an_open_gate() {
    let running = crate::service::tests::run(FakeBackend::new(3), |s| s.with_open_gate());
    assert_eq!(get(&running, "/", &[]).code, 200);
    assert_eq!(
        get(&running, "/api/v1/status", &[]).code,
        401,
        "tokens still apply"
    );
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The gate over real sockets: the API's token, setup mode, the
//! login and its lockout, the logout, a password change, the closed page and the cookie rules.

use std::io::Write;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use nota_core::params::{P_AUTH_LOCK, P_AUTH_TRIES};
use nota_core::settings::Secret;
use nota_core::web::ApInfo;

use crate::backend::WebBackend;
use crate::fake::FakeBackend;
use crate::service::tests::{answer, connect, header, run, Running};

pub(super) const PASSWORD: &str = "correct horse battery";
const TOKEN_URL: &str = "/api/v1/status";
const LOCK_MS: u64 = P_AUTH_LOCK.get();

/// The gate's clock, moved by hand.
pub(super) type Clock = Arc<AtomicU64>;

pub(super) struct Reply {
    pub(super) code: u16,
    pub(super) head: String,
    pub(super) text: String,
}

impl Reply {
    pub(super) fn header(&self, name: &str) -> Option<&str> {
        header(&self.head, name)
    }

    pub(super) fn cookie(&self) -> Option<String> {
        let line = self.header("set-cookie")?;
        let value = line.strip_prefix("nota_s=")?.split(';').next()?;
        Some(value.to_string())
    }
}

pub(super) fn ap() -> ApInfo {
    ApInfo {
        ssid: "NOTA-3F2A".to_string(),
        pass: Secret::new("hotspotpass1".to_string()),
        addr: Ipv4Addr::new(192, 168, 4, 1),
    }
}

/// A device on the home network with a page password and one API token.
fn protected() -> (Running, Clock, String) {
    let fake = FakeBackend::new(3);
    fake.set_password(PASSWORD).expect("password set");
    let token = fake.add_token("laptop").expect("token made");
    let (running, clock) = started(fake);
    (running, clock, token)
}

pub(super) fn started(fake: FakeBackend) -> (Running, Clock) {
    let clock = Clock::default();
    let read = Arc::clone(&clock);
    let running = run(fake, move |service| {
        service.with_clock(move || nota_core::time::Millis::new(read.load(Ordering::SeqCst)))
    });
    (running, clock)
}

pub(super) fn send(
    running: &Running,
    method: &str,
    target: &str,
    extra: &[(&str, &str)],
    body: &str,
) -> Reply {
    let mut request = format!("{method} {target} HTTP/1.1\r\nHost: {}\r\n", running.host());
    for (name, value) in extra {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str(&format!(
        "Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    ));
    let mut stream = connect(running.addr(), request.as_bytes());
    stream.flush().expect("flushed");
    let (code, head, body) = answer(stream);
    Reply {
        code,
        head,
        text: String::from_utf8_lossy(&body).into_owned(),
    }
}

pub(super) fn get(running: &Running, target: &str, extra: &[(&str, &str)]) -> Reply {
    send(running, "GET", target, extra, "")
}

fn bearer(token: &str) -> [(&'static str, String); 1] {
    [("Authorization", format!("Bearer {token}"))]
}

pub(super) fn api(running: &Running, target: &str, token: &str) -> Reply {
    let [(name, value)] = bearer(token);
    get(running, target, &[(name, value.as_str())])
}

pub(super) fn login(running: &Running, password: &str, next: Option<&str>) -> Reply {
    let mut body = format!("password={}", crate::http::percent_encode(password));
    if let Some(next) = next {
        body.push_str(&format!("&next={}", crate::http::percent_encode(next)));
    }
    send(running, "POST", "/login", &[], &body)
}

fn logged_in(running: &Running) -> String {
    login(running, PASSWORD, None).cookie().expect("a cookie")
}

pub(super) fn with_cookie(running: &Running, target: &str, cookie: &str) -> Reply {
    get(running, target, &[("Cookie", &format!("nota_s={cookie}"))])
}

fn is_json(reply: &Reply, body: &str) -> bool {
    reply.header("content-type") == Some("application/json") && reply.text == body
}

// --- the API ---

#[test]
fn an_api_request_without_a_valid_token_is_401_with_the_bearer_challenge() {
    let (running, _, token) = protected();
    for attempt in [
        get(&running, TOKEN_URL, &[]),
        api(&running, TOKEN_URL, "nota_wrong"),
        get(&running, "/mcp", &[("Authorization", "Basic dXNlcjpwdw==")]),
        get(&running, "/api", &[("Authorization", "Bearer")]),
    ] {
        assert_eq!(attempt.code, 401, "{}", attempt.head);
        assert_eq!(attempt.header("www-authenticate"), Some("Bearer"));
        assert!(is_json(&attempt, r#"{"error":"unauthorised"}"#));
    }
    // the right token passes the gate and the API answers
    let passed = api(&running, TOKEN_URL, &token);
    assert_eq!(passed.code, 200);
    assert_eq!(passed.header("content-type"), Some("application/json"));
    let scheme = get(
        &running,
        TOKEN_URL,
        &[("Authorization", &format!("bEaReR {token}"))],
    );
    assert_eq!(scheme.code, 200, "the scheme is case-insensitive");
}

#[test]
fn five_wrong_tokens_are_401_and_the_sixth_try_waits_p_auth_lock() {
    let (running, clock, token) = protected();
    for n in 1..=P_AUTH_TRIES {
        let reply = api(&running, TOKEN_URL, "nota_wrong");
        assert_eq!(
            reply.code,
            if n < P_AUTH_TRIES { 401 } else { 429 },
            "try {n}"
        );
    }
    let sixth = api(&running, TOKEN_URL, "nota_wrong");
    assert_eq!(sixth.code, 429);
    assert_eq!(sixth.header("retry-after"), Some("300"));
    assert!(is_json(&sixth, r#"{"error":"locked"}"#));
    // not even the right token gets in while the wait lasts, and a try without one is refused too
    assert_eq!(api(&running, TOKEN_URL, &token).code, 429);
    assert_eq!(get(&running, TOKEN_URL, &[]).code, 429);
    clock.store(LOCK_MS - 1, Ordering::SeqCst);
    let late = api(&running, TOKEN_URL, &token);
    assert_eq!(late.code, 429);
    assert_eq!(late.header("retry-after"), Some("1"));
    clock.store(LOCK_MS, Ordering::SeqCst);
    assert_eq!(
        api(&running, TOKEN_URL, &token).code,
        200,
        "the wait is over"
    );
}

#[test]
fn a_failure_after_the_wait_starts_it_again_and_a_success_resets_the_count() {
    let (running, clock, token) = protected();
    for _ in 0..P_AUTH_TRIES {
        api(&running, TOKEN_URL, "nota_wrong");
    }
    clock.store(LOCK_MS, Ordering::SeqCst);
    assert_eq!(
        api(&running, TOKEN_URL, "nota_wrong").code,
        429,
        "one more starts it again"
    );
    assert_eq!(api(&running, TOKEN_URL, &token).code, 429);
    clock.store(2 * LOCK_MS, Ordering::SeqCst);
    assert_eq!(api(&running, TOKEN_URL, &token).code, 200);
    // the count started over: P_AUTH_TRIES - 1 failures are free again
    for _ in 1..P_AUTH_TRIES {
        assert_eq!(api(&running, TOKEN_URL, "nota_wrong").code, 401);
    }
    assert_eq!(api(&running, TOKEN_URL, &token).code, 200);
    for _ in 1..P_AUTH_TRIES {
        assert_eq!(api(&running, TOKEN_URL, "nota_wrong").code, 401);
    }
}

#[test]
fn requests_without_a_token_never_count_as_failures() {
    let (running, _, token) = protected();
    for _ in 0..(2 * P_AUTH_TRIES) {
        assert_eq!(get(&running, TOKEN_URL, &[]).code, 401);
    }
    assert_eq!(api(&running, TOKEN_URL, &token).code, 200);
}

#[test]
fn the_api_lockout_and_the_login_lockout_are_apart() {
    let (running, _, token) = protected();
    for _ in 0..P_AUTH_TRIES {
        login(&running, "wrong password!", None);
    }
    assert_eq!(login(&running, PASSWORD, None).code, 429);
    assert_eq!(
        api(&running, TOKEN_URL, &token).code,
        200,
        "tokens are not locked"
    );
    for _ in 0..P_AUTH_TRIES {
        api(&running, TOKEN_URL, "nota_wrong");
    }
    assert_eq!(api(&running, TOKEN_URL, &token).code, 429);
}

#[test]
fn an_api_request_counts_as_a_visitor() {
    let (running, _, _) = protected();
    let before = running.activity.requests();
    get(&running, TOKEN_URL, &[]);
    get(&running, "/mcp", &[]);
    assert_eq!(running.activity.requests(), before + 2);
}

// --- the hotspot and setup mode ---

#[test]
fn on_the_hotspot_fallback_the_api_is_404_before_any_token_and_the_page_asks_for_the_password() {
    let (running, _, token) = protected();
    running.fake.set_hotspot(ap(), false);
    for target in [TOKEN_URL, "/mcp", "/api"] {
        let reply = api(&running, target, &token);
        assert_eq!(reply.code, 404, "{target}");
        assert_eq!(reply.header("www-authenticate"), None);
        assert!(reply.text.contains("nothing at this address"), "{target}");
    }
    // no token was judged: wrong ones neither fail nor lock
    for _ in 0..(2 * P_AUTH_TRIES) {
        assert_eq!(api(&running, TOKEN_URL, "nota_wrong").code, 404);
    }
    let page = get(&running, "/", &[]);
    assert_eq!(page.code, 303);
    assert_eq!(page.header("location"), Some("/login?next=%2F"));
    let form = get(&running, "/login", &[]);
    assert_eq!(form.code, 200);
    assert!(form.text.contains("name=\"password\""));
    let cookie = logged_in(&running);
    assert_eq!(with_cookie(&running, "/", &cookie).code, 200);
}

#[test]
fn in_setup_mode_no_password_applies_and_the_api_is_off() {
    let (running, _, token) = protected();
    running.fake.set_hotspot(ap(), true);
    assert_eq!(get(&running, "/", &[]).code, 200);
    assert_eq!(get(&running, "/settings", &[]).code, 200);
    assert_eq!(api(&running, TOKEN_URL, &token).code, 404);
    let login_page = get(&running, "/login", &[]);
    assert_eq!(
        (login_page.code, login_page.header("location")),
        (303, Some("/"))
    );
    assert_eq!(send(&running, "POST", "/logout", &[], "").code, 303);
}

// --- the page ---

#[test]
fn with_a_password_every_page_and_post_goes_to_the_login_but_the_assets_pass() {
    let (running, _, _) = protected();
    let reply = get(&running, "/settings?msg=x", &[]);
    assert_eq!(reply.code, 303);
    assert_eq!(
        reply.header("location"),
        Some("/login?next=%2Fsettings%3Fmsg%3Dx")
    );
    assert!(!reply.text.contains("settings"), "nothing of the page");
    for target in ["/r/1", "/r/1.wav", "/tasks", "/status", "/calendar"] {
        assert_eq!(get(&running, target, &[]).code, 303, "{target}");
    }
    let post = send(&running, "POST", "/settings/outlet/token/remove", &[], "");
    assert_eq!((post.code, post.header("location")), (303, Some("/login")));
    assert!(
        running.fake.outlet_ops().is_empty(),
        "the post did not reach the route"
    );
    for target in [
        "/a/style.css",
        "/a/app.js",
        "/a/more.css",
        "/favicon.svg",
        "/logo.svg",
    ] {
        assert_eq!(get(&running, target, &[]).code, 200, "{target}");
    }
}

/// The page a provider's sign-in comes back to is open (a navigation from another site brings no
/// login cookie, and it changes nothing and holds nothing); the post that carries the code and the
/// paste are behind the password, and the sign-in's state is not touched by a visitor without the
/// session.
#[test]
#[cfg(all(feature = "microsoft-connector", feature = "google-connector"))]
fn the_back_page_is_open_and_the_posts_that_carry_the_code_are_not() {
    let (running, _, _) = protected();
    let reply = get(
        &running,
        "/connect/back?code=MARKCODE&state=S.nota.local",
        &[],
    );
    assert_eq!(reply.code, 200);
    assert!(!reply.text.contains("MARKCODE"));
    assert_eq!(send(&running, "HEAD", "/connect/back", &[], "").code, 200);
    for target in ["/connect/finish", "/connect/paste"] {
        let post = send(&running, "POST", target, &[], "state=S&code=MARKCODE");
        assert_eq!(
            (post.code, post.header("location")),
            (303, Some("/login")),
            "{target}"
        );
        assert_eq!(get(&running, target, &[]).code, 303, "{target}");
    }
    assert!(running.fake.conn_redeems().is_empty());
    let cookie = logged_in(&running);
    let post = send(
        &running,
        "POST",
        "/connect/finish",
        &[
            ("Cookie", &format!("nota_s={cookie}")),
            ("Sec-Fetch-Site", "same-origin"),
        ],
        "state=S&code=MARKCODE",
    );
    assert_eq!(post.code, 303);
    assert_ne!(
        post.header("location"),
        Some("/login"),
        "the session reaches the route"
    );
}

/// The crash records and their download are behind the password,
/// as every page is; a visitor without the session gets the login and none of the records.
#[test]
fn the_crash_records_and_their_download_are_behind_the_password() {
    let (running, _, _) = protected();
    let mut records = nota_core::crash::Records::new();
    records.push(nota_core::crash::Record::new(
        Some(nota_core::time::UnixSecs::new(1_792_000_000)),
        "9.8.7-marked",
        nota_core::crash::Reason::Panic,
        Some(nota_core::crash::Location::new(
            "crates/marked/src/lib.rs",
            77,
        )),
        &[0x4200_5a5a],
    ));
    running.fake.set_crash_blob(Some(records.encode()));
    let marks = ["9.8.7-marked", "crates/marked", "42005a5a"];
    let cookie = logged_in(&running);
    for path in ["/crashes", "/crashes.txt"] {
        let closed = get(&running, path, &[]);
        assert_eq!(closed.code, 303, "{path}");
        assert!(
            closed
                .header("location")
                .is_some_and(|l| l.starts_with("/login")),
            "{path}"
        );
        for mark in marks {
            assert!(
                !closed.head.contains(mark) && !closed.text.contains(mark),
                "{mark} reached a visitor without a session at {path}"
            );
        }
        let open = with_cookie(&running, path, &cookie);
        assert_eq!(open.code, 200, "{path}");
        for mark in marks {
            assert!(open.text.contains(mark), "control: {mark} at {path}");
        }
    }
}

/// The owner's key pages and posts are behind the password; a visitor without the session gets the
/// login and **nothing is stored or removed**; with the session the key is stored and removed.
#[test]
fn the_owners_key_pages_and_posts_are_behind_the_password() {
    let (running, _, _) = protected();
    running.fake.set_open_device();
    let key = include_str!("../../../core/tests/fixtures/sig/key1.pub.pem");
    let body = format!("pem={}&confirm=1", crate::http::percent_encode(key));
    let cookie = logged_in(&running);
    let session = [
        ("Cookie", format!("nota_s={cookie}")),
        ("Sec-Fetch-Site", "same-origin".to_string()),
    ];
    let session: Vec<(&str, &str)> = session.iter().map(|(n, v)| (*n, v.as_str())).collect();
    let same_site = [("Sec-Fetch-Site", "same-origin")];
    let to_login = |answer: &Reply, path: &str| {
        assert_eq!(answer.code, 303, "{path}");
        assert!(
            answer
                .header("location")
                .is_some_and(|l| l.starts_with("/login")),
            "{path}"
        );
    };
    for path in ["/settings/update/key", "/settings/update/key/remove"] {
        to_login(&get(&running, path, &[]), path);
    }
    to_login(
        &send(&running, "POST", "/settings/update/key", &same_site, &body),
        "post",
    );
    assert_eq!(running.fake.owner_key(), None, "the key needs the session");
    let stored = send(&running, "POST", "/settings/update/key", &session, &body);
    assert_eq!(stored.code, 303);
    assert!(running.fake.owner_key().is_some());
    to_login(
        &send(
            &running,
            "POST",
            "/settings/update/key/remove",
            &same_site,
            "confirm=1",
        ),
        "remove",
    );
    assert!(
        running.fake.owner_key().is_some(),
        "the removal needs it too"
    );
    send(
        &running,
        "POST",
        "/settings/update/key/remove",
        &session,
        "confirm=1",
    );
    assert_eq!(running.fake.owner_key(), None);
}

/// The Updates section, Check now, the channel, the question and the install are behind the
/// password; a visitor without the session gets the login, none of the section, and **no request
/// reaches the update**; with the session each of them is the route's own answer.
#[test]
fn the_update_section_and_its_posts_are_behind_the_password() {
    use crate::backend::{UpdateStart, UpdateView};
    use nota_core::params::UpdateChannel;
    use nota_core::update::manifest::releases::{Asset, Release};
    use nota_core::update::version::Version;
    let (running, _, _) = protected();
    let v = |text: &str| Version::parse(text).expect("a version");
    let asset = |url: &str| Asset {
        url: url.to_string(),
        size: 10,
    };
    running.fake.set_update_view(Some(UpdateView {
        running: v("0.2.0"),
        updater: Some(1),
        channel: UpdateChannel::Stable,
        look: None,
        result: None,
        offered: None,
        card: None,
        failed: Vec::new(),
        previous: Some(v("0.1.0-marked")),
        releases: vec![Release {
            tag: "v0.3.0".to_string(),
            version: v("0.3.0"),
            name: Some("marked-name".to_string()),
            prerelease: false,
            published: None,
            notes_url: None,
            manifest: asset("https://assets.invalid/m"),
            firmware: asset("https://assets.invalid/f"),
        }],
    }));
    let marks = ["marked-name", "0.1.0-marked", "Versions you can install"];
    let cookie = logged_in(&running);
    let session = [
        ("Cookie", format!("nota_s={cookie}")),
        ("Sec-Fetch-Site", "same-origin".to_string()),
    ];
    let session: Vec<(&str, &str)> = session.iter().map(|(n, v)| (*n, v.as_str())).collect();
    let same_site = [("Sec-Fetch-Site", "same-origin")];
    for path in [
        "/settings/update",
        "/settings/update/install?from=release&version=0.3.0",
        "/settings/update/install?from=previous",
    ] {
        let closed = get(&running, path, &[]);
        assert_eq!(closed.code, 303, "{path}");
        assert!(
            closed
                .header("location")
                .is_some_and(|l| l.starts_with("/login")),
            "{path}"
        );
        for mark in marks {
            assert!(
                !closed.head.contains(mark) && !closed.text.contains(mark),
                "{mark} reached a visitor without a session at {path}"
            );
        }
        let open = with_cookie(&running, path, &cookie);
        assert_eq!(open.code, 200, "{path}");
        assert!(
            ["marked-name", "0.1.0-marked", "0.3.0"]
                .iter()
                .any(|mark| open.text.contains(mark)),
            "control: {path}"
        );
    }
    running.fake.set_update_pick(Ok(()));
    let posts = [
        ("/settings/update/check", ""),
        ("/settings/update/channel", "channel=preview"),
        (
            "/settings/update/install",
            "from=release&version=0.3.0&confirm=1",
        ),
        ("/settings/update/install", "from=previous&confirm=1"),
    ];
    for (path, body) in posts {
        let closed = send(&running, "POST", path, &same_site, body);
        assert_eq!(closed.code, 303, "{path}");
        assert!(
            closed
                .header("location")
                .is_some_and(|l| l.starts_with("/login")),
            "{path}"
        );
    }
    assert_eq!(
        running.fake.update_checks(),
        0,
        "Check now needs the session"
    );
    assert!(
        running.fake.update_channels().is_empty(),
        "the channel needs the session"
    );
    assert!(
        running.fake.update_starts().is_empty(),
        "an install needs the session"
    );
    for (path, body) in posts {
        let open = send(&running, "POST", path, &session, body);
        assert_eq!(open.code, 303, "{path}");
        assert!(
            open.header("location")
                .is_some_and(|l| l.starts_with("/settings/update")),
            "{path}"
        );
    }
    assert_eq!(running.fake.update_checks(), 1);
    assert_eq!(running.fake.update_channels(), [UpdateChannel::Preview]);
    assert_eq!(
        running.fake.update_starts(),
        [UpdateStart::Release(v("0.3.0")), UpdateStart::Previous]
    );
}

/// The Card section, its questions and every step of the switch are behind the password; a visitor
/// without the session gets the login, none of the section, and **no ask reaches the device** (no
/// code is made); with the session each
/// is the route's own answer, and the code is in the one answer that shows it.
#[test]
fn the_card_section_and_its_switch_are_behind_the_password() {
    use nota_core::cardcrypt::{CardAsk, CardFormat};
    let (running, _, _) = protected();
    running.fake.set_card_encrypted(false);
    let cookie = logged_in(&running);
    let session = [
        ("Cookie", format!("nota_s={cookie}")),
        ("Sec-Fetch-Site", "same-origin".to_string()),
    ];
    let session: Vec<(&str, &str)> = session.iter().map(|(n, v)| (*n, v.as_str())).collect();
    let same_site = [("Sec-Fetch-Site", "same-origin")];
    let code = running.fake.card_code_text();
    for path in ["/settings/card", "/settings/card/on", "/settings/card/off"] {
        let closed = get(&running, path, &[]);
        assert_eq!(closed.code, 303, "{path}");
        assert!(!closed.text.contains(&code), "{path}");
    }
    let posts = [
        ("/settings/card/on", "confirm=1"),
        ("/settings/card/confirm", "tail=ABCDEFG"),
        ("/settings/card/cancel", ""),
        ("/settings/card/adopt", "code=ABCD"),
        ("/settings/card/off", "confirm=1"),
    ];
    for (path, body) in posts {
        let closed = send(&running, "POST", path, &same_site, body);
        assert_eq!(closed.code, 303, "{path}");
        assert!(
            closed
                .header("location")
                .is_some_and(|l| l.starts_with("/login")),
            "{path}"
        );
        assert!(!closed.text.contains(&code), "{path}");
    }
    assert!(
        running.fake.card_asks().is_empty(),
        "the switch needs the session"
    );
    assert!(!running.fake.card_pending(), "and no code was made");
    let section = get(&running, "/settings/card", &session);
    assert_eq!(section.code, 200);
    assert!(section.text.contains(crate::pages::strings::CARD_STATE_OFF));
    let shown = send(&running, "POST", "/settings/card/on", &session, "confirm=1");
    assert_eq!(shown.code, 200);
    assert!(
        shown.text.contains(&code),
        "control: with the session the code is shown"
    );
    assert_eq!(
        running.fake.card_asks(),
        [CardAsk::Begin(CardFormat::Encrypted)]
    );
}

#[test]
fn the_login_form_has_no_rail_no_script_and_no_device_data() {
    let (running, _, _) = protected();
    let form = get(&running, "/login?next=%2Ftasks", &[]);
    assert_eq!(form.code, 200);
    assert_eq!(
        form.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert!(form
        .text
        .contains("<form method=\"post\" action=\"/login\""));
    assert!(form.text.contains("type=\"password\""));
    assert!(form.text.contains("name=\"next\" value=\"/tasks\""));
    for absent in [
        "<script",
        "class=\"rail\"",
        "class=\"hdr\"",
        "battery",
        "memos",
    ] {
        assert!(!form.text.contains(absent), "{absent}");
    }
}

#[test]
fn a_wrong_password_is_401_and_a_right_one_sets_the_cookie_and_goes_on() {
    let (running, _, _) = protected();
    let wrong = login(&running, "not the password", None);
    assert_eq!(wrong.code, 401);
    assert_eq!(wrong.cookie(), None);
    assert!(wrong.text.contains("That password is not right."));
    assert!(
        !wrong.text.contains("not the password"),
        "the form never echoes it"
    );

    let right = login(&running, PASSWORD, Some("/status"));
    assert_eq!(right.code, 303);
    assert_eq!(right.header("location"), Some("/status"));
    let cookie = right.cookie().expect("cookie");
    assert_eq!(cookie.len(), 32);
    assert!(cookie
        .bytes()
        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    assert_eq!(
        right.header("set-cookie"),
        Some(format!("nota_s={cookie}; HttpOnly; SameSite=Strict; Path=/").as_str())
    );
    assert_eq!(with_cookie(&running, "/", &cookie).code, 200);
    assert_eq!(
        with_cookie(&running, "/login", &cookie).code,
        303,
        "already in"
    );
    // a page never holds the cookie
    for target in ["/", "/settings", "/status"] {
        assert!(
            !with_cookie(&running, target, &cookie)
                .text
                .contains(&cookie),
            "{target}"
        );
    }
}

#[test]
fn only_an_open_cookie_passes() {
    let (running, _, _) = protected();
    let cookie = logged_in(&running);
    let mut flipped = cookie.clone().into_bytes();
    flipped[0] = if flipped[0] == b'0' { b'1' } else { b'0' };
    let flipped = String::from_utf8(flipped).expect("hex");
    for bad in [
        flipped.as_str(),
        "",
        "nota",
        &cookie[..31],
        &cookie.to_uppercase(),
    ] {
        assert_eq!(with_cookie(&running, "/", bad).code, 303, "{bad:?}");
    }
    // the cookie among others, and other names do not count
    let among = format!("a=b; nota_s={cookie}; c=d");
    assert_eq!(get(&running, "/", &[("Cookie", &among)]).code, 200);
    let other_name = format!("xnota_s={cookie}");
    assert_eq!(get(&running, "/", &[("Cookie", &other_name)]).code, 303);
    assert_ne!(logged_in(&running), cookie, "every login is a new session");
    assert_eq!(
        with_cookie(&running, "/", &cookie).code,
        200,
        "and the old one stays open"
    );
}

#[test]
fn next_names_a_path_on_the_device_and_nothing_else() {
    let (running, _, _) = protected();
    for (next, expect) in [
        ("/tasks?x=1", "/tasks?x=1"),
        ("//evil.example/", "/"),
        ("http://evil.example/", "/"),
        ("/\\evil.example", "/"),
        ("/login", "/"),
        ("tasks", "/"),
    ] {
        let reply = login(&running, PASSWORD, Some(next));
        assert_eq!(reply.header("location"), Some(expect), "{next}");
    }
}

#[test]
fn five_wrong_passwords_lock_the_login_and_the_form_says_until_when() {
    let (running, clock, _) = protected();
    for n in 1..P_AUTH_TRIES {
        assert_eq!(
            login(&running, "wrong password!", None).code,
            401,
            "try {n}"
        );
    }
    let locked = login(&running, "wrong password!", None);
    assert_eq!(locked.code, 429);
    assert_eq!(locked.header("retry-after"), Some("300"));
    // 12:13 UTC on 2026-10-21 is 14:13 in Berlin; the wait ends at 14:18
    assert!(
        locked.text.contains("Try again after 14:18."),
        "{}",
        locked.text
    );
    // the right password is refused too, with no cookie, and does not move the wait
    clock.store(LOCK_MS - 1, Ordering::SeqCst);
    let refused = login(&running, PASSWORD, None);
    assert_eq!((refused.code, refused.cookie()), (429, None));
    assert_eq!(
        get(&running, "/login", &[]).code,
        200,
        "the form can be read meanwhile"
    );
    clock.store(LOCK_MS, Ordering::SeqCst);
    assert_eq!(login(&running, PASSWORD, None).code, 303);
}

#[test]
fn without_a_clock_the_wait_is_in_minutes() {
    let (running, _, _) = protected();
    running.fake.set_clock_state(None);
    for _ in 0..P_AUTH_TRIES {
        login(&running, "wrong password!", None);
    }
    let locked = login(&running, "wrong password!", None);
    assert!(
        locked.text.contains("Try again in 5 minutes."),
        "{}",
        locked.text
    );
}

#[test]
fn a_correct_login_resets_the_count() {
    let (running, _, _) = protected();
    for _ in 1..P_AUTH_TRIES {
        assert_eq!(login(&running, "wrong password!", None).code, 401);
    }
    assert_eq!(login(&running, PASSWORD, None).code, 303);
    for _ in 1..P_AUTH_TRIES {
        assert_eq!(login(&running, "wrong password!", None).code, 401);
    }
}

#[test]
fn a_login_from_another_site_is_refused_and_not_counted() {
    let (running, _, _) = protected();
    let body = format!("password={}", crate::http::percent_encode(PASSWORD));
    for extra in [
        ("Origin", "http://evil.example"),
        ("Sec-Fetch-Site", "cross-site"),
    ] {
        let reply = send(&running, "POST", "/login", &[extra], &body);
        assert_eq!((reply.code, reply.cookie()), (403, None), "{extra:?}");
    }
    let wrong = "password=nope";
    for _ in 0..(2 * P_AUTH_TRIES) {
        let reply = send(
            &running,
            "POST",
            "/login",
            &[("Origin", "http://evil.example")],
            wrong,
        );
        assert_eq!(reply.code, 403);
    }
    assert_eq!(
        login(&running, PASSWORD, None).code,
        303,
        "no failure was counted"
    );
    assert_eq!(send(&running, "PUT", "/login", &[], "").code, 405);
}

#[test]
fn a_logout_ends_the_session_and_clears_the_cookie() {
    let (running, _, _) = protected();
    let cookie = logged_in(&running);
    let other = logged_in(&running);
    let cross = send(
        &running,
        "POST",
        "/logout",
        &[
            ("Cookie", &format!("nota_s={cookie}")),
            ("Sec-Fetch-Site", "cross-site"),
        ],
        "",
    );
    assert_eq!(cross.code, 403);
    assert_eq!(
        with_cookie(&running, "/", &cookie).code,
        200,
        "the session stays"
    );
    assert_eq!(
        get(
            &running,
            "/logout",
            &[("Cookie", &format!("nota_s={cookie}"))]
        )
        .code,
        405
    );

    let out = send(
        &running,
        "POST",
        "/logout",
        &[("Cookie", &format!("nota_s={cookie}"))],
        "",
    );
    assert_eq!((out.code, out.header("location")), (303, Some("/login")));
    assert_eq!(
        out.header("set-cookie"),
        Some("nota_s=; Max-Age=0; HttpOnly; SameSite=Strict; Path=/")
    );
    assert_eq!(with_cookie(&running, "/", &cookie).code, 303);
    assert_eq!(
        with_cookie(&running, "/", &other).code,
        200,
        "another browser stays in"
    );
    assert_eq!(
        send(&running, "POST", "/logout", &[], "").code,
        303,
        "also when not logged in"
    );
}

#[test]
fn changing_or_removing_the_password_ends_every_session() {
    let (running, _, token) = protected();
    let cookie = logged_in(&running);
    running
        .fake
        .set_password("another long password")
        .expect("changed");
    assert_eq!(with_cookie(&running, "/", &cookie).code, 303);
    assert_eq!(
        login(&running, PASSWORD, None).code,
        401,
        "the old password is gone"
    );
    let fresh = login(&running, "another long password", None)
        .cookie()
        .expect("cookie");
    assert_eq!(with_cookie(&running, "/", &fresh).code, 200);

    running.fake.remove_password().expect("removed");
    let after = with_cookie(&running, "/", &fresh);
    assert_eq!(
        (after.code, after.header("location")),
        (303, Some("/setup")),
        "no password: the page is the password step again"
    );
    assert_eq!(
        api(&running, TOKEN_URL, &token).code,
        403,
        "and the tokens went with it"
    );
    running.fake.set_password(PASSWORD).expect("set again");
    assert_eq!(
        with_cookie(&running, "/", &fresh).code,
        303,
        "an old session does not come back"
    );
}

// --- a password that cannot be read ---

#[test]
fn an_unreadable_password_keeps_the_page_closed_and_the_api_without_tokens() {
    let (running, _, token) = protected();
    running.fake.load_auth_unreadable();
    let page = get(&running, "/", &[]);
    assert_eq!(page.code, 503);
    assert!(page.text.contains("Page closed"));
    for target in ["/settings", "/login", "/r/1.wav"] {
        assert_eq!(get(&running, target, &[]).code, 503, "{target}");
    }
    assert_eq!(
        send(&running, "POST", "/settings/outlet", &[], "on=1").code,
        503
    );
    assert_eq!(get(&running, "/a/style.css", &[]).code, 200, "assets stay");
    assert_eq!(api(&running, TOKEN_URL, &token).code, 401);
    // setup mode has no password to read
    running.fake.set_hotspot(ap(), true);
    assert_eq!(get(&running, "/", &[]).code, 200);
}

/// With no provider that signs in on its own page, the back page is not open: it asks for the login like every other path.
#[test]
#[cfg(not(any(feature = "microsoft-connector", feature = "google-connector")))]
fn the_back_page_is_not_open_when_no_provider_is_offered() {
    let (running, _, _) = protected();
    let reply = get(&running, "/connect/back", &[]);
    assert_eq!(reply.code, 303);
    assert!(reply
        .header("location")
        .is_some_and(|l| l.starts_with("/login")));
}

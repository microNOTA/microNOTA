// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The first run's steps after the password:
//! the order, what each page offers, what each post does and refuses, the walk of the page
//! session, the `setup.done` mark and the secrecy of the key and the passwords. Over real
//! sockets, through the gate.

use nota_core::params::P_SSID_MAX;
use nota_core::settings::ZoneName;
use nota_core::time::UnixSecs;

use super::tests::{ap, get, send, started, with_cookie, Reply, PASSWORD};
use crate::backend::WebBackend;
use crate::fake::FakeBackend;
use crate::http::percent_encode;
use crate::service::tests::Running;

const BERLIN: &str = "Europe/Berlin";
const BROWSER_MS: &str = "1800000000000";

/// A blank device on the home network: no password, no zone, the Improv network saved, no key,
/// and a clock that no time server set.
fn blank() -> Running {
    let fake = FakeBackend::new(3);
    fake.set_zone(None);
    fake.set_clock_state(None);
    started(fake).0
}

fn post(running: &Running, cookie: &str, path: &str, body: &str) -> Reply {
    send(
        running,
        "POST",
        path,
        &[("Cookie", &format!("nota_s={cookie}"))],
        body,
    )
}

fn page(running: &Running, cookie: &str, path: &str) -> Reply {
    with_cookie(running, path, cookie)
}

/// The cookie of the session the first password opens.
fn start(running: &Running) -> String {
    let body = format!("password={0}&again={0}", percent_encode(PASSWORD));
    let reply = send(running, "POST", "/setup/password", &[], &body);
    assert_eq!(reply.code, 303, "{}", reply.text);
    reply.cookie().expect("a session")
}

fn step_of(running: &Running, cookie: &str) -> Option<char> {
    let reply = page(running, cookie, "/setup");
    if reply.code != 200 {
        return None;
    }
    let at = reply.text.find("Step ")?;
    reply.text[at + 5..].chars().next()
}

fn zone_form(zone: &str) -> String {
    format!("zone={}", percent_encode(zone))
}

// --- the order ---

#[test]
fn the_four_steps_come_in_order_and_then_the_normal_page() {
    let running = blank();
    let step1 = get(&running, "/setup", &[]);
    assert!(step1.text.contains("Step 1 of 4"));
    let cookie = start(&running);
    assert_eq!(step_of(&running, &cookie), Some('2'));
    assert_eq!(
        post(&running, &cookie, "/setup/zone", &zone_form(BERLIN)).code,
        303
    );
    assert_eq!(step_of(&running, &cookie), Some('3'));
    let net = post(&running, &cookie, "/setup/networks", "skip=1");
    assert_eq!((net.code, net.header("location")), (303, Some("/setup")));
    assert_eq!(step_of(&running, &cookie), Some('4'));
    let key = post(&running, &cookie, "/setup/key", "skip=1");
    assert_eq!((key.code, key.header("location")), (303, Some("/setup")));
    assert_eq!(step_of(&running, &cookie), None);
    let end = page(&running, &cookie, "/setup");
    assert_eq!((end.code, end.header("location")), (303, Some("/")));
    assert_eq!(page(&running, &cookie, "/").code, 200);
    assert_eq!(page(&running, &cookie, "/settings").code, 200);
}

#[test]
fn until_the_last_step_is_passed_every_page_but_the_step_is_the_step() {
    let running = blank();
    let cookie = start(&running);
    for stage in ["zone", "networks", "key"] {
        for path in [
            "/",
            "/settings",
            "/settings/wifi",
            "/status",
            "/data",
            "/r/1",
        ] {
            let reply = page(&running, &cookie, path);
            assert_eq!(
                (reply.code, reply.header("location")),
                (303, Some("/setup")),
                "{path} before the {stage} step"
            );
        }
        match stage {
            "zone" => post(&running, &cookie, "/setup/zone", &zone_form(BERLIN)),
            "networks" => post(&running, &cookie, "/setup/networks", "skip=1"),
            _ => post(&running, &cookie, "/setup/key", "skip=1"),
        };
    }
    assert_eq!(page(&running, &cookie, "/").code, 200);
}

#[test]
fn a_post_to_a_step_that_is_not_the_current_one_does_nothing() {
    let running = blank();
    let cookie = start(&running);
    let key = post(
        &running,
        &cookie,
        "/setup/key",
        "key=sk-test-0123456789abcdef",
    );
    assert_eq!((key.code, key.header("location")), (303, Some("/setup")));
    assert_eq!(
        running.fake.key(),
        None,
        "the key step is not the zone step"
    );
    let net = post(
        &running,
        &cookie,
        "/setup/networks",
        "ssid=Evil&pass=password1",
    );
    assert_eq!(net.code, 303);
    assert_eq!(running.fake.settings().networks.len(), 1, "no network");
    assert_eq!(step_of(&running, &cookie), Some('2'));
    post(&running, &cookie, "/setup/zone", &zone_form(BERLIN));
    let again = post(&running, &cookie, "/setup/zone", &zone_form("Asia/Tokyo"));
    assert_eq!(again.code, 303);
    assert_eq!(running.fake.zone().map(|z| z.as_str()), Some(BERLIN));
    // skipping a step by name is the step's own post: the key step still waits behind the networks
    post(&running, &cookie, "/setup/key", "skip=1");
    assert_eq!(step_of(&running, &cookie), Some('3'));
}

#[test]
fn a_finished_first_run_answers_a_late_post_with_the_way_on() {
    let running = blank();
    let cookie = start(&running);
    post(&running, &cookie, "/setup/zone", &zone_form(BERLIN));
    post(&running, &cookie, "/setup/networks", "skip=1");
    post(&running, &cookie, "/setup/key", "skip=1");
    for path in ["/setup/zone", "/setup/networks", "/setup/key"] {
        let double = post(&running, &cookie, path, "skip=1");
        assert_eq!(
            (double.code, double.header("location")),
            (303, Some("/setup")),
            "{path}"
        );
    }
    assert_eq!(running.fake.key(), None);
}

// --- the password first, whatever else is set and a device that is set up ---

#[test]
fn a_device_with_a_password_and_a_zone_is_not_walked_through_the_later_steps() {
    let fake = FakeBackend::new(3);
    fake.set_password(PASSWORD).expect("a password");
    let running = started(fake).0;
    let cookie = super::tests::login(&running, PASSWORD, None)
        .cookie()
        .expect("a session");
    assert_eq!(page(&running, &cookie, "/").code, 200);
    assert_eq!(step_of(&running, &cookie), None);
    assert!(
        running.fake.setup_done(),
        "an updated device is marked done"
    );
}

#[test]
fn an_updated_device_without_a_zone_is_asked_for_it_and_then_has_its_page() {
    let fake = FakeBackend::new(3);
    fake.set_zone(None);
    fake.set_password(PASSWORD).expect("a password");
    let running = started(fake).0;
    let cookie = super::tests::login(&running, PASSWORD, None)
        .cookie()
        .expect("a session");
    assert_eq!(step_of(&running, &cookie), Some('2'));
    assert!(!running.fake.setup_done());
    post(&running, &cookie, "/setup/zone", &zone_form(BERLIN));
    assert!(running.fake.setup_done());
    // it began with a password: steps 3 and 4 are shown too
    assert_eq!(step_of(&running, &cookie), Some('3'));
}

#[test]
fn a_device_that_is_done_but_lost_its_password_is_asked_only_for_the_password() {
    let fake = FakeBackend::new(3);
    fake.set_setup_done(true);
    let running = started(fake).0;
    assert!(get(&running, "/setup", &[]).text.contains("Step 1 of 4"));
    let cookie = start(&running);
    // the mark is sticky: the later steps are not asked again
    assert_eq!(step_of(&running, &cookie), None);
    assert_eq!(page(&running, &cookie, "/").code, 200);
}

#[test]
fn a_device_with_a_zone_but_no_password_is_walked_through_the_later_steps_after_it() {
    let running = started(FakeBackend::new(3)).0;
    assert!(get(&running, "/setup", &[]).text.contains("Step 1 of 4"));
    let cookie = start(&running);
    assert_eq!(step_of(&running, &cookie), Some('3'), "the zone is there");
    assert_eq!(page(&running, &cookie, "/").code, 303);
}

#[test]
fn setup_done_is_written_when_the_password_and_the_zone_are_set_and_not_before() {
    let running = blank();
    assert!(!running.fake.setup_done());
    let cookie = start(&running);
    assert!(!running.fake.setup_done(), "the zone is missing");
    post(&running, &cookie, "/setup/zone", &zone_form("Not/AZone"));
    assert!(!running.fake.setup_done(), "a refused zone");
    post(&running, &cookie, "/setup/zone", &zone_form(BERLIN));
    assert!(running.fake.setup_done(), "before steps 3 and 4");
}

#[test]
fn the_password_after_the_zone_marks_the_setup_done_too() {
    let fake = FakeBackend::new(3);
    fake.set_clock_state(None);
    let running = started(fake).0;
    assert!(!running.fake.setup_done());
    let _ = start(&running);
    assert!(running.fake.setup_done(), "the zone was there already");
}

// --- the zone step ---

#[test]
fn the_zone_step_offers_the_zone_and_the_browsers_clock_while_none_was_set() {
    let running = blank();
    let cookie = start(&running);
    let step = page(&running, &cookie, "/setup");
    assert_eq!(step.header("cache-control"), Some("no-store"));
    for want in [
        "Step 2 of 4",
        "action=\"/setup/zone\"",
        "name=\"zone\"",
        "data-browser",
        "data-clock",
        "name=\"utc\"",
        "src=\"/a/app.js",
        "<noscript>",
    ] {
        assert!(step.text.contains(want), "{want} in {}", step.text);
    }
    assert!(!step.text.contains("class=\"rail\""), "only the step");
}

#[test]
fn a_device_whose_clock_a_time_server_set_is_not_offered_the_browsers() {
    let fake = FakeBackend::new(3);
    fake.set_zone(None);
    let running = started(fake).0;
    let cookie = start(&running);
    let step = page(&running, &cookie, "/setup");
    assert!(step.text.contains("name=\"zone\""));
    for not in ["name=\"utc\"", "data-clock", "<noscript>"] {
        assert!(!step.text.contains(not), "{not}");
    }
    let before = running.fake.status().clock;
    let body = format!("zone={BERLIN}&utc={BROWSER_MS}");
    post(&running, &cookie, "/setup/zone", &body);
    assert_eq!(running.fake.status().clock, before, "a set clock stays");
}

#[test]
fn the_zone_and_the_browsers_time_are_saved_together() {
    let running = blank();
    let cookie = start(&running);
    assert_eq!(running.fake.status().clock, None);
    let body = format!("zone={BERLIN}&utc={BROWSER_MS}");
    let saved = post(&running, &cookie, "/setup/zone", &body);
    assert_eq!(
        (saved.code, saved.header("location")),
        (303, Some("/setup"))
    );
    assert_eq!(running.fake.zone(), ZoneName::parse(BERLIN).ok());
    assert_eq!(
        running.fake.status().clock,
        Some(UnixSecs::new(1_800_000_000))
    );
}

#[test]
fn a_zone_without_the_browsers_time_leaves_the_clock_unset() {
    let running = blank();
    let cookie = start(&running);
    post(&running, &cookie, "/setup/zone", &zone_form(BERLIN));
    assert_eq!(running.fake.zone(), ZoneName::parse(BERLIN).ok());
    assert_eq!(running.fake.status().clock, None, "no script, no time");
    assert_eq!(step_of(&running, &cookie), Some('3'));
}

#[test]
fn an_unusable_browser_time_does_not_hold_the_step() {
    let running = blank();
    let cookie = start(&running);
    let body = format!("zone={BERLIN}&utc=12abc");
    let saved = post(&running, &cookie, "/setup/zone", &body);
    assert_eq!(saved.code, 303);
    assert_eq!(running.fake.status().clock, None);
    assert_eq!(step_of(&running, &cookie), Some('3'));
}

#[test]
fn a_refused_zone_is_shown_again_with_its_reason_and_nothing_is_saved() {
    let running = blank();
    let cookie = start(&running);
    for body in ["zone=Mars%2FOlympus", "zone=", ""] {
        let reply = post(&running, &cookie, "/setup/zone", body);
        assert_eq!(reply.code, 400, "{body}");
        assert!(reply.text.contains("Step 2 of 4"), "{body}");
        assert!(reply.text.contains("role=\"alert\""), "{body}");
        assert_eq!(running.fake.zone(), None, "{body}");
    }
    let wrong_way = send(
        &running,
        "GET",
        "/setup/zone",
        &[("Cookie", &format!("nota_s={cookie}"))],
        "",
    );
    assert_eq!(wrong_way.code, 405);
    assert_eq!(wrong_way.header("allow"), Some("POST"));
}

// --- the networks step ---

#[test]
fn the_networks_step_lists_the_saved_networks_by_name_only() {
    let running = blank();
    let cookie = start(&running);
    post(&running, &cookie, "/setup/zone", &zone_form(BERLIN));
    let step = page(&running, &cookie, "/setup");
    assert!(step.text.contains("Step 3 of 4"));
    assert!(
        step.text.contains("<strong>HomeNet</strong>"),
        "the Improv network"
    );
    for want in [
        "action=\"/setup/networks\"",
        "name=\"ssid\"",
        "name=\"pass\"",
        "name=\"skip\"",
    ] {
        assert!(step.text.contains(want), "{want}");
    }
    assert!(
        !step.text.contains(crate::fake::FAKE_PASS),
        "never a password"
    );
    assert!(!step.text.contains("<script"));
}

#[test]
fn a_network_added_in_the_step_is_saved_and_passes_the_step() {
    let running = blank();
    let cookie = start(&running);
    post(&running, &cookie, "/setup/zone", &zone_form(BERLIN));
    let saved = post(
        &running,
        &cookie,
        "/setup/networks",
        "ssid=Cafe&pass=correct-horse-1",
    );
    assert_eq!(
        (saved.code, saved.header("location")),
        (303, Some("/setup"))
    );
    assert_eq!(running.fake.settings().networks.len(), 2);
    assert_eq!(step_of(&running, &cookie), Some('4'));
}

#[test]
fn a_refused_network_is_shown_again_with_the_name_and_never_the_password() {
    let running = blank();
    let cookie = start(&running);
    post(&running, &cookie, "/setup/zone", &zone_form(BERLIN));
    let reply = post(
        &running,
        &cookie,
        "/setup/networks",
        "ssid=&pass=NETSECRET-77",
    );
    assert_eq!(reply.code, 400);
    assert!(reply.text.contains("Step 3 of 4"));
    assert!(reply.text.contains("role=\"alert\""));
    assert!(!reply.text.contains("NETSECRET"));
    let long = "x".repeat(P_SSID_MAX + 40);
    let reply = post(
        &running,
        &cookie,
        "/setup/networks",
        &format!("ssid={long}&pass=NETSECRET-77"),
    );
    assert_eq!(reply.code, 400);
    assert!(!reply.text.contains("NETSECRET"));
    assert_eq!(step_of(&running, &cookie), Some('3'), "still the networks");
    let typed = post(
        &running,
        &cookie,
        "/setup/networks",
        "ssid=Cafe+Wifi&pass=short",
    );
    assert!(
        typed.code == 400
            && typed.text.contains("value=\"Cafe Wifi\"")
            && !typed.text.contains("short<"),
        "{} {}",
        typed.code,
        typed.text
    );
}

#[test]
fn the_networks_step_can_be_left_with_no_network_at_all() {
    let fake = FakeBackend::new(3);
    fake.set_zone(None);
    fake.set_networks(nota_core::settings::Networks::new());
    let running = started(fake).0;
    let cookie = start(&running);
    post(&running, &cookie, "/setup/zone", &zone_form(BERLIN));
    let step = page(&running, &cookie, "/setup");
    assert!(step.text.contains("No network is saved yet."));
    post(&running, &cookie, "/setup/networks", "skip=1");
    assert_eq!(step_of(&running, &cookie), Some('4'));
}

#[test]
fn in_setup_mode_a_saved_network_is_joined_at_once_and_the_step_is_passed() {
    let fake = FakeBackend::new(3);
    fake.set_zone(None);
    let running = started(fake).0;
    running.fake.set_hotspot(ap(), true);
    let cookie = start(&running);
    post(&running, &cookie, "/setup/zone", &zone_form(BERLIN));
    let saved = post(
        &running,
        &cookie,
        "/setup/networks",
        "ssid=Cafe&pass=correct-horse-1",
    );
    assert_eq!(
        (saved.code, saved.header("location")),
        (303, Some("/setup/join"))
    );
    let join = page(&running, &cookie, "/setup/join");
    assert_eq!(join.code, 200, "the join's progress is not held back");
    assert_eq!(step_of(&running, &cookie), Some('4'));
}

// --- the key step ---

fn to_key_step() -> (Running, String) {
    let running = blank();
    let cookie = start(&running);
    post(&running, &cookie, "/setup/zone", &zone_form(BERLIN));
    post(&running, &cookie, "/setup/networks", "skip=1");
    (running, cookie)
}

#[test]
fn the_key_step_can_be_skipped_and_leaves_no_key() {
    let (running, cookie) = to_key_step();
    let step = page(&running, &cookie, "/setup");
    for want in [
        "Step 4 of 4",
        "action=\"/setup/key\"",
        "name=\"key\"",
        "type=\"password\"",
        "name=\"skip\"",
    ] {
        assert!(step.text.contains(want), "{want}");
    }
    let skipped = post(&running, &cookie, "/setup/key", "skip=1");
    assert_eq!(
        (skipped.code, skipped.header("location")),
        (303, Some("/setup"))
    );
    assert_eq!(running.fake.key(), None);
    assert_eq!(page(&running, &cookie, "/").code, 200);
}

#[test]
fn a_key_saved_in_the_step_is_stored_and_ends_the_first_run() {
    let (running, cookie) = to_key_step();
    let saved = post(
        &running,
        &cookie,
        "/setup/key",
        "key=sk-test-0123456789abcdef",
    );
    assert_eq!(
        (saved.code, saved.header("location")),
        (303, Some("/setup"))
    );
    assert_eq!(
        running.fake.key().as_deref(),
        Some("sk-test-0123456789abcdef")
    );
    assert_eq!(page(&running, &cookie, "/").code, 200);
}

#[test]
fn a_refused_key_is_shown_again_and_is_not_in_the_answer() {
    let (running, cookie) = to_key_step();
    for body in ["key=KEYSECRET%20with%20spaces", "key=", "key=%00KEYSECRET"] {
        let reply = post(&running, &cookie, "/setup/key", body);
        assert_eq!(reply.code, 400, "{body}");
        assert!(reply.text.contains("Step 4 of 4"));
        assert!(reply.text.contains("role=\"alert\""));
        assert!(!reply.text.contains("KEYSECRET"), "{body}");
    }
    assert_eq!(running.fake.key(), None);
    assert_eq!(step_of(&running, &cookie), Some('4'));
}

#[test]
fn a_device_that_has_a_key_skips_the_key_step() {
    let fake = FakeBackend::new(3);
    fake.set_zone(None);
    fake.set_key(Some("sk-test-0123456789abcdef"));
    let running = started(fake).0;
    let cookie = start(&running);
    post(&running, &cookie, "/setup/zone", &zone_form(BERLIN));
    assert_eq!(step_of(&running, &cookie), Some('3'));
    post(&running, &cookie, "/setup/networks", "skip=1");
    assert_eq!(step_of(&running, &cookie), None);
    assert_eq!(page(&running, &cookie, "/").code, 200);
}

// --- the posts: the cross-site rule, secrecy ---

#[test]
fn only_a_post_from_this_page_changes_a_step() {
    let running = blank();
    let cookie = start(&running);
    let cookie_header = format!("nota_s={cookie}");
    for (path, body, step) in [("/setup/zone", zone_form(BERLIN), '2')] {
        for (name, value) in [
            ("Origin", "http://evil.example"),
            ("Sec-Fetch-Site", "cross-site"),
        ] {
            let reply = send(
                &running,
                "POST",
                path,
                &[("Cookie", &cookie_header), (name, value)],
                &body,
            );
            assert_eq!(reply.code, 403, "{path} {name}");
        }
        assert_eq!(step_of(&running, &cookie), Some(step));
    }
    post(&running, &cookie, "/setup/zone", &zone_form(BERLIN));
    let cross = send(
        &running,
        "POST",
        "/setup/networks",
        &[("Cookie", &cookie_header), ("Sec-Fetch-Site", "cross-site")],
        "skip=1",
    );
    assert_eq!(cross.code, 403);
    assert_eq!(step_of(&running, &cookie), Some('3'));
    post(&running, &cookie, "/setup/networks", "skip=1");
    let cross = send(
        &running,
        "POST",
        "/setup/key",
        &[
            ("Cookie", &cookie_header),
            ("Origin", "http://evil.example"),
        ],
        "key=sk-test-0123456789abcdef",
    );
    assert_eq!(cross.code, 403);
    assert_eq!(running.fake.key(), None);
}

#[test]
fn what_is_typed_in_the_steps_is_in_no_answer() {
    const NETPASS: &str = "NETPASS-31ab-secret";
    const KEY: &str = "sk-KEYMARK-77aa-0123456789";
    let running = blank();
    let cookie = start(&running);
    let mut answers = vec![post(&running, &cookie, "/setup/zone", &zone_form(BERLIN))];
    answers.push(post(
        &running,
        &cookie,
        "/setup/networks",
        &format!("ssid=&pass={NETPASS}"),
    ));
    answers.push(post(
        &running,
        &cookie,
        "/setup/networks",
        &format!("ssid=Cafe&pass={NETPASS}"),
    ));
    answers.push(page(&running, &cookie, "/setup"));
    answers.push(post(
        &running,
        &cookie,
        "/setup/key",
        "key=KEYMARK-bad%20key",
    ));
    answers.push(post(&running, &cookie, "/setup/key", &format!("key={KEY}")));
    answers.push(page(&running, &cookie, "/setup"));
    answers.push(page(&running, &cookie, "/settings/transcription"));
    answers.push(page(&running, &cookie, "/settings/wifi"));
    answers.push(page(&running, &cookie, "/status"));
    answers.push(page(&running, &cookie, "/"));
    for reply in &answers {
        for secret in [NETPASS, "KEYMARK", PASSWORD] {
            assert!(!reply.text.contains(secret), "{secret} in {}", reply.text);
            let head = reply.head.replace(&format!("nota_s={cookie}"), "");
            assert!(!head.contains(secret), "{secret} in {head}");
        }
    }
}

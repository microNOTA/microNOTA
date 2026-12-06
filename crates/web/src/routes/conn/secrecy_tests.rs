// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The secrecy sweep of the connectors' page (the page source): a device with a **marked secret in
//! every place the page can be given one** (the CalDAV app password typed at the set-up and kept in
//! a row's address, Google's client secret, the code and the provider's error word in the back
//! page's query and in the finish and paste posts) walks every page of the group in every state (no
//! row, each pair of kinds connected, each failure word, the sign-in waiting, redeeming and
//! refused, the CalDAV set-up in each stage, the choose step, the questions, the guides and the
//! back page) and every answer to a post; then every head and every body is searched. The tokens,
//! the verifier and the ICS address have no type in the page's contract, so no page can show them;
//! they are banned by name all the same, so the first page that does fails. The only place a made
//! secret may be is named in [`the_state_leaves_in_the_connect_answer_only`]: the state in the
//! `303` that sends the browser to the provider, which is its purpose.

use nota_core::connect::caldav::Cause;
use nota_core::connect::{ConnSettings, Kind, Line, Offer, Problem, SetupStage, SetupView, Slot};

use super::tests::{card, device, group_of, read, settings, SAME};
use crate::backend::FirstSync;
use crate::fake::{ConnOp, FakeBackend};
use crate::routes::test_http::{get, post, Answer};

/// What the user types or is brought back with: the page may carry it from the form to the device and no further.
const APP_PASSWORD: &str = "apppw-MARK1-4c1e81";
const CLIENT_SECRET: &str = "clientsecret-MARK1-4c1e81";
const CODE: &str = "code-MARK1-4c1e81";
/// What no page can hold (the backend has no type for them): banned by name so that a page that starts to show one fails.
const REFRESH: &str = "refresh-MARK1-4c1e81";
const ACCESS: &str = "access-MARK1-4c1e81";
const VERIFIER: &str = "verifier-MARK1-4c1e81";
/// The address of an ICS subscription, whose key is a secret; no page shows one until subscriptions are built.
const ICS_KEY: &str = "icskey-MARK1-4c1e81";
const MARKS: [&str; 7] = [
    APP_PASSWORD,
    CLIENT_SECRET,
    CODE,
    REFRESH,
    ACCESS,
    VERIFIER,
    ICS_KEY,
];

const GOOGLE_ID: &str = "123-abc.apps.googleusercontent.com";
const MS_ID: &str = "0f1e2d3c-aaaa-bbbb-cccc-1234567890ab";
const ADDRESS: &str = "https://dav.example.org/remote.php/dav";

fn encoded(text: &str) -> String {
    crate::http::percent_encode(text)
}

/// Every page and answer of a walk, as the head and body a browser would get.
#[derive(Default)]
struct Walk {
    seen: Vec<(String, String)>,
    /// The state each Connect made.
    states: Vec<String>,
}

impl Walk {
    fn take(&mut self, what: &str, answer: &Answer) {
        self.seen
            .push((what.to_owned(), format!("{}{}", answer.head, answer.text())));
    }

    /// The same without the `Location` line: the one header that is meant to carry the state to the provider.
    fn take_connect(&mut self, what: &str, answer: &Answer) {
        let head: String = answer
            .head
            .lines()
            .filter(|line| !line.to_ascii_lowercase().starts_with("location:"))
            .collect::<Vec<_>>()
            .join("\n");
        self.seen
            .push((what.to_owned(), format!("{head}{}", answer.text())));
    }

    fn get(&mut self, fake: &FakeBackend, path: &str) -> Answer {
        let answer = get(fake, path);
        self.take(&format!("GET {path}"), &answer);
        answer
    }

    fn post(&mut self, fake: &FakeBackend, path: &str, body: &str) -> Answer {
        let answer = post(fake, path, SAME, body);
        self.take(&format!("POST {path}"), &answer);
        answer
    }

    fn connect(&mut self, fake: &FakeBackend, slot: u8, kind: &str) {
        let path = format!("/settings/conn/{slot}/connect");
        let answer = post(fake, &path, SAME, &format!("kind={kind}"));
        assert_eq!(answer.code, 303, "{}", answer.head);
        self.take_connect(&format!("POST {path} ({kind})"), &answer);
        let at = answer.header("location").expect("a location");
        let state = at
            .split_once('?')
            .and_then(|(_, query)| query.split('&').find_map(|p| p.strip_prefix("state=")))
            .expect("a state");
        let state = crate::http::percent_decode(state.as_bytes(), false).expect("decodes");
        self.states
            .push(String::from_utf8(state).expect("a state of text"));
    }

    fn pages(&mut self, fake: &FakeBackend) {
        for path in [
            "/settings/connections",
            "/settings/conn/1/caldav",
            "/settings/conn/2/caldav",
            "/settings/conn/1/choose",
            "/settings/conn/2/choose",
            "/settings/conn/1/disconnect",
            "/settings/conn/2/disconnect",
            "/connect/back",
            &format!("/connect/back?code={}&state=S.nota.local", encoded(CODE)),
            &format!("/connect/back?error=access_denied&code={}", encoded(CODE)),
            "/connect/finish",
            "/connect/paste",
        ] {
            self.get(fake, path);
        }
    }

    /// Everything the walk holds that is where it must not be.
    fn leaks(&self) -> Vec<String> {
        let mut banned: Vec<&str> = MARKS.to_vec();
        banned.extend(["4c1e81", "MARK1"]);
        banned.extend(
            self.states
                .iter()
                .filter_map(|s| s.split_once('.'))
                .map(|s| s.0),
        );
        let mut found = Vec::new();
        for (what, text) in &self.seen {
            for piece in banned.iter().filter(|piece| text.contains(**piece)) {
                found.push(format!("{what} holds {piece:?}"));
            }
        }
        found
    }
}

fn ids(fake: &FakeBackend) {
    let mut walk = Walk::default();
    for (path, body) in [
        (
            "/settings/conn/google",
            format!("client={GOOGLE_ID}&secret={CLIENT_SECRET}"),
        ),
        (
            "/settings/conn/microsoft",
            format!("client={MS_ID}&tenant=contoso.onmicrosoft.com&secret={CLIENT_SECRET}"),
        ),
    ] {
        let answer = walk.post(fake, path, &body);
        assert_eq!(answer.code, 303, "{}", answer.head);
    }
    assert!(
        fake.client_ids().google_secret(),
        "control: the secret was kept"
    );
}

fn view(slot: Slot, stage: SetupStage) -> SetupView {
    SetupView {
        slot,
        address: ADDRESS.to_owned(),
        user: "anna".to_owned(),
        change: false,
        stage,
    }
}

fn row(fake: &FakeBackend, slot: Slot, kind: Kind, line: Line) {
    let mut own: ConnSettings = settings(kind, "anna@example.org");
    if kind == Kind::CalDav {
        own.url = format!("https://anna:{APP_PASSWORD}@dav.example.org/dav/?key={ICS_KEY}");
    }
    let mut at = card(slot, kind, read(1));
    at.status.line = line;
    fake.set_connection(slot, at, own, FirstSync::Open(None));
}

fn problem(cause: Problem) -> Line {
    Line::Problem { cause, waiting: 3 }
}

/// Every pair of kinds, the failure words a row can show, and the posts of a connected group.
fn connected_rows(walk: &mut Walk) {
    let lines = [
        read(2),
        problem(Problem::Revoked),
        problem(Problem::Password),
        problem(Problem::Certificate),
        problem(Problem::Server),
        problem(Problem::Gone),
    ];
    for (cal, task) in [
        (Kind::CalDav, Kind::Google),
        (Kind::Microsoft, Kind::CalDav),
        (Kind::Google, Kind::Microsoft),
    ] {
        for line in lines {
            let fake = device();
            ids(&fake);
            row(&fake, Slot::Cal, cal, line);
            row(&fake, Slot::Task, task, line);
            walk.pages(&fake);
            for (path, body) in [
                ("/settings/conn/1/remind", "remind=1"),
                ("/settings/conn/2/first", "first=send"),
                ("/settings/conn/sync", ""),
                ("/settings/conn/2/disconnect", ""),
                ("/settings/conn/1/disconnect", ""),
            ] {
                walk.post(&fake, path, body);
            }
            walk.pages(&fake);
        }
    }
}

/// The CalDAV set-up from the typed password to the first-sync question.
fn caldav_set_up(walk: &mut Walk) -> FakeBackend {
    let fake = device();
    let typed = format!(
        "url={}&user=anna&password={}",
        encoded(ADDRESS),
        encoded(APP_PASSWORD)
    );
    walk.pages(&fake);
    walk.post(&fake, "/settings/conn/1/caldav", &typed);
    assert!(
        matches!(
            fake.conn_ops().last(),
            Some(ConnOp::Probe { password, .. }) if password.expose() == APP_PASSWORD
        ),
        "control: the password reached the device"
    );
    for stage in [
        SetupStage::Working,
        SetupStage::Failed(Cause::Unreachable),
        SetupStage::Failed(Cause::Certificate),
        SetupStage::Failed(Cause::Login),
        SetupStage::Failed(Cause::NoCollection),
        SetupStage::Moved {
            host: "https://other.example".to_owned(),
        },
        SetupStage::Offered(Offer {
            names: vec!["Work".to_owned(), "Home".to_owned()],
            chosen: None,
            others: Vec::new(),
        }),
    ] {
        for slot in [Slot::Cal, Slot::Task] {
            fake.set_conn_setup(Some(view(slot, stage.clone())));
            walk.pages(&fake);
        }
    }
    walk.post(
        &fake,
        "/settings/conn/1/caldav",
        &typed.replace("https", "http"),
    );
    walk.post(&fake, "/settings/conn/1/caldav", &typed);
    walk.post(&fake, "/settings/conn/1/choose", "chosen=1&first=send");
    walk.post(&fake, "/settings/conn/1/choose", "step=change");
    fake
}

/// Connect for each provider, the browser's return in every way it can come, the finish and the paste.
fn sign_ins(walk: &mut Walk) {
    for kind in ["google", "microsoft"] {
        let fake = device();
        ids(&fake);
        walk.pages(&fake);
        walk.connect(&fake, 1, kind);
        walk.pages(&fake);
        let state = walk.states.last().expect("a state").clone();
        let finish = |code: &str| format!("state={}&code={}", encoded(&state), encoded(code));
        walk.post(&fake, "/connect/finish", &finish(CODE));
        assert_eq!(fake.conn_redeems()[0].1, CODE, "control: the code arrived");
        walk.pages(&fake);
        walk.post(&fake, "/connect/finish", &finish(CODE));
        walk.post(
            &fake,
            "/connect/finish",
            &finish(CODE).replace(&state, "AAAAAAAAAAAAAAAAAAAAAA.nota.local"),
        );
        walk.post(
            &fake,
            "/connect/finish",
            &format!("state={}", encoded(&state)),
        );
        walk.post(&fake, "/connect/finish", "");
        for address in [
            format!(
                "https://micronota.io/connect/?code={}&state={}",
                encoded(CODE),
                encoded(&state)
            ),
            format!(
                "http://nota.local/connect/back?code={}&state={}",
                encoded(CODE),
                encoded(&state)
            ),
            CODE.to_owned(),
            format!("https://micronota.io/connect/?code={}", encoded(CODE)),
        ] {
            walk.post(
                &fake,
                "/connect/paste",
                &format!("address={}", encoded(&address)),
            );
        }
        walk.connect(&fake, 2, kind);
        walk.post(
            &fake,
            "/connect/paste",
            &format!("address={}", encoded(CODE)),
        );
        let state = walk.states.last().expect("a state").clone();
        walk.post(
            &fake,
            "/connect/finish",
            &format!("state={}&error=access_denied", encoded(&state)),
        );
        walk.pages(&fake);
        let state = {
            walk.connect(&fake, 2, kind);
            walk.states.last().expect("a state").clone()
        };
        walk.post(
            &fake,
            "/connect/finish",
            &format!("state={}&error=odd_provider_word", encoded(&state)),
        );
        walk.pages(&fake);
    }
}

// --- the verdicts --------------------------------------------------------------------------------------------------

#[test]
fn no_page_and_no_answer_of_the_connections_holds_a_secret() {
    let mut walk = Walk::default();
    caldav_set_up(&mut walk);
    connected_rows(&mut walk);
    sign_ins(&mut walk);
    assert!(
        walk.seen.len() > 800,
        "{} pages and answers",
        walk.seen.len()
    );
    assert!(
        walk.states.len() >= 6 && walk.states.iter().all(|s| s.ends_with(".nota.local")),
        "control: the states the device made were looked for"
    );
    let found = walk.leaks();
    assert!(found.is_empty(), "{}", found.join("\n"));
    let group = walk
        .seen
        .iter()
        .filter(|(what, _)| what == "GET /settings/connections")
        .count();
    assert!(group >= 50, "control: {group} looks at the group");
}

/// The state is made to go to the provider and is in that one `303` and nowhere else.
#[test]
fn the_state_leaves_in_the_connect_answer_only() {
    let fake = device();
    ids(&fake);
    let mut walk = Walk::default();
    walk.connect(&fake, 1, "google");
    let state = walk.states[0].clone();
    let answer = post(&fake, "/settings/conn/2/connect", SAME, "kind=microsoft");
    assert!(answer
        .header("location")
        .is_some_and(|at| at.starts_with("https://login.")));
    let (random, _) = state.split_once('.').expect("a state");
    assert!(
        walk.seen[0].1.find(random).is_none(),
        "the Connect answer's body and other headers do not hold it"
    );
    walk.pages(&fake);
    let group = group_of(&get(&fake, "/settings/connections").text());
    assert!(!group.contains(random));
    assert_eq!(walk.leaks(), Vec::<String>::new());
}

/// The sweep finds a mark in every place it looks (a sweep that cannot fail proves nothing).
#[test]
fn the_sweep_finds_a_mark_in_a_head_a_body_and_a_made_state() {
    for mark in MARKS {
        let mut walk = Walk::default();
        walk.seen
            .push(("a body".to_owned(), format!("<p>{mark}</p>")));
        assert_eq!(
            walk.leaks().len(),
            3,
            "{mark}, then the tail and the mark inside"
        );
        let mut walk = Walk::default();
        walk.seen.push((
            "a head".to_owned(),
            format!("HTTP/1.1 200\r\nX-Odd: {mark}\r\n"),
        ));
        assert!(!walk.leaks().is_empty(), "{mark} in a head");
    }
    let mut walk = Walk::default();
    walk.states.push("RANDOMSTATE12345.nota.local".to_owned());
    walk.seen.push((
        "a page".to_owned(),
        "href=\"?state=RANDOMSTATE12345\"".to_owned(),
    ));
    assert_eq!(walk.leaks().len(), 1, "a made state");
    let clean = Walk {
        seen: vec![("a page".to_owned(), "<p>Not connected</p>".to_owned())],
        states: Vec::new(),
    };
    assert!(clean.leaks().is_empty());
}

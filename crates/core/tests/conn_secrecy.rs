// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The secrecy sweep of the connectors, the part that needs no device: what holds a credential, a code or an address
//! of the user's cannot print it. Each slot gets its own marked secrets (an app password, a refresh and an access
//! token, a client secret, a code, a state and a verifier). Then every type that can carry one is printed in both
//! `Debug` forms and searched, and the log line of a request is built for every combination and searched too.
//!
//! The sessions, the card, the export and the screen are swept in `nota-sim/tests/conn_secrecy.rs` with the same marks,
//! and the source of the logging calls in `outlet_secrecy.rs`. A new kind of credential is a new entry of
//! [`secrets`]; a new type that can hold one is a new line in the first test.

use std::fmt::Debug;

use nota_core::connect::conv::{Auth, Body, Class, HeaderName, Host, Piece, Request, Verb};
use nota_core::connect::{ConnSettings, Epoch, Kind, Problem, Secret, Slot, Wire, WireOp};
use nota_core::time::Millis;

/// The marked secrets of one slot, by what they are.
struct Planted {
    app_password: String,
    refresh: String,
    access: String,
    client_secret: String,
    code: String,
    state: String,
    verifier: String,
    address_key: String,
}

fn planted(slot: Slot) -> Planted {
    let n = slot.number();
    let mark = |what: &str| format!("{what}-MARK{n}-4c1e8a{n}");
    Planted {
        app_password: mark("apppw"),
        refresh: mark("refresh"),
        access: mark("access"),
        client_secret: mark("clientsecret"),
        code: mark("code"),
        state: mark("state"),
        verifier: mark("verifier"),
        address_key: mark("icskey"),
    }
}

impl Planted {
    fn all(&self) -> [&str; 8] {
        [
            &self.app_password,
            &self.refresh,
            &self.access,
            &self.client_secret,
            &self.code,
            &self.state,
            &self.verifier,
            &self.address_key,
        ]
    }
}

/// Every secret of both slots, whole and by its mark.
fn secrets() -> Vec<String> {
    let mut found = Vec::new();
    for slot in Slot::ALL {
        for secret in planted(slot).all() {
            found.push(secret.to_owned());
            found.push(format!("MARK{}", slot.number()));
        }
    }
    found.sort();
    found.dedup();
    found
}

const NAME_MARK: &str = "NAMEMARK-91d2";
const PATH_MARK: &str = "PATHMARK-3b7f";
const QUERY_MARK: &str = "QUERYMARK-c04a";
const TAG_MARK: &str = "ETAGMARK-6e55";

fn assert_hidden(what: &str, value: &impl Debug, extra: &[&str]) {
    let secrets = secrets();
    for text in [format!("{value:?}"), format!("{value:#?}")] {
        for piece in secrets
            .iter()
            .map(String::as_str)
            .chain(extra.iter().copied())
        {
            assert!(!text.contains(piece), "{what} shows {piece:?}: {text}");
        }
    }
}

fn secret(text: &str) -> Secret {
    Secret::from_text(text).expect("a secret")
}

/// A request of each shape that carries a credential or an address of the user's: the body holds the secrets of the
/// slot as pieces, the path a code and a state in its query, the headers an entity tag.
fn requests(slot: Slot) -> Vec<Request> {
    let p = planted(slot);
    let host = Host::of_url(&format!(
        "https://{}:{}@dav.example.com/{PATH_MARK}/?q={QUERY_MARK}",
        "me", p.app_password
    ))
    .expect("a host");
    let mut body = Body::new();
    for (name, value) in [
        ("grant_type=refresh_token&refresh_token=", &p.refresh),
        ("&client_secret=", &p.client_secret),
        ("&code=", &p.code),
        ("&code_verifier=", &p.verifier),
        ("&state=", &p.state),
        ("&subscription=", &p.address_key),
        ("&access=", &p.access),
    ] {
        body.push(Piece::Text(name.to_owned()));
        body.push(Piece::Secret(secret(value)));
    }
    let query = format!(
        "/{PATH_MARK}/cb?code={}&state={}&q={QUERY_MARK}",
        p.code, p.state
    );
    [Auth::None, Auth::Basic, Auth::Bearer]
        .into_iter()
        .flat_map(|auth| {
            let host = host.clone();
            let body = body.clone();
            let query = query.clone();
            [Verb::Get, Verb::Post, Verb::Report].map(move |verb| {
                Request::new(verb, host.clone(), &query)
                    .expect("a request")
                    .with_auth(auth)
                    .with_header(HeaderName::IfMatch, TAG_MARK)
                    .expect("a header")
                    .with_body(body.clone())
                    .expect("a body")
            })
        })
        .collect()
}

#[test]
fn nothing_that_carries_a_credential_a_code_or_an_address_prints_it() {
    for slot in Slot::ALL {
        let reqs = requests(slot);
        assert!(reqs.len() > 4);
        for request in &reqs {
            assert_hidden("a request", request, &[PATH_MARK, QUERY_MARK, TAG_MARK]);
            assert_hidden("its body", request.body(), &[PATH_MARK, TAG_MARK]);
            assert_hidden("its auth", &request.auth, &[]);
            assert_hidden("its host", &request.host, &[]);
        }
        assert_hidden("the requests", &reqs, &[PATH_MARK, QUERY_MARK, TAG_MARK]);
        // the control: the request does hold the secrets, only its printing leaves them out
        let body: Vec<u8> = reqs[0]
            .body()
            .pieces()
            .iter()
            .flat_map(|piece| piece.bytes().to_vec())
            .collect();
        let body = String::from_utf8(body).expect("text");
        for secret in planted(slot).all() {
            assert_eq!(
                body.contains(secret),
                secret != planted(slot).app_password,
                "the body holds every secret but the app password, which the carrier takes from the thread: {secret}"
            );
        }
        assert!(
            !reqs[0].url().contains(&planted(slot).app_password),
            "an address given with user info loses it"
        );
        assert!(reqs[0].path().contains(PATH_MARK));
    }
}

fn settings_of(kind: Kind, slot: Slot) -> ConnSettings {
    let p = planted(slot);
    let mut settings = ConnSettings::new(
        kind,
        Epoch::new(0x51ab_0000 + u32::from(slot.number())).expect("an epoch"),
    );
    settings.url = format!(
        "https://me:{}@dav.example.com/{PATH_MARK}/dav/?key={}",
        p.app_password, p.address_key
    );
    settings.user = format!("{NAME_MARK}-user");
    settings.label = format!("{NAME_MARK}-label");
    settings.tenant = format!("{NAME_MARK}-tenant");
    settings
}

#[test]
fn the_settings_print_their_kind_only_and_the_export_cuts_the_user_info() {
    for slot in Slot::ALL {
        for kind in Kind::ALL {
            let settings = settings_of(kind, slot);
            assert_hidden(
                "the settings",
                &settings,
                &[PATH_MARK, NAME_MARK, "dav.example"],
            );
            assert_hidden(
                "their list",
                &vec![Some(settings.clone()), None],
                &[PATH_MARK, NAME_MARK],
            );
        }
        // the address stays in the export (it is the user's own, shown on the page), with its path and query; the user info,
        // where a password may have been pasted, does not
        let exported = settings_of(Kind::CalDav, slot).url_for_export();
        assert!(
            exported.starts_with("https://dav.example.com/"),
            "{exported}"
        );
        assert!(exported.contains(PATH_MARK), "{exported}");
        assert!(
            !exported.contains(&planted(slot).app_password) && !exported.contains(NAME_MARK),
            "the user info stays out of the export: {exported}"
        );
    }
}

#[test]
fn the_log_line_of_a_request_is_numbers_and_words_for_every_combination() {
    let mut classes = vec![Class::Ok, Class::TRY_AGAIN];
    classes.extend(Problem::ALL.map(Class::Problem));
    let mut lines = 0;
    for slot in Slot::ALL {
        for kind in Kind::ALL {
            for op in WireOp::ALL {
                for class in classes.iter().copied() {
                    let line = Wire {
                        slot,
                        kind,
                        op,
                        status: Some(401),
                        items: 3,
                        bytes: 1_200,
                        took: Millis::new(1_900),
                        class,
                        heap: Some(40_000),
                    }
                    .to_string();
                    assert!(line.starts_with("Conn s="), "{line}");
                    assert!(
                        line.chars()
                            .all(|c| c.is_ascii_alphanumeric() || " =.".contains(c)),
                        "numbers and words only: {line}"
                    );
                    for piece in secrets() {
                        assert!(!line.contains(&piece), "{line}");
                    }
                    lines += 1;
                }
            }
        }
    }
    assert_eq!(lines, 2 * Kind::ALL.len() * WireOp::ALL.len() * 8);
}

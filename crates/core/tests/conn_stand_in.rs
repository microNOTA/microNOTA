// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The `fake-service` build points Microsoft's and Google's hosts at the LAN stand-in once at start: the sign-in address the
//! browser is sent to, the token and revoke requests and the API requests (Graph; Google's Calendar and Tasks) all follow, and the
//! connection's hosts allow only the stand-in. A process of its own (the choice is process-wide), so the other tests keep the
//! providers' hosts. A product build never calls it.

use nota_core::connect::conv::{Auth, Host, Hosts};
use nota_core::connect::endpoints::{self, StandIn};
use nota_core::connect::graph::Api;
use nota_core::connect::oauth::{
    authorize_url, redeem_request, Authorize, Client, Pkce, SignState,
};
use nota_core::connect::{Kind, Secret};
use nota_core::time::Millis;

#[test]
fn every_providers_address_follows_the_stand_in_and_the_first_choice_stays() {
    let (stand_in, redirect) =
        StandIn::from_service_url("https://192.168.1.5:8443", 8450).expect("a stand-in");
    assert!(endpoints::use_stand_in(stand_in.clone()));
    assert!(
        !endpoints::use_stand_in(StandIn::lan("10.0.0.1", 1, 2).unwrap()),
        "a second set is refused"
    );
    assert!(endpoints::stand_in_in_use());

    let mut sign = SignState::new();
    let mut n = 0u64;
    let started = sign
        .begin(
            nota_core::connect::oauth::Connect {
                slot: nota_core::connect::Slot::Cal,
                kind: Kind::Microsoft,
                both: false,
            },
            None,
            "192.168.1.9",
            &mut || {
                n += 1;
                n
            },
            Millis::ZERO,
        )
        .expect("begins");
    let url = authorize_url(&Authorize {
        kind: Kind::Microsoft,
        client_id: "ms-client",
        tenant: "contoso.com",
        scopes: nota_core::connect::oauth::Scopes::Calendar,
        redirect_uri: &redirect,
        started: &started,
    })
    .expect("an address");
    assert!(
        url.starts_with("http://192.168.1.5:8450/contoso.com/oauth2/v2.0/authorize?"),
        "{url}"
    );
    assert!(url.contains("redirect_uri=http%3A%2F%2F192.168.1.5%3A8450%2Fconnect%2F"));

    let client = Client {
        kind: Kind::Microsoft,
        client_id: "ms-client",
        secret: None,
        tenant: "",
        redirect_uri: &redirect,
    };
    let request = redeem_request(
        &client,
        &Secret::from_text("code").unwrap(),
        &Pkce::new(&mut || 7),
    )
    .expect("a request");
    assert_eq!(request.host, Host::new("192.168.1.5", 8443).unwrap());
    assert_eq!(request.auth, Auth::None);

    let api = Api::new().expect("an api");
    assert_eq!(api.host(), &Host::new("192.168.1.5", 8443).unwrap());
    let hosts = Hosts::provider(Kind::Microsoft).expect("hosts");
    assert!(hosts.allows(api.host()));
    assert!(!hosts.allows(&Host::new("graph.microsoft.com", 443).unwrap()));
    assert!(!hosts.allows(&Host::new("192.168.1.5", 8450).unwrap()));
    google(&redirect);
}

/// Google's sign-in page, token, revoke, Calendar and Tasks: the one TLS origin, the sign-in on the plain-`http` port.
fn google(redirect: &str) {
    use nota_core::connect::google::Api as GoogleApi;
    use nota_core::connect::oauth::{revoke_request, Scopes};

    let origin = Host::new("192.168.1.5", 8443).unwrap();
    let mut sign = SignState::new();
    let mut n = 0u64;
    let started = sign
        .begin(
            nota_core::connect::oauth::Connect {
                slot: nota_core::connect::Slot::Task,
                kind: Kind::Google,
                both: false,
            },
            None,
            "192.168.1.9",
            &mut || {
                n += 1;
                n
            },
            Millis::ZERO,
        )
        .expect("begins");
    let url = authorize_url(&Authorize {
        kind: Kind::Google,
        client_id: "g-client",
        tenant: "",
        scopes: Scopes::Tasks,
        redirect_uri: redirect,
        started: &started,
    })
    .expect("an address");
    assert!(
        url.starts_with("http://192.168.1.5:8450/o/oauth2/v2/auth?"),
        "{url}"
    );
    assert!(url.contains("access_type=offline"));
    assert!(url.contains("redirect_uri=http%3A%2F%2F192.168.1.5%3A8450%2Fconnect%2F"));

    let client = Client {
        kind: Kind::Google,
        client_id: "g-client",
        secret: None,
        tenant: "",
        redirect_uri: redirect,
    };
    let code = Secret::from_text("code").unwrap();
    let request = redeem_request(&client, &code, &Pkce::new(&mut || 7)).expect("a request");
    assert_eq!(
        (request.host.clone(), request.path()),
        (origin.clone(), "/token")
    );
    let revoke = revoke_request(&Secret::from_text("refresh").unwrap()).expect("a request");
    assert_eq!(
        (revoke.host.clone(), revoke.path()),
        (origin.clone(), "/revoke")
    );

    let calendar = GoogleApi::new().expect("an api");
    let tasks = GoogleApi::tasks().expect("an api");
    assert_eq!(calendar.host(), &origin);
    assert_eq!(tasks.host(), &origin);
    let hosts = Hosts::provider(Kind::Google).expect("hosts");
    assert!(hosts.allows(&origin));
    for name in [
        "oauth2.googleapis.com",
        "www.googleapis.com",
        "tasks.googleapis.com",
    ] {
        assert!(
            !hosts.allows(&Host::new(name, 443).unwrap()),
            "{name}: the stand-in alone"
        );
    }
    assert!(!hosts.allows(&Host::new("192.168.1.5", 8450).unwrap()));
}

/// Only a developer build moves Microsoft's hosts: the one call sits in `firmware/src/main.rs`, in a function that exists only with
/// the `fake-service` feature, and nothing else in the firmware or the platform calls it.
#[test]
fn only_a_fake_service_build_moves_the_hosts() {
    use std::fs;
    use std::path::{Path, PathBuf};

    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).expect("a directory") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in ["firmware/src", "crates/platform/src", "crates/web/src"] {
        walk(&root.join(dir), &mut files);
    }
    let mut calls = Vec::new();
    for path in files {
        let text = fs::read_to_string(&path).expect("a source");
        let lines: Vec<&str> = text.lines().collect();
        for (n, line) in lines.iter().enumerate() {
            if line.contains("use_stand_in(") {
                let above: Vec<&str> = lines[..n].iter().rev().take(12).copied().collect();
                calls.push((path.display().to_string(), above.join("\n")));
            }
        }
    }
    assert_eq!(calls.len(), 1, "one call: {calls:?}");
    let (file, above) = &calls[0];
    assert!(file.ends_with("firmware/src/main.rs"), "{file}");
    assert!(
        above.contains(r#"#[cfg(feature = "fake-service")]"#),
        "the call sits in a function of the fake-service build: {above}"
    );
}

/// No Google host is written anywhere but where the stand-in's table reads it: a request built from a literal would keep
/// talking to the real service in a `fake-service` build.
#[test]
fn no_google_host_is_written_outside_the_endpoints_table() {
    use std::fs;
    use std::path::{Path, PathBuf};

    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).expect("a directory") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                if !path.ends_with("tests") {
                    walk(&path, out);
                }
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    walk(&src, &mut files);
    let names = [
        "\"oauth2.googleapis.com\"",
        "\"www.googleapis.com\"",
        "\"tasks.googleapis.com\"",
    ];
    let mut found = Vec::new();
    for path in files {
        let text = fs::read_to_string(&path).expect("a source");
        let code = text.split("#[cfg(test)]").next().unwrap_or_default();
        if names.iter().any(|n| code.contains(n)) {
            let name = path.strip_prefix(&src).unwrap().display().to_string();
            found.push(name);
        }
    }
    found.sort();
    assert_eq!(
        found,
        ["connect/endpoints.rs", "connect/google/wire.rs"],
        "the constants of the table"
    );
}

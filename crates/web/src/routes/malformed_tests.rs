// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Generated malformed requests through the gate and the routes: whatever parses as a request gets
//! an answer with a status, never a panic, and a
//! request with garbage for credentials is never let past a password.

use proptest::prelude::*;

use super::test_http::written;
use super::*;
use crate::fake::FakeBackend;
use crate::gate::Gate;
use crate::http;
use nota_core::time::Millis;

const PATHS: &[&str] = &[
    "/",
    "/settings",
    "/settings/network",
    "/settings/network/remove",
    "/settings/zone",
    "/settings/transcribe",
    "/settings/key",
    "/settings/reset",
    "/settings/outlet",
    "/settings/outlet/token",
    "/settings/password",
    "/settings/tokens",
    "/settings/tokens/revoke",
    "/settings/prices",
    "/settings/vocab",
    "/settings/update/check",
    "/settings/update/channel",
    "/settings/update/install",
    "/tx/all",
    "/tx/retry",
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
    "/setup",
    "/setup/password",
    "/setup/join",
    "/login",
    "/logout",
    "/r/1",
    "/r/1.wav",
    "/r/1.txt",
    "/r/1/delete",
    "/r/1/again",
    "/r/99999999999",
    "/projects",
    "/tasks",
    "/calendar",
    "/questions",
    "/api/v1/status",
    "/api/v1/memos",
    "/api/v1/memos/1",
    "/api/v1/tasks",
    "/api/v1/projects",
    "/api/v1/questions",
    "/api/v1/tags",
    "/api/v1/usage",
    "/api/lock",
    "/mcp",
];

fn path() -> impl Strategy<Value = String> {
    (
        proptest::sample::select(PATHS),
        prop_oneof![
            4 => Just(String::new()),
            3 => "(%[2-7][0-9A-Fa-f]|%C3%A9|[a-zA-Z0-9._~/-]){0,8}",
            1 => "[!-~]{0,8}",
        ],
        proptest::option::of(prop_oneof![
            4 => "([a-z_]{1,6}=(%[2-7][0-9A-Fa-f]|[a-zA-Z0-9._~-]){0,6}&?){0,4}",
            1 => "[!-~]{0,40}",
        ]),
    )
        .prop_map(|(path, tail, query)| {
            let mut target = format!("{path}{tail}");
            if let Some(query) = query {
                target.push('?');
                target.push_str(&query);
            }
            target
        })
}

fn form_body() -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(("[a-z_]{1,10}", "(%[2-7][0-9A-Fa-f]|[ -~]){0,30}"), 0..6).prop_map(
        |pairs| {
            pairs
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect::<Vec<_>>()
                .join("&")
                .into_bytes()
        },
    )
}

fn json_body() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        Just(br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#.to_vec()),
        Just(br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"x","arguments":{}}}"#.to_vec()),
        Just(br#"{"title":"x","state":"open","tags":["a"]}"#.to_vec()),
        "[ -~]{0,80}".prop_map(String::into_bytes),
        proptest::collection::vec(any::<u8>(), 0..80),
    ]
}

/// A request of any shape the parser accepts: a known path with a hostile tail, any method, form, JSON or noise for a body, and header values of any text.
/// Its credentials, when it has any, are put in by [`Draft::bytes`].
#[derive(Debug, Clone)]
struct Draft {
    head: String,
    body: Vec<u8>,
    with_credentials: bool,
}

impl Draft {
    fn bytes(&self, token: &str, cookie: &str) -> Vec<u8> {
        let mut head = self.head.clone();
        if self.with_credentials {
            head.push_str(&format!(
                "Authorization: Bearer {token}\r\nCookie: nota_s={cookie}\r\n"
            ));
        }
        head.push_str("\r\n");
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(&self.body);
        bytes
    }
}

fn draft() -> impl Strategy<Value = Draft> {
    (
        prop_oneof![Just("GET"), Just("POST"), Just("HEAD"), Just("PUT"), Just("DELETE")],
        path(),
        prop_oneof![form_body(), json_body(), proptest::collection::vec(any::<u8>(), 0..60)],
        prop_oneof![
            Just("application/x-www-form-urlencoded".to_string()),
            Just("application/json".to_string()),
            "[ -~]{0,30}",
        ],
        proptest::collection::vec(
            (
                prop_oneof![
                    Just("Cookie"),
                    Just("Authorization"),
                    Just("Origin"),
                    Just("Referer"),
                    Just("Sec-Fetch-Site"),
                    Just("Range"),
                    Just("If-None-Match"),
                    Just("Accept"),
                ],
                "[ -~]{0,50}",
            ),
            0..5,
        ),
        any::<bool>(),
    )
        .prop_map(|(method, target, body, media, fields, with_credentials)| {
            let mut head = format!(
                "{method} {target} HTTP/1.1\r\nHost: nota.local\r\nContent-Type: {media}\r\nContent-Length: {}\r\n",
                body.len()
            );
            for (name, value) in fields {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            Draft {
                head,
                body,
                with_credentials,
            }
        })
}

fn answered(response: Response) -> Result<(), TestCaseError> {
    let code = response.status().code();
    prop_assert!((100..600).contains(&code), "status {code}");
    let (bytes, _) = written(response);
    prop_assert!(bytes.starts_with(b"HTTP/1."));
    Ok(())
}

fn through(request: &Request<'_>, gate: &Gate, fake: &FakeBackend) -> Result<(), TestCaseError> {
    match gate.check(request, fake) {
        Some(response) => answered(response),
        None => answered(respond(request, fake)),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn a_ready_device_answers_any_request_it_can_read(draft in draft()) {
        let fake = FakeBackend::new(5);
        fake.set_setup_done(true);
        let gate = Gate::new().open();
        if let Ok(request) = http::parse(&draft.bytes("", "")) {
            through(&request, &gate, &fake)?;
        }
    }

    #[test]
    fn a_device_with_a_password_answers_any_request_it_can_read_to_whoever_is_in(
        draft in draft(),
        credentials in 0..3u8,
    ) {
        let fake = FakeBackend::new(5);
        fake.set_setup_done(true);
        fake.set_password("correct horse battery").expect("password set");
        let token = fake.add_token("laptop").expect("token made");
        let cookie = fake.open_session(Millis::new(0)).expect("session opened");
        let gate = Gate::new();
        let bytes = match credentials {
            0 => draft.bytes("not-the-token", "not-a-session"),
            1 => draft.bytes(&token, "not-a-session"),
            _ => draft.bytes("not-the-token", &cookie),
        };
        if let Ok(request) = http::parse(&bytes) {
            through(&request, &gate, &fake)?;
        }
    }

    #[test]
    fn garbage_for_credentials_never_passes_a_password(
        target in path(),
        cookie in "[ -~]{0,60}",
        authorization in "[ -~]{0,60}",
    ) {
        let fake = FakeBackend::new(5);
        fake.set_password("correct horse battery").expect("password set");
        let gate = Gate::new();
        let text = format!(
            "GET {target} HTTP/1.1\r\nHost: nota.local\r\nCookie: {cookie}\r\nAuthorization: {authorization}\r\n\r\n"
        );
        if let Ok(request) = http::parse(text.as_bytes()) {
            if crate::assets::find(request.path()).is_none() {
                prop_assert!(gate.check(&request, &fake).is_some(), "{text:?}");
            }
        }
    }
}

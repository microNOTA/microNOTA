// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Microsoft's token endpoint for the fake Graph: `POST /{tenant}/oauth2/v2.0/token` with a form, for the authorization code (PKCE
//! S256) and for the refresh token, with Microsoft's error bodies (`error`, `error_description` with `AADSTS` codes, `error_codes`).
//! What the browser does (`authorize`) is a call of the test's.

use std::collections::BTreeMap;

use nota_core::auth::hash::sha256;
use nota_core::connect::conv::Verb;
use serde_json::{json, Value};

use super::wire::{b64url, pair, pairs};
use super::{FakeGraph, Out};

/// What a refresh does to the refresh tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rotation {
    /// A new refresh token in the answer, the old one is `invalid_grant` from then on (the strict reading).
    Strict,
    /// A new refresh token in the answer, the old one works too (what Microsoft does for a while).
    Lenient,
    /// No refresh token in the answer: the device keeps the one it has.
    Absent,
}

#[derive(Debug, Clone)]
struct Code {
    value: String,
    redirect: String,
    challenge: String,
    scope: String,
    used: bool,
}

/// The sign-in side of the fake.
#[derive(Debug, Clone)]
pub(super) struct Oauth {
    client: String,
    secret: Option<String>,
    tenant: String,
    rotation: Rotation,
    codes: Vec<Code>,
    refresh: BTreeMap<String, String>,
    latest: Option<String>,
    access: Option<String>,
    revoked: bool,
    counter: u64,
    name: String,
    upn: String,
    pub access_ok: bool,
    pub access_left: Option<u32>,
    lifetime: Option<u32>,
    access_len: usize,
    refresh_len: usize,
    pub redeemed: u32,
    pub refreshed: u32,
}

impl Oauth {
    pub fn new() -> Oauth {
        Oauth {
            client: "client-1".to_owned(),
            secret: None,
            tenant: "common".to_owned(),
            rotation: Rotation::Strict,
            codes: Vec::new(),
            refresh: BTreeMap::new(),
            latest: None,
            access: None,
            revoked: false,
            counter: 0,
            name: "Ada Lovelace".to_owned(),
            upn: "ada@example.com".to_owned(),
            access_ok: true,
            access_left: None,
            lifetime: None,
            access_len: 1_200,
            refresh_len: 800,
            redeemed: 0,
            refreshed: 0,
        }
    }

    fn token(&mut self, tag: &str, len: usize) -> String {
        self.counter += 1;
        let mut t = format!("{tag}{:04}", self.counter);
        while t.len() < len {
            t.push('a');
        }
        t
    }
}

fn error(status: u16, error: &str, code: u32, text: &str) -> Out {
    Out::json(
        status,
        &json!({
            "error": error,
            "error_description": format!(
                "AADSTS{code}: {text}\r\nTrace ID: 0b1c2d3e-0000-0000-0000-000000000001\r\nCorrelation ID: 0b1c2d3e-0000-0000-0000-000000000002\r\nTimestamp: 2026-11-19 10:00:00Z"
            ),
            "error_codes": [code],
            "timestamp": "2026-11-19 10:00:00Z",
            "trace_id": "0b1c2d3e-0000-0000-0000-000000000001",
            "correlation_id": "0b1c2d3e-0000-0000-0000-000000000002",
            "error_uri": format!("https://login.microsoftonline.com/error?code={code}"),
        }),
    )
}

impl FakeGraph {
    /// The app registration the endpoint knows: its client id, and the secret of a confidential client (`None`: a public client,
    /// which a request carrying a `client_secret` is refused by, as Microsoft does with AADSTS700025).
    pub fn set_client(&mut self, id: &str, secret: Option<&str>) {
        self.oauth.client = id.to_owned();
        self.oauth.secret = secret.map(str::to_owned);
    }

    /// The tenant of the endpoint's path (`common` by default); another one is `invalid_request`.
    pub fn set_tenant(&mut self, tenant: &str) {
        self.oauth.tenant = tenant.to_owned();
    }

    pub fn set_rotation(&mut self, rotation: Rotation) {
        self.oauth.rotation = rotation;
    }

    /// The `name` and `preferred_username` of the `id_token`.
    pub fn set_account(&mut self, name: &str, upn: &str) {
        self.oauth.name = name.to_owned();
        self.oauth.upn = upn.to_owned();
    }

    /// The lengths of the access token and the refresh token the endpoint makes (Microsoft's are 1 to 2 KB).
    pub fn set_token_lengths(&mut self, access: usize, refresh: usize) {
        self.oauth.access_len = access;
        self.oauth.refresh_len = refresh;
    }

    /// What the browser does at `authorize`: a one-use code for the client, the redirect, the scope and the PKCE challenge.
    pub fn authorize(&mut self, redirect: &str, scope: &str, challenge: &str) -> String {
        let value = self.oauth.token("code", 400);
        self.oauth.codes.push(Code {
            value: value.clone(),
            redirect: redirect.to_owned(),
            challenge: challenge.to_owned(),
            scope: scope.to_owned(),
            used: false,
        });
        value
    }

    /// The user (or an admin) revokes the grant: every refresh is `invalid_grant` from now on.
    pub fn revoke_grants(&mut self) {
        self.oauth.revoked = true;
    }

    /// The grant works again (a new sign-in).
    pub fn restore_grants(&mut self) {
        self.oauth.revoked = false;
    }

    /// The refresh token handed out last.
    pub fn refresh_token(&self) -> Option<&str> {
        self.oauth.latest.as_deref()
    }

    /// The access token made last.
    pub fn access_token(&self) -> Option<&str> {
        self.oauth.access.as_deref()
    }

    /// How many refresh tokens would work now.
    pub fn live_refresh_tokens(&self) -> usize {
        self.oauth.refresh.len()
    }

    /// The access token expires: Graph answers `401` until the next token is made.
    pub fn expire_access(&mut self) {
        self.oauth.access_ok = false;
    }

    /// An access token serves this many Graph requests and then expires (`None`: until `expire_access`).
    pub fn set_access_requests(&mut self, requests: Option<u32>) {
        self.oauth.lifetime = requests;
        self.oauth.access_left = requests;
    }

    pub fn redeemed(&self) -> u32 {
        self.oauth.redeemed
    }

    pub fn refreshed(&self) -> u32 {
        self.oauth.refreshed
    }

    pub(super) fn token_endpoint(
        &mut self,
        verb: Verb,
        path: &str,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Out {
        let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
        let [tenant, "oauth2", "v2.0", "token"] = segments[..] else {
            return Out::status(404);
        };
        if verb != Verb::Post {
            return Out::status(405);
        }
        if tenant != self.oauth.tenant {
            return error(400, "invalid_request", 90_002, "Tenant not found.");
        }
        if !content_type.is_some_and(|t| t.starts_with("application/x-www-form-urlencoded")) {
            return error(
                400,
                "invalid_request",
                900_144,
                "The request body must contain the following parameter: 'grant_type'.",
            );
        }
        let form = pairs(&String::from_utf8_lossy(body), true);
        if pair(&form, "client_id") != Some(self.oauth.client.as_str()) {
            return error(
                400,
                "unauthorized_client",
                700_016,
                "Application with identifier was not found in the directory.",
            );
        }
        let sent = pair(&form, "client_secret");
        match (&self.oauth.secret, sent) {
            (None, Some(_)) => {
                return error(401, "invalid_client", 700_025, "Client is public so neither 'client_assertion' nor 'client_secret' should be presented.")
            }
            (Some(own), got) if got != Some(own.as_str()) => {
                return error(401, "invalid_client", 7_000_215, "Invalid client secret provided.")
            }
            _ => {}
        }
        match pair(&form, "grant_type") {
            Some("authorization_code") => self.redeem(&form),
            Some("refresh_token") => self.refresh(&form),
            Some(_) => error(
                400,
                "unsupported_grant_type",
                70_003,
                "The app requested an unsupported grant type.",
            ),
            None => error(
                400,
                "invalid_request",
                900_144,
                "The request body must contain the following parameter: 'grant_type'.",
            ),
        }
    }

    fn redeem(&mut self, form: &[(String, String)]) -> Out {
        let (Some(code), Some(redirect)) = (pair(form, "code"), pair(form, "redirect_uri")) else {
            return error(
                400,
                "invalid_request",
                900_144,
                "The request body must contain the following parameter: 'code'.",
            );
        };
        let Some(known) = self.oauth.codes.iter_mut().find(|c| c.value == code) else {
            return error(
                400,
                "invalid_grant",
                70_000,
                "The provided value for the 'code' parameter is not valid.",
            );
        };
        if known.used {
            return error(400, "invalid_grant", 54_005, "OAuth2 Authorization code was already redeemed, please retry with a new valid code or use an existing refresh token.");
        }
        known.used = true;
        if known.redirect != redirect {
            return error(
                400,
                "invalid_grant",
                50_011,
                "The redirect URI specified in the request does not match.",
            );
        }
        let Some(verifier) = pair(form, "code_verifier") else {
            return error(
                400,
                "invalid_request",
                9_002_325,
                "Proof Key for Code Exchange is required.",
            );
        };
        if b64url(&sha256(verifier.as_bytes())) != known.challenge {
            return error(400, "invalid_grant", 50_148, "The code_verifier does not match the code_challenge supplied in the authorization request for PKCE.");
        }
        let scope = known.scope.clone();
        self.oauth.redeemed += 1;
        let refresh = scope
            .split(' ')
            .any(|s| s == "offline_access")
            .then(|| self.oauth.token("0.A", self.oauth.refresh_len));
        if let Some(r) = &refresh {
            self.oauth.refresh.insert(r.clone(), scope.clone());
            self.oauth.latest = Some(r.clone());
        }
        self.tokens(&scope, refresh)
    }

    fn refresh(&mut self, form: &[(String, String)]) -> Out {
        let Some(old) = pair(form, "refresh_token") else {
            return error(
                400,
                "invalid_request",
                900_144,
                "The request body must contain the following parameter: 'refresh_token'.",
            );
        };
        if self.oauth.revoked {
            return error(400, "invalid_grant", 50_173, "The provided grant has expired due to it being revoked, a fresh auth token is needed.");
        }
        let Some(granted) = self.oauth.refresh.get(old).cloned() else {
            return error(
                400,
                "invalid_grant",
                70_000,
                "The provided value for the 'refresh_token' is not valid.",
            );
        };
        let scope = match pair(form, "scope") {
            Some(asked) if !asked.is_empty() => {
                let have: Vec<&str> = granted.split(' ').collect();
                if asked.split(' ').any(|s| !have.contains(&s)) {
                    return error(
                        400,
                        "invalid_scope",
                        70_011,
                        "The provided value for the input parameter 'scope' is not valid.",
                    );
                }
                asked.to_owned()
            }
            _ => granted.clone(),
        };
        self.oauth.refreshed += 1;
        let new = match self.oauth.rotation {
            Rotation::Absent => None,
            rotation => {
                let new = self.oauth.token("0.A", self.oauth.refresh_len);
                if rotation == Rotation::Strict {
                    self.oauth.refresh.remove(old);
                }
                self.oauth.refresh.insert(new.clone(), granted);
                self.oauth.latest = Some(new.clone());
                Some(new)
            }
        };
        self.tokens(&scope, new)
    }

    fn tokens(&mut self, scope: &str, refresh: Option<String>) -> Out {
        let access = self.oauth.token("EwA", self.oauth.access_len);
        self.oauth.access = Some(access.clone());
        self.oauth.access_ok = true;
        self.oauth.access_left = self.oauth.lifetime;
        let mut body = json!({
            "token_type": "Bearer",
            "scope": scope,
            "expires_in": 3599,
            "ext_expires_in": 3599,
            "access_token": access,
        });
        if let Some(refresh) = refresh {
            body["refresh_token"] = Value::String(refresh);
        }
        if scope.split(' ').any(|s| s == "openid") {
            body["id_token"] = Value::String(self.id_token());
        }
        Out::json(200, &body)
    }

    fn id_token(&self) -> String {
        let header = json!({"typ": "JWT", "alg": "RS256", "kid": "fake"});
        let claims = json!({
            "aud": self.oauth.client,
            "iss": "https://login.microsoftonline.com/9188040d-6c67-4c5b-b112-36a304b66dad/v2.0",
            "sub": "AAAAAAAAAAAAAAAAAAAAAIkzqFVrSaSaFHy782bbtaQ",
            "oid": "00000000-0000-0000-1234-5678abcdef01",
            "tid": "9188040d-6c67-4c5b-b112-36a304b66dad",
            "name": self.oauth.name,
            "preferred_username": self.oauth.upn,
            "ver": "2.0",
        });
        format!(
            "{}.{}.{}",
            b64url(header.to_string().as_bytes()),
            b64url(claims.to_string().as_bytes()),
            b64url(b"signature-not-checked")
        )
    }
}

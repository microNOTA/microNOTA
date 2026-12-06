// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Google's token endpoint and revoke endpoint for the fake: `POST /token` with a form, for the authorization code (PKCE S256) and
//! the refresh token, and `POST /revoke` with a `token`, with Google's error bodies (`error`, `error_description`). What the
//! browser does (`authorize`) is a call of the test's.

use std::collections::{BTreeMap, BTreeSet};

use nota_core::auth::hash::sha256;
use nota_core::connect::conv::Verb;
use serde_json::{json, Value};

use super::wire::{b64url, pair, pairs};
use super::{FakeGoogle, Out};

/// What a refresh does to the refresh tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rotation {
    /// Google's way: a refresh answers an access token only; the refresh token stays the same.
    Never,
    /// A new refresh token in the answer and the old one is `invalid_grant` from then on (if Google ever rotates).
    Strict,
    /// A new refresh token in the answer and the old one works too.
    Lenient,
}

#[derive(Debug, Clone)]
struct Code {
    value: String,
    redirect: String,
    challenge: String,
    scope: String,
    offline: bool,
    used: bool,
}

/// The sign-in side of the fake.
#[derive(Debug, Clone)]
pub(super) struct Oauth {
    client: String,
    secret: Option<String>,
    rotation: Rotation,
    codes: Vec<Code>,
    refresh: BTreeMap<String, String>,
    dead: BTreeSet<String>,
    latest: Option<String>,
    access: Option<String>,
    /// The scope of the access token handed out last; `None` until one is (every scope is allowed then).
    pub access_scope: Option<String>,
    revoked: bool,
    counter: u64,
    email: String,
    pub access_ok: bool,
    pub access_left: Option<u32>,
    lifetime: Option<u32>,
    access_len: usize,
    refresh_len: usize,
    pub redeemed: u32,
    pub refreshed: u32,
    pub revocations: u32,
}

impl Oauth {
    pub fn new() -> Oauth {
        Oauth {
            client: "client-1.apps.googleusercontent.com".to_owned(),
            secret: None,
            rotation: Rotation::Never,
            codes: Vec::new(),
            refresh: BTreeMap::new(),
            dead: BTreeSet::new(),
            latest: None,
            access: None,
            access_scope: None,
            revoked: false,
            counter: 0,
            email: "ada@example.com".to_owned(),
            access_ok: true,
            access_left: None,
            lifetime: None,
            access_len: 220,
            refresh_len: 103,
            redeemed: 0,
            refreshed: 0,
            revocations: 0,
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

fn error(status: u16, error: &str, description: &str) -> Out {
    Out::json(
        status,
        &json!({"error": error, "error_description": description}),
    )
}

impl FakeGoogle {
    /// The app registration the endpoint knows: its client id, and the secret that requests must carry (`None`: no secret is
    /// registered, and one that a request sends is ignored). With a secret, a request without it is `400 invalid_request` and a
    /// wrong one `401 invalid_client`.
    pub fn set_client(&mut self, id: &str, secret: Option<&str>) {
        self.oauth.client = id.to_owned();
        self.oauth.secret = secret.map(str::to_owned);
    }

    pub fn set_rotation(&mut self, rotation: Rotation) {
        self.oauth.rotation = rotation;
    }

    /// The `email` of the `id_token`.
    pub fn set_account(&mut self, email: &str) {
        self.oauth.email = email.to_owned();
    }

    /// The lengths of the access token and the refresh token the endpoint makes (Google's are about 200 and 100).
    pub fn set_token_lengths(&mut self, access: usize, refresh: usize) {
        self.oauth.access_len = access;
        self.oauth.refresh_len = refresh;
    }

    /// What the browser does at `authorize` with `access_type=offline`: a one-use code for the client, the redirect, the scope
    /// (space separated URLs) and the PKCE challenge (S256, base64url; empty for none).
    pub fn authorize(&mut self, redirect: &str, scope: &str, challenge: &str) -> String {
        self.authorize_with(redirect, scope, challenge, true)
    }

    /// The same without `access_type=offline` when `offline` is false: the answer to the code has no refresh token.
    pub fn authorize_with(
        &mut self,
        redirect: &str,
        scope: &str,
        challenge: &str,
        offline: bool,
    ) -> String {
        let value = self.oauth.token("4/0A", 90);
        self.oauth.codes.push(Code {
            value: value.clone(),
            redirect: redirect.to_owned(),
            challenge: challenge.to_owned(),
            scope: scope.to_owned(),
            offline,
            used: false,
        });
        value
    }

    /// The user revokes the app's access in their account (or a test-mode grant expires): every refresh is `invalid_grant` and
    /// the access token stops from now on.
    pub fn revoke_grants(&mut self) {
        self.oauth.revoked = true;
        self.oauth.access_ok = false;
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

    /// The access token expires: the API answers `401` until the next token is made.
    pub fn expire_access(&mut self) {
        self.oauth.access_ok = false;
    }

    /// An access token serves this many API requests and then expires (`None`: until `expire_access`).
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

    /// How many `revoke` requests took a token back.
    pub fn revocations(&self) -> u32 {
        self.oauth.revocations
    }

    /// `POST /token`.
    pub(super) fn token_endpoint(
        &mut self,
        verb: Verb,
        path: &str,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Out {
        match (path.trim_end_matches('/'), verb) {
            ("/token", Verb::Post) => {}
            ("/revoke", Verb::Post) => return self.revoke_endpoint(content_type, body),
            ("/token" | "/revoke", _) => return Out::status(405),
            _ => return html_404(),
        }
        if !is_form(content_type) {
            return error(
                400,
                "invalid_request",
                "Required parameter is missing: grant_type",
            );
        }
        let form = pairs(&String::from_utf8_lossy(body), true);
        if pair(&form, "client_id") != Some(self.oauth.client.as_str()) {
            return error(401, "invalid_client", "The OAuth client was not found.");
        }
        if let Some(own) = &self.oauth.secret {
            match pair(&form, "client_secret") {
                None => return error(400, "invalid_request", "client_secret is missing."),
                Some(got) if got != own => return error(401, "invalid_client", "Unauthorized"),
                Some(_) => {}
            }
        }
        match pair(&form, "grant_type") {
            Some("authorization_code") => self.redeem(&form),
            Some("refresh_token") => self.refresh(&form),
            Some(other) => error(
                400,
                "unsupported_grant_type",
                &format!("Invalid grant_type: {other}"),
            ),
            None => error(
                400,
                "invalid_request",
                "Required parameter is missing: grant_type",
            ),
        }
    }

    fn redeem(&mut self, form: &[(String, String)]) -> Out {
        let Some(code) = pair(form, "code") else {
            return error(
                400,
                "invalid_request",
                "Required parameter is missing: code",
            );
        };
        let Some(known) = self.oauth.codes.iter_mut().find(|c| c.value == code) else {
            return error(400, "invalid_grant", "Bad Request");
        };
        if std::mem::replace(&mut known.used, true) {
            return error(400, "invalid_grant", "Bad Request");
        }
        if pair(form, "redirect_uri") != Some(known.redirect.as_str()) {
            return error(400, "redirect_uri_mismatch", "Bad Request");
        }
        if !known.challenge.is_empty() {
            match pair(form, "code_verifier") {
                None => return error(400, "invalid_grant", "Missing code verifier."),
                Some(v) if b64url(&sha256(v.as_bytes())) != known.challenge => {
                    return error(400, "invalid_grant", "Invalid code verifier.")
                }
                Some(_) => {}
            }
        }
        let (scope, offline) = (known.scope.clone(), known.offline);
        self.oauth.redeemed += 1;
        let refresh = offline.then(|| self.oauth.token("1//0g", self.oauth.refresh_len));
        if let Some(r) = &refresh {
            self.oauth.refresh.insert(r.clone(), scope.clone());
            self.oauth.latest = Some(r.clone());
            self.oauth.revoked = false;
        }
        self.tokens(&scope, refresh)
    }

    fn refresh(&mut self, form: &[(String, String)]) -> Out {
        let Some(old) = pair(form, "refresh_token") else {
            return error(
                400,
                "invalid_request",
                "Required parameter is missing: refresh_token",
            );
        };
        let gone = || error(400, "invalid_grant", "Token has been expired or revoked.");
        if self.oauth.revoked || self.oauth.dead.contains(old) {
            return gone();
        }
        let Some(scope) = self.oauth.refresh.get(old).cloned() else {
            return error(400, "invalid_grant", "Bad Request");
        };
        self.oauth.refreshed += 1;
        let new = match self.oauth.rotation {
            Rotation::Never => None,
            rotation => {
                let new = self.oauth.token("1//0g", self.oauth.refresh_len);
                if rotation == Rotation::Strict {
                    self.oauth.refresh.remove(old);
                    self.oauth.dead.insert(old.to_owned());
                }
                self.oauth.refresh.insert(new.clone(), scope.clone());
                self.oauth.latest = Some(new.clone());
                Some(new)
            }
        };
        self.tokens(&scope, new)
    }

    fn tokens(&mut self, scope: &str, refresh: Option<String>) -> Out {
        let access = self.oauth.token("ya29.a0A", self.oauth.access_len);
        self.oauth.access = Some(access.clone());
        self.oauth.access_scope = Some(scope.to_owned());
        self.oauth.access_ok = true;
        self.oauth.access_left = self.oauth.lifetime;
        let mut body = json!({
            "access_token": access,
            "expires_in": 3599,
            "scope": scope,
            "token_type": "Bearer",
        });
        if let Some(refresh) = refresh {
            body["refresh_token"] = Value::String(refresh);
        }
        if scope.split(' ').any(|s| s == "openid") {
            body["id_token"] = Value::String(self.id_token(scope));
        }
        Out::json(200, &body)
    }

    fn id_token(&self, scope: &str) -> String {
        let header = json!({"alg": "RS256", "kid": "fake", "typ": "JWT"});
        let mut claims = json!({
            "iss": "https://accounts.google.com",
            "azp": self.oauth.client,
            "aud": self.oauth.client,
            "sub": "113100000000000000001",
            "at_hash": "fake-at-hash",
            "iat": 1_795_000_000,
            "exp": 1_795_003_600,
        });
        if scope.split(' ').any(|s| s == "email") {
            claims["email"] = Value::String(self.oauth.email.clone());
            claims["email_verified"] = Value::Bool(true);
        }
        format!(
            "{}.{}.{}",
            b64url(header.to_string().as_bytes()),
            b64url(claims.to_string().as_bytes()),
            b64url(b"signature-not-checked")
        )
    }

    /// `POST /revoke` with `token=`: a refresh token (or the access token) taken back ends the grant, with every token of it.
    fn revoke_endpoint(&mut self, content_type: Option<&str>, body: &[u8]) -> Out {
        if !is_form(content_type) {
            return error(400, "invalid_request", "Missing required parameter: token");
        }
        let form = pairs(&String::from_utf8_lossy(body), true);
        let Some(token) = pair(&form, "token") else {
            return error(400, "invalid_request", "Missing required parameter: token");
        };
        let live = self.oauth.refresh.contains_key(token)
            || (self.oauth.access.as_deref() == Some(token) && self.oauth.access_ok);
        if !live {
            return error(400, "invalid_token", "Token expired or revoked");
        }
        let dead: Vec<String> = std::mem::take(&mut self.oauth.refresh)
            .into_keys()
            .collect();
        self.oauth.dead.extend(dead);
        self.oauth.access_ok = false;
        self.oauth.revocations += 1;
        Out {
            body: String::new(),
            ..Out::status(200)
        }
    }
}

fn is_form(content_type: Option<&str>) -> bool {
    content_type.is_some_and(|t| t.starts_with("application/x-www-form-urlencoded"))
}

/// Google's page for a path no service has.
pub(super) fn html_404() -> Out {
    Out {
        body: "<!DOCTYPE html>\n<html lang=en>\n  <meta charset=utf-8>\n  <title>Error 404 (Not Found)!!1</title>\n  <p><b>404.</b> <ins>That\u{2019}s an error.</ins>\n  <p>The requested URL was not found on this server.  <ins>That\u{2019}s all we know.</ins>\n".to_owned(),
        ..Out::status(404)
    }
}

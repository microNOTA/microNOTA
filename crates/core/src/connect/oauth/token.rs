// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The token endpoint's requests: redeeming a code with its verifier, and renewing with a refresh token.
//!
//! A request is built from a [`Client`] (the user's client id, the secret only where one is stored, Microsoft's tenant, the
//! redirect address). Every secret goes into the body as a [`Piece::Secret`], percent-encoded in a buffer of its exact
//! size that is zeroed when the request drops; no URL, header or text of the conversation holds one.

use super::super::conv::{Auth, Body, HeaderName, Piece, Request, Verb};
use super::super::{endpoints, Kind, Secret};
use super::pkce::Pkce;
use super::url::{client_ok, redirect_ok, tenant_of, UrlError};
use crate::params::K_CONN_SECRET_MAX;
use crate::text::pct;

const FORM: &str = "application/x-www-form-urlencoded";

/// Why a token request cannot be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenError {
    /// The client id, tenant, redirect address or provider (see [`UrlError`]).
    Setup(UrlError),
    /// A secret whose encoded form is over `K_CONN_SECRET_MAX`.
    TooLong,
}

impl From<UrlError> for TokenError {
    fn from(error: UrlError) -> TokenError {
        TokenError::Setup(error)
    }
}

/// The user's registration with a provider, as a token request needs it.
#[derive(Clone, Copy)]
pub struct Client<'a> {
    pub kind: Kind,
    pub client_id: &'a str,
    /// Where the provider requires one for this client; whether Google needs one is not settled yet, so both variants are built.
    pub secret: Option<&'a Secret>,
    /// Microsoft only: the user's tenant, empty for `common`.
    pub tenant: &'a str,
    /// The address the sign-in returned to; the token request names the same one.
    pub redirect_uri: &'a str,
}

/// `grant_type=authorization_code`: the code the browser brought and the verifier made for this Connect.
pub fn redeem_request(
    client: &Client,
    code: &Secret,
    verifier: &Pkce,
) -> Result<Request, TokenError> {
    let mut form = Form::new(client)?;
    form.text("grant_type", "authorization_code");
    form.secret("code", code.expose())?;
    form.secret("code_verifier", verifier.verifier())?;
    form.text("client_id", client.client_id);
    form.text("redirect_uri", client.redirect_uri);
    form.client_secret(client)?;
    form.request(client)
}

/// `grant_type=refresh_token`; no `scope`, so the access keeps what the sign-in granted.
pub fn refresh_request(client: &Client, refresh: &Secret) -> Result<Request, TokenError> {
    let mut form = Form::new(client)?;
    form.text("grant_type", "refresh_token");
    form.secret("refresh_token", refresh.expose())?;
    form.text("client_id", client.client_id);
    form.client_secret(client)?;
    form.request(client)
}

/// Google's take-back of a sign-in: `POST /revoke` with the refresh token as `token`, nothing else. The token is a piece of its
/// own like every secret. Microsoft has no such request for this client.
pub fn revoke_request(token: &Secret) -> Result<Request, TokenError> {
    let mut body = Body::new();
    body.push(Piece::Text("token=".to_owned()));
    body.push(Piece::Secret(encoded(token.expose())?));
    let host = endpoints::google_token().ok_or(UrlError::NotOauth)?;
    let request = Request::new(Verb::Post, host, "/revoke")
        .and_then(|r| r.with_header(HeaderName::ContentType, FORM))
        .and_then(|r| r.with_body(body))
        .map_err(|_| TokenError::TooLong)?;
    Ok(request.with_auth(Auth::None))
}

/// A form body in pieces: the names and plain values as text, each secret's encoded value as its own piece.
struct Form {
    body: Body,
    text: String,
    started: bool,
}

impl Form {
    fn new(client: &Client) -> Result<Form, TokenError> {
        client_ok(client.client_id)?;
        redirect_ok(client.redirect_uri)?;
        match client.kind {
            Kind::Microsoft => {
                tenant_of(client.tenant)?;
            }
            Kind::Google => {}
            Kind::CalDav => return Err(UrlError::NotOauth.into()),
        }
        Ok(Form {
            body: Body::new(),
            text: String::new(),
            started: false,
        })
    }

    fn name(&mut self, name: &str) {
        if std::mem::replace(&mut self.started, true) {
            self.text.push('&');
        }
        self.text.push_str(name);
        self.text.push('=');
    }

    fn text(&mut self, name: &str, value: &str) {
        self.name(name);
        pct::encode_segment(value, &mut self.text);
    }

    fn secret(&mut self, name: &str, value: &str) -> Result<(), TokenError> {
        self.name(name);
        self.body.push(Piece::Text(std::mem::take(&mut self.text)));
        self.body.push(Piece::Secret(encoded(value)?));
        Ok(())
    }

    fn client_secret(&mut self, client: &Client) -> Result<(), TokenError> {
        match client.secret {
            Some(secret) => self.secret("client_secret", secret.expose()),
            None => Ok(()),
        }
    }

    fn request(mut self, client: &Client) -> Result<Request, TokenError> {
        if !self.text.is_empty() {
            self.body.push(Piece::Text(self.text));
        }
        let (host, path) = match client.kind {
            Kind::Google => (endpoints::google_token(), "/token".to_owned()),
            _ => (
                endpoints::microsoft_login(),
                format!("/{}/oauth2/v2.0/token", tenant_of(client.tenant)?),
            ),
        };
        let host = host.ok_or(UrlError::NotOauth)?;
        let request = Request::new(Verb::Post, host, &path)
            .and_then(|r| r.with_header(HeaderName::ContentType, FORM))
            .and_then(|r| r.with_header(HeaderName::Accept, "application/json"))
            .and_then(|r| r.with_body(self.body))
            .map_err(|_| TokenError::TooLong)?;
        Ok(request.with_auth(Auth::None))
    }
}

/// The percent-encoding of a secret value in a [`Secret`] of its own, made in one exactly sized buffer.
fn encoded(value: &str) -> Result<Secret, TokenError> {
    let size: usize = value
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
                1
            } else {
                3
            }
        })
        .sum();
    if size > K_CONN_SECRET_MAX {
        return Err(TokenError::TooLong);
    }
    let mut out = String::with_capacity(size);
    pct::encode_segment(value, &mut out);
    Secret::from_vec(out.into_bytes()).map_err(|_| TokenError::TooLong)
}

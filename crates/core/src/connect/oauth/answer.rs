// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the token endpoint (or the browser coming back with `error=…`) said, as one class, and the account label inside a
//! token answer's `id_token`.
//!
//! The classes are the ones the page has words for: [`TokenAnswer::Consent`] (the user declined, or has not consented),
//! [`TokenAnswer::Admin`] (an administrator must approve), [`TokenAnswer::InvalidClient`] (the client id or secret is
//! wrong), [`TokenAnswer::InvalidGrant`] (a used or expired code, a revoked or expired refresh token) and
//! [`TokenAnswer::Other`] with the provider's `error` word, which is cut to a safe alphabet. Nothing of the provider's
//! description travels: it is read for the class and dropped. A `5xx`, `429` or a lost connection is the conversation's
//! [`classify`](super::super::conv::classify) (*try again*), looked at first through [`TokenReader::answered`].

use std::fmt;

use serde::Deserialize;

use super::super::conv::{Answer, Flow, Head};
use super::super::{Secret, LABEL_MAX};
use crate::params::{K_CONN_ACCESS_MAX, K_CONN_SECRET_MAX};
use crate::settings::Wipe;
use crate::text::b64url;

/// A token answer is a few tokens and claims; one over this is a failure of the request.
const ANSWER_MAX: usize = 24 * 1024;
/// The claims of an `id_token`.
const CLAIMS_MAX: usize = 8 * 1024;
const WORD_MAX: usize = 64;

/// Which request an answer is to: a refresh token is only required in an answer to a code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grant {
    Code,
    Refresh,
}

/// The provider's `error` word, as far as it is safe to show: 1 to 64 letters, digits, `_`, `-` and `.`; anything else is
/// `unknown`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorWord(String);

impl ErrorWord {
    pub fn of(word: &str) -> ErrorWord {
        let plain = (1..=WORD_MAX).contains(&word.len())
            && word
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
        ErrorWord(if plain { word } else { "unknown" }.to_owned())
    }

    fn fixed(word: &str) -> ErrorWord {
        ErrorWord(word.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ErrorWord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a granted answer holds. The tokens are [`Secret`]s; the label is the account as the page shows it.
pub struct Granted {
    /// The access token, for this session's requests only (at most `K_CONN_ACCESS_MAX`).
    pub access: Secret,
    /// The refresh token: always there after a code, and after a refresh only when the provider rotated it.
    pub refresh: Option<Secret>,
    /// `email`, else `preferred_username`, else `name` of the `id_token`, read and not verified (it came over the verified
    /// connection); at most `LABEL_MAX` bytes.
    pub label: Option<String>,
}

impl fmt::Debug for Granted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Granted(***)")
    }
}

/// An answer of the token endpoint, or of the sign-in's return, as a class.
#[derive(Debug)]
pub enum TokenAnswer {
    Ok(Granted),
    Consent,
    Admin,
    InvalidClient,
    InvalidGrant,
    Other(ErrorWord),
}

#[derive(Deserialize)]
struct Raw {
    access_token: Option<String>,
    refresh_token: Option<String>,
    id_token: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

impl TokenAnswer {
    /// The class of an `error` word and, where the provider sent one, its description (read for Microsoft's `AADSTS` codes,
    /// then dropped). The browser's return (`error=access_denied`) and the endpoint's answer both come here.
    pub fn of_error(word: &str, description: Option<&str>) -> TokenAnswer {
        let described = |code: &str| description.is_some_and(|d| d.contains(code));
        if word == "admin_policy_enforced" || described("AADSTS90094") {
            return TokenAnswer::Admin;
        }
        if described("AADSTS65001") {
            return TokenAnswer::Consent;
        }
        match word {
            "access_denied" | "consent_required" | "interaction_required" | "login_required" => {
                TokenAnswer::Consent
            }
            "invalid_client" | "unauthorized_client" => TokenAnswer::InvalidClient,
            "invalid_grant" => TokenAnswer::InvalidGrant,
            other => TokenAnswer::Other(ErrorWord::of(other)),
        }
    }

    /// The class of an answer's status and body. A body that is not the endpoint's JSON, a missing token, a token over its
    /// limit, or no refresh token after a code is `Other` with a fixed word (`malformed`, `too_long`, `no_refresh_token`).
    pub fn parse(grant: Grant, status: u16, body: &[u8]) -> TokenAnswer {
        let Ok(raw) = serde_json::from_slice::<Raw>(body) else {
            return TokenAnswer::other_status(status);
        };
        if let Some(word) = raw.error.as_deref() {
            return TokenAnswer::of_error(word, raw.error_description.as_deref());
        }
        if !(200..300).contains(&status) {
            return TokenAnswer::other_status(status);
        }
        TokenAnswer::granted(grant, raw)
    }

    fn other_status(status: u16) -> TokenAnswer {
        let word = if (200..300).contains(&status) {
            "malformed".to_owned()
        } else {
            format!("http_{status}")
        };
        TokenAnswer::Other(ErrorWord::fixed(&word))
    }

    fn granted(grant: Grant, raw: Raw) -> TokenAnswer {
        let word = |w| TokenAnswer::Other(ErrorWord::fixed(w));
        let Some(access) = raw.access_token.filter(|t| !t.is_empty()) else {
            return word("malformed");
        };
        let refresh = raw.refresh_token.filter(|t| !t.is_empty());
        if access.len() > K_CONN_ACCESS_MAX
            || refresh
                .as_ref()
                .is_some_and(|t| t.len() > K_CONN_SECRET_MAX)
        {
            return word("too_long");
        }
        if grant == Grant::Code && refresh.is_none() {
            return word("no_refresh_token");
        }
        let label = raw.id_token.as_deref().and_then(label_from_id_token);
        let secret = |text: String| Secret::from_vec(text.into_bytes());
        let (Ok(access), Ok(refresh)) = (secret(access), refresh.map(secret).transpose()) else {
            return word("malformed");
        };
        TokenAnswer::Ok(Granted {
            access,
            refresh,
            label,
        })
    }
}

#[derive(Deserialize)]
struct Claims {
    email: Option<String>,
    preferred_username: Option<String>,
    name: Option<String>,
}

/// The account label from an `id_token`'s claims: `email`, else `preferred_username`, else `name`, without control
/// characters, cut to `LABEL_MAX` bytes at a character. The signature is not checked.
pub fn label_from_id_token(id_token: &str) -> Option<String> {
    let payload = id_token.split('.').nth(1)?;
    let claims: Claims = serde_json::from_slice(&b64url::decode(payload, CLAIMS_MAX)?).ok()?;
    [claims.email, claims.preferred_username, claims.name]
        .into_iter()
        .flatten()
        .map(|text| clip(text.trim()))
        .find(|text| !text.is_empty() && !text.chars().any(char::is_control))
}

fn clip(text: &str) -> String {
    let mut end = text.len().min(LABEL_MAX);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// Collects a token answer in pieces, bounded; [`TokenReader::finish`] classifies it. The body (it holds tokens) is zeroed
/// when the reader is dropped.
#[derive(Default)]
pub struct TokenReader {
    head: Option<Head>,
    body: Vec<u8>,
    over: bool,
}

impl TokenReader {
    pub fn new() -> TokenReader {
        TokenReader::default()
    }

    /// The status and headers, once they came: for [`classify`](super::super::conv::classify) of a status that is *try
    /// again* before the body is read as a [`TokenAnswer`].
    pub fn answered(&self) -> Option<&Head> {
        self.head.as_ref()
    }

    /// The class of what was collected. No answer, or a body over its bound, is `Other` (`no_answer`, `too_large`).
    pub fn finish(self, grant: Grant) -> TokenAnswer {
        let word = |w| TokenAnswer::Other(ErrorWord::fixed(w));
        match (&self.head, self.over) {
            (_, true) => word("too_large"),
            (None, _) => word("no_answer"),
            (Some(head), false) => TokenAnswer::parse(grant, head.status, &self.body),
        }
    }
}

impl Drop for TokenReader {
    fn drop(&mut self) {
        self.body.wipe();
    }
}

impl Answer for TokenReader {
    fn head(&mut self, head: &Head) -> Flow {
        self.head = Some(head.clone());
        Flow::Read
    }

    fn piece(&mut self, bytes: &[u8]) -> Flow {
        if self.body.len() + bytes.len() > ANSWER_MAX {
            self.over = true;
            return Flow::Stop;
        }
        self.body.extend_from_slice(bytes);
        Flow::Read
    }
}

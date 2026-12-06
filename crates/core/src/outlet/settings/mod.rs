// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The outlet's settings:
//! what the page's Outlet group keeps, the rules of the URL and the
//! token, and the words the NVS keys `outon`, `outurl`, `outtok` and `outsw` are read and written in.
//!
//! * [`OutletForm`] is what a save of the group changes: the switch, the URL, the seven kinds
//!   ([`Switches`](super::derive::Switches), the one kind set), **include transcripts**, **send
//!   audio** and **pull**. The token is not in it: it has its own changes (write-only).
//! * [`OutletSettings`] is what the application holds: the form and whether a token is set. The
//!   token itself is read only by the `tx` thread's request (never part of a view or a `Debug`).
//! * [`OutletUrl::parse`] and [`validate_token`] are the checks of the page; every refusal has its
//!   own message ([`UrlError`], [`TokenError`]).
//! * [`StoredOutlet`] is the NVS side as pure data: a key that was never stored reads as the
//!   default, so a device that ran an earlier version reads unchanged.
//! * [`OutletSettings::confirm`] decides whether a save needs the question "empty the outbox?";
//!   the page asks it, the settings logic only decides.
//!
//! `OutletForm` and `OutletSettings` have no token field; `OutletUrl::parse` and `parse_field` give a
//! `UrlError`, `validate_token` a `TokenError`; `OutletSettings::confirm(&form, outbox) -> Confirm` asks to
//! empty the outbox when the URL changed. `StoredOutlet` is the NVS words `outon`, `outurl`, `outsw`
//! (`outtok` is read apart). It is reached through `SettingsChange::{Outlet, SetOutletToken,
//! RemoveOutletToken}`, `Settings::{outlet, set_outlet, outlet_token, set_outlet_token, remove_outlet_token}`
//! and `App::{outlet, set_outlet}`.

use std::fmt;

use super::derive::Switches;
use crate::params::{K_OUT_TOKEN_MAX, K_OUT_URL_MAX};
use crate::settings::Secret;

#[cfg(test)]
mod tests;

/// An `https://` address as the page accepted it: trimmed, at most `K_OUT_URL_MAX`
/// bytes, printable ASCII, a host, no user name or password. `Debug` shows only the length: a
/// webhook's path is a secret of the user's.
#[derive(Clone, PartialEq, Eq)]
pub struct OutletUrl(String);

/// Why a URL was refused; [`fmt::Display`] is the page's message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlError {
    /// Nothing was entered (while `OUTLET` is on).
    Empty,
    /// Any scheme but `https`, or none (public certificates only).
    NotHttps,
    /// A user name or password in the address.
    UserInfo,
    TooLong {
        bytes: usize,
    },
    /// No host, a space, a control character or a character outside ASCII.
    Malformed,
}

const SCHEME: &str = "https://";

impl OutletUrl {
    /// Checks one address as typed. Surrounding spaces are dropped (a pasted line), nothing else.
    pub fn parse(text: &str) -> Result<OutletUrl, UrlError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(UrlError::Empty);
        }
        let Some((scheme, rest)) = text.split_once("://") else {
            return Err(UrlError::NotHttps);
        };
        if !scheme.eq_ignore_ascii_case("https") {
            return Err(UrlError::NotHttps);
        }
        if text.len() > K_OUT_URL_MAX {
            return Err(UrlError::TooLong { bytes: text.len() });
        }
        if !text.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(UrlError::Malformed);
        }
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.contains('@') {
            return Err(UrlError::UserInfo);
        }
        let host = authority.rsplit_once(':').map_or(authority, |(h, _)| h);
        if host.is_empty() {
            return Err(UrlError::Malformed);
        }
        Ok(OutletUrl(text.to_string()))
    }

    /// The page's field: empty text is no URL while `OUTLET` is off and a refusal while it is on.
    pub fn parse_field(text: &str, on: bool) -> Result<Option<OutletUrl>, UrlError> {
        match OutletUrl::parse(text) {
            Ok(url) => Ok(Some(url)),
            Err(UrlError::Empty) if !on => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for OutletUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "OutletUrl({} bytes)", self.0.len())
    }
}

impl fmt::Display for UrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UrlError::Empty => write!(f, "the URL is empty"),
            UrlError::NotHttps => write!(f, "the URL must start with {SCHEME}"),
            UrlError::UserInfo => write!(f, "the URL must not contain a user name or password"),
            UrlError::TooLong { bytes } => write!(
                f,
                "the URL is {bytes} bytes long; at most {K_OUT_URL_MAX} are allowed"
            ),
            UrlError::Malformed => write!(
                f,
                "the URL needs a host and may contain only printable ASCII characters, no spaces"
            ),
        }
    }
}

/// Why a token was refused; the text of the token is never part of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenError {
    Empty,
    TooLong { chars: usize },
    Characters,
}

impl fmt::Display for TokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TokenError::Empty => write!(f, "the token is empty"),
            TokenError::TooLong { chars } => write!(
                f,
                "the token has {chars} characters; at most {K_OUT_TOKEN_MAX} are allowed"
            ),
            TokenError::Characters => write!(
                f,
                "the token may contain only printable ASCII characters, no spaces"
            ),
        }
    }
}

/// Checks a token as entered: 1 to `K_OUT_TOKEN_MAX` printable ASCII characters, no
/// space, nothing trimmed (the same rule as the transcription key).
pub fn validate_token(text: &str) -> Result<Secret<String>, TokenError> {
    if text.is_empty() {
        return Err(TokenError::Empty);
    }
    if !text.chars().all(|c| c.is_ascii_graphic()) {
        return Err(TokenError::Characters);
    }
    if text.len() > K_OUT_TOKEN_MAX {
        return Err(TokenError::TooLong { chars: text.len() });
    }
    Ok(Secret::new(text.to_string()))
}

/// What a save of the page's Outlet group changes. The defaults:
/// off, no URL, all seven kinds, transcripts on, audio off, pull on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutletForm {
    pub on: bool,
    pub url: Option<OutletUrl>,
    pub switches: Switches,
    /// **Include transcripts**.
    pub transcripts: bool,
    /// **Send audio**.
    pub audio: bool,
    /// **Pull**.
    pub pull: bool,
}

impl OutletForm {
    pub const DEFAULT: OutletForm = OutletForm {
        on: false,
        url: None,
        switches: Switches::ALL,
        transcripts: true,
        audio: false,
        pull: true,
    };
}

/// The outlet's settings as the application holds them: the form and whether a token is set.
/// There is nowhere in it for the token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutletSettings {
    pub form: OutletForm,
    pub token_set: bool,
}

/// Whether a save needs the user's yes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirm {
    /// Save as it is.
    No,
    /// The URL changes and `count` events wait in the outbox: the page asks to empty it, naming
    /// the count. "Yes" empties the outbox and saves; "no" saves nothing.
    EmptyOutbox { count: u32 },
}

impl OutletSettings {
    pub const DEFAULT: OutletSettings = OutletSettings {
        form: OutletForm::DEFAULT,
        token_set: false,
    };

    /// `OUTLET` on with a URL: the outlet has somewhere to send (a missing token is allowed, the
    /// receiver may not ask for one).
    pub fn ready(&self) -> bool {
        self.form.on && self.form.url.is_some()
    }

    /// A changed URL does not send what happened before: with events in the outbox
    /// the save asks first. Turning `OUTLET` off and on again with the same URL changes nothing
    /// here, so it keeps the outbox; so does an empty outbox, whatever the URL.
    pub fn confirm(&self, next: &OutletForm, outbox: u32) -> Confirm {
        if outbox > 0 && self.form.url != next.url {
            Confirm::EmptyOutbox { count: outbox }
        } else {
            Confirm::No
        }
    }
}

/// `outsw` bits above the seven kinds: include transcripts, send audio, pull.
const SW_TRANSCRIPTS: u16 = 1 << 7;
const SW_AUDIO: u16 = 1 << 8;
const SW_PULL: u16 = 1 << 9;
/// What an absent `outsw` reads as: the seven kinds, transcripts and pull on, audio off.
const SW_DEFAULT: u16 = 0x7f | SW_TRANSCRIPTS | SW_PULL;

/// The four NVS entries as stored (`None`: the key is absent), read and written by the platform.
/// `Debug` shows the URL's length, like [`OutletUrl`] (the derived form printed it).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct StoredOutlet {
    /// `outon`: `u8`, 1 = on.
    pub on: Option<u8>,
    /// `outurl`: the URL text.
    pub url: Option<String>,
    /// `outsw`: `u16`, the bits above.
    pub switches: Option<u16>,
}

impl fmt::Debug for StoredOutlet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredOutlet")
            .field("on", &self.on)
            .field(
                "url",
                &self.url.as_ref().map(|url| format!("{} bytes", url.len())),
            )
            .field("switches", &self.switches)
            .finish()
    }
}

impl StoredOutlet {
    /// What the entries mean. An absent key is the default; a URL that no longer passes the check
    /// (damage) reads as none; bits above the three flags are ignored, so a later firmware may
    /// add some.
    pub fn read(&self, token_set: bool) -> OutletSettings {
        let word = self.switches.unwrap_or(SW_DEFAULT);
        OutletSettings {
            form: OutletForm {
                on: self.on == Some(1),
                url: self
                    .url
                    .as_deref()
                    .and_then(|text| OutletUrl::parse(text).ok()),
                switches: Switches::from_bits((word & 0x7f) as u8),
                transcripts: word & SW_TRANSCRIPTS != 0,
                audio: word & SW_AUDIO != 0,
                pull: word & SW_PULL != 0,
            },
            token_set,
        }
    }

    /// The entries a save writes for `form`: the URL absent when there is none.
    pub fn of(form: &OutletForm) -> StoredOutlet {
        let mut word = u16::from(form.switches.bits());
        if form.transcripts {
            word |= SW_TRANSCRIPTS;
        }
        if form.audio {
            word |= SW_AUDIO;
        }
        if form.pull {
            word |= SW_PULL;
        }
        StoredOutlet {
            on: Some(u8::from(form.on)),
            url: form.url.as_ref().map(|u| u.as_str().to_string()),
            switches: Some(word),
        }
    }
}

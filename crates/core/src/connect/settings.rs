// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a connection keeps in the encrypted NVS besides its secret:
//! the `c1`/`c2` blob and the client ids.
//!
//! [`ConnSettings`] is the blob's view: kind, epoch, two flags, the CalDAV address and user, an account label and the
//! Microsoft tenant, never a secret (that is a [`Secret`](super::Secret) under its own key). `encode` writes only what
//! `decode` reads back; `decode` of a blob that is longer than `BLOB_MAX`, cut off, of another version or out of its
//! limits is a named [`Defect`], and the caller reads the row as *not connected* ([`ConnSettings::read`]). [`ClientIds`]
//! are the user's Google and Microsoft client ids (`gcid`, `mcid`).

use std::fmt;

use super::slot::{Epoch, Kind};
use crate::params::{P_CONN_URL_MAX, P_CONN_USER_MAX};

/// The blob's version byte.
pub const BLOB_VERSION: u8 = 1;
/// The blob at its largest: 7 fixed bytes, four 2-byte lengths and the four texts at their limits is 591 B (the
/// limit allows 640).
pub const BLOB_MAX: usize = 640;
/// The account label: the address or name the page shows.
pub const LABEL_MAX: usize = 128;
/// A Microsoft tenant (a directory id or a domain).
pub const TENANT_MAX: usize = 64;
/// A client id.
pub const CLIENT_ID_MAX: usize = 256;

const FLAG_REMIND: u8 = 1;
const FLAG_SAME_ACCOUNT: u8 = 2;
const FIXED: usize = 1 + 1 + 4 + 1;

/// The four texts of the blob.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Url,
    User,
    Label,
    Tenant,
}

impl Field {
    pub const fn limit(self) -> usize {
        match self {
            Field::Url => P_CONN_URL_MAX,
            Field::User => P_CONN_USER_MAX,
            Field::Label => LABEL_MAX,
            Field::Tenant => TENANT_MAX,
        }
    }
}

/// Why a blob is not a connection: the row reads as not connected, and the page and the log can say which.
/// Never carries the blob's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Defect {
    /// Longer than `BLOB_MAX`.
    TooLarge,
    /// Cut off, or empty.
    Short,
    /// A version this firmware does not know (a later one, or none).
    Version,
    Kind,
    /// Zero or missing.
    Epoch,
    /// A flag bit this version does not know.
    Flags,
    /// A text over its limit.
    TooLong(Field),
    /// A text that is not UTF-8.
    Text,
    /// Bytes after the last text.
    Trailing,
    /// A CalDAV connection without an `https://` address, or without a user name.
    Address,
}

impl Defect {
    pub const fn name(self) -> &'static str {
        match self {
            Defect::TooLarge => "too_large",
            Defect::Short => "short",
            Defect::Version => "version",
            Defect::Kind => "kind",
            Defect::Epoch => "epoch",
            Defect::Flags => "flags",
            Defect::TooLong(Field::Url) => "url_too_long",
            Defect::TooLong(Field::User) => "user_too_long",
            Defect::TooLong(Field::Label) => "label_too_long",
            Defect::TooLong(Field::Tenant) => "tenant_too_long",
            Defect::Text => "text",
            Defect::Trailing => "trailing",
            Defect::Address => "address",
        }
    }
}

impl fmt::Display for Defect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl std::error::Error for Defect {}

/// One connection's settings (no secret). `Debug` prints the kind only: the address, user and label are the user's.
#[derive(Clone, PartialEq, Eq)]
pub struct ConnSettings {
    pub kind: Kind,
    pub epoch: Epoch,
    /// Reminders of the other side ring on the device.
    pub remind: bool,
    /// The Tasks row signs in with the Calendar row's account: one token serves both.
    pub same_account: bool,
    /// CalDAV only: the server address, `https`, at most `P_CONN_URL_MAX`.
    pub url: String,
    /// CalDAV only: the user name, at most `P_CONN_USER_MAX`.
    pub user: String,
    /// The account as the page shows it.
    pub label: String,
    /// Microsoft only.
    pub tenant: String,
}

impl fmt::Debug for ConnSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ConnSettings({})", self.kind.word())
    }
}

impl ConnSettings {
    /// A connection with nothing but its kind and epoch.
    pub fn new(kind: Kind, epoch: Epoch) -> ConnSettings {
        ConnSettings {
            kind,
            epoch,
            remind: false,
            same_account: false,
            url: String::new(),
            user: String::new(),
            label: String::new(),
            tenant: String::new(),
        }
    }

    /// The limits and the CalDAV rule: what `encode` writes and `decode` accepts.
    pub fn validate(&self) -> Result<(), Defect> {
        for (field, text) in [
            (Field::Url, &self.url),
            (Field::User, &self.user),
            (Field::Label, &self.label),
            (Field::Tenant, &self.tenant),
        ] {
            if text.len() > field.limit() {
                return Err(Defect::TooLong(field));
            }
        }
        if self.kind == Kind::CalDav && (!is_https(&self.url) || self.user.is_empty()) {
            return Err(Defect::Address);
        }
        Ok(())
    }

    /// The blob for the NVS; `Err` when `decode` would refuse it.
    pub fn encode(&self) -> Result<Vec<u8>, Defect> {
        self.validate()?;
        let flags =
            u8::from(self.remind) * FLAG_REMIND + u8::from(self.same_account) * FLAG_SAME_ACCOUNT;
        let texts = [&self.url, &self.user, &self.label, &self.tenant];
        let mut out = Vec::with_capacity(FIXED + 8 + texts.iter().map(|t| t.len()).sum::<usize>());
        out.push(BLOB_VERSION);
        out.push(self.kind.number());
        out.extend_from_slice(&self.epoch.get().to_le_bytes());
        out.push(flags);
        for text in texts {
            // `validate` bounded every text far below 64 KiB.
            out.extend_from_slice(&(text.len() as u16).to_le_bytes());
            out.extend_from_slice(text.as_bytes());
        }
        Ok(out)
    }

    /// Reads a blob. A longer, shorter or later-version blob, a text over its limit or a CalDAV row without an `https`
    /// address is a [`Defect`].
    pub fn decode(blob: &[u8]) -> Result<ConnSettings, Defect> {
        if blob.len() > BLOB_MAX {
            return Err(Defect::TooLarge);
        }
        let mut at = Reader { blob, at: 0 };
        if at.byte()? != BLOB_VERSION {
            return Err(Defect::Version);
        }
        let kind = Kind::from_number(at.byte()?).ok_or(Defect::Kind)?;
        let epoch = Epoch::new(u32::from_le_bytes(
            at.take(4)?.try_into().map_err(|_| Defect::Short)?,
        ))
        .ok_or(Defect::Epoch)?;
        let flags = at.byte()?;
        if flags & !(FLAG_REMIND | FLAG_SAME_ACCOUNT) != 0 {
            return Err(Defect::Flags);
        }
        let settings = ConnSettings {
            kind,
            epoch,
            remind: flags & FLAG_REMIND != 0,
            same_account: flags & FLAG_SAME_ACCOUNT != 0,
            url: at.text(Field::Url)?,
            user: at.text(Field::User)?,
            label: at.text(Field::Label)?,
            tenant: at.text(Field::Tenant)?,
        };
        if at.at != blob.len() {
            return Err(Defect::Trailing);
        }
        settings.validate()?;
        Ok(settings)
    }

    /// The row from what the NVS holds: absent or unreadable is *not connected*; the defect says which of the two.
    pub fn read(blob: Option<&[u8]>) -> Result<Option<ConnSettings>, Defect> {
        blob.map(ConnSettings::decode).transpose()
    }

    /// The address without user info (`https://user:pass@host/…` → `https://host/…`), for the export.
    pub fn url_for_export(&self) -> String {
        strip_userinfo(&self.url)
    }
}

struct Reader<'a> {
    blob: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], Defect> {
        let end = self.at.checked_add(n).ok_or(Defect::Short)?;
        let piece = self.blob.get(self.at..end).ok_or(Defect::Short)?;
        self.at = end;
        Ok(piece)
    }

    fn byte(&mut self) -> Result<u8, Defect> {
        Ok(self.take(1)?[0])
    }

    fn text(&mut self, field: Field) -> Result<String, Defect> {
        let len = usize::from(u16::from_le_bytes(
            self.take(2)?.try_into().map_err(|_| Defect::Short)?,
        ));
        if len > field.limit() {
            return Err(Defect::TooLong(field));
        }
        String::from_utf8(self.take(len)?.to_vec()).map_err(|_| Defect::Text)
    }
}

fn is_https(url: &str) -> bool {
    let rest = url.strip_prefix("https://").unwrap_or("");
    !rest.is_empty() && !rest.starts_with('/') && !url.chars().any(|c| c.is_control() || c == ' ')
}

fn strip_userinfo(url: &str) -> String {
    let Some(scheme_end) = url.find("://").map(|i| i + 3) else {
        return url.to_owned();
    };
    let rest = &url[scheme_end..];
    let authority_len = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    match rest[..authority_len].rfind('@') {
        Some(at) => format!("{}{}", &url[..scheme_end], &rest[at + 1..]),
        None => url.to_owned(),
    }
}

/// Why a client id was refused. Never carries the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientIdError {
    Empty,
    /// Longer than `CLIENT_ID_MAX`.
    TooLong,
    /// Not printable ASCII without a space.
    Characters,
    /// CalDAV has no client id.
    NotOauth,
    /// A tenant over `TENANT_MAX` or with a character other than letters, digits, `-` and `.`, or one for Google.
    Tenant,
    /// A client secret for Microsoft, whose app is a public client.
    Secret,
}

/// The user's Google and Microsoft client ids, `gcid` and `mcid` in the NVS, Microsoft's tenant (`mten`) and
/// whether Google's client secret is stored (the secret itself, `gcsec`, is never held here). They are not secrets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientIds {
    google: Option<String>,
    microsoft: Option<String>,
    tenant: String,
    google_secret: bool,
}

impl ClientIds {
    pub const GOOGLE_KEY: &'static str = "gcid";
    pub const MICROSOFT_KEY: &'static str = "mcid";
    /// The NVS key of Microsoft's tenant (a text, absent means `common`).
    pub const TENANT_KEY: &'static str = "mten";

    /// The NVS key of a kind's id.
    pub const fn key(kind: Kind) -> Option<&'static str> {
        match kind {
            Kind::Google => Some(ClientIds::GOOGLE_KEY),
            Kind::Microsoft => Some(ClientIds::MICROSOFT_KEY),
            Kind::CalDav => None,
        }
    }

    /// From what the NVS holds; a stored id that no longer passes reads as not set.
    pub fn stored(google: Option<&str>, microsoft: Option<&str>) -> ClientIds {
        let mut ids = ClientIds::default();
        for (kind, text) in [(Kind::Google, google), (Kind::Microsoft, microsoft)] {
            if let Some(text) = text {
                let _ = ids.set(kind, text);
            }
        }
        ids
    }

    pub fn get(&self, kind: Kind) -> Option<&str> {
        match kind {
            Kind::Google => self.google.as_deref(),
            Kind::Microsoft => self.microsoft.as_deref(),
            Kind::CalDav => None,
        }
    }

    /// Microsoft's tenant; empty when none was entered (the sign-in then uses `common`).
    pub fn tenant(&self) -> &str {
        &self.tenant
    }

    /// Letters, digits, `-` and `.`, at most `TENANT_MAX`; empty clears it. Nothing is trimmed.
    pub fn set_tenant(&mut self, text: &str) -> Result<(), ClientIdError> {
        let plain = text.len() <= TENANT_MAX
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
        if !plain {
            return Err(ClientIdError::Tenant);
        }
        self.tenant = text.to_owned();
        Ok(())
    }

    /// Whether Google's client secret is stored (the page says so and never shows it).
    pub const fn google_secret(&self) -> bool {
        self.google_secret
    }

    pub fn set_google_secret(&mut self, stored: bool) {
        self.google_secret = stored;
    }

    /// Nothing is trimmed: 1 to `CLIENT_ID_MAX` printable ASCII characters without a space.
    pub fn set(&mut self, kind: Kind, text: &str) -> Result<(), ClientIdError> {
        if text.is_empty() {
            return Err(ClientIdError::Empty);
        }
        if text.len() > CLIENT_ID_MAX {
            return Err(ClientIdError::TooLong);
        }
        if !text.chars().all(|c| c.is_ascii_graphic()) {
            return Err(ClientIdError::Characters);
        }
        match kind {
            Kind::Google => self.google = Some(text.to_owned()),
            Kind::Microsoft => self.microsoft = Some(text.to_owned()),
            Kind::CalDav => return Err(ClientIdError::NotOauth),
        }
        Ok(())
    }

    /// The page's save of one provider's client app, checked as a whole before anything changes: an empty `id` removes the id
    /// with its tenant and stored secret; else the id is set, Microsoft's tenant with it (empty: `common`), and `secret`
    /// says that Google's client secret is being stored (Microsoft's app is a public client: a secret is refused).
    pub fn apply(
        &mut self,
        kind: Kind,
        id: &str,
        tenant: &str,
        secret: bool,
    ) -> Result<(), ClientIdError> {
        let mut next = self.clone();
        if id.is_empty() {
            if kind == Kind::CalDav {
                return Err(ClientIdError::NotOauth);
            }
            next.clear(kind);
        } else {
            next.set(kind, id)?;
            match kind {
                Kind::Microsoft if secret => return Err(ClientIdError::Secret),
                Kind::Microsoft => next.set_tenant(tenant)?,
                _ if !tenant.is_empty() => return Err(ClientIdError::Tenant),
                _ => next.google_secret |= secret,
            }
        }
        *self = next;
        Ok(())
    }

    /// Removes a provider's id with what goes with it: Microsoft's tenant, Google's stored secret.
    pub fn clear(&mut self, kind: Kind) {
        match kind {
            Kind::Google => {
                self.google = None;
                self.google_secret = false;
            }
            Kind::Microsoft => {
                self.microsoft = None;
                self.tenant.clear();
            }
            Kind::CalDav => {}
        }
    }
}

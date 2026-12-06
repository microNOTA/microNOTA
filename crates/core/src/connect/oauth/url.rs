// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The provider's sign-in address (the one the browser is sent to) and the permissions each row asks for.

use super::super::{endpoints, Kind, CLIENT_ID_MAX, TENANT_MAX};
use super::state::Started;
use crate::text::pct;

/// The forwarding page every sign-in returns to (the redirect address the user registers with the provider).
pub const FORWARDING_PAGE: &str = "https://micronota.io/connect/";
/// Microsoft's tenant when the user entered none.
pub const DEFAULT_TENANT: &str = "common";

const GOOGLE_CALENDAR: [&str; 2] = [
    "https://www.googleapis.com/auth/calendar.events",
    "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
];
const GOOGLE_TASKS: &str = "https://www.googleapis.com/auth/tasks";

/// What a sign-in asks for: the calendar's events, the tasks, or both for one account on both rows. Never mail, files,
/// contacts or a profile beyond the name or address shown on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scopes {
    Calendar,
    Tasks,
    Both,
}

impl Scopes {
    const fn calendar(self) -> bool {
        matches!(self, Scopes::Calendar | Scopes::Both)
    }

    const fn tasks(self) -> bool {
        matches!(self, Scopes::Tasks | Scopes::Both)
    }

    /// The `scope` value (space separated) for a provider: Google's for `openid email` plus the calendar's two and the
    /// tasks' one; Microsoft's `openid profile offline_access` plus `Calendars.ReadWrite` and `Tasks.ReadWrite`.
    /// `None` for CalDAV, which does not sign in.
    pub fn of(self, kind: Kind) -> Option<String> {
        let mut scopes: Vec<&str> = Vec::new();
        match kind {
            Kind::Google => {
                scopes.extend(["openid", "email"]);
                if self.calendar() {
                    scopes.extend(GOOGLE_CALENDAR);
                }
                if self.tasks() {
                    scopes.push(GOOGLE_TASKS);
                }
            }
            Kind::Microsoft => {
                scopes.extend(["openid", "profile", "offline_access"]);
                if self.calendar() {
                    scopes.push("Calendars.ReadWrite");
                }
                if self.tasks() {
                    scopes.push("Tasks.ReadWrite");
                }
            }
            Kind::CalDav => return None,
        }
        Some(scopes.join(" "))
    }
}

/// Why an address or a request cannot be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlError {
    /// CalDAV signs in with a password, not with this.
    NotOauth,
    /// An empty client id, one over `CLIENT_ID_MAX`, or one with a character outside printable ASCII.
    ClientId,
    /// A tenant over `TENANT_MAX` or with a character other than letters, digits, `-` and `.`.
    Tenant,
    /// A redirect address that is not `http://` or `https://`, or holds a space, a control character or `#`.
    Redirect,
}

/// The tenant for Microsoft's addresses: the user's, or `common` when none was entered.
pub(super) fn tenant_of(tenant: &str) -> Result<&str, UrlError> {
    if tenant.is_empty() {
        return Ok(DEFAULT_TENANT);
    }
    let plain = tenant.len() <= TENANT_MAX
        && tenant
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
    plain.then_some(tenant).ok_or(UrlError::Tenant)
}

pub(super) fn client_ok(client_id: &str) -> Result<(), UrlError> {
    let plain = !client_id.is_empty()
        && client_id.len() <= CLIENT_ID_MAX
        && client_id.bytes().all(|b| b.is_ascii_graphic());
    plain.then_some(()).ok_or(UrlError::ClientId)
}

pub(super) fn redirect_ok(redirect_uri: &str) -> Result<(), UrlError> {
    let scheme = redirect_uri.starts_with("https://") || redirect_uri.starts_with("http://");
    let clean = !redirect_uri
        .chars()
        .any(|c| c.is_control() || c == ' ' || c == '#');
    (scheme && clean).then_some(()).ok_or(UrlError::Redirect)
}

/// Everything the sign-in address needs.
#[derive(Debug, Clone, Copy)]
pub struct Authorize<'a> {
    pub kind: Kind,
    pub client_id: &'a str,
    /// Microsoft only: the user's tenant, empty for `common`.
    pub tenant: &'a str,
    pub scopes: Scopes,
    /// The forwarding page ([`FORWARDING_PAGE`], or the stand-in's copy of it).
    pub redirect_uri: &'a str,
    pub started: &'a Started,
}

/// The address the page answers its `303` with: the code flow with S256, `response_mode=query`, and for Google the
/// refresh token's `access_type=offline` with `prompt=consent`.
pub fn authorize_url(a: &Authorize) -> Result<String, UrlError> {
    client_ok(a.client_id)?;
    redirect_ok(a.redirect_uri)?;
    let scope = a.scopes.of(a.kind).ok_or(UrlError::NotOauth)?;
    let mut url = match a.kind {
        Kind::Google => endpoints::google_authorize(),
        _ => format!(
            "{}/{}/oauth2/v2.0/authorize",
            endpoints::microsoft_authorize(),
            tenant_of(a.tenant)?
        ),
    };
    let mut query = Vec::from([
        ("client_id", a.client_id),
        ("response_type", "code"),
        ("redirect_uri", a.redirect_uri),
        ("scope", scope.as_str()),
        ("state", a.started.state.as_str()),
        ("code_challenge", a.started.challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("response_mode", "query"),
    ]);
    if a.kind == Kind::Google {
        query.extend([("access_type", "offline"), ("prompt", "consent")]);
    }
    for (i, (name, value)) in query.into_iter().enumerate() {
        url.push(if i == 0 { '?' } else { '&' });
        url.push_str(name);
        url.push('=');
        pct::encode_segment(value, &mut url);
    }
    Ok(url)
}

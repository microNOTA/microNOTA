// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A connector request as the `tx` thread carries it.
//!
//! A [`Request`] is a [`Verb`], a [`Host`], a path with its query, the kind of credential to attach, a few typed headers
//! and a body in pieces. The type cannot name `Authorization`, `Host`, `Content-Length` or `Transfer-Encoding` (the
//! carrier's own), and a host can only be an `https` host name: what leaves the device is checked
//! against the connection's hosts before it is sent ([`Hosts`](super::Hosts)).

use std::fmt;

use super::super::Secret;
use crate::params::K_CONN_BODY_MAX;

/// The longest path with its query: a Graph delta link is up to `CURSOR_MAX` (2 048 B) and a sync token rides in a body.
pub const PATH_MAX: usize = 4_096;
/// The longest header value (an `ETag`, a `Prefer` list, a media type).
pub const VALUE_MAX: usize = 512;
/// Headers on one request.
pub const HEADERS_MAX: usize = 8;
/// The longest host name (RFC 1035).
const NAME_MAX: usize = 253;

/// The methods the connectors use, the list of `https::Verb` (there is no `MKCALENDAR`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Verb {
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Propfind,
    Proppatch,
    Mkcol,
    Report,
}

impl Verb {
    pub const fn name(self) -> &'static str {
        match self {
            Verb::Get => "GET",
            Verb::Post => "POST",
            Verb::Put => "PUT",
            Verb::Patch => "PATCH",
            Verb::Delete => "DELETE",
            Verb::Propfind => "PROPFIND",
            Verb::Proppatch => "PROPPATCH",
            Verb::Mkcol => "MKCOL",
            Verb::Report => "REPORT",
        }
    }
}

/// The request headers a conversation may set. `Authorization` is [`Auth`]; the rest is the carrier's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HeaderName {
    Accept,
    ContentType,
    Depth,
    IfMatch,
    IfNoneMatch,
    Prefer,
}

impl HeaderName {
    pub const fn name(self) -> &'static str {
        match self {
            HeaderName::Accept => "Accept",
            HeaderName::ContentType => "Content-Type",
            HeaderName::Depth => "Depth",
            HeaderName::IfMatch => "If-Match",
            HeaderName::IfNoneMatch => "If-None-Match",
            HeaderName::Prefer => "Prefer",
        }
    }
}

/// Which credential of the connection the carrier attaches. The conversation never holds it: the password or the access
/// token stays with the thread that sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Auth {
    /// None: the token endpoints (the body holds what they need) and discovery before a credential is asked for.
    None,
    /// `Basic` with the connection's user name and app password (CalDAV).
    Basic,
    /// `Bearer` with the access token of the session (Microsoft, Google).
    Bearer,
}

/// A server address: a lower-case host name and a port. Never a user name, an IPv6 literal or a scheme: requests are
/// `https` only.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Host {
    name: String,
    port: u16,
}

impl Host {
    pub const HTTPS_PORT: u16 = 443;

    /// `None` unless `name` is a DNS name or an IPv4 address (letters, digits, `-` and `.`, labels of 1 to 63 characters
    /// not starting or ending with `-`; one trailing dot is dropped; the case is folded) and `port` is not zero.
    pub fn new(name: &str, port: u16) -> Option<Host> {
        let name = name.strip_suffix('.').unwrap_or(name);
        let valid = !name.is_empty()
            && name.len() <= NAME_MAX
            && name.split('.').all(|label| {
                (1..=63).contains(&label.len())
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            });
        (valid && port != 0).then(|| Host {
            name: name.to_ascii_lowercase(),
            port,
        })
    }

    /// The host of an `https://` address, ignoring user info, path, query and fragment.
    pub fn of_url(url: &str) -> Option<Host> {
        Host::split_url(url).map(|(host, _)| host)
    }

    /// An `https://` address as its host and its path with the query (`/` when there is none). A fragment, a control
    /// character, a space or a backslash anywhere refuses it, as does a path over [`PATH_MAX`]. User info is dropped,
    /// so `https://good.example@evil.example/` is `evil.example`.
    pub fn split_url(url: &str) -> Option<(Host, String)> {
        let scheme = url.get(..8)?;
        if !scheme.eq_ignore_ascii_case("https://") {
            return None;
        }
        let rest = &url[8..];
        if rest
            .chars()
            .any(|c| c.is_control() || matches!(c, ' ' | '\\' | '#'))
        {
            return None;
        }
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(end);
        let authority = authority
            .rsplit_once('@')
            .map_or(authority, |(_, host)| host);
        let (name, port) = match authority.rsplit_once(':') {
            Some((name, port)) => (
                name,
                port.parse::<u16>()
                    .ok()
                    .filter(|_| port.bytes().all(|b| b.is_ascii_digit()))?,
            ),
            None => (authority, Host::HTTPS_PORT),
        };
        let host = Host::new(name, port)?;
        let path = match tail {
            "" => "/".to_owned(),
            t if t.starts_with('?') => format!("/{t}"),
            t => t.to_owned(),
        };
        (path.len() <= PATH_MAX).then_some((host, path))
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// `https://host[:port]` followed by `path`, for the carrier.
    pub fn url(&self, path: &str) -> String {
        if self.port == Host::HTTPS_PORT {
            format!("https://{}{path}", self.name)
        } else {
            format!("https://{}:{}{path}", self.name, self.port)
        }
    }
}

/// One piece of a body: text, or a secret that goes out as it is (the builder encodes it first where the format needs).
#[derive(Clone)]
pub enum Piece {
    Text(String),
    Secret(Secret),
}

impl Piece {
    pub fn bytes(&self) -> &[u8] {
        match self {
            Piece::Text(text) => text.as_bytes(),
            Piece::Secret(secret) => secret.expose().as_bytes(),
        }
    }
}

/// A request body in pieces, so a secret is never copied into a text of the conversation's own.
#[derive(Clone, Default)]
pub struct Body(Vec<Piece>);

impl Body {
    pub fn new() -> Body {
        Body(Vec::new())
    }

    pub fn text(text: impl Into<String>) -> Body {
        Body(vec![Piece::Text(text.into())])
    }

    pub fn push(&mut self, piece: Piece) {
        self.0.push(piece);
    }

    pub fn pieces(&self) -> &[Piece] {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.iter().map(|piece| piece.bytes().len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl fmt::Debug for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Body({} pieces, {} B)", self.0.len(), self.len())
    }
}

/// Why a request cannot be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestError {
    /// Not an `https` address with a host name.
    Address,
    /// A path that does not start with `/`, holds a control character, a space, `#` or `\`, or is over [`PATH_MAX`].
    Path,
    /// A header value with a control character or over [`VALUE_MAX`], or more than [`HEADERS_MAX`] headers.
    Header,
    /// A body over `K_CONN_BODY_MAX`.
    Body,
}

/// One request of a conversation.
#[derive(Clone)]
pub struct Request {
    pub verb: Verb,
    pub host: Host,
    pub auth: Auth,
    path: String,
    headers: Vec<(HeaderName, String)>,
    body: Body,
}

impl Request {
    pub fn new(verb: Verb, host: Host, path: &str) -> Result<Request, RequestError> {
        let clean = !path
            .chars()
            .any(|c| c.is_control() || matches!(c, ' ' | '#' | '\\'));
        if !path.starts_with('/') || !clean || path.len() > PATH_MAX {
            return Err(RequestError::Path);
        }
        Ok(Request {
            verb,
            host,
            auth: Auth::None,
            path: path.to_owned(),
            headers: Vec::new(),
            body: Body::new(),
        })
    }

    /// A request to a whole `https://` address (a delta link, a `Location`).
    pub fn to_url(verb: Verb, url: &str) -> Result<Request, RequestError> {
        let (host, path) = Host::split_url(url).ok_or(RequestError::Address)?;
        Request::new(verb, host, &path)
    }

    pub fn with_auth(mut self, auth: Auth) -> Request {
        self.auth = auth;
        self
    }

    /// Sets a header; a second one of the same name replaces the first.
    pub fn with_header(mut self, name: HeaderName, value: &str) -> Result<Request, RequestError> {
        if value.len() > VALUE_MAX || value.chars().any(char::is_control) {
            return Err(RequestError::Header);
        }
        self.headers.retain(|(n, _)| *n != name);
        if self.headers.len() >= HEADERS_MAX {
            return Err(RequestError::Header);
        }
        self.headers.push((name, value.to_owned()));
        Ok(self)
    }

    pub fn with_body(mut self, body: Body) -> Result<Request, RequestError> {
        if body.len() > K_CONN_BODY_MAX {
            return Err(RequestError::Body);
        }
        self.body = body;
        Ok(self)
    }

    /// The path with its query. It can hold an id or a cursor: never log it.
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn header(&self, name: HeaderName) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn headers(&self) -> impl Iterator<Item = (HeaderName, &str)> {
        self.headers.iter().map(|(n, v)| (*n, v.as_str()))
    }

    pub fn body(&self) -> &Body {
        &self.body
    }

    /// The whole address, for the carrier.
    pub fn url(&self) -> String {
        self.host.url(&self.path)
    }
}

/// Prints the method and sizes only: the path, the headers and the body can hold ids, cursors and secrets.
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Request({} {:?}, path {} B, {:?})",
            self.verb.name(),
            self.auth,
            self.path.len(),
            self.body
        )
    }
}

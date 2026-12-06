// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What every request passes before a route acts on it: the cross-site
//! guard for state-changing requests, the `Host` check against DNS rebinding (which
//! is also the captive-portal landing), and recording ids.
//!
//! A recording reaches the card only as a [`RecordingId`]: the backend turns it into the one file
//! name of `Library::recording_path`, so no text from a request is ever part of a path.

use std::net::IpAddr;

use nota_core::recording::RecordingId;

use crate::http::{Head, Response, StatusCode};

/// Digits of the largest [`RecordingId`].
const ID_DIGITS: usize = 7;
const _: () = assert!(RecordingId::MAX == 9_999_999);

const HTTP: &str = "http://";
const DEFAULT_PORT: u16 = 80;

/// Where the page is served: the address the browser reached and the names that lead to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    addr: IpAddr,
    port: u16,
    names: Vec<String>,
}

impl Site {
    pub fn new(addr: IpAddr, port: u16) -> Site {
        Site {
            addr,
            port,
            names: Vec::new(),
        }
    }

    /// A host name that also leads here (`nota.local`, the fallback name).
    pub fn with_name(mut self, name: &str) -> Site {
        self.names
            .push(name.trim_end_matches('.').to_ascii_lowercase());
        self
    }

    pub fn addr(&self) -> IpAddr {
        self.addr
    }

    /// Whether a `Host` header names this site: the address or one of the names, and the port.
    pub fn is_host(&self, host: Option<&str>) -> bool {
        let Some((name, port)) = host.and_then(authority) else {
            return false;
        };
        port == self.port
            && (name.parse::<IpAddr>().ok() == Some(self.addr) || self.names.contains(&name))
    }

    /// `http://<addr>/` (with the port unless it is 80).
    pub fn home(&self) -> String {
        let host = match self.addr {
            IpAddr::V4(ip) => ip.to_string(),
            IpAddr::V6(ip) => format!("[{ip}]"),
        };
        if self.port == DEFAULT_PORT {
            format!("{HTTP}{host}/")
        } else {
            format!("{HTTP}{host}:{}/", self.port)
        }
    }

    /// The answer to a request for another host: 302 to [`Site::home`].
    pub fn redirect(&self) -> Response {
        Response::new(StatusCode::FOUND).header("Location", self.home())
    }
}

/// Host and port of `host[:port]` or `[v6][:port]`; the host in lower case without a final dot.
fn authority(text: &str) -> Option<(String, u16)> {
    let (host, port) = if let Some(rest) = text.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        host.parse::<std::net::Ipv6Addr>().ok()?;
        let port = if after.is_empty() {
            None
        } else {
            Some(after.strip_prefix(':')?)
        };
        (host, port)
    } else {
        match text.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (text, None),
        }
    };
    let port = match port {
        None => DEFAULT_PORT,
        Some(digits) if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) => {
            digits.parse().ok()?
        }
        Some(_) => return None,
    };
    let host = host.trim_end_matches('.');
    if host.is_empty() || host.contains(['/', '@', ' ']) {
        return None;
    }
    Some((host.to_ascii_lowercase(), port))
}

/// Whether a state-changing request (every `POST`) may act.
///
/// `Sec-Fetch-Site`, when sent, decides alone: `same-origin` or `none` (typed or bookmarked) are
/// accepted, `same-site` and `cross-site` refused (`nota.local` and another `.local` device are
/// the same site). Otherwise an `Origin` must name the `Host`; otherwise a `Referer` must be on the
/// `Host`. A request with none of them comes from a local tool, not a browser page: accepted.
pub fn may_change(head: &Head<'_>) -> bool {
    if let Some(site) = head.header("sec-fetch-site") {
        return site.eq_ignore_ascii_case("same-origin") || site.eq_ignore_ascii_case("none");
    }
    let host = head.header("host").and_then(authority);
    if let Some(origin) = head.header("origin") {
        return origin_is_host(origin, host.as_ref());
    }
    if let Some(referer) = head.header("referer") {
        return same_host(referer, host.as_ref());
    }
    true
}

/// Whether an `Origin` header value is the bare `http://` origin of `host`.
fn origin_is_host(origin: &str, host: Option<&(String, u16)>) -> bool {
    let bare = http_authority(origin).is_some_and(|(rest, end)| rest.len() == end);
    bare && same_host(origin, host)
}

/// MCP's rule against DNS rebinding: a request that names an `Origin` must name the device (the
/// `Host` it was sent to); one without, from a script or an agent, passes. `Sec-Fetch-Site` is not
/// asked: the origin is the transport's own check.
pub fn origin_is_device(head: &Head<'_>) -> bool {
    head.header("origin").is_none_or(|origin| {
        origin_is_host(origin, head.header("host").and_then(authority).as_ref())
    })
}

/// Whether an `http://` origin or URL names `host`.
fn same_host(url: &str, host: Option<&(String, u16)>) -> bool {
    let Some((rest, end)) = http_authority(url) else {
        return false;
    };
    host.is_some() && authority(&rest[..end]).as_ref() == host
}

/// The text after `http://` and where its authority ends.
fn http_authority(url: &str) -> Option<(&str, usize)> {
    let scheme = url.get(..HTTP.len())?;
    if !scheme.eq_ignore_ascii_case(HTTP) {
        return None;
    }
    let rest = &url[HTTP.len()..];
    Some((rest, rest.find(['/', '?', '#']).unwrap_or(rest.len())))
}

/// A recording id from a URL: 1 to 7 ASCII digits, no leading zero (one URL per recording).
pub fn parse_id(text: &str) -> Option<RecordingId> {
    let bytes = text.as_bytes();
    if bytes.is_empty()
        || bytes.len() > ID_DIGITS
        || bytes[0] == b'0'
        || !bytes.iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    text.parse().ok().and_then(RecordingId::new)
}

/// Digits of an item number in a URL (`/t/{id}`, `/r/{n}/undo/{k}`): the ids of the agenda are
/// `u32`s, and nine digits always fit one.
const NUMBER_DIGITS: usize = 9;

/// An item number from a URL: 1 to 9 ASCII digits, no leading zero, not zero (one URL per item).
pub fn parse_number(text: &str) -> Option<u32> {
    let bytes = text.as_bytes();
    if bytes.is_empty()
        || bytes.len() > NUMBER_DIGITS
        || bytes[0] == b'0'
        || !bytes.iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    text.parse().ok()
}

/// What a `/r/…` URL asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingAction {
    /// `/r/{n}`: the memo detail
    Detail,
    /// `/r/{n}.wav`
    Audio,
    /// `/r/{n}.txt`: the transcript as a file
    Transcript,
    /// `/r/{n}/delete`
    Delete,
    /// `/r/{n}/again`: the detail's process again
    Again,
}

/// The recording and action of a decoded request path, `None` for anything that is not exactly
/// `/r/{n}`, `/r/{n}.wav`, `/r/{n}.txt`, `/r/{n}/delete` or `/r/{n}/again`.
pub fn recording_target(path: &str) -> Option<(RecordingId, RecordingAction)> {
    let rest = path.strip_prefix("/r/")?;
    if let Some(n) = rest.strip_suffix("/again") {
        return parse_id(n).map(|id| (id, RecordingAction::Again));
    }
    if let Some(n) = rest.strip_suffix(".wav") {
        return parse_id(n).map(|id| (id, RecordingAction::Audio));
    }
    if let Some(n) = rest.strip_suffix(".txt") {
        return parse_id(n).map(|id| (id, RecordingAction::Transcript));
    }
    if let Some(n) = rest.strip_suffix("/delete") {
        return parse_id(n).map(|id| (id, RecordingAction::Delete));
    }
    parse_id(rest).map(|id| (id, RecordingAction::Detail))
}

#[cfg(test)]
mod tests;

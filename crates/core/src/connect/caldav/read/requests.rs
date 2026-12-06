// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The four requests of a read: the change report, the plain listing, the time-range query and the multiget.
//!
//! Every body asks for the least: `getetag` for a listing, `getetag` and `calendar-data` for a multiget. The paths and hrefs are the
//! server's own, still percent-encoded; only XML's markup characters are escaped when one goes into a body.

use crate::connect::conv::{Auth, Body, HeaderName, Host, Request, RequestError, Verb};
use crate::date::CivilDate;

const XML: &str = "application/xml; charset=utf-8";
const HEAD: &str = r#"<?xml version="1.0" encoding="utf-8"?>"#;
const NS: &str = r#"xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav""#;

fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            other => out.push(other),
        }
    }
}

fn build(
    verb: Verb,
    host: &Host,
    path: &str,
    depth: &str,
    body: String,
) -> Result<Request, RequestError> {
    Request::new(verb, host.clone(), path)?
        .with_auth(Auth::Basic)
        .with_header(HeaderName::Depth, depth)?
        .with_header(HeaderName::ContentType, XML)?
        .with_body(Body::text(body))
}

/// `REPORT sync-collection`, from `token` (none: everything). It never asks for a limit: Nextcloud refuses one on an initial
/// report (`507`) and, on a token, cuts the report silently and answers the token of the last change, so the rest is lost.
pub(super) fn sync(
    host: &Host,
    collection: &str,
    token: Option<&str>,
) -> Result<Request, RequestError> {
    let mut body = format!(r#"{HEAD}<d:sync-collection {NS}>"#);
    match token {
        Some(token) => {
            body.push_str("<d:sync-token>");
            escape(token, &mut body);
            body.push_str("</d:sync-token>");
        }
        None => body.push_str("<d:sync-token/>"),
    }
    body.push_str(
        "<d:sync-level>1</d:sync-level><d:prop><d:getetag/></d:prop></d:sync-collection>",
    );
    build(Verb::Report, host, collection, "0", body)
}

/// `PROPFIND` of depth 1: the `ETag` of every member (the way to list a server without `sync-collection`).
pub(super) fn listing(host: &Host, collection: &str) -> Result<Request, RequestError> {
    let body = format!(
        r#"{HEAD}<d:propfind {NS}><d:prop><d:getetag/><d:resourcetype/></d:prop></d:propfind>"#
    );
    build(Verb::Propfind, host, collection, "1", body)
}

/// `REPORT calendar-query` for the events that touch the days `from` to `to` (a day of margin each side, in UTC: the server
/// answers for instants, the device's zone is not the server's), `ETag`s only.
pub(super) fn query(
    host: &Host,
    collection: &str,
    from: CivilDate,
    to: CivilDate,
) -> Result<Request, RequestError> {
    let at = |date: Option<CivilDate>, fallback: CivilDate| {
        let d = date.unwrap_or(fallback);
        format!("{:04}{:02}{:02}T000000Z", d.year(), d.month(), d.day())
    };
    let (start, end) = (at(from.add_days(-1), from), at(to.add_days(2), to));
    let body = format!(
        r#"{HEAD}<c:calendar-query {NS}><d:prop><d:getetag/></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"><c:time-range start="{start}" end="{end}"/></c:comp-filter></c:comp-filter></c:filter></c:calendar-query>"#
    );
    build(Verb::Report, host, collection, "1", body)
}

/// `REPORT calendar-multiget` of these hrefs.
pub(super) fn multiget(
    host: &Host,
    collection: &str,
    hrefs: &[String],
) -> Result<Request, RequestError> {
    let mut body = format!(
        r#"{HEAD}<c:calendar-multiget {NS}><d:prop><d:getetag/><c:calendar-data/></d:prop>"#
    );
    for href in hrefs {
        body.push_str("<d:href>");
        escape(href, &mut body);
        body.push_str("</d:href>");
    }
    body.push_str("</c:calendar-multiget>");
    build(Verb::Report, host, collection, "1", body)
}

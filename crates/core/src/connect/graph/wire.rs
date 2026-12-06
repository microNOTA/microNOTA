// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What every Graph conversation shares: the API host and how a request to it is made ([`Api`]), the `Prefer` header, the
//! error the table does not know ([`Special`]: an expired delta), JSON text that borrows from the buffer it was read from
//! ([`Text`], [`Page`]), and the wall-clock texts Graph writes ([`Wall`], [`iso`]).
//!
//! * Every request is `Auth::Bearer` to the one API host, with the one `Prefer` header (ids that survive a move, UTC times,
//!   text bodies, the page size). A `nextLink` or `deltaLink` is asked as it was given, on the same host only: the link carries
//!   its own query, but not the preferences, so they are sent again.
//! * An answer is held whole in one buffer (at most `K_CONN_BODY_MAX`, counted by the [`Probe`](crate::connect::conv::Probe))
//!   and read with borrowed strings: a text without escapes points into the buffer, one with escapes is copied.
//! * A page is `value` with the two links; a kind reads its own items out of `value`.

use std::borrow::Cow;
use std::cell::Cell;
use std::fmt;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer};

use super::zones;
use crate::connect::conv::Class;
use crate::connect::conv::{
    Auth, Body, Ctx, Head, HeaderName, Hook, Host, Op, Request, RequestError, Verb,
};
use crate::connect::endpoints;
use crate::date::{to_utc, CivilDate, Clock};
use crate::params::K_CONN_PAGE;
use crate::text::pct;
use crate::time::UnixSecs;
use crate::tz::{civil_from_unix, days_from_civil};
use crate::tzdb;

/// Graph's one host.
pub const API_HOST: &str = "graph.microsoft.com";
/// What every path starts with.
pub const ROOT: &str = "/v1.0/me";

const JSON: &str = "application/json";

/// The host and the requests to it.
#[derive(Clone)]
pub struct Api {
    host: Host,
}

impl Api {
    /// `None` only if the host name does not parse (it does).
    pub fn new() -> Option<Api> {
        endpoints::microsoft_graph().map(|host| Api { host })
    }

    pub fn host(&self) -> &Host {
        &self.host
    }

    /// The `Prefer` value: immutable ids (an event keeps its id when it moves), times in UTC, bodies as text, and the page
    /// size of a read.
    pub fn prefer() -> String {
        format!(
            "IdType=\"ImmutableId\", outlook.timezone=\"UTC\", outlook.body-content-type=\"text\", odata.maxpagesize={K_CONN_PAGE}"
        )
    }

    fn make(&self, verb: Verb, path: &str) -> Result<Request, RequestError> {
        Request::new(verb, self.host.clone(), path)?
            .with_auth(Auth::Bearer)
            .with_header(HeaderName::Prefer, &Api::prefer())?
            .with_header(HeaderName::Accept, JSON)
    }

    /// `GET` of a path below the API root; `path` is `/events/…` and the like, already escaped.
    pub fn get(&self, path: &str) -> Result<Request, RequestError> {
        self.make(Verb::Get, &format!("{ROOT}{path}"))
    }

    /// `GET` of a link Graph gave. A link to another host or one that is no address is refused.
    pub fn link(&self, url: &str) -> Result<Request, RequestError> {
        if Host::of_url(url).as_ref() != Some(&self.host) {
            return Err(RequestError::Address);
        }
        let (_, path) = Host::split_url(url).ok_or(RequestError::Address)?;
        self.make(Verb::Get, &path)
    }

    /// A request with a JSON body (or none, for a `DELETE`) and, for a change, the version it is conditional on.
    pub fn write(
        &self,
        verb: Verb,
        path: &str,
        body: Option<String>,
        version: Option<&str>,
    ) -> Result<Request, RequestError> {
        let mut request = self.make(verb, &format!("{ROOT}{path}"))?;
        if let Some(version) = version.filter(|v| !v.is_empty()) {
            request = request.with_header(HeaderName::IfMatch, &format!("W/\"{version}\""))?;
        }
        match body {
            Some(text) => request
                .with_header(HeaderName::ContentType, JSON)?
                .with_body(Body::text(text)),
            None => Ok(request),
        }
    }
}

/// `id` as one path segment.
pub fn segment(id: &str) -> String {
    let mut out = String::with_capacity(id.len() + 8);
    pct::encode_segment(id, &mut out);
    out
}

/// What a body of an error answer said about the sync state: Graph's way to say a delta link is not good any more.
#[derive(Default)]
pub struct Special {
    expired: Cell<bool>,
}

impl Special {
    /// Whether the last classified answer said the delta link expired.
    pub fn expired(&self) -> bool {
        self.expired.get()
    }

    pub fn reset(&self) {
        self.expired.set(false);
    }
}

fn names(body: &[u8], word: &str) -> bool {
    body.windows(word.len())
        .any(|w| w.eq_ignore_ascii_case(word.as_bytes()))
}

impl Hook for Special {
    fn special(&self, ctx: &Ctx, head: &Head, body: &[u8]) -> Option<Class> {
        if ctx.op != Op::Read || !matches!(head.status, 400 | 404 | 409 | 410) {
            return None;
        }
        let said = [
            "syncStateNotFound",
            "resyncRequired",
            "ErrorInvalidSyncStateData",
        ]
        .iter()
        .any(|word| names(body, word));
        said.then(|| {
            self.expired.set(true);
            Class::TRY_AGAIN
        })
    }
}

/// A JSON string that points into the buffer when it holds no escape, and is a copy when it does.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Text<'a>(pub Cow<'a, str>);

impl<'a> Text<'a> {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Text({} B)", self.0.len())
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for Text<'a> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Text<'a>, D::Error> {
        struct Pick;

        impl<'de> Visitor<'de> for Pick {
            type Value = Cow<'de, str>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string")
            }

            fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<Self::Value, E> {
                Ok(Cow::Borrowed(v))
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(Cow::Owned(v.to_owned()))
            }

            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(Cow::Owned(v))
            }
        }

        d.deserialize_str(Pick).map(Text)
    }
}

/// An OData collection: its items and where it goes on (`nextLink`) or ends (`deltaLink`).
#[derive(Deserialize)]
pub struct Page<'a, T> {
    #[serde(default = "Vec::new")]
    pub value: Vec<T>,
    #[serde(rename = "@odata.nextLink", borrow, default)]
    pub next: Option<Text<'a>>,
    #[serde(rename = "@odata.deltaLink", borrow, default)]
    pub delta: Option<Text<'a>>,
}

/// The error's `code`, when the body is Graph's error object.
pub fn error_code(body: &[u8]) -> Option<String> {
    #[derive(Deserialize)]
    struct Inner<'a> {
        #[serde(borrow, default)]
        code: Option<Text<'a>>,
    }
    #[derive(Deserialize)]
    struct Outer<'a> {
        #[serde(borrow)]
        error: Inner<'a>,
    }
    let outer: Outer<'_> = serde_json::from_slice(body).ok()?;
    outer.error.code.map(|c| c.0.into_owned())
}

/// A date and time as Graph writes it: `2026-11-20T08:00:00.0000000`, with `Z` or an offset or nothing. The seconds since
/// 1970 of that wall clock read as if it were UTC, and the offset it named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wall {
    pub secs: i64,
    pub offset: Option<i64>,
}

impl Wall {
    pub fn parse(text: &str) -> Option<Wall> {
        let b = text.as_bytes();
        if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') {
            return None;
        }
        if b[13] != b':' || b[16] != b':' {
            return None;
        }
        let num = |from: usize, to: usize| -> Option<i64> {
            let s = text.get(from..to)?;
            s.bytes()
                .all(|c| c.is_ascii_digit())
                .then(|| s.parse().ok())
                .flatten()
        };
        let date = CivilDate::new(
            u16::try_from(num(0, 4)?).ok()?,
            u8::try_from(num(5, 7)?).ok()?,
            u8::try_from(num(8, 10)?).ok()?,
        )?;
        let (h, m, s) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
        if h > 23 || m > 59 || s > 60 {
            return None;
        }
        let mut at = 19;
        if b.get(at) == Some(&b'.') {
            at += 1;
            let start = at;
            while b.get(at).is_some_and(u8::is_ascii_digit) {
                at += 1;
            }
            if at == start {
                return None;
            }
        }
        let offset = match &text[at..] {
            "" => None,
            "Z" | "z" => Some(0),
            rest => {
                let sign = match rest.as_bytes()[0] {
                    b'+' => 1,
                    b'-' => -1,
                    _ => return None,
                };
                let digits = rest.get(1..)?.replace(':', "");
                if digits.len() != 4 || !digits.bytes().all(|c| c.is_ascii_digit()) {
                    return None;
                }
                let (oh, om): (i64, i64) = (digits[..2].parse().ok()?, digits[2..].parse().ok()?);
                Some(sign * (oh * 3600 + om * 60))
            }
        };
        Some(Wall {
            secs: date.days() * 86_400 + h * 3600 + m * 60 + s,
            offset,
        })
    }

    /// The day of the wall clock.
    pub fn date(&self) -> Option<CivilDate> {
        CivilDate::from_days(self.secs.div_euclid(86_400))
    }

    /// Seconds into the day.
    pub fn time(&self) -> i64 {
        self.secs.rem_euclid(86_400)
    }
}

/// `YYYY-MM-DDTHH:MM:SS` of `secs` since 1970, for a wall clock or (with `Z`) a UTC instant; `None` outside the years
/// 1970 to 9999.
pub fn iso(secs: i64) -> Option<String> {
    let t = civil_from_unix(crate::time::UnixSecs::new(secs))?;
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        t.year(),
        t.month(),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    ))
}

/// The wall-clock seconds of a date at a time of day (the inverse of [`Wall::date`] and [`Wall::time`]).
pub fn wall_secs(date: CivilDate, secs_of_day: i64) -> i64 {
    days_from_civil(i64::from(date.year()), date.month(), date.day()) * 86_400 + secs_of_day
}

/// Cuts `text` to at most `max` bytes on a character boundary.
pub fn fit(text: &str, max: usize) -> Option<String> {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (end > 0).then(|| text[..end].to_owned())
}

/// A `dateTimeTimeZone`: the wall clock and the zone name Graph gave it in.
#[derive(Deserialize)]
pub struct Stamp<'a> {
    #[serde(rename = "dateTime", borrow)]
    pub date_time: Text<'a>,
    #[serde(rename = "timeZone", borrow, default)]
    pub time_zone: Option<Text<'a>>,
}

/// An `itemBody`: `html` or `text` and its content.
#[derive(Deserialize)]
pub struct RawBody<'a> {
    #[serde(rename = "contentType", borrow, default)]
    pub kind: Option<Text<'a>>,
    #[serde(borrow, default)]
    pub content: Option<Text<'a>>,
}

/// The instant of a date and time Graph wrote, in the zone it named (UTC when it named none).
pub fn instant(stamp: &Stamp<'_>) -> Option<(UnixSecs, Wall)> {
    let wall = Wall::parse(stamp.date_time.as_str())?;
    if let Some(offset) = wall.offset {
        return Some((UnixSecs::new(wall.secs - offset), wall));
    }
    let zone = stamp.time_zone.as_ref().map_or("UTC", Text::as_str);
    if zone.eq_ignore_ascii_case("UTC") {
        return Some((UnixSecs::new(wall.secs), wall));
    }
    let rule = tzdb::lookup(zones::iana(zone)?)?;
    let clock = Clock::new(
        u8::try_from(wall.time() / 3600).ok()?,
        u8::try_from(wall.time() % 3600 / 60).ok()?,
    )?;
    Some((to_utc(wall.date()?, Some(clock), &rule), wall))
}

/// The text of a body, trimmed (HTML cut to its text).
pub fn text_of(body: &RawBody<'_>) -> String {
    let content = body.content.as_ref().map_or("", Text::as_str);
    let html = body
        .kind
        .as_ref()
        .is_some_and(|k| k.as_str().eq_ignore_ascii_case("html"));
    let text = if html {
        strip_html(content)
    } else {
        content.to_owned()
    };
    text.trim().to_owned()
}

/// The text of an HTML body: tags gone, line ends where a paragraph or a break was, the usual entities read.
pub fn strip_html(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('>') else {
            rest = "";
            break;
        };
        let tag = rest[open + 1..open + close].trim().to_ascii_lowercase();
        let name = tag
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        rest = &rest[open + close + 1..];
        match name {
            "br" | "p" | "div" | "li" | "tr" if !out.ends_with('\n') => out.push('\n'),
            "head" | "style" | "script" if !tag.starts_with('/') => {
                let end = format!("</{name}");
                let lower = rest.to_ascii_lowercase();
                rest = lower
                    .find(&end)
                    .and_then(|at| rest[at..].find('>').map(|c| &rest[at + c + 1..]))
                    .unwrap_or("");
            }
            _ => {}
        }
    }
    out.push_str(rest);
    out.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wall_clock_is_read_with_or_without_fraction_zone_or_offset() {
        let w = Wall::parse("2026-11-20T08:00:00.0000000").unwrap();
        assert_eq!(w.offset, None);
        assert_eq!(
            (w.date().unwrap().to_string(), w.time()),
            ("2026-11-20".to_owned(), 8 * 3600)
        );
        assert_eq!(Wall::parse("2026-11-20T08:00:00Z").unwrap().offset, Some(0));
        assert_eq!(
            Wall::parse("2026-11-20T08:00:00+01:00").unwrap().offset,
            Some(3600)
        );
        assert_eq!(
            Wall::parse("2026-11-20T08:00:00.5-0530").unwrap().offset,
            Some(-19_800)
        );
        for bad in [
            "",
            "2026-11-20",
            "2026-11-20T08:00",
            "2026-13-20T08:00:00",
            "2026-11-20T25:00:00",
            "2026-11-20T08:00:00.",
            "2026-11-20T08:00:00+1",
            "2026-11-20T08:00:00 UTC",
            "tomorrow at eight",
        ] {
            assert_eq!(Wall::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn an_instant_is_written_as_the_wall_text_and_back() {
        let w = Wall::parse("2027-02-24T23:00:00Z").unwrap();
        assert_eq!(iso(w.secs).as_deref(), Some("2027-02-24T23:00:00"));
        assert_eq!(iso(-1), None);
        assert_eq!(
            wall_secs(CivilDate::new(2027, 2, 24).unwrap(), 23 * 3600),
            w.secs
        );
    }

    #[test]
    fn a_request_is_bearer_with_the_one_prefer_and_a_link_only_to_the_one_host() {
        let api = Api::new().unwrap();
        let get = api.get("/events/x").unwrap();
        assert_eq!(get.auth, Auth::Bearer);
        assert_eq!(get.path(), "/v1.0/me/events/x");
        assert_eq!(get.header(HeaderName::Prefer), Some(Api::prefer().as_str()));
        assert!(api
            .link("https://graph.microsoft.com/v1.0/me/calendarView/delta?$skiptoken=a")
            .is_ok());
        assert!(api.link("https://graph.microsoft.com:8443/v1.0/x").is_err());
        assert!(api.link("http://graph.microsoft.com/v1.0/x").is_err());
        assert!(api
            .link("https://login.microsoftonline.com/v1.0/x")
            .is_err());
        let patch = api
            .write(Verb::Patch, "/events/x", Some("{}".to_owned()), Some("k"))
            .unwrap();
        assert_eq!(patch.header(HeaderName::IfMatch), Some("W/\"k\""));
        assert_eq!(
            patch.header(HeaderName::ContentType),
            Some("application/json")
        );
        assert_eq!(
            api.write(Verb::Delete, "/events/x", None, Some(""))
                .unwrap()
                .header(HeaderName::IfMatch),
            None
        );
    }

    #[test]
    fn a_text_borrows_when_it_can_and_copies_when_it_must() {
        #[derive(Deserialize)]
        struct One<'a> {
            #[serde(borrow)]
            a: Text<'a>,
            #[serde(borrow)]
            b: Text<'a>,
        }
        let json = br#"{"a": "plain", "b": "es\"caped"}"#;
        let one: One<'_> = serde_json::from_slice(json).unwrap();
        assert!(matches!(one.a.0, Cow::Borrowed("plain")));
        assert!(matches!(one.b.0, Cow::Owned(_)));
        assert_eq!(one.b.as_str(), "es\"caped");
    }

    #[test]
    fn the_error_code_is_read_from_graphs_error_object() {
        assert_eq!(
            error_code(br#"{"error":{"code":"syncStateNotFound","message":"x"}}"#).as_deref(),
            Some("syncStateNotFound")
        );
        assert_eq!(error_code(b"<html>"), None);
    }

    #[test]
    fn an_expired_delta_is_known_by_its_code_on_a_read_only() {
        let hook = Special::default();
        let read = Ctx {
            kind: crate::connect::Kind::Microsoft,
            op: Op::Read,
        };
        let body = br#"{"error":{"code":"syncStateNotFound"}}"#;
        assert!(hook.special(&read, &Head::status(410), body).is_some());
        assert!(hook.expired());
        hook.reset();
        assert!(hook.special(&read, &Head::status(410), b"{}").is_none());
        assert!(!hook.expired());
        let create = Ctx {
            kind: crate::connect::Kind::Microsoft,
            op: Op::Create,
        };
        assert!(hook.special(&create, &Head::status(410), body).is_none());
        assert!(hook.special(&read, &Head::status(500), body).is_none());
    }

    #[test]
    fn a_text_is_cut_on_a_character_boundary() {
        assert_eq!(fit("abc", 2).as_deref(), Some("ab"));
        assert_eq!(fit("\u{e4}\u{e4}", 3).as_deref(), Some("\u{e4}"));
        assert_eq!(fit("", 5), None);
    }
}

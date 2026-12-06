// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Dates, query strings, forms, percent escapes, hex and base64url for the fake Graph. Written apart from the device's own
//! `text::*` and `tz` code on purpose, so a fault in one does not hide behind the same fault in the other (the zone rules are
//! the only shared part: `nota_core::tzdb`).

use nota_core::time::UnixSecs;
use nota_core::tzdb;

pub(super) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub(super) fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// Seconds since the epoch of a calendar time.
pub(super) fn secs(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64) -> i64 {
    days_from_civil(y, mo, d) * 86_400 + h * 3_600 + mi * 60 + s
}

/// `2026-11-20T09:00:00.0000000`, Graph's `dateTime` of a `dateTimeTimeZone`.
pub(super) fn stamp(t: i64) -> String {
    format!("{}.0000000", plain(t))
}

/// `2026-11-20T09:00:00`.
pub(super) fn plain(t: i64) -> String {
    let (y, m, d) = civil_from_days(t.div_euclid(86_400));
    let rest = t.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

/// `2026-11-20T09:00:00Z`, the instants of `createdDateTime`.
pub(super) fn zulu(t: i64) -> String {
    format!("{}Z", plain(t))
}

/// A parsed `dateTime`: the wall clock as seconds, and the offset it named (`Z` is 0), if any.
pub(super) struct Wall {
    pub secs: i64,
    pub offset: Option<i64>,
}

fn num(text: &str, from: usize, to: usize) -> Option<i64> {
    let part = text.get(from..to)?;
    part.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| part.parse().ok())?
}

/// `YYYY-MM-DD`, then optionally `T` or a space and `hh:mm[:ss[.f…]]`, then optionally `Z` or `±hh:mm`.
pub(super) fn parse_wall(text: &str) -> Option<Wall> {
    let bytes = text.as_bytes();
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let (y, mo, d) = (num(text, 0, 4)?, num(text, 5, 7)?, num(text, 8, 10)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    if bytes.len() == 10 {
        return Some(Wall {
            secs: secs(y, mo, d, 0, 0, 0),
            offset: None,
        });
    }
    if !matches!(bytes[10], b'T' | b' ') || bytes.len() < 16 || bytes[13] != b':' {
        return None;
    }
    let (h, mi) = (num(text, 11, 13)?, num(text, 14, 16)?);
    let mut at = 16;
    let mut s = 0;
    if bytes.get(at) == Some(&b':') {
        s = num(text, at + 1, at + 3)?;
        at += 3;
        if bytes.get(at) == Some(&b'.') {
            at += 1;
            while bytes.get(at).is_some_and(u8::is_ascii_digit) {
                at += 1;
            }
        }
    }
    if h > 24 || mi > 59 || s > 60 {
        return None;
    }
    let offset = match &text[at..] {
        "" => None,
        "Z" | "z" => Some(0),
        tail if tail.len() == 6 && matches!(tail.as_bytes()[0], b'+' | b'-') => {
            let east = num(tail, 1, 3)? * 3_600 + num(tail, 4, 6)? * 60;
            Some(if tail.starts_with('-') { -east } else { east })
        }
        _ => return None,
    };
    Some(Wall {
        secs: secs(y, mo, d, h, mi, s),
        offset,
    })
}

const WINDOWS: [(&str, &str); 5] = [
    ("UTC", "UTC"),
    ("W. Europe Standard Time", "Europe/Berlin"),
    ("Pacific Standard Time", "America/Los_Angeles"),
    ("Eastern Standard Time", "America/New_York"),
    ("GMT Standard Time", "Europe/London"),
];

/// The UTC instant of a wall clock in a zone named the Windows way or the IANA way; `None` for a zone the fake does not know.
pub(super) fn zone_to_utc(wall: i64, zone: &str) -> Option<i64> {
    let name = WINDOWS
        .iter()
        .find(|(windows, _)| *windows == zone)
        .map_or(zone, |(_, iana)| *iana);
    if matches!(name, "UTC" | "Etc/UTC" | "GMT" | "Z") {
        return Some(wall);
    }
    let rule = tzdb::lookup(name)?;
    let guess = UnixSecs::new(wall - i64::from(rule.std_east_secs()));
    let east = i64::from(rule.offset_at(guess).east_secs);
    let utc = wall - east;
    let east = i64::from(rule.offset_at(UnixSecs::new(utc)).east_secs);
    Some(wall - east)
}

/// Percent-decodes; a bad escape stays as it is. `plus` turns `+` into a space (forms only).
pub(super) fn decode(text: &str, plus: bool) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| char::from(b).to_digit(16);
        match bytes[i] {
            b'%' if i + 2 < bytes.len()
                && hex(bytes[i + 1]).is_some()
                && hex(bytes[i + 2]).is_some() =>
            {
                let v = hex(bytes[i + 1]).unwrap_or(0) * 16 + hex(bytes[i + 2]).unwrap_or(0);
                out.push(u8::try_from(v).unwrap_or(b'?'));
                i += 3;
            }
            b'+' if plus => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The pairs of a query string or a form (`$`-names stay what they are when sent as `%24`).
pub(super) fn pairs(text: &str, plus: bool) -> Vec<(String, String)> {
    text.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (decode(k, plus), decode(v, plus))
        })
        .collect()
}

pub(super) fn pair<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

pub(super) fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

/// The text of a hex string up to the first `z` (the padding of a long link); `None` for anything else.
pub(super) fn unhex(text: &str) -> Option<String> {
    let body = text.split('z').next().unwrap_or_default();
    if body.len() % 2 != 0 || !body.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..body.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&body[i..i + 2], 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// base64url without padding.
pub(super) fn b64url(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(char::from(B64[(n >> (18 - 6 * i) & 63) as usize]));
        }
    }
    out
}

/// A tag-stripped version of HTML text (what Graph does when `outlook.body-content-type="text"` is asked of an HTML body).
pub(super) fn strip_html(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut in_head = false;
    let mut rest = html;
    while let Some(c) = rest.chars().next() {
        if c == '<' {
            in_tag = true;
            in_head = rest.starts_with("<head") || (in_head && !rest.starts_with("</head"));
        } else if c == '>' {
            in_tag = false;
        } else if !in_tag && !in_head {
            out.push(c);
        }
        rest = &rest[c.len_utf8()..];
    }
    out.trim().to_owned()
}

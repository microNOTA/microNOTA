// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The values of iCalendar properties : dates and date-times in their four forms ([`When`]: date, floating, UTC, `TZID`), `DURATION`,
//! `UTC-OFFSET`, TEXT unescaping and comma lists. Every parser is total: a value that does not fit its grammar is `None`, never a panic; numbers are bounded before they are added.

use std::borrow::Cow;

use super::zone::Zones;
use crate::date::{to_utc, CivilDate, Clock};
use crate::time::{days_in_month, UnixSecs};
use crate::tz::{days_from_civil, TzRule};

const DAY: i64 = 86_400;

/// A date and a time of day as written, in no zone yet. Years 1 to 9999 (a `VTIMEZONE` starts in 1601); a leap second (`60`) is kept and counts as 59 when an instant is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Local {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl Local {
    /// The calendar date, `None` before 1970.
    pub fn date(&self) -> Option<CivilDate> {
        CivilDate::new(self.year, self.month, self.day)
    }

    /// Seconds since midnight (a leap second counts as 59).
    pub fn secs_of_day(&self) -> u32 {
        u32::from(self.hour) * 3600 + u32::from(self.minute) * 60 + u32::from(self.second.min(59))
    }
}

/// Which form `YYYYMMDD[THHMMSS[Z]]` had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Date,
    Floating,
    Utc,
}

fn digits<const N: usize>(bytes: &[u8]) -> Option<u32> {
    let slice = bytes.get(..N)?;
    slice.iter().try_fold(0u32, |acc, b| {
        b.is_ascii_digit().then(|| acc * 10 + u32::from(b - b'0'))
    })
}

/// `YYYYMMDD`, `YYYYMMDDTHHMMSS` or the same with a trailing `Z`; the date must exist (a leap second is allowed).
pub fn parse_local(text: &str) -> Option<(Local, Form)> {
    let b = text.as_bytes();
    let form = match b.len() {
        8 => Form::Date,
        15 => Form::Floating,
        16 if b[15] == b'Z' => Form::Utc,
        _ => return None,
    };
    let (year, month, day) = (
        digits::<4>(b)?,
        digits::<2>(&b[4..])?,
        digits::<2>(&b[6..])?,
    );
    let year = u16::try_from(year).ok().filter(|y| *y >= 1)?;
    let (month, day) = (u8::try_from(month).ok()?, u8::try_from(day).ok()?);
    if day < 1 || day > days_in_month(year, month)? {
        return None;
    }
    let (hour, minute, second) = if form == Form::Date {
        (0, 0, 0)
    } else {
        if b[8] != b'T' {
            return None;
        }
        (
            digits::<2>(&b[9..])?,
            digits::<2>(&b[11..])?,
            digits::<2>(&b[13..])?,
        )
    };
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    // the casts hold: each was checked against a bound under 256
    let local = Local {
        year,
        month,
        day,
        hour: hour as u8,
        minute: minute as u8,
        second: second as u8,
    };
    Some((local, form))
}

/// A `DTSTART`, `DTEND`, `DUE`, `EXDATE`, `RECURRENCE-ID` or `COMPLETED` value, with the meaning its form gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When<'a> {
    /// A day (`VALUE=DATE`); the time fields are 0.
    Date(Local),
    /// A wall-clock time in no zone: it takes the device's zone.
    Floating(Local),
    Utc(Local),
    /// A wall-clock time in the zone `TZID` names (see [`Zones::resolve`]).
    Zoned(Local, &'a str),
}

impl<'a> When<'a> {
    /// `value` told by its shape; `value_param` is the `VALUE` parameter and `tzid` the `TZID` one. A `VALUE=DATE` that holds a time, a `VALUE` of another kind or a `TZID` on
    /// a date or a UTC time is `None` (an object that contradicts itself is not guessed at); `TZID` on a floating time makes it zoned.
    pub fn parse(
        value: &str,
        value_param: Option<&str>,
        tzid: Option<&'a str>,
    ) -> Option<When<'a>> {
        let (local, form) = parse_local(value)?;
        let kind = value_param.map(str::to_ascii_uppercase);
        match (kind.as_deref(), form) {
            (None | Some("DATE"), Form::Date)
            | (None | Some("DATE-TIME"), Form::Floating | Form::Utc) => {}
            _ => return None,
        }
        match (form, tzid) {
            (Form::Date, None) => Some(When::Date(local)),
            (Form::Floating, None) => Some(When::Floating(local)),
            (Form::Floating, Some(id)) => Some(When::Zoned(local, id)),
            (Form::Utc, None) => Some(When::Utc(local)),
            _ => None,
        }
    }

    /// The date and time as written.
    pub fn local(&self) -> &Local {
        match self {
            When::Date(l) | When::Floating(l) | When::Utc(l) | When::Zoned(l, _) => l,
        }
    }

    pub fn is_date(&self) -> bool {
        matches!(self, When::Date(_))
    }

    /// The zone name of a zoned time.
    pub fn tzid(&self) -> Option<&'a str> {
        match self {
            When::Zoned(_, id) => Some(id),
            _ => None,
        }
    }

    /// The instant: UTC as written, a floating time in the device's zone, a zoned one in its zone (`None` when no table or `VTIMEZONE` knows the name: the caller decides what
    /// that means). A day has no instant (`None`), and neither has a wall time before 1970.
    pub fn instant(&self, zones: &Zones, device: &TzRule) -> Option<UnixSecs> {
        match self {
            When::Date(_) => None,
            When::Utc(l) => Some(UnixSecs::new(
                days_from_civil(i64::from(l.year), l.month, l.day) * DAY
                    + i64::from(l.secs_of_day()),
            )),
            When::Floating(l) => wall_to_utc(l, device),
            When::Zoned(l, id) => wall_to_utc(l, &zones.resolve(id)?),
        }
    }
}

fn wall_to_utc(l: &Local, rule: &TzRule) -> Option<UnixSecs> {
    let date = l.date()?;
    let clock = Clock::new(l.hour, l.minute)?;
    let start = to_utc(date, Some(clock), rule);
    Some(UnixSecs::new(start.get() + i64::from(l.second.min(59))))
}

/// A `DURATION` (RFC 5545 §3.3.6) in seconds: `P1W`, `P1DT2H30M`, `-PT15M`, `PT0S`. At least one number; the parts in the order W, D, H, M, S; each number up to 9 digits.
pub fn parse_duration(text: &str) -> Option<i64> {
    let rest = text.as_bytes();
    let (sign, rest) = match rest.first()? {
        b'-' => (-1, &rest[1..]),
        b'+' => (1, &rest[1..]),
        _ => (1, rest),
    };
    let mut rest = rest.strip_prefix(b"P")?;
    let (mut total, mut stage, mut in_time, mut any, mut time_any) =
        (0i64, 0u8, false, false, false);
    while let Some(first) = rest.first() {
        if *first == b'T' {
            if in_time {
                return None;
            }
            in_time = true;
            rest = &rest[1..];
            continue;
        }
        let end = rest.iter().position(|b| !b.is_ascii_digit())?;
        if end == 0 || end > 9 {
            return None;
        }
        let n = rest[..end]
            .iter()
            .fold(0i64, |acc, b| acc * 10 + i64::from(b - b'0'));
        let (per, at) = match (in_time, rest[end]) {
            (false, b'W') => (7 * DAY, 1),
            (false, b'D') => (DAY, 2),
            (true, b'H') => (3600, 3),
            (true, b'M') => (60, 4),
            (true, b'S') => (1, 5),
            _ => return None,
        };
        if at <= stage {
            return None;
        }
        stage = at;
        any = true;
        time_any |= in_time;
        total += n * per;
        rest = &rest[end + 1..];
    }
    // a `T` must be followed by a time part, and there must be a part at all
    (any && (!in_time || time_any)).then_some(sign * total)
}

/// A `UTC-OFFSET` (`+0100`, `-0530`, `+010203`) in seconds east of UTC; hours up to 23.
pub fn parse_offset(text: &str) -> Option<i32> {
    let b = text.as_bytes();
    let sign = match b.first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let rest = &b[1..];
    let seconds = match rest.len() {
        4 => 0,
        6 => digits::<2>(&rest[4..])?,
        _ => return None,
    };
    let (hours, minutes) = (digits::<2>(rest)?, digits::<2>(&rest[2..])?);
    if hours > 23 || minutes > 59 || seconds > 59 {
        return None;
    }
    // at most 23:59:59, so the sum fits an i32
    Some(sign * (hours * 3600 + minutes * 60 + seconds) as i32)
}

/// A TEXT value as the text it spells (RFC 5545 §3.3.11): `\\ \; \,` and `\n`/`\N` (a line break). Any other `\x` is `x` and a lone `\` at the end stays (servers differ and
/// none of it is worth refusing an object for). Borrowed when there is no backslash.
pub fn unescape(value: &str) -> Cow<'_, str> {
    if !value.contains('\\') {
        return Cow::Borrowed(value);
    }
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    Cow::Owned(out)
}

/// The items of a comma-separated list value (`CATEGORIES`), split at commas that are not escaped; the items are still escaped ([`unescape`] each).
pub fn list(value: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(value);
    std::iter::from_fn(move || {
        let text = rest?;
        let mut escaped = false;
        for (at, c) in text.char_indices() {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                ',' => {
                    rest = Some(&text[at + 1..]);
                    return Some(&text[..at]);
                }
                _ => {}
            }
        }
        rest = None;
        Some(text)
    })
}

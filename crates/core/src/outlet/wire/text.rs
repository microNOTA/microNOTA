// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The instants of the wire as text: UTC as `2026-11-01T14:02:11Z`, local as
//! `2026-11-01T15:02:11+01:00`. Seconds are always written; `parse_utc` reads only the first form,
//! which is what a command's `seen` echoes.

use crate::time::{LocalTime, UnixSecs};
use crate::tz::{civil_from_unix, unix_from_civil};

/// Outside 1970 … 9999 an instant is written as the epoch: only a device with no clock holds one.
fn date_time(t: Option<LocalTime>) -> String {
    let Some(t) = t else {
        return "1970-01-01T00:00:00".to_owned();
    };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        t.year(),
        t.month(),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

/// `2026-11-01T14:02:11Z`.
pub fn utc(t: UnixSecs) -> String {
    let mut text = date_time(civil_from_unix(t));
    text.push('Z');
    text
}

/// The same instant on the wall clock of a zone that is `east_secs` ahead of UTC:
/// `2026-11-01T15:02:11+01:00`.
pub fn local(t: UnixSecs, east_secs: i32) -> String {
    let wall = UnixSecs::new(t.get().saturating_add(i64::from(east_secs)));
    let mut text = date_time(civil_from_unix(wall));
    let minutes = east_secs.unsigned_abs() / 60;
    let sign = if east_secs < 0 { '-' } else { '+' };
    text.push_str(&format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60));
    text
}

fn num(bytes: &[u8]) -> Option<u32> {
    bytes.iter().try_fold(0u32, |n, b| {
        b.is_ascii_digit().then(|| n * 10 + u32::from(b - b'0'))
    })
}

/// Reads exactly `YYYY-MM-DDTHH:MM:SSZ`; anything else, a date that does not exist or a year
/// outside 1970 … 9999 is `None`.
pub fn parse_utc(text: &str) -> Option<UnixSecs> {
    let b = text.as_bytes();
    if b.len() != 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' {
        return None;
    }
    if b[16] != b':' || b[19] != b'Z' {
        return None;
    }
    let t = LocalTime::new(
        u16::try_from(num(&b[0..4])?).ok()?,
        u8::try_from(num(&b[5..7])?).ok()?,
        u8::try_from(num(&b[8..10])?).ok()?,
        u8::try_from(num(&b[11..13])?).ok()?,
        u8::try_from(num(&b[14..16])?).ok()?,
        u8::try_from(num(&b[17..19])?).ok()?,
    )?;
    Some(unix_from_civil(&t))
}

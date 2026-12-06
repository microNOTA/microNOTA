// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The instants as text.

use crate::outlet::wire::text::{local, parse_utc, utc};
use crate::time::UnixSecs;

const T: i64 = 1_793_541_731; // 2026-11-01T14:02:11Z

#[test]
fn utc_is_zulu_with_seconds() {
    assert_eq!(utc(UnixSecs::new(T)), "2026-11-01T14:02:11Z");
    assert_eq!(utc(UnixSecs::new(0)), "1970-01-01T00:00:00Z");
    assert_eq!(utc(UnixSecs::new(1_792_742_400)), "2026-10-23T08:00:00Z");
}

#[test]
fn local_carries_the_offset_of_its_zone() {
    assert_eq!(local(UnixSecs::new(T), 3600), "2026-11-01T15:02:11+01:00");
    assert_eq!(local(UnixSecs::new(T), 0), "2026-11-01T14:02:11+00:00");
    assert_eq!(
        local(UnixSecs::new(T), -12_600),
        "2026-11-01T10:32:11-03:30"
    );
    // The wall clock crosses midnight with the offset.
    assert_eq!(
        local(UnixSecs::new(1_793_577_600 - 60), 7200),
        "2026-11-02T01:59:00+02:00"
    );
}

#[test]
fn utc_text_reads_back() {
    for t in [0, 1, T, 1_792_742_400, 4_102_444_799] {
        assert_eq!(parse_utc(&utc(UnixSecs::new(t))), Some(UnixSecs::new(t)));
    }
}

#[test]
fn only_the_one_form_is_read() {
    for bad in [
        "",
        "2026-11-01T14:02:11",
        "2026-11-01T14:02:11z",
        "2026-11-01 14:02:11Z",
        "2026-11-01T14:02:11+01:00",
        "2026-11-01T14:02:11.5Z",
        "2026-02-30T14:02:11Z",
        "2026-13-01T14:02:11Z",
        "2026-11-01T24:02:11Z",
        "2026-11-01T14:60:11Z",
        "1969-12-31T23:59:59Z",
        "2026-1-01T14:02:11Z",
        "2026-11-01T14:02:1xZ",
        "+026-11-01T14:02:11Z",
    ] {
        assert_eq!(parse_utc(bad), None, "{bad}");
    }
}

#[test]
fn an_instant_outside_the_calendar_is_written_as_the_epoch() {
    assert_eq!(utc(UnixSecs::new(-5)), "1970-01-01T00:00:00Z");
}

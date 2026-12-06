// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Values of iCalendar properties: the four forms of a time, durations, offsets, TEXT and lists.

use super::*;
use crate::data::ics;
use crate::time::{days_in_month, UnixSecs};
use crate::tz::UTC;
use crate::tzdb;

fn local(y: u16, mo: u8, d: u8, h: u8, mi: u8, s: u8) -> Local {
    Local {
        year: y,
        month: mo,
        day: d,
        hour: h,
        minute: mi,
        second: s,
    }
}

#[test]
fn the_forms_of_a_date_and_a_time() {
    let cases = [
        ("20261110", Some((local(2026, 11, 10, 0, 0, 0), Form::Date))),
        (
            "20261110T090000",
            Some((local(2026, 11, 10, 9, 0, 0), Form::Floating)),
        ),
        (
            "20261110T235959Z",
            Some((local(2026, 11, 10, 23, 59, 59), Form::Utc)),
        ),
        ("20280229", Some((local(2028, 2, 29, 0, 0, 0), Form::Date))),
        (
            "20261110T090060",
            Some((local(2026, 11, 10, 9, 0, 60), Form::Floating)),
        ),
        (
            "16011104T020000",
            Some((local(1601, 11, 4, 2, 0, 0), Form::Floating)),
        ),
        (
            "99991231T235959Z",
            Some((local(9999, 12, 31, 23, 59, 59), Form::Utc)),
        ),
        ("20260229", None),
        ("20261310", None),
        ("20261100", None),
        ("20260431", None),
        ("00010101", Some((local(1, 1, 1, 0, 0, 0), Form::Date))),
        ("00000101", None),
        ("20261110T240000", None),
        ("20261110T096000", None),
        ("20261110T090061", None),
        ("20261110t090000", None),
        ("20261110T090000z", None),
        ("20261110T0900", None),
        ("20261110T09000", None),
        ("2026111", None),
        (" 20261110", None),
        ("20261110 ", None),
        ("+0261110", None),
        ("2026-11-10", None),
        ("\u{662}0261110", None),
        ("", None),
    ];
    for (text, want) in cases {
        assert_eq!(parse_local(text), want, "{text:?}");
    }
}

#[test]
fn a_time_means_what_its_form_and_parameters_say() {
    let berlin = Some("Europe/Berlin");
    let w = When::parse;
    assert!(matches!(w("20261110", None, None), Some(When::Date(_))));
    assert!(matches!(
        w("20261110", Some("DATE"), None),
        Some(When::Date(_))
    ));
    assert!(matches!(
        w("20261110", Some("date"), None),
        Some(When::Date(_))
    ));
    assert!(matches!(
        w("20261110T090000", None, None),
        Some(When::Floating(_))
    ));
    assert!(matches!(
        w("20261110T090000", Some("DATE-TIME"), None),
        Some(When::Floating(_))
    ));
    assert!(matches!(
        w("20261110T090000Z", None, None),
        Some(When::Utc(_))
    ));
    assert_eq!(
        w("20261110T090000", None, berlin),
        Some(When::Zoned(local(2026, 11, 10, 9, 0, 0), "Europe/Berlin"))
    );
    assert_eq!(
        w("20261110T090000", None, berlin).and_then(|t| t.tzid()),
        berlin
    );
    // contradictions are not guessed at
    assert_eq!(w("20261110T090000", Some("DATE"), None), None);
    assert_eq!(w("20261110", Some("DATE-TIME"), None), None);
    assert_eq!(w("20261110", Some("PERIOD"), None), None);
    assert_eq!(w("20261110", None, berlin), None);
    assert_eq!(w("20261110T090000Z", None, berlin), None);
    assert_eq!(w("soon", None, None), None);
    assert!(w("20261110", None, None).is_some_and(|t| t.is_date()));
}

fn instant(when: &str, tzid: Option<&str>, zones: &Zones, device: &str) -> Option<i64> {
    let when = When::parse(when, None, tzid)?;
    let device = tzdb::lookup(device)?;
    when.instant(zones, &device).map(UnixSecs::get)
}

#[test]
fn an_instant_is_utc_as_written_a_zone_by_its_rule_or_the_devices_zone() {
    let none = Zones::default();
    // 2026-11-10 09:00 in Berlin is 08:00 UTC; the same wall time floating takes the device's zone
    assert_eq!(
        instant(
            "20261110T090000",
            Some("Europe/Berlin"),
            &none,
            "Asia/Tokyo"
        ),
        Some(1_794_297_600)
    );
    assert_eq!(
        instant("20261110T080000Z", None, &none, "Asia/Tokyo"),
        Some(1_794_297_600)
    );
    assert_eq!(
        instant("20261110T090000", None, &none, "Europe/Berlin"),
        Some(1_794_297_600)
    );
    assert_eq!(
        instant("20261110T090000", None, &none, "Asia/Tokyo"),
        Some(1_794_297_600 - 9 * 3600 + 3600)
    );
    assert_eq!(
        instant("20261110T090000", None, &none, "Etc/UTC"),
        Some(1_794_297_600 + 3600)
    );
    // the rule of the day: the summer offset in July, and the hour that does not exist moves forward
    assert_eq!(
        instant("20270715T100000", Some("Europe/Berlin"), &none, "Etc/UTC"),
        Some(1_815_638_400)
    );
    assert_eq!(
        instant("20270328T023000", Some("Europe/Berlin"), &none, "Etc/UTC"),
        Some(1_806_197_400)
    );
    // seconds count, a leap second counts as the 59th
    assert_eq!(
        instant("20261110T090030Z", None, &none, "Etc/UTC"),
        Some(1_794_301_200 + 30)
    );
    assert_eq!(
        instant("20261110T090060Z", None, &none, "Etc/UTC"),
        Some(1_794_301_200 + 59)
    );
    // no instant: a day, a zone nobody knows, a wall time before 1970; UTC before 1970 is a negative instant
    assert_eq!(instant("20261110", None, &none, "Etc/UTC"), None);
    assert_eq!(
        instant("20261110T090000", Some("Mars/Olympus"), &none, "Etc/UTC"),
        None
    );
    assert_eq!(
        instant("19600101T000000", Some("Europe/Berlin"), &none, "Etc/UTC"),
        None
    );
    assert_eq!(
        instant("19600101T000000", None, &none, "Europe/Berlin"),
        None
    );
    assert_eq!(
        instant("19691231T230000Z", None, &none, "Etc/UTC"),
        Some(-3600)
    );
    let when = When::parse("20261110T090000", None, None).unwrap();
    assert_eq!(when.local().hour, 9);
    assert_eq!(
        when.instant(&none, &UTC).map(UnixSecs::get),
        Some(1_794_301_200)
    );
}

#[test]
fn durations() {
    let cases: [(&str, Option<i64>); 24] = [
        ("PT15M", Some(900)),
        ("-PT15M", Some(-900)),
        ("+PT15M", Some(900)),
        ("P1D", Some(86_400)),
        ("P2W", Some(1_209_600)),
        ("P1W2D", Some(777_600)),
        ("P1DT2H30M5S", Some(86_400 + 7200 + 1800 + 5)),
        ("PT0S", Some(0)),
        ("PT36H", Some(129_600)),
        ("P15DT5H0M20S", Some(15 * 86_400 + 5 * 3600 + 20)),
        ("-P1DT1S", Some(-86_401)),
        ("PT999999999S", Some(999_999_999)),
        ("", None),
        ("P", None),
        ("PT", None),
        ("P1DT", None),
        ("15M", None),
        ("PT15", None),
        ("P1H", None),
        ("PT1D", None),
        ("PT1M1H", None),
        ("PT1H1H", None),
        ("PT1000000000S", None),
        ("PT-5M", None),
    ];
    for (text, want) in cases {
        assert_eq!(parse_duration(text), want, "{text:?}");
    }
    assert_eq!(parse_duration("pt15m"), None);
    assert_eq!(parse_duration("PT1.5H"), None);
    assert_eq!(parse_duration("PTT5M"), None);
}

#[test]
fn offsets() {
    let cases = [
        ("+0100", Some(3600)),
        ("-0530", Some(-19_800)),
        ("+0000", Some(0)),
        ("+010203", Some(3723)),
        ("-235959", Some(-86_399)),
        ("+2400", None),
        ("+0160", None),
        ("+010260", None),
        ("0100", None),
        ("+100", None),
        ("+01:00", None),
        ("+01000", None),
        ("", None),
    ];
    for (text, want) in cases {
        assert_eq!(parse_offset(text), want, "{text:?}");
    }
}

#[test]
fn text_is_unescaped_leniently() {
    let cases = [
        ("plain", "plain"),
        ("a\\,b\\;c\\\\d", "a,b;c\\d"),
        ("line\\none\\Ntwo", "line\none\ntwo"),
        ("a\\:b", "a:b"),
        ("odd \\x escape", "odd x escape"),
        ("trailing \\", "trailing \\"),
        ("\\\\n", "\\n"),
        ("caf\u{e9} \\, \u{fc}", "caf\u{e9} , \u{fc}"),
        ("", ""),
    ];
    for (text, want) in cases {
        assert_eq!(unescape(text), want, "{text:?}");
    }
    assert!(matches!(
        unescape("no backslash"),
        std::borrow::Cow::Borrowed(_)
    ));
}

#[test]
fn a_list_splits_at_commas_that_are_not_escaped() {
    fn split(s: &str) -> Vec<&str> {
        list(s).collect()
    }
    assert_eq!(split("home,work"), ["home", "work"]);
    assert_eq!(split("work\\, travel,home"), ["work\\, travel", "home"]);
    assert_eq!(split("a\\\\,b"), ["a\\\\", "b"]);
    assert_eq!(split(""), [""]);
    assert_eq!(split("a,"), ["a", ""]);
    assert_eq!(split(",a"), ["", "a"]);
    assert_eq!(split("\u{e9},\u{fc}"), ["\u{e9}", "\u{fc}"]);
    assert_eq!(split("trailing\\"), ["trailing\\"]);
}

fn formatted(l: &Local, form: Form) -> String {
    let date = format!("{:04}{:02}{:02}", l.year, l.month, l.day);
    match form {
        Form::Date => date,
        Form::Floating => format!("{date}T{:02}{:02}{:02}", l.hour, l.minute, l.second),
        Form::Utc => format!("{date}T{:02}{:02}{:02}Z", l.hour, l.minute, l.second),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn a_time_written_out_reads_back_and_one_that_does_not_exist_is_refused(
        y in 0u16..10_000, mo in 0u8..14, d in 0u8..33, h in 0u8..26, mi in 0u8..62, s in 0u8..63, form in 0..3usize,
    ) {
        let form = [Form::Date, Form::Floating, Form::Utc][form];
        let l = Local { year: y, month: mo, day: d, hour: h, minute: mi, second: s };
        let text = formatted(&l, form);
        let time_ok = form == Form::Date || (h <= 23 && mi <= 59 && s <= 60);
        let valid = y >= 1 && days_in_month(y, mo).is_some_and(|last| (1..=last).contains(&d)) && time_ok;
        let want = valid.then(|| (if form == Form::Date { Local { hour: 0, minute: 0, second: 0, ..l } } else { l }, form));
        prop_assert_eq!(parse_local(&text), want, "{}", text);
    }

    #[test]
    fn a_duration_written_out_reads_back(sign in 0..3usize, w in 0u32..1000, d in 0u32..1000, h in 0u32..1000, m in 0u32..1000, s in 0u32..1000, week in any::<bool>()) {
        let prefix = ["", "+", "-"][sign];
        let (text, secs) = if week {
            (format!("{prefix}P{w}W"), i64::from(w) * 604_800)
        } else {
            (format!("{prefix}P{d}DT{h}H{m}M{s}S"), i64::from(d) * 86_400 + i64::from(h) * 3600 + i64::from(m) * 60 + i64::from(s))
        };
        let want = if sign == 2 { -secs } else { secs };
        prop_assert_eq!(parse_duration(&text), Some(want), "{}", text);
    }

    #[test]
    fn no_value_parser_panics_on_any_text(text in "[-+PTWDHMSZ0-9:.,;\\\\ tz\u{e9}]{0,24}") {
        let _ = parse_local(&text);
        let _ = parse_duration(&text);
        let _ = parse_offset(&text);
        let _ = When::parse(&text, Some(&text), Some(&text));
        let _ = unescape(&text);
        prop_assert!(list(&text).count() >= 1);
    }

    #[test]
    fn text_the_device_writes_reads_back_through_unescape_and_list(
        items in prop::collection::vec("[\\PC\n\t]{0,20}", 1..5),
    ) {
        for item in &items {
            let escaped = ics::text(item);
            prop_assert_eq!(unescape(&escaped), item.as_str());
        }
        let joined = items.iter().map(|i| ics::text(i)).collect::<Vec<_>>().join(",");
        let back: Vec<_> = list(&joined).map(|i| unescape(i).into_owned()).collect();
        prop_assert_eq!(back, items);
    }
}

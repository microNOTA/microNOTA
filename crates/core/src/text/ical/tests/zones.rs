// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The zones of an object: `tzdb` first, the `VTIMEZONE` otherwise, each checked against the table's own rule over decades.

use super::*;
use crate::time::UnixSecs;
use crate::tz::{TzRule, UTC};
use crate::tzdb;

/// `bytes` read to the end; the zones it defined.
fn zones_of(bytes: &[u8]) -> Zones {
    let mut reader = Reader::new(ITEM_MAX);
    let sink = &mut |_: Event<'_>| Ok(());
    reader.feed(bytes, sink).unwrap();
    reader.finish(sink).unwrap();
    reader.zones().clone()
}

fn renamed(bytes: &[u8], from: &str, to: &str) -> Vec<u8> {
    String::from_utf8(bytes.to_vec())
        .unwrap()
        .replace(from, to)
        .into_bytes()
}

fn iana(name: &str) -> TzRule {
    tzdb::lookup(name).unwrap()
}

/// Every half hour from 2008 to 2037 (and the decades before, when `from` says so) has the same offset in both rules.
fn same_offsets(got: &TzRule, want: &TzRule, from_year: i64) {
    let from = (from_year - 1970) * 365 * 86_400;
    let mut t = from;
    let mut checked = 0;
    while t < 2_145_916_800 {
        let at = UnixSecs::new(t);
        assert_eq!(got.offset_at(at), want.offset_at(at), "at {t}");
        t += 1800;
        checked += 1;
    }
    assert!(checked > (2037 - from_year) * 17_000, "{checked}");
}

#[test]
fn a_tzid_of_the_table_maps_to_it_with_its_aliases_and_the_globally_unique_form() {
    let none = Zones::default();
    assert_eq!(none.resolve("Europe/Berlin"), Some(iana("Europe/Berlin")));
    assert_eq!(none.resolve("Etc/UTC"), Some(UTC));
    assert_eq!(none.resolve("UTC"), Some(UTC));
    assert_eq!(
        none.resolve("/mozilla.org/20050126_1/Europe/Berlin"),
        Some(iana("Europe/Berlin"))
    );
    assert_eq!(
        none.resolve("/freeassociation.sourceforge.net/Tzfile/America/Argentina/Buenos_Aires"),
        Some(iana("America/Argentina/Buenos_Aires"))
    );
    for unknown in [
        "",
        "/",
        "//",
        "/nonsense/xx",
        "europe/berlin",
        "W. Europe Standard Time",
        "Europe/",
        "Berlin",
        "Mars/Olympus",
    ] {
        assert_eq!(none.resolve(unknown), None, "{unknown:?}");
    }
}

#[test]
fn the_seeds_vtimezone_gives_the_rule_of_europe_berlin() {
    for name in [
        "seed/calendar.ics",
        "seed_py/gen-se-003.ics",
        "seed_py/gen-ev-00002.ics",
    ] {
        let bytes = renamed(&fixture(name), "Europe/Berlin", "Copy of Berlin");
        let zones = zones_of(&bytes);
        assert_eq!(zones.len(), 1, "{name}");
        same_offsets(
            &zones.resolve("Copy of Berlin").unwrap(),
            &iana("Europe/Berlin"),
            2000,
        );
        // names compare without regard to case
        assert!(zones.resolve("COPY OF berlin").is_some());
    }
}

#[test]
fn a_vtimezone_with_the_standard_part_first_as_radicale_writes_it() {
    let answer = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/text/tests/fixtures/radicale/multiget.xml"),
    )
    .unwrap();
    // the object between the tags, entities undone by hand: there are none in this one
    let text = String::from_utf8(answer).unwrap();
    let from = text.find("BEGIN:VCALENDAR").unwrap();
    let object = text[from..text.find("</C:calendar-data>").unwrap()]
        .replace("Europe/Berlin", "Copy of Berlin");
    let zones = zones_of(object.replace("\r\n", "\n").as_bytes());
    same_offsets(
        &zones.resolve("Copy of Berlin").unwrap(),
        &iana("Europe/Berlin"),
        2000,
    );
}

#[test]
fn the_rfc_example_with_its_many_observances_gives_the_current_rule_of_new_york() {
    let bytes = renamed(
        &fixture("zones/rfc_new_york.ics"),
        "America/New_York",
        "Eastern (RFC)",
    );
    let zones = zones_of(&bytes);
    let rule = zones.resolve("Eastern (RFC)").unwrap();
    same_offsets(&rule, &iana("America/New_York"), 2007);
    assert_eq!(
        rule.daylight()
            .map(|d| (d.start.month(), d.start.week(), d.end.month(), d.end.week())),
        Some((3, 2, 11, 1))
    );
}

#[test]
fn zones_that_tzdb_does_not_name_come_from_the_object() {
    let outlook = zones_of(&fixture("zones/outlook_pacific.ics"));
    same_offsets(
        &outlook.resolve("Pacific Standard Time").unwrap(),
        &iana("America/Los_Angeles"),
        2007,
    );
    let south = zones_of(&fixture("zones/southern.ics"));
    same_offsets(
        &south.resolve("AUS Eastern (example)").unwrap(),
        &iana("Australia/Sydney"),
        2008,
    );
    let fixed = zones_of(&fixture("zones/fixed.ics"));
    same_offsets(
        &fixed.resolve("India (example)").unwrap(),
        &iana("Asia/Kolkata"),
        1946,
    );
    // daylight saving that ended: the rules with an end are not used, the last observance is the offset
    let ended = fixed.resolve("Ended (example)").unwrap();
    assert!(ended.daylight().is_none());
    assert_eq!(ended.std_east_secs(), 3 * 3600);
    same_offsets(&ended, &crate::tz::parse("<+03>-3").unwrap(), 2016);
}

#[test]
fn the_events_of_those_objects_land_on_the_right_instants() {
    // the first DTSTART/DTEND/DUE of an object, read in two steps: the zone may come after its use
    fn instants(bytes: &[u8]) -> Vec<Option<i64>> {
        let mut reader = Reader::new(ITEM_MAX);
        let mut times = Vec::new();
        let sink = &mut |e: Event<'_>| {
            if let Event::Property(p) = e {
                if p.parent() == Comp::Event && (p.is("DTSTART") || p.is("DTEND")) {
                    times.push((p.value().to_owned(), p.param("TZID").map(str::to_owned)));
                }
            }
            Ok(())
        };
        reader.feed(bytes, sink).unwrap();
        reader.finish(sink).unwrap();
        times
            .iter()
            .map(|(value, tzid)| {
                let when = When::parse(value, None, tzid.as_deref())?;
                when.instant(reader.zones(), &UTC).map(UnixSecs::get)
            })
            .collect()
    }
    assert_eq!(
        instants(&fixture("zones/outlook_pacific.ics")),
        [Some(1_815_670_800), Some(1_815_674_400)]
    );
    assert_eq!(
        instants(&fixture("zones/southern.ics")),
        [Some(1_797_285_600)]
    );
    assert_eq!(
        instants(&fixture("zones/fixed.ics")),
        [Some(1_797_305_400), Some(1_797_318_000)]
    );
    assert_eq!(
        instants(&fixture("zones/rfc_new_york.ics")),
        [Some(1_805_029_200), Some(1_805_032_800)]
    );
    assert_eq!(
        instants(&fixture("seed/calendar.ics"))[..2],
        [Some(1_794_297_600), Some(1_794_301_200)]
    );
    // the zone after its use
    let late = b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART;TZID=Late:20261215T090000\r\nEND:VEVENT\r\nBEGIN:VTIMEZONE\r\nTZID:Late\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0000\r\nTZOFFSETTO:+0530\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nEND:VCALENDAR\r\n";
    assert_eq!(instants(late), [Some(1_797_305_400)]);
    // an unknown zone has no instant: the caller decides
    let unknown = b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART;TZID=Nowhere:20261215T090000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    assert_eq!(instants(unknown), [None]);
}

/// A `VTIMEZONE` named `id` from two observances `(offset from, offset to, dtstart, extra lines)`.
fn zone_object(id: &str, std: (&str, &str, &str, &str), dst: (&str, &str, &str, &str)) -> Vec<u8> {
    let part = |kind: &str, o: (&str, &str, &str, &str)| {
        format!("BEGIN:{kind}\r\nTZOFFSETFROM:{}\r\nTZOFFSETTO:{}\r\nDTSTART:{}\r\n{}\r\nEND:{kind}\r\n", o.0, o.1, o.2, o.3)
    };
    format!(
        "BEGIN:VCALENDAR\r\nBEGIN:VTIMEZONE\r\nTZID:{id}\r\n{}{}END:VTIMEZONE\r\nEND:VCALENDAR\r\n",
        part("STANDARD", std),
        part("DAYLIGHT", dst)
    )
    .into_bytes()
}

const BERLIN_STD: (&str, &str, &str, &str) = (
    "+0200",
    "+0100",
    "19701025T030000",
    "RRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU",
);
const BERLIN_DST: (&str, &str, &str, &str) = (
    "+0100",
    "+0200",
    "19700329T020000",
    "RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU",
);

#[test]
fn other_spellings_of_the_same_yearly_rule() {
    let berlin = iana("Europe/Berlin");
    for (std, dst) in [
        (BERLIN_STD, BERLIN_DST),
        (
            (
                "+0200",
                "+0100",
                "19701025T030000",
                "RRULE:FREQ=YEARLY;INTERVAL=1;WKST=MO;BYDAY=SU;BYSETPOS=-1;BYMONTH=10",
            ),
            BERLIN_DST,
        ),
        (
            BERLIN_STD,
            (
                "+0100",
                "+0200",
                "19700329T020000",
                "RRULE:byday=-1su;bymonth=3;freq=yearly",
            ),
        ),
    ] {
        let zones = zones_of(&zone_object("Z", std, dst));
        same_offsets(&zones.resolve("Z").unwrap(), &berlin, 2000);
    }
    // the second Sunday of March and the first of November at 02:00 is the United States
    let us = zone_object(
        "US",
        (
            "-0400",
            "-0500",
            "20071104T020000",
            "RRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU",
        ),
        (
            "-0500",
            "-0400",
            "20070311T020000",
            "RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=SU;BYSETPOS=2",
        ),
    );
    same_offsets(
        &zones_of(&us).resolve("US").unwrap(),
        &iana("America/New_York"),
        2007,
    );
}

#[test]
fn a_rule_the_reader_cannot_express_falls_back_to_the_fixed_offset_of_the_latest_observance() {
    for rule in [
        "RRULE:FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=25,26,27,28,29,30,31;BYDAY=SU",
        "RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=5SU",
        "RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-2SU",
        "RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=SU,MO",
        "RRULE:FREQ=YEARLY;INTERVAL=2;BYMONTH=3;BYDAY=-1SU",
        "RRULE:FREQ=MONTHLY;BYMONTH=3;BYDAY=-1SU",
        "RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU;COUNT=40",
        "RRULE:FREQ=YEARLY;BYMONTH=13;BYDAY=-1SU",
        "RRULE:FREQ=YEARLY;BYDAY=-1SU",
        "RDATE:20260329T020000",
        "RRULE:nonsense",
    ] {
        let dst = ("+0100", "+0200", "19700329T020000", rule);
        let zone = zones_of(&zone_object("Odd", BERLIN_STD, dst))
            .resolve("Odd")
            .unwrap();
        assert!(zone.daylight().is_none(), "{rule}");
        // the latest start is the standard part (1970-10-25), the daylight part (1970-03-29) is earlier
        assert_eq!(zone.std_east_secs(), 3600, "{rule}");
    }
}

#[test]
fn zones_that_cannot_be_read_are_not_defined() {
    let cases = [
        "BEGIN:VTIMEZONE\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0000\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\nEND:VTIMEZONE", // no TZID
        "BEGIN:VTIMEZONE\r\nTZID:X\r\nEND:VTIMEZONE",
        "BEGIN:VTIMEZONE\r\nTZID:X\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0000\r\nEND:STANDARD\r\nEND:VTIMEZONE", // no TZOFFSETTO
        "BEGIN:VTIMEZONE\r\nTZID:X\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0000\r\nTZOFFSETTO:+9999\r\nEND:STANDARD\r\nEND:VTIMEZONE",
        "BEGIN:VTIMEZONE\r\nTZID:X\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000Z\r\nTZOFFSETFROM:+0000\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\nEND:VTIMEZONE",
        "BEGIN:VTIMEZONE\r\nTZID:X\r\nBEGIN:STANDARD\r\nTZOFFSETFROM:+0000\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\nEND:VTIMEZONE", // no DTSTART
        "BEGIN:VTIMEZONE\r\nTZID:X\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\nEND:VTIMEZONE", // no TZOFFSETFROM
    ];
    for inner in cases {
        let zones = zones_of(format!("BEGIN:VCALENDAR\r\n{inner}\r\nEND:VCALENDAR\r\n").as_bytes());
        assert!(zones.is_empty(), "{inner}");
    }
}

#[test]
fn the_number_of_zones_and_the_length_of_a_name_are_bounded() {
    let zone = |id: &str, hours: u8| {
        format!("BEGIN:VTIMEZONE\r\nTZID:{id}\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0000\r\nTZOFFSETTO:+{hours:02}00\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n")
    };
    let mut body: String = (1..=MAX_ZONES as u8 + 2)
        .map(|i| zone(&format!("Z{i}"), i))
        .collect();
    body += &zone("Z1", 20);
    let zones = zones_of(format!("BEGIN:VCALENDAR\r\n{body}END:VCALENDAR\r\n").as_bytes());
    assert_eq!(zones.len(), MAX_ZONES);
    assert_eq!(
        zones.resolve("Z8").map(|z| z.std_east_secs()),
        Some(8 * 3600)
    );
    assert_eq!(zones.resolve("Z9"), None);
    // the first of two zones with one name stays
    assert_eq!(zones.resolve("Z1").map(|z| z.std_east_secs()), Some(3600));
    let long = "L".repeat(MAX_TZID);
    let zones = zones_of(
        format!(
            "BEGIN:VCALENDAR\r\n{}{}END:VCALENDAR\r\n",
            zone(&long, 5),
            zone(&format!("{long}L"), 6)
        )
        .as_bytes(),
    );
    assert_eq!(zones.len(), 1);
    assert!(zones.resolve(&long).is_some() && zones.resolve(&format!("{long}L")).is_none());
}

#[test]
fn a_new_object_starts_with_no_zones_and_a_zone_does_not_leak_into_the_next() {
    let mut reader = Reader::new(ITEM_MAX);
    let sink = &mut |_: Event<'_>| Ok(());
    reader.feed(&fixture("zones/fixed.ics"), sink).unwrap();
    reader.finish(sink).unwrap();
    assert_eq!(reader.zones().len(), 2);
    reader.reset();
    assert!(reader.zones().is_empty());
    // an object that fails half way through its zone leaves nothing behind either
    reader.feed(b"BEGIN:VCALENDAR\r\nBEGIN:VTIMEZONE\r\nTZID:Half\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\n", sink).unwrap();
    reader.reset();
    let plain = b"BEGIN:VCALENDAR\r\nBEGIN:VTIMEZONE\r\nBEGIN:STANDARD\r\nTZOFFSETFROM:+0000\r\nTZOFFSETTO:+0100\r\nDTSTART:19700101T000000\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nEND:VCALENDAR\r\n";
    reader.feed(plain, sink).unwrap();
    reader.finish(sink).unwrap();
    assert!(
        reader.zones().is_empty(),
        "the TZID of the half object must not carry over"
    );
}

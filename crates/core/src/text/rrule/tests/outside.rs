// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A rule outside the subset gives the first instance and says why; a master that cannot be placed is an error; hostile rules never panic.

use super::*;

const BERLIN: &str = "Europe/Berlin";

fn first_only(rule: &str, why: Outside) {
    let case = Case::new("20261102T180000").tz(BERLIN).rule(rule);
    let got = case.run("20261101", "20271231").unwrap();
    assert_eq!(got.repeat, Repeat::Outside(why), "{rule}");
    assert_eq!(ids(&got), ["20261102T180000"], "{rule}");
    assert_eq!(got.occurrences[0].source, Source::Rule);
}

#[test]
fn a_frequency_below_a_day_is_outside() {
    for freq in ["HOURLY", "MINUTELY", "SECONDLY"] {
        first_only(&format!("FREQ={freq};COUNT=5"), Outside::Frequency);
    }
}

#[test]
fn the_parts_the_expander_does_not_compute_are_outside() {
    for rule in [
        "FREQ=DAILY;BYHOUR=9",
        "FREQ=DAILY;BYMINUTE=5",
        "FREQ=DAILY;BYSECOND=5",
        "FREQ=YEARLY;BYYEARDAY=1,100,200",
        "FREQ=YEARLY;BYWEEKNO=20;BYDAY=MO",
        "FREQ=DAILY;X-NOTA=1",
        "FREQ=WEEKLY;BYMONTHDAY=1",
        "FREQ=DAILY;BYDAY=1MO",
        "FREQ=WEEKLY;BYDAY=-1MO",
        "FREQ=MONTHLY;BYDAY=1MO;BYMONTHDAY=1,2",
    ] {
        first_only(rule, Outside::Part);
    }
}

#[test]
fn a_list_of_set_positions_is_outside() {
    first_only("FREQ=MONTHLY;BYDAY=MO,TU;BYSETPOS=1,2", Outside::SetPos);
}

#[test]
fn a_rule_that_does_not_parse_is_outside() {
    for rule in [
        "",
        "COUNT=3",
        "FREQ=",
        "FREQ=FORTNIGHTLY",
        "FREQ=DAILY;FREQ=DAILY",
        "FREQ=DAILY;INTERVAL=0",
        "FREQ=DAILY;INTERVAL=-1",
        "FREQ=DAILY;COUNT=0",
        "FREQ=DAILY;UNTIL=tomorrow",
        "FREQ=DAILY;BOGUS=1",
        "FREQ=DAILY;COUNT",
        "FREQ=MONTHLY;BYMONTHDAY=32",
        "FREQ=MONTHLY;BYMONTHDAY=0",
        "FREQ=MONTHLY;BYMONTH=13",
        "FREQ=MONTHLY;BYDAY=0MO",
        "FREQ=MONTHLY;BYDAY=54MO",
        "FREQ=MONTHLY;BYDAY=XX",
        "FREQ=MONTHLY;BYDAY=",
        "FREQ=MONTHLY;BYDAY=é",
        "FREQ=MONTHLY;BYSETPOS=0",
        "FREQ=MONTHLY;BYSETPOS=367",
        "FREQ=WEEKLY;WKST=XX",
        "FREQ=DAILY;INTERVAL=99999999999999999999",
        "FREQ=DAILY;COUNT=1234567890123",
    ] {
        first_only(rule, Outside::Syntax);
    }
}

#[test]
fn a_list_longer_than_the_bound_is_outside() {
    let long = vec!["MO"; 65].join(",");
    first_only(&format!("FREQ=WEEKLY;BYDAY={long}"), Outside::Syntax);
    let ok = vec!["MO"; 64].join(",");
    let case = Case::new("20261102T180000")
        .tz(BERLIN)
        .rule(&format!("FREQ=WEEKLY;COUNT=2;BYDAY={ok}"));
    assert_eq!(
        case.run("20261101", "20271231").unwrap().repeat,
        Repeat::Whole
    );
}

#[test]
fn a_rule_may_be_written_in_lower_case_and_with_a_trailing_semicolon() {
    let case = Case::new("20261102T180000")
        .tz(BERLIN)
        .rule("freq=weekly;count=3;byday=mo;");
    let got = case.run("20261101", "20271231").unwrap();
    assert_eq!(got.repeat, Repeat::Whole);
    assert_eq!(got.occurrences.len(), 3);
}

#[test]
fn the_first_instance_alone_follows_the_window_too() {
    let case = Case::new("20261102T180000").tz(BERLIN).rule("FREQ=HOURLY");
    let got = case.run("20261201", "20261231").unwrap();
    assert_eq!(got.repeat, Repeat::Outside(Outside::Frequency));
    assert!(got.occurrences.is_empty());
}

#[test]
fn dates_in_an_unknown_zone_or_of_the_wrong_kind_are_outside() {
    let start = when("20261102T180000", Some(BERLIN));
    let base = Master {
        start,
        length: Length::Secs(3600),
        rule: Some("FREQ=DAILY;COUNT=3"),
        exdates: Vec::new(),
        rdates: Vec::new(),
        unreadable: false,
    };
    let (zones, device) = (Zones::default(), crate::tz::UTC);
    let bounds = Bounds::new(day("20261101"), day("20261231"));
    fn run<'a>(
        master: &Master<'a>,
        zones: &Zones,
        device: &TzRule,
        bounds: Bounds,
    ) -> Expanded<'a> {
        expand(master, &[], zones, device, bounds).unwrap()
    }
    let run = |master: &Master<'static>| run(master, &zones, &device, bounds);

    let mars = When::parse("20261103T180000", None, Some("Mars/Olympus")).unwrap();
    let got = run(&Master {
        exdates: vec![mars],
        ..base.clone()
    });
    assert_eq!(got.repeat, Repeat::Outside(Outside::Dates));
    let got = run(&Master {
        rdates: vec![mars],
        ..base.clone()
    });
    assert_eq!(got.repeat, Repeat::Outside(Outside::Dates));
    let got = run(&Master {
        rdates: vec![when("20261110", None)],
        ..base.clone()
    });
    assert_eq!(
        got.repeat,
        Repeat::Outside(Outside::Dates),
        "a day on a timed series"
    );
    let got = run(&Master {
        unreadable: true,
        ..base.clone()
    });
    assert_eq!(got.repeat, Repeat::Outside(Outside::Syntax));
    let override_in_mars = Override {
        id: mars,
        start: mars,
        length: Length::Secs(0),
        cancelled: false,
        future: false,
    };
    let got = expand(&base, &[override_in_mars], &zones, &device, bounds).unwrap();
    assert_eq!(got.repeat, Repeat::Outside(Outside::Dates));
}

#[test]
fn a_master_that_cannot_be_placed_is_an_error() {
    let unknown = Case::new("20261102T180000").tz("Mars/Olympus");
    assert_eq!(
        unknown.run("20261101", "20261231").unwrap_err(),
        Error::Zone
    );
    let early = Case::new("19601102T180000").rule("FREQ=DAILY");
    assert_eq!(early.run("19700101", "20261231").unwrap_err(), Error::Start);
}

#[test]
fn hostile_rules_never_panic_and_always_answer() {
    let junk = [
        ";;;;",
        "=",
        "FREQ=DAILY;=",
        "FREQ=DAILY;BYDAY=,,,",
        "FREQ=DAILY;BYMONTHDAY=,",
        "FREQ=MONTHLY;BYMONTHDAY=-31,31,-31,31",
        "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29,30,31;BYSETPOS=-366",
        "FREQ=YEARLY;INTERVAL=999999999;COUNT=999999999",
        "FREQ=MONTHLY;INTERVAL=999999999",
        "FREQ=WEEKLY;INTERVAL=999999999;BYDAY=MO,TU,WE,TH,FR,SA,SU",
        "FREQ=DAILY;UNTIL=00000101T000000Z",
        "FREQ=DAILY;UNTIL=19000101",
        "FREQ=DAILY;UNTIL=99991231T235959Z",
        "FREQ=MONTHLY;BYDAY=53MO,-53MO,1MO,-1MO,53SU;BYSETPOS=1",
        "FREQ=YEARLY;BYDAY=53MO,-53MO",
        "\u{0}\u{1}\u{2}",
        "FREQ=DAILY;BYDAY=\u{1F4A5}",
        "FREQ=DAILY;BYDAY=M\u{e9}",
    ];
    for rule in junk {
        let case = Case::new("20261102T180000").tz(BERLIN).rule(rule);
        let got = case.run("20261101", "99991231").unwrap();
        assert!(got.occurrences.len() <= MAX_OCCURRENCES, "{rule:?}");
    }
}

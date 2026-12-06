// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Repeating events: one item per occurrence inside the window, overrides, deletions, rules outside the subset, the cap and the
//! days that enter the window.

use std::collections::HashSet;

use super::map::one;
use super::*;
use crate::connect::conv::RemoteReminder;

const WEEKLY: &str = "DTSTART;TZID=Europe/Berlin:20261001T100000\r\nDTEND;TZID=Europe/Berlin:20261001T110000\r\nRRULE:FREQ=WEEKLY;BYDAY=TH\r\nSUMMARY:Weekly";

fn occs(got: &Got) -> Vec<String> {
    got.live()
        .iter()
        .map(|i| i.link.occ.clone().unwrap_or_default())
        .collect()
}

#[test]
fn a_weekly_meeting_is_one_event_per_occurrence_in_the_window_and_none_outside() {
    let data = ics(&event("w", WEEKLY));
    let got = one("w", "e1", &data, vec![]);
    let found = occs(&got);
    assert_eq!(found.len(), 14);
    assert_eq!(found.first().unwrap(), "20261112T100000");
    assert_eq!(found.last().unwrap(), "20270211T100000");
    let mut sorted = found.clone();
    sorted.sort();
    assert_eq!(found, sorted);
    for item in got.live() {
        assert_eq!(item.link.id, "w");
        assert_eq!(item.link.version, "\"e1\"");
        assert_eq!(item.link.href.as_deref(), Some("/user/calendar/w.ics"));
        assert_eq!(item.fields.title, "Weekly");
        let start = item.fields.start.as_ref().unwrap();
        assert_eq!(
            (start.time.map(|t| t.hour()), start.zone.as_deref()),
            (Some(10), Some("Europe/Berlin")),
            "10:00 stays 10:00 across the change of the clock"
        );
        assert_eq!(item.key, None);
    }
}

#[test]
fn an_override_replaces_its_occurrence_with_its_own_fields() {
    let moved = event(
        "w",
        "RECURRENCE-ID;TZID=Europe/Berlin:20261126T100000\r\nDTSTART;TZID=Europe/Berlin:20261127T110000\r\nDTEND;TZID=Europe/Berlin:20261127T120000\r\nSUMMARY:Weekly (moved)\r\nLOCATION:Room 2",
    );
    let data = ics(&format!(
        "{}{moved}",
        event("w", &format!("{WEEKLY}\r\nLOCATION:Room 1"))
    ));
    let got = one("w", "e1", &data, vec![]);
    assert_eq!(got.live().len(), 14);
    let item = got
        .live()
        .into_iter()
        .find(|i| i.link.occ.as_deref() == Some("20261126T100000"))
        .unwrap();
    assert_eq!(item.fields.title, "Weekly (moved)");
    assert_eq!(item.fields.place, "Room 2");
    assert_eq!(
        item.fields.start.as_ref().unwrap().date,
        CivilDate::new(2026, 11, 27).unwrap()
    );
    let other = got
        .live()
        .into_iter()
        .find(|i| i.link.occ.as_deref() == Some("20261119T100000"))
        .unwrap();
    assert_eq!(other.fields.place, "Room 1");
}

#[test]
fn an_override_brings_its_own_reminders_else_the_masters() {
    let alarm = |m: u32| {
        format!(
            "BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:x\r\nTRIGGER:-PT{m}M\r\nEND:VALARM\r\n"
        )
    };
    let master = format!(
        "BEGIN:VEVENT\r\nUID:w\r\nDTSTAMP:20261101T120000Z\r\n{WEEKLY}\r\n{}END:VEVENT\r\n",
        alarm(10)
    );
    let moved = format!(
        "BEGIN:VEVENT\r\nUID:w\r\nDTSTAMP:20261101T120000Z\r\nRECURRENCE-ID;TZID=Europe/Berlin:20261126T100000\r\nDTSTART;TZID=Europe/Berlin:20261126T100000\r\nSUMMARY:M\r\n{}END:VEVENT\r\n",
        alarm(45)
    );
    let got = one("w", "e1", &ics(&format!("{master}{moved}")), vec![]);
    let reminders = |occ: &str| {
        got.live()
            .into_iter()
            .find(|i| i.link.occ.as_deref() == Some(occ))
            .unwrap()
            .fields
            .reminders
            .clone()
    };
    assert_eq!(reminders("20261119T100000"), [RemoteReminder::Before(10)]);
    assert_eq!(reminders("20261126T100000"), [RemoteReminder::Before(45)]);
}

#[test]
fn an_occurrence_the_object_no_longer_yields_is_deleted_inside_the_days_it_covered() {
    let data = ics(&event(
        "w",
        &format!("{WEEKLY}\r\nEXDATE;TZID=Europe/Berlin:20261126T100000"),
    ));
    let a = href("w");
    let known = vec![
        (a.as_str(), "w", "\"e0\"", Some("20261119T100000")),
        (a.as_str(), "w", "\"e0\"", Some("20261126T100000")),
        (a.as_str(), "w", "\"e0\"", Some("20261105T100000")),
        (a.as_str(), "w", "\"e0\"", Some("20270304T100000")),
    ];
    let got = one("w", "e1", &data, known);
    let gone: Vec<_> = got
        .gone()
        .iter()
        .map(|i| i.link.occ.clone().unwrap())
        .collect();
    assert_eq!(
        gone,
        ["20261126T100000"],
        "before the window the clean-up's, beyond it not read"
    );
    assert_eq!(got.live().len(), 13);
    assert_eq!(got.gone()[0].link.version, "\"e0\"");
}

#[test]
fn an_event_that_became_a_series_deletes_its_plain_link_and_the_reverse() {
    let a = href("w");
    let got = one(
        "w",
        "e1",
        &ics(&event("w", WEEKLY)),
        vec![(&a, "w", "\"e0\"", None)],
    );
    assert_eq!(got.live().len(), 14);
    assert_eq!(got.gone().len(), 1);
    assert_eq!(got.gone()[0].link.occ, None);

    let plain = ics(&event("w", "DTSTART:20261125T080000Z\r\nSUMMARY:Once"));
    let known = vec![
        (a.as_str(), "w", "\"e0\"", Some("20261119T100000")),
        (a.as_str(), "w", "\"e0\"", Some("20261126T100000")),
    ];
    let got = one("w", "e1", &plain, known);
    assert_eq!(got.live().len(), 1);
    assert_eq!(got.live()[0].link.occ, None);
    assert_eq!(got.gone().len(), 2);
}

#[test]
fn a_rule_outside_the_subset_brings_the_first_instance_and_a_refusal() {
    let data = ics(&event(
        "w",
        "DTSTART;TZID=Europe/Berlin:20261201T100000\r\nDTEND;TZID=Europe/Berlin:20261201T110000\r\nRRULE:FREQ=DAILY;BYHOUR=9,10\r\nSUMMARY:Odd",
    ));
    let a = href("w");
    let known = vec![(a.as_str(), "w", "\"e0\"", Some("20261208T100000"))];
    let got = one("w", "e1", &data, known);
    assert_eq!(got.live().len(), 1);
    assert_eq!(got.live()[0].link.occ.as_deref(), Some("20261201T100000"));
    assert_eq!(got.refused, [("w".to_owned(), Reason::Repeat)]);
    assert!(
        got.gone().is_empty(),
        "what cannot be followed is not concluded deleted"
    );
}

#[test]
fn a_series_ended_by_count_or_until_stays_inside_its_end() {
    let data = ics(&event(
        "w",
        "DTSTART;TZID=Europe/Berlin:20261116T100000\r\nDTEND;TZID=Europe/Berlin:20261116T110000\r\nRRULE:FREQ=DAILY;COUNT=3\r\nSUMMARY:Three",
    ));
    let got = one("w", "e1", &data, vec![]);
    assert_eq!(
        occs(&got),
        ["20261116T100000", "20261117T100000", "20261118T100000"]
    );
}

#[test]
fn a_series_that_began_long_ago_gives_only_the_window() {
    let data = ics(&event(
        "w",
        "DTSTART;TZID=Europe/Berlin:20180105T100000\r\nDTEND;TZID=Europe/Berlin:20180105T110000\r\nRRULE:FREQ=MONTHLY;BYDAY=1FR\r\nSUMMARY:Monthly",
    ));
    let got = one("w", "e1", &data, vec![]);
    assert_eq!(
        occs(&got),
        ["20261204T100000", "20270101T100000", "20270205T100000"]
    );
}

#[test]
fn an_answer_that_made_many_items_is_cut_and_the_rest_asked_again() {
    let names: Vec<String> = (0..6).map(|n| format!("d{n}")).collect();
    let daily = |n: &str| {
        ics(&event(
            n,
            "DTSTART;TZID=Europe/Berlin:20261101T100000\r\nDTEND;TZID=Europe/Berlin:20261101T110000\r\nRRULE:FREQ=DAILY\r\nSUMMARY:Daily",
        ))
    };
    let rows: Vec<String> = names.iter().map(|n| row(&href(n), "e1")).collect();
    let all: Vec<String> = names
        .iter()
        .map(|n| object(&href(n), "e1", &daily(n)))
        .collect();
    let hrefs: Vec<String> = names.iter().map(|n| href(n)).collect();
    let all_words = multiget_words(&hrefs.iter().map(String::as_str).collect::<Vec<_>>());
    let all_words: Vec<&str> = all_words.iter().map(String::as_str).collect();
    let last = multiget_words(&[hrefs[5].as_str()]);
    let last: Vec<&str> = last.iter().map(String::as_str).collect();
    let mut dav = Dav::new()
        .on(
            Verb::Report,
            &["sync-collection"],
            xml(&report(Some("T1"), &rows)),
        )
        .on(Verb::Report, &all_words, xml(&multistatus(&all)))
        .on(Verb::Report, &last, xml(&multistatus(&all[5..])));
    dav.piece = 100;
    let mut r = read(token(TOKEN0), vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(got.done, "{:?}", got.failed);
    let multiget = dav.reports("calendar-multiget");
    assert_eq!(multiget.len(), 2, "the answer was cut once");
    assert_eq!(multiget[1].body.matches("<d:href>").count(), 1);
    let found: HashSet<(String, String)> = got
        .live()
        .iter()
        .map(|i| (i.link.id.clone(), i.link.occ.clone().unwrap()))
        .collect();
    assert_eq!(found.len(), 6 * 98, "every occurrence once");
    assert_eq!(got.live().len(), 6 * 98, "none twice");
    assert_eq!(r.cursor().unwrap().token.as_deref(), Some("T1"));
}

// ---- the days that enter the window

fn entering(days: Option<Window>) -> Read {
    let a = href("known-plain");
    let s = href("known-series");
    let mut spec = spec(
        token(TOKEN0),
        Box::new(links(vec![
            (&a, "kp", "\"p1\"", None),
            (&s, "ks", "\"s1\"", Some("20261119T100000")),
        ])),
    );
    spec.entered = days;
    Read::new(spec).unwrap()
}

fn entered() -> Window {
    Window {
        from: CivilDate::new(2027, 2, 17).unwrap(),
        to: CivilDate::new(2027, 2, 18).unwrap(),
    }
}

#[test]
fn the_days_that_enter_the_window_are_looked_up_and_what_touches_them_is_read() {
    let (plain, series, fresh) = (href("known-plain"), href("known-series"), href("fresh"));
    let query_rows = [row(&plain, "p1"), row(&series, "s1"), row(&fresh, "f1")];
    let mut dav = Dav::new()
        .on(
            Verb::Report,
            &["sync-collection"],
            xml(&report(Some("T1"), &[])),
        )
        .on(
            Verb::Report,
            &["calendar-query"],
            xml(&multistatus(&query_rows)),
        )
        .on(
            Verb::Report,
            &["calendar-multiget"],
            xml(&multistatus(&[
                object(&series, "s1", &ics(&event("ks", WEEKLY))),
                object(
                    &fresh,
                    "f1",
                    &ics(&event("kf", "DTSTART:20270217T080000Z\r\nSUMMARY:Entering")),
                ),
            ])),
        );
    let mut r = entering(Some(entered()));
    let got = drive(&mut r, &mut dav);
    assert!(got.done, "{:?}", got.failed);
    let query = dav.reports("calendar-query");
    assert_eq!(query.len(), 1);
    assert_eq!(query[0].depth, "1");
    assert!(
        query[0]
            .body
            .contains("<c:time-range start=\"20270216T000000Z\" end=\"20270220T000000Z\"/>"),
        "{}",
        query[0].body
    );
    assert!(query[0].body.contains("name=\"VEVENT\""));
    let multiget = dav.reports("calendar-multiget");
    assert_eq!(multiget.len(), 1);
    let asked = &multiget[0].body;
    assert!(asked.contains(&series) && asked.contains(&fresh));
    assert!(
        !asked.contains(&plain),
        "a linked event at its version is not read again"
    );
    assert!(got.live().iter().any(|i| i.link.id == "kf"));
    assert_eq!(got.live().iter().filter(|i| i.link.id == "ks").count(), 14);
    assert_eq!(r.cursor().unwrap().token.as_deref(), Some("T1"));
    // the report came before the query
    let order: Vec<bool> = dav
        .sent
        .iter()
        .map(|s| s.body.contains("sync-collection"))
        .collect();
    assert_eq!(order, [true, false, false]);
}

#[test]
fn no_days_entering_means_no_query() {
    let mut dav = Dav::new().on(
        Verb::Report,
        &["sync-collection"],
        xml(&report(Some("T1"), &[])),
    );
    let got = drive(&mut entering(None), &mut dav);
    assert!(got.done);
    assert_eq!(dav.sent.len(), 1);
}

#[test]
fn an_object_read_for_a_change_is_not_read_again_for_the_days() {
    let series = href("known-series");
    let mut dav = Dav::new()
        .on(
            Verb::Report,
            &["sync-collection"],
            xml(&report(Some("T1"), &[row(&series, "s2")])),
        )
        .on(
            Verb::Report,
            &["calendar-query"],
            xml(&multistatus(&[row(&series, "s2")])),
        )
        .on(
            Verb::Report,
            &["calendar-multiget"],
            xml(&multistatus(&[object(
                &series,
                "s2",
                &ics(&event("ks", WEEKLY)),
            )])),
        );
    let got = drive(&mut entering(Some(entered())), &mut dav);
    assert!(got.done);
    assert_eq!(
        dav.reports("calendar-multiget").len(),
        1,
        "once, for the change"
    );
    assert_eq!(got.live().len(), 14);
}

#[test]
fn tasks_are_not_looked_up_by_days() {
    let mut s = spec(token(TOKEN0), Box::new(links(vec![])));
    s.want = Want::Tasks;
    s.window = None;
    s.entered = Some(entered());
    let mut dav = Dav::new().on(
        Verb::Report,
        &["sync-collection"],
        xml(&report(Some("T1"), &[])),
    );
    let got = drive(&mut Read::new(s).unwrap(), &mut dav);
    assert!(got.done);
    assert_eq!(dav.sent.len(), 1);
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The listing and the fetch: tokens, an expired token, a server without the report, pages, deletions, retries, bounds.

use super::*;
use crate::connect::conv::Class;
use crate::connect::Problem;
use crate::params::{K_CONN_BATCH, K_CONN_BODY_MAX, K_CONN_REPORT_MAX};

const BAD_TOKEN: &str = include_str!("../../../../text/tests/fixtures/radicale/sync_bad_token.xml");
const SABRE_ERROR: &str = include_str!("../../../../text/tests/fixtures/shapes/sabre_error.xml");
const INITIAL: &str = include_str!("../../../../text/tests/fixtures/radicale/sync_initial.xml");

fn plain(uid: &str, name: &str) -> String {
    ics(&event(
        uid,
        &format!("DTSTART;TZID=Europe/Berlin:20261125T090000\r\nDTEND;TZID=Europe/Berlin:20261125T100000\r\nSUMMARY:{name}"),
    ))
}

/// A cursor as (token, page, since): `ReadCursor` has no `Debug`, a token is not printed.
fn parts(cursor: &Option<ReadCursor>) -> (Option<&str>, Option<&str>, Option<i64>) {
    let c = cursor.as_ref().expect("a cursor");
    (c.token.as_deref(), c.page.as_deref(), c.since)
}

fn ids(got: &Got) -> Vec<&str> {
    got.live().iter().map(|i| i.link.id.as_str()).collect()
}

#[test]
fn a_report_from_the_stored_token_fetches_only_what_changed() {
    let (a, b, c) = (href("a"), href("b"), href("c"));
    let mut dav = Dav::new()
        .on(
            Verb::Report,
            &["sync-collection"],
            xml(&report(
                Some("T1"),
                &[row(&a, "a2"), row(&b, "b1"), row(&c, "c1")],
            )),
        )
        .on(
            Verb::Report,
            &["calendar-multiget"],
            xml(&multistatus(&[
                object(&a, "a2", &plain("ua", "A")),
                object(&c, "c1", &plain("uc", "C")),
            ])),
        );
    let mut r = read(
        token(TOKEN0),
        vec![(&a, "ua", "a1", None), (&b, "ub", "b1", None)],
    );
    let got = drive(&mut r, &mut dav);
    assert!(got.done && got.failed.is_empty(), "{:?}", got.failed);
    assert_eq!(ids(&got), ["ua", "uc"]);
    assert_eq!(got.item("ua").link.version, "\"a2\"");
    assert_eq!(got.item("ua").link.href.as_deref(), Some(a.as_str()));
    let sync = dav.reports("sync-collection");
    assert_eq!(sync.len(), 1);
    assert!(sync[0]
        .body
        .contains(&format!("<d:sync-token>{TOKEN0}</d:sync-token>")));
    assert!(sync[0].body.contains("<d:sync-level>1</d:sync-level>"));
    assert!(
        !sync[0].body.contains("limit") && !sync[0].body.contains("nresults"),
        "Nextcloud refuses a limit on an initial report and cuts a later one without a marker"
    );
    assert_eq!(sync[0].depth, "0");
    assert_eq!(sync[0].path, CAL);
    let multiget = dav.reports("calendar-multiget");
    assert_eq!(multiget.len(), 1);
    assert!(multiget[0].body.contains(&a) && multiget[0].body.contains(&c));
    assert!(
        !multiget[0].body.contains(&b),
        "an unchanged ETag is not fetched"
    );
    assert!(multiget[0].body.contains("<c:calendar-data/>"));
    assert_eq!(r.cursor().unwrap().token.as_deref(), Some("T1"));
    assert!(!r.full());
    assert!(
        got.listed.is_empty(),
        "only a full listing is kept on the card"
    );
}

#[test]
fn the_new_token_is_the_cursor_only_when_the_read_ended() {
    let a = href("a");
    let mut dav = Dav::new()
        .on(
            Verb::Report,
            &["sync-collection"],
            xml(&report(Some("T1"), &[row(&a, "a1")])),
        )
        .on(Verb::Report, &["calendar-multiget"], Reply::Plain(503));
    let mut r = read(token(TOKEN0), vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(!got.done);
    assert_eq!(got.failed.len(), P_CONN_TRIES as usize);
    assert!(got.items.is_empty());
    assert!(
        r.cursor().is_none(),
        "the report was read, the items were not"
    );
}

#[test]
fn a_read_with_nothing_changed_stores_the_token_and_asks_for_no_object() {
    let mut dav = Dav::new().on(
        Verb::Report,
        &["sync-collection"],
        xml(&report(Some("T9"), &[])),
    );
    let mut r = read(token(TOKEN0), vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(got.done && got.items.is_empty());
    assert_eq!(dav.sent.len(), 1);
    assert_eq!(r.cursor().unwrap().token.as_deref(), Some("T9"));
}

#[test]
fn a_first_read_lists_everything_and_keeps_the_lines_for_the_card() {
    let mut dav = Dav::new()
        .on(Verb::Report, &["sync-collection"], xml(INITIAL))
        .on(Verb::Report, &["calendar-multiget"], xml(&multistatus(&[])));
    let mut r = read(None, vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(got.done);
    assert!(r.full(), "a listing from nothing names every live object");
    let hrefs: Vec<&str> = got.listed.iter().map(|s| s.href.as_str()).collect();
    assert_eq!(
        hrefs,
        [
            "/user/calendar/seed-single_example.ics",
            "/user/calendar/seed-allday_example.ics",
            "/user/calendar/seed-series_example.ics",
            "/user/calendar/seed-dst_example.ics",
        ]
    );
    assert!(got.listed[0].etag.starts_with('"'));
    assert!(dav.reports("sync-collection")[0]
        .body
        .contains("<d:sync-token/>"));
    assert!(r
        .cursor()
        .unwrap()
        .token
        .unwrap()
        .starts_with("http://radicale.org/ns/sync/"));
}

#[test]
fn an_expired_token_starts_a_full_listing_and_nothing_doubles() {
    for (status, body) in [(403, BAD_TOKEN), (409, SABRE_ERROR)] {
        let (a, b) = (href("a"), href("b"));
        let mut dav = Dav::new()
            .then(
                Verb::Report,
                &["sync-collection"],
                vec![
                    Reply::Xml(status, body.to_owned()),
                    xml(&report(Some("T7"), &[row(&a, "a1"), row(&b, "b1")])),
                ],
            )
            .on(
                Verb::Report,
                &["calendar-multiget"],
                xml(&multistatus(&[object(&b, "b1", &plain("ub", "B"))])),
            );
        let mut r = read(token(TOKEN0), vec![(&a, "ua", "a1", None)]);
        let got = drive(&mut r, &mut dav);
        assert!(got.done, "{status}");
        let sync = dav.reports("sync-collection");
        assert_eq!(sync.len(), 2);
        assert!(sync[0].body.contains(TOKEN0));
        assert!(sync[1].body.contains("<d:sync-token/>"), "{status}");
        assert!(r.full());
        assert_eq!(
            ids(&got),
            ["ub"],
            "the linked object at its version is not read again"
        );
        assert_eq!(got.listed.len(), 2);
        assert_eq!(r.cursor().unwrap().token.as_deref(), Some("T7"));
    }
}

#[test]
fn an_expired_token_that_keeps_expiring_does_not_loop() {
    let mut dav = Dav::new().on(
        Verb::Report,
        &["sync-collection"],
        Reply::Xml(403, BAD_TOKEN.to_owned()),
    );
    let mut r = read(token(TOKEN0), vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(!got.done);
    assert!(dav.reports("sync-collection").len() <= 1 + P_CONN_TRIES as usize);
    assert!(r.cursor().is_none());
}

#[test]
fn a_forbidden_report_without_that_condition_is_a_permission_problem() {
    let mut dav = Dav::new().on(Verb::Report, &["sync-collection"], Reply::Plain(403));
    let mut r = read(token(TOKEN0), vec![]);
    let got = drive(&mut r, &mut dav);
    assert_eq!(got.failed, [Class::Problem(Problem::Permission)]);
}

fn listing_row(href: &str, tag: &str) -> String {
    row(href, tag)
}

fn plain_listing() -> String {
    let folder = format!(
        "<response><href>{CAL}</href><propstat><prop><resourcetype><collection/><C:calendar/></resourcetype></prop><status>HTTP/1.1 200 OK</status></propstat></response>"
    );
    let sub = format!(
        "<response><href>{CAL}sub/</href><propstat><prop><resourcetype><collection/></resourcetype></prop><status>HTTP/1.1 200 OK</status></propstat></response>"
    );
    multistatus(&[
        folder,
        sub,
        listing_row(&href("a"), "a1"),
        listing_row(&href("b"), "b2"),
    ])
}

#[test]
fn a_server_without_the_report_is_listed_by_propfind_and_remembered() {
    let (a, b) = (href("a"), href("b"));
    let mut dav = Dav::new()
        .on(
            Verb::Report,
            &["sync-collection"],
            Reply::Xml(
                403,
                "<D:error xmlns:D=\"DAV:\"><D:supported-report/></D:error>".to_owned(),
            ),
        )
        .on(Verb::Propfind, &["getetag"], xml(&plain_listing()))
        .on(
            Verb::Report,
            &["calendar-multiget"],
            xml(&multistatus(&[object(&b, "b2", &plain("ub", "B"))])),
        );
    let mut r = read(
        token(TOKEN0),
        vec![(&a, "ua", "a1", None), (&b, "ub", "b1", None)],
    );
    let got = drive(&mut r, &mut dav);
    assert!(got.done && got.failed.is_empty(), "{:?}", got.failed);
    assert_eq!(ids(&got), ["ub"], "only the changed ETag is fetched");
    let propfind: Vec<_> = dav
        .sent
        .iter()
        .filter(|s| s.verb == Verb::Propfind)
        .collect();
    assert_eq!(propfind.len(), 1);
    assert_eq!(propfind[0].depth, "1");
    assert!(r.full());
    assert_eq!(
        got.listed.len(),
        2,
        "the collection and the sub-collection are not objects"
    );
    let cursor = r.cursor().unwrap();
    assert_eq!(
        (cursor.token.clone(), cursor.since),
        (None, Some(super::super::LISTING_ONLY))
    );

    let mut again = Read::new(spec(Some(cursor), Box::new(links(vec![])))).unwrap();
    let mut dav = Dav::new()
        .on(Verb::Propfind, &["getetag"], xml(&plain_listing()))
        .on(Verb::Report, &["calendar-multiget"], xml(&multistatus(&[])));
    let got = drive(&mut again, &mut dav);
    assert!(got.done);
    assert!(
        dav.sent
            .iter()
            .all(|s| s.verb != Verb::Report || !s.body.contains("sync-collection")),
        "the next read does not try the report"
    );
}

#[test]
fn a_405_or_501_for_the_report_is_a_server_without_it_too() {
    for status in [405, 415, 501] {
        let mut dav = Dav::new()
            .on(Verb::Report, &["sync-collection"], Reply::Plain(status))
            .on(Verb::Propfind, &["getetag"], xml(&plain_listing()))
            .on(Verb::Report, &["calendar-multiget"], xml(&multistatus(&[])));
        let mut r = read(None, vec![]);
        let got = drive(&mut r, &mut dav);
        assert!(got.done, "{status}");
        assert_eq!(got.listed.len(), 2);
    }
}

#[test]
fn the_deleted_members_of_a_report_are_deletions_of_every_link_there() {
    let (a, s) = (href("a"), href("s"));
    let mut dav = Dav::new().on(
        Verb::Report,
        &["sync-collection"],
        xml(&report(
            Some("T2"),
            &[deleted(&a), deleted(&s), deleted(&href("never-seen"))],
        )),
    );
    let mut r = read(
        token(TOKEN0),
        vec![
            (&a, "ua", "a1", None),
            (&s, "us", "s1", Some("20261203T100000")),
            (&s, "us", "s1", Some("20261210T100000")),
        ],
    );
    let got = drive(&mut r, &mut dav);
    assert!(got.done);
    assert!(got.live().is_empty());
    let gone: Vec<_> = got
        .gone()
        .iter()
        .map(|i| (i.link.id.clone(), i.link.occ.clone(), i.link.href.clone()))
        .collect();
    assert_eq!(gone.len(), 3);
    assert!(gone.contains(&("ua".into(), None, Some(a.clone()))));
    assert!(gone.contains(&("us".into(), Some("20261203T100000".into()), Some(s.clone()))));
    assert!(gone.contains(&("us".into(), Some("20261210T100000".into()), Some(s))));
    assert_eq!(dav.sent.len(), 1, "a deletion needs no fetch");
}

#[test]
fn a_member_the_multiget_answers_404_is_deleted_too() {
    let a = href("a");
    let mut dav = Dav::new()
        .on(
            Verb::Report,
            &["sync-collection"],
            xml(&report(Some("T3"), &[row(&a, "a2")])),
        )
        .on(
            Verb::Report,
            &["calendar-multiget"],
            xml(&multistatus(&[deleted(&a)])),
        );
    let mut r = read(token(TOKEN0), vec![(&a, "ua", "a1", None)]);
    let got = drive(&mut r, &mut dav);
    assert_eq!(got.gone().len(), 1);
    assert_eq!(got.gone()[0].link.id, "ua");
}

#[test]
fn a_report_cut_at_its_limit_goes_on_with_the_token_it_gave() {
    let (a, b, c) = (href("a"), href("b"), href("c"));
    let mut dav = Dav::new()
        .then(
            Verb::Report,
            &["sync-collection"],
            vec![
                xml(&cut_report("P1", &[row(&a, "a1"), row(&b, "b1")])),
                xml(&report(Some("T9"), &[row(&c, "c1")])),
            ],
        )
        .on(
            Verb::Report,
            &["calendar-multiget"],
            xml(&multistatus(&[
                object(&a, "a1", &plain("ua", "A")),
                object(&b, "b1", &plain("ub", "B")),
                object(&c, "c1", &plain("uc", "C")),
            ])),
        );
    let mut r = read(None, vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(got.done);
    let sync = dav.reports("sync-collection");
    assert_eq!(sync.len(), 2);
    assert!(sync[1].body.contains("<d:sync-token>P1</d:sync-token>"));
    assert!(r.full(), "pages of a listing from nothing are one listing");
    assert_eq!(got.listed.len(), 3);
    assert_eq!(r.cursor().unwrap().token.as_deref(), Some("T9"));
    // the first page's items were handed on before the second page was asked for
    let order: Vec<&str> = dav
        .sent
        .iter()
        .map(|s| {
            if s.body.contains("sync-collection") {
                "S"
            } else {
                "M"
            }
        })
        .collect();
    assert_eq!(order, ["S", "M", "S", "M"]);
    assert_eq!(got.resumes.len(), 2);
    assert!(
        got.resumes[0].is_none(),
        "the first page starts from nothing"
    );
    assert_eq!(parts(&got.resumes[1]), (None, Some("P1"), None));
}

#[test]
fn a_cut_read_goes_on_from_its_page_and_is_no_longer_a_full_listing() {
    let c = href("c");
    let mut dav = Dav::new()
        .on(
            Verb::Report,
            &["sync-collection"],
            xml(&report(Some("T9"), &[row(&c, "c1")])),
        )
        .on(
            Verb::Report,
            &["calendar-multiget"],
            xml(&multistatus(&[object(&c, "c1", &plain("uc", "C"))])),
        );
    let cursor = ReadCursor {
        token: None,
        page: Some("P1".into()),
        since: None,
    };
    let mut r = read(Some(cursor), vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(got.done);
    assert!(dav.reports("sync-collection")[0]
        .body
        .contains("<d:sync-token>P1</d:sync-token>"));
    assert!(
        !r.full(),
        "the pages before were listed by an earlier session: no delete is concluded from this part"
    );
    assert_eq!(r.cursor().unwrap().token.as_deref(), Some("T9"));
    assert_eq!(r.cursor().unwrap().page, None);
}

#[test]
fn a_read_that_began_with_a_token_resumes_from_its_page_and_keeps_the_token() {
    let (a, b) = (href("a"), href("b"));
    let mut dav = Dav::new()
        .then(
            Verb::Report,
            &["sync-collection"],
            vec![
                xml(&cut_report("P1", &[row(&a, "a1")])),
                xml(&report(Some("T9"), &[row(&b, "b1")])),
            ],
        )
        .on(
            Verb::Report,
            &["calendar-multiget"],
            xml(&multistatus(&[
                object(&a, "a1", &plain("ua", "A")),
                object(&b, "b1", &plain("ub", "B")),
            ])),
        );
    let mut r = read(token(TOKEN0), vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(!r.full());
    assert_eq!(parts(&got.resumes[1]), (Some(TOKEN0), Some("P1"), None));
}

#[test]
fn a_request_that_breaks_is_asked_again_and_no_item_comes_twice() {
    let (a, b) = (href("a"), href("b"));
    let good = xml(&multistatus(&[
        object(&a, "a1", &plain("ua", "A")),
        object(&b, "b1", &plain("ub", "B")),
    ]));
    let Reply::Xml(_, text) = good.clone() else {
        unreachable!()
    };
    let mut dav = Dav::new()
        .on(
            Verb::Report,
            &["sync-collection"],
            xml(&report(Some("T1"), &[row(&a, "a1"), row(&b, "b1")])),
        )
        .then(
            Verb::Report,
            &["calendar-multiget"],
            vec![Reply::Broken(text.clone(), text.len() * 3 / 5), good],
        );
    let mut r = read(token(TOKEN0), vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(got.done);
    assert_eq!(got.failed.len(), 1);
    assert!(matches!(got.failed[0], Class::TryAgain { .. }));
    assert_eq!(ids(&got), ["ua", "ub"]);
    assert_eq!(dav.reports("calendar-multiget").len(), 2);
}

#[test]
fn the_objects_of_a_page_go_in_groups_of_a_batch() {
    let names: Vec<String> = (0..K_CONN_BATCH + 5).map(|n| format!("o{n:02}")).collect();
    let rows: Vec<String> = names.iter().map(|n| row(&href(n), "e1")).collect();
    let datas: Vec<String> = names
        .iter()
        .map(|n| object(&href(n), "e1", &plain(n, n)))
        .collect();
    let mut dav = Dav::new()
        .on(
            Verb::Report,
            &["sync-collection"],
            xml(&report(Some("T1"), &rows)),
        )
        .on(
            Verb::Report,
            &["calendar-multiget"],
            xml(&multistatus(&datas)),
        );
    let mut r = read(token(TOKEN0), vec![]);
    let got = drive(&mut r, &mut dav);
    assert_eq!(dav.reports("calendar-multiget").len(), 2);
    let asked = |n: usize| {
        dav.reports("calendar-multiget")[n]
            .body
            .matches("<d:href>")
            .count()
    };
    assert_eq!((asked(0), asked(1)), (K_CONN_BATCH, 5));
    assert!(got.batches.iter().all(|n| *n <= K_CONN_BATCH));
}

#[test]
fn an_object_over_its_bound_is_refused_and_the_others_carry_on() {
    let (big, small) = (href("big"), href("small"));
    let huge = ics(&event(
        "ubig",
        &format!(
            "DTSTART:20261125T090000Z\r\nDESCRIPTION:{}",
            "x".repeat(70_000)
        ),
    ));
    let both = xml(&multistatus(&[
        object(&big, "b1", &huge),
        object(&small, "s1", &plain("usmall", "S")),
    ]));
    let only_big = xml(&multistatus(&[object(&big, "b1", &huge)]));
    let only_small = xml(&multistatus(&[object(&small, "s1", &plain("usmall", "S"))]));
    let mut dav = Dav::new()
        .on(
            Verb::Report,
            &["sync-collection"],
            xml(&report(Some("T1"), &[row(&big, "b1"), row(&small, "s1")])),
        )
        .on(
            Verb::Report,
            &[&format!(">{big}<"), &format!(">{small}<")],
            both,
        )
        .on(Verb::Report, &[&format!(">{big}<")], only_big)
        .on(Verb::Report, &[&format!(">{small}<")], only_small);
    let mut r = read(token(TOKEN0), vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(got.done, "{:?}", got.failed);
    assert_eq!(got.refused, [(big.clone(), Reason::TooLong)]);
    assert_eq!(ids(&got), ["usmall"]);
    assert_eq!(dav.reports("calendar-multiget").len(), 3);
    assert_eq!(r.cursor().unwrap().token.as_deref(), Some("T1"));
}

#[test]
fn an_object_that_does_not_read_is_refused_and_the_others_carry_on() {
    let (bad, good) = (href("bad"), href("good"));
    let mut dav = Dav::new()
        .on(
            Verb::Report,
            &["sync-collection"],
            xml(&report(Some("T1"), &[row(&bad, "b1"), row(&good, "g1")])),
        )
        .on(
            Verb::Report,
            &["calendar-multiget"],
            xml(&multistatus(&[
                object(
                    &bad,
                    "b1",
                    "BEGIN:VCALENDAR\r\nthis is not a content line\r\nEND:VCALENDAR\r\n",
                ),
                object(&good, "g1", &plain("ug", "G")),
            ])),
        );
    let mut r = read(token(TOKEN0), vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(got.done);
    assert_eq!(got.refused, [(bad, Reason::Malformed)]);
    assert_eq!(ids(&got), ["ug"]);
}

#[test]
fn what_is_not_a_member_of_the_collection_is_left_alone() {
    let a = href("a");
    let rows = [
        row("/user/other/x.ics", "x1"),
        row("//evil.example.test/user/calendar/y.ics", "y1"),
        row("https://elsewhere.example.test/user/calendar/z.ics", "z1"),
        row(&format!("https://{SITE}/user/calendar/a.ics"), "a1"),
        row(CAL, "c0"),
    ];
    let mut dav = Dav::new()
        .on(
            Verb::Report,
            &["sync-collection"],
            xml(&report(Some("T1"), &rows)),
        )
        .on(
            Verb::Report,
            &["calendar-multiget"],
            xml(&multistatus(&[object(&a, "a1", &plain("ua", "A"))])),
        );
    let mut r = read(token(TOKEN0), vec![]);
    let got = drive(&mut r, &mut dav);
    assert_eq!(ids(&got), ["ua"]);
    let multiget = &dav.reports("calendar-multiget")[0].body;
    assert_eq!(multiget.matches("<d:href>").count(), 1);
    assert!(multiget.contains(&format!("<d:href>{a}</d:href>")));
    assert_eq!(
        got.item("ua").link.href.as_deref(),
        Some(a.as_str()),
        "stored as a path"
    );
}

#[test]
fn hrefs_are_compared_decoded() {
    let encoded = format!("{CAL}caf%C3%A9%20x.ics");
    let mut dav = Dav::new().on(
        Verb::Report,
        &["sync-collection"],
        xml(&report(
            Some("T1"),
            &[row(&format!("{CAL}caf%c3%a9%20x.ics"), "e1")],
        )),
    );
    let mut r = read(token(TOKEN0), vec![(&encoded, "ux", "\"e1\"", None)]);
    let got = drive(&mut r, &mut dav);
    assert!(got.done);
    assert_eq!(
        dav.sent.len(),
        1,
        "same address, same ETag: nothing to fetch"
    );
}

#[test]
fn an_address_too_long_to_link_is_refused_and_not_fetched() {
    let long = format!("{CAL}{}.ics", "a".repeat(600));
    let mut dav = Dav::new().on(
        Verb::Report,
        &["sync-collection"],
        xml(&report(Some("T1"), &[row(&long, "e1")])),
    );
    let mut r = read(token(TOKEN0), vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(got.done);
    assert_eq!(got.refused.len(), 1);
    assert!(long.starts_with(&got.refused[0].0) && got.refused[0].1 == Reason::TooLong);
    assert_eq!(got.refused[0].0.len(), crate::connect::ID_MAX);
    assert_eq!(dav.sent.len(), 1);
}

#[test]
fn the_causes_of_a_failed_request_are_the_tables() {
    for (reply, class) in [
        (Reply::Plain(401), Class::Problem(Problem::Password)),
        (Reply::Plain(404), Class::Problem(Problem::Gone)),
        (Reply::Plain(302), Class::Problem(Problem::Server)),
    ] {
        let mut dav = Dav::new().on(Verb::Report, &["sync-collection"], reply);
        let got = drive(&mut read(token(TOKEN0), vec![]), &mut dav);
        assert_eq!(got.failed, [class]);
    }
    let mut dav = Dav::new().on(
        Verb::Report,
        &["sync-collection"],
        Reply::Net(NetKind::CertVerify),
    );
    let got = drive(&mut read(token(TOKEN0), vec![]), &mut dav);
    assert_eq!(got.failed, [Class::Problem(Problem::Certificate)]);
}

#[test]
fn an_answer_that_is_not_a_multistatus_is_a_problem_of_the_server() {
    let mut dav = Dav::new().on(
        Verb::Report,
        &["sync-collection"],
        xml("<html><body>captive portal</body></html>"),
    );
    let got = drive(&mut read(token(TOKEN0), vec![]), &mut dav);
    assert_eq!(got.failed, [Class::Problem(Problem::Server)]);
}

fn rows_of(count: usize) -> (Vec<String>, Vec<(String, String)>) {
    let hrefs: Vec<String> = (0..count)
        .map(|n| href(&format!("object-{n:06}")))
        .collect();
    let rows = hrefs.iter().map(|h| row(h, "e1")).collect();
    let known = hrefs
        .iter()
        .enumerate()
        .map(|(n, h)| (h.clone(), format!("uid-{n}")))
        .collect();
    (rows, known)
}

#[test]
fn a_report_over_the_body_limit_is_read_whole_and_one_over_the_report_limit_fails() {
    let (rows, known) = rows_of(3_000);
    let whole = report(Some("T9"), &rows);
    assert!(whole.len() > K_CONN_BODY_MAX && whole.len() < K_CONN_REPORT_MAX);
    let mut dav = Dav::new().on(Verb::Report, &["sync-collection"], xml(&whole));
    let held = known
        .iter()
        .map(|(h, id)| (h.as_str(), id.as_str(), "e1", None));
    let mut r = read(token(TOKEN0), held.collect());
    let got = drive(&mut r, &mut dav);
    assert!(got.done && got.failed.is_empty(), "{:?}", got.failed);
    assert!(got.items.is_empty(), "every link is at its version");
    assert_eq!(r.cursor().unwrap().token.as_deref(), Some("T9"));

    let (rows, _) = rows_of(K_CONN_REPORT_MAX / 150);
    let huge = report(Some("T9"), &rows);
    assert!(huge.len() > K_CONN_REPORT_MAX, "{}", huge.len());
    let mut dav = Dav::new().on(Verb::Report, &["sync-collection"], xml(&huge));
    let mut r = read(token(TOKEN0), vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(!got.done);
    assert_eq!(got.failed, [Class::Problem(Problem::Server)]);
    assert!(r.cursor().is_none(), "a cut report moves no token");
}

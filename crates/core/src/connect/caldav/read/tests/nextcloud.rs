// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The read against Nextcloud's recorded answers (Nextcloud 33, `tests/fixtures/caldav/nextcloud/`): a report without a limit, the
//! token after a change, a deletion, a token from the future, a garbage token, an object that is not in a multiget answer, the
//! hrefs as Nextcloud writes them.

use super::*;
use crate::connect::conv::Class;
use crate::connect::Problem;

macro_rules! recorded {
    ($name:literal) => {
        include_str!(concat!("../../../tests/fixtures/caldav/nextcloud/", $name))
    };
}

const SYNC_INITIAL: &str = recorded!("55-sync_initial_nolimit.body.xml");
const SYNC_CHANGES: &str = recorded!("63-sync_changes.body.xml");
const SYNC_FUTURE: &str = recorded!("67-sync_bad_token.body.xml");
const SYNC_GARBAGE: &str = recorded!("68-sync_garbage_token.body.xml");
const SYNC_REFUSED: &str = recorded!("54-sync_initial.body.xml");
const MULTIGET_SOME: &str = recorded!("72-multiget_some.body.xml");
const MULTIGET_ALL: &str = recorded!("73-multiget_all.body.xml");

const NC_CAL: &str = "/remote.php/dav/calendars/user/nota-t038-cal/";
const T5: &str = "http://sabre.io/ns/sync/5";
const T6: &str = "http://sabre.io/ns/sync/6";

fn nc_read(cursor: Option<ReadCursor>, known: Vec<(&str, &str, &str, Option<&str>)>) -> Read {
    let mut spec = spec(cursor, Box::new(links(known)));
    spec.collection = NC_CAL.to_owned();
    Read::new(spec).unwrap()
}

fn nc(name: &str) -> String {
    format!("{NC_CAL}{name}")
}

fn live_ids(got: &Got) -> Vec<String> {
    let mut ids: Vec<String> = got.live().iter().map(|i| i.link.id.clone()).collect();
    ids.sort();
    ids
}

#[test]
fn the_first_report_has_no_limit_and_its_rows_are_the_listing() {
    let mut dav = Dav::new()
        .on(Verb::Report, &["sync-collection"], xml(SYNC_INITIAL))
        .on(Verb::Report, &["calendar-multiget"], xml(MULTIGET_ALL));
    let mut r = nc_read(None, vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(got.done, "{:?}", got.failed);
    let sync = dav.reports("sync-collection");
    assert_eq!(sync.len(), 1);
    assert!(sync[0].body.contains("<d:sync-token/>"));
    assert!(
        !sync[0].body.contains("limit") && !sync[0].body.contains("nresults"),
        "a limit on an initial report is a 507 on Nextcloud"
    );
    assert_eq!(
        (sync[0].depth.as_str(), sync[0].path.as_str()),
        ("0", NC_CAL)
    );
    assert!(r.full());
    assert_eq!(got.listed.len(), 8, "the eight objects of the report");
    assert!(
        got.listed.iter().any(|s| s.href == nc("caf%c3%a9%20x.ics")),
        "an href as the server writes it, lower-case escapes"
    );
    assert_eq!(r.cursor().unwrap().token.as_deref(), Some(T5));
}

#[test]
fn a_report_after_a_change_has_the_new_and_the_changed_object_and_the_deleted_one() {
    let (timed, utc, late) = (nc("timed.ics"), nc("utc.ics"), nc("late.ics"));
    let mut dav = Dav::new()
        .on(Verb::Report, &["sync-collection"], xml(SYNC_CHANGES))
        .on(Verb::Report, &["calendar-multiget"], xml(MULTIGET_ALL));
    let mut r = nc_read(
        token(T5),
        vec![
            (
                &timed,
                "t038-timed@nota.test",
                "\"6ad09fae52f0df76ba9ddfd727b744e4\"",
                None,
            ),
            (
                &utc,
                "t038-utc@nota.test",
                "\"b16366038fe27719ba001b7c74af565b\"",
                None,
            ),
        ],
    );
    let got = drive(&mut r, &mut dav);
    assert!(got.done && got.failed.is_empty(), "{:?}", got.failed);
    let sync = dav.reports("sync-collection");
    assert!(sync[0]
        .body
        .contains(&format!("<d:sync-token>{T5}</d:sync-token>")));
    assert!(!sync[0].body.contains("limit"));
    let multiget = dav.reports("calendar-multiget");
    assert_eq!(multiget.len(), 1);
    assert!(multiget[0].body.contains(&late) && multiget[0].body.contains(&timed));
    assert!(
        !multiget[0].body.contains(&utc),
        "a deleted object is not fetched"
    );
    let live = live_ids(&got);
    assert!(
        live.contains(&"t038-late@nota.test".to_owned())
            && live.contains(&"t038-timed@nota.test".to_owned()),
        "{live:?}"
    );
    let gone: Vec<&str> = got.gone().iter().map(|i| i.link.id.as_str()).collect();
    assert_eq!(gone, ["t038-utc@nota.test"]);
    assert_eq!(r.cursor().unwrap().token.as_deref(), Some(T6));
    assert!(!r.full());
}

#[test]
fn a_token_from_the_future_gets_an_empty_report_and_the_server_s_own_token() {
    let mut dav = Dav::new().on(Verb::Report, &["sync-collection"], xml(SYNC_FUTURE));
    let mut r = nc_read(token("http://sabre.io/ns/sync/987654321"), vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(got.done && got.items.is_empty());
    assert_eq!(dav.sent.len(), 1);
    assert_eq!(r.cursor().unwrap().token.as_deref(), Some(T6));
}

#[test]
fn a_garbage_token_is_a_403_that_names_valid_sync_token_and_starts_again() {
    let (a, b) = (nc("a.ics"), nc("b.ics"));
    let rows = [row(&a, "a1"), row(&b, "b1")];
    let mut dav = Dav::new()
        .then(
            Verb::Report,
            &["sync-collection"],
            vec![
                Reply::Xml(403, SYNC_GARBAGE.to_owned()),
                xml(&report(Some(T6), &rows)),
            ],
        )
        .on(Verb::Report, &["calendar-multiget"], xml(&multistatus(&[])));
    let mut r = nc_read(token("bogus"), vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(got.done, "{:?}", got.failed);
    let sync = dav.reports("sync-collection");
    assert_eq!(sync.len(), 2);
    assert!(sync[1].body.contains("<d:sync-token/>"));
    assert!(r.full());
}

#[test]
fn the_507_for_a_limit_on_a_first_report_is_a_server_problem_not_a_cut_report() {
    let mut dav = Dav::new().on(
        Verb::Report,
        &["sync-collection"],
        Reply::Xml(507, SYNC_REFUSED.to_owned()),
    );
    let mut r = nc_read(None, vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(!got.done);
    assert!(got.items.is_empty());
    assert!(r.cursor().is_none());
    assert!(
        got.failed
            .iter()
            .all(|c| matches!(c, Class::Problem(Problem::Server) | Class::TryAgain { .. })),
        "{:?}",
        got.failed
    );
}

#[test]
fn an_object_missing_from_a_multiget_answer_is_not_refused_as_too_long() {
    let (timed, cafe, nothing) = (nc("timed.ics"), nc("caf%c3%a9%20x.ics"), nc("nothing.ics"));
    let rows = [row(&timed, "t1"), row(&cafe, "c1"), row(&nothing, "n1")];
    let mut dav = Dav::new()
        .on(
            Verb::Report,
            &["sync-collection"],
            xml(&report(Some(T6), &rows)),
        )
        .on(Verb::Report, &["calendar-multiget"], xml(MULTIGET_SOME));
    let mut r = nc_read(token(T5), vec![]);
    let got = drive(&mut r, &mut dav);
    assert!(got.done, "{:?}", got.failed);
    assert_eq!(
        live_ids(&got),
        ["t038-a&b<c>@nota.test", "t038-timed@nota.test"]
    );
    assert!(
        got.refused.is_empty(),
        "Nextcloud leaves a missing object out of the answer: {:?}",
        got.refused
    );
    assert_eq!(r.cursor().unwrap().token.as_deref(), Some(T6));
}

#[test]
fn the_objects_of_the_recorded_calendar_map_or_are_refused_for_a_stated_reason() {
    let mut dav = Dav::new()
        .on(Verb::Report, &["sync-collection"], xml(SYNC_INITIAL))
        .on(Verb::Report, &["calendar-multiget"], xml(MULTIGET_ALL));
    let mut r = nc_read(None, vec![]);
    let got = drive(&mut r, &mut dav);
    let live = live_ids(&got);
    for uid in [
        "t038-allday@nota.test",
        "t038-alarm@nota.test",
        "t038-series@nota.test",
        "t038-timed@nota.test",
        "t038-a&b<c>@nota.test",
    ] {
        assert!(live.iter().any(|id| id == uid), "{uid} in {live:?}");
    }
    let refused: Vec<String> = got
        .refused
        .iter()
        .map(|(id, reason)| format!("{id}: {reason:?}"))
        .collect();
    assert!(
        refused.iter().all(|r| !r.contains("TooLong")),
        "{refused:?}"
    );
}

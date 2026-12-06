// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The CalDAV read against `FakeDav`, the server that moves: tokens that advance and expire, objects that change and go, a server
//! without `sync-collection`. The links the device would hold are made from what the earlier read delivered.

use nota_core::connect::caldav::{Read, ReadSpec, Versions, Want};
use nota_core::connect::conv::{
    exchange, Class, Conversation, Host, Hosts, RemoteItem, Step, Transport,
};
use nota_core::connect::{ConnSettings, Epoch, Kind, ReadCursor, Window};
use nota_core::date::CivilDate;
use nota_core::tzdb;
use nota_sim::connect::{sample_event, Comp, FakeDav, Tokens};

const COLLECTION: &str = "calendar";

fn host() -> Host {
    Host::new("dav.example", 443).unwrap()
}

fn dav() -> FakeDav {
    let mut dav = FakeDav::radicale(host());
    dav.add_calendar(COLLECTION, "Calendar", &[Comp::Event]);
    dav
}

fn hosts() -> Hosts {
    let mut settings = ConnSettings::new(Kind::CalDav, Epoch::new(7).unwrap());
    settings.url = "https://dav.example".to_owned();
    Hosts::of(&settings, None).unwrap()
}

fn window() -> Window {
    Window::around(CivilDate::new(2026, 11, 19).unwrap()).unwrap()
}

struct Done {
    items: Vec<RemoteItem>,
    cursor: Option<ReadCursor>,
    full: bool,
    listed: Vec<String>,
    failed: Vec<Class>,
}

impl Done {
    fn live(&self, id: &str) -> usize {
        self.items
            .iter()
            .filter(|i| !i.deleted && i.link.id == id)
            .count()
    }

    fn gone(&self) -> Vec<&str> {
        self.items
            .iter()
            .filter(|i| i.deleted)
            .map(|i| i.link.id.as_str())
            .collect()
    }

    fn token(&self) -> Option<&str> {
        self.cursor.as_ref().and_then(|c| c.token.as_deref())
    }
}

/// The links the device would hold after the items of earlier reads.
fn links(earlier: &[&Done]) -> Versions {
    let mut held: Vec<(String, nota_core::connect::caldav::KnownLink)> = Vec::new();
    for done in earlier {
        for item in &done.items {
            let href = item.link.href.clone().unwrap();
            held.retain(|(h, l)| {
                !(*h == href && Some(&l.id) == Some(&item.link.id) && l.occ == item.link.occ)
            });
            if !item.deleted {
                held.push((
                    href,
                    nota_core::connect::caldav::KnownLink {
                        id: item.link.id.clone(),
                        version: item.link.version.clone(),
                        occ: item.link.occ.clone(),
                    },
                ));
            }
        }
    }
    Versions::new(held)
}

fn run(dav: &mut FakeDav, cursor: Option<ReadCursor>, known: Versions) -> Done {
    let spec = ReadSpec {
        host: host(),
        collection: dav.coll_path(COLLECTION),
        want: Want::Events,
        cursor,
        epoch: Epoch::new(7).unwrap(),
        zone: tzdb::lookup("Europe/Berlin").unwrap(),
        window: Some(window()),
        entered: None,
        known: Box::new(known),
    };
    let mut read = Read::new(spec).unwrap();
    let hosts = hosts();
    let mut done = Done {
        items: Vec::new(),
        cursor: None,
        full: false,
        listed: Vec::new(),
        failed: Vec::new(),
    };
    let mut tries = 0;
    loop {
        let step = read.step();
        done.listed
            .extend(read.take_listed().into_iter().map(|s| s.href));
        match step {
            Step::Send(request) => exchange(&mut read, &hosts, dav as &mut dyn Transport, &request),
            Step::Items(batch) => done.items.extend(batch.iter().map(|i| i.unwrap())),
            Step::Refused(r) => panic!("refused {:?}", r.reason),
            Step::Failed(class @ Class::TryAgain { .. }) => {
                done.failed.push(class);
                tries += 1;
                assert!(tries < 4);
            }
            Step::Failed(class) => {
                done.failed.push(class);
                break;
            }
            Step::Done => break,
            Step::Pushed(_) => unreachable!(),
        }
    }
    done.cursor = read.cursor();
    done.full = read.full();
    done
}

fn weekly(uid: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//EN\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20261101T120000Z\r\nDTSTART:20261001T090000Z\r\nDTEND:20261001T100000Z\r\nRRULE:FREQ=WEEKLY;BYDAY=TH\r\nSUMMARY:Weekly\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

fn seed(dav: &mut FakeDav) {
    dav.put(
        COLLECTION,
        "a.ics",
        &sample_event("ua", "A", "20261125T080000Z"),
    );
    dav.put(
        COLLECTION,
        "b.ics",
        &sample_event("ub", "B", "20261126T080000Z"),
    );
    dav.put(COLLECTION, "w.ics", &weekly("uw"));
}

#[test]
fn a_first_read_brings_every_object_and_the_occurrences_of_the_series() {
    let mut dav = dav();
    seed(&mut dav);
    let first = run(&mut dav, None, links(&[]));
    assert!(first.failed.is_empty(), "{:?}", first.failed);
    assert!(first.full);
    assert_eq!(
        (first.live("ua"), first.live("ub"), first.live("uw")),
        (1, 1, 14)
    );
    assert_eq!(first.listed.len(), 3);
    assert_eq!(first.token(), dav.token(COLLECTION).as_deref());
}

#[test]
fn the_next_read_fetches_only_what_changed_and_follows_the_deletes() {
    let mut dav = dav();
    seed(&mut dav);
    let first = run(&mut dav, None, links(&[]));
    dav.put(
        COLLECTION,
        "a.ics",
        &sample_event("ua", "A changed", "20261125T090000Z"),
    );
    dav.remove(COLLECTION, "b.ics");
    dav.put(
        COLLECTION,
        "c.ics",
        &sample_event("uc", "C", "20261127T080000Z"),
    );
    dav.forget_requests();
    let second = run(&mut dav, first.cursor.clone(), links(&[&first]));
    assert!(second.failed.is_empty());
    assert!(!second.full);
    assert_eq!(
        (second.live("ua"), second.live("uc"), second.live("uw")),
        (1, 1, 0)
    );
    assert_eq!(second.gone(), ["ub"]);
    assert_eq!(dav.requests().len(), 2, "one report, one multiget");
    assert_eq!(second.token(), dav.token(COLLECTION).as_deref());
    // nothing changed: one request, no object
    dav.forget_requests();
    let third = run(&mut dav, second.cursor.clone(), links(&[&first, &second]));
    assert!(third.items.is_empty());
    assert_eq!(dav.requests().len(), 1);
}

#[test]
fn a_series_changed_on_the_server_brings_the_occurrences_that_differ() {
    let mut dav = dav();
    seed(&mut dav);
    let first = run(&mut dav, None, links(&[]));
    let skipped = weekly("uw").replace(
        "RRULE:FREQ=WEEKLY;BYDAY=TH",
        "RRULE:FREQ=WEEKLY;BYDAY=TH\r\nEXDATE:20261126T090000Z",
    );
    dav.put(COLLECTION, "w.ics", &skipped);
    let second = run(&mut dav, first.cursor.clone(), links(&[&first]));
    assert_eq!(second.live("uw"), 13);
    assert_eq!(
        second.gone(),
        ["uw"],
        "the occurrence of the 26th is deleted"
    );
    assert_eq!(
        second
            .items
            .iter()
            .find(|i| i.deleted)
            .unwrap()
            .link
            .occ
            .as_deref(),
        Some("20261126T090000Z")
    );
}

#[test]
fn an_expired_token_lists_everything_again_and_nothing_doubles() {
    for status in [403, 409] {
        let mut dav = dav();
        dav.set_expiry_status(status);
        seed(&mut dav);
        let first = run(&mut dav, None, links(&[]));
        dav.put(
            COLLECTION,
            "c.ics",
            &sample_event("uc", "C", "20261127T080000Z"),
        );
        dav.expire_tokens(COLLECTION);
        dav.forget_requests();
        let second = run(&mut dav, first.cursor.clone(), links(&[&first]));
        assert!(second.failed.is_empty(), "{status}");
        assert!(second.full, "{status}");
        assert_eq!(second.live("uc"), 1);
        assert_eq!(
            (second.live("ua"), second.live("ub"), second.live("uw")),
            (0, 0, 0),
            "{status}"
        );
        assert_eq!(second.listed.len(), 4);
        assert_eq!(second.token(), dav.token(COLLECTION).as_deref());
    }
}

#[test]
fn the_token_may_come_last_as_sabre_writes_it() {
    let mut dav = dav();
    dav.set_token_first(false);
    seed(&mut dav);
    let first = run(&mut dav, None, links(&[]));
    assert_eq!(first.token(), dav.token(COLLECTION).as_deref());
    assert!(first.token().is_some());
}

#[test]
fn a_server_without_the_report_is_listed_each_time() {
    let mut dav = dav();
    dav.set_tokens(Tokens::Off);
    seed(&mut dav);
    let first = run(&mut dav, None, links(&[]));
    assert!(first.failed.is_empty(), "{:?}", first.failed);
    assert!(first.full);
    assert_eq!((first.live("ua"), first.live("uw")), (1, 14));
    assert_eq!(first.token(), None);
    let cursor = first.cursor.clone().expect("the mark of such a server");
    assert!(cursor.since.is_some());

    dav.put(
        COLLECTION,
        "a.ics",
        &sample_event("ua", "A changed", "20261125T090000Z"),
    );
    dav.remove(COLLECTION, "b.ics");
    dav.forget_requests();
    let second = run(&mut dav, Some(cursor), links(&[&first]));
    assert!(second.full);
    assert_eq!(second.live("ua"), 1);
    assert_eq!(second.live("uw"), 0, "the series did not change");
    assert_eq!(
        second.listed.len(),
        2,
        "the removed object is missing from the listing"
    );
    assert!(
        dav.requests()
            .iter()
            .all(|r| !r.body_text().contains("sync-collection")),
        "a server known to lack the report is not asked for it"
    );
}

#[test]
fn a_nextcloud_calendar_is_read_whole_and_then_by_token_without_losing_a_change() {
    let mut dav = FakeDav::sabre(host());
    dav.add_calendar(COLLECTION, "Calendar", &[Comp::Event]);
    seed(&mut dav);
    let first = run(&mut dav, None, links(&[]));
    assert!(first.failed.is_empty(), "{:?}", first.failed);
    assert!(first.full);
    assert_eq!(
        (first.live("ua"), first.live("ub"), first.live("uw")),
        (1, 1, 14)
    );
    assert_eq!(first.token(), dav.token(COLLECTION).as_deref());

    for n in 0..120 {
        dav.put(
            COLLECTION,
            &format!("n{n}.ics"),
            &sample_event(&format!("un{n}"), "N", "20261127T080000Z"),
        );
    }
    dav.remove(COLLECTION, "b.ics");
    let cursor = first.cursor.clone();
    let second = run(&mut dav, cursor, links(&[&first]));
    assert!(second.failed.is_empty(), "{:?}", second.failed);
    assert_eq!(
        (0..120)
            .filter(|n| second.live(&format!("un{n}")) == 1)
            .count(),
        120,
        "more changes than a page of 100: a limit would have cut them silently"
    );
    assert_eq!(second.gone(), ["ub"]);
    assert_eq!(second.token(), dav.token(COLLECTION).as_deref());
}

#[test]
fn a_first_report_over_the_body_limit_is_read_whole_and_every_object_is_fetched() {
    let mut dav = FakeDav::sabre(host());
    dav.add_calendar(COLLECTION, "Calendar", &[Comp::Event]);
    for n in 0..1_500 {
        dav.put(
            COLLECTION,
            &format!("object-{n:05}.ics"),
            &sample_event(&format!("u{n}"), "E", "20261127T080000Z"),
        );
    }
    let first = run(&mut dav, None, links(&[]));
    assert!(first.failed.is_empty(), "{:?}", first.failed);
    assert!(first.full);
    assert_eq!(first.listed.len(), 1_500);
    assert_eq!(
        (0..1_500)
            .filter(|n| first.live(&format!("u{n}")) == 1)
            .count(),
        1_500
    );
    let reports: Vec<_> = dav
        .requests()
        .iter()
        .filter(|s| s.body_text().contains("sync-collection"))
        .collect();
    assert_eq!(reports.len(), 1, "one report, not pages of a limit");
    assert!(
        reports[0].delivered > nota_core::params::K_CONN_BODY_MAX,
        "{} B",
        reports[0].delivered
    );
    assert_eq!(first.token(), dav.token(COLLECTION).as_deref());
}

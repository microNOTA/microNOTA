// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `multistatus` scanner: Radicale's recorded answers, the RFC examples, hostile and cut input, every limit
//! at and one past its edge, and the property that any way to cut the input gives the same events.

use proptest::prelude::*;

use super::*;
use crate::text::testing::{chunks, cuts, mutated, split_at, two_ways};

const ITEM_MAX: usize = 64 * 1024;

macro_rules! fixture {
    ($dir:literal, $name:literal) => {
        include_bytes!(concat!("../tests/fixtures/", $dir, "/", $name, ".xml")).as_slice()
    };
}

macro_rules! nextcloud {
    ($name:literal) => {
        include_bytes!(concat!(
            "../../connect/tests/fixtures/caldav/nextcloud/",
            $name,
            ".body.xml"
        ))
        .as_slice()
    };
}

const ALL: &[(&str, &[u8])] = &[
    ("radicale/principal", fixture!("radicale", "principal")),
    ("radicale/home", fixture!("radicale", "home")),
    ("radicale/collections", fixture!("radicale", "collections")),
    (
        "radicale/missing_prop",
        fixture!("radicale", "missing_prop"),
    ),
    ("radicale/listing", fixture!("radicale", "listing")),
    (
        "radicale/sync_initial",
        fixture!("radicale", "sync_initial"),
    ),
    (
        "radicale/sync_changes",
        fixture!("radicale", "sync_changes"),
    ),
    (
        "radicale/sync_deleted",
        fixture!("radicale", "sync_deleted"),
    ),
    (
        "radicale/sync_bad_token",
        fixture!("radicale", "sync_bad_token"),
    ),
    ("radicale/multiget", fixture!("radicale", "multiget")),
    (
        "radicale/multiget_escaped",
        fixture!("radicale", "multiget_escaped"),
    ),
    ("nextcloud/root", nextcloud!("02-probe_root")),
    ("nextcloud/principal", nextcloud!("04-principal_home")),
    ("nextcloud/home", nextcloud!("05-home_listing")),
    ("nextcloud/home_after", nextcloud!("13-home_listing_after")),
    ("nextcloud/proppatch", nextcloud!("11-proppatch_calendar")),
    (
        "nextcloud/sync_initial",
        nextcloud!("55-sync_initial_nolimit"),
    ),
    ("nextcloud/sync_changes", nextcloud!("63-sync_changes")),
    ("nextcloud/sync_empty", nextcloud!("67-sync_bad_token")),
    (
        "nextcloud/sync_garbage",
        nextcloud!("68-sync_garbage_token"),
    ),
    ("nextcloud/sync_refused", nextcloud!("54-sync_initial")),
    ("nextcloud/query", nextcloud!("70-query_range")),
    ("nextcloud/multiget_some", nextcloud!("72-multiget_some")),
    ("nextcloud/multiget_all", nextcloud!("73-multiget_all")),
    ("nextcloud/multiget_tasks", nextcloud!("78-multiget_tasks")),
    ("nextcloud/deleted", nextcloud!("83-after_delete_home")),
    ("nextcloud/exists", nextcloud!("10-mkcol_exists")),
    ("rfc/home_set", fixture!("rfc", "home_set")),
    ("rfc/collections", fixture!("rfc", "collections")),
    ("rfc/multiget_cdata", fixture!("rfc", "multiget_cdata")),
    ("rfc/sync_report", fixture!("rfc", "sync_report")),
    ("rfc/invalid_token", fixture!("rfc", "invalid_token")),
    (
        "shapes/sabre_collections",
        fixture!("shapes", "sabre_collections"),
    ),
    ("shapes/sabre_error", fixture!("shapes", "sabre_error")),
    (
        "shapes/default_ns_rebound",
        fixture!("shapes", "default_ns_rebound"),
    ),
];

fn named(name: &str) -> &'static [u8] {
    ALL.iter()
        .find(|(n, _)| *n == name)
        .map(|(_, b)| *b)
        .unwrap()
}

/// The events as one line each (adjacent `Data` pieces joined, their cut points are not part of the contract).
fn line(event: Event<'_>, out: &mut Vec<String>) {
    let text = match event {
        Event::ResponseStart => "response<".to_owned(),
        Event::ResponseEnd => "response>".to_owned(),
        Event::Href(s) => format!("href {s}"),
        Event::ResponseStatus(code) => format!("status {code}"),
        Event::PropstatStart => "propstat<".to_owned(),
        Event::PropstatEnd => "propstat>".to_owned(),
        Event::PropstatStatus(code) => format!("propstat-status {code}"),
        Event::Text(prop, s) => format!("{prop:?} {s}"),
        Event::ResourceType(rt) => {
            format!("type collection={} calendar={}", rt.collection, rt.calendar)
        }
        Event::Component(c) => format!("comp {c:?}"),
        Event::Privilege(p) => format!("privilege {p:?}"),
        Event::DataStart => "data<".to_owned(),
        Event::Data(s) => {
            match out.last_mut() {
                Some(last) if last.starts_with("data:") => last.push_str(s),
                _ => out.push(format!("data:{s}")),
            }
            return;
        }
        Event::DataEnd => "data>".to_owned(),
        Event::Condition(c) => format!("condition {c:?}"),
    };
    out.push(text);
}

type Outcome = (Vec<String>, Result<(), Error>);

fn scan_with(pieces: &[&[u8]], data_max: usize) -> Outcome {
    let mut scanner = Scanner::new(data_max);
    let mut out = Vec::new();
    let result = scan_into(&mut scanner, pieces, &mut out);
    (out, result)
}

fn scan_into(scanner: &mut Scanner, pieces: &[&[u8]], out: &mut Vec<String>) -> Result<(), Error> {
    let sink = &mut |event: Event<'_>| {
        line(event, out);
        Ok(())
    };
    for piece in pieces {
        scanner.feed(piece, sink)?;
    }
    scanner.finish()
}

fn scan(bytes: &[u8]) -> Outcome {
    scan_with(&[bytes], ITEM_MAX)
}

fn events(bytes: &[u8]) -> Vec<String> {
    let (events, result) = scan(bytes);
    assert_eq!(result, Ok(()));
    events
}

fn failure(bytes: &[u8]) -> Error {
    scan(bytes).1.unwrap_err()
}

fn doc(inner: impl AsRef<[u8]>) -> Vec<u8> {
    [
        &b"<multistatus xmlns=\"DAV:\">"[..],
        inner.as_ref(),
        b"</multistatus>",
    ]
    .concat()
}

fn strs(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|s| (*s).to_owned()).collect()
}

/// The `calendar-data` of a fixture as the file spells it, entities undone by hand (the test's own reading, not the scanner's).
fn spelled(fixture: &[u8], nth: usize) -> String {
    let text = std::str::from_utf8(fixture).unwrap();
    let from =
        text.match_indices("<C:calendar-data>").nth(nth).unwrap().0 + "<C:calendar-data>".len();
    let to = from + text[from..].find("</C:calendar-data>").unwrap();
    text[from..to]
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn data_of(events: &[String]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|l| l.strip_prefix("data:"))
        .collect()
}

fn prop(inner: impl AsRef<[u8]>) -> Vec<u8> {
    doc([
        &b"<response><href>/h</href><propstat><prop>"[..],
        inner.as_ref(),
        b"</prop></propstat></response>",
    ]
    .concat())
}

const CALDAV_NS: &str = "xmlns=\"urn:ietf:params:xml:ns:caldav\"";

/// A `calendar-data` holding `data`, in a prop.
fn data_doc(data: impl AsRef<[u8]>) -> Vec<u8> {
    prop(
        [
            format!("<calendar-data {CALDAV_NS}>").as_bytes(),
            data.as_ref(),
            b"</calendar-data>",
        ]
        .concat(),
    )
}

#[test]
fn radicale_discovery_answers() {
    assert_eq!(
        events(named("radicale/principal")),
        strs(&[
            "response<",
            "href /",
            "propstat<",
            "CurrentUserPrincipal /user/",
            "propstat-status 200",
            "propstat>",
            "response>",
        ])
    );
    let home = events(named("radicale/home"));
    assert_eq!(home[3], "CalendarHomeSet /user/");
    assert_eq!(home[8], "propstat-status 404");
}

#[test]
fn radicale_collections_the_404_propstat_comes_first_and_is_empty() {
    let got = events(named("radicale/collections"));
    assert_eq!(
        got[..9],
        strs(&[
            "response<",
            "href /user/",
            "propstat<",
            "DisplayName ",
            "SyncToken ",
            "propstat-status 404",
            "propstat>",
            "propstat<",
            "type collection=true calendar=false",
        ])[..]
    );
    let at = |s: &str| got.iter().position(|l| l == s).unwrap();
    let calendar = at("href /user/calendar/");
    assert_eq!(got[calendar + 2], "DisplayName Seed calendar");
    assert_eq!(got[calendar + 3], "type collection=true calendar=true");
    assert_eq!(got[calendar + 4], "comp VEvent");
    assert_eq!(
        got[calendar + 5..calendar + 11],
        strs(&[
            "privilege Read",
            "privilege Other",
            "privilege All",
            "privilege Write",
            "privilege Other",
            "privilege WriteContent",
        ])[..]
    );
    assert!(got[calendar + 11].starts_with("SyncToken http://radicale.org/ns/sync/"));
    assert_eq!(got[at("href /user/tasks/") + 4], "comp VTodo");
}

#[test]
fn radicale_a_property_that_is_not_there_is_a_404_propstat_without_events() {
    let got = events(named("radicale/missing_prop"));
    assert_eq!(got[3], "DisplayName Seed calendar");
    assert!(
        got[4].starts_with("Etag \"") && got[4].ends_with('"'),
        "{}",
        got[4]
    );
    assert_eq!(
        got[5..],
        strs(&[
            "propstat-status 200",
            "propstat>",
            "propstat<",
            "propstat-status 404",
            "propstat>",
            "response>"
        ])[..]
    );
}

#[test]
fn radicale_a_listing_gives_every_href_with_its_etag() {
    let got = events(named("radicale/listing"));
    let hrefs: Vec<&str> = got.iter().filter_map(|l| l.strip_prefix("href ")).collect();
    assert_eq!(hrefs.len(), 5);
    assert_eq!(hrefs[0], "/user/calendar/");
    assert!(hrefs[1].ends_with("seed-single_example.ics"));
    assert_eq!(got.iter().filter(|l| l.starts_with("Etag ")).count(), 5);
    assert_eq!(
        got.iter().filter(|l| *l == "propstat-status 200").count(),
        5
    );
}

#[test]
fn radicale_sync_reports_have_the_token_first_and_a_removed_href_has_only_a_status() {
    let initial = events(named("radicale/sync_initial"));
    assert!(initial[0].starts_with("SyncToken http://radicale.org/ns/sync/"));
    assert_eq!(initial.iter().filter(|l| l.starts_with("href ")).count(), 4);
    let deleted = events(named("radicale/sync_deleted"));
    assert_eq!(
        deleted[1..5],
        strs(&[
            "response<",
            "href /user/calendar/seed-dst_example.ics",
            "status 404",
            "response>"
        ])[..]
    );
    assert!(deleted.contains(&"href /user/calendar/caf%C3%A9%20x.ics".to_owned()));
    assert_eq!(
        events(named("radicale/sync_bad_token")),
        strs(&["condition ValidSyncToken"])
    );
}

#[test]
fn radicale_multiget_hands_on_each_object_whole_and_a_missing_one_has_a_404() {
    let got = events(named("radicale/multiget"));
    assert_eq!(
        got[..3],
        strs(&["response<", "href /user/calendar/missing.ics", "status 404"])[..]
    );
    let data = data_of(&got);
    assert_eq!(data.len(), 1);
    assert_eq!(data[0], spelled(named("radicale/multiget"), 0));
    assert!(
        data[0].starts_with("BEGIN:VCALENDAR\nVERSION:2.0\n")
            && data[0].ends_with("END:VCALENDAR\n")
    );
}

#[test]
fn radicale_entities_and_utf8_in_calendar_data_are_undone() {
    let got = events(named("radicale/multiget_escaped"));
    let data = data_of(&got);
    assert_eq!(data.len(), 2);
    assert_eq!(data[0], spelled(named("radicale/multiget_escaped"), 0));
    assert!(data[0].contains("UID:t002-new & <odd>\n"));
    assert!(data[0].contains("SUMMARY:New one\\, with comma\n"));
    assert_eq!(data[1], spelled(named("radicale/multiget_escaped"), 1));
    assert!(data[1].contains("SUMMARY:Café & Bar <1>\n"));
}

#[test]
fn rfc_4791_home_set_texts_are_trimmed_and_each_href_is_an_event() {
    assert_eq!(
        events(named("rfc/home_set")),
        strs(&[
            "response<",
            "href http://cal.example.com/principals/users/bernard/",
            "propstat<",
            "CalendarHomeSet http://cal.example.com/home/bernard/calendars/",
            "CalendarHomeSet http://cal.example.com/home/bernard/shared/",
            "propstat-status 200",
            "propstat>",
            "response>",
        ])
    );
}

#[test]
fn rfc_4791_collections_components_privileges_and_a_collection_that_is_no_calendar() {
    let got = events(named("rfc/collections"));
    let comps: Vec<&str> = got.iter().filter_map(|l| l.strip_prefix("comp ")).collect();
    assert_eq!(comps, ["VEvent", "VTodo", "VJournal", "Other", "VEvent"]);
    assert_eq!(got[3], "DisplayName Work & Travel");
    let privileges: Vec<&str> = got
        .iter()
        .filter_map(|l| l.strip_prefix("privilege "))
        .collect();
    assert_eq!(
        privileges,
        ["Read", "WriteContent", "Bind", "Unbind", "Other", "Read"]
    );
    assert_eq!(
        got.iter()
            .filter(|l| *l == "type collection=true calendar=true")
            .count(),
        2
    );
    assert_eq!(
        got.iter()
            .filter(|l| *l == "type collection=true calendar=false")
            .count(),
        1
    );
}

#[test]
fn rfc_6578_report_the_token_comes_last_and_an_error_child_of_a_response_is_skipped() {
    let got = events(named("rfc/sync_report"));
    assert_eq!(
        got.last().unwrap(),
        "SyncToken http://example.com/ns/sync/1232"
    );
    assert_eq!(
        got[14..19],
        strs(&[
            "response<",
            "status 507",
            "href http://webdav.example.com/home/cyrusdaboo/calendar/",
            "response>",
            "response<"
        ])[..]
    );
    assert_eq!(
        events(named("rfc/invalid_token")),
        strs(&["condition ValidSyncToken"])
    );
}

#[test]
fn cdata_and_numeric_references_give_the_same_text_as_the_plain_form() {
    let got = events(named("rfc/multiget_cdata"));
    let data = data_of(&got);
    assert_eq!(data.len(), 2);
    assert!(data[0].starts_with("BEGIN:VCALENDAR\nVERSION:2.0\n"));
    assert!(
        data[0].contains("SUMMARY:Rearrange <the> \"desks\" & [chairs]]\nUID:"),
        "{}",
        data[0]
    );
    assert!(data[0].ends_with("END:VCALENDAR\n"));
    assert_eq!(
        data[1],
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:20010712T182145Z-123402@example.com\r\nSUMMARY:Café 😀 <3\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );
}

#[test]
fn sabre_shaped_answers_foreign_prefixes_and_properties_are_skipped() {
    let got = events(named("shapes/sabre_collections"));
    assert_eq!(
        got[2..5],
        strs(&[
            "propstat<",
            "type collection=true calendar=true",
            "DisplayName Personal & family"
        ])[..]
    );
    assert_eq!(got.iter().filter(|l| l.starts_with("comp ")).count(), 2);
    assert!(got.contains(&"SyncToken http://sabre.io/ns/sync/12".to_owned()));
    assert!(!got
        .iter()
        .any(|l| l.contains("0082c9") || l.contains("opaque")));
    assert_eq!(
        events(named("shapes/sabre_error")),
        strs(&["condition ValidSyncToken"])
    );
}

#[test]
fn a_name_means_what_its_prefix_is_bound_to_where_it_stands() {
    assert_eq!(
        events(named("shapes/default_ns_rebound")),
        strs(&[
            "response<",
            "href /a/",
            "propstat<",
            "DisplayName Seen",
            "Etag \"e1\"",
            "propstat-status 200",
            "propstat>",
            "response>",
        ])
    );
    // the same prefix bound to another namespace inside: not a response any more
    let rebound = events(
        b"<d:multistatus xmlns:d='DAV:'><d:response xmlns:d='urn:x'><d:href>/h</d:href></d:response><d:response><d:href>/g</d:href></d:response></d:multistatus>",
    );
    assert_eq!(rebound, strs(&["response<", "href /g", "response>"]));
    // a prefix declared on a sibling is out of scope after it
    assert_eq!(
        failure(&doc("<x xmlns:p='DAV:'/><p:response/>")),
        Error::Malformed
    );
    // the same on a deep sibling, and the default namespace undone
    assert_eq!(
        failure(&doc("<x><y xmlns:p='DAV:'/></x><p:response/>")),
        Error::Malformed
    );
    assert_eq!(
        events(b"<multistatus xmlns='DAV:'><response xmlns=''><href>/h</href></response></multistatus>"),
        Vec::<String>::new()
    );
}

#[test]
fn the_root_must_be_a_multistatus_or_an_error_of_dav() {
    for bad in [
        &b"<multistatus/>"[..],
        b"<multistatus xmlns='urn:other'/>",
        b"<x:multistatus xmlns:x='urn:other'/>",
        b"<html xmlns='DAV:'/>",
        b"<response xmlns='DAV:'/>",
        b"<D:multistatus xmlns:D='DAV:x'/>",
        b"<C:multistatus xmlns:C='urn:ietf:params:xml:ns:caldav'/>",
    ] {
        assert_eq!(
            failure(bad),
            Error::NotMultistatus,
            "{}",
            String::from_utf8_lossy(bad)
        );
    }
    assert_eq!(failure(b"<p:multistatus/>"), Error::Malformed);
    assert!(events(b"<multistatus xmlns='DAV:'/>").is_empty());
}

#[test]
fn the_places_of_the_properties_are_fixed() {
    // not in a response, a propstat or a prop: nothing is read
    let lost = doc(
        "<href>/a</href><displayname>x</displayname><response><displayname>x</displayname><prop><getetag>e</getetag></prop><propstat><getetag>e</getetag><href>/b</href></propstat></response>",
    );
    assert_eq!(
        events(&lost),
        strs(&["response<", "propstat<", "propstat>", "response>"])
    );
    // calendar-data and the home set need CalDAV's namespace; the principal's href needs its parent
    let moved = prop("<calendar-data>x</calendar-data><calendar-home-set><href>/h</href></calendar-home-set><current-user-principal><displayname>d</displayname></current-user-principal>");
    assert_eq!(events(&moved).len(), 5);
    assert_eq!(
        events(&prop(
            "<current-user-principal><unauthenticated/></current-user-principal>"
        ))[3..],
        strs(&["propstat>", "response>"])[..]
    );
    // a sync token directly under the multistatus, and one inside a prop
    let both = doc("<sync-token>t1</sync-token><response><href>/h</href><propstat><prop><sync-token>t2</sync-token></prop></propstat></response>");
    assert_eq!(events(&both)[0], "SyncToken t1");
    assert_eq!(events(&both)[4], "SyncToken t2");
}

#[test]
fn texts_are_trimmed_comments_and_children_do_not_split_them() {
    let got = events(&prop("<displayname>\n   Dentist \t</displayname><getetag>a<!-- c -->b<x>zzz</x>c<?pi?>d</getetag>"));
    assert_eq!(got[3], "DisplayName Dentist");
    assert_eq!(got[4], "Etag abcd");
    assert_eq!(events(&prop("<displayname/>"))[3], "DisplayName ");
    assert_eq!(
        events(&prop("<displayname>   </displayname>"))[3],
        "DisplayName "
    );
}

#[test]
fn cdata_ends_at_the_first_close_and_keeps_its_brackets() {
    let one = |inner: &str| events(&prop(format!("<displayname>{inner}</displayname>")))[3].clone();
    assert_eq!(one("<![CDATA[x]]>"), "DisplayName x");
    assert_eq!(one("<![CDATA[x]]]>"), "DisplayName x]");
    assert_eq!(one("<![CDATA[a]]x]]>"), "DisplayName a]]x");
    assert_eq!(one("<![CDATA[a]]]]>"), "DisplayName a]]");
    assert_eq!(one("<![CDATA[a]x]]>"), "DisplayName a]x");
    assert_eq!(
        one("<![CDATA[<b>&amp;</b>]]>&amp;"),
        "DisplayName <b>&amp;</b>&"
    );
    assert_eq!(one("<![CDATA[]]>"), "DisplayName ");
    assert_eq!(one("a<![CDATA[b]]>c<![CDATA[d]]>"), "DisplayName abcd");
    assert_eq!(
        failure(&prop("<displayname><![CDATA[never closed</displayname>")),
        Error::Truncated
    );
}

#[test]
fn comments_and_instructions_are_skipped_anywhere() {
    let mut text =
        b"<?xml version='1.0'?>\n<!-- one -- two --->\n<?stylesheet a='b' ??>\n".to_vec();
    text.extend_from_slice(&doc(
        "<!--x--><response><!-- > --><href>/h</href></response><?a?>",
    ));
    text.extend_from_slice(b"\n<!-- after --> <?end?>\n");
    assert_eq!(events(&text), strs(&["response<", "href /h", "response>"]));
    assert_eq!(failure(b"<!-- never closed"), Error::Truncated);
    assert_eq!(failure(b"<!-x-><a/>"), Error::Malformed);
}

#[test]
fn a_status_is_an_http_status_line() {
    let status = |s: &str| scan(&doc(format!("<response><status>{s}</status></response>")));
    for (line, code) in [
        ("HTTP/1.1 200 OK", 200),
        ("HTTP/1.0 404 Not Found", 404),
        ("  HTTP/1.1 207\n", 207),
        ("HTTP/2 500 x", 500),
        ("HTTP/1.1 100 Continue", 100),
        ("HTTP/1.1 599 x", 599),
    ] {
        assert_eq!(status(line).0[1], format!("status {code}"), "{line}");
    }
    for bad in [
        "200 OK",
        "",
        "HTTP/1.1",
        "HTTP/1.1 ",
        "HTTP/1.1 20 OK",
        "HTTP/1.1 2000 OK",
        "HTTP/1.1 20x OK",
        "HTTP/1.1 099 x",
        "HTTP/1.1 600 x",
        "HTTP/ 200 OK",
        "HTTP/x 200 OK",
        "http/1.1 200 OK",
        "HTTP/1.1 é00 x",
    ] {
        assert_eq!(status(bad).1, Err(Error::BadStatus), "{bad:?}");
    }
}

#[test]
fn malformed_documents_are_errors_and_say_which() {
    let bad = Some;
    let cases: &[(&[u8], Option<Error>)] = &[
        (b"", bad(Error::Truncated)),
        (b"  \n ", bad(Error::Truncated)),
        (b"<multistatus xmlns='DAV:'>", bad(Error::Truncated)),
        (
            b"<multistatus xmlns='DAV:'></multistatus",
            bad(Error::Truncated),
        ),
        (b"text<multistatus xmlns='DAV:'/>", bad(Error::Malformed)),
        (b"<multistatus xmlns='DAV:'/>text", bad(Error::Malformed)),
        (
            b"<multistatus xmlns='DAV:'/><multistatus xmlns='DAV:'/>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'/></multistatus>",
            bad(Error::Malformed),
        ),
        (b"</a>", bad(Error::Malformed)),
        (
            b"<multistatus xmlns='DAV:'><response></propstat></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><response></respons></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><response></multistatus></response>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><x:a/></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><a></a x='1'></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><a x=1/></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><a x/></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><a x='<'/></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><a x='1'y='2'/></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><a <b>/></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'>< a/></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><1a/></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><a:b:c/></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><:a/></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><a:/></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><a b/c/></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:' xmlns:=''/>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:' xmlns:xmlns='DAV:'/>",
            bad(Error::Malformed),
        ),
        (
            b"<!DOCTYPE multistatus><multistatus xmlns='DAV:'/>",
            bad(Error::Doctype),
        ),
        (
            b"<!DOCTYPE m [<!ENTITY x 'y'>]><multistatus xmlns='DAV:'/>",
            bad(Error::Doctype),
        ),
        (
            b"<multistatus xmlns='DAV:'><!ENTITY x 'y'></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><![IGNORE[x]]></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'>\x01</multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><a>\x00</a></multistatus>",
            bad(Error::Malformed),
        ),
        (
            b"<multistatus xmlns='DAV:'><![CDATA[\x1f]]></multistatus>",
            bad(Error::Malformed),
        ),
        // fine: a repeated attribute (a parser of ours needs none of them), a quoted `>`, white space, names with accents
        (
            b"<multistatus xmlns='DAV:'><a x='1' x='2'/></multistatus>",
            None,
        ),
        (
            b"<multistatus xmlns='DAV:'><a x = \"1>2\" /></multistatus>",
            None,
        ),
        (b"<multistatus xmlns='DAV:'>\t\r\n</multistatus>", None),
        (
            "<multistatus xmlns='DAV:'><é/><é:é xmlns:é='u'/></multistatus>".as_bytes(),
            None,
        ),
    ];
    for (bytes, want) in cases {
        let want = want.map_or(Ok(()), Err);
        assert_eq!(scan(bytes).1, want, "{}", String::from_utf8_lossy(bytes));
    }
}

#[test]
fn entities_are_the_five_and_numbers_of_legal_characters() {
    let text = |e: &str| scan(&prop(format!("<displayname>{e}</displayname>")));
    for (entity, want) in [
        ("&lt;&gt;&amp;&quot;&apos;", "<>&\"'"),
        ("&#65;&#x41;&#x20AC;&#128512;&#x1f600;", "AA€😀😀"),
        ("a&#9;&#10;&#13;b", "a\t\n\rb"),
        ("a&#32;b", "a b"),
    ] {
        let (events, result) = text(entity);
        assert_eq!(result, Ok(()), "{entity}");
        assert_eq!(events[3], format!("DisplayName {want}"), "{entity}");
    }
    for bad in [
        "&foo;",
        "&;",
        "&#;",
        "&#x;",
        "&#0;",
        "&#1;",
        "&#8;",
        "&#x1F;",
        "&#xD800;",
        "&#xDFFF;",
        "&#x110000;",
        "&#99999999999;",
        "&#xFFFFFFFFF;",
        "&#12a;",
        "&#xg;",
        "&AMP;",
        "&amp ;",
        "&nbsp;",
        "& amp;",
        "&&amp;",
    ] {
        assert_eq!(text(bad).1, Err(Error::BadEntity), "{bad}");
    }
    // a name that is too long for any entity is refused before its end
    assert_eq!(text("&#x1234567890abc").1, Err(Error::BadEntity));
    assert_eq!(text("&#x10FFFF").1, Err(Error::BadEntity));
    assert_eq!(
        scan(b"<multistatus xmlns='DAV:'>&#x10FF").1,
        Err(Error::Truncated)
    );
    // also where the value is not kept
    assert_eq!(scan(&doc("<x>&bad;</x>")).1, Err(Error::BadEntity));
    assert_eq!(
        scan(b"&amp;<multistatus xmlns='DAV:'/>").1,
        Err(Error::Malformed)
    );
    assert_eq!(scan(&doc("&amp;")).1, Ok(()));
}

#[test]
fn text_that_is_not_utf8_is_an_error_where_it_is_kept() {
    let kept = |bytes: &[u8]| {
        scan(&prop(
            [&b"<displayname>"[..], bytes, b"</displayname>"].concat(),
        ))
        .1
    };
    assert_eq!(kept("café".as_bytes()), Ok(()));
    for bad in [
        &b"\xff"[..],
        b"\xc3",
        b"\xc3(",
        b"a\xe2\x82",
        b"\xed\xa0\x80",
        b"\xf8\x88\x80\x80\x80",
        b"\xc0\x80",
    ] {
        assert_eq!(kept(bad), Err(Error::BadUtf8), "{bad:?}");
    }
    let data = |bytes: &[u8]| scan(&data_doc(bytes)).1;
    assert_eq!(data("café".as_bytes()), Ok(()));
    for bad in [
        &b"\xff"[..],
        b"a\xc3",
        b"\xc3(",
        b"\xe2\x82",
        b"\xed\xa0\x80",
    ] {
        assert_eq!(data(bad), Err(Error::BadUtf8), "{bad:?}");
    }
    // anywhere else the bytes are not looked at
    assert_eq!(scan(&doc(b"<x>\xff</x>")).1, Ok(()));
}

#[test]
fn calendar_data_is_handed_on_in_pieces_that_are_whole_characters() {
    // 400 two-byte characters cut by the 256-byte buffer in the middle of one, and the same split at every byte
    let text = "é".repeat(400);
    let bytes = data_doc(&text);
    for size in [1, 2, 3, 255, 256, 257, 511, 2_048, 10_000] {
        let mut scanner = Scanner::new(ITEM_MAX);
        let mut got = String::new();
        let mut pieces = 0;
        let sink = &mut |event: Event<'_>| {
            if let Event::Data(piece) = event {
                got.push_str(piece);
                pieces += 1;
            }
            Ok(())
        };
        for chunk in bytes.chunks(size) {
            scanner.feed(chunk, sink).unwrap();
        }
        scanner.finish().unwrap();
        assert_eq!(got, text, "pieces of {size}");
        assert!(pieces >= 1);
    }
}

#[test]
fn calendar_data_over_the_bound_is_refused_at_the_byte_after() {
    for max in [1, 255, 256, 257, 600] {
        let ok = data_doc("x".repeat(max));
        assert_eq!(scan_with(&[&ok], max).1, Ok(()), "{max}");
        let over = data_doc("x".repeat(max + 1));
        assert_eq!(scan_with(&[&over], max).1, Err(Error::DataTooLong), "{max}");
    }
    // the decoded bytes count, not the spelling: `&amp;` is one, `é` two, a CDATA wrapper none
    assert_eq!(
        scan_with(&[&data_doc("&amp;&#233;<![CDATA[x]]>")], 4).1,
        Ok(())
    );
    assert_eq!(
        scan_with(&[&data_doc("&amp;&#233;<![CDATA[x]]>")], 3).1,
        Err(Error::DataTooLong)
    );
    // each object has its own allowance
    let two = prop(
        [
            format!("<calendar-data {CALDAV_NS}>aaaa</calendar-data>").as_str(),
            &format!("<calendar-data {CALDAV_NS}>bbbb</calendar-data>"),
        ]
        .concat(),
    );
    assert_eq!(scan_with(&[&two], 4).1, Ok(()));
    assert_eq!(scan_with(&[&data_doc("")], 0).1, Ok(()));
}

#[test]
fn calendar_data_that_is_empty_still_opens_and_closes() {
    let got = events(&prop(format!("<calendar-data {CALDAV_NS}/>")));
    assert_eq!(got[3..5], strs(&["data<", "data>"])[..]);
}

#[test]
fn the_limits_hold_one_byte_before_and_fail_one_byte_after() {
    // depth: the root counts
    let nested = |levels: usize| doc("<x>".repeat(levels) + &"</x>".repeat(levels));
    assert_eq!(scan(&nested(MAX_DEPTH - 1)).1, Ok(()));
    assert_eq!(scan(&nested(MAX_DEPTH)).1, Err(Error::TooDeep));
    assert_eq!(scan(&nested(10_000)).1, Err(Error::TooDeep));
    // a tag, name and attributes together
    let tag = |len: usize| {
        let head = "multistatus xmlns=\"DAV:\" a=\"";
        format!("<{head}{}\"/>", "x".repeat(len - head.len() - 2)).into_bytes()
    };
    assert_eq!(scan(&tag(MAX_TAG)).1, Ok(()));
    assert_eq!(scan(&tag(MAX_TAG + 1)).1, Err(Error::TooLong));
    // the text of a property, in a response
    let name = |len: usize| {
        scan(&prop(format!(
            "<displayname>{}</displayname>",
            "n".repeat(len)
        )))
        .1
    };
    assert_eq!(name(MAX_TEXT), Ok(()));
    assert_eq!(name(MAX_TEXT + 1), Err(Error::TooLong));
    assert_eq!(name(0), Ok(()));
    // in pieces of every kind
    let split = prop(format!(
        "<displayname>{}&amp;{}</displayname>",
        "n".repeat(MAX_TEXT - 3),
        "n".repeat(3)
    ));
    assert_eq!(scan(&split).1, Err(Error::TooLong));
    // and a text nobody keeps is not bounded
    assert_eq!(
        scan(&doc(format!("<x>{}</x>", "n".repeat(100_000)))).1,
        Ok(())
    );
}

#[test]
fn namespaces_are_bounded_in_number_and_prefix_length_and_leave_with_their_element() {
    let declare = |n: usize| {
        (0..n)
            .map(|i| format!(" xmlns:p{i}='u{i}'"))
            .collect::<String>()
    };
    let root = |n: usize| format!("<multistatus xmlns=\"DAV:\"{}/>", declare(n - 1));
    assert_eq!(scan(root(MAX_NAMESPACES).as_bytes()).1, Ok(()));
    assert_eq!(
        scan(root(MAX_NAMESPACES + 1).as_bytes()).1,
        Err(Error::TooLong)
    );
    // in scope together, not in all
    let nested = format!(
        "<multistatus xmlns=\"DAV:\"{}><a{}/></multistatus>",
        declare(MAX_NAMESPACES - 1),
        " xmlns:z='z'"
    );
    assert_eq!(scan(nested.as_bytes()).1, Err(Error::TooLong));
    let siblings = doc("<a xmlns:p='u'/>".repeat(500));
    assert_eq!(scan(&siblings).1, Ok(()));
    let prefix = |len: usize| {
        format!(
            "<multistatus xmlns=\"DAV:\" xmlns:{}='u'/>",
            "p".repeat(len)
        )
    };
    assert_eq!(scan(prefix(MAX_PREFIX).as_bytes()).1, Ok(()));
    assert_eq!(
        scan(prefix(MAX_PREFIX + 1).as_bytes()).1,
        Err(Error::TooLong)
    );
    // a long prefix that is in use resolves to its own namespace, not to a shorter one that starts alike
    let alike = format!(
        "<{0}:multistatus xmlns:{0}='DAV:' xmlns='urn:x'/>",
        "p".repeat(MAX_PREFIX)
    );
    assert_eq!(scan(alike.as_bytes()).1, Ok(()));
    assert_eq!(
        scan(b"<ab:multistatus xmlns:a='DAV:' xmlns:ab='urn:x'/>").1,
        Err(Error::NotMultistatus)
    );
    assert_eq!(
        scan(b"<a:multistatus xmlns:ab='DAV:' xmlns:a='urn:x'/>").1,
        Err(Error::NotMultistatus)
    );
}

#[test]
fn a_sink_that_refuses_ends_the_scan_for_good_until_reset() {
    let bytes = named("radicale/listing");
    let mut scanner = Scanner::new(ITEM_MAX);
    let mut seen = 0;
    let sink = &mut |_: Event<'_>| {
        seen += 1;
        if seen == 3 {
            Err(Reject)
        } else {
            Ok(())
        }
    };
    assert_eq!(scanner.feed(bytes, sink), Err(Error::Rejected));
    assert_eq!(scanner.feed(b"", sink), Err(Error::Rejected));
    assert_eq!(scanner.finish(), Err(Error::Rejected));
    assert_eq!(seen, 3);
    scanner.reset();
    let mut out = Vec::new();
    assert_eq!(
        scan_into(&mut scanner, &[named("radicale/principal")], &mut out),
        Ok(())
    );
    assert_eq!(out, scan(named("radicale/principal")).0);
}

#[test]
fn a_scanner_is_reused_for_the_next_answer_after_a_failure_or_a_success() {
    let mut scanner = Scanner::new(ITEM_MAX);
    for round in 0..3 {
        for (name, bytes) in ALL {
            let mut out = Vec::new();
            scanner.reset();
            // a failed answer in between leaves nothing behind
            let _ = scan_into(&mut scanner, &[b"<multistatus xmlns='DAV:'><response><propstat><prop><calendar-data xmlns='urn:ietf:params:xml:ns:caldav'>half \xc3"], &mut Vec::new());
            scanner.reset();
            assert_eq!(
                scan_into(&mut scanner, &[bytes], &mut out),
                Ok(()),
                "{name} round {round}"
            );
            assert_eq!((out, Ok(())), scan(bytes), "{name}");
        }
    }
}

#[test]
fn the_debug_of_an_event_and_the_error_never_carry_text() {
    let secret = "very-secret-name";
    for event in [
        Event::Href(secret),
        Event::Text(Prop::DisplayName, secret),
        Event::Data(secret),
    ] {
        let shown = format!("{event:?}");
        assert!(!shown.contains("secret"), "{shown}");
        assert!(shown.contains(&secret.len().to_string()));
    }
    assert!(!format!("{:?}", Error::BadEntity).contains('&'));
    assert!(
        std::mem::size_of::<Scanner>() <= 1_536,
        "{}",
        std::mem::size_of::<Scanner>()
    );
}

#[test]
fn every_fixture_gives_the_same_events_in_any_pieces() {
    for (name, bytes) in ALL {
        let whole = scan(bytes);
        assert_eq!(whole.1, Ok(()), "{name}");
        for size in [1, 2, 3, 5, 7, 64, 255, 256, 257, 2_048] {
            assert_eq!(
                scan_with(&chunks(bytes, size), ITEM_MAX),
                whole,
                "{name} in pieces of {size}"
            );
        }
        for pieces in two_ways(bytes) {
            assert_eq!(
                scan_with(&pieces, ITEM_MAX),
                whole,
                "{name} cut at {}",
                pieces[0].len()
            );
        }
    }
}

#[test]
fn every_cut_fixture_is_an_error_not_a_panic_nor_a_success() {
    for (name, bytes) in ALL {
        let end = bytes.trim_ascii_end().len();
        for len in 0..end {
            let (_, result) = scan(&bytes[..len]);
            assert!(result.is_err(), "{name} cut at {len} of {end}");
        }
        assert_eq!(scan(&bytes[..end]).1, Ok(()));
    }
}

#[test]
fn a_hostile_answer_costs_time_not_memory_nor_a_panic() {
    // a million bytes of nothing a property needs, 2 KiB at a time
    let junk = format!("<x a='{}'>", "j".repeat(900)).into_bytes();
    let mut scanner = Scanner::new(ITEM_MAX);
    let mut count = 0;
    let sink = &mut |_: Event<'_>| {
        count += 1;
        Ok(())
    };
    scanner.feed(b"<multistatus xmlns='DAV:'>", sink).unwrap();
    for _ in 0..1_000 {
        scanner.feed(&junk, sink).unwrap();
        scanner
            .feed(b"junk junk junk &amp; &#x41; <!-- c --><y/></x>", sink)
            .unwrap();
    }
    scanner.feed(b"</multistatus>", sink).unwrap();
    scanner.finish().unwrap();
    assert_eq!(count, 0);
}

/// Success is the same in any pieces, and so is what it gave; a failure is a failure (which one may depend on where a piece ends, e.g. a bad
/// character in `calendar-data` is found when its buffer is handed on).
fn agrees(bytes: &[u8], cuts: &[usize]) -> Result<(), TestCaseError> {
    let whole = scan(bytes);
    let split = scan_with(&split_at(bytes, cuts), ITEM_MAX);
    match (&whole.1, &split.1) {
        (Ok(()), Ok(())) => prop_assert_eq!(whole.0, split.0),
        (Err(_), Err(_)) => {}
        (a, b) => prop_assert!(false, "whole {a:?} but in pieces {b:?}"),
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn any_cut_of_a_fixture_gives_the_same_events(which in 0..ALL.len(), cuts in cuts()) {
        let bytes = ALL[which].1;
        let whole = scan(bytes);
        prop_assert_eq!(scan_with(&split_at(bytes, &cuts), ITEM_MAX), whole);
    }

    #[test]
    fn a_damaged_fixture_is_an_error_or_the_same_in_any_pieces(
        which in 0..ALL.len(),
        edits in prop::collection::vec((any::<usize>(), any::<u8>(), any::<u8>()), 1..6),
        cuts in cuts(),
    ) {
        agrees(&mutated(ALL[which].1, &edits), &cuts)?;
    }

    #[test]
    fn damage_made_of_markup_characters_is_found_the_same_way(
        which in 0..ALL.len(),
        edits in prop::collection::vec((any::<usize>(), any::<u8>(), prop::sample::select(b"<>/&;\"'=:![]-?#x \n\xc3\xa9".to_vec())), 1..8),
        cuts in cuts(),
    ) {
        agrees(&mutated(ALL[which].1, &edits), &cuts)?;
    }

    #[test]
    fn any_bytes_in_any_pieces_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..300), cuts in cuts()) {
        agrees(&bytes, &cuts)?;
        agrees(&doc(&bytes), &cuts)?;
        agrees(&data_doc(&bytes), &cuts)?;
    }

    #[test]
    fn markup_soup_never_panics_and_is_cut_free(
        soup in prop::collection::vec(prop::sample::select(b"<>/&;\"'=: !-[]?#xabcCDATA\n".to_vec()), 0..200),
        cuts in cuts(),
    ) {
        agrees(&soup, &cuts)?;
        agrees(&doc(&soup), &cuts)?;
        let mut cdata = b"<displayname><![CDATA[".to_vec();
        cdata.extend_from_slice(&soup);
        agrees(&prop(&cdata), &cuts)?;
    }

    #[test]
    fn a_long_name_or_a_deep_tree_is_an_error_or_fine_never_a_panic(
        name in 1usize..2_500,
        depth in 0usize..80,
        cuts in cuts(),
    ) {
        let long = doc(format!("<{0}/><{0}></{0}>", "n".repeat(name)));
        agrees(&long, &cuts)?;
        prop_assert_eq!(scan(&long).1.is_ok(), name < MAX_TAG);
        let deep = doc("<d>".repeat(depth) + &"</d>".repeat(depth));
        agrees(&deep, &cuts)?;
        prop_assert_eq!(scan(&deep).1.is_ok(), depth < MAX_DEPTH);
    }

    #[test]
    fn calendar_data_of_any_text_comes_back_whole_in_any_pieces(
        text in "[^\\x00-\\x08\\x0b\\x0c\\x0e-\\x1f]{0,700}",
        cuts in cuts(),
    ) {
        let escaped = text.replace('&', "&amp;").replace('<', "&lt;");
        let bytes = data_doc(&escaped);
        let (events, result) = scan_with(&split_at(&bytes, &cuts), ITEM_MAX);
        prop_assert_eq!(result, Ok(()));
        let joined: String = data_of(&events).concat();
        prop_assert_eq!(joined, text);
    }
}

#[test]
fn nextcloud_answers_scan_as_the_standard_says() {
    let changes = events(named("nextcloud/sync_changes"));
    assert!(
        changes.contains(&"status 404".to_owned()),
        "a deletion is a 404 response"
    );
    assert_eq!(
        changes.last().map(String::as_str),
        Some("SyncToken http://sabre.io/ns/sync/6"),
        "the token comes after the responses"
    );
    assert!(changes
        .iter()
        .any(|l| l.starts_with("Etag \"981628f4d6518d51d6166249373e7b6f\"")));
    assert_eq!(events(named("nextcloud/sync_refused")), ["condition Other"]);
    assert_eq!(
        events(named("nextcloud/sync_garbage")),
        ["condition ValidSyncToken"]
    );
    let deleted = events(named("nextcloud/deleted"));
    assert_eq!(
        deleted
            .iter()
            .filter(|l| *l == "type collection=true calendar=false")
            .count(),
        2,
        "a deleted calendar is a collection that is no calendar"
    );
    assert!(events(named("nextcloud/proppatch"))
        .contains(&"href /remote.php/dav/calendars/user/nota-t038-cal".to_owned()));
}

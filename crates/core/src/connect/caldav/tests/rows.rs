// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which collections are offered and under what name: the read-only filter, the kinds, the addresses, the bounds.

use super::*;
use crate::connect::caldav::scan::ROWS_MAX;
use crate::connect::{ID_MAX, NAME_MAX};

const PRIVS: &str = "<current-user-privilege-set>";

fn privileges(names: &[&str]) -> String {
    let inner: String = names
        .iter()
        .map(|n| format!("<privilege><{n}/></privilege>"))
        .collect();
    format!("{PRIVS}{inner}</current-user-privilege-set>")
}

fn calendar(href: &str, props: &str) -> String {
    format!(
        "<response><href>{href}</href><propstat><prop><resourcetype><collection/><C:calendar/></resourcetype>{props}</prop><status>HTTP/1.1 200 OK</status></propstat></response>"
    )
}

fn multistatus(responses: &[String]) -> String {
    format!(
        "<?xml version='1.0' encoding='utf-8'?><multistatus xmlns=\"DAV:\" xmlns:C=\"urn:ietf:params:xml:ns:caldav\">{}</multistatus>",
        responses.concat()
    )
}

/// A home someone typed in as the address, with these responses under it.
fn home(responses: &[String]) -> Site {
    let itself = "<response><href>/home/</href><propstat><prop><resourcetype><collection/></resourcetype></prop><status>HTTP/1.1 200 OK</status></propstat></response>".to_owned();
    let mut all = vec![itself.clone()];
    all.extend_from_slice(responses);
    Site::new()
        .on("0 /home/", xml(&multistatus(&[itself])))
        .on("1 /home/", xml(&multistatus(&all)))
}

fn offered(want: Want, responses: &[String]) -> Result<Vec<(String, String)>, Cause> {
    let mut site = home(responses);
    let address = format!("{}/home/", url());
    match discover(&address, want, &mut site).result? {
        Found::Collections { list, .. } => Ok(list.into_iter().map(|c| (c.id, c.name)).collect()),
        Found::Moved(_) => panic!("moved"),
    }
}

#[test]
fn a_calendar_the_user_cannot_write_is_not_offered() {
    let cases: [(&[&str], bool); 9] = [
        (&["read"], false),
        (&["read", "unbind"], false),
        (&["read", "write-properties"], false),
        (&["read", "write"], true),
        (&["read", "write-content"], true),
        (&["read", "bind"], true),
        (&["read", "all"], true),
        (&["all"], true),
        (&[], true),
    ];
    for (names, writable) in cases {
        let rows = [calendar("/home/a/", &privileges(names))];
        let got = offered(Want::Events, &rows);
        assert_eq!(got.is_ok(), writable, "{names:?}");
        if !writable {
            assert_eq!(got, Err(Cause::NoCollection), "{names:?}");
        }
    }
}

#[test]
fn only_the_writable_ones_of_a_listing_are_offered() {
    let rows = [
        calendar(
            "/home/ro/",
            &format!(
                "<displayname>Holidays</displayname>{}",
                privileges(&["read"])
            ),
        ),
        calendar(
            "/home/rw/",
            &format!(
                "<displayname>Mine</displayname>{}",
                privileges(&["read", "write-content", "bind"])
            ),
        ),
    ];
    assert_eq!(
        offered(Want::Events, &rows),
        Ok(vec![("/home/rw/".to_owned(), "Mine".to_owned())])
    );
}

#[test]
fn the_component_set_decides_the_kind() {
    let comps = |names: &[&str]| {
        let inner: String = names
            .iter()
            .map(|n| format!("<C:comp name=\"{n}\"/>"))
            .collect();
        format!("<C:supported-calendar-component-set>{inner}</C:supported-calendar-component-set>")
    };
    let rows = [
        calendar("/home/e/", &comps(&["VEVENT"])),
        calendar("/home/t/", &comps(&["VTODO"])),
        calendar("/home/b/", &comps(&["VEVENT", "VTODO"])),
        calendar("/home/lower/", &comps(&["vtodo"])),
        calendar("/home/j/", &comps(&["VJOURNAL"])),
        calendar("/home/none/", ""),
    ];
    let ids = |want| -> Vec<String> {
        offered(want, &rows)
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    };
    assert_eq!(ids(Want::Events), ["/home/e/", "/home/b/", "/home/none/"]);
    assert_eq!(
        ids(Want::Tasks),
        ["/home/t/", "/home/b/", "/home/lower/", "/home/none/"]
    );
}

#[test]
fn an_address_without_a_closing_slash_gets_one() {
    let got = offered(Want::Events, &[calendar("/home/plain", "")]).unwrap();
    assert_eq!(got[0].0, "/home/plain/");
}

#[test]
fn a_collection_without_a_name_is_named_by_its_address() {
    let rows = [
        calendar("/home/My%20Cal/", ""),
        calendar("/home/x%00y/", ""),
        calendar("/home/blank/", "<displayname>   </displayname>"),
    ];
    let names: Vec<String> = offered(Want::Events, &rows)
        .unwrap()
        .into_iter()
        .map(|c| c.1)
        .collect();
    assert_eq!(names, ["My Cal", "Calendar", "blank"]);
}

#[test]
fn a_name_over_the_limit_is_cut_on_a_character() {
    let long = "é".repeat(NAME_MAX);
    let rows = [calendar(
        "/home/a/",
        &format!("<displayname>{long}</displayname>"),
    )];
    let name = &offered(Want::Events, &rows).unwrap()[0].1;
    assert!(
        name.len() <= NAME_MAX && name.chars().all(|c| c == 'é'),
        "{}",
        name.len()
    );
}

#[test]
fn what_a_failed_propstat_names_is_not_used() {
    let ghost = "<response><href>/home/a/</href><propstat><prop><resourcetype><collection/><C:calendar/></resourcetype></prop><status>HTTP/1.1 200 OK</status></propstat><propstat><prop><displayname>Ghost</displayname></prop><status>HTTP/1.1 403 Forbidden</status></propstat></response>".to_owned();
    let got = offered(Want::Events, &[ghost]).unwrap();
    assert_eq!(got[0].1, "a");
}

#[test]
fn hrefs_as_full_addresses_on_other_hosts_or_relative_are_set_aside() {
    let rows = [
        calendar("https://dav.example.test/home/full/", ""),
        calendar("https://evil.test/home/far/", ""),
        calendar("home/relative/", ""),
        calendar("//evil.test/home/net/", ""),
    ];
    let ids: Vec<String> = offered(Want::Events, &rows)
        .unwrap()
        .into_iter()
        .map(|c| c.0)
        .collect();
    assert_eq!(ids, ["/home/full/"]);
}

#[test]
fn the_same_collection_is_offered_once() {
    let rows = [
        calendar("/home/a/", ""),
        calendar("/home/a", ""),
        calendar("/home/%61/", ""),
        calendar("/home/b/", ""),
    ];
    let ids: Vec<String> = offered(Want::Events, &rows)
        .unwrap()
        .into_iter()
        .map(|c| c.0)
        .collect();
    assert_eq!(ids, ["/home/a/", "/home/b/"]);
}

#[test]
fn an_address_that_does_not_fit_the_state_is_not_offered() {
    let long = format!("/home/{}/", "a".repeat(ID_MAX));
    let fits = format!("/home/{}/", "b".repeat(ID_MAX - 8));
    let rows = [calendar(&long, ""), calendar(&fits, "")];
    let got = offered(Want::Events, &rows).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].0, fits);
}

#[test]
fn a_huge_listing_keeps_the_first_collections_only() {
    let rows: Vec<String> = (0..ROWS_MAX + 20)
        .map(|n| calendar(&format!("/home/c{n}/"), ""))
        .collect();
    let got = offered(Want::Events, &rows).unwrap();
    assert_eq!(got.len(), ROWS_MAX);
    assert_eq!(got[0].0, "/home/c0/");
}

#[test]
fn an_account_with_only_other_things_has_no_collection() {
    let inbox = "<response><href>/home/inbox/</href><propstat><prop><resourcetype><collection/><C:schedule-inbox/></resourcetype></prop><status>HTTP/1.1 200 OK</status></propstat></response>".to_owned();
    assert_eq!(offered(Want::Events, &[inbox]), Err(Cause::NoCollection));
    assert_eq!(offered(Want::Tasks, &[]), Err(Cause::NoCollection));
}

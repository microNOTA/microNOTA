// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Discovery against Nextcloud's recorded answers (Nextcloud 33, `tests/fixtures/caldav/nextcloud/`): a `308` from the well-known
//! address, the root, the principal, a home with the inbox, the outbox, the trash bin, a read-only calendar and a task list,
//! the 401 and a calendar that was deleted but is still listed.

use super::*;
use crate::connect::conv::Class;
use crate::connect::Problem;

macro_rules! recorded {
    ($name:literal) => {
        include_str!(concat!("../../tests/fixtures/caldav/nextcloud/", $name))
    };
}

const ROOT: &str = recorded!("02-probe_root.body.xml");
const PRINCIPAL: &str = recorded!("04-principal_home.body.xml");
const LISTING: &str = recorded!("05-home_listing.body.xml");
const LISTING_AFTER: &str = recorded!("13-home_listing_after.body.xml");
const CALENDAR: &str = recorded!("08-probe_calendar.body.xml");
const UNAUTHORISED: &str = recorded!("03-unauth_probe.body.xml");
const DELETED: &str = recorded!("83-after_delete_home.body.xml");

const NC: &str = "cloud.example.test";
const HOME: &str = "/remote.php/dav/calendars/user/";

fn address() -> String {
    format!("https://{NC}")
}

fn nextcloud(listing: &str) -> Site {
    Site::new()
        .at(
            NC,
            "0 /.well-known/caldav",
            Reply::Redirect(308, "https://cloud.example.test/remote.php/dav/"),
        )
        .at(NC, "0 /remote.php/dav/", xml(ROOT))
        .at(
            NC,
            "0 /remote.php/dav/principals/users/user/",
            xml(PRINCIPAL),
        )
        .at(NC, &format!("1 {HOME}"), xml(listing))
}

fn offered(run: Run) -> Vec<(String, String, bool, bool)> {
    match run.result {
        Ok(Found::Collections { list, .. }) => list
            .into_iter()
            .map(|c| (c.id, c.name, c.events, c.tasks))
            .collect(),
        other => panic!("not found: {other:?}"),
    }
}

#[test]
fn the_well_known_308_the_root_the_principal_and_the_home_lead_to_the_writable_calendars() {
    let mut site = nextcloud(LISTING);
    let list = offered(discover(&address(), Want::Events, &mut site));
    assert_eq!(
        site.paths(),
        [
            "cloud.example.test 0 /.well-known/caldav",
            "cloud.example.test 0 /remote.php/dav/",
            "cloud.example.test 0 /remote.php/dav/principals/users/user/",
            "cloud.example.test 1 /remote.php/dav/calendars/user/",
        ]
    );
    assert_eq!(
        list,
        [(
            format!("{HOME}personal/"),
            "Personal".to_owned(),
            true,
            false
        )],
        "the read-only birthday calendar, the task list, the inbox, the outbox and the trash bin are not offered"
    );
}

#[test]
fn the_task_list_of_the_same_account_is_the_only_task_collection() {
    let mut site = nextcloud(LISTING);
    let list = offered(discover(&address(), Want::Tasks, &mut site));
    assert_eq!(
        list,
        [(
            format!("{HOME}cal-1/"),
            "Calendar 1".to_owned(),
            false,
            true
        )]
    );
}

#[test]
fn a_calendar_made_with_the_extended_mkcol_is_offered_for_its_kind_only() {
    let mut site = nextcloud(LISTING_AFTER);
    let events = offered(discover(&address(), Want::Events, &mut site));
    let names: Vec<&str> = events.iter().map(|c| c.1.as_str()).collect();
    assert_eq!(names, ["Personal", "NOTA test calendar renamed"]);
    let mut site = nextcloud(LISTING_AFTER);
    let tasks = offered(discover(&address(), Want::Tasks, &mut site));
    let names: Vec<&str> = tasks.iter().map(|c| c.1.as_str()).collect();
    assert_eq!(names, ["Calendar 1", "NOTA test tasks renamed"]);
}

#[test]
fn a_deleted_calendar_that_is_still_listed_is_not_a_calendar() {
    for want in [Want::Events, Want::Tasks] {
        let mut site = nextcloud(DELETED);
        let run = discover(&address(), want, &mut site);
        assert_eq!(run.result, Err(Cause::NoCollection), "{want:?}");
    }
}

#[test]
fn an_address_that_is_a_calendar_is_accepted_directly_and_its_principal_is_not_followed() {
    let path = "/remote.php/dav/calendars/user/nota-t038-cal/";
    let mut site = Site::new().at(NC, &format!("0 {path}"), xml(CALENDAR));
    let list = offered(discover(
        &format!("{}{path}", address()),
        Want::Events,
        &mut site,
    ));
    assert_eq!(
        list,
        [(
            path.to_owned(),
            "NOTA test calendar".to_owned(),
            true,
            false
        )]
    );
    assert_eq!(site.seen.len(), 1);
    let mut site = Site::new().at(NC, &format!("0 {path}"), xml(CALENDAR));
    let run = discover(&format!("{}{path}", address()), Want::Tasks, &mut site);
    assert_eq!(run.result, Err(Cause::NoCollection));
}

#[test]
fn the_401_of_sabre_is_a_wrong_password() {
    let mut site = Site::new().at(
        NC,
        "0 /remote.php/dav/",
        Reply::Xml(401, UNAUTHORISED.to_owned()),
    );
    let run = discover(
        &format!("{}/remote.php/dav/", address()),
        Want::Events,
        &mut site,
    );
    assert_eq!(run.result, Err(Cause::Login));
    assert_eq!(run.failed, [Class::Problem(Problem::Password)]);
}

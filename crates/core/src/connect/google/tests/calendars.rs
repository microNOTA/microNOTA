// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The calendars to choose from.

use super::*;
use crate::connect::conv::Conversation;
use crate::connect::google::calendar::Calendars;
use crate::connect::run::{Fault, Listing};
use crate::connect::Problem;

fn list(net: &mut Google) -> Result<Vec<(String, String)>, Fault> {
    let mut found = Calendars::new(api()).unwrap();
    let hosts = hosts();
    loop {
        match found.step() {
            Step::Send(request) => exchange(&mut found, &hosts, net, &request),
            Step::Failed(Class::TryAgain { .. }) => {}
            Step::Failed(_) | Step::Done => break,
            other => panic!("{other:?}"),
        }
    }
    found
        .lists()
        .map(|l| l.into_iter().map(|c| (c.id, c.name)).collect())
}

const LIST: &str = "/calendar/v3/users/me/calendarList";

#[test]
fn only_calendars_the_user_may_write_to_are_offered_the_primary_first_under_the_users_own_name() {
    let mut net = Google::new().on(
        Verb::Get,
        LIST,
        fixture(200, include_str!("fixtures/calendar_list.json")),
    );
    assert_eq!(
        list(&mut net).unwrap(),
        [
            ("me@example.com".to_owned(), "Personal".to_owned()),
            (
                "team@group.calendar.google.com".to_owned(),
                "Team".to_owned()
            )
        ]
    );
    let sent = &net.sent[0];
    assert_eq!(sent.auth, Auth::Bearer);
    assert_eq!(sent.param("minAccessRole").as_deref(), Some("writer"));
    assert!(sent.param("fields").unwrap().contains("accessRole"));
    assert_eq!(sent.param("pageToken"), None);
}

#[test]
fn deleted_entries_and_entries_without_an_id_or_a_name_are_passed_by_and_pages_are_followed() {
    let first = ok(&json!({
        "items": [
            {"id": "gone", "summary": "Old", "accessRole": "owner", "deleted": true},
            {"id": "w1", "summary": "Work", "accessRole": "writer"},
            {"id": "reader", "summary": "Read only", "accessRole": "freeBusyReader"},
        ],
        "nextPageToken": "next/1",
    }));
    let second = ok(&json!({
        "items": [
            {"id": "p1", "summary": "Home", "accessRole": "owner", "primary": true},
            {"summary": "No id", "accessRole": "owner"},
            {"id": "noname", "accessRole": "owner"},
        ],
    }));
    let mut net = Google::new()
        .on(Verb::Get, "pageToken=", second)
        .on(Verb::Get, LIST, first);
    assert_eq!(
        list(&mut net).unwrap(),
        [
            ("p1".to_owned(), "Home".to_owned()),
            ("w1".to_owned(), "Work".to_owned())
        ]
    );
    assert_eq!(net.sent[1].param("pageToken").as_deref(), Some("next%2F1"));
}

#[test]
fn a_sign_in_that_expired_a_limit_and_an_answer_that_is_no_list_are_faults() {
    let mut net = Google::new().on(Verb::Get, LIST, Reply::Plain(401));
    let fault = list(&mut net).unwrap_err();
    assert_eq!(fault.class, Class::Problem(Problem::Revoked));
    assert_eq!(fault.status, Some(401));

    let mut net = Google::new().on(Verb::Get, LIST, fixture(200, "nope"));
    assert_eq!(
        list(&mut net).unwrap_err().class,
        Class::Problem(Problem::Server)
    );

    // a limit is tried again by the driver, and the list comes
    let mut net = Google::new().then(
        Verb::Get,
        LIST,
        vec![
            throttled(403, 5),
            fixture(200, include_str!("fixtures/calendar_list.json")),
        ],
    );
    assert_eq!(list(&mut net).unwrap().len(), 2);
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The calendars to choose from.

use super::*;
use crate::connect::conv::Conversation;
use crate::connect::graph::calendar::Calendars;
use crate::connect::run::{Fault, Listing};
use crate::connect::Problem;

fn list(net: &mut Graph) -> Result<Vec<(String, String)>, Fault> {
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

#[test]
fn the_pages_own_answer_lists_its_calendar() {
    let mut net = Graph::new().on(
        Verb::Get,
        "/calendars",
        Reply::Json(200, include_str!("fixtures/calendars.json").to_owned()),
    );
    assert_eq!(
        list(&mut net).unwrap(),
        [("AAMkAGI2TGuLAAA=".to_owned(), "Calendar".to_owned())]
    );
    assert_eq!(net.sent[0].path, "/v1.0/me/calendars");
    assert_eq!(net.sent[0].auth, Auth::Bearer);
}

#[test]
fn only_calendars_the_user_may_write_to_are_offered_the_default_first_and_pages_followed() {
    let first = ok(&json!({
        "value": [
            {"id": "ro", "name": "Holidays", "canEdit": false},
            {"id": "w1", "name": "Work", "canEdit": true, "isDefaultCalendar": false},
        ],
        "@odata.nextLink": "https://graph.microsoft.com/v1.0/me/calendars?$skip=2",
    }));
    let second = ok(&json!({
        "value": [
            {"id": "d1", "name": "Calendar", "canEdit": true, "isDefaultCalendar": true},
            {"name": "No id"},
        ],
    }));
    let mut net = Graph::new()
        .on(Verb::Get, "$skip=2", second)
        .on(Verb::Get, "/calendars", first);
    let found = list(&mut net).unwrap();
    assert_eq!(
        found,
        [
            ("d1".to_owned(), "Calendar".to_owned()),
            ("w1".to_owned(), "Work".to_owned())
        ]
    );
}

#[test]
fn a_sign_in_that_expired_and_an_answer_that_is_no_list_are_faults() {
    let mut net = Graph::new().on(Verb::Get, "/calendars", Reply::Plain(401));
    let fault = list(&mut net).unwrap_err();
    assert_eq!(fault.class, Class::Problem(Problem::Revoked));
    assert_eq!(fault.status, Some(401));

    let mut net = Graph::new().on(Verb::Get, "/calendars", Reply::Json(200, "nope".to_owned()));
    assert_eq!(
        list(&mut net).unwrap_err().class,
        Class::Problem(Problem::Server)
    );
}

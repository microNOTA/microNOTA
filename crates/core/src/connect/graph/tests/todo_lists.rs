// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The To Do lists to choose from and rename.

use super::*;
use crate::connect::conv::Conversation;
use crate::connect::graph::todo::Lists;
use crate::connect::run::{Fault, Listing};
use crate::connect::Problem;

fn list(net: &mut Graph) -> Result<Vec<(String, String)>, Fault> {
    let mut found = Lists::new(api()).unwrap();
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
fn the_pages_own_answer_lists_its_list() {
    let mut net = Graph::new().on(
        Verb::Get,
        "/todo/lists/delta",
        Reply::Json(
            200,
            include_str!("fixtures/todo_lists_delta.json").to_owned(),
        ),
    );
    assert_eq!(
        list(&mut net).unwrap(),
        [(
            "AQMkADMwNTcyZjQzLTdkMGItNDdjMy04ZTYwLTJhYmUzNGI5ZD".to_owned(),
            "List1".to_owned()
        )]
    );
    assert_eq!(net.sent[0].path, "/v1.0/me/todo/lists/delta");
    assert_eq!(net.sent[0].auth, Auth::Bearer);
}

#[test]
fn the_default_list_comes_first_flagged_mail_and_removed_lists_are_left_out_and_pages_followed() {
    let first = ok(&json!({
        "value": [
            {"id": "l1", "displayName": "Work", "wellknownListName": "none"},
            {"id": "fl", "displayName": "Flagged Emails", "wellknownListName": "flaggedEmails"},
            {"id": "gone", "@removed": {"reason": "deleted"}},
        ],
        "@odata.nextLink": "https://graph.microsoft.com/v1.0/me/todo/lists/delta?$skiptoken=p2",
    }));
    let second = ok(&json!({
        "value": [
            {"id": "d1", "displayName": "Tasks", "wellknownListName": "defaultList"},
            {"displayName": "No id"},
            {"id": "gone2", "displayName": "Dead", "@removed": {"reason": "deleted"}},
        ],
        "@odata.deltaLink": "https://graph.microsoft.com/v1.0/me/todo/lists/delta?$deltatoken=d",
    }));
    let mut net = Graph::new().on(Verb::Get, "$skiptoken=p2", second).on(
        Verb::Get,
        "/todo/lists/delta",
        first,
    );
    assert_eq!(
        list(&mut net).unwrap(),
        [
            ("d1".to_owned(), "Tasks".to_owned()),
            ("l1".to_owned(), "Work".to_owned())
        ]
    );
}

#[test]
fn a_sign_in_that_expired_and_an_answer_that_is_no_list_are_faults() {
    let mut net = Graph::new().on(Verb::Get, "/todo/lists", Reply::Plain(401));
    let fault = list(&mut net).unwrap_err();
    assert_eq!(fault.class, Class::Problem(Problem::Revoked));
    assert_eq!(fault.status, Some(401));

    let mut net = Graph::new().on(
        Verb::Get,
        "/todo/lists",
        Reply::Json(200, "nope".to_owned()),
    );
    assert_eq!(
        list(&mut net).unwrap_err().class,
        Class::Problem(Problem::Server)
    );
}

#[test]
fn a_throttled_listing_waits_and_goes_on() {
    let mut net = Graph::new().then(
        Verb::Get,
        "/todo/lists/delta",
        vec![
            Reply::Throttled(429, 7),
            ok(&json!({"value": [{"id": "d1", "displayName": "Tasks", "wellknownListName": "defaultList"}]})),
        ],
    );
    assert_eq!(list(&mut net).unwrap().len(), 1);
    assert_eq!(net.sent.len(), 2);
}

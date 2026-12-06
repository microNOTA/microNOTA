// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the page offers of the providers that sign in on their own page follows the build's features: a provider whose
//! feature is off has no button, no client-id form, no route that takes its client app and no sign-in route; CalDAV is there
//! either way. Each test asks `Kind::offered`, so it says "gone" in a product build and "there" in a build with the feature.

use nota_core::connect::Kind;

use super::tests::{assert_redirect, device, group, notice, SAME};
use crate::routes::test_http::{get, post};

const OAUTH: [Kind; 2] = [Kind::Microsoft, Kind::Google];

#[test]
fn only_an_offered_provider_has_a_connect_button_and_a_client_id_form() {
    let shown = group(&device());
    assert!(shown.contains("name=\"kind\" value=\"caldav\""));
    for kind in OAUTH {
        let word = kind.word();
        assert_eq!(
            shown.contains(&format!("name=\"kind\" value=\"{word}\"")),
            kind.offered(),
            "{word}: the button"
        );
        assert_eq!(
            shown.contains(&format!("action=\"/settings/conn/{word}\"")),
            kind.offered(),
            "{word}: the client-id form"
        );
    }
}

#[test]
fn the_group_names_a_provider_that_signs_in_on_its_own_page_only_when_one_is_offered() {
    let shown = group(&device());
    let any = Kind::any_oauth_offered();
    assert_eq!(
        shown.contains("Microsoft"),
        Kind::Microsoft.offered() || any
    );
    assert_eq!(shown.contains("sign-in"), any, "the client-id section");
    assert_eq!(
        shown.contains("name=\"both\""),
        any,
        "one sign-in for both rows"
    );
    assert!(
        any || !shown.contains("Microsoft") && !shown.contains("Google"),
        "a product build says nothing of either: {shown}"
    );
}

#[test]
fn a_client_app_is_taken_only_for_an_offered_provider() {
    for kind in OAUTH {
        let answer = post(
            &device(),
            &format!("/settings/conn/{}", kind.word()),
            SAME,
            "client=an-id",
        );
        if kind.offered() {
            assert_redirect(&answer, &notice("conn-saved"));
        } else {
            assert_eq!(answer.code, 404, "{kind:?}: {}", answer.head);
        }
    }
}

#[test]
fn a_connect_for_a_provider_that_is_not_offered_is_not_now_even_with_the_client_id_known() {
    for kind in OAUTH {
        let fake = device();
        let mut ids = nota_core::connect::ClientIds::default();
        ids.set(kind, "an-id").expect("an id");
        fake.set_client_ids(ids);
        let answer = post(
            &fake,
            "/settings/conn/1/connect",
            SAME,
            &format!("kind={}", kind.word()),
        );
        if kind.offered() {
            assert_eq!(answer.code, 303);
            assert!(
                fake.conn_ops().iter().any(|_| true),
                "{kind:?}: a sign-in was started"
            );
        } else {
            assert_redirect(&answer, &notice("conn-not-now"));
            assert!(fake.conn_ops().is_empty(), "{kind:?}: nothing was started");
        }
    }
}

#[test]
fn the_sign_in_routes_exist_only_when_a_provider_is_offered() {
    let fake = device();
    let any = Kind::any_oauth_offered();
    assert_eq!(get(&fake, "/connect/back").code == 200, any);
    for target in ["/connect/finish", "/connect/paste"] {
        let answer = post(&fake, target, SAME, "state=S&code=C");
        assert_eq!(answer.code != 404, any, "{target}: {}", answer.head);
    }
}

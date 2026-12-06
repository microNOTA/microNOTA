// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The rules the page and the application share for what the CalDAV set-up takes in, and what its types print.

use crate::connect::caldav::Cause;
use crate::connect::{
    address_ok, password_ok, user_ok, Offer, Pick, SetupAsk, SetupStage, SetupView, Slot,
};
use crate::params::{P_CONN_PASS_MAX, P_CONN_URL_MAX, P_CONN_USER_MAX};
use crate::settings::Secret;

#[test]
fn an_address_is_https_short_and_has_no_user_info() {
    for good in [
        "https://dav.example.org",
        "https://dav.example.org/remote.php/dav",
        "HTTPS://dav.example.org:8443/dav/?x=1",
    ] {
        assert!(address_ok(good), "{good}");
    }
    let long = format!("https://{}.example", "a".repeat(P_CONN_URL_MAX));
    for bad in [
        "",
        "dav.example.org",
        "http://dav.example.org",
        "https://",
        "https://anna:secret@dav.example.org",
        "https://anna@dav.example.org/dav",
        "https://dav.example.org/#frag",
        "https://dav .example.org",
        "https://dav.example.org\\x",
        &long,
    ] {
        assert!(!address_ok(bad), "{bad:?}");
    }
    assert!(
        address_ok("https://dav.example.org/a@b"),
        "an @ in the path is not user info"
    );
}

#[test]
fn a_user_and_a_password_are_bounded_and_printable() {
    assert!(user_ok("anna") && user_ok(&"u".repeat(P_CONN_USER_MAX)));
    assert!(!user_ok("") && !user_ok(&"u".repeat(P_CONN_USER_MAX + 1)) && !user_ok("a\nb"));
    assert!(password_ok("pw") && password_ok(&"p".repeat(P_CONN_PASS_MAX)));
    assert!(
        !password_ok("") && !password_ok(&"p".repeat(P_CONN_PASS_MAX + 1)) && !password_ok("a\tb")
    );
}

#[test]
fn what_the_set_up_prints_holds_no_text() {
    let ask = SetupAsk::Probe {
        address: "https://private.example.org".to_owned(),
        user: "anna-private".to_owned(),
        password: Secret::new("PASS-MARK".to_owned()),
    };
    let view = SetupView {
        slot: Slot::Cal,
        address: "https://private.example.org".to_owned(),
        user: "anna-private".to_owned(),
        change: false,
        stage: SetupStage::Offered(Offer {
            names: vec!["Private calendar".to_owned()],
            chosen: None,
            others: Vec::new(),
        }),
    };
    let moved = SetupStage::Moved {
        host: "https://other-private.example.org".to_owned(),
    };
    let shown = format!(
        "{ask:?}{ask:#?}{view:?}{view:#?}{moved:?}{:?}{:?}",
        SetupAsk::Pick(Pick {
            chosen: 1,
            others: vec![2],
            sync: None
        }),
        SetupStage::Failed(Cause::Login),
    );
    for word in ["private", "PASS-MARK", "Private calendar"] {
        assert!(!shown.contains(word), "{word}: {shown}");
    }
}

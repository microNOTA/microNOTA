// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Prices group: the page, the save with its bounds, the reset,
//! the cross-site rule and the data file that carries the prices.

use nota_core::params::{MicroUsd, P_ORG_MODEL, P_TX_MODEL};
use nota_core::settings::SettingsChange;
use nota_core::usage::{Prices, PRICE_TOKENS_MAX, PRICE_TX_MAX};

use crate::backend::WebBackend;
use crate::device::tests::{ts, world, NOW};
use crate::fake::FakeBackend;
use crate::pages::strings;
use crate::routes::test_http::{get, post, Answer};

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const CROSS: &str = "Sec-Fetch-Site: cross-site\r\n";

fn device() -> FakeBackend {
    FakeBackend::new(10)
}

fn group_of(html: &str) -> String {
    let start = html
        .find("<section class=\"card\" id=\"prices\">")
        .expect("the prices group");
    let end = start + html[start..].find("</section>").expect("end of group");
    html[start..end].to_string()
}

fn form(tx: &str, input: &str, output: &str) -> String {
    format!("price_tx={tx}&price_in={input}&price_out={output}")
}

fn assert_redirect(answer: &Answer, location: &str) {
    assert_eq!(answer.code, 303, "{}", answer.head);
    assert_eq!(answer.header("location"), Some(location));
}

fn changed() -> Prices {
    Prices {
        tx: MicroUsd::new(6_000),
        input: MicroUsd::new(100_000),
        output: MicroUsd::new(750_000),
    }
}

#[test]
fn a_device_that_never_saved_prices_shows_the_reference_ones() {
    let fake = device();
    let group = group_of(&get(&fake, "/settings/data").text());
    assert!(group.contains("<h2>Prices</h2>"));
    assert!(group.contains(&strings::PRICES_REFERENCE_IS.replace('\'', "&#39;")));
    for (name, value) in [
        ("price_tx", "0.0045"),
        ("price_in", "0.10"),
        ("price_out", "0.50"),
    ] {
        assert!(
            group.contains(&format!("name=\"{name}\" class=\"price\"")),
            "{name}"
        );
        assert!(group.contains(&format!("value=\"{value}\">")), "{value}");
    }
    assert!(group.contains(&format!(
        "For {P_TX_MODEL}. Reference 0.0045, at most 10.00."
    )));
    assert!(group.contains(&format!(
        "For {P_ORG_MODEL}. Reference 0.10, at most 1000.00."
    )));
    assert!(group.contains("action=\"/settings/prices\""));
    assert!(
        !group.contains("/settings/prices/reset"),
        "nothing to reset to"
    );
    assert!(
        group.contains("estimates"),
        "the group says it is an estimate"
    );
}

#[test]
fn a_save_changes_the_prices_and_the_group_shows_them_with_the_reset() {
    let fake = device();
    let answer = post(
        &fake,
        "/settings/prices",
        SAME,
        &form("0.006", "0.1", "0.75"),
    );
    assert_redirect(&answer, "/settings/data?msg=prices-saved");
    assert_eq!(fake.prices(), changed());

    let page = get(&fake, "/settings/data?msg=prices-saved").text();
    assert!(page.contains(strings::NOTICE_PRICES_SAVED));
    let group = group_of(&page);
    assert!(group.contains(strings::PRICES_CHANGED));
    assert!(group.contains("value=\"0.006\">"));
    assert!(group.contains("value=\"0.10\">"));
    assert!(group.contains("value=\"0.75\">"));
    assert!(group.contains("action=\"/settings/prices/reset\""));
}

#[test]
fn the_reset_goes_back_to_the_reference() {
    let fake = device();
    fake.change(SettingsChange::Prices(changed()));
    let answer = post(&fake, "/settings/prices/reset", SAME, "");
    assert_redirect(&answer, "/settings/data?msg=prices-reset");
    assert_eq!(fake.prices(), Prices::REFERENCE);
    let page = get(&fake, "/settings/data?msg=prices-reset").text();
    assert!(page.contains(strings::NOTICE_PRICES_RESET));
    assert!(!group_of(&page).contains("/settings/prices/reset"));
}

fn refused(fake: &FakeBackend, fields: &str) -> (Answer, String) {
    let answer = post(fake, "/settings/prices", SAME, fields);
    let text = answer.text();
    (answer, text)
}

#[test]
fn a_refused_price_saves_nothing_and_says_why_with_the_form_as_typed() {
    for (fields, words) in [
        (
            form("", "0.10", "0.50"),
            "Not saved: the transcription price: enter a price in US dollars",
        ),
        (
            form("abc", "0.10", "0.50"),
            "Not saved: the transcription price: a price is a plain number",
        ),
        (
            form("0.0045", "-1", "0.50"),
            "Not saved: the input-token price: a price is a plain number",
        ),
        (
            form("0.0045", "0.10", "0"),
            "Not saved: the output-token price: the price must be greater than 0",
        ),
        (
            form("0.0045", "0.1234567", "0.50"),
            "Not saved: the input-token price: a price has at most 6 decimal places",
        ),
        (
            form("10.01", "0.10", "0.50"),
            "Not saved: the transcription price: the price must be at most 10.00 US dollars",
        ),
        (
            form("0.0045", "0.10", "1000.01"),
            "Not saved: the output-token price: the price must be at most 1000.00 US dollars",
        ),
    ] {
        let fake = device();
        let (answer, page) = refused(&fake, &fields);
        assert_eq!(answer.code, 400, "{fields}");
        assert!(page.contains(words), "{fields}: {page}");
        assert_eq!(fake.prices(), Prices::REFERENCE, "{fields}");
        // the other values come back as typed
        let group = group_of(&page);
        for typed in fields
            .split('&')
            .map(|f| f.split('=').nth(1).unwrap_or_default())
        {
            assert!(group.contains(&format!("value=\"{typed}\"")), "{typed}");
        }
    }
}

#[test]
fn the_bounds_are_accepted_and_a_field_that_is_missing_is_refused() {
    let fake = device();
    let max = format!("{}", PRICE_TX_MAX.get() / 1_000_000);
    let top = format!("{}", PRICE_TOKENS_MAX.get() / 1_000_000);
    let answer = post(
        &fake,
        "/settings/prices",
        SAME,
        &form(&max, &top, "0.000001"),
    );
    assert_redirect(&answer, "/settings/data?msg=prices-saved");
    assert_eq!(
        fake.prices(),
        Prices {
            tx: PRICE_TX_MAX,
            input: PRICE_TOKENS_MAX,
            output: MicroUsd::new(1),
        }
    );
    let (answer, _) = refused(&fake, "price_tx=0.01&price_in=0.1");
    assert_eq!(answer.code, 400, "no output price");
    assert_eq!(fake.prices().output, MicroUsd::new(1));
}

#[test]
fn a_device_that_cannot_write_answers_not_saved() {
    let fake = device();
    fake.set_change_fails(true);
    let answer = post(
        &fake,
        "/settings/prices",
        SAME,
        &form("0.006", "0.1", "0.75"),
    );
    assert_redirect(&answer, "/settings/data?msg=not-saved");
    assert_eq!(fake.prices(), Prices::REFERENCE);
    fake.set_change_fails(false);
    fake.change(SettingsChange::Prices(changed()));
    fake.set_change_fails(true);
    let answer = post(&fake, "/settings/prices/reset", SAME, "");
    assert_redirect(&answer, "/settings/data?msg=not-saved");
    assert_eq!(fake.prices(), changed());
}

/// Every state-changing request of the group passes `may_change`.
#[test]
fn every_post_of_the_group_takes_the_cross_site_rule_first() {
    let posts = [
        ("/settings/prices", form("1", "1", "1")),
        ("/settings/prices/reset", String::new()),
    ];
    for (target, fields) in &posts {
        for header in [
            CROSS,
            "Sec-Fetch-Site: same-site\r\n",
            "Origin: http://evil.example\r\n",
            "Referer: http://evil.example/page\r\n",
        ] {
            let fake = device();
            fake.change(SettingsChange::Prices(changed()));
            let answer = post(&fake, target, header, fields);
            assert_eq!(answer.code, 403, "{target} {header}");
            assert_eq!(fake.prices(), changed(), "{target} {header}");
        }
    }
}

#[test]
fn the_posts_of_the_group_take_no_get() {
    let fake = device();
    for target in ["/settings/prices", "/settings/prices/reset"] {
        let answer = get(&fake, target);
        assert_eq!(answer.code, 405, "{target}");
        assert_eq!(answer.header("allow"), Some("POST"));
    }
}

#[test]
fn the_data_file_carries_the_prices_in_force() {
    let fake = device();
    fake.set_api_agenda(Some(world().agenda), Some(ts(NOW)));
    let text = |fake: &FakeBackend| {
        String::from_utf8(fake.export_front().expect("a front")).expect("utf-8")
    };
    assert!(text(&fake).contains("\"prices\":{\"tx\":4500,\"in\":100000,\"out\":500000}"));
    fake.change(SettingsChange::Prices(changed()));
    assert!(
        text(&fake).contains("\"prices\":{\"tx\":6000,\"in\":100000,\"out\":750000}"),
        "{}",
        text(&fake)
    );
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::connect::oauth::{pasted, PasteError, PASTE_MAX};
use crate::connect::Back;

const STATE: &str = "AbCdEfGhIjKlMnOpQrStUv.nota.local";

fn code_of(back: Back) -> String {
    match back {
        Back::Code(code) => code.expose().clone(),
        Back::Error(word) => panic!("an error: {word}"),
    }
}

#[test]
fn the_forwarding_pages_address_and_the_devices_address_give_the_same_answer() {
    for text in [
        format!("https://micronota.io/connect/?code=4%2F0AbC-d_e&state={STATE}"),
        format!("http://nota.local/connect/back?state={STATE}&code=4%2F0AbC-d_e"),
        format!("  http://192.168.1.7/connect/back?code=4%2F0AbC-d_e&state={STATE}#frag\n"),
        format!("?code=4%2F0AbC-d_e&state={STATE}"),
        format!("code=4%2F0AbC-d_e&state={STATE}&scope=email+profile"),
    ] {
        let found = pasted(&text).unwrap_or_else(|e| panic!("{text}: {e:?}"));
        assert_eq!(found.state, STATE, "{text}");
        assert_eq!(code_of(found.back), "4/0AbC-d_e", "{text}");
    }
}

#[test]
fn a_plus_is_a_plus_and_a_percent_is_decoded_once() {
    let found = pasted(&format!("?code=a+b%2525&state={STATE}")).unwrap();
    assert_eq!(code_of(found.back), "a+b%25");
}

#[test]
fn the_providers_error_is_read_without_a_code() {
    let found = pasted(&format!(
        "https://micronota.io/connect/?error=access_denied&error_description=x&state={STATE}"
    ))
    .unwrap();
    assert_eq!(found.state, STATE);
    assert_eq!(found.back, Back::Error("access_denied".to_owned()));
}

#[test]
fn an_address_that_is_not_a_sign_in_is_refused() {
    let cases: [(&str, PasteError); 12] = [
        ("", PasteError::Size),
        ("   ", PasteError::Size),
        ("https://micronota.io/connect/", PasteError::Query),
        ("hello", PasteError::Query),
        ("https://x/?code=a", PasteError::State),
        ("https://x/?state=s", PasteError::Answer),
        ("https://x/?state=s&code=", PasteError::Answer),
        ("https://x/?state=&code=a", PasteError::State),
        ("https://x/?state=s&code=a&error=e", PasteError::Answer),
        ("https://x/?state=s&state=t&code=a", PasteError::Query),
        ("https://x/?state=s&code=a%2", PasteError::Query),
        ("https://x/?state=s&code=a%00b", PasteError::Query),
    ];
    for (text, why) in cases {
        assert_eq!(pasted(text).err(), Some(why), "{text:?}");
    }
}

#[test]
fn a_huge_address_or_a_huge_state_is_refused() {
    let long = format!("?state=s&code={}", "a".repeat(PASTE_MAX));
    assert_eq!(pasted(&long).err(), Some(PasteError::Size));
    let code = "a".repeat(PASTE_MAX - 100);
    assert!(pasted(&format!("?state=s&code={code}")).is_ok());
    let state = "s".repeat(129);
    assert_eq!(
        pasted(&format!("?state={state}&code=a")).err(),
        Some(PasteError::Query)
    );
}

#[test]
fn a_fragment_is_not_read() {
    assert_eq!(
        pasted("https://x/#?state=s&code=a").err(),
        Some(PasteError::Query)
    );
}

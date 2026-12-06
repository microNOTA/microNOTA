// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The card secret, its keys and its code are never shown by `Debug` or an error. The recovery text is the one place the code appears, once, on the page.

use super::{hex, test_secret};
use crate::cardcrypt::{CardClass, CardKeys, CardSecret, Header, RecoveryError};

fn assert_hidden(what: &str, text: &str) {
    let secret = test_secret();
    let code = secret.recovery_text();
    let keys = secret.keys();
    let pieces = [
        hex(secret.expose()),
        format!("{:?}", secret.expose()),
        hex(keys.data_key()),
        hex(keys.tweak_key()),
        format!("{:?}", keys.data_key()),
        code.clone(),
        code.replace('-', ""),
        "185G".into(),
        "E209".into(),
    ];
    for piece in pieces {
        assert!(!text.contains(&piece), "{what} shows {piece:?}: {text}");
    }
}

#[test]
fn nothing_prints_the_secret_the_keys_or_the_code() {
    let secret = test_secret();
    let keys: CardKeys = secret.keys();
    let header = Header::new(1_000_000, &secret);
    let class = CardClass::Ours(header.clone());
    let errors = [
        RecoveryError::Length,
        RecoveryError::Symbol,
        RecoveryError::Padding,
        RecoveryError::Check,
    ];
    for (what, text) in [
        ("the secret", format!("{secret:?} {secret:#?}")),
        ("the keys", format!("{keys:?} {keys:#?}")),
        ("the header", format!("{header:?} {header:#?}")),
        ("the class", format!("{class:?} {class:#?}")),
        (
            "a list of secrets",
            format!("{:?}", vec![secret.clone(), secret.clone()]),
        ),
        ("the errors", format!("{errors:?}")),
        (
            "the error texts",
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" "),
        ),
    ] {
        assert_hidden(what, &text);
    }
}

#[test]
fn an_error_never_echoes_the_typed_text() {
    let typed = "ABCD-EFGH-JKMN-PQRS-TVWX-YZ01-23U";
    let Err(e) = CardSecret::from_recovery_text(typed) else {
        unreachable!("a U is not a symbol");
    };
    for part in ["ABCD", "EFGH", "23U", "JKMN"] {
        assert!(!format!("{e:?} {e}").contains(part));
    }
}

#[test]
fn the_card_never_holds_the_secret_in_its_header() {
    let secret = test_secret();
    let sector = Header::new(1_000_000, &secret).encode();
    assert!(!sector.windows(16).any(|w| w == secret.expose()));
    assert!(!sector.windows(16).any(|w| w == secret.keys().data_key()));
    assert!(!sector.windows(16).any(|w| w == secret.keys().tweak_key()));
}

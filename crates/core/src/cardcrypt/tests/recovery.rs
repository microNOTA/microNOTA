// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The recovery code and the keys. The code vectors come from an independent Python implementation of
//! the format (Crockford symbols, CRC-5 x^5 + x^2 + 1 start 31), the key vectors from Python's `hmac`.

use super::{hex, test_secret};
use crate::cardcrypt::{CardSecret, RecoveryError, RECOVERY_SYMBOLS};

fn secret_of(hex_text: &str) -> CardSecret {
    CardSecret::from_bytes(super::unhex(hex_text).try_into().unwrap_or_default())
}

#[test]
fn the_code_is_27_symbols_in_groups_of_four() {
    let text = test_secret().recovery_text();
    assert_eq!(text, "000G-40R4-0M30-E209-185G-R38E-1W0");
    assert_eq!(text.replace('-', "").len(), RECOVERY_SYMBOLS);
    let groups: Vec<usize> = text.split('-').map(str::len).collect();
    assert_eq!(groups, [4, 4, 4, 4, 4, 4, 3]);
}

#[test]
fn codes_match_the_independent_implementation() {
    for (bytes, code) in [
        (
            "00000000000000000000000000000000",
            "0000-0000-0000-0000-0000-0000-00R",
        ),
        (
            "ffffffffffffffffffffffffffffffff",
            "ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZWA",
        ),
        (
            "0123456789abcdeffedcba9876543210",
            "04HM-ASW9-NF6Y-ZZPW-QAC7-CN1J-20Z",
        ),
    ] {
        let secret = secret_of(bytes);
        assert_eq!(secret.recovery_text(), code);
        assert_eq!(CardSecret::from_recovery_text(code), Ok(secret));
    }
}

#[test]
fn reading_accepts_crockfords_variants() {
    let want = test_secret();
    for typed in [
        "000g-40r4-0m30-e209-185g-r38e-1w0",
        "000G 40R4 0M30 E209 185G R38E 1W0",
        "000G40R40M30E209185GR38E1W0",
        "OO0G-4OR4-OM3O-E2O9-I85G-R38E-lW0",
        "  000G-40R4-0M30-E209-185G-R38E-1W0\n",
    ] {
        assert_eq!(
            CardSecret::from_recovery_text(typed),
            Ok(want.clone()),
            "{typed:?}"
        );
    }
}

#[test]
fn every_single_mistyped_symbol_is_refused() {
    let text = test_secret().recovery_text().replace('-', "");
    let alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    for at in 0..text.len() {
        for c in alphabet.chars() {
            let mut typed: Vec<char> = text.chars().collect();
            if typed[at] == c {
                continue;
            }
            typed[at] = c;
            let typed: String = typed.into_iter().collect();
            assert!(
                CardSecret::from_recovery_text(&typed).is_err(),
                "symbol {at} -> {c} was accepted"
            );
        }
    }
}

#[test]
fn most_swapped_neighbours_are_refused() {
    let text = test_secret().recovery_text().replace('-', "");
    let (mut tried, mut refused) = (0, 0);
    for at in 0..text.len() - 1 {
        let mut typed: Vec<char> = text.chars().collect();
        if typed[at] == typed[at + 1] {
            continue;
        }
        typed.swap(at, at + 1);
        tried += 1;
        refused +=
            usize::from(CardSecret::from_recovery_text(&typed.iter().collect::<String>()).is_err());
    }
    assert!(refused * 10 >= tried * 9, "{refused} of {tried}");
}

#[test]
fn the_wrong_length_symbol_or_padding_is_named() {
    let ok = test_secret().recovery_text();
    assert_eq!(
        CardSecret::from_recovery_text(""),
        Err(RecoveryError::Length)
    );
    assert_eq!(
        CardSecret::from_recovery_text(&ok[..ok.len() - 1]),
        Err(RecoveryError::Length)
    );
    assert_eq!(
        CardSecret::from_recovery_text(&format!("{ok}0")),
        Err(RecoveryError::Length)
    );
    assert_eq!(
        CardSecret::from_recovery_text(&"0".repeat(500)),
        Err(RecoveryError::Length)
    );
    assert_eq!(
        CardSecret::from_recovery_text(&ok.replace('G', "U")),
        Err(RecoveryError::Symbol)
    );
    assert_eq!(
        CardSecret::from_recovery_text(&ok.replace('G', "é")),
        Err(RecoveryError::Symbol)
    );
    // The 26th symbol carries two spare bits; "1" there is nonzero padding whatever the check says.
    let code = "0000-0000-0000-0000-0000-0000-01";
    assert_eq!(
        CardSecret::from_recovery_text(&format!("{code}0")),
        Err(RecoveryError::Padding)
    );
}

#[test]
fn the_last_characters_can_be_confirmed() {
    let s = test_secret();
    assert!(s.tail_matches("1W0", 3));
    assert!(s.tail_matches("1w0", 3));
    assert!(s.tail_matches("8E-1W0", 5));
    assert!(
        s.tail_matches(&s.recovery_text(), 99),
        "capped at the whole code"
    );
    assert!(!s.tail_matches("1W1", 3));
    assert!(!s.tail_matches("1W0", 4));
    assert!(!s.tail_matches("W0", 3));
    assert!(!s.tail_matches("1W0", 0));
    assert!(!s.tail_matches("", 0));
    assert!(!s.tail_matches("1W0U", 3));
}

#[test]
fn keys_and_check_follow_the_plan_labels() {
    let s = test_secret();
    let keys = s.keys();
    assert_eq!(hex(keys.data_key()), "59f2e2196a46feff38f930f90d17eacf");
    assert_eq!(hex(keys.tweak_key()), "1cf89beba93d207353a5ecaf120d0783");
    assert_eq!(hex(&s.key_check()), "5a326360c84493189b7da5bbaf7b175d");
}

#[test]
fn another_secret_gives_other_keys_and_a_other_check() {
    let (a, b) = (test_secret(), CardSecret::from_bytes([9; 16]));
    assert_ne!(a.keys().data_key(), b.keys().data_key());
    assert_ne!(a.keys().tweak_key(), b.keys().tweak_key());
    assert_ne!(a.key_check(), b.key_check());
    assert_ne!(a, b);
    assert_eq!(a, a.clone());
}

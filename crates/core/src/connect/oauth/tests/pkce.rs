// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::counting;
use crate::connect::oauth::Pkce;
use crate::params::K_SIGN_VERIFIER;

/// RFC 7636, appendix B.
const OCTETS: [u8; 32] = [
    116, 24, 223, 180, 151, 153, 224, 37, 79, 250, 96, 125, 216, 173, 187, 186, 22, 212, 37, 77,
    105, 214, 191, 240, 91, 88, 5, 88, 83, 132, 141, 121,
];

#[test]
fn the_challenge_is_the_rfc_7636_appendix_b_vector() {
    let pkce = Pkce::from_bytes(OCTETS);
    assert_eq!(
        pkce.verifier(),
        "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"
    );
    assert_eq!(
        pkce.challenge(),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
}

#[test]
fn a_new_verifier_is_43_url_characters_from_the_source_and_never_the_same() {
    let mut random = counting(1);
    let a = Pkce::new(&mut random);
    let b = Pkce::new(&mut random);
    for pkce in [&a, &b] {
        assert_eq!(pkce.verifier().len(), 43);
        assert!(pkce
            .verifier()
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'));
        assert_eq!(pkce.challenge().len(), 43);
    }
    assert_ne!(a.verifier(), b.verifier());
    assert_ne!(a.challenge(), b.challenge());
}

#[test]
fn it_draws_only_the_words_it_needs() {
    let mut drawn = 0;
    let mut random = || {
        drawn += 1;
        drawn
    };
    Pkce::new(&mut random);
    assert_eq!(drawn as usize, K_SIGN_VERIFIER / 8);
}

#[test]
fn it_prints_nothing_of_the_verifier() {
    let pkce = Pkce::from_bytes(OCTETS);
    assert_eq!(format!("{pkce:?}"), "Pkce(***)");
}

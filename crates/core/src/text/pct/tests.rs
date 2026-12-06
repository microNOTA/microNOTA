// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Percent-coding of hrefs: the hrefs of Radicale's recorded answers, the bad escapes, the bound, and round trips.

use proptest::prelude::*;

use super::*;

fn decoded(s: &str) -> Result<String, Error> {
    decode(s, 512)
}

#[test]
fn an_href_without_escapes_is_unchanged() {
    assert_eq!(decoded("/user/calendar/"), Ok("/user/calendar/".to_owned()));
    assert_eq!(decoded(""), Ok(String::new()));
    assert_eq!(decoded("a+b"), Ok("a+b".to_owned()));
}

#[test]
fn the_href_radicale_sent_for_a_file_with_a_space_and_an_accent() {
    assert_eq!(
        decoded("/user/calendar/caf%C3%A9%20x.ics"),
        Ok("/user/calendar/café x.ics".to_owned())
    );
    assert_eq!(decoded("%c3%a9"), Ok("é".to_owned()));
    assert_eq!(decoded("%F0%9F%98%80"), Ok("😀".to_owned()));
}

#[test]
fn a_bad_escape_is_an_error_not_a_literal() {
    for bad in ["%", "%4", "%4G", "%G4", "a%zz", "100%", "%%41"] {
        assert_eq!(decoded(bad), Err(Error::BadEscape), "{bad}");
    }
}

#[test]
fn control_characters_never_get_through() {
    for bad in ["a%00b", "%0A", "%0d%0a", "%1F", "%7f", "a\nb", "\t"] {
        assert_eq!(decoded(bad), Err(Error::BadEscape), "{bad:?}");
    }
    assert_eq!(decoded("%20"), Ok(" ".to_owned()));
}

#[test]
fn bytes_that_are_not_utf8_are_an_error() {
    for bad in ["%FF", "%C3", "%C3%28", "%E2%82", "%80"] {
        assert_eq!(decoded(bad), Err(Error::BadUtf8), "{bad}");
    }
}

#[test]
fn the_bound_is_on_the_decoded_length() {
    assert_eq!(decode("%41%41%41", 3), Ok("AAA".to_owned()));
    assert_eq!(decode("%41%41%41", 2), Err(Error::TooLong));
    assert_eq!(decode("abc", 3), Ok("abc".to_owned()));
    assert_eq!(decode("abcd", 3), Err(Error::TooLong));
    assert_eq!(decode("", 0), Ok(String::new()));
    assert_eq!(decode("a", 0), Err(Error::TooLong));
}

#[test]
fn two_hrefs_are_the_same_when_their_decodings_are() {
    assert!(eq_decoded("/a/b.ics", "/a/b.ics"));
    assert!(eq_decoded("/a/caf%C3%A9.ics", "/a/café.ics"));
    assert!(eq_decoded("/a/%7Eme", "/a/~me"));
    assert!(eq_decoded("/a/%7eme", "/a/%7Eme"));
    assert!(!eq_decoded("/a/b.ics", "/a/b.ics/"));
    assert!(!eq_decoded("/a/b", "/a/B"));
    assert!(!eq_decoded("/a/%2F", "/a/b"));
    assert!(eq_decoded("", ""));
    assert!(!eq_decoded("", "a"));
    assert!(!eq_decoded("a", ""));
    // a bad escape is no resource: not even equal to itself
    assert!(!eq_decoded("/a/%zz", "/a/%zz"));
    assert!(!eq_decoded("/a/%", "/a/%"));
}

#[test]
fn encoding_keeps_the_unreserved_and_escapes_the_rest_in_capitals() {
    let mut path = String::new();
    encode_path("/user/calendar/café x&y+z.ics", &mut path);
    assert_eq!(path, "/user/calendar/caf%C3%A9%20x%26y%2Bz.ics");
    let mut segment = String::new();
    encode_segment("a/b c~d_e-f.g", &mut segment);
    assert_eq!(segment, "a%2Fb%20c~d_e-f.g");
    let mut appended = String::from("/x/");
    encode_segment("uid@example.test", &mut appended);
    assert_eq!(appended, "/x/uid%40example.test");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn what_is_encoded_decodes_to_itself(s in "[^\\x00-\\x1f\\x7f]{0,60}") {
        let mut path = String::new();
        encode_path(&s, &mut path);
        prop_assert_eq!(decode(&path, 1_000), Ok(s.clone()));
        let mut segment = String::new();
        encode_segment(&s, &mut segment);
        prop_assert!(!segment.contains('/'));
        prop_assert_eq!(decode(&segment, 1_000), Ok(s.clone()));
    }

    #[test]
    fn nothing_makes_it_panic_and_the_bound_holds(s in "\\PC{0,40}|[%0-9a-fA-F]{0,40}", max in 0usize..50) {
        if let Ok(out) = decode(&s, max) {
            prop_assert!(out.len() <= max);
            prop_assert!(!out.bytes().any(is_control));
        }
        if decode(&s, usize::MAX).is_ok() {
            prop_assert!(eq_decoded(&s, &s));
        }
    }
}

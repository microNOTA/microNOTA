// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `OwnerKey::parse` and `OwnerKey::from_fields` never panic on text or bytes from outside, whatever the shape,
//! and a text that is a key reads back as the same key.

use crate::update::image::KEY_FIELDS_LEN;
use crate::update::keys::OwnerKey;
use proptest::prelude::*;

const KEY: &str = include_str!("../../../tests/fixtures/sig/standin.pub.pem");

proptest! {
    #[test]
    fn arbitrary_text_is_a_key_or_refused_never_a_panic(text in ".{0,1200}") {
        let _ = OwnerKey::parse(&text);
    }

    #[test]
    fn a_key_with_edits_and_cuts_is_refused_or_the_same_key_never_a_panic(
        edits in proptest::collection::vec((0..KEY.len(), 0x20u8..0x7f), 0..5),
        cut in 0..=KEY.len(),
        tail in "[A-Za-z0-9+/=\\n -]{0,80}",
    ) {
        let mut bytes = KEY.as_bytes()[..cut].to_vec();
        for (at, byte) in edits {
            if let Some(slot) = bytes.get_mut(at) {
                *slot = byte;
            }
        }
        bytes.extend_from_slice(tail.as_bytes());
        let text = String::from_utf8_lossy(&bytes);
        if let Ok(key) = OwnerKey::parse(&text) {
            prop_assert_eq!(OwnerKey::parse(&key.pem()), Ok(key));
        }
    }

    #[test]
    fn arbitrary_stored_bytes_are_a_key_or_none_never_a_panic(
        bytes in proptest::collection::vec(any::<u8>(), 0..1000),
    ) {
        let _ = OwnerKey::from_fields(&bytes);
        let mut fields = [0u8; KEY_FIELDS_LEN];
        for (to, from) in fields.iter_mut().zip(&bytes) {
            *to = *from;
        }
        prop_assert_eq!(OwnerKey::from_fields(&fields), None);
    }
}

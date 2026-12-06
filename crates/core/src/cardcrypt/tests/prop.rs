// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The parsers of outside bytes never panic; XTS and the code round-trip.

use super::SoftAes;
use crate::cardcrypt::{classify, CardSecret, Header, Xts};
use proptest::prelude::*;

proptest! {
    #[test]
    fn classify_and_parse_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..1100), check in any::<[u8; 16]>()) {
        let _ = classify(&bytes, Some(&check));
        let _ = classify(&bytes, None);
        let _ = Header::parse(&bytes);
    }

    #[test]
    fn a_flipped_header_bit_is_never_taken_for_ours_unless_it_leaves_it_valid(secret in any::<[u8; 16]>(), at in 0usize..512, bit in 0u8..8) {
        let secret = CardSecret::from_bytes(secret);
        let good = Header::new(1 << 24, &secret);
        let mut sector = good.encode();
        sector[at] ^= 1 << bit;
        // A CRC-32 catches every single-bit flip: the header never parses to something else.
        prop_assert!(Header::parse(&sector).is_err());
        let class = classify(&sector, Some(&secret.key_check()));
        prop_assert!(!matches!(class, crate::cardcrypt::CardClass::Ours(_) | crate::cardcrypt::CardClass::AnotherDevice(_)));
    }

    #[test]
    fn typed_text_never_panics_and_a_code_reads_back(text in ".{0,80}", bytes in any::<[u8; 16]>()) {
        let _ = CardSecret::from_recovery_text(&text);
        let secret = CardSecret::from_bytes(bytes);
        let _ = secret.tail_matches(&text, 3);
        prop_assert_eq!(CardSecret::from_recovery_text(&secret.recovery_text()), Ok(secret));
    }

    #[test]
    fn xts_round_trips_any_sector(bytes in any::<[u8; 16]>(), number in any::<u64>(), blocks in 1usize..40, fill in any::<u8>()) {
        let x = Xts::<SoftAes>::new(&CardSecret::from_bytes(bytes).keys());
        let plain: Vec<u8> = (0..blocks * 16).map(|i| (i as u8).wrapping_mul(fill | 1)).collect();
        let mut data = plain.clone();
        prop_assert!(x.encrypt_sector(number, &mut data).is_ok());
        prop_assert!(x.decrypt_sector(number, &mut data).is_ok());
        prop_assert_eq!(data, plain);
    }

    #[test]
    fn xts_with_any_length_never_panics(bytes in any::<[u8; 16]>(), data in proptest::collection::vec(any::<u8>(), 0..700), number in any::<u64>()) {
        let x = Xts::<SoftAes>::new(&CardSecret::from_bytes(bytes).keys());
        let mut a = data.clone();
        let mut b = data;
        let _ = x.encrypt_sector(number, &mut a);
        let _ = x.decrypt_run(number, &mut b);
    }
}

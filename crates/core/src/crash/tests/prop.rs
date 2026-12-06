// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The blob read back is outside bytes; it never panics and a record reads back equal.

use super::{record, seal};
use crate::crash::{Location, Reason, Record, Records, BLOB_MAX, KEEP, PCS_MAX};
use crate::time::UnixSecs;
use proptest::prelude::*;

fn reason() -> impl Strategy<Value = Reason> {
    prop_oneof![
        Just(Reason::Panic),
        any::<u8>().prop_map(Reason::Exception),
        Just(Reason::IntWdt),
        Just(Reason::TaskWdt),
        Just(Reason::Wdt),
        Just(Reason::Brownout),
    ]
}

fn any_record() -> impl Strategy<Value = Record> {
    (
        proptest::option::of(any::<i64>()),
        ".{0,60}",
        reason(),
        proptest::option::of((".{0,80}", any::<u32>())),
        proptest::collection::vec(any::<u32>(), 0..40),
        proptest::collection::vec(0x4200_0000u32..0x4400_0000, 0..40),
    )
        .prop_map(|(utc, version, reason, location, noise, code)| {
            let pcs: Vec<u32> = noise.into_iter().chain(code).collect();
            Record::new(
                utc.map(UnixSecs::new),
                &version,
                reason,
                location.map(|(file, line)| Location::new(&file, line)),
                &pcs,
            )
        })
}

proptest! {
    #[test]
    fn any_bytes_are_records_or_an_error(bytes in proptest::collection::vec(any::<u8>(), 0..1000)) {
        let _ = Records::decode(&bytes);
    }

    #[test]
    fn a_sealed_body_with_our_header_never_panics(count in 0u8..8, body in proptest::collection::vec(any::<u8>(), 0..900)) {
        let mut bytes = vec![b'C', b'R', 1, count];
        bytes.extend_from_slice(&body);
        let _ = Records::decode(&seal(bytes));
    }

    #[test]
    fn a_body_cut_or_stretched_anywhere_never_panics(cut in 0usize..200, extra in proptest::collection::vec(any::<u8>(), 0..40)) {
        let mut body = Records::new();
        for i in 0..3 {
            body.push(record(i));
        }
        let good = body.encode();
        let end = good.len() - 4;
        let mut shorter = good[..end.saturating_sub(cut)].to_vec();
        let _ = Records::decode(&seal(shorter.clone()));
        shorter.extend_from_slice(&extra);
        let _ = Records::decode(&seal(shorter));
    }

    #[test]
    fn records_made_from_anything_read_back_equal_within_the_bounds(list in proptest::collection::vec(any_record(), 0..9)) {
        let mut all = Records::new();
        for record in list {
            prop_assert!(record.pcs().len() <= PCS_MAX);
            all.push(record);
        }
        prop_assert!(all.len() <= KEEP);
        let bytes = all.encode();
        prop_assert!(bytes.len() <= BLOB_MAX);
        prop_assert_eq!(Records::decode(&bytes), Ok(all));
    }

    #[test]
    fn a_flipped_bit_is_never_taken_for_records(list in proptest::collection::vec(any_record(), 1..6), at in any::<prop::sample::Index>(), bit in 0u8..8) {
        let mut all = Records::new();
        for record in list {
            all.push(record);
        }
        let mut bytes = all.encode();
        let i = at.index(bytes.len());
        bytes[i] ^= 1 << bit;
        // A CRC-32 catches every single-bit flip.
        prop_assert!(Records::decode(&bytes).is_err());
    }

    #[test]
    fn the_fields_of_any_record_are_five_plain_pairs(record in any_record()) {
        let fields = record.fields();
        prop_assert_eq!(fields.split(',').count(), 5);
        prop_assert!(fields.chars().all(|c| c.is_ascii_alphanumeric() || "=:,._/+-?".contains(c)), "{}", fields);
    }
}

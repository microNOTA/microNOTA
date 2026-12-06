// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Every parser of outside bytes returns an error and never panics; the version order is total.

use super::build::Build;
use crate::update::image::{inspect, Descriptor, SigBlock};
use crate::update::version::{Version, VersionError};
use proptest::prelude::*;

fn version() -> impl Strategy<Value = Version> {
    let ident = prop_oneof![
        (0u64..40).prop_map(|n| n.to_string()),
        "[a-z-][a-z0-9-]{0,4}"
    ];
    (
        0u32..4,
        0u32..4,
        0u32..4,
        proptest::collection::vec(ident, 0..4),
    )
        .prop_map(|(a, b, c, pre)| {
            let text = if pre.is_empty() {
                format!("{a}.{b}.{c}")
            } else {
                format!("{a}.{b}.{c}-{}", pre.join("."))
            };
            Version::parse(&text).expect("the strategy makes valid versions")
        })
}

proptest! {
    #[test]
    fn the_version_order_is_total_and_consistent(a in version(), b in version(), c in version()) {
        prop_assert_eq!(a.cmp(&b), b.cmp(&a).reverse());
        prop_assert_eq!(a.cmp(&b) == std::cmp::Ordering::Equal, a == b);
        if a <= b && b <= c {
            prop_assert!(a <= c);
        }
    }

    #[test]
    fn a_pre_release_is_older_than_its_release(v in version()) {
        let release = Version::new(v.major, v.minor, v.patch);
        if v.is_prerelease() {
            prop_assert!(v < release);
        } else {
            prop_assert_eq!(v, release);
        }
    }

    #[test]
    fn a_version_reads_back_from_its_text(v in version()) {
        prop_assert_eq!(Version::parse(&v.to_string()), Ok(v));
    }

    #[test]
    fn any_text_parses_or_names_why(text in ".{0,100}") {
        let _: Result<Version, VersionError> = Version::parse(&text);
        let _ = Version::parse_tag(&text);
    }

    #[test]
    fn any_bytes_are_an_error_not_a_panic(bytes in proptest::collection::vec(any::<u8>(), 0..9000)) {
        prop_assert!(inspect(bytes.as_slice()).is_err());
        let _ = Descriptor::parse(&bytes);
        if let Some(block) = bytes.get(..1216).and_then(|b| <&[u8; 1216]>::try_from(b).ok()) {
            let _ = SigBlock::parse(block);
        }
    }

    #[test]
    fn a_good_image_with_bytes_changed_or_cut_never_panics(
        edits in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..6),
        cut in proptest::option::of(any::<prop::sample::Index>()),
        headerish in any::<bool>(),
    ) {
        let mut image = Build::a().signed(2);
        for (at, byte) in edits {
            // Half of the edits land in the header and the descriptor, where the parsers look.
            let span = if headerish { 0x1C0 } else { image.len() };
            let at = at.index(span);
            image[at] = byte;
        }
        if let Some(cut) = cut {
            image.truncate(cut.index(image.len()));
        }
        let _ = inspect(image.as_slice());
    }

    #[test]
    fn a_header_that_claims_huge_segments_never_panics(len in any::<u32>(), count in 1u8..=16) {
        let mut image = Build::a().unsigned();
        image[1] = count;
        image[0x1C..0x20].copy_from_slice(&len.to_le_bytes());
        let _ = inspect(image.as_slice());
    }
}

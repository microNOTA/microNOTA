// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Whatever bytes the NVS holds under an `upd.*` key, `load` and the decoders return a state and
//! never panic, and the encodings of what the device itself writes round-trip.

use crate::update::flow::store::{
    BadFiles, FailedList, Key, StoredOffer, UpdState, Value, MAX_BAD_FILES, MAX_FAILED,
};
use crate::update::version::Version;
use proptest::prelude::*;

use super::flow::Mem;

fn version() -> impl Strategy<Value = Version> {
    (
        0u32..50,
        0u32..50,
        0u32..50,
        proptest::option::of("[a-z]{1,4}(\\.[1-9][0-9]{0,2})?"),
    )
        .prop_map(|(a, b, c, pre)| {
            let text = match pre {
                Some(pre) => format!("{a}.{b}.{c}-{pre}"),
                None => format!("{a}.{b}.{c}"),
            };
            Version::parse(&text).expect("generated versions parse")
        })
}

fn value() -> impl Strategy<Value = Value> {
    prop_oneof![
        any::<u8>().prop_map(Value::U8),
        any::<u32>().prop_map(Value::U32),
        proptest::collection::vec(any::<u8>(), 0..400).prop_map(Value::Blob),
        ".{0,400}".prop_map(Value::Str),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn any_stored_values_load_without_a_panic(values in proptest::collection::vec(value(), 7)) {
        let mut kv = Mem::default();
        for (key, value) in Key::ALL.iter().zip(values) {
            kv.map.insert(key.name(), value);
        }
        let state = UpdState::load(&mut kv);
        prop_assert!(state.failed.versions().len() <= MAX_FAILED);
        prop_assert!(state.bad_files.len() <= MAX_BAD_FILES);
    }

    #[test]
    fn any_bytes_decode_to_the_caps(bytes in proptest::collection::vec(any::<u8>(), 0..600)) {
        prop_assert!(FailedList::decode(&bytes).versions().len() <= MAX_FAILED);
        prop_assert!(BadFiles::decode(&bytes).len() <= MAX_BAD_FILES);
        if let Ok(text) = std::str::from_utf8(&bytes) {
            if let Some(offer) = StoredOffer::decode(text) {
                prop_assert!(offer.notes_url.as_deref().is_none_or(|u| u.starts_with("https://")));
            }
        }
    }

    #[test]
    fn what_the_device_writes_reads_back(
        versions in proptest::collection::vec(version(), 0..14),
        shas in proptest::collection::vec(any::<[u8; 32]>(), 0..8),
        offered in version(),
        stamp in any::<u32>(),
    ) {
        let mut failed = FailedList::default();
        for v in versions {
            failed = failed.with(v);
        }
        prop_assert_eq!(FailedList::decode(&failed.encode()), failed);
        let mut bad = BadFiles::default();
        for sha in shas {
            bad = bad.with(sha);
        }
        prop_assert_eq!(BadFiles::decode(&bad.encode()), bad);
        let offer = StoredOffer {
            version: offered,
            published: crate::time::UnixSecs::from_stamp(stamp),
            notes_url: None,
        };
        prop_assert_eq!(StoredOffer::decode(&offer.encode()), Some(offer));
    }
}

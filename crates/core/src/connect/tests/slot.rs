// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Slots, kinds and the epoch.

use super::super::{Epoch, Kind, Slot};

#[test]
fn slots_are_one_and_two_with_their_keys_and_files() {
    assert_eq!(Slot::from_number(1), Some(Slot::Cal));
    assert_eq!(Slot::from_number(2), Some(Slot::Task));
    assert_eq!(Slot::from_number(0), None);
    assert_eq!(Slot::from_number(3), None);
    assert_eq!(Slot::Cal.other(), Slot::Task);
    assert_eq!(Slot::Task.other(), Slot::Cal);
    let keys: Vec<_> = Slot::ALL
        .iter()
        .map(|s| {
            (
                s.settings_key(),
                s.secret_key(),
                s.state_file(),
                s.pending_file(),
            )
        })
        .collect();
    assert_eq!(
        keys,
        [
            ("c1", "c1s", "C1.JSN", "C1.PND"),
            ("c2", "c2s", "C2.JSN", "C2.PND")
        ]
    );
    for slot in Slot::ALL {
        assert_eq!(Slot::from_number(slot.number()), Some(slot));
    }
}

#[test]
fn only_a_tasks_row_on_the_same_account_keeps_its_secret_under_the_calendar_row() {
    assert_eq!(Slot::Task.secret_owner(true), Slot::Cal);
    assert_eq!(Slot::Task.secret_owner(false), Slot::Task);
    assert_eq!(Slot::Cal.secret_owner(true), Slot::Cal);
    assert_eq!(Slot::Cal.secret_owner(false), Slot::Cal);
}

#[test]
fn kinds_have_numbers_and_words() {
    for kind in Kind::ALL {
        assert_eq!(Kind::from_number(kind.number()), Some(kind));
        assert_eq!(Kind::from_word(kind.word()), Some(kind));
    }
    assert_eq!(Kind::from_number(0), None);
    assert_eq!(Kind::from_number(4), None);
    assert_eq!(Kind::from_word("CalDAV"), None);
    assert!(!Kind::CalDav.is_oauth() && Kind::Google.is_oauth() && Kind::Microsoft.is_oauth());
}

#[test]
fn a_drawn_epoch_is_never_zero() {
    assert_ne!(Epoch::drawn(0).get(), 0);
    // The two halves cancel: the fold alone would be zero.
    assert_ne!(Epoch::drawn(0x0000_0007_0000_0007).get(), 0);
    assert_eq!(Epoch::drawn(0x1234_5678_0000_0000).get(), 0x1234_5678);
}

#[test]
fn an_epoch_is_eight_hex_digits() {
    let epoch = Epoch::new(0xa1).unwrap();
    assert_eq!(epoch.to_string(), "000000a1");
    assert_eq!(serde_json::to_string(&epoch).unwrap(), "\"000000a1\"");
    assert_eq!(Epoch::from_hex("000000a1"), Some(epoch));
    assert_eq!(Epoch::from_hex("A1"), Some(epoch));
    for bad in ["", "0", "00000000", "123456789", "xyz", "+1", "-1", " 1"] {
        assert_eq!(Epoch::from_hex(bad), None, "{bad:?}");
    }
    assert!(serde_json::from_str::<Epoch>("\"00000000\"").is_err());
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The card trait can be faked on the host and used as a trait object, and the
//! file API has no operation that formats or repartitions.

use nota_storage::{Card, CardError};

struct FakeCard {
    inserted: bool,
    readable: bool,
    mounted: bool,
    free: u64,
}

impl Card for FakeCard {
    fn mount(&mut self) -> Result<(), CardError> {
        match (self.inserted, self.readable) {
            (false, _) => Err(CardError::NoCard),
            (true, false) => Err(CardError::Unreadable),
            (true, true) => {
                self.mounted = true;
                Ok(())
            }
        }
    }

    fn unmount(&mut self) {
        self.mounted = false;
    }

    fn probe(&mut self) -> bool {
        self.inserted
    }

    fn free_bytes(&mut self) -> Result<u64, CardError> {
        if self.mounted {
            Ok(self.free)
        } else {
            Err(CardError::NoCard)
        }
    }
}

fn card(inserted: bool, readable: bool) -> Box<dyn Card> {
    Box::new(FakeCard {
        inserted,
        readable,
        mounted: false,
        free: 1 << 30,
    })
}

#[test]
fn a_card_mounts_reports_space_and_unmounts() {
    let mut c = card(true, true);
    assert_eq!(c.free_bytes(), Err(CardError::NoCard));
    assert_eq!(c.mount(), Ok(()));
    assert!(c.probe());
    assert_eq!(c.free_bytes(), Ok(1 << 30));
    c.unmount();
    c.unmount();
    assert_eq!(c.free_bytes(), Err(CardError::NoCard));
}

#[test]
fn a_missing_or_unreadable_card_is_told_apart() {
    assert_eq!(card(false, true).mount(), Err(CardError::NoCard));
    assert_eq!(card(true, false).mount(), Err(CardError::Unreadable));
    assert!(!card(false, true).probe());
}

#[test]
fn card_errors_have_readable_messages() {
    assert_eq!(CardError::NoCard.to_string(), "no memory card");
    assert_eq!(
        CardError::Unreadable.to_string(),
        "memory card cannot be read"
    );
    assert_eq!(CardError::Io.to_string(), "memory card error");
}

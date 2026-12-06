// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What `ABOUT ›` shows:
//! [`AboutFacts`] is the chip's state, A's and B's versions and the trusted keys, which the executor hands the `App` once at start
//! (`App::set_about`); [`trusted_keys`] names each key the way an image check trusts them (`update::check::trusted_digests`'
//! rule): with secure boot on, the chip's unrevoked slots, a built-in key by its name, the first unknown one `OWNER`, a further
//! one `KEY n` (its slot + 1); otherwise the built-in keys, then the owner's from the encrypted settings. Public data only.

use crate::chip::{ChipState, Lock, DIGEST_LEN};

/// Keys on one page of the card (a fourth makes a third page).
pub const KEYS_PER_PAGE: usize = 3;

/// The name a trusted key is shown with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyName {
    Project,
    Backup,
    /// The development key, trusted in `dev-console` builds only.
    Development,
    /// The owner's own key.
    Owner,
    /// A further key in eFuse that is no built-in one: its slot, from 0.
    Slot(u8),
}

/// A key A trusts and its digest (SHA-256 over the key's fields).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrustedKey {
    pub name: KeyName,
    pub digest: [u8; DIGEST_LEN],
}

impl TrustedKey {
    /// The fingerprint the card shows: the digest's first 16 hex digits in groups of four (`3F2A 91C0 7B44 E1D2`).
    pub fn fingerprint(&self) -> String {
        let hex: Vec<String> = self.digest[..8]
            .chunks(2)
            .map(|pair| format!("{:02X}{:02X}", pair[0], pair[1]))
            .collect();
        hex.join(" ")
    }
}

/// The whole digest as the page shows it: 64 hex digits in groups of eight (`3F2A91C0 7B44E1D2 …`), the card's fingerprint being its start.
pub fn full_fingerprint(digest: &[u8; DIGEST_LEN]) -> String {
    let hex: Vec<String> = digest
        .chunks(4)
        .map(|word| word.iter().map(|b| format!("{b:02X}")).collect())
        .collect();
    hex.join(" ")
}

/// Everything the card shows, read once at start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AboutFacts {
    /// `None`: the eFuses could not be read.
    pub chip: Option<ChipState>,
    /// A's version.
    pub firmware: &'static str,
    /// B's `updater_version`, `None` while no updater is found in the second slot.
    pub updater: Option<u32>,
    pub keys: Vec<TrustedKey>,
}

impl AboutFacts {
    /// Open, partly locked or locked; `None` for a chip that could not be read.
    pub fn lock(&self) -> Option<Lock> {
        self.chip.as_ref().map(ChipState::lock)
    }

    /// The owner's key was added (`Some`) or removed (`None`) on an open device: the list follows (the card's fingerprint and the
    /// page read it). A digest that is already trusted keeps its name; a chip with secure boot on has its eFuse slots only, no change.
    pub fn set_owner(&mut self, digest: Option<[u8; DIGEST_LEN]>) {
        if self.chip.as_ref().is_some_and(|chip| chip.secure_boot) {
            return;
        }
        self.keys.retain(|key| key.name != KeyName::Owner);
        if let Some(digest) = digest.filter(|d| !self.keys.iter().any(|k| k.digest == *d)) {
            self.keys.push(TrustedKey {
                name: KeyName::Owner,
                digest,
            });
        }
    }

    /// The owner's own key among the trusted ones.
    pub fn owner(&self) -> Option<&TrustedKey> {
        self.keys.iter().find(|key| key.name == KeyName::Owner)
    }

    /// The card's pages: `DEVICE`, then [`KEYS_PER_PAGE`] keys a page (one page when there are none).
    pub fn pages(&self) -> usize {
        1 + self.keys.len().div_ceil(KEYS_PER_PAGE).max(1)
    }

    /// The keys of `page` (from 0; page 0 is `DEVICE` and holds none).
    pub fn keys_on(&self, page: usize) -> &[TrustedKey] {
        let Some(keys_page) = page.checked_sub(1) else {
            return &[];
        };
        let start = (keys_page * KEYS_PER_PAGE).min(self.keys.len());
        let end = (start + KEYS_PER_PAGE).min(self.keys.len());
        &self.keys[start..end]
    }
}

/// The keys an image check trusts, named (see the module's rule). `built_in` is in the firmware's order.
pub fn trusted_keys(
    chip: Option<&ChipState>,
    built_in: &[(KeyName, [u8; DIGEST_LEN])],
    owner: Option<[u8; DIGEST_LEN]>,
) -> Vec<TrustedKey> {
    let mut keys: Vec<TrustedKey> = Vec::new();
    let mut push = |name, digest| {
        if !keys.iter().any(|k: &TrustedKey| k.digest == digest) {
            keys.push(TrustedKey { name, digest });
        }
    };
    match chip.filter(|chip| chip.secure_boot) {
        Some(chip) => {
            let mut owner_named = false;
            for (n, slot) in chip.slots.iter().enumerate() {
                let Some(digest) = slot.digest.filter(|_| !slot.revoked) else {
                    continue;
                };
                let name = match built_in.iter().find(|(_, d)| *d == digest) {
                    Some((name, _)) => *name,
                    None if !owner_named => {
                        owner_named = true;
                        KeyName::Owner
                    }
                    None => KeyName::Slot(n as u8),
                };
                push(name, digest);
            }
        }
        None => {
            for (name, digest) in built_in {
                push(*name, *digest);
            }
            if let Some(digest) = owner {
                push(KeyName::Owner, digest);
            }
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chip::{Fuses, KeyBlock, PURPOSE_DIGEST0};
    use crate::update::check::trusted_digests;

    const PROJECT: [u8; 32] = [0x3F; 32];
    const BACKUP: [u8; 32] = [0x91; 32];
    const DEV: [u8; 32] = [0x7B; 32];
    const MINE: [u8; 32] = [0xE1; 32];
    const OTHER: [u8; 32] = [0x05; 32];

    fn built_in() -> Vec<(KeyName, [u8; 32])> {
        vec![
            (KeyName::Project, PROJECT),
            (KeyName::Backup, BACKUP),
            (KeyName::Development, DEV),
        ]
    }

    fn secure(slots: [Option<[u8; 32]>; 3], revoked: [bool; 3]) -> ChipState {
        let mut fuses = Fuses {
            secure_boot_en: true,
            digest_revoked: revoked,
            ..Fuses::default()
        };
        for (n, digest) in slots.into_iter().enumerate() {
            fuses.key_blocks[n] = KeyBlock {
                purpose: PURPOSE_DIGEST0 + n as u8,
                digest,
            };
        }
        ChipState::from_fuses(&fuses)
    }

    fn names(keys: &[TrustedKey]) -> Vec<KeyName> {
        keys.iter().map(|k| k.name).collect()
    }

    #[test]
    fn an_open_chip_trusts_the_built_in_keys_then_the_owners() {
        let open = ChipState::from_fuses(&Fuses::default());
        let keys = trusted_keys(Some(&open), &built_in(), Some(MINE));
        assert_eq!(
            names(&keys),
            [
                KeyName::Project,
                KeyName::Backup,
                KeyName::Development,
                KeyName::Owner
            ]
        );
        let digests: Vec<_> = keys.iter().map(|k| k.digest).collect();
        let built: Vec<_> = built_in().iter().map(|(_, d)| *d).collect();
        assert_eq!(digests, trusted_digests(&open, &built, Some(MINE)));
        assert_eq!(
            names(&trusted_keys(None, &built_in(), None)),
            names(&keys)[..3],
            "an unread chip shows what the build trusts"
        );
    }

    #[test]
    fn with_secure_boot_only_the_unrevoked_slots_count_and_each_is_named() {
        let chip = secure(
            [Some(BACKUP), Some(MINE), Some(OTHER)],
            [false, false, false],
        );
        let keys = trusted_keys(Some(&chip), &built_in(), None);
        assert_eq!(
            names(&keys),
            [KeyName::Backup, KeyName::Owner, KeyName::Slot(2)],
            "a built-in key by its name, the first unknown one the owner's, the next by its slot"
        );
        let revoked = secure([Some(PROJECT), Some(MINE), None], [true, false, false]);
        let keys = trusted_keys(Some(&revoked), &built_in(), Some(OTHER));
        assert_eq!(names(&keys), [KeyName::Owner]);
        assert_eq!(keys[0].digest, MINE);
        let built: Vec<_> = built_in().iter().map(|(_, d)| *d).collect();
        assert_eq!(
            keys.iter().map(|k| k.digest).collect::<Vec<_>>(),
            trusted_digests(&revoked, &built, Some(OTHER))
        );
    }

    #[test]
    fn a_partial_chip_with_secure_boot_lists_its_slots_as_a_locked_one() {
        let mut chip = secure([Some(PROJECT), None, None], [false; 3]);
        chip.flash_encryption = false;
        assert_eq!(chip.lock(), Lock::Partial);
        assert_eq!(
            names(&trusted_keys(Some(&chip), &built_in(), Some(MINE))),
            [KeyName::Project]
        );
    }

    #[test]
    fn the_fingerprint_is_sixteen_hex_digits_in_groups_of_four() {
        let mut digest = [0u8; 32];
        digest[..8].copy_from_slice(&[0x3F, 0x2A, 0x91, 0xC0, 0x7B, 0x44, 0xE1, 0xD2]);
        let key = TrustedKey {
            name: KeyName::Project,
            digest,
        };
        assert_eq!(key.fingerprint(), "3F2A 91C0 7B44 E1D2");
    }

    #[test]
    fn three_keys_fit_a_page_and_a_fourth_makes_a_third() {
        let open = ChipState::from_fuses(&Fuses::default());
        let mut facts = AboutFacts {
            chip: Some(open.clone()),
            firmware: "0.1.0",
            updater: Some(1),
            keys: Vec::new(),
        };
        assert_eq!(facts.pages(), 2, "the keys' page says there are none");
        facts.keys = trusted_keys(Some(&open), &built_in()[..2], None);
        assert_eq!(facts.pages(), 2);
        facts.keys = trusted_keys(Some(&open), &built_in(), Some(MINE));
        assert_eq!(facts.pages(), 3);
        assert!(facts.keys_on(0).is_empty());
        assert_eq!(facts.keys_on(1).len(), 3);
        assert_eq!(names(facts.keys_on(2)), [KeyName::Owner]);
        assert!(facts.keys_on(3).is_empty());
        assert_eq!(facts.lock(), Some(Lock::Open));
    }

    fn facts(chip: Option<ChipState>) -> AboutFacts {
        AboutFacts {
            keys: trusted_keys(chip.as_ref(), &built_in(), None),
            chip,
            firmware: "0.1.0",
            updater: Some(1),
        }
    }

    #[test]
    fn the_owners_key_joins_and_leaves_the_list_of_an_open_device() {
        let mut facts = facts(Some(ChipState::from_fuses(&Fuses::default())));
        assert_eq!(facts.owner(), None);
        facts.set_owner(Some(MINE));
        assert_eq!(facts.owner().map(|k| k.digest), Some(MINE));
        assert_eq!(facts.keys.len(), 4);
        facts.set_owner(Some(OTHER));
        assert_eq!(facts.owner().map(|k| k.digest), Some(OTHER), "replaced");
        assert_eq!(facts.keys.len(), 4);
        facts.set_owner(Some(PROJECT));
        assert_eq!(facts.owner(), None, "a key that is built in keeps its name");
        assert_eq!(facts.keys.len(), 3);
        facts.set_owner(Some(MINE));
        facts.set_owner(None);
        assert_eq!(facts.owner(), None);
        assert_eq!(facts.keys.len(), 3);
    }

    #[test]
    fn a_chip_with_secure_boot_keeps_its_slots_whatever_the_settings_say() {
        let chip = secure([Some(PROJECT), None, None], [false; 3]);
        let mut facts = facts(Some(chip));
        facts.set_owner(Some(MINE));
        assert_eq!(names(&facts.keys), [KeyName::Project]);
    }

    #[test]
    fn the_full_fingerprint_is_the_whole_digest_in_groups_of_eight() {
        let mut digest = [0u8; 32];
        digest[..8].copy_from_slice(&[0x3F, 0x2A, 0x91, 0xC0, 0x7B, 0x44, 0xE1, 0xD2]);
        digest[31] = 0xAB;
        let text = full_fingerprint(&digest);
        assert!(text.starts_with("3F2A91C0 7B44E1D2 00000000"), "{text}");
        assert!(text.ends_with("000000AB"), "{text}");
        assert_eq!(text.len(), 8 * 8 + 7);
    }
}

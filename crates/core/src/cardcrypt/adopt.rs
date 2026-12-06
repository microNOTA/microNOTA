// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Adopting a card another device encrypted: [`adopt_check`] is the store thread's one decision, whether a recovery
//! code opens the card whose sector 0 it read. It is the header's own key check (`HMAC-SHA256(secret, "nota-card-check")`), the same test a
//! mount makes, so a code that passes here mounts; nothing is written before it passes.

use super::header::{classify, CardClass, Header};
use super::secret::CardSecret;

/// Why a code does not open the card in the slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdoptError {
    /// Sector 0 holds no header of ours (a plain card, a blank or damaged one): there is nothing to open with a code.
    NoHeader,
    /// A header whose key check is another secret's: a good code, but of another card.
    WrongCode,
}

/// The card's header when `secret` is the one it was formatted with (constant time).
///
/// # Errors
/// [`AdoptError::NoHeader`] when sector 0 is not a header of ours, [`AdoptError::WrongCode`] when its key check is another secret's.
pub fn adopt_check(sector0: &[u8], secret: &CardSecret) -> Result<Header, AdoptError> {
    match classify(sector0, Some(&secret.key_check())) {
        CardClass::Ours(header) => Ok(header),
        CardClass::AnotherDevice(_) => Err(AdoptError::WrongCode),
        CardClass::PlainFat | CardClass::Unreadable => Err(AdoptError::NoHeader),
    }
}

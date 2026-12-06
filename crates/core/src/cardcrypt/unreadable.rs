// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A card in the slot that the device does not mount: [`Unreadable`] is the reason the store
//! thread reports (`StoreEvent::CardRefused`) and the application offers a format for, and [`wipe_of`] is what the reset's card step does
//! with a card of each class. A card that is not the device's is never written without the owner's confirmed choice.

use super::header::CardClass;
use super::layout::Refusal;

/// Why a card that is there is not mounted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreadable {
    /// A plain card while encryption is on and the owner has not chosen "Use plain for now".
    Plain,
    /// A header of another key: another device's card, or this device's before a reset that kept the card, or one whose layout does not
    /// fit this card (a clone, a header with another first data sector).
    AnotherDevice,
    /// Neither the device's header nor FAT: a blank, damaged or newer-format card.
    Unknown,
}

impl Unreadable {
    /// What the mount's refusal says to the owner.
    #[must_use]
    pub fn of(refusal: Refusal) -> Unreadable {
        match refusal {
            Refusal::PlainCard => Unreadable::Plain,
            Refusal::AnotherDevice | Refusal::Layout(_) => Unreadable::AnotherDevice,
            Refusal::Unreadable => Unreadable::Unknown,
        }
    }
}

/// What the reset's card step does with the card (with the answer yes to the card).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wipe {
    /// A plain card: its files are deleted.
    Files,
    /// A card with the device's header, whatever the key: the whole card is erased with its own command and formatted plain.
    EraseAndFormat,
    /// A card the device did not write and cannot read: not touched.
    Skip,
}

/// The reset's card step for a card whose sector 0 classified as `class`. It decides by the card, never by the settings: the key is
/// destroyed before this step, and a reset cut after that must still erase the card at its repeat.
#[must_use]
pub fn wipe_of(class: &CardClass) -> Wipe {
    match class {
        CardClass::Ours(_) | CardClass::AnotherDevice(_) => Wipe::EraseAndFormat,
        CardClass::PlainFat => Wipe::Files,
        CardClass::Unreadable => Wipe::Skip,
    }
}

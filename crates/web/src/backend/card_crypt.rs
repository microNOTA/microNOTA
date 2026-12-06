// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the page's Card section knows: whether the card is encrypted and whether the device is
//! formatting it now. The switch's steps are core's `CardAsk` and `CardReply`
//! (`WebBackend::card_ask`); nothing here can hold the recovery code. Also whether the card in the
//! slot is another device's, which the page offers to open with its code.

use nota_core::cardcrypt::{CardFormat, Unreadable};

/// The state the Card section shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardView {
    /// Card encryption is on (`card.on` with a key).
    pub encrypted: bool,
    /// The device is formatting the card now, to this kind; the page waits and says so.
    pub working: Option<CardFormat>,
    /// Why the card in the slot is not mounted, when the device knows (`App::card_unreadable`): `AnotherDevice` is the card the page can
    /// open with its recovery code.
    pub unreadable: Option<Unreadable>,
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the Card section and its questions. Part of [`super`] (re-exported there): the literal test of `pages/mod.rs` reads
//! the files of `pages/` and leaves this directory to the string table. English only; no text assumes the language of an answer.

use nota_core::cardcrypt::{CardFormat, CardRefusal, TAIL_SYMBOLS};

pub const CARD_TITLE: &str = "Card encryption";
pub const CARD_UNAVAILABLE: &str = "This device has no card encryption.";

/// The form fields.
pub const F_CARD_CONFIRM: &str = "confirm";
pub const F_CARD_TAIL: &str = "tail";
pub const F_CARD_CODE: &str = "code";

pub const MSG_CARD_STARTED: &str = "card-started";
pub const MSG_CARD_CANCELLED: &str = "card-cancelled";
pub const MSG_CARD_ADOPTED: &str = "card-adopted";
pub const MSG_CARD_NOT_NOW: &str = "card-not-now";
pub const NOTICE_CARD_STARTED: &str =
    "The device is formatting the card. This page shows when it is ready, and so does the device.";
pub const NOTICE_CARD_CANCELLED: &str = "Cancelled. Nothing was changed.";
pub const NOTICE_CARD_ADOPTED: &str =
    "The card is open and card encryption is on. Its memos are listed on the device.";
pub const NOTICE_CARD_NOT_NOW: &str = "The device cannot do that now. Nothing was changed.";

pub const CARD_STATE_TITLE: &str = "State";
pub const CARD_STATE_ON: &str =
    "On. Everything on the card is encrypted, and the card is ready to use.";
pub const CARD_STATE_OFF: &str = "Off. The card holds plain files.";

/// The state line while the device formats the card to `format`.
pub const fn card_working(format: CardFormat) -> &'static str {
    match format {
        CardFormat::Encrypted => {
            "The device is formatting the card encrypted. This takes a few seconds; the page reloads and says when the card is ready."
        }
        CardFormat::Plain => {
            "The device is formatting the card plain. This takes a few seconds; the page reloads and says when the card is ready."
        }
    }
}

pub const CARD_TURN_ON: &str = "Turn on…";
pub const CARD_TURN_OFF: &str = "Turn off…";
pub const CARD_SWITCH_NOTE: &str =
    "Turning it on or off erases the card. The next page offers to copy your files off first.";

pub const CARD_PROTECTS_TITLE: &str = "What protects what";
const CARD_PROTECTS_NOTE_THREE: &str =
    "The three are separate; each is turned on by itself and none needs another.";
const CARD_PROTECTS_NOTE_TWO: &str =
    "The two are separate; each is turned on by itself and neither needs the other.";
/// The name of the chip lock-down in [`CARD_PROTECTS`]: left out of the page where this build does not offer the locked install.
pub const CARD_LOCK_DOWN: &str = "Lock-down";
/// The name and the two lines of each protection.
pub const CARD_PROTECTS: [(&str, &str); 3] = [
    (
        CARD_LOCK_DOWN,
        "The chip itself refuses firmware that is not signed and cannot be flashed or read over USB. It cannot be undone, and it does not hide what is on the card.",
    ),
    (
        "Device lock",
        "A pattern, then a PIN, keeps a finder from showing or playing what the device holds; recording stays possible. It does not protect the card taken out of the device.",
    ),
    (
        "Card encryption",
        "The card is unreadable without this device or the recovery code, so a card taken out shows nothing. It does not stop someone who holds the unlocked device.",
    ),
];

/// The protections the page names in this build: the lock-down only where the locked install is offered.
pub fn card_protects() -> impl Iterator<Item = (&'static str, &'static str)> {
    CARD_PROTECTS
        .into_iter()
        .filter(|(name, _)| *name != CARD_LOCK_DOWN || nota_core::chip::LOCKED_INSTALL_OFFERED)
}

/// The sentence under the title, for as many protections as `card_protects` gives.
pub fn card_protects_note() -> &'static str {
    if nota_core::chip::LOCKED_INSTALL_OFFERED {
        CARD_PROTECTS_NOTE_THREE
    } else {
        CARD_PROTECTS_NOTE_TWO
    }
}

/// The first question of the switch (the page has no script: the answer is a post).
pub const CARD_ON_TITLE: &str = "Turn on card encryption?";
pub const CARD_ON_ERASES: &str = "Turning it on erases the card. Every recording, transcript and file on it is gone, and the device starts empty with the card encrypted.";
pub const CARD_OFF_TITLE: &str = "Turn off card encryption?";
pub const CARD_OFF_ERASES: &str = "Turning it off erases the card too. Every recording, transcript and file on it is gone, the card is formatted plain and the device starts empty. The recovery code stops working.";
pub const CARD_DRIVE_TITLE: &str = "Keep your files first";
pub const CARD_DRIVE_NOTE: &str = "With the device idle (not recording, playing, sending or in web mode), plug it into your computer with the USB cable. It shows up as a drive and hands over the files as they are. Copy the NOTA folder, eject the drive, then come back to this page.";
pub const CARD_ON_NEXT: &str = "Next the page shows a recovery code once. Nothing is erased until you have typed its end back.";
pub const CARD_ON_YES: &str = "Show the recovery code";
pub const CARD_OFF_YES: &str = "Erase the card and turn off";

pub const CARD_CODE_TITLE: &str = "Write down your recovery code";
pub const CARD_CODE_NOTE: &str = "This is the only time the code is shown. It opens the card on a computer if the device is lost or broken: tools/cardcrypt/README.md in the project says how. Write it on paper and keep it apart from the device. This page cannot show it again, and the device never sends it anywhere.";
pub const CARD_CODE_TYPE: &str = "Type the end of the code to show you wrote it down";

/// What to type: the last `TAIL_SYMBOLS` symbols.
pub fn card_code_tail() -> String {
    format!(
        "The last {TAIL_SYMBOLS} characters, the last two groups. Dashes and capitals do not matter."
    )
}

pub const CARD_CODE_YES: &str = "Erase the card and turn on";
pub const CARD_MISMATCH_TITLE: &str = "That is not the end of the code";
pub const CARD_MISMATCH_NOTE: &str = "Check what you wrote down and type it again. If it is lost, cancel and start again: a new code is made, and the old one is useless.";

pub const CARD_REFUSED_TITLE: &str = "Not now";
pub const CARD_BACK: &str = "Back to the card section";

/// Why the device does not go on, in plain words.
pub const fn card_refusal(why: CardRefusal) -> &'static str {
    match why {
        CardRefusal::NoCard => "There is no readable card in the device.",
        CardRefusal::Busy => "The device is busy: recording, playing, sending, updating or formatting. Try again when it is idle.",
        CardRefusal::AlreadyThere => "The card is already in that state.",
        CardRefusal::NoCode => "No recovery code is waiting: it was never made, or it was dropped. Start again; a new one is made.",
        CardRefusal::Locked => "The device is locked. Unlock it on the device first.",
        CardRefusal::Failed => "The device could not make the key, or could not open the card. Nothing was changed. Try again.",
        CardRefusal::NotAdoptable => "The card in the device is not one that another device encrypted, so there is nothing to open with a recovery code.",
    }
}

/// Opening a card another device encrypted with its recovery code.
pub const CARD_ADOPT_TITLE: &str = "Open the card in the device";
pub const CARD_ADOPT_NOTE: &str = "The card in the device was encrypted by another device, or by this one before it was reset, so the device cannot read it. Type the card's recovery code and the device opens it as it is: nothing on the card is erased.";
pub const CARD_ADOPT_REPLACES: &str = "This device encrypts its card with a key of its own. Opening this card replaces that key with the card's, and a card made with the old key then opens only with its own recovery code.";
pub const CARD_ADOPT_TYPE: &str = "Recovery code";
pub const CARD_ADOPT_HINT: &str = "Dashes, spaces and capitals do not matter. The page does not keep the code and does not show it again.";
pub const CARD_ADOPT_YES: &str = "Open the card";
pub const CARD_BAD_CODE_TITLE: &str = "That is not a recovery code";
pub const CARD_BAD_CODE_NOTE: &str = "A recovery code is 27 characters in groups of four, written down when card encryption was turned on. One character is wrong, or some are missing. Check it against the paper and type it again.";
pub const CARD_WRONG_CODE_TITLE: &str = "That code does not open this card";
pub const CARD_WRONG_CODE_NOTE: &str = "It is a recovery code, but not the one this card was made with. Nothing was changed. Look for the code written down for this card.";

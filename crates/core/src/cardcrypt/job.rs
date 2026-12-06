// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the application and the store thread say to each other about turning encryption on and off (
//! 906, 908): [`CardJob`] goes to the store thread (`StoreCmd::Card`), [`CardEvent`] comes back (`StoreEvent::Card`), and [`CardAsk`] and
//! [`CardReply`] are the page's side (`WebEvent::Card`, `Effect::WebCard`). Nothing here prints a secret, a code or a typed tail.

use super::secret::CardSecret;
use super::turn::{CardFormat, Step};

/// The work of the store thread; one at a time, answered by [`CardEvent`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardJob {
    /// Draw the 16 secret bytes (`nota_core::auth::random_array` over the hardware generator); answered with `CardEvent::Drawn`.
    Draw,
    /// Turn encryption on: write `card.key` then `card.on` (`CardSetting::turn_on`), erase the card with its own command, write the
    /// header, `f_mkfs`, mount; announce each [`Step`]; answer `Done(Encrypted)`.
    TurnOn(Box<CardSecret>),
    /// Turn encryption off: erase, `f_mkfs` plain, mount, then write `card.on` and clear `card.key` (`CardSetting::turn_off`); announce each
    /// [`Step`]; answer `Done(Plain)`.
    TurnOff,
    /// "Format encrypted" on a card the device could not read, with encryption on: the store thread takes the key from the settings
    /// (`card.key`; no key is a `Failed`), clears `card.plain` (`CardSetting::format_kept`), erases, header, `f_mkfs`, mounts; announces each
    /// [`Step`]; answers `Done(Encrypted)`.
    FormatEncrypted,
    /// "Use plain for now": write `card.plain` (`CardSetting::use_plain`) and mount the card as plain; answered with
    /// `CardEvent::PlainChosen`, or `Failed` when the write or the mount fails.
    UsePlain,
    /// "Adopt": the card in the slot holds another device's header and the owner typed its recovery code. The store thread reads sector 0 and
    /// runs `adopt_check`; **no match writes nothing** (`CardEvent::WrongCode`); a match mounts the card with this key (`cryptdisk::mount`),
    /// **only then** writes the settings (`CardSetting::turn_on(secret)`: `card.plain` off, `card.key`, `card.on`) and answers
    /// `CardEvent::Adopted`. The card is not erased or formatted; its files are the ones the other device wrote.
    Adopt(Box<CardSecret>),
}

/// The store thread's answers about the job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardEvent {
    /// The secret of `CardJob::Draw`.
    Drawn(Box<CardSecret>),
    /// The job begins this step (before it starts it, so the bar is never ahead of the work).
    Step(Step),
    /// "Use plain for now" is stored and the plain card is mounted (nothing on it was changed).
    PlainChosen,
    /// The code opened the card, which is mounted now with the key; `card.key` and `card.on` are written (`CardJob::Adopt`).
    Adopted,
    /// `CardJob::Adopt`: the code is not the card's (`AdoptError::WrongCode`, or no header of ours: `NoHeader`). Nothing was written and the
    /// card is as it was.
    WrongCode,
    /// The card is formatted, mounted and empty, and the settings say so.
    Done(CardFormat),
    /// The job did not finish; the card may be erased or half written. `on` is `card.on` as the settings hold it now (the turn-on writes
    /// it before the erase, the turn-off after the format), so the application's copy agrees with them.
    Failed { why: CardFailure, on: bool },
}

/// Why a job did not finish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardFailure {
    /// There is no card, or it went away.
    Gone,
    /// Under about 2 GiB: it cannot hold the layout (`LayoutError::CardTooSmall`).
    TooSmall,
    /// Over what the header's count can describe or the layout allows (`LayoutError::CardTooLarge`).
    TooLarge,
    /// The erase, the header, the format or the settings failed.
    Failed,
}

/// What the page asks of the card switch; the page showed its own confirmation before (the erase, the drive offered first).
#[derive(Clone, PartialEq, Eq)]
pub enum CardAsk {
    /// Turn encryption on (`Encrypted`: draw a secret and answer with its code) or off (`Plain`: formatted at once).
    Begin(CardFormat),
    /// The owner typed the end of the code back: a match starts the job.
    Confirm(Typed),
    /// The owner left the page's flow: the pending secret is dropped.
    Cancel,
    /// The recovery code of the card another device encrypted, as typed; it prints as its length. A code that is no code is
    /// `CardReply::BadCode` (the device is not asked), a good code that is not the card's `WrongCode`, a match `Adopted`.
    Adopt(Typed),
}

/// The text the owner typed back; it holds part of the code, so it prints as its length.
#[derive(Clone, PartialEq, Eq)]
pub struct Typed(pub String);

impl std::fmt::Debug for Typed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Typed({} B)", self.0.len())
    }
}

impl std::fmt::Debug for CardAsk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CardAsk::Begin(format) => write!(f, "Begin({format:?})"),
            CardAsk::Confirm(typed) => write!(f, "Confirm({typed:?})"),
            CardAsk::Cancel => write!(f, "Cancel"),
            CardAsk::Adopt(typed) => write!(f, "Adopt({typed:?})"),
        }
    }
}

/// The recovery code on its way to the page: `XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXX`, once. It prints as its length.
#[derive(Clone, PartialEq, Eq)]
pub struct Code(pub String);

impl std::fmt::Debug for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Code({} B)", self.0.len())
    }
}

/// Why the device does not start or go on with a switch now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardRefusal {
    /// No card, or one that cannot be read.
    NoCard,
    /// A recording, a playback, a sync session, an update or another format is under way.
    Busy,
    /// The switch is already where the owner asked (on when it is on, off when it is off).
    AlreadyThere,
    /// A confirm or cancel without a code on show (it was never asked for, it was dropped, or the page asked twice).
    NoCode,
    /// The device lock is closed.
    Locked,
    /// The secret could not be drawn, or the card could not be mounted after a good code.
    Failed,
    /// An adopt with no card in the slot that another device encrypted (a readable card, none, a plain or blank one).
    NotAdoptable,
}

/// The application's answer to [`CardAsk`], one per ticket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardReply {
    /// The code to show, once: the owner types its end back and the page sends `Confirm`.
    Code(Code),
    /// The job started (a match, or `Begin(Plain)`): the device shows the formatting card and the page polls the state.
    Started,
    /// The typed end does not match: the code is still pending, the page asks again.
    Mismatch,
    /// The cancel was taken.
    Cancelled,
    Refused(CardRefusal),
    /// An adopt: the code opened the card, the device mounted it and keeps the key (`card.key`, `card.on`).
    Adopted,
    /// An adopt: what was typed is no recovery code (a wrong length, a foreign character, a failed check symbol); the device did not look at
    /// the card.
    BadCode,
    /// An adopt: a recovery code, but not this card's; nothing was changed.
    WrongCode,
}

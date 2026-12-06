// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Turning card encryption on and off: the card kinds, the pending turn-on that holds the secret
//! between the page's request and its typed-back check, and the steps of the format job with the bar they draw. The secret is drawn by the
//! executor (the store thread), the code is handed out once by [`Pending::take_code`], and the secret leaves a [`Pending`] only by
//! [`Pending::confirm`], which is the moment the job starts.

use super::secret::CardSecret;

/// How many trailing symbols of the recovery code the owner types back (of 27, the check symbol included): the last group of three and
/// the one before it, so a code copied from one half of the screen does not pass.
pub const TAIL_SYMBOLS: usize = 7;

/// What a card is formatted as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardFormat {
    /// The encrypted layout (header, then the volume through XTS).
    Encrypted,
    /// A plain FAT card.
    Plain,
}

/// The pieces of the format job, in the order the store thread runs them; the application's bar follows the last one announced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The card's own erase command (CMD38) over the whole card.
    Erase,
    /// The header and the zero sectors in front of the volume (encrypted only).
    Header,
    /// `f_mkfs`.
    Format,
}

/// What the job takes at the start of each step, in tenths of the total: the encrypted job took 2.7 s of erase, 0.6 s of header and 2.0 s of
/// `f_mkfs` on the 8 GB test card, the plain one 1.6 s of erase and 1.1 s of format.
pub const fn bar_segments(kind: CardFormat, step: Step) -> u8 {
    match (kind, step) {
        (_, Step::Erase) => 1,
        (CardFormat::Encrypted, Step::Header) => 5,
        (CardFormat::Encrypted, Step::Format) => 6,
        (CardFormat::Plain, _) => 6,
    }
}

/// A turn-on that waits for the owner: the secret and whether its code was handed out. Its `Debug` and its drop are the secret's own.
#[derive(Debug)]
pub struct Pending {
    secret: CardSecret,
    shown: bool,
}

impl Pending {
    #[must_use]
    pub fn new(secret: CardSecret) -> Pending {
        Pending {
            secret,
            shown: false,
        }
    }

    /// The recovery code, once: the second call and every later one gives `None`.
    pub fn take_code(&mut self) -> Option<String> {
        if self.shown {
            return None;
        }
        self.shown = true;
        Some(self.secret.recovery_text())
    }

    /// Whether `typed` is the end of the code the owner was shown (`TAIL_SYMBOLS`, separators and case ignored). Nothing before the code
    /// was shown matches.
    #[must_use]
    pub fn matches(&self, typed: &str) -> bool {
        self.shown && self.secret.tail_matches(typed, TAIL_SYMBOLS)
    }

    /// The secret, when `typed` is right: the turn-on goes on with it. A wrong tail gives it back as `Err`, still pending.
    pub fn confirm(self, typed: &str) -> Result<CardSecret, Pending> {
        if self.matches(typed) {
            Ok(self.secret)
        } else {
            Err(self)
        }
    }
}

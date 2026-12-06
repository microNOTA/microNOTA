// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fake device's card switch: the application's own rules over the real `Pending` (a recovery
//! code made from a fixed secret, `TAIL_SYMBOLS` typed back, a wrong tail keeps the code waiting)
//! with a job that stays
//! *working* until a test finishes it, and a
//! record of what the page asked. No ask is ever recorded with its text: `CardAsk` prints a typed
//! tail as its length.
//!
//! `FakeBackend::{set_card_unreadable, card_adopt_code_text, set_card_view, set_card_encrypted,
//! set_card_refusal, finish_card_job, card_asks, card_code_text, card_pending, card_view_reads}`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use nota_core::cardcrypt::{
    adopt_check, CardAsk, CardFormat, CardRefusal, CardReply, CardSecret, Code, Header, Pending,
    Unreadable,
};

use super::FakeBackend;
use crate::backend::CardView;

/// The secret behind the fake's recovery code; a test reads the code with [`FakeBackend::card_code_text`].
const SECRET: [u8; 16] = [
    0x5a, 0x13, 0xc7, 0x42, 0x99, 0xe0, 0x07, 0xb1, 0x6d, 0x3c, 0x88, 0xf4, 0x21, 0xae, 0x70, 0x0b,
];

/// The secret of the other device's card the fake holds when a test puts one in the slot (`set_card_unreadable`); its header is made from it
/// and the page's code is checked against that header with core's `adopt_check`, as the store thread does.
const FOREIGN: [u8; 16] = [
    0x91, 0x2e, 0x44, 0x07, 0xd3, 0x5b, 0xa8, 0x60, 0x1c, 0xf2, 0x3d, 0x77, 0x0e, 0xc9, 0x85, 0x2a,
];

#[derive(Debug, Default)]
pub(super) struct CardFake {
    view: Mutex<Option<CardView>>,
    pending: Mutex<Option<Pending>>,
    refusal: Mutex<Option<CardRefusal>>,
    asks: Mutex<Vec<CardAsk>>,
    view_reads: AtomicUsize,
}

fn held<T>(cell: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    cell.lock().unwrap_or_else(|e| e.into_inner())
}

impl FakeBackend {
    /// What the Card section shows; `None` is a device without card encryption.
    pub fn set_card_view(&self, view: Option<CardView>) {
        *held(&self.card.view) = view;
    }

    /// A device whose card is off or on, with nothing running.
    pub fn set_card_encrypted(&self, encrypted: bool) {
        self.set_card_view(Some(CardView {
            encrypted,
            working: None,
            unreadable: None,
        }));
    }

    /// What the slot holds that the device does not mount (`None`: a card that mounts). `AnotherDevice` is the card the page opens with its code.
    pub fn set_card_unreadable(&self, case: Option<Unreadable>) {
        if let Some(view) = held(&self.card.view).as_mut() {
            view.unreadable = case;
        }
    }

    /// The recovery code of the other device's card in the slot.
    pub fn card_adopt_code_text(&self) -> String {
        CardSecret::from_bytes(FOREIGN).recovery_text()
    }

    /// Every ask is refused with `why` until `None`.
    pub fn set_card_refusal(&self, why: Option<CardRefusal>) {
        *held(&self.card.refusal) = why;
    }

    /// The format job ends: the card is in the state the job made and nothing runs.
    pub fn finish_card_job(&self) {
        if let Some(view) = held(&self.card.view).as_mut() {
            if let Some(format) = view.working.take() {
                view.encrypted = format == CardFormat::Encrypted;
            }
        }
    }

    /// What the page asked, in order (a typed tail prints as its length).
    pub fn card_asks(&self) -> Vec<CardAsk> {
        held(&self.card.asks).clone()
    }

    /// Whether a recovery code waits for its typed-back check.
    pub fn card_pending(&self) -> bool {
        held(&self.card.pending).is_some()
    }

    /// The fake's recovery code, as the device would hand it out.
    pub fn card_code_text(&self) -> String {
        CardSecret::from_bytes(SECRET).recovery_text()
    }

    /// How often the page asked for the card state (only the Card section may).
    pub fn card_view_reads(&self) -> usize {
        self.card.view_reads.load(Ordering::Relaxed)
    }

    pub(super) fn card_read(&self) -> Option<CardView> {
        self.card.view_reads.fetch_add(1, Ordering::Relaxed);
        self.card_state()
    }

    fn card_state(&self) -> Option<CardView> {
        *held(&self.card.view)
    }

    pub(super) fn card_answer(&self, ask: CardAsk) -> CardReply {
        held(&self.card.asks).push(ask.clone());
        if let Some(why) = *held(&self.card.refusal) {
            return CardReply::Refused(why);
        }
        let Some(view) = self.card_state() else {
            return CardReply::Refused(CardRefusal::Failed);
        };
        if view.working.is_some() {
            return CardReply::Refused(CardRefusal::Busy);
        }
        match ask {
            CardAsk::Begin(format) => self.card_begin(view, format),
            CardAsk::Confirm(typed) => self.card_confirm(&typed.0),
            CardAsk::Cancel => {
                *held(&self.card.pending) = None;
                CardReply::Cancelled
            }
            CardAsk::Adopt(typed) => self.card_adopt(view, &typed.0),
        }
    }

    fn card_adopt(&self, view: CardView, typed: &str) -> CardReply {
        if view.unreadable != Some(Unreadable::AnotherDevice) {
            return CardReply::Refused(CardRefusal::NotAdoptable);
        }
        let Ok(secret) = CardSecret::from_recovery_text(typed) else {
            return CardReply::BadCode;
        };
        let header = Header::new(1 << 22, &CardSecret::from_bytes(FOREIGN)).encode();
        if adopt_check(&header, &secret).is_err() {
            return CardReply::WrongCode;
        }
        if let Some(view) = held(&self.card.view).as_mut() {
            view.encrypted = true;
            view.unreadable = None;
        }
        CardReply::Adopted
    }

    fn card_begin(&self, view: CardView, format: CardFormat) -> CardReply {
        if view.encrypted == (format == CardFormat::Encrypted) {
            return CardReply::Refused(CardRefusal::AlreadyThere);
        }
        if format == CardFormat::Plain {
            self.card_work(CardFormat::Plain);
            return CardReply::Started;
        }
        let mut pending = Pending::new(CardSecret::from_bytes(SECRET));
        let code = pending.take_code().unwrap_or_default();
        *held(&self.card.pending) = Some(pending);
        CardReply::Code(Code(code))
    }

    fn card_confirm(&self, typed: &str) -> CardReply {
        let mut waiting = held(&self.card.pending);
        let Some(pending) = waiting.take() else {
            return CardReply::Refused(CardRefusal::NoCode);
        };
        match pending.confirm(typed) {
            Ok(_secret) => {
                drop(waiting);
                self.card_work(CardFormat::Encrypted);
                CardReply::Started
            }
            Err(pending) => {
                *waiting = Some(pending);
                CardReply::Mismatch
            }
        }
    }

    fn card_work(&self, format: CardFormat) {
        if let Some(view) = held(&self.card.view).as_mut() {
            view.working = Some(format);
        }
    }
}

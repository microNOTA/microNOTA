// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A card the device does not mount: the store thread reports why (`StoreEvent::CardRefused`), the card counts
//! as missing, and when Home is on show the application opens "Card not readable" with the owner's choices.
//!
//! With encryption on, a plain card offers **Format encrypted** (confirmed, erases, on the stored key) or **Use plain for now** (`card.plain`, the
//! card is mounted as it is; Home shows `PLAIN CARD` until the owner formats); any other card the device cannot read (another device's header, a
//! blank or damaged one) offers only the format, because it cannot be mounted plain. With encryption off the screen appears for such a card too and
//! offers **Format** (plain) or leaving it. Nothing is written to the card until a confirmed format; BACK leaves the card unread and the screen is
//! not opened again for it in this wake (a card change or a new wake opens it again). Also here: the mark Home shows for a plain card chosen while
//! encryption is on, and the store thread's one answer for the choice (`CardEvent::PlainChosen`). Tests: `app/tests/unreadable.rs`,
//! `crates/sim/tests/unreadable_card.rs`.

use super::{App, Effect, Screen, StoreCmd};
use crate::cardcrypt::{CardFailure, CardFormat, CardJob, Unreadable};
use crate::gesture::{Gesture, GestureKind, Target};
use crate::nav::{DialogKind, Place};
use crate::params::P_DIALOG_GUARD;
use crate::time::Millis;
use crate::view::{CardNotReadableView, ToastKind, ViewModel};

/// What the application knows of the card in the slot that is not mounted.
#[derive(Debug, Default)]
pub(super) struct Trouble {
    /// Why the card is not mounted; `None` for a card that is, or none.
    case: Option<Unreadable>,
    /// The screen was opened for this card (BACK leaves it closed until the card changes).
    offered: bool,
    /// `card.plain` as the settings hold it; false until `set_card_plain_chosen`.
    plain: bool,
    /// The job of "Use plain for now" is under way.
    choosing: bool,
}

impl App {
    /// `card.plain` as stored, once at start (with `set_card_encrypted`).
    pub fn set_card_plain_chosen(&mut self, chosen: bool) {
        self.trouble.plain = chosen;
    }

    /// Why the card in the slot is not mounted, when the store thread said so (the page shows it).
    pub fn card_unreadable(&self) -> Option<Unreadable> {
        self.trouble.case
    }

    pub(super) fn trouble_case(&self) -> Option<Unreadable> {
        self.trouble.case
    }

    /// An adopted card ends the offer for it: the screen and the question over it go, the owner is on Home with the card's memos.
    pub(super) fn adopt_leaves_the_offer(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let offered = match &self.screen {
            Screen::CardNotReadable => true,
            Screen::Dialog { kind, .. } => {
                matches!(kind, DialogKind::CardEncrypt | DialogKind::CardPlain)
            }
            _ => false,
        };
        if offered {
            self.timers.remove(super::Timer::Dialog);
            self.nav.dialog_over();
            self.go_home(now, fx);
        }
    }

    /// Home's mark: a plain card is in use while encryption is on.
    pub(super) fn plain_card_mark(&self) -> bool {
        self.card_encrypted() && self.trouble.plain && self.card_ok
    }

    /// B short is `PLAIN` on "Card not readable".
    pub(super) fn plain_offer(&self) -> bool {
        self.screen == Screen::CardNotReadable
            && self.not_readable().is_some_and(|v| v.plain_offered())
    }

    /// The store thread found a card it will not mount: it counts as missing, as `NoCard`, and the owner is offered the choices.
    pub(super) fn card_refused(&mut self, now: Millis, case: Unreadable, fx: &mut Vec<Effect>) {
        if self.trouble.case != Some(case) {
            self.trouble.offered = false;
        }
        self.trouble.case = Some(case);
        self.drive_mount_seen();
        self.no_card(now, fx);
    }

    /// A drive ended and the card could not be mounted: the format is offered as for a card of no known kind, until the store
    /// thread says exactly what it is.
    pub(super) fn card_unreadable_after_drive(&mut self) {
        self.trouble.case = Some(Unreadable::Unknown);
        self.trouble.offered = false;
    }

    /// The card is gone, or mounted: nothing is waiting for a choice.
    pub(super) fn trouble_forget(&mut self) {
        self.trouble.case = None;
        self.trouble.offered = false;
        self.trouble.choosing = false;
    }

    /// Runs at the end of every event: Home is on, nothing else is going on and a card waits for a choice the owner has not been offered.
    pub(super) fn trouble_settle(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.trouble.case.is_none()
            || self.trouble.offered
            || self.screen != Screen::Home
            || self.locked()
            || self.card_working()
            || self.pending_list
            || self.drive_active()
            || self.toast.is_some()
        {
            return;
        }
        self.trouble.offered = true;
        self.open(now, Screen::CardNotReadable, fx);
    }

    fn not_readable(&self) -> Option<CardNotReadableView> {
        Some(CardNotReadableView {
            case: self.trouble.case?,
            encrypted: self.card_encrypted(),
            battery: self.shown_battery(),
            glyph: Default::default(),
        })
    }

    /// "Card not readable", drawn while the card still waits for the choice.
    pub(super) fn not_readable_view(&self) -> Option<ViewModel> {
        self.not_readable().map(ViewModel::CardNotReadable)
    }

    /// The presses on "Card not readable": A short asks to format, B short chooses plain where it is offered; A long is BACK.
    pub(super) fn trouble_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        let Some(view) = self.not_readable() else {
            return self.back(now, fx);
        };
        if self.trouble.choosing {
            return;
        }
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => {
                let kind = match view.format() {
                    CardFormat::Encrypted => DialogKind::CardEncrypt,
                    CardFormat::Plain => DialogKind::CardPlain,
                };
                let under = Box::new(Place::new(Screen::CardNotReadable));
                self.enter_with(now, Screen::Dialog { kind, under }, false, fx);
                fx.push(Effect::Render);
            }
            (Target::B, GestureKind::Short) if view.plain_offered() => {
                self.trouble.choosing = true;
                fx.push(Effect::Store(StoreCmd::Card(CardJob::UsePlain)));
            }
            _ => {}
        }
    }

    /// The presses on the question that formats: YES once the guard has passed, NO and A long at once.
    pub(super) fn trouble_dialog_gesture(
        &mut self,
        now: Millis,
        gesture: Gesture,
        kind: DialogKind,
        fx: &mut Vec<Effect>,
    ) {
        let guarded = gesture.pressed_at.saturating_since(self.entered) >= P_DIALOG_GUARD;
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) if guarded => {
                self.timers.remove(super::Timer::Dialog);
                let format = if kind == DialogKind::CardEncrypt {
                    CardFormat::Encrypted
                } else {
                    CardFormat::Plain
                };
                self.trouble_format(now, format, fx);
            }
            (Target::B, GestureKind::Short) | (Target::A, GestureKind::Long) => {
                self.cancel_dialog(now, fx);
            }
            _ => {}
        }
    }

    /// YES: the store thread formats the card (`Format encrypted` on the stored key, or the plain format); Home shows the formatting card.
    fn trouble_format(&mut self, now: Millis, format: CardFormat, fx: &mut Vec<Effect>) {
        if self.locked() || self.card_working() || self.trouble.case.is_none() {
            return self.cancel_dialog(now, fx);
        }
        let job = match format {
            CardFormat::Encrypted => CardJob::FormatEncrypted,
            CardFormat::Plain => CardJob::TurnOff,
        };
        self.nav.dialog_over();
        self.card_start(now, format, job, fx);
        self.go_home(now, fx);
    }

    /// The store thread mounted the card as plain and stored the choice.
    pub(super) fn plain_chosen(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.trouble.choosing = false;
        self.trouble.plain = true;
        self.go_home(now, fx);
        self.card_changed(now, fx);
    }

    /// The store thread could not store the choice or mount the card as plain: nothing changed, the owner is told why.
    /// `false` when no choice was waiting (the failure is a format job's).
    pub(super) fn plain_failed(
        &mut self,
        now: Millis,
        why: CardFailure,
        fx: &mut Vec<Effect>,
    ) -> bool {
        if !std::mem::take(&mut self.trouble.choosing) {
            return false;
        }
        self.show_toast(now, ToastKind::CardFailed(why), fx);
        fx.push(Effect::Render);
        true
    }

    /// A format job ended: every job writes `card.plain` off before its first step, so the choice is over, done or failed.
    pub(super) fn plain_choice_over(&mut self) {
        self.trouble.plain = false;
    }

    /// Whether a "Use plain for now" is waiting for the store thread (the page and tests read it).
    pub fn card_choosing_plain(&self) -> bool {
        self.trouble.choosing
    }
}

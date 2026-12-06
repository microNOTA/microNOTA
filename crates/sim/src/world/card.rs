// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Turning card encryption on and off in the `World`, and the cards it does not mount: what the store thread does for `StoreCmd::Card` and
//! for a card that is refused. `card_case` says what is in the slot when it is not the device's own card; `card_header` says the card holds the
//! encrypted layout; the reset's two card steps (`CardSlot`) follow `nota_core::cardcrypt::wipe_of`. The secret is a counter
//! (`[n; 16]`; the board draws it from the hardware generator), the settings are a `CardSetting` written in the real order
//! (`turn_on`, `turn_off`); `card_foreign` is the secret another device's card in the slot was formatted with, which an adopt checks (`adopt_check`), the card is emptied (`wipe_tree`) when the format is done, and every step is announced before it
//! starts. `card_held` stops the job after its first step until `release_card`; `card_fails` makes the next job fail at its
//! second step, after the settings of a turn-on were written (the turn-on writes them first).

use nota_core::app::StoreEvent;
use nota_core::cardcrypt::{
    adopt_check, wipe_of, CardClass, CardEvent, CardFailure, CardFormat, CardJob, CardSecret,
    CardSetting, Header, SettingWrite, Step, Unreadable, Wipe,
};
use nota_storage::wipe::wipe_tree;
use nota_storage::MemVfs;

use super::World;

impl World {
    /// The store thread's work for a card job (the tests hand it jobs the application did not ask for, as the page does).
    pub fn card_job(&mut self, job: CardJob) {
        match job {
            CardJob::Draw => {
                self.card_draws = self.card_draws.wrapping_add(1);
                let secret = CardSecret::from_bytes([self.card_draws; 16]);
                self.card_reply(CardEvent::Drawn(Box::new(secret)));
            }
            CardJob::TurnOn(secret) => {
                let writes = CardSetting::turn_on(*secret);
                for write in &writes {
                    self.card_setting.apply(write);
                }
                self.card_run(CardFormat::Encrypted);
            }
            CardJob::TurnOff => {
                self.card_run(CardFormat::Plain);
            }
            CardJob::FormatEncrypted => {
                if self.card_setting.encrypted() {
                    self.card_write(&CardSetting::format_kept());
                    self.card_run(CardFormat::Encrypted);
                } else {
                    self.card_reply(CardEvent::Failed {
                        why: CardFailure::Failed,
                        on: false,
                    });
                }
            }
            CardJob::Adopt(secret) => self.card_adopt(&secret),
            CardJob::UsePlain => match self.card_fails.take() {
                Some(why) => {
                    let on = self.card_setting.encrypted();
                    self.card_reply(CardEvent::Failed { why, on });
                }
                None => {
                    self.card_write(&CardSetting::use_plain());
                    self.card_reply(CardEvent::PlainChosen);
                }
            },
        }
    }

    /// The store thread's adopt: sector 0 of the card in the slot is read (`card_foreign`'s header, or nothing of ours), the code is checked
    /// against it by `adopt_check`, and only a match writes the settings and mounts; nothing is erased or formatted.
    fn card_adopt(&mut self, secret: &CardSecret) {
        if let Some(why) = self.card_fails.take() {
            let on = self.card_setting.encrypted();
            return self.card_reply(CardEvent::Failed { why, on });
        }
        let sector0 = match &self.card_foreign {
            Some(other) => Header::new(1 << 22, other).encode().to_vec(),
            None => vec![0; 512],
        };
        if adopt_check(&sector0, secret).is_err() {
            return self.card_reply(CardEvent::WrongCode);
        }
        self.card_write(&CardSetting::turn_on(secret.clone()));
        self.card_case = None;
        self.card_foreign = None;
        self.card_header = true;
        self.card_reply(CardEvent::Adopted);
    }

    fn card_write(&mut self, writes: &[SettingWrite]) {
        for write in writes {
            self.card_setting.apply(write);
        }
    }

    /// Why the card in the slot is not mounted, as the store thread's mount decides (`cardcrypt::pick`).
    pub fn card_refusal(&self) -> Option<Unreadable> {
        match self.card_case? {
            Unreadable::Plain if self.card_setting.allow_plain() => None,
            case => Some(case),
        }
    }

    pub(super) fn reply_refused(&mut self) {
        if let Some(case) = self.card_refusal() {
            self.reply(StoreEvent::CardRefused(case));
        }
    }

    /// The reset's card steps for this world's card, to run on the fakes in the plan's order.
    pub(super) fn card_slot(&self) -> CardSlot {
        CardSlot {
            setting: self.card_setting.clone(),
            case: self.card_case,
            header: self.card_header,
            foreign: self.card_foreign.clone().or_else(|| {
                self.card_header
                    .then(|| self.card_setting.secret().cloned())
                    .flatten()
            }),
            erases: self.card_erases,
        }
    }

    fn card_steps(format: CardFormat) -> &'static [Step] {
        match format {
            CardFormat::Encrypted => &[Step::Erase, Step::Header, Step::Format],
            CardFormat::Plain => &[Step::Erase, Step::Format],
        }
    }

    fn card_run(&mut self, format: CardFormat) {
        let steps = Self::card_steps(format);
        self.card_reply(CardEvent::Step(steps[0]));
        if self.card_held {
            self.held_card = Some(format);
        } else {
            self.card_finish(format);
        }
    }

    /// The held job goes on.
    pub fn release_card(&mut self) {
        if let Some(format) = self.held_card.take() {
            self.card_finish(format);
        }
    }

    fn card_finish(&mut self, format: CardFormat) {
        let steps = Self::card_steps(format);
        self.card_reply(CardEvent::Step(steps[1]));
        if let Some(why) = self.card_fails.take() {
            let on = self.card_setting.encrypted();
            self.card_reply(CardEvent::Failed { why, on });
            return;
        }
        if let Some(last) = steps.get(2) {
            self.card_reply(CardEvent::Step(*last));
        }
        let _ = wipe_tree(&mut self.store.card.clone(), "");
        self.card_erases += 1;
        self.store.present = true;
        self.card_case = None;
        self.card_header = format == CardFormat::Encrypted;
        if format == CardFormat::Plain {
            self.card_write(&CardSetting::turn_off());
        }
        self.card_reply(CardEvent::Done(format));
    }

    fn card_reply(&mut self, event: CardEvent) {
        self.reply(StoreEvent::Card(event));
    }
}

/// What the reset boot knows of the card and the card's settings while it runs its steps.
pub(super) struct CardSlot {
    pub setting: CardSetting,
    case: Option<Unreadable>,
    header: bool,
    /// The secret the card's header was made with, kept while the header is (a reset that keeps the card leaves it for an adopt).
    foreign: Option<CardSecret>,
    erases: u32,
}

impl CardSlot {
    /// `ResetStep::DestroyCardKey`: the key goes from the settings; nothing of the card is touched.
    pub fn destroy_key(&mut self) {
        self.setting.apply(&SettingWrite::Key(None));
    }

    /// What sector 0 says, as the reset reads it: a header (the device's, whatever the key), plain FAT, or neither.
    fn class(&self) -> CardClass {
        let header = || Header::new(1 << 22, &CardSecret::from_bytes([0; 16]));
        match (self.header, self.case) {
            (true, _) | (_, Some(Unreadable::AnotherDevice)) => CardClass::AnotherDevice(header()),
            (_, Some(Unreadable::Unknown)) => CardClass::Unreadable,
            _ => CardClass::PlainFat,
        }
    }

    /// `ResetStep::WipeCard`.
    pub fn wipe(&mut self, card: &mut MemVfs) {
        match wipe_of(&self.class()) {
            Wipe::Files => {
                let _ = wipe_tree(card, "");
            }
            Wipe::EraseAndFormat => {
                let _ = wipe_tree(card, "");
                self.erases += 1;
                (self.case, self.header, self.foreign) = (None, false, None);
            }
            Wipe::Skip => {}
        }
    }

    /// The next world holds what the steps left: a card that kept its header, with its key gone, is another device's card.
    pub fn leave(self, world: &mut World) {
        world.card_setting = self.setting;
        world.card_erases = self.erases;
        world.card_header = self.header;
        world.card_foreign = self.foreign.filter(|_| self.header);
        world.card_case = match (self.header, self.case) {
            (true, _) if !world.card_setting.encrypted() => Some(Unreadable::AnotherDevice),
            (_, case) => case,
        };
    }
}

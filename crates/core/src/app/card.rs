// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Turning card encryption on and off in the application: the page asks (`WebEvent::Card`)
//! and is answered with `Effect::WebCard`; the device shows the formatting card while the store thread works and a toast when it is done.
//!
//! **On:** `Begin(Encrypted)` draws the secret (`CardJob::Draw`, the store thread's random source), the answer carries the recovery code
//! once (`CardReply::Code`), the pending secret waits in RAM only, and `Confirm` with the end of the code (`TAIL_SYMBOLS` symbols) starts
//! `CardJob::TurnOn`; a wrong tail leaves the code pending (`Mismatch`). **Off:** `Begin(Plain)` starts `CardJob::TurnOff` at once (the page
//! asked its own confirmation; there is nothing to write down). The pending secret is dropped by `Cancel`, a second `Begin`, the end of web
//! mode and the lock; it is never written anywhere before the confirm, so a turn-on the owner walks away from leaves nothing behind.
//!
//! While the job runs (`Stage::Working`) the view is the formatting card, no gesture acts, the device does not sleep, and every further ask
//! is refused `Busy`. The job's end reloads the card as a new one (`card_changed`: the library, the agenda and the queues start from what is
//! on it) and raises `CardReady` or `CardFailed`. **Adopt** (`CardAsk::Adopt`, a card another device encrypted): the typed recovery code is
//! checked as a code here, `CardJob::Adopt` has the store thread check it against the card's header, and `CardEvent::Adopted` turns encryption
//! on with that key and reads the card as it is (`CardAdopted`); a code that is not the card's is `WrongCode` and nothing is written. Tests: `app/tests/card_switch.rs`, `crates/sim/tests/card_switch.rs`.

use super::{App, Effect, StoreCmd};
use crate::cardcrypt::{
    CardAsk, CardEvent, CardFailure, CardFormat, CardJob, CardRefusal, CardReply, CardSecret, Code,
    Pending, Step, Unreadable,
};
use crate::list::Select;
use crate::time::Millis;
use crate::view::{CardBusyView, ToastKind, ViewModel};
use crate::web::Ticket;

/// Where the card switch stands.
#[derive(Debug, Default)]
enum Stage {
    #[default]
    Idle,
    /// The secret was asked for; the code goes to this ticket when it arrives.
    Drawing(Ticket),
    /// The code was handed out; the owner has to type its end back.
    Code(Pending),
    /// The store thread formats the card.
    Working { format: CardFormat, step: Step },
    /// The store thread reads the card's header with the recovery code the owner typed; the answer goes to this ticket.
    Adopting(Ticket),
}

/// What the application keeps of the card switch.
#[derive(Debug, Default)]
pub(super) struct CardSwitch {
    /// `card.on` as the settings hold it; false until `set_card_encrypted`.
    on: bool,
    stage: Stage,
}

impl CardSwitch {
    pub(super) fn working(&self) -> bool {
        matches!(self.stage, Stage::Working { .. })
    }

    fn adopting(&self) -> bool {
        matches!(self.stage, Stage::Adopting(_))
    }
}

impl App {
    /// `card.on` as stored, once at start (the executor reads the settings before it hands over the first event).
    pub fn set_card_encrypted(&mut self, on: bool) {
        self.card_switch.on = on;
    }

    /// Whether card encryption is on, as the application knows it.
    pub fn card_encrypted(&self) -> bool {
        self.card_switch.on
    }

    /// The kind the device is formatting the card to now, `None` while no job runs (the page's Card section waits on it).
    pub fn card_formatting(&self) -> Option<CardFormat> {
        match &self.card_switch.stage {
            Stage::Working { format, .. } => Some(*format),
            _ => None,
        }
    }

    /// Why a switch cannot start or go on now: the first condition that does not hold.
    fn card_blocked(&self, format: Option<CardFormat>) -> Option<CardRefusal> {
        if self.locked() {
            return Some(CardRefusal::Locked);
        }
        if self.card_switch.working() || self.card_switch.adopting() || self.download_going {
            return Some(CardRefusal::Busy);
        }
        if !self.card_ok {
            return Some(CardRefusal::NoCard);
        }
        if self.card_in_use() {
            return Some(CardRefusal::Busy);
        }
        match format {
            Some(CardFormat::Encrypted) if self.card_switch.on => Some(CardRefusal::AlreadyThere),
            Some(CardFormat::Plain) if !self.card_switch.on => Some(CardRefusal::AlreadyThere),
            _ => None,
        }
    }

    /// Something else holds the card: a recording, a playback, a sync session, a look or an install.
    fn card_in_use(&self) -> bool {
        self.download_blocked() || self.tx.is_running() || self.look.busy() || self.install.active()
    }

    /// Why an adopt cannot start now. The card in the slot is refused by definition (it counts as missing), so this is not `card_blocked`:
    /// what is needed is the store thread's word that the card holds another device's header.
    fn adopt_blocked(&self) -> Option<CardRefusal> {
        if self.locked() {
            return Some(CardRefusal::Locked);
        }
        if self.card_switch.working() || self.card_switch.adopting() || self.download_going {
            return Some(CardRefusal::Busy);
        }
        if self.card_in_use() {
            return Some(CardRefusal::Busy);
        }
        (self.trouble_case() != Some(Unreadable::AnotherDevice))
            .then_some(CardRefusal::NotAdoptable)
    }

    pub(super) fn page_card(
        &mut self,
        now: Millis,
        ticket: Ticket,
        ask: CardAsk,
        fx: &mut Vec<Effect>,
    ) {
        let reply = match ask {
            CardAsk::Begin(format) => self.card_begin(now, ticket, format, fx),
            CardAsk::Confirm(typed) => self.card_confirm(now, &typed.0, fx),
            CardAsk::Adopt(typed) => self.card_adopt(&typed.0, ticket, fx),
            CardAsk::Cancel if self.card_switch.working() || self.card_switch.adopting() => {
                Some(CardReply::Refused(CardRefusal::Busy))
            }
            CardAsk::Cancel => {
                self.card_switch.stage = Stage::Idle;
                Some(CardReply::Cancelled)
            }
        };
        if let Some(reply) = reply {
            fx.push(Effect::WebCard(ticket, reply));
        }
    }

    /// `None`: the answer comes later (the secret is being drawn).
    fn card_begin(
        &mut self,
        now: Millis,
        ticket: Ticket,
        format: CardFormat,
        fx: &mut Vec<Effect>,
    ) -> Option<CardReply> {
        if let Some(why) = self.card_blocked(Some(format)) {
            return Some(CardReply::Refused(why));
        }
        match format {
            CardFormat::Encrypted => {
                self.card_switch.stage = Stage::Drawing(ticket);
                fx.push(Effect::Store(StoreCmd::Card(CardJob::Draw)));
                None
            }
            CardFormat::Plain => {
                self.card_start(now, CardFormat::Plain, CardJob::TurnOff, fx);
                Some(CardReply::Started)
            }
        }
    }

    fn card_confirm(
        &mut self,
        now: Millis,
        typed: &str,
        fx: &mut Vec<Effect>,
    ) -> Option<CardReply> {
        if self.card_switch.working() || self.card_switch.adopting() {
            return Some(CardReply::Refused(CardRefusal::Busy));
        }
        let Stage::Code(pending) = std::mem::take(&mut self.card_switch.stage) else {
            return Some(CardReply::Refused(CardRefusal::NoCode));
        };
        if let Some(why) = self.card_blocked(Some(CardFormat::Encrypted)) {
            self.card_switch.stage = Stage::Code(pending);
            return Some(CardReply::Refused(why));
        }
        match pending.confirm(typed) {
            Ok(secret) => {
                let job = CardJob::TurnOn(Box::new(secret));
                self.card_start(now, CardFormat::Encrypted, job, fx);
                Some(CardReply::Started)
            }
            Err(pending) => {
                self.card_switch.stage = Stage::Code(pending);
                Some(CardReply::Mismatch)
            }
        }
    }

    /// `None`: the answer comes with the store thread's (it reads the card's header). A text that is no recovery code is answered here and
    /// the device is not asked; a pending turn-on is dropped when the job starts (the owner chose another way for this card).
    fn card_adopt(
        &mut self,
        typed: &str,
        ticket: Ticket,
        fx: &mut Vec<Effect>,
    ) -> Option<CardReply> {
        if let Some(why) = self.adopt_blocked() {
            return Some(CardReply::Refused(why));
        }
        let Ok(secret) = CardSecret::from_recovery_text(typed) else {
            return Some(CardReply::BadCode);
        };
        self.card_switch.stage = Stage::Adopting(ticket);
        fx.push(Effect::Store(StoreCmd::Card(CardJob::Adopt(Box::new(
            secret,
        )))));
        None
    }

    pub(super) fn card_start(
        &mut self,
        now: Millis,
        format: CardFormat,
        job: CardJob,
        fx: &mut Vec<Effect>,
    ) {
        self.card_switch.stage = Stage::Working {
            format,
            step: Step::Erase,
        };
        self.touch(now);
        fx.push(Effect::Store(StoreCmd::Card(job)));
        fx.push(Effect::Render);
    }

    pub(super) fn on_card_store(&mut self, now: Millis, event: CardEvent, fx: &mut Vec<Effect>) {
        match event {
            CardEvent::Drawn(secret) => self.card_drawn(*secret, fx),
            CardEvent::Step(next) => {
                if let Stage::Working { step, .. } = &mut self.card_switch.stage {
                    *step = next;
                    fx.push(Effect::Render);
                }
            }
            CardEvent::Done(format) => {
                self.card_switch.on = format == CardFormat::Encrypted;
                self.plain_choice_over();
                self.card_ended(now, ToastKind::CardReady(format), fx);
            }
            CardEvent::PlainChosen => self.plain_chosen(now, fx),
            CardEvent::Adopted => self.card_adopted(now, fx),
            CardEvent::WrongCode => self.card_wrong_code(fx),
            CardEvent::Failed { why, on } => self.card_failed(now, why, on, fx),
        }
    }

    /// The code opened the card and the store thread keeps its key: encryption is on, the card is mounted, the files on it are the other
    /// device's memos. The card is read as a new one.
    fn card_adopted(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if let Stage::Adopting(ticket) = std::mem::take(&mut self.card_switch.stage) {
            fx.push(Effect::WebCard(ticket, CardReply::Adopted));
        }
        self.card_switch.on = true;
        self.plain_choice_over();
        self.adopt_leaves_the_offer(now, fx);
        self.card_ended(now, ToastKind::CardAdopted, fx);
    }

    /// The code is not this card's: nothing was written, the card is still waiting.
    fn card_wrong_code(&mut self, fx: &mut Vec<Effect>) {
        if let Stage::Adopting(ticket) = std::mem::take(&mut self.card_switch.stage) {
            fx.push(Effect::WebCard(ticket, CardReply::WrongCode));
        }
    }

    fn card_drawn(&mut self, secret: crate::cardcrypt::CardSecret, fx: &mut Vec<Effect>) {
        let Stage::Drawing(ticket) = self.card_switch.stage else {
            return;
        };
        let mut pending = Pending::new(secret);
        let code = pending.take_code().unwrap_or_default();
        self.card_switch.stage = Stage::Code(pending);
        fx.push(Effect::WebCard(ticket, CardReply::Code(Code(code))));
    }

    fn card_failed(&mut self, now: Millis, why: CardFailure, on: bool, fx: &mut Vec<Effect>) {
        if self.plain_failed(now, why, fx) {
            return;
        }
        match std::mem::take(&mut self.card_switch.stage) {
            Stage::Drawing(ticket) => {
                fx.push(Effect::WebCard(
                    ticket,
                    CardReply::Refused(CardRefusal::Failed),
                ));
            }
            Stage::Adopting(ticket) => {
                let why = if why == CardFailure::Gone {
                    CardRefusal::NoCard
                } else {
                    CardRefusal::Failed
                };
                fx.push(Effect::WebCard(ticket, CardReply::Refused(why)));
            }
            Stage::Working { .. } => {
                self.card_switch.on = on;
                self.plain_choice_over();
                self.card_ended(now, ToastKind::CardFailed(why), fx);
            }
            stage => self.card_switch.stage = stage,
        }
    }

    /// The job is over: the card is a new one for everything that read the old one, and the owner is told.
    fn card_ended(&mut self, now: Millis, toast: ToastKind, fx: &mut Vec<Effect>) {
        self.card_switch.stage = Stage::Idle;
        self.card_changed(now, fx);
        self.touch(now);
        self.show_toast(now, toast, fx);
        fx.push(Effect::Render);
    }

    pub(super) fn card_changed(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.card_ok = false;
        self.trouble_forget();
        self.agenda_reset();
        self.org_card_lost(now, fx);
        self.list.load([], Select::First);
        self.load_list(now, Select::First, fx);
    }

    /// Runs at the end of every event: a code nobody can read any more is dropped (web mode ended, the lock closed).
    pub(super) fn card_settle(&mut self) {
        let waiting = matches!(self.card_switch.stage, Stage::Drawing(_) | Stage::Code(_));
        // An `Adopting` stage waits for the store thread's answer whatever the page does: the job is under way.
        if waiting && (!self.web.is_on() || self.locked()) {
            self.card_switch.stage = Stage::Idle;
        }
    }

    /// The formatting card, while the job runs.
    pub(super) fn card_busy_view(&self) -> Option<ViewModel> {
        let Stage::Working { format, step } = &self.card_switch.stage else {
            return None;
        };
        Some(ViewModel::CardBusy(CardBusyView {
            kind: *format,
            step: *step,
            battery: self.shown_battery(),
            glyph: Default::default(),
        }))
    }

    /// No press acts while the job runs: nothing may start on a card that is being erased.
    pub(super) fn card_working(&self) -> bool {
        self.card_switch.working()
    }
}

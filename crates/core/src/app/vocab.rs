// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The vocabulary list in the application: the list the
//! device runs with, set at boot from `Settings::vocab`, changed by `WebEvent::Vocab` (an add or
//! a remove, applied here to the newest list there is, so two quick edits do not undo each other)
//! and by an import (`SettingsChange::Vocab`). An edit is stored first and applied when the
//! executor wrote it, like every setting of the page. The words are never logged.
//!
//! `App::{vocab, set_vocab}`, `App::vocab_asked`. The uploads read the list
//! for the spelling hints.

use super::{App, Effect};
use crate::settings::{Invalid, SettingsChange};
use crate::vocab::VocabEdit;
use crate::vocab::{VocabRefused, Vocabulary};
use crate::web::{Ticket, WebReply};

impl App {
    /// The list as the application runs with it.
    pub fn vocab(&self) -> &Vocabulary {
        &self.vocab
    }

    /// The list at boot (call before `start`, with `Settings::vocab`).
    pub fn set_vocab(&mut self, vocab: Vocabulary) {
        self.vocab = vocab;
    }

    /// The newest list there will be: the last one queued for a write, else the running one.
    fn vocab_latest(&self) -> &Vocabulary {
        let queued = self
            .pending_settings
            .iter()
            .rev()
            .find_map(|(_, change)| match change {
                SettingsChange::Vocab(list) => Some(list),
                _ => None,
            });
        queued.unwrap_or(&self.vocab)
    }

    /// The page's add or remove (`WebEvent::Vocab`).
    pub(super) fn vocab_asked(&mut self, ticket: Ticket, edit: &VocabEdit, fx: &mut Vec<Effect>) {
        match self.vocab_latest().edited(edit) {
            Ok(next) => {
                let change = SettingsChange::Vocab(next);
                self.pending_settings
                    .push_back((Some(ticket), change.clone()));
                fx.push(Effect::PersistSettings(change));
            }
            Err(VocabRefused::Missing) => fx.push(Effect::WebReply(ticket, WebReply::AlreadyGone)),
            Err(why) => fx.push(Effect::WebReply(
                ticket,
                WebReply::Invalid(Invalid::Vocab(why)),
            )),
        }
    }
}

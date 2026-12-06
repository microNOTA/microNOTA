// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The vocabulary list's routes: `POST /settings/vocab`
//! (`word`: add) and `POST /settings/vocab/remove` (`word`: remove). Every `POST` takes the
//! cross-site rule first. The application is the authority on the list: it applies
//! the edit to its newest list and names the refusal (a word that is too long, a full list,
//! an unprintable character, a duplicate apart from case); a refusal is the Transcription section
//! again with the word as typed and the reason, and nothing is saved. The words are never logged.
//!
//! `vocab::{add, remove}`; `WebBackend::{vocabulary, vocab_edit}`, `FakeBackend` keeps the list.

use nota_core::settings::Invalid;
use nota_core::vocab::VocabEdit;
use nota_core::web::WebReply;

use super::see_other;
use super::settings::{changing_form, refused, settings_location};
use crate::backend::WebBackend;
use crate::http::{Request, Response};
use crate::pages::settings::{Refused, SettingsSection};
use crate::pages::{strings, Notice};

fn back(notice: Notice) -> Response {
    see_other(settings_location(
        SettingsSection::Transcription,
        Some(notice),
    ))
}

/// `POST /settings/vocab`.
pub(super) fn add(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let typed = form.get(strings::F_VOCAB_WORD).unwrap_or_default();
    match backend.vocab_edit(VocabEdit::Add(typed.to_string())) {
        WebReply::Saved => back(Notice::VocabAdded),
        WebReply::Invalid(Invalid::Vocab(reason)) => refused(
            backend,
            &backend.settings(),
            Refused::Vocab { typed, reason },
        ),
        _ => back(Notice::NotSaved),
    }
}

/// `POST /settings/vocab/remove`: a word that is gone counts as removed.
pub(super) fn remove(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let word = form.get(strings::F_VOCAB_WORD).unwrap_or_default();
    match backend.vocab_edit(VocabEdit::Remove(word.to_string())) {
        WebReply::Saved | WebReply::AlreadyGone => back(Notice::VocabRemoved),
        _ => back(Notice::NotSaved),
    }
}

#[cfg(test)]
mod tests;

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The owner's own signing key: `GET /settings/update/key` (the form for a pasted public PEM),
//! `POST /settings/update/key` (`pem`: the fingerprint and the question; with `confirm=1` the key
//! is stored), `GET /settings/update/key/remove`
//! (the question) and `POST /settings/update/key/remove` (`confirm=1`). Every `POST` takes the
//! cross-site rule first and, like every
//! page, sits behind the password. Only an open device takes a key
//! (`pages::settings::keys_editable`): a locked chip's keys are its eFuses.
//! A refused text is answered by its reason only; the text is never repeated, so a private key
//! pasted by mistake is not sent back.
//!
//! `WebBackend::{about, change}` with `SettingsChange::{SetOwnerKey, RemoveOwnerKey}`.

use nota_core::about::AboutFacts;
use nota_core::settings::SettingsChange;
use nota_core::update::keys::OwnerKey;
use nota_core::web::WebReply;

use super::settings::{changing_form, settings_location};
use super::{page, readouts, see_other};
use crate::backend::WebBackend;
use crate::http::{Request, Response, StatusCode};
use crate::pages::settings::{key_add, key_confirm, key_remove, keys_editable, SettingsSection};
use crate::pages::{strings, Notice};

fn back(notice: Notice) -> Response {
    see_other(settings_location(SettingsSection::Update, Some(notice)))
}

/// The facts of an open device that can take the key; nothing for any other.
fn open_device(backend: &dyn WebBackend) -> Option<AboutFacts> {
    backend.about().filter(keys_editable)
}

/// `GET /settings/update/key`.
pub(super) fn add_form(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    if open_device(backend).is_none() {
        return back(Notice::UpdateNotNow);
    }
    page(StatusCode::OK, key_add(None, &readouts(backend)))
}

/// `POST /settings/update/key`.
pub(super) fn add(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let Some(about) = open_device(backend) else {
        return back(Notice::UpdateNotNow);
    };
    let key = match OwnerKey::parse(form.get(strings::F_KEY_PEM).unwrap_or_default()) {
        Ok(key) => key,
        Err(error) => {
            return page(
                StatusCode::UNPROCESSABLE,
                key_add(Some(error), &readouts(backend)),
            )
        }
    };
    let digest = key.digest();
    let already = about
        .keys
        .iter()
        .find(|k| k.digest == digest)
        .map(|k| k.name);
    if form.get(strings::F_KEY_CONFIRM) != Some("1") || already.is_some() {
        let replaces = about.owner().is_some_and(|owner| owner.digest != digest);
        return page(
            StatusCode::OK,
            key_confirm(&key, already, replaces, &readouts(backend)),
        );
    }
    match backend.change(SettingsChange::SetOwnerKey(key)) {
        WebReply::Saved => back(Notice::KeyAdded),
        _ => back(Notice::NotSaved),
    }
}

/// `GET /settings/update/key/remove`.
pub(super) fn confirm_remove(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let Some(owner) = open_device(backend).and_then(|about| about.owner().copied()) else {
        return back(Notice::UpdateNotNow);
    };
    page(
        StatusCode::OK,
        key_remove(&owner.digest, &readouts(backend)),
    )
}

/// `POST /settings/update/key/remove`.
pub(super) fn remove(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    if !open_device(backend).is_some_and(|about| about.owner().is_some()) {
        return back(Notice::UpdateNotNow);
    }
    if form.get(strings::F_KEY_CONFIRM) != Some("1") {
        return see_other("/settings/update/key/remove".to_owned());
    }
    match backend.change(SettingsChange::RemoveOwnerKey) {
        WebReply::Saved => back(Notice::KeyRemovedOwn),
        _ => back(Notice::NotSaved),
    }
}

#[cfg(test)]
mod tests;

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Password and API group's routes: `POST /settings/password` (set, or change with the current
//! one), `GET`/`POST /settings/password/remove` (the question with the token count, then the
//! removal), `POST /settings/tokens` (make; the answer is the one page that shows the token) and
//! `POST /settings/tokens/revoke`. Every `POST` takes the cross-site rule first. A refusal is the
//! settings page again with the reason; what was typed as a password is never in it. Sessions end
//! in the backend when the password changes or goes, so nothing here clears them.
//!
//! `POST /settings/password`, `GET` and `POST /settings/password/remove`, `POST /settings/tokens`
//! (the answer page shows the token once), `POST /settings/tokens/revoke` (`name` field);
//! `dev_server --password`; the Log out form posts `/logout`.

use nota_core::auth::{AuthError, Scope};

use super::settings::{changing_form, refused, settings_location};
use super::{page, readouts, see_other};
use crate::backend::WebBackend;
use crate::http::{Request, Response, StatusCode};
use crate::pages::password::{self, Refusal, View};
use crate::pages::settings::{Refused, SettingsSection};
use crate::pages::{strings, Notice};

/// The password and the tokens the page shows.
pub(super) fn view(backend: &dyn WebBackend) -> View {
    let password_set = backend.password_set();
    View {
        password_set,
        tokens: if password_set {
            backend.api_tokens()
        } else {
            Vec::new()
        },
    }
}

fn refusal(backend: &dyn WebBackend, why: Refusal<'_>) -> Response {
    refused(backend, &backend.settings(), Refused::Password(why))
}

/// `POST /settings/password` (`current` when one is set, `password`, `again`). The
/// current password is checked first; a wrong one changes nothing.
pub(super) fn save(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    if backend.password_set() {
        let current = form.get(strings::F_PW_CURRENT).unwrap_or_default();
        if !backend.check_password(current) {
            return refusal(backend, Refusal::Current);
        }
    }
    let new = form.get(strings::F_PW_NEW).unwrap_or_default();
    if form.get(strings::F_PW_AGAIN) != Some(new) {
        return refusal(backend, Refusal::Mismatch);
    }
    match backend.set_password(new) {
        Ok(()) => see_other(settings_location(
            SettingsSection::Access,
            Some(Notice::PasswordSaved),
        )),
        Err(reason @ AuthError::Password(_)) => refusal(backend, Refusal::Password(reason)),
        Err(_) => see_other(settings_location(
            SettingsSection::Access,
            Some(Notice::NotSaved),
        )),
    }
}

/// `GET /settings/password/remove`: the question, with the number of tokens it also revokes. With
/// no password there is nothing to remove.
pub(super) fn confirm_remove(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    if !backend.password_set() {
        return see_other(settings_location(SettingsSection::Access, None));
    }
    page(
        StatusCode::OK,
        password::confirm_remove(backend.api_tokens().len(), &readouts(backend)),
    )
}

/// `POST /settings/password/remove`: the password and every token go in one write.
pub(super) fn remove(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    if let Err(refusal) = changing_form(request) {
        return refusal;
    }
    if !backend.password_set() {
        return see_other(settings_location(SettingsSection::Access, None));
    }
    let notice = match backend.remove_password() {
        Ok(()) => Notice::PasswordRemoved,
        Err(_) => Notice::NotSaved,
    };
    see_other(settings_location(SettingsSection::Access, Some(notice)))
}

/// `POST /settings/tokens` (`name`): only while a password is set. The answer is the
/// page that shows the token once; it is not kept by the browser.
pub(super) fn make_token(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let name = form.get(strings::F_TOKEN_NAME).unwrap_or_default();
    let scope = match form.get(strings::F_TOKEN_SCOPE) {
        None | Some(strings::SCOPE_READ) => Scope::Read,
        Some(strings::SCOPE_WRITE) => Scope::Write,
        Some(_) => {
            return see_other(settings_location(
                SettingsSection::Access,
                Some(Notice::NotSaved),
            ))
        }
    };
    if scope == Scope::Write && form.get(strings::F_TOKEN_CONFIRM) != Some("1") {
        return page(
            StatusCode::OK,
            password::confirm_write_token(name, &readouts(backend)),
        );
    }
    match backend.add_token_scoped(name, scope) {
        Ok(token) => page(
            StatusCode::OK,
            password::token_made(&token, &readouts(backend)),
        ),
        Err(reason @ (AuthError::Token(_) | AuthError::NoPassword)) => {
            refusal(backend, Refusal::Token { name, reason })
        }
        Err(_) => see_other(settings_location(
            SettingsSection::Access,
            Some(Notice::NotSaved),
        )),
    }
}

/// `POST /settings/tokens/revoke` (`name`): refused from the next request on.
pub(super) fn revoke_token(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let notice = match backend.revoke_token(form.get(strings::F_TOKEN_NAME).unwrap_or_default()) {
        Ok(()) => Notice::TokenRevoked,
        Err(AuthError::NoSuchToken) => Notice::TokenGone,
        Err(_) => Notice::NotSaved,
    };
    see_other(settings_location(SettingsSection::Access, Some(notice)))
}

#[cfg(test)]
mod tests;

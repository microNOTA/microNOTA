// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Prices group's routes: `POST /settings/prices` (`price_tx`, `price_in`, `price_out`, in US
//! dollars) and `POST /settings/prices/reset` (the reference prices again). Every `POST` takes the
//! cross-site rule first. The page validates with core's rules before anything reaches the device
//! (a positive amount within the field's bound, at most six decimals); a refusal is the settings
//! page again with the form as typed and the reason, and nothing is saved.
//!
//! `POST /settings/prices` (`price_tx`, `price_in`, `price_out`) and `/settings/prices/reset`;
//! `WebBackend::prices`, `FakeBackend` keeps them; `input.price` in `more.css`.

use nota_core::settings::SettingsChange;
use nota_core::usage::Prices;
use nota_core::web::WebReply;

use super::see_other;
use super::settings::{changing_form, refused, settings_location};
use crate::backend::WebBackend;
use crate::http::{Request, Response};
use crate::pages::prices::{self, Typed};
use crate::pages::settings::{Refused, SettingsSection};
use crate::pages::{strings, Notice};

/// `POST /settings/prices`.
pub(super) fn save(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let typed = Typed {
        tx: form.get(strings::F_PRICE_TX).unwrap_or_default(),
        input: form.get(strings::F_PRICE_IN).unwrap_or_default(),
        output: form.get(strings::F_PRICE_OUT).unwrap_or_default(),
    };
    let next = match prices::read(typed) {
        Ok(next) => next,
        Err(refusal) => return refused(backend, &backend.settings(), Refused::Prices(refusal)),
    };
    let notice = match backend.change(SettingsChange::Prices(next)) {
        WebReply::Saved => Notice::PricesSaved,
        _ => Notice::NotSaved,
    };
    see_other(settings_location(SettingsSection::Data, Some(notice)))
}

/// `POST /settings/prices/reset`: the reference prices, which removes the stored ones.
pub(super) fn reset(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    if let Err(refusal) = changing_form(request) {
        return refusal;
    }
    let notice = match backend.change(SettingsChange::Prices(Prices::REFERENCE)) {
        WebReply::Saved => Notice::PricesReset,
        _ => Notice::NotSaved,
    };
    see_other(settings_location(SettingsSection::Data, Some(notice)))
}

#[cfg(test)]
mod tests;

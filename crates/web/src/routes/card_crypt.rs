// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Card section's routes: `GET /settings/card/on` and `/off` (the
//! questions: the erase, the USB drive first), `POST /settings/card/on` (`confirm=1`: the device
//! makes the recovery code and **this answer
//! is the one place it is shown**), `POST /settings/card/confirm` (`tail`: the end of the code
//! typed back; a match starts the format),
//! `POST /settings/card/off` (`confirm=1`), `POST /settings/card/cancel` and `POST
//! /settings/card/adopt` (`code`: the recovery code of a card
//! another device encrypted). Every `POST` takes the cross-site rule first
//! and, like every page, sits behind the password. The code is never kept: not in a redirect, a
//! notice, a later answer or a log; what
//! was typed back is never repeated. The section itself is `GET /settings/card`.
//!
//! `WebBackend::{card_view, card_ask}` with `CardAsk::{Begin, Confirm, Cancel, Adopt}`.

use nota_core::cardcrypt::{CardAsk, CardFormat, CardRefusal, CardReply, Typed};

use super::settings::{changing_form, settings_location};
use super::{page, readouts, see_other};
use crate::backend::WebBackend;
use crate::http::{Request, Response, StatusCode};
use crate::pages::settings::{
    card_bad_code, card_code, card_mismatch, card_refused, card_turn_off, card_turn_on,
    card_wrong_code, SettingsSection,
};
use crate::pages::{strings, Notice};

/// The longest tail the page sends on: the device's own check takes seven symbols, so anything longer is no code.
const TAIL_MAX: usize = 40;

/// The longest text the page sends on as a recovery code: 27 symbols in groups of four is 33 characters, so anything near this is no code.
const CODE_MAX: usize = 64;

fn back(notice: Notice) -> Response {
    see_other(settings_location(SettingsSection::Card, Some(notice)))
}

/// The refusal's page: a state the owner can wait out is a 409, a device that could not make the key a 503.
fn refusal(backend: &dyn WebBackend, why: CardRefusal) -> Response {
    let status = match why {
        CardRefusal::Failed => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::CONFLICT,
    };
    page(status, card_refused(why, &readouts(backend)))
}

/// `GET /settings/card/on`: the question, or the section again when the card is encrypted already or the device has no switch.
pub(super) fn confirm_on(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    match backend.card_view() {
        Some(view) if !view.encrypted && view.working.is_none() => {
            page(StatusCode::OK, card_turn_on(&readouts(backend)))
        }
        _ => back(Notice::CardNotNow),
    }
}

/// `GET /settings/card/off`.
pub(super) fn confirm_off(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    match backend.card_view() {
        Some(view) if view.encrypted && view.working.is_none() => {
            page(StatusCode::OK, card_turn_off(&readouts(backend)))
        }
        _ => back(Notice::CardNotNow),
    }
}

/// `POST /settings/card/on`: the device makes the code; the answer shows it.
pub(super) fn turn_on(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    if form.get(strings::F_CARD_CONFIRM) != Some("1") {
        return see_other("/settings/card/on".to_owned());
    }
    match backend.card_ask(CardAsk::Begin(CardFormat::Encrypted)) {
        CardReply::Code(code) => page(StatusCode::OK, card_code(&code, &readouts(backend))),
        CardReply::Refused(why) => refusal(backend, why),
        _ => back(Notice::CardNotNow),
    }
}

/// `POST /settings/card/confirm`: the end of the code. A match starts the format; no match says so and asks again.
pub(super) fn confirm_code(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let tail = form.get(strings::F_CARD_TAIL).unwrap_or_default().trim();
    if tail.is_empty() || tail.len() > TAIL_MAX {
        return page(StatusCode::UNPROCESSABLE, card_mismatch(&readouts(backend)));
    }
    match backend.card_ask(CardAsk::Confirm(Typed(tail.to_owned()))) {
        CardReply::Started => back(Notice::CardStarted),
        CardReply::Mismatch => page(StatusCode::UNPROCESSABLE, card_mismatch(&readouts(backend))),
        CardReply::Refused(why) => refusal(backend, why),
        _ => back(Notice::CardNotNow),
    }
}

/// `POST /settings/card/off`: formatted plain at once, after the question.
pub(super) fn turn_off(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    if form.get(strings::F_CARD_CONFIRM) != Some("1") {
        return see_other("/settings/card/off".to_owned());
    }
    match backend.card_ask(CardAsk::Begin(CardFormat::Plain)) {
        CardReply::Started => back(Notice::CardStarted),
        CardReply::Refused(why) => refusal(backend, why),
        _ => back(Notice::CardNotNow),
    }
}

/// `POST /settings/card/adopt`: the recovery code of a card another device encrypted. The device checks it as a code, then against the card's
/// header; a match opens the card and turns encryption on. The code is not echoed on any answer.
pub(super) fn adopt(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let code = form.get(strings::F_CARD_CODE).unwrap_or_default().trim();
    if code.is_empty() || code.len() > CODE_MAX {
        return page(StatusCode::UNPROCESSABLE, card_bad_code(&readouts(backend)));
    }
    match backend.card_ask(CardAsk::Adopt(Typed(code.to_owned()))) {
        CardReply::Adopted => back(Notice::CardAdopted),
        CardReply::BadCode => page(StatusCode::UNPROCESSABLE, card_bad_code(&readouts(backend))),
        CardReply::WrongCode => page(
            StatusCode::UNPROCESSABLE,
            card_wrong_code(&readouts(backend)),
        ),
        CardReply::Refused(why) => refusal(backend, why),
        _ => back(Notice::CardNotNow),
    }
}

/// `POST /settings/card/cancel`: the waiting code is dropped.
pub(super) fn cancel(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    if let Err(refusal) = changing_form(request) {
        return refusal;
    }
    match backend.card_ask(CardAsk::Cancel) {
        CardReply::Cancelled | CardReply::Refused(CardRefusal::NoCode) => {
            back(Notice::CardCancelled)
        }
        CardReply::Refused(why) => refusal(backend, why),
        _ => back(Notice::CardNotNow),
    }
}

#[cfg(test)]
mod adopt_tests;
#[cfg(test)]
mod tests;

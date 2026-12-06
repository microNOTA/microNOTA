// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Outlet group's routes: `POST /settings/outlet` (the group's form), `/settings/outlet/token`,
//! `/settings/outlet/token/remove` `/settings/outlet/clear` (`GET` the question, `POST` the clear),
//! `/settings/outlet/test` (`POST` sends the test, `GET` shows its progress and result) and
//! `/settings/outlet/existing` (`GET` the question with the counts, `POST` puts the data into the
//! outbox) and `POST /settings/outlet/undo` (one of **Changes from n8n**). Every `POST` takes the
//! cross-site rule first. The page validates with core's rules before anything reaches the device
//! (the application takes the change as it comes); a refusal is the settings page again with the
//! form as typed (never the token) and the reason.
//!
//! A changed address asks first when events wait: the question carries the form as
//! hidden fields and `empty=1`; "yes" empties the outbox through the store and only then saves
//! the settings, "no" saves nothing.
//!
//! Undo: `POST /settings/outlet/undo` (`change`, `anyway=1`), `WebBackend::outlet_undo`,
//! `Notice::{OutletUndone, OutletUndoGone}`. Existing: `GET` and `POST /settings/outlet/existing`
//! (`lines`, `audio=1`), `WebBackend::{outlet_existing, outlet_send_existing}`,
//! `Notice::OutletExisting`. The group: `POST /settings/outlet`, `/token`, `/token/remove`,
//! `/clear`, `GET /settings/outlet/clear`; `assets/more.{js,css}` (`assets::{MORE_SCRIPT,
//! MORE_STYLE}`) are linked only through `layout_more`, budgets `K_WEB_MORE_JS` and
//! `K_WEB_MORE_CSS`.
//!
//! Handlers: `save`, `save_token`, `remove_token`, `confirm_clear`, `clear`. `backend/outlet.rs`
//! has `OutletView { settings, status, waiting }` (no type holds the token).

use nota_core::outlet::derive::Switches;
use nota_core::outlet::existing::AudioTotal;
use nota_core::outlet::sendtest::SendTest;
use nota_core::outlet::settings::{validate_token, Confirm, OutletForm, OutletUrl};
use nota_core::outlet::wire::EventKind;
use nota_core::settings::SettingsChange;
use nota_core::web::WebReply;

use super::settings::{changing_form, refused, settings_location};
use super::{page, readouts, see_other};
use crate::backend::{NetworkMode, WebBackend};
use crate::http::{Form, Request, Response, StatusCode};
use crate::pages::outlet::{self, Refusal, Typed};
use crate::pages::settings::{Refused, SettingsSection};
use crate::pages::{strings, Notice};

/// The form as typed: a checkbox is on when its field is there.
fn typed_of(form: &Form) -> Typed<'_> {
    let ticked = |name: &str| form.get(name) == Some("1");
    let mut switches = Switches::NONE;
    for kind in EventKind::ALL {
        switches = switches.with(kind, ticked(strings::out_kind_field(kind)));
    }
    Typed {
        on: ticked(strings::F_OUT_ON),
        url: form.get(strings::F_OUT_URL).unwrap_or_default(),
        switches,
        transcripts: ticked(strings::F_OUT_TRANSCRIPTS),
        audio: ticked(strings::F_OUT_AUDIO),
        pull: ticked(strings::F_OUT_PULL),
    }
}

/// `POST /settings/outlet`.
pub(super) fn save(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let typed = typed_of(&form);
    let url = match OutletUrl::parse_field(typed.url, typed.on) {
        Ok(url) => url,
        Err(reason) => {
            let refusal = Refusal::Url { typed, reason };
            return refused(backend, &backend.settings(), Refused::Outlet(refusal));
        }
    };
    let next = OutletForm {
        on: typed.on,
        url,
        switches: typed.switches,
        transcripts: typed.transcripts,
        audio: typed.audio,
        pull: typed.pull,
    };
    let view = backend.outlet();
    if let Confirm::EmptyOutbox { count } = view.settings.confirm(&next, view.waiting) {
        if form.get(strings::F_OUT_EMPTY) != Some("1") {
            return page(
                StatusCode::OK,
                outlet::confirm_url(&typed, count, &readouts(backend)),
            );
        }
        if backend.outlet_clear() != WebReply::Saved {
            return see_other(settings_location(
                SettingsSection::Connections,
                Some(Notice::NotSaved),
            ));
        }
    }
    let notice = match backend.change(SettingsChange::Outlet(next)) {
        WebReply::Saved => Notice::OutletSaved,
        _ => Notice::NotSaved,
    };
    see_other(settings_location(
        SettingsSection::Connections,
        Some(notice),
    ))
}

/// `POST /settings/outlet/token` (`token`): write-only. A token the page refuses is
/// answered with the settings page and the reason, never with the token.
pub(super) fn save_token(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let token = match validate_token(form.get(strings::F_OUT_TOKEN).unwrap_or_default()) {
        Ok(token) => token,
        Err(reason) => {
            return refused(
                backend,
                &backend.settings(),
                Refused::Outlet(Refusal::Token { reason }),
            );
        }
    };
    let notice = match backend.change(SettingsChange::SetOutletToken(token)) {
        WebReply::Saved => Notice::OutletTokenSaved,
        _ => Notice::NotSaved,
    };
    see_other(settings_location(
        SettingsSection::Connections,
        Some(notice),
    ))
}

/// `POST /settings/outlet/token/remove`: with no token there is nothing to remove.
pub(super) fn remove_token(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    if let Err(refusal) = changing_form(request) {
        return refusal;
    }
    if !backend.outlet().settings.token_set {
        return see_other(settings_location(SettingsSection::Connections, None));
    }
    let notice = match backend.change(SettingsChange::RemoveOutletToken) {
        WebReply::Saved => Notice::OutletTokenRemoved,
        _ => Notice::NotSaved,
    };
    see_other(settings_location(
        SettingsSection::Connections,
        Some(notice),
    ))
}

/// `GET /settings/outlet/clear`: the question with the count; an empty outbox has nothing to
/// clear.
pub(super) fn confirm_clear(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let waiting = backend.outlet().waiting;
    if waiting == 0 {
        return see_other(settings_location(SettingsSection::Connections, None));
    }
    page(
        StatusCode::OK,
        outlet::confirm_clear(waiting, &readouts(backend)),
    )
}

/// `POST /settings/outlet/clear`: the outbox is emptied through the store.
pub(super) fn clear(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    if let Err(refusal) = changing_form(request) {
        return refusal;
    }
    let notice = match backend.outlet_clear() {
        WebReply::Saved => Notice::OutletCleared,
        _ => Notice::NotSaved,
    };
    see_other(settings_location(
        SettingsSection::Connections,
        Some(notice),
    ))
}

/// `POST /settings/outlet/test`: only on the home network (the hotspot has no
/// internet, the page says so and nothing is sent), with a URL and a token. The device sends the
/// test with the next request of a web-mode session; the answer is the progress page.
pub(super) fn send_test(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    if let Err(refusal) = changing_form(request) {
        return refusal;
    }
    let view = backend.outlet();
    let on_home = matches!(backend.status().network, NetworkMode::Home { .. });
    if !on_home || view.settings.form.url.is_none() || !view.settings.token_set {
        return see_other(settings_location(SettingsSection::Connections, None));
    }
    match backend.outlet_test() {
        WebReply::Saved => see_other("/settings/outlet/test".to_string()),
        _ => see_other(settings_location(
            SettingsSection::Connections,
            Some(Notice::NotSaved),
        )),
    }
}

/// `GET /settings/outlet/test`: the progress page while the test runs (it reloads itself, and
/// `more.js` asks sooner), then the result; nothing to show before a test was sent.
pub(super) fn test_result(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    match backend.outlet().test {
        SendTest::Idle => see_other(settings_location(SettingsSection::Connections, None)),
        SendTest::Waiting | SendTest::Sending => {
            page(StatusCode::OK, outlet::test_progress(&readouts(backend)))
        }
        SendTest::Done(done) => page(
            StatusCode::OK,
            outlet::test_result(done, &readouts(backend)),
        ),
    }
}

/// Recordings asked of the list at a time when the audio box adds up their sizes.
const AUDIO_PAGE: usize = 200;

/// The recordings whose audio the box would send, and their total size, from the page's own list
/// (the memos on the card, answers to questions left out). `None` when the list cannot be read.
fn audio_total(backend: &dyn WebBackend) -> Option<AudioTotal> {
    let mut total = AudioTotal::default();
    let mut offset = 0;
    loop {
        let page = backend.list(offset, AUDIO_PAGE).ok()?;
        for row in &page.rows {
            total.add(row);
        }
        offset += page.rows.len();
        if page.rows.is_empty() || offset >= page.total {
            return Some(total);
        }
    }
}

/// `GET /settings/outlet/existing`: the question of **Send existing data**: the counts
/// of the lines, and in a box of its own the recordings' audio with their total size when
/// **send audio** is on. Nothing is asked while OUTLET is off.
pub(super) fn confirm_existing(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    if !backend.outlet().settings.form.on {
        return see_other(settings_location(SettingsSection::Connections, None));
    }
    let existing = backend.outlet_existing();
    let audio = (existing.audio_on && existing.ready).then(|| audio_total(backend));
    page(
        StatusCode::OK,
        outlet::confirm_existing(&existing, audio.flatten(), &readouts(backend)),
    )
}

/// `POST /settings/outlet/existing` (`lines`, and `audio=1` when the box is ticked): the device
/// starts only when the count it named is still the count; if not, the question is asked again
/// with the new counts.
pub(super) fn send_existing(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let Some(lines) = form
        .get(strings::F_OUT_LINES)
        .and_then(|text| text.parse::<u32>().ok())
    else {
        return see_other("/settings/outlet/existing".to_string());
    };
    let audio = form.get(strings::F_OUT_AUDIO) == Some("1");
    match backend.outlet_send_existing(lines, audio) {
        WebReply::Saved => see_other(settings_location(
            SettingsSection::Connections,
            Some(Notice::OutletExisting),
        )),
        WebReply::ChangedSince => see_other("/settings/outlet/existing".to_string()),
        _ => see_other(settings_location(
            SettingsSection::Connections,
            Some(Notice::NotSaved),
        )),
    }
}

/// `POST /settings/outlet/undo` (`change`, and `anyway=1` after the question): undoes change `n`
/// of **Changes from n8n**. An item edited since is asked about first.
pub(super) fn undo(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let Some(n) = form
        .get(strings::F_OUT_CHANGE)
        .and_then(|text| text.parse::<u32>().ok())
    else {
        return see_other(settings_location(SettingsSection::Connections, None));
    };
    let anyway = form.get(strings::F_OUT_ANYWAY) == Some("1");
    match backend.outlet_undo(n, anyway) {
        WebReply::Saved => see_other(settings_location(
            SettingsSection::Connections,
            Some(Notice::OutletUndone),
        )),
        WebReply::ChangedSince => {
            let head = backend
                .outlet()
                .changes
                .into_iter()
                .find(|head| head.n == n);
            match head {
                Some(head) => page(
                    StatusCode::OK,
                    outlet::confirm_undo(&head, &readouts(backend)),
                ),
                None => see_other(settings_location(
                    SettingsSection::Connections,
                    Some(Notice::OutletUndoGone),
                )),
            }
        }
        WebReply::AlreadyGone => see_other(settings_location(
            SettingsSection::Connections,
            Some(Notice::OutletUndoGone),
        )),
        _ => see_other(settings_location(
            SettingsSection::Connections,
            Some(Notice::NotSaved),
        )),
    }
}

#[cfg(test)]
mod existing_tests;
#[cfg(test)]
mod secrecy_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod undo_tests;

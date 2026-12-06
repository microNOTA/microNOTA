// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The transcription's routes: the queue actions (`POST /r/{n}/again` is the memo's one),
//! the settings group's actions and the key check.
//! Every `POST` passes the cross-site rule first. The page refuses what cannot work with the
//! device's own state (`TRANSCRIBE` off, no key) before it asks the application, which decides
//! again: a send costs money, so a stale page never queues more than it named. The key arrives
//! in one form field, is validated, moves into a [`nota_core::settings::Secret`] and is never
//! written to a page, a redirect or a log.

use nota_core::organise::queue::OrgState;
use nota_core::recording::RecordingId;
use nota_core::settings::{validate_key, KeyState, SettingsChange};
use nota_core::transcribe::state::MemoState;
use nota_core::web::WebReply;

use super::agenda::organise::not_possible as org_not_possible;
use super::settings::{changing_form, refused, settings_location};
use super::{list_location, open_failed, page, readouts, see_other};
use crate::backend::{KeyCheck, KeyCheckResult, NetworkMode, OpenError, TxStatus, WebBackend};
use crate::http::{Reject, Request, Response, StatusCode};
use crate::pages::settings::{self as settings_page, Refused, SettingsSection};
use crate::pages::{memos, Notice};

/// Digits of the count a confirmation names (more than the card can hold memos).
const COUNT_DIGITS: usize = 7;

/// What stops a queue action before the application is asked.
fn not_possible(tx: &TxStatus) -> Option<Notice> {
    if !tx.on {
        Some(Notice::TranscribeOff)
    } else if tx.key == KeyState::NotSet {
        Some(Notice::NoKey)
    } else {
        None
    }
}

fn detail_location(id: RecordingId, notice: Notice) -> String {
    format!("/r/{}?msg={}", id.number(), notice.code())
}

fn memos_location(notice: Notice) -> String {
    format!("/?msg={}", notice.code())
}

/// `POST /r/{n}/again`: the first step the memo has no result for starts over, the transcription,
/// else (the transcript is done) the organising, and is worked over the open connection. A memo
/// that is gone sends the list with "already deleted"; a memo with both steps done offers nothing
/// new. The page refuses what the device's state cannot do (the step's setting off, no key) before
/// it asks the application, which decides again.
pub(super) fn again(request: &Request<'_>, backend: &dyn WebBackend, id: RecordingId) -> Response {
    if let Err(refusal) = changing_form(request) {
        return refusal;
    }
    let tx = match backend.transcript(id) {
        Ok(tx) => tx,
        Err(OpenError::NotFound) => return see_other(list_location(1, Notice::Gone)),
        Err(error) => return open_failed(error),
    };
    let transcribes = tx.state != MemoState::Done;
    if transcribes {
        if let Some(notice) = not_possible(&backend.tx_status()) {
            return see_other(detail_location(id, notice));
        }
    } else {
        let organised = match backend.memo_result(id) {
            Ok(org) => org.state == OrgState::Organised,
            Err(OpenError::NotFound) => return see_other(list_location(1, Notice::Gone)),
            Err(error) => return open_failed(error),
        };
        if organised {
            return see_other(detail_location(id, Notice::AlreadyOrganised));
        }
        if let Some(notice) = org_not_possible(&backend.org_status(), &backend.tx_status()) {
            return see_other(detail_location(id, notice));
        }
    }
    let (queued, refused) = if transcribes {
        (Notice::Queued, Notice::NotQueued)
    } else {
        (Notice::OrgQueued, Notice::OrgNotQueued)
    };
    match backend.process_again(id) {
        WebReply::Saved => see_other(detail_location(id, queued)),
        WebReply::AlreadyGone => see_other(list_location(1, Notice::Gone)),
        _ => see_other(detail_location(id, refused)),
    }
}

/// `GET /tx/all`: the confirmation of **transcribe all** that names the count.
pub(super) fn confirm_all(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let tx = backend.tx_status();
    if let Some(notice) = not_possible(&tx) {
        return see_other(memos_location(notice));
    }
    if tx.not_queued == 0 {
        return see_other("/".to_string());
    }
    page(
        StatusCode::OK,
        memos::confirm_transcribe_all(tx.not_queued, false, &readouts(backend)),
    )
}

/// `POST /tx/all` (`confirm` = the count the confirmation named): queues every memo that was
/// never queued, but only when the count is still the same; otherwise the page asks again.
pub(super) fn transcribe_all(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let Some(count) = form.get("confirm").and_then(count_of) else {
        return super::rejected(Reject::BadRequest);
    };
    let tx = backend.tx_status();
    if let Some(notice) = not_possible(&tx) {
        return see_other(memos_location(notice));
    }
    if tx.not_queued == 0 {
        return see_other("/".to_string());
    }
    if tx.not_queued != count {
        return page(
            StatusCode::OK,
            memos::confirm_transcribe_all(tx.not_queued, true, &readouts(backend)),
        );
    }
    match backend.transcribe_all(count) {
        WebReply::Saved => see_other(memos_location(Notice::QueuedN)),
        _ => see_other(memos_location(Notice::NotQueued)),
    }
}

/// A count of digits only.
pub(super) fn count_of(text: &str) -> Option<u32> {
    (!text.is_empty() && text.len() <= COUNT_DIGITS && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// `POST /tx/retry`: clears the pending service problem and starts work over.
pub(super) fn retry(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    if let Err(refusal) = changing_form(request) {
        return refusal;
    }
    let notice = match backend.retry() {
        WebReply::Saved => Notice::Retrying,
        _ => Notice::NotSaved,
    };
    see_other(settings_location(
        SettingsSection::Transcription,
        Some(notice),
    ))
}

/// `POST /settings/transcribe` (`on` = `0` or `1`).
pub(super) fn set_transcribe(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let on = match form.get("on") {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    };
    let notice = match on.map(|on| backend.change(SettingsChange::Transcribe(on))) {
        Some(WebReply::Saved) => Notice::SettingSaved,
        _ => Notice::NotSaved,
    };
    see_other(settings_location(
        SettingsSection::Transcription,
        Some(notice),
    ))
}

/// `POST /settings/key` (`key`): validated here and again by the application. A key
/// the page refuses is answered with the settings page and the reason, never with the key.
pub(super) fn save_key(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let key = match validate_key(form.get("key").unwrap_or_default()) {
        Ok(key) => key,
        Err(reason) => {
            return refused(backend, &backend.settings(), Refused::Key { reason });
        }
    };
    let notice = match backend.change(SettingsChange::SetApiKey(key)) {
        WebReply::Saved => Notice::KeySaved,
        WebReply::Invalid(_) => Notice::KeyInvalid,
        _ => Notice::NotSaved,
    };
    see_other(settings_location(
        SettingsSection::Transcription,
        Some(notice),
    ))
}

/// `GET /settings/key/remove`: the confirmation; with no key there is nothing to remove.
pub(super) fn confirm_remove_key(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    if backend.tx_status().key == KeyState::NotSet {
        return see_other(settings_location(SettingsSection::Transcription, None));
    }
    page(
        StatusCode::OK,
        settings_page::confirm_remove_key(&readouts(backend)),
    )
}

/// `POST /settings/key/remove` (`confirm=1`): without the confirmation the first request only
/// shows it.
pub(super) fn remove_key(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    if backend.tx_status().key == KeyState::NotSet {
        return see_other(settings_location(SettingsSection::Transcription, None));
    }
    if form.get("confirm") != Some("1") {
        return confirm_remove_key(request, backend);
    }
    let notice = match backend.change(SettingsChange::RemoveApiKey) {
        WebReply::Saved => Notice::KeyRemoved,
        _ => Notice::NotSaved,
    };
    see_other(settings_location(
        SettingsSection::Transcription,
        Some(notice),
    ))
}

/// `POST /settings/key/check`: starts the check and goes on to its progress page.
/// The check needs the station: on the hotspot it is refused with its reason.
pub(super) fn start_check(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    if let Err(refusal) = changing_form(request) {
        return refusal;
    }
    if backend.tx_status().key == KeyState::NotSet {
        return see_other(settings_location(
            SettingsSection::Transcription,
            Some(Notice::NoKey),
        ));
    }
    if matches!(backend.status().network, NetworkMode::Hotspot { .. }) {
        return see_other(settings_location(
            SettingsSection::Transcription,
            Some(Notice::KeyCheckOffline),
        ));
    }
    match backend.check_key() {
        WebReply::Saved => see_other("/settings/key/check".to_string()),
        _ => see_other(settings_location(
            SettingsSection::Transcription,
            Some(Notice::KeyCheckOffline),
        )),
    }
}

/// `GET /settings/key/check`: the progress page while the check runs, then the settings page
/// with the result.
pub(super) fn key_check(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    match backend.key_check() {
        KeyCheck::Idle => see_other(settings_location(SettingsSection::Transcription, None)),
        KeyCheck::Checking => page(StatusCode::OK, settings_page::key_check(&readouts(backend))),
        KeyCheck::Done(result) => {
            let notice = match result {
                KeyCheckResult::Accepted => Notice::KeyOk,
                KeyCheckResult::Rejected => Notice::KeyRejected,
                KeyCheckResult::Unreachable => Notice::KeyUnreachable,
            };
            see_other(settings_location(
                SettingsSection::Transcription,
                Some(notice),
            ))
        }
    }
}

#[cfg(test)]
mod tests;

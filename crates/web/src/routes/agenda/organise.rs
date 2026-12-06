// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The organising's routes: `/org/all` (a confirmation that names the count, then `POST
//! confirm=<count>`), `POST /r/{n}/undo/{k}` and `POST /settings/organise`
//! (the memo's own organise is the page's process again, `routes/tx.rs`). Every `POST` passes the
//! cross-site rule first. The page refuses what
//! cannot work with the device's own state (`ORGANISE` or `TRANSCRIBE` off, no key) before it asks
//! the application, which decides again: a request can cost money, so a stale page never queues
//! more than it named.

use nota_core::agenda::model::ChangeId;
use nota_core::recording::RecordingId;
use nota_core::settings::{KeyState, SettingsChange};
use nota_core::web::WebReply;

use super::super::settings::{changing_form, settings_location};
use super::super::tx::count_of;
use super::super::{
    list_location, not_allowed, open_failed, page, readouts, rejected, see_other, GET_POST, POST,
};
use crate::backend::{OpenError, OrgStatus, TxStatus, WebBackend};
use crate::guard::{parse_id, parse_number};
use crate::http::{Method, Reject, Request, Response, StatusCode};
use crate::pages::settings::SettingsSection;
use crate::pages::{organise as organise_page, Notice};

/// `None` for a path that is not the organising's.
pub(super) fn respond(request: &Request<'_>, backend: &dyn WebBackend) -> Option<Response> {
    let method = request.method();
    let reads = matches!(method, Method::Get | Method::Head);
    let posts = method == Method::Post;
    let answer = match request.path() {
        "/org/all" if reads => confirm_all(request, backend),
        "/org/all" if posts => organise_all(request, backend),
        "/org/all" => not_allowed(GET_POST),
        "/settings/organise" if posts => set_organise(request, backend),
        "/settings/organise" => not_allowed(POST),
        path => {
            let (id, change) = undo_target(path)?;
            if !posts {
                return Some(not_allowed(POST));
            }
            undo(request, backend, id, change)
        }
    };
    Some(answer)
}

/// `/r/{n}/undo/{k}`; anything else, `/r/{n}/delete` too, is not ours.
fn undo_target(path: &str) -> Option<(RecordingId, ChangeId)> {
    let (number, tail) = path.strip_prefix("/r/")?.split_once('/')?;
    let id = parse_id(number)?;
    let (word, change) = tail.split_once('/')?;
    if word != "undo" {
        return None;
    }
    Some((id, ChangeId::new(parse_number(change)?)?))
}

fn detail_location(id: RecordingId, notice: Notice) -> String {
    format!("/r/{}?msg={}", id.number(), notice.code())
}

fn memos_location(notice: Notice) -> String {
    format!("/?msg={}", notice.code())
}

/// What stops organising before the application is asked.
pub(in crate::routes) fn not_possible(org: &OrgStatus, tx: &TxStatus) -> Option<Notice> {
    if !org.on {
        Some(Notice::OrgOff)
    } else if !tx.on {
        Some(Notice::TranscribeOff)
    } else if tx.key == KeyState::NotSet {
        Some(Notice::NoKey)
    } else {
        None
    }
}

/// `GET /org/all`: the confirmation of **organise all** that names the count.
fn confirm_all(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let org = backend.org_status();
    if let Some(notice) = not_possible(&org, &backend.tx_status()) {
        return see_other(memos_location(notice));
    }
    if org.not_organised == 0 {
        return see_other("/".to_string());
    }
    page(
        StatusCode::OK,
        organise_page::confirm_all(org.not_organised, false, &readouts(backend)),
    )
}

/// `POST /org/all` (`confirm` = the count the confirmation named): queues every memo not yet
/// organised, but only when the count is still the same; otherwise the page asks again.
fn organise_all(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let Some(count) = form.get("confirm").and_then(count_of) else {
        return rejected(Reject::BadRequest);
    };
    let org = backend.org_status();
    if let Some(notice) = not_possible(&org, &backend.tx_status()) {
        return see_other(memos_location(notice));
    }
    if org.not_organised == 0 {
        return see_other("/".to_string());
    }
    if org.not_organised != count {
        return page(
            StatusCode::OK,
            organise_page::confirm_all(org.not_organised, true, &readouts(backend)),
        );
    }
    match backend.organise_all(count) {
        WebReply::Saved => see_other(memos_location(Notice::OrgQueuedN)),
        _ => see_other(memos_location(Notice::OrgNotQueued)),
    }
}

/// `POST /r/{n}/undo/{k}`: undoes a change the memo applied. When the item was
/// edited since, the page asks `Changed since. Undo anyway?` and only a second request with
/// `anyway=1` undoes it. A change that is not this memo's is gone for this URL.
fn undo(
    request: &Request<'_>,
    backend: &dyn WebBackend,
    id: RecordingId,
    change: ChangeId,
) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let org = match backend.memo_result(id) {
        Ok(org) => org,
        Err(OpenError::NotFound) => {
            return see_other(list_location(1, Notice::Gone));
        }
        Err(error) => return open_failed(error),
    };
    let line = org
        .result
        .and_then(|result| result.changes.into_iter().find(|line| line.id == change));
    let Some(line) = line else {
        return see_other(detail_location(id, Notice::UndoGone));
    };
    match backend.undo(change, form.get("anyway") == Some("1")) {
        WebReply::Saved => see_other(detail_location(id, Notice::Undone)),
        WebReply::ChangedSince => page(
            StatusCode::OK,
            organise_page::confirm_undo(id, &line, &readouts(backend)),
        ),
        WebReply::AlreadyGone => see_other(detail_location(id, Notice::UndoGone)),
        _ => see_other(detail_location(id, Notice::NotSaved)),
    }
}

/// `POST /settings/organise` (`on` = `0` or `1`).
fn set_organise(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let on = match form.get("on") {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    };
    let notice = match on.map(|on| backend.change(SettingsChange::Organise(on))) {
        Some(WebReply::Saved) => Notice::SettingSaved,
        _ => Notice::NotSaved,
    };
    see_other(settings_location(
        SettingsSection::Transcription,
        Some(notice),
    ))
}

#[cfg(test)]
mod tests;

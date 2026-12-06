// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The URL table: a checked [`Request`] and the device become a
//! [`Response`]. The server answers `HEAD` with the head of the `GET` response, checks the
//! `Host` and counts the activity; the routes check the cross-site rule of every `POST`.

use nota_core::format::recorded_local;
use nota_core::params::{K_NAME_MAX, P_WEB_PAGE};
use nota_core::recording::{Meta, RecordingId};
use nota_core::transcribe::state::MemoState;
use nota_core::web::WebReply;

use crate::assets;
use crate::backend::{
    BackendError, MemoFilter, MemoTx, OpenError, OrgStatus, RecordingBody, TxStatus, WebBackend,
};
use crate::guard::{may_change, recording_target, RecordingAction};
use crate::html::Html;
use crate::http::{range, Body, Form, Method, Ranged, Reject, Request, Response, StatusCode};
use crate::pages::memos::{self, Detail, Extras, Paging, Rows};
use crate::pages::organise::Offer;
use crate::pages::{problem, strings, Notice, Readouts};

mod agenda;
mod api;
mod card_crypt;
mod conn;
mod connect;
mod crash;
mod data;
pub(crate) mod first_run;
mod mcp;
mod outlet;
mod owner_key;
mod password;
mod prices;
mod settings;
mod stats;
mod tx;
mod update;
mod vocab;

const HTML: &str = "text/html; charset=utf-8";
const WAV: &str = "audio/wav";
const TEXT: &str = "text/plain; charset=utf-8";
const GET: &str = "GET, HEAD";
const GET_POST: &str = "GET, HEAD, POST";
const POST: &str = "POST";

/// A handler of one page path.
type Route = fn(&Request<'_>, &dyn WebBackend) -> Response;

/// The answer to `POST /data/import`: the body is read from `body`, the connection's, in
/// pieces. The service calls it after the host check and the gate.
pub fn import(
    request: &Request<'_>,
    body: &mut dyn std::io::Read,
    backend: &dyn WebBackend,
) -> Response {
    data::upload(request, body, backend)
}

/// The answer to one request.
pub fn respond(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let method = request.method();
    let reads = matches!(method, Method::Get | Method::Head);
    let posts = method == Method::Post;
    let path = request.path();
    if let Some(answer) = api::respond(request, backend) {
        return answer;
    }
    if let Some(answer) = mcp::respond(request, backend) {
        return answer;
    }
    if let Some(asset) = assets::find(path) {
        return if reads {
            assets::response(asset, request.header("if-none-match"))
        } else {
            not_allowed(GET)
        };
    }
    if let Some(answer) = agenda::respond(request, backend) {
        return answer;
    }
    if let Some(answer) = conn::respond(request, backend) {
        return answer;
    }
    if let Some(answer) = connect::respond(request, backend) {
        return answer;
    }
    let page_route: Option<(Route, bool)> = match path {
        "/" => Some((memos_page, reads)),
        "/settings" => Some((settings::show, reads)),
        "/settings/device" if reads => Some((settings::show, true)),
        "/settings/network/remove" if reads => Some((settings::confirm_remove, true)),
        "/settings/network/remove" => Some((settings::remove_network, posts)),
        "/settings/network" => Some((settings::save_network, posts)),
        "/settings/zone" => Some((settings::save_zone, posts)),
        "/settings/zone/undo" => Some((settings::undo_zone, posts)),
        "/settings/device" => Some((settings::save_device, posts)),
        "/settings/transcribe" => Some((tx::set_transcribe, posts)),
        "/settings/key" => Some((tx::save_key, posts)),
        "/settings/key/remove" if reads => Some((tx::confirm_remove_key, true)),
        "/settings/key/remove" => Some((tx::remove_key, posts)),
        "/settings/reset" if reads => Some((settings::confirm_reset, true)),
        "/settings/reset" => Some((settings::reset_device, posts)),
        "/settings/outlet" => Some((outlet::save, posts)),
        "/settings/outlet/token" => Some((outlet::save_token, posts)),
        "/settings/outlet/token/remove" => Some((outlet::remove_token, posts)),
        "/settings/outlet/clear" if reads => Some((outlet::confirm_clear, true)),
        "/settings/outlet/clear" => Some((outlet::clear, posts)),
        "/settings/outlet/test" if reads => Some((outlet::test_result, true)),
        "/settings/outlet/test" => Some((outlet::send_test, posts)),
        "/settings/password" => Some((password::save, posts)),
        "/settings/password/remove" if reads => Some((password::confirm_remove, true)),
        "/settings/password/remove" => Some((password::remove, posts)),
        "/settings/tokens" => Some((password::make_token, posts)),
        "/settings/tokens/revoke" => Some((password::revoke_token, posts)),
        "/settings/prices" => Some((prices::save, posts)),
        "/settings/prices/reset" => Some((prices::reset, posts)),
        "/settings/vocab" => Some((vocab::add, posts)),
        "/settings/vocab/remove" => Some((vocab::remove, posts)),
        "/settings/outlet/existing" if reads => Some((outlet::confirm_existing, true)),
        "/settings/outlet/existing" => Some((outlet::send_existing, posts)),
        "/settings/outlet/undo" => Some((outlet::undo, posts)),
        "/settings/card/on" if reads => Some((card_crypt::confirm_on, true)),
        "/settings/card/on" => Some((card_crypt::turn_on, posts)),
        "/settings/card/off" if reads => Some((card_crypt::confirm_off, true)),
        "/settings/card/off" => Some((card_crypt::turn_off, posts)),
        "/settings/card/confirm" => Some((card_crypt::confirm_code, posts)),
        "/settings/card/cancel" => Some((card_crypt::cancel, posts)),
        "/settings/card/adopt" => Some((card_crypt::adopt, posts)),
        "/settings/update/check" => Some((update::check_now, posts)),
        "/settings/update/channel" => Some((update::channel, posts)),
        "/settings/update/install" if reads => Some((update::confirm, true)),
        "/settings/update/install" => Some((update::install, posts)),
        "/settings/update/key" if reads => Some((owner_key::add_form, true)),
        "/settings/update/key" => Some((owner_key::add, posts)),
        "/settings/update/key/remove" if reads => Some((owner_key::confirm_remove, true)),
        "/settings/update/key/remove" => Some((owner_key::remove, posts)),
        "/settings/key/check" if reads => Some((tx::key_check, true)),
        "/settings/key/check" => Some((tx::start_check, posts)),
        "/tx/all" if reads => Some((tx::confirm_all, true)),
        "/tx/all" => Some((tx::transcribe_all, posts)),
        "/tx/retry" => Some((tx::retry, posts)),
        "/clock" => Some((settings::set_clock, posts)),
        "/status" => Some((settings::status, reads)),
        "/data" => Some((data::show, reads)),
        "/data/export" => Some((data::export, reads)),
        "/data/export.tar" => Some((data::export_all, reads)),
        "/stats" => Some((stats::show, reads)),
        "/crashes" => Some((crash::show, reads)),
        "/crashes.txt" => Some((crash::download, reads)),
        "/data/import/preview" => Some((data::preview, reads)),
        "/data/import/apply" => Some((data::apply, posts)),
        // the service reads a `POST` here as an upload and never gets to this table with one
        "/data/import" => Some((data::show, false)),
        "/setup" => Some((first_run::show, reads)),
        "/setup/password" | "/setup/zone" | "/setup/networks" | "/setup/key" => {
            Some((first_run::already, posts))
        }
        "/setup/join" => Some((settings::join, reads)),
        _ if settings::section_of(path).is_some() => Some((settings::show, reads)),
        _ => None,
    };
    if let Some((route, allowed)) = page_route {
        return if allowed {
            route(request, backend)
        } else {
            not_allowed(allow_of(path))
        };
    }
    match recording_target(path) {
        Some((id, RecordingAction::Detail)) if reads => detail(request, backend, id),
        Some((_, RecordingAction::Detail)) => not_allowed(GET),
        Some((id, RecordingAction::Audio)) if reads => audio(request, backend, id),
        Some((_, RecordingAction::Audio)) => not_allowed(GET),
        Some((id, RecordingAction::Transcript)) if reads => transcript(backend, id),
        Some((_, RecordingAction::Transcript)) => not_allowed(GET),
        Some((id, RecordingAction::Again)) if method == Method::Post => {
            tx::again(request, backend, id)
        }
        Some((_, RecordingAction::Again)) => not_allowed(POST),
        Some((id, RecordingAction::Delete)) if reads => confirm_delete(request, backend, id),
        Some((id, RecordingAction::Delete)) if method == Method::Post => {
            delete(request, backend, id)
        }
        Some((_, RecordingAction::Delete)) => not_allowed(GET_POST),
        None => not_found(),
    }
}

/// The 404 page of a path nothing answers (also the API's answer where it is off).
pub(crate) fn not_found() -> Response {
    page(StatusCode::NOT_FOUND, problem(strings::NOT_FOUND))
}

/// A page the browser does not keep (it shows device state).
pub fn page(status: StatusCode, html: Html) -> Response {
    Response::new(status)
        .header("Content-Type", HTML)
        .header("Cache-Control", "no-store")
        .body(Body::Bytes(html.into_string().into_bytes()))
}

/// The page for a request refused before any route (400, 413, 415, 431).
pub fn rejected(reject: Reject) -> Response {
    page(reject.status(), problem(strings::BAD_REQUEST))
}

/// The methods a page path takes.
fn allow_of(path: &str) -> &'static str {
    match path {
        "/settings/network"
        | "/settings/zone"
        | "/settings/zone/undo"
        | "/settings/transcribe"
        | "/settings/key"
        | "/settings/outlet"
        | "/settings/outlet/token"
        | "/settings/outlet/token/remove"
        | "/settings/password"
        | "/settings/tokens"
        | "/settings/tokens/revoke"
        | "/settings/prices"
        | "/settings/prices/reset"
        | "/settings/vocab"
        | "/settings/vocab/remove"
        | "/settings/card/confirm"
        | "/settings/card/cancel"
        | "/settings/card/adopt"
        | "/settings/update/check"
        | "/settings/update/channel"
        | "/setup/password"
        | "/setup/zone"
        | "/setup/networks"
        | "/setup/key"
        | "/settings/outlet/undo"
        | "/data/import"
        | "/data/import/apply"
        | "/tx/retry"
        | "/clock" => POST,
        "/settings/network/remove"
        | "/settings/key/remove"
        | "/settings/key/check"
        | "/settings/outlet/clear"
        | "/settings/outlet/test"
        | "/settings/password/remove"
        | "/settings/outlet/existing"
        | "/settings/reset"
        | "/settings/device"
        | "/settings/card/on"
        | "/settings/card/off"
        | "/settings/update/install"
        | "/settings/update/key"
        | "/settings/update/key/remove"
        | "/tx/all" => GET_POST,
        _ => GET,
    }
}

pub(crate) fn not_allowed(allow: &'static str) -> Response {
    page(
        StatusCode::METHOD_NOT_ALLOWED,
        problem(strings::NOT_ALLOWED),
    )
    .header("Allow", allow)
}

/// The 403 page of a state-changing request from another site.
pub(crate) fn forbidden() -> Response {
    page(StatusCode::FORBIDDEN, problem(strings::FORBIDDEN))
}

pub(crate) fn see_other(location: String) -> Response {
    Response::new(StatusCode::SEE_OTHER).header("Location", location)
}

fn list_location(page: usize, notice: Notice) -> String {
    format!("/?page={page}&msg={}", notice.code())
}

/// `page=n` of a query or form: absent is the first page; anything but 1 to 7 digits is refused.
fn page_number(value: Option<&str>) -> Result<usize, Reject> {
    let Some(text) = value else {
        return Ok(1);
    };
    match crate::guard::parse_id(text) {
        Some(n) => Ok(n.number() as usize),
        None => Err(Reject::BadRequest),
    }
}

/// The longest tag or project name a filter may carry, in bytes (a name is at most
/// `K_NAME_MAX` characters of at most four bytes).
const FILTER_BYTES: usize = K_NAME_MAX * 4;

/// `tag=` and `project=` of the list's query: absent or empty is no filter; a name
/// that is too long or holds a control character is refused.
fn filter_of(request: &Request<'_>) -> Result<MemoFilter, Reject> {
    filter_in(request.query())
}

/// [`filter_of`] over any set of arguments (the API's tools of MCP carry them as a [`Form`]).
fn filter_in(query: &Form) -> Result<MemoFilter, Reject> {
    let name = |key: &str| -> Result<Option<String>, Reject> {
        let Some(value) = query.get(key).map(str::trim).filter(|v| !v.is_empty()) else {
            return Ok(None);
        };
        if value.len() > FILTER_BYTES || value.chars().any(char::is_control) {
            return Err(Reject::BadRequest);
        }
        Ok(Some(value.to_string()))
    };
    Ok(MemoFilter {
        tag: name("tag")?,
        project: name("project")?,
        text: None,
    })
}

fn memos_page(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let query = request.query();
    let Ok(wanted) = page_number(query.get("page")) else {
        return rejected(Reject::BadRequest);
    };
    let Ok(filter) = filter_of(request) else {
        return rejected(Reject::BadRequest);
    };
    let status = backend.status();
    let tx = backend.tx_status();
    let org = backend.org_status();
    let extras = Extras {
        notice: notice_of(request),
        offer_clock: status.clock.is_none(),
        transcribe_all: (tx.can_queue() && tx.not_queued > 0).then_some(tx.not_queued),
        organise_all: organise_all_offer(&org, &tx),
    };
    let tz = backend.settings().tz();
    let readouts = Readouts::of(&status, &tz);
    // A page past the end (a delete emptied the last one) shows the last page.
    let listed = backend
        .list_filtered(&filter, offset(wanted), P_WEB_PAGE)
        .and_then(|list| match pages_of(list.total) {
            pages if wanted <= pages => Ok((list, wanted)),
            pages => backend
                .list_filtered(&filter, offset(pages), P_WEB_PAGE)
                .map(|list| (list, pages)),
        });
    match listed {
        Ok((list, page_now)) => {
            let ids: Vec<RecordingId> = list.rows.iter().map(Meta::id).collect();
            let marks = backend.row_marks(&ids);
            let orgs = backend.row_orgs(&ids);
            let rows = Rows {
                list: &list,
                marks: &marks,
                orgs: &orgs,
                filter: &filter,
                paging: Paging {
                    page: page_now,
                    pages: pages_of(list.total),
                },
            };
            page(StatusCode::OK, memos::list(&rows, &tz, extras, &readouts))
        }
        Err(BackendError::NoCard) => page(StatusCode::OK, memos::no_card(extras, &readouts)),
        Err(BackendError::Unavailable) => unavailable(),
    }
}

/// The count *organise all* would queue, when organising can run.
fn organise_all_offer(org: &OrgStatus, tx: &TxStatus) -> Option<u32> {
    (org.on && tx.can_queue() && org.not_organised > 0).then_some(org.not_organised)
}

/// `GET /r/{n}`: the memo detail. A memo that is gone is a 404 like its
/// audio, and so is a recording that is the answer to a question: it is not a memo.
fn detail(request: &Request<'_>, backend: &dyn WebBackend, id: RecordingId) -> Response {
    let body = match backend.open(id) {
        Ok(body) => body,
        Err(error) => return open_failed(error),
    };
    let length_secs = Meta::new(id, body.size(), body.recorded_at()).map_or(0, |m| m.length_secs());
    let recorded_at = body.recorded_at();
    drop(body);
    let tx = match backend.transcript(id) {
        Ok(tx) => tx,
        Err(error) => return open_failed(error),
    };
    let org = match backend.memo_result(id) {
        Ok(org) => org,
        Err(error) => return open_failed(error),
    };
    let memo = Detail {
        id,
        recorded_at,
        length_secs,
    };
    let offer = offer_of(tx.state, &backend.org_status(), &backend.tx_status());
    let tz = backend.settings().tz();
    page(
        StatusCode::OK,
        memos::detail(
            &memo,
            &tx,
            &org,
            offer,
            &tz,
            notice_of(request),
            &readouts(backend),
        ),
    )
}

/// What the organising block of the detail offers a memo that is not organised.
fn offer_of(transcription: MemoState, org: &OrgStatus, tx: &TxStatus) -> Offer {
    if !org.on || !tx.can_queue() {
        Offer::Unavailable
    } else if transcription == MemoState::Done {
        Offer::Again
    } else {
        Offer::NeedsTranscript
    }
}

/// `GET /r/{n}.txt`: the transcript as a download named like the recording's; a memo without one is
/// a 404. The page never serves it inline: the text is user content and stays a file.
fn transcript(backend: &dyn WebBackend, id: RecordingId) -> Response {
    let recorded_at = match backend.open(id) {
        Ok(body) => body.recorded_at(),
        Err(error) => return open_failed(error),
    };
    let text = match backend.transcript(id) {
        Ok(MemoTx {
            transcript: Some(transcript),
            ..
        }) => transcript.text,
        Ok(_) => {
            return page(
                StatusCode::NOT_FOUND,
                problem(strings::TRANSCRIPT_NOT_FOUND),
            )
        }
        Err(error) => return open_failed(error),
    };
    let name = strings::transcript_download_name(
        id,
        recorded_local(recorded_at, &backend.settings().tz()),
    );
    Response::new(StatusCode::OK)
        .header("Content-Type", TEXT)
        .header(
            "Content-Disposition",
            format!("attachment; filename=\"{name}\""),
        )
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .body(Body::Bytes(text.into_bytes()))
}

/// The banner of `?msg=…`; an unknown code shows none.
fn notice_of(request: &Request<'_>) -> Option<Notice> {
    request.query().get("msg").and_then(Notice::parse)
}

/// The shell's readouts from the device.
fn readouts(backend: &dyn WebBackend) -> Readouts {
    Readouts::of(&backend.status(), &backend.settings().tz())
}

fn pages_of(total: usize) -> usize {
    total.div_ceil(P_WEB_PAGE).max(1)
}

fn offset(page: usize) -> usize {
    page.saturating_sub(1).saturating_mul(P_WEB_PAGE)
}

/// 503: the device did not answer in time, or the server has no memory for the answer.
pub fn unavailable() -> Response {
    page(
        StatusCode::SERVICE_UNAVAILABLE,
        problem(strings::UNAVAILABLE),
    )
    .header("Retry-After", "2")
}

fn open_failed(error: OpenError) -> Response {
    match error {
        OpenError::NotFound => page(StatusCode::NOT_FOUND, problem(strings::RECORDING_NOT_FOUND)),
        OpenError::Busy => unavailable(),
        OpenError::Io => page(StatusCode::INTERNAL_ERROR, problem(strings::READ_FAILED)),
    }
}

/// `GET /r/{n}.wav`: the file as stored, one range or all of it; `?dl=1` names it for the download.
fn audio(request: &Request<'_>, backend: &dyn WebBackend, id: RecordingId) -> Response {
    let body = match backend.open(id) {
        Ok(body) => body,
        Err(error) => return open_failed(error),
    };
    let download = (request.query().get("dl") == Some("1")).then(|| {
        let tz = backend.settings().tz();
        strings::download_name(id, recorded_local(body.recorded_at(), &tz))
    });
    let response = wav(request, body).header("Cache-Control", "no-cache");
    match download {
        Some(name) => response.header(
            "Content-Disposition",
            format!("attachment; filename=\"{name}\""),
        ),
        None => response,
    }
}

/// The file as stored, one range or all of it, with the headers of a WAV (the page's and the
/// API's audio; the caller adds the cache rule).
fn wav(request: &Request<'_>, body: RecordingBody) -> Response {
    let size = body.size();
    let response = match range(request.header("range"), size) {
        Ranged::Whole => Response::new(StatusCode::OK).body(stream(body, 0, size)),
        Ranged::Part { start, end } => Response::new(StatusCode::PARTIAL_CONTENT)
            .header("Content-Range", format!("bytes {start}-{end}/{size}"))
            .body(stream(body, start, end - start + 1)),
        Ranged::Unsatisfiable => Response::new(StatusCode::RANGE_NOT_SATISFIABLE)
            .header("Content-Range", format!("bytes */{size}")),
    };
    response
        .header("Content-Type", WAV)
        .header("Accept-Ranges", "bytes")
}

fn stream(body: RecordingBody, start: u64, len: u64) -> Body {
    Body::Stream {
        source: Box::new(body),
        start,
        len,
    }
}

/// `GET /r/{n}/delete`: the confirmation. A recording that is gone sends the list
/// with "already deleted".
fn confirm_delete(request: &Request<'_>, backend: &dyn WebBackend, id: RecordingId) -> Response {
    let Ok(page_now) = page_number(request.query().get("page")) else {
        return rejected(Reject::BadRequest);
    };
    let body = match backend.open(id) {
        Ok(body) => body,
        Err(OpenError::NotFound) => return see_other(list_location(page_now, Notice::Gone)),
        Err(error) => return open_failed(error),
    };
    let length = Meta::new(id, body.size(), body.recorded_at()).map_or(0, |m| m.length_secs());
    let recorded_at = body.recorded_at();
    drop(body);
    let tz = backend.settings().tz();
    page(
        StatusCode::OK,
        memos::confirm_delete(id, recorded_at, length, page_now, &tz, &readouts(backend)),
    )
}

/// `POST /r/{n}/delete`: through the application, then 303
/// to the list with the outcome.
fn delete(request: &Request<'_>, backend: &dyn WebBackend, id: RecordingId) -> Response {
    if !may_change(request.head()) {
        return forbidden();
    }
    let form = match request.form() {
        Ok(form) => form,
        Err(reject) => return rejected(reject),
    };
    let Ok(page_now) = page_number(form.get("page")) else {
        return rejected(Reject::BadRequest);
    };
    let notice = match backend.delete(id) {
        WebReply::Deleted => Notice::Deleted,
        WebReply::AlreadyGone => Notice::Gone,
        WebReply::InUse => Notice::InUse,
        WebReply::Saved
        | WebReply::SavedAs(_)
        | WebReply::Invalid(_)
        | WebReply::Failed
        | WebReply::Full
        | WebReply::ChangedSince
        | WebReply::HasItems { .. } => Notice::Failed,
    };
    see_other(list_location(page_now, notice))
}

#[cfg(test)]
mod malformed_tests;
#[cfg(test)]
pub(crate) mod test_http;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tx_tests;

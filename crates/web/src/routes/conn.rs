// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Connections group's routes: `GET /settings/conn` (to the group, which is part of the
//! Connections section at `/settings/connections#conn`), `POST /settings/conn/sync`, and for a row
//! `n` (1 Calendar, 2 Tasks) `POST /settings/conn/{n}/remind` (`remind=1` is on, the field absent
//! off), `POST /settings/conn/{n}/first` (`first=send|new`) and `GET`/`POST
//! /settings/conn/{n}/disconnect` (the question, then the disconnect). Every `POST` takes the
//! cross-site rule first (`changing_form`; the page password is the gate's), and every change is
//! refused off the home network: the hotspot cannot reach a provider. The answer is the group again
//! with a notice; a refusal of the device ("not now") is a notice too, nothing is half done.
//!
//! **CalDAV's set-up and choose step**: `POST .../connect` with `kind=caldav` leads to
//! `GET /settings/conn/{n}/caldav`, which is the form, the progress page while the device asks the
//! server, the plain words when nothing was kept, another host to confirm, or (the look found
//! collections) a redirect to `GET .../choose`. `POST .../caldav` takes the address, the user name
//! and the app password (the password goes to the device once and is in no answer), the
//! confirmation of another host (`confirm=1`) or `cancel=1`; `POST .../choose` takes `step=change`
//! (a connected row looks again) or the choice (`chosen`, `other`, `first`). The device side is
//! `WebBackend::{conn_setup, conn_setup_ask}` besides `WebBackend::{conn_rows, conn_remind,
//! conn_first, conn_disconnect, conn_sync_now}`.

use nota_core::connect::oauth::Connect;
use nota_core::connect::{
    address_ok, password_ok, user_ok, ClientIds, Kind, Offer, Pick, SetupAsk, SetupStage,
    SetupView, Slot,
};
use nota_core::params::P_CONN_LISTS;
use nota_core::settings::{Secret, SettingsChange};
use nota_core::web::WebReply;

use super::settings::changing_form;
use super::{not_allowed, page, readouts, rejected, see_other, GET_POST, POST};
use crate::backend::{ConnRow, NetworkMode, WebBackend};
use crate::http::{Method, Reject, Request, Response, StatusCode};
use crate::pages::conn_caldav::{self, Choosing, Typed};
use crate::pages::{conn, strings, Notice};

/// What a row's path asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Connect,
    Caldav,
    Choose,
    Remind,
    First,
    Disconnect,
}

/// `/settings/conn/{1|2}/{action}`; anything else is not a row's.
fn target(path: &str) -> Option<(Slot, Action)> {
    let rest = path.strip_prefix("/settings/conn/")?;
    let (number, action) = rest.split_once('/')?;
    let slot = match number {
        "1" => Slot::Cal,
        "2" => Slot::Task,
        _ => return None,
    };
    let action = match action {
        "connect" => Action::Connect,
        "caldav" => Action::Caldav,
        "choose" => Action::Choose,
        "remind" => Action::Remind,
        "first" => Action::First,
        "disconnect" => Action::Disconnect,
        _ => return None,
    };
    Some((slot, action))
}

/// `None` for a path that is not the group's.
pub(super) fn respond(request: &Request<'_>, backend: &dyn WebBackend) -> Option<Response> {
    let reads = matches!(request.method(), Method::Get | Method::Head);
    let posts = request.method() == Method::Post;
    let path = request.path();
    if path == "/settings/conn" {
        return Some(if reads {
            see_other(back(None))
        } else {
            not_allowed("GET, HEAD")
        });
    }
    if let Some(kind) = path
        .strip_prefix("/settings/conn/")
        .and_then(Kind::from_word)
        .filter(|kind| kind.is_oauth() && kind.offered())
    {
        return Some(if posts {
            client_app(request, backend, kind)
        } else {
            not_allowed(POST)
        });
    }
    if path == "/settings/conn/sync" {
        return Some(if posts {
            sync(request, backend)
        } else {
            not_allowed(POST)
        });
    }
    let (slot, action) = target(path)?;
    let answer = match action {
        Action::Connect if posts => connect(request, backend, slot),
        Action::Caldav if reads => caldav_page(backend, slot),
        Action::Caldav if posts => caldav_post(request, backend, slot),
        Action::Choose if reads => choose_page(backend, slot),
        Action::Choose if posts => choose_post(request, backend, slot),
        Action::Caldav | Action::Choose => not_allowed(GET_POST),
        Action::Connect => not_allowed(POST),
        Action::Remind if posts => remind(request, backend, slot),
        Action::First if posts => first(request, backend, slot),
        Action::Remind | Action::First => not_allowed(POST),
        Action::Disconnect if reads => confirm_disconnect(backend, slot),
        Action::Disconnect if posts => disconnect(request, backend, slot),
        Action::Disconnect => not_allowed(GET_POST),
    };
    Some(answer)
}

/// The group again, with the notice.
pub(super) fn back(notice: Option<Notice>) -> String {
    match notice {
        Some(notice) => format!("/settings/connections?msg={}#conn", notice.code()),
        None => "/settings/connections#conn".to_string(),
    }
}

/// Whether the device is on the home network: the only place a connection can be changed.
fn on_home(backend: &dyn WebBackend) -> bool {
    matches!(backend.status().network, NetworkMode::Home { .. })
}

/// The notice a device's answer to a change gives.
fn notice_of(reply: WebReply, saved: Notice) -> Notice {
    if reply == WebReply::Saved {
        saved
    } else {
        Notice::ConnNotNow
    }
}

fn row_of(backend: &dyn WebBackend, slot: Slot) -> ConnRow {
    let [cal, task] = backend.conn_rows();
    match slot {
        Slot::Cal => cal,
        Slot::Task => task,
    }
}

/// `POST /settings/conn/sync`: a web-mode session reads both connections.
fn sync(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    if let Err(refusal) = changing_form(request) {
        return refusal;
    }
    let reply = if on_home(backend) {
        backend.conn_sync_now()
    } else {
        WebReply::Failed
    };
    see_other(back(Some(notice_of(reply, Notice::ConnSyncing))))
}

/// `POST /settings/conn/{n}/connect` (`kind=caldav|microsoft|google`, `both=1`): CalDAV leads
/// to its form; the two others send the browser to the provider's sign-in, once the provider's
/// client id is entered. Only on
/// the home network, and only for a row that is not connected.
fn connect(request: &Request<'_>, backend: &dyn WebBackend, slot: Slot) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let kind = form.get(strings::F_CONN_KIND).and_then(Kind::from_word);
    let free = on_home(backend) && !row_of(backend, slot).connected();
    match kind {
        Some(Kind::CalDav) if free => see_other(caldav_location(slot)),
        Some(kind) if free && kind.is_oauth() && kind.offered() => {
            let both = form.get(strings::F_SIGN_BOTH).is_some()
                && !row_of(backend, other(slot)).connected();
            sign_in(request, backend, Connect { slot, kind, both })
        }
        _ => see_other(back(Some(Notice::ConnNotNow))),
    }
}

fn other(slot: Slot) -> Slot {
    match slot {
        Slot::Cal => Slot::Task,
        Slot::Task => Slot::Cal,
    }
}

/// The browser goes to the provider (a `303`); the device made the state and the verifier for it.
fn sign_in(request: &Request<'_>, backend: &dyn WebBackend, connect: Connect) -> Response {
    if backend.sign_panel().ids.get(connect.kind).is_none() {
        return see_other(back(Some(Notice::ConnNeedsClient)));
    }
    let own = backend.status().addr.to_string();
    match backend.conn_connect(connect, request.header("host"), &own) {
        Some(url) => see_other(url),
        None => see_other(back(Some(Notice::ConnNotNow))),
    }
}

/// `POST /settings/conn/{google|microsoft}` (`client`, `tenant`, `secret`): the user's client id of
/// a provider, Microsoft's tenant, Google's write-only client secret (empty keeps the stored one).
/// An empty id removes the app.
fn client_app(request: &Request<'_>, backend: &dyn WebBackend, kind: Kind) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    if !on_home(backend) {
        return see_other(back(Some(Notice::ConnNotNow)));
    }
    let id = form.get(strings::F_SIGN_CLIENT).unwrap_or("").trim();
    let tenant = match kind {
        Kind::Microsoft => form.get(strings::F_SIGN_TENANT).unwrap_or("").trim(),
        _ => "",
    };
    let secret = match kind {
        Kind::Google => form.get(strings::F_SIGN_SECRET).filter(|s| !s.is_empty()),
        _ => None,
    };
    let fits = secret.is_none_or(password_ok);
    if !fits
        || ClientIds::default()
            .apply(kind, id, tenant, secret.is_some())
            .is_err()
    {
        return see_other(back(Some(Notice::ConnClientBad)));
    }
    let reply = backend.change(SettingsChange::ClientApp {
        kind,
        id: id.to_owned(),
        tenant: tenant.to_owned(),
        secret: secret.map(|text| Secret::new(text.to_owned())),
    });
    see_other(back(Some(notice_of(reply, Notice::ConnSaved))))
}

fn caldav_location(slot: Slot) -> String {
    format!("/settings/conn/{}/caldav", slot.number())
}

fn choose_location(slot: Slot) -> String {
    format!("/settings/conn/{}/choose", slot.number())
}

/// The set-up of this row, if it is the one under way.
fn setup_of(backend: &dyn WebBackend, slot: Slot) -> Option<SetupView> {
    backend.conn_setup().filter(|view| view.slot == slot)
}

/// `GET /settings/conn/{n}/caldav`: the form, the progress, the words when nothing was kept, or another host to confirm.
fn caldav_page(backend: &dyn WebBackend, slot: Slot) -> Response {
    if !on_home(backend) {
        return see_other(back(None));
    }
    let readouts = readouts(backend);
    let Some(view) = setup_of(backend, slot) else {
        if row_of(backend, slot).connected() {
            return see_other(back(None));
        }
        return page(
            StatusCode::OK,
            conn_caldav::form(slot, Typed::default(), &readouts),
        );
    };
    let html = match &view.stage {
        SetupStage::Working => conn_caldav::progress(slot, &readouts),
        SetupStage::Failed(cause) if view.change => {
            conn_caldav::failed(slot, strings::caldav_cause(slot, *cause), &readouts)
        }
        SetupStage::Failed(cause) => conn_caldav::form(
            slot,
            Typed {
                address: &view.address,
                user: &view.user,
                error: Some(strings::caldav_cause(slot, *cause)),
            },
            &readouts,
        ),
        SetupStage::Moved { host } => conn_caldav::moved(slot, host, &readouts),
        SetupStage::Offered(_) => return see_other(choose_location(slot)),
    };
    page(StatusCode::OK, html)
}

/// `POST /settings/conn/{n}/caldav`: `cancel=1`, `confirm=1`, or the look at a server (`url`, `user`, `password`).
fn caldav_post(request: &Request<'_>, backend: &dyn WebBackend, slot: Slot) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    if !on_home(backend) {
        return see_other(back(Some(Notice::ConnNotNow)));
    }
    if form.get(strings::F_CALDAV_CANCEL).is_some() {
        backend.conn_setup_ask(slot, SetupAsk::Cancel);
        return see_other(back(None));
    }
    if form.get(strings::F_CALDAV_CONFIRM).is_some() {
        let reply = backend.conn_setup_ask(slot, SetupAsk::Confirm);
        return see_other(match reply {
            WebReply::Saved => caldav_location(slot),
            _ => back(Some(Notice::ConnNotNow)),
        });
    }
    let address = form.get(strings::F_CALDAV_URL).unwrap_or("").trim();
    let user = form.get(strings::F_CALDAV_USER).unwrap_or("").trim();
    let password = form.get(strings::F_CALDAV_PASSWORD).unwrap_or("");
    let error = if !address_ok(address) {
        Some(strings::CALDAV_BAD_ADDRESS)
    } else if !user_ok(user) {
        Some(strings::CALDAV_BAD_USER)
    } else if !password_ok(password) {
        Some(strings::CALDAV_BAD_PASSWORD)
    } else {
        let ask = SetupAsk::Probe {
            address: address.to_owned(),
            user: user.to_owned(),
            password: Secret::new(password.to_owned()),
        };
        match backend.conn_setup_ask(slot, ask) {
            WebReply::Saved => return see_other(caldav_location(slot)),
            _ => Some(strings::CALDAV_NOT_NOW),
        }
    };
    let typed = Typed {
        address,
        user,
        error,
    };
    page(
        StatusCode::OK,
        conn_caldav::form(slot, typed, &readouts(backend)),
    )
}

/// `GET /settings/conn/{n}/choose`: the offer, when the look found collections.
fn choose_page(backend: &dyn WebBackend, slot: Slot) -> Response {
    match setup_of(backend, slot) {
        Some(SetupView {
            stage: SetupStage::Offered(offer),
            change,
            ..
        }) if on_home(backend) => choosing(backend, slot, &offer, change, None),
        Some(_) if on_home(backend) => see_other(caldav_location(slot)),
        _ => see_other(back(None)),
    }
}

fn choosing(
    backend: &dyn WebBackend,
    slot: Slot,
    offer: &Offer,
    change: bool,
    error: Option<&str>,
) -> Response {
    let at = Choosing {
        slot,
        offer,
        change,
        error,
    };
    page(StatusCode::OK, conn_caldav::choose(at, &readouts(backend)))
}

/// `POST /settings/conn/{n}/choose`: `step=change` makes a connected row look again; else the choice is stored.
fn choose_post(request: &Request<'_>, backend: &dyn WebBackend, slot: Slot) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    if !on_home(backend) {
        return see_other(back(Some(Notice::ConnNotNow)));
    }
    if form.get(strings::F_CHOOSE_STEP) == Some(strings::F_CHOOSE_STEP_CHANGE) {
        let reply = backend.conn_setup_ask(slot, SetupAsk::Change);
        return see_other(match reply {
            WebReply::Saved => caldav_location(slot),
            _ => back(Some(Notice::ConnNotNow)),
        });
    }
    let Some(SetupView {
        stage: SetupStage::Offered(offer),
        change,
        ..
    }) = setup_of(backend, slot)
    else {
        return see_other(back(Some(Notice::ConnNotNow)));
    };
    let Some(pick) = pick_of(&form, slot, change) else {
        return rejected(Reject::BadRequest);
    };
    let valid = pick
        .as_ref()
        .is_some_and(|pick| pick_fits(pick, offer.names.len()));
    let Some(pick) = pick.filter(|_| valid) else {
        return choosing(backend, slot, &offer, change, Some(strings::CHOOSE_INVALID));
    };
    let reply = backend.conn_setup_ask(slot, SetupAsk::Pick(pick));
    see_other(back(Some(notice_of(reply, Notice::ConnSaved))))
}

/// The choice a form carries: `Some(None)` when no radio was chosen, `None` for a field that is not a number or a
/// first-sync answer that is neither (a bad request).
fn pick_of(form: &crate::http::Form, slot: Slot, change: bool) -> Option<Option<Pick>> {
    let mut others = Vec::new();
    for (name, value) in form.pairs() {
        if name == strings::F_CHOOSE_OTHER {
            others.push(value.parse::<usize>().ok()?);
        }
    }
    let sync = match form.get(strings::F_CONN_FIRST) {
        Some(value) if !change => Some(strings::conn_first_of(value)?),
        _ => None,
    };
    let Some(chosen) = form.get(strings::F_CHOOSE_ONE) else {
        return Some(None);
    };
    if slot == Slot::Cal && !others.is_empty() {
        return None;
    }
    Some(Some(Pick {
        chosen: chosen.parse().ok()?,
        others,
        sync,
    }))
}

/// Every number is in the offer, none twice, at most `P_CONN_LISTS` in all.
fn pick_fits(pick: &Pick, offered: usize) -> bool {
    let mut seen = vec![pick.chosen];
    for &n in &pick.others {
        if seen.contains(&n) {
            return false;
        }
        seen.push(n);
    }
    seen.len() <= P_CONN_LISTS && seen.iter().all(|&n| n < offered)
}

/// `POST /settings/conn/{n}/remind`.
fn remind(request: &Request<'_>, backend: &dyn WebBackend, slot: Slot) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let on = form.get(strings::F_CONN_REMIND) == Some("1");
    let reply = if on_home(backend) {
        backend.conn_remind(slot, on)
    } else {
        WebReply::Failed
    };
    see_other(back(Some(notice_of(reply, Notice::ConnSaved))))
}

/// `POST /settings/conn/{n}/first` (`first=send|new`): a value that is neither is a bad request.
fn first(request: &Request<'_>, backend: &dyn WebBackend, slot: Slot) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let Some(first) = form
        .get(strings::F_CONN_FIRST)
        .and_then(strings::conn_first_of)
    else {
        return rejected(Reject::BadRequest);
    };
    let reply = if on_home(backend) {
        backend.conn_first(slot, first)
    } else {
        WebReply::Failed
    };
    see_other(back(Some(notice_of(reply, Notice::ConnSaved))))
}

/// `GET /settings/conn/{n}/disconnect`: the question; a row that is not connected has nothing to disconnect.
fn confirm_disconnect(backend: &dyn WebBackend, slot: Slot) -> Response {
    let row = row_of(backend, slot);
    if !row.connected() || !on_home(backend) {
        return see_other(back(None));
    }
    let shared = slot == Slot::Cal && row_of(backend, Slot::Task).same_account;
    page(
        StatusCode::OK,
        conn::confirm_disconnect(slot, &row, shared, &readouts(backend)),
    )
}

/// `POST /settings/conn/{n}/disconnect`.
fn disconnect(request: &Request<'_>, backend: &dyn WebBackend, slot: Slot) -> Response {
    if let Err(refusal) = changing_form(request) {
        return refusal;
    }
    let reply = if on_home(backend) && row_of(backend, slot).connected() {
        backend.conn_disconnect(slot)
    } else {
        WebReply::Failed
    };
    see_other(back(Some(notice_of(reply, Notice::ConnDisconnected))))
}

#[cfg(test)]
mod caldav_tests;
#[cfg(test)]
mod hidden_tests;
#[cfg(test)]
#[cfg(all(feature = "microsoft-connector", feature = "google-connector"))]
mod secrecy_tests;
#[cfg(test)]
#[cfg(all(feature = "microsoft-connector", feature = "google-connector"))]
mod sign_tests;
#[cfg(test)]
mod tests;

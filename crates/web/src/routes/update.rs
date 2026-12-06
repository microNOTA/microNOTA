// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Updates section's routes: `POST /settings/update/check` (Check now), `POST
//! /settings/update/channel` (`channel`), `GET
//! /settings/update/install?from=release&version=…|previous|card` (the question; the device is
//! asked to pick, which is where a release's refusal or a missing condition appears, in words) and
//! `POST /settings/update/install` (the same fields, and `confirm=1` for a downgrade). Every `POST`
//! takes the cross-site rule first and, like every page, sits behind the password. A downgrade or
//! the previous version without `confirm=1` starts nothing and goes to the question; a version that
//! is not in the list is gone. The section itself is `GET /settings/update`.
//!
//! `update::{check_now, channel, confirm, install}`; `WebBackend::{update_view, update_check_now,
//! update_set_channel, update_pick, update_start}`.

use nota_core::params::UpdateChannel;
use nota_core::update::manifest::{page_list, Relation};
use nota_core::update::version::Version;
use nota_core::web::WebReply;

use super::settings::{changing_form, settings_location};
use super::{page, readouts, see_other};
use crate::backend::{UpdateStart, UpdateView, WebBackend};
use crate::http::{Form, Request, Response, StatusCode};
use crate::pages::settings::{update_confirm, SettingsSection, UpdatePick};
use crate::pages::{strings, Notice};

fn back(notice: Notice) -> Response {
    see_other(settings_location(SettingsSection::Update, Some(notice)))
}

/// What the form or the query names; nothing for a field that is missing, unknown or no version.
fn start_of(form: &Form) -> Option<UpdateStart> {
    match form.get(strings::F_UPD_FROM)? {
        strings::UPD_FROM_RELEASE => {
            let version = Version::parse(form.get(strings::F_UPD_VERSION)?).ok()?;
            Some(UpdateStart::Release(version))
        }
        strings::UPD_FROM_PREVIOUS => Some(UpdateStart::Previous),
        strings::UPD_FROM_CARD => Some(UpdateStart::Card),
        _ => None,
    }
}

/// The question's subject, from what the device holds now: a release of the list (not the running one), the kept previous version,
/// the file on the card. `None` = it is gone.
fn pick_of<'a>(view: &'a UpdateView, start: &UpdateStart) -> Option<UpdatePick<'a>> {
    match start {
        UpdateStart::Release(version) => {
            page_list(&view.releases, view.channel, &view.running, &view.failed)
                .into_iter()
                .find(|entry| {
                    entry.release.version == *version && entry.relation != Relation::Running
                })
                .map(|entry| UpdatePick::Release {
                    version: &entry.release.version,
                    relation: entry.relation,
                    failed: entry.failed,
                })
        }
        UpdateStart::Previous => view
            .previous
            .as_ref()
            .map(|v| UpdatePick::Previous(Some(v))),
        UpdateStart::Card => view
            .card
            .as_ref()
            .filter(|card| card.relation != Relation::Running)
            .map(|card| UpdatePick::Card {
                version: &card.version,
                relation: card.relation,
                failed: card.failed,
            }),
    }
}

/// `POST /settings/update/check`.
pub(super) fn check_now(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    if let Err(refusal) = changing_form(request) {
        return refusal;
    }
    match backend.update_check_now() {
        WebReply::Saved => back(Notice::UpdateChecking),
        _ => back(Notice::UpdateNotNow),
    }
}

/// `POST /settings/update/channel`.
pub(super) fn channel(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let channel = [UpdateChannel::Stable, UpdateChannel::Preview]
        .into_iter()
        .find(|c| form.get(strings::F_UPD_CHANNEL) == Some(strings::upd_channel_value(*c)));
    match channel.map(|channel| backend.update_set_channel(channel)) {
        Some(WebReply::Saved) => back(Notice::UpdateChannel),
        _ => back(Notice::NotSaved),
    }
}

/// `GET /settings/update/install`: the question, or the reason the update cannot start.
pub(super) fn confirm(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let Some(start) = start_of(request.query()) else {
        return back(Notice::UpdateGone);
    };
    let Some(view) = backend.update_view() else {
        return back(Notice::UpdateNotNow);
    };
    let Some(pick) = pick_of(&view, &start) else {
        return back(Notice::UpdateGone);
    };
    let cannot = backend.update_pick(&start).err();
    page(
        StatusCode::OK,
        update_confirm(
            &pick,
            &start,
            &view.running,
            cannot,
            None,
            &readouts(backend),
        ),
    )
}

/// `POST /settings/update/install`.
pub(super) fn install(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let Some(start) = start_of(&form) else {
        return back(Notice::UpdateGone);
    };
    let Some(view) = backend.update_view() else {
        return back(Notice::UpdateNotNow);
    };
    let Some(pick) = pick_of(&view, &start) else {
        return back(Notice::UpdateGone);
    };
    if pick.is_downgrade() && form.get(strings::F_UPD_CONFIRM) != Some("1") {
        return see_other(question_location(&start));
    }
    match backend.update_start(&start) {
        Ok(()) => back(Notice::UpdateStarted),
        Err(cannot) => page(
            StatusCode::CONFLICT,
            update_confirm(
                &pick,
                &start,
                &view.running,
                Some(cannot),
                None,
                &readouts(backend),
            ),
        ),
    }
}

/// The question's address for `start`.
fn question_location(start: &UpdateStart) -> String {
    let base = "/settings/update/install";
    let (from, field) = (strings::F_UPD_FROM, strings::F_UPD_VERSION);
    match start {
        UpdateStart::Release(version) => format!(
            "{base}?{from}={}&{field}={version}",
            strings::UPD_FROM_RELEASE
        ),
        UpdateStart::Previous => format!("{base}?{from}={}", strings::UPD_FROM_PREVIOUS),
        UpdateStart::Card => format!("{base}?{from}={}", strings::UPD_FROM_CARD),
    }
}

#[cfg(test)]
mod tests;

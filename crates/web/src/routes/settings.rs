// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The settings, status, clock and setup-join routes. The page validates
//! every value with `core::settings` before anything reaches the device: a refused
//! value is answered here with the form and its reason, and only a valid change goes to the
//! application, which validates it again. A device setting is validated against its step list;
//! a refused one is a 303 with `not-saved` (the row is a button, there is no form to show again).
//!
//! `setup_zone` reads the form's zone in setup mode; `save_network` saves it with `SetZone` before
//! `SaveNetwork`.

use nota_core::about::AboutFacts;
use nota_core::boot::ResetScope;
use nota_core::connect::Slot;
use nota_core::format::is_plausible_time;
use nota_core::nav::{RailMode, Shortcut};
use nota_core::params::{P_FULL_REFRESH_STEPS, P_HOLD_STEPS, P_SLEEP_STEPS};
use nota_core::settings::sending::ConnCard;
use nota_core::settings::{Invalid, NetworkInput, SettingsChange, Ssid, ZoneName};
use nota_core::time::{Millis, UnixSecs};
use nota_core::usage::Prices;
use nota_core::vocab::Vocabulary;
use nota_core::volume::VolumeLevel;
use nota_core::web::WebReply;

use super::{forbidden, notice_of, page, readouts, rejected, see_other};
use crate::backend::{
    CardView, ConnRow, OrgStatus, OutletView, SettingsSummary, SettingsView, SignPanel, TxStatus,
    UpdateView, WebBackend,
};
use crate::guard::may_change;
use crate::http::{Form, Request, Response, StatusCode};
use crate::pages::settings::{self as settings_page, Groups, Refused, SettingsSection};
use crate::pages::strings::{
    FIELD_HOLD, FIELD_INVERT, FIELD_RAIL, FIELD_REFRESH, FIELD_SHORTCUT_A, FIELD_SHORTCUT_B,
    FIELD_SLEEP, FIELD_VOLUME,
};
use crate::pages::{
    password, problem, setup, status as status_page, strings, Back, Notice, Readouts,
};

/// The fields of `POST /settings/device`.
const DEVICE_FIELDS: [&str; 8] = [
    FIELD_HOLD,
    FIELD_VOLUME,
    FIELD_SLEEP,
    FIELD_INVERT,
    FIELD_REFRESH,
    FIELD_RAIL,
    FIELD_SHORTCUT_A,
    FIELD_SHORTCUT_B,
];

/// Digits of a time in milliseconds since 1970 (13 until the year 2286).
const MS_DIGITS: usize = 15;

/// The section a path names: `/settings/<key>`; the keys are `strings::SECTIONS`.
pub(super) fn section_of(path: &str) -> Option<SettingsSection> {
    path.strip_prefix("/settings/")
        .and_then(SettingsSection::from_key)
}

/// `GET /settings` (the Device section; the Wi-Fi section in setup mode, whose forms are the
/// only ones it has to offer) and `GET /settings/<key>`.
pub(super) fn show(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let view = SettingsView {
        zone_moved: backend.zone_moved(),
        ..backend.settings()
    };
    let section = section_of(request.path()).unwrap_or(if view.setup {
        SettingsSection::Wifi
    } else {
        SettingsSection::Device
    });
    page(
        StatusCode::OK,
        settings_page::page(
            section,
            &view,
            Shown::for_section(backend, section).groups(),
            notice_of(request),
            None,
            &readouts(backend),
        ),
    )
}

/// `GET /settings/network/remove?ssid=…`: the confirmation; a name that is not
/// saved has nothing to remove.
pub(super) fn confirm_remove(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let view = backend.settings();
    let saved = request
        .query()
        .get("ssid")
        .and_then(|name| Ssid::parse(name).ok())
        .filter(|ssid| view.has_network(ssid));
    match saved {
        Some(ssid) => {
            let last = view.networks.len() == 1;
            page(
                StatusCode::OK,
                settings_page::confirm_remove(&ssid, last, &readouts(backend)),
            )
        }
        None => see_other(settings_location(SettingsSection::Wifi, None)),
    }
}

/// `GET /settings/reset`: the first question of the reset.
pub(super) fn confirm_reset(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    page(
        StatusCode::OK,
        settings_page::confirm_reset(&readouts(backend)),
    )
}

/// `POST /settings/reset`. `step=1` is the first answer and shows the second
/// question; `reset=1` with `scope=device|card` is both answers and makes the request. Any other
/// post does nothing but show the first question again.
pub(super) fn reset_device(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let scope = match (
        form.get(strings::FIELD_RESET),
        form.get(strings::FIELD_SCOPE),
    ) {
        (Some("1"), Some(strings::SCOPE_DEVICE)) => Some(ResetScope::Device),
        (Some("1"), Some(strings::SCOPE_CARD)) => Some(ResetScope::DeviceAndCard),
        _ => None,
    };
    let Some(scope) = scope else {
        return if form.get(strings::FIELD_RESET_STEP) == Some("1") {
            page(
                StatusCode::OK,
                settings_page::confirm_reset_card(&readouts(backend)),
            )
        } else {
            confirm_reset(request, backend)
        };
    };
    match backend.reset(scope) {
        WebReply::Saved => page(StatusCode::OK, settings_page::resetting(&readouts(backend))),
        _ => see_other(settings_location(
            SettingsSection::Advanced,
            Some(Notice::NotSaved),
        )),
    }
}

/// `POST /settings/network/remove` (`ssid`). A name that is not saved
/// is already removed: the page just shows the list again.
pub(super) fn remove_network(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let view = backend.settings();
    let Some(ssid) = form
        .get("ssid")
        .and_then(|name| Ssid::parse(name).ok())
        .filter(|ssid| view.has_network(ssid))
    else {
        return see_other(settings_location(SettingsSection::Wifi, None));
    };
    let last = view.networks.len() == 1;
    let notice = match backend.change(SettingsChange::RemoveNetwork(ssid)) {
        WebReply::Saved if last => Notice::NetworkRemovedLast,
        WebReply::Saved => Notice::NetworkRemoved,
        _ => Notice::NotSaved,
    };
    see_other(settings_location(SettingsSection::Wifi, Some(notice)))
}

/// `POST /settings/network` (`ssid`, `pass`): adds a network or updates the one of that name. In
/// setup mode a saved network is joined at once, so the browser goes on to the join's progress.
/// Setup also saves the form's `zone` first and refuses a form with none while none is saved, so
/// setup cannot end on UTC.
pub(super) fn save_network(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let ssid = form.get("ssid").unwrap_or_default();
    let view = backend.settings();
    let input = match NetworkInput::parse(ssid, form.get("pass").unwrap_or_default()) {
        Ok(input) => input,
        Err(reason) => return refused(backend, &view, Refused::Network { ssid, reason }),
    };
    if view.is_full() && !view.has_network(input.ssid()) {
        let reason = Invalid::NetworksFull;
        return refused(backend, &view, Refused::Network { ssid, reason });
    }
    if view.setup {
        match setup_zone(&form, &view) {
            Ok(zone) if view.zone == Some(zone) => {}
            Ok(zone) => {
                if backend.change(SettingsChange::SetZone(zone)) != WebReply::Saved {
                    return see_other(settings_location(
                        SettingsSection::Wifi,
                        Some(Notice::NotSaved),
                    ));
                }
            }
            Err(reason) => return refused(backend, &view, Refused::Network { ssid, reason }),
        }
    }
    match backend.change(SettingsChange::SaveNetwork(input)) {
        WebReply::Saved if view.setup => see_other("/setup/join".to_string()),
        WebReply::Saved => see_other(settings_location(
            SettingsSection::Wifi,
            Some(Notice::NetworkSaved),
        )),
        WebReply::Invalid(reason) => refused(
            backend,
            &backend.settings(),
            Refused::Network { ssid, reason },
        ),
        _ => see_other(settings_location(
            SettingsSection::Wifi,
            Some(Notice::NotSaved),
        )),
    }
}

/// The zone setup saves with the network: the form's, else the one already saved.
fn setup_zone(form: &Form, view: &SettingsView) -> Result<ZoneName, Invalid> {
    match form.get("zone").filter(|name| !name.is_empty()) {
        Some(name) => ZoneName::parse(name),
        None => view.zone.ok_or(Invalid::ZoneMissing),
    }
}

/// `POST /settings/zone` (`zone`, a name of the table or an alias of one).
pub(super) fn save_zone(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let zone = match ZoneName::parse(form.get("zone").unwrap_or_default()) {
        Ok(zone) => zone,
        Err(reason) => return refused(backend, &backend.settings(), Refused::Zone { reason }),
    };
    match backend.change(SettingsChange::SetZone(zone)) {
        WebReply::Saved => see_other(settings_location(
            SettingsSection::Wifi,
            Some(Notice::ZoneSaved),
        )),
        WebReply::Invalid(reason) => {
            refused(backend, &backend.settings(), Refused::Zone { reason })
        }
        _ => see_other(settings_location(
            SettingsSection::Wifi,
            Some(Notice::NotSaved),
        )),
    }
}

/// `POST /settings/zone/undo`: puts back what the first zone save re-read. Like
/// every POST it takes the cross-site rule first.
pub(super) fn undo_zone(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    if let Err(refusal) = changing_form(request) {
        return refusal;
    }
    let notice = match backend.zone_undo() {
        WebReply::Saved => Notice::ZoneUndone,
        WebReply::AlreadyGone => Notice::ZoneUndoGone,
        _ => Notice::NotSaved,
    };
    see_other(settings_location(SettingsSection::Wifi, Some(notice)))
}

/// `POST /settings/device` (exactly one of `hold`, `volume`, `sleep`, `invert`, `refresh`, `rail`,
/// `a_short`, `b_short`): the value must be one of the field's step list (an invalid value is
/// refused and nothing is applied), then it goes through the application like the zone; 303 with
/// `setting-saved` or `not-saved`.
pub(super) fn save_device(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let notice = match device_change(&form) {
        Some(change) => match backend.change(change) {
            WebReply::Saved => Notice::SettingSaved,
            _ => Notice::NotSaved,
        },
        None => Notice::NotSaved,
    };
    see_other(settings_location(SettingsSection::Device, Some(notice)))
}

/// The one device change a form asks for; `None` when it names no field, several, or a value
/// outside the field's steps.
fn device_change(form: &Form) -> Option<SettingsChange> {
    let mut present = DEVICE_FIELDS
        .iter()
        .filter(|field| form.get(field).is_some());
    let field = *present.next()?;
    if present.next().is_some() {
        return None;
    }
    let value = form.get(field)?;
    let number = || parse_number(value);
    match field {
        FIELD_HOLD => number()
            .map(Millis::new)
            .filter(|v| P_HOLD_STEPS.contains(v))
            .map(SettingsChange::Hold),
        FIELD_RAIL => code(value)
            .and_then(RailMode::from_code)
            .map(SettingsChange::Rail),
        // a target this build does not have is refused, as the device never steps to it
        FIELD_SHORTCUT_A => shortcut(value).map(SettingsChange::ShortcutA),
        FIELD_SHORTCUT_B => shortcut(value).map(SettingsChange::ShortcutB),
        FIELD_SLEEP => number()
            .map(Millis::from_secs)
            .filter(|v| P_SLEEP_STEPS.contains(v))
            .map(SettingsChange::Sleep),
        FIELD_REFRESH => number()
            .and_then(|count| u8::try_from(count).ok())
            .filter(|v| P_FULL_REFRESH_STEPS.contains(v))
            .map(SettingsChange::Refresh),
        FIELD_VOLUME => number()
            .and_then(|percent| u8::try_from(percent).ok())
            .and_then(VolumeLevel::from_percent)
            .map(SettingsChange::Volume),
        FIELD_INVERT => match value {
            "0" => Some(SettingsChange::Invert(false)),
            "1" => Some(SettingsChange::Invert(true)),
            _ => None,
        },
        _ => None,
    }
}

/// A code of one digit (the rail mode, a shortcut).
fn code(text: &str) -> Option<u8> {
    match text.as_bytes() {
        [d @ b'0'..=b'9'] => Some(d - b'0'),
        _ => None,
    }
}

fn shortcut(text: &str) -> Option<Shortcut> {
    code(text).and_then(Shortcut::from_code)
}

/// Up to six ASCII digits, no sign, no leading zero.
fn parse_number(text: &str) -> Option<u64> {
    (!text.is_empty()
        && text.len() <= 6
        && !text.starts_with('0')
        && text.bytes().all(|b| b.is_ascii_digit()))
    .then(|| text.parse().ok())
    .flatten()
}

/// `POST /clock` (`utc` = milliseconds since 1970, `from`). The device takes it only
/// while its clock is not set.
pub(super) fn set_clock(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let back = Back::parse(form.get("from"));
    let Some(utc) = form.get("utc").and_then(parse_ms) else {
        return page(StatusCode::BAD_REQUEST, problem(strings::BAD_CLOCK));
    };
    let notice = match backend.set_clock(utc) {
        WebReply::Saved => Notice::ClockSet,
        _ => Notice::ClockFailed,
    };
    let path = match back {
        Back::Memos => "/",
        Back::Status => "/status",
    };
    see_other(format!("{path}?msg={}", notice.code()))
}

/// `GET /status`.
pub(super) fn status(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let view = backend.settings();
    let status = backend.status();
    let tz = view.tz();
    let readouts = Readouts::of(&status, &tz);
    page(
        StatusCode::OK,
        status_page::page(
            &status,
            &backend.tx_status(),
            &backend.org_status(),
            view.zone,
            &tz,
            notice_of(request),
            &readouts,
        ),
    )
}

/// `GET /setup/join`.
pub(super) fn join(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    page(
        StatusCode::OK,
        setup::join(&backend.join_progress(), &readouts(backend)),
    )
}

/// The form of a state-changing request, after the cross-site rule.
pub(super) fn changing_form(request: &Request<'_>) -> Result<Form, Response> {
    if !may_change(request.head()) {
        return Err(forbidden());
    }
    request.form().map_err(rejected)
}

/// The settings page again with the refused form and its reason; nothing was applied.
pub(super) fn refused(
    backend: &dyn WebBackend,
    view: &SettingsView,
    refused: Refused<'_>,
) -> Response {
    page(
        StatusCode::BAD_REQUEST,
        settings_page::page(
            refused.section(),
            view,
            Shown::for_section(backend, refused.section()).groups(),
            None,
            Some(refused),
            &readouts(backend),
        ),
    )
}

/// What the settings page asks the application besides the settings themselves.
struct Shown {
    tx: TxStatus,
    org: OrgStatus,
    out: OutletView,
    /// Read only for the Connections section (an application read the other sections do not wait for).
    conns: [ConnRow; 2],
    sign: SignPanel,
    auth: password::View,
    prices: Prices,
    vocab: Vocabulary,
    summary: SettingsSummary,
    /// Read only for the Card section, like the update state.
    card: Option<CardView>,
    /// Read only for the Updates section: an application read the other sections do not wait for.
    update: Option<UpdateView>,
    /// Read for the same section: the signing keys card.
    about: Option<AboutFacts>,
}

impl Shown {
    fn for_section(backend: &dyn WebBackend, section: SettingsSection) -> Shown {
        Shown {
            tx: backend.tx_status(),
            org: backend.org_status(),
            out: backend.outlet(),
            conns: if section == SettingsSection::Connections {
                backend.conn_rows()
            } else {
                Slot::ALL.map(|slot| ConnRow::of_card(ConnCard::not_connected(slot)))
            },
            sign: if section == SettingsSection::Connections {
                backend.sign_panel()
            } else {
                SignPanel::default()
            },
            auth: super::password::view(backend),
            prices: backend.prices(),
            vocab: backend.vocabulary(),
            summary: backend.settings_summary(),
            card: (section == SettingsSection::Card)
                .then(|| backend.card_view())
                .flatten(),
            update: (section == SettingsSection::Update)
                .then(|| backend.update_view())
                .flatten(),
            about: (section == SettingsSection::Update)
                .then(|| backend.about())
                .flatten(),
        }
    }

    fn groups(&self) -> Groups<'_> {
        Groups {
            tx: &self.tx,
            org: &self.org,
            out: &self.out,
            conns: &self.conns,
            sign: &self.sign,
            auth: &self.auth,
            prices: &self.prices,
            vocab: &self.vocab,
            summary: &self.summary,
            card: self.card,
            update: self.update.as_ref(),
            about: self.about.as_ref(),
        }
    }
}

/// Where a settings `POST` goes back to: its own section, with the notice.
pub(super) fn settings_location(section: SettingsSection, notice: Option<Notice>) -> String {
    match notice {
        Some(notice) => format!("/settings/{}?msg={}", section.key(), notice.code()),
        None => format!("/settings/{}", section.key()),
    }
}

/// A plausible time (a year of `P_RTC_YEAR`) in milliseconds since 1970, as `Date.now()` gives it.
pub(super) fn parse_ms(text: &str) -> Option<UnixSecs> {
    if text.is_empty() || text.len() > MS_DIGITS || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let ms: i64 = text.parse().ok()?;
    Some(UnixSecs::new(ms / 1000)).filter(|&t| is_plausible_time(t))
}

#[cfg(test)]
mod menu_tests;
#[cfg(test)]
mod section_tests;
#[cfg(test)]
mod tests;

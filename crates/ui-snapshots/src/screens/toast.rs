// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The toasts: every kind (the transcription ones included) over Home with a full countdown (the clock toast has none),
//! a countdown running down, the failed join with the longest network name, over the recording
//! screen (the toast inverted relative to the inverted body), over a memo detail, and inverted.
//! Composed through `nota_ui::view` from `ViewModel::Toast`.

use nota_core::settings::Ssid;
use nota_core::view::{PlayState, ToastKind, ToastView, ViewModel};
use nota_core::Theme;
use nota_ui::components::COUNTDOWN_SEGMENTS;

use super::{home, memo_detail, recording};
use crate::{Fallible, Fixture, HOME, LONGEST};

fn toast(under: ViewModel, kind: ToastKind, countdown: Option<u8>) -> ViewModel {
    ViewModel::Toast {
        under: Box::new(under),
        toast: ToastView { kind, countdown },
    }
}

/// The toast as it first appears: the countdown full while it has a timeout.
fn fresh(under: ViewModel, kind: ToastKind) -> ViewModel {
    let countdown = kind.timed().then_some(COUNTDOWN_SEGMENTS);
    toast(under, kind, countdown)
}

pub fn fixtures() -> Fallible<Vec<Fixture>> {
    let home = || ViewModel::Home(home::view());
    let kinds = [
        ("toast_setting_clock", ToastKind::SettingClock),
        ("toast_card_full", ToastKind::CardFull { kept: false }),
        ("toast_card_full_kept", ToastKind::CardFull { kept: true }),
        ("toast_recording_limit", ToastKind::RecordingLimit),
        ("toast_no_card", ToastKind::NoCard),
        ("toast_save_failed", ToastKind::SaveFailed),
        ("toast_too_short", ToastKind::TooShort),
        ("toast_cannot_play", ToastKind::CannotPlay),
        ("toast_battery_low", ToastKind::BatteryLow),
        ("toast_delete_failed", ToastKind::DeleteFailed),
        ("toast_web_battery_too_low", ToastKind::WebBatteryTooLow),
        ("toast_web_closed", ToastKind::WebClosedBatteryLow),
        (
            "toast_join_failed",
            ToastKind::SetupJoinFailed(Ssid::parse(HOME)?),
        ),
        ("toast_not_yet", ToastKind::NotYet),
        ("toast_tx_key_rejected", ToastKind::TxKeyRejected),
        ("toast_tx_no_credit", ToastKind::TxNoCredit),
        ("toast_set_on_the_page", ToastKind::SetOnThePage),
        ("toast_agenda_full", ToastKind::AgendaFull),
    ];
    let mut models: Vec<(String, ViewModel, Theme)> = kinds
        .into_iter()
        .map(|(name, kind)| (name.to_string(), fresh(home(), kind), Theme::NORMAL))
        .collect();
    let recording = || -> Fallible<ViewModel> {
        Ok(ViewModel::Recording(recording::view(
            48,
            42,
            recording::band(&[12, 30, 22, 8], 42),
        )?))
    };
    let detail = ViewModel::MemoDetail(memo_detail::view(PlayState::Stopped, 0, 185)?);
    models.extend([
        (
            "toast_countdown_2".to_string(),
            toast(home(), ToastKind::TooShort, Some(2)),
            Theme::NORMAL,
        ),
        (
            "toast_join_failed_longest".to_string(),
            fresh(home(), ToastKind::SetupJoinFailed(Ssid::parse(LONGEST)?)),
            Theme::NORMAL,
        ),
        (
            "toast_rec_battery_low".to_string(),
            fresh(recording()?, ToastKind::BatteryLow),
            Theme::NORMAL,
        ),
        (
            "toast_memo_cannot_play".to_string(),
            fresh(detail, ToastKind::CannotPlay),
            Theme::NORMAL,
        ),
        (
            "toast_no_card_inverted".to_string(),
            fresh(home(), ToastKind::NoCard),
            Theme::INVERTED,
        ),
        (
            "toast_rec_battery_low_inverted".to_string(),
            fresh(recording()?, ToastKind::BatteryLow),
            Theme::INVERTED,
        ),
    ]);
    Ok(models
        .into_iter()
        .map(|(name, model, theme)| Fixture::themed(&name, nota_ui::view(&model), theme))
        .collect())
}

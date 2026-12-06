// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The delete dialog: over a paused memo detail (the only place it opens from), an hour-long
//! memo, the slim rail, in web mode, and inverted.

use nota_core::boot::ResetScope;
use nota_core::nav::{DialogKind, Rail};
use nota_core::view::{
    DialogView, MemoDetailView, PlayState, ResetDialogView, SettingState, SettingsLevel,
    SettingsView, ViewModel, WebUi, WifiState, FIRMWARE_VERSION,
};
use nota_core::web::WebIcon;
use nota_core::Theme;
use nota_ui::screens::dialog::{dialog, reset_dialog};
use nota_ui::EN;

use super::battery;
use super::memo_detail;
use crate::{subject, Fallible, Fixture};

fn over(under: ViewModel, length_secs: u64) -> Fallible<DialogView> {
    Ok(DialogView {
        kind: DialogKind::Delete,
        subject: subject(true)?,
        length_secs,
        item: None,
        under: Box::new(under),
    })
}

fn paused(web: Option<WebIcon>, rail: Rail) -> Fallible<ViewModel> {
    Ok(ViewModel::MemoDetail(MemoDetailView {
        web,
        rail,
        ..memo_detail::view(PlayState::Paused, 75, 185)?
    }))
}

pub fn fixtures() -> Fallible<Vec<Fixture>> {
    let views = [
        (
            "dialog_memo_slim",
            over(paused(None, Rail::Slim)?, 185)?,
            Theme::NORMAL,
        ),
        (
            "dialog_memo_paused",
            over(paused(None, Rail::Expanded)?, 185)?,
            Theme::NORMAL,
        ),
        (
            "dialog_hour_long",
            over(paused(None, Rail::Expanded)?, 3725)?,
            Theme::NORMAL,
        ),
        (
            "dialog_web",
            over(paused(Some(WebIcon::Web), Rail::Expanded)?, 185)?,
            Theme::NORMAL,
        ),
        (
            "dialog_memo_paused_inverted",
            over(paused(None, Rail::Expanded)?, 185)?,
            Theme::INVERTED,
        ),
    ];
    let mut all: Vec<Fixture> = views
        .into_iter()
        .map(|(name, view, theme)| Fixture::themed(name, dialog(&view, &EN), theme))
        .collect();
    all.extend(reset_fixtures());
    Ok(all)
}

/// The two reset questions over `RESET ›`, both rails
/// and inverted, and the `USB FLASH` question over its own row.
fn reset_fixtures() -> Vec<Fixture> {
    let under = |cursor: usize, rail| {
        let level = SettingsLevel::Reset;
        let rows = SettingState::new(WifiState::Off { saved: 2 }, WebUi::Off).rows(level);
        ViewModel::Settings(SettingsView {
            level,
            cursor,
            rows,
            fw: FIRMWARE_VERSION,
            battery: battery(82),
            rail,
            glyph: Default::default(),
        })
    };
    let ask = |card, rail| ResetDialogView {
        scope: if card {
            ResetScope::DeviceAndCard
        } else {
            ResetScope::Device
        },
        encrypted: false,
        under: Box::new(under(usize::from(card), rail)),
    };
    let download = ResetDialogView {
        scope: ResetScope::Download,
        encrypted: false,
        under: Box::new(under(3, Rail::Expanded)),
    };
    [
        ("dialog_reset", ask(false, Rail::Expanded), Theme::NORMAL),
        ("dialog_reset_slim", ask(false, Rail::Slim), Theme::NORMAL),
        (
            "dialog_reset_card",
            ask(true, Rail::Expanded),
            Theme::NORMAL,
        ),
        (
            "dialog_reset_card_slim",
            ask(true, Rail::Slim),
            Theme::NORMAL,
        ),
        (
            "dialog_reset_card_inverted",
            ask(true, Rail::Expanded),
            Theme::INVERTED,
        ),
        ("dialog_download", download, Theme::NORMAL),
    ]
    .into_iter()
    .map(|(name, view, theme)| Fixture::themed(name, reset_dialog(&view, &EN), theme))
    .collect()
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo detail: playing, paused and stopped, hour-long, unknown date, the cursor
//! on `DELETE`, the longest title, each web icon, no battery, inverted and the slim rail. The
//! chord's rail entry `TEXT` is drawn (no summary block).

use nota_core::nav::{Label, Rail};
use nota_core::organise::answer::OrgReason;
use nota_core::view::{MemoDetailView, PlayState, Preview};
use nota_core::web::WebIcon;
use nota_core::{BatteryReading, Theme};
use nota_ui::screens::memo_detail::memo_detail;
use nota_ui::EN;

use nota_core::transcribe::session::GlyphState;

use super::{battery, tx};
use crate::{subject, Fallible, Fixture};

pub(super) fn view(
    play: PlayState,
    elapsed_secs: u64,
    length_secs: u64,
) -> Fallible<MemoDetailView> {
    let subject = subject(true)?;
    Ok(MemoDetailView {
        title: subject.title(),
        subject,
        length_secs,
        play,
        elapsed_secs,
        cursor: 0,
        battery: battery(80),
        web: None,
        rail: Rail::Expanded,
        glyph: Default::default(),
        preview: Default::default(),
        chord: Some(Label::Text),
    })
}

pub fn fixtures() -> Fallible<Vec<Fixture>> {
    let playing = view(PlayState::Playing, 75, 185)?;
    let mut unknown = view(PlayState::Paused, 75, 185)?;
    unknown.subject.recorded_at = None;
    let mut titled = playing.clone();
    titled.title = "Sprint review notes abcd".to_string();
    let mut counted = playing.clone();
    counted.glyph = tx(GlyphState::Working, 12);
    counted.web = Some(WebIcon::Web);
    let mut views: Vec<(String, MemoDetailView, Theme)> = vec![
        ("memo_tx_working_12".to_string(), counted, Theme::NORMAL),
        (
            "memo_org_failed_full".to_string(),
            MemoDetailView {
                preview: Preview::OrganiseFailed(OrgReason::AgendaFull),
                ..view(PlayState::Stopped, 0, 185)?
            },
            Theme::NORMAL,
        ),
        ("memo_playing".to_string(), playing.clone(), Theme::NORMAL),
        (
            "memo_paused".to_string(),
            view(PlayState::Paused, 75, 185)?,
            Theme::NORMAL,
        ),
        (
            "memo_stopped".to_string(),
            view(PlayState::Stopped, 0, 185)?,
            Theme::NORMAL,
        ),
        (
            "memo_hour_long".to_string(),
            view(PlayState::Playing, 3725, 7384)?,
            Theme::NORMAL,
        ),
        (
            "memo_ended".to_string(),
            view(PlayState::Stopped, 185, 185)?,
            Theme::NORMAL,
        ),
        ("memo_unknown_date".to_string(), unknown, Theme::NORMAL),
        ("memo_longest_title".to_string(), titled, Theme::NORMAL),
        (
            "memo_web".to_string(),
            MemoDetailView {
                web: Some(WebIcon::Web),
                ..playing.clone()
            },
            Theme::NORMAL,
        ),
        (
            "memo_hotspot".to_string(),
            MemoDetailView {
                web: Some(WebIcon::Hotspot),
                ..playing.clone()
            },
            Theme::NORMAL,
        ),
        (
            "memo_battery_none".to_string(),
            MemoDetailView {
                battery: BatteryReading::none(),
                ..playing.clone()
            },
            Theme::NORMAL,
        ),
        (
            "memo_slim".to_string(),
            MemoDetailView {
                rail: Rail::Slim,
                ..playing.clone()
            },
            Theme::NORMAL,
        ),
        (
            "memo_playing_inverted".to_string(),
            playing.clone(),
            Theme::INVERTED,
        ),
    ];
    // the cursor on the strip is `memo_playing`; 1 is DELETE
    views.push((
        "memo_cursor_1".to_string(),
        MemoDetailView {
            cursor: 1,
            ..playing.clone()
        },
        Theme::NORMAL,
    ));
    Ok(views
        .into_iter()
        .map(|(name, view, theme)| Fixture::themed(&name, memo_detail(&view, &EN), theme))
        .collect())
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Home: clock set and not set, no card, 0 and 1 000 memos, the web and hotspot
//! icons, every battery step, inverted, the slim rail, and the idle band without stats
//! (`home_no_stats`).

use nota_core::nav::Rail;
use nota_core::view::{HomeStats, HomeView, MemoCount};
use nota_core::web::WebIcon;
use nota_core::{BatteryReading, Theme};
use nota_ui::screens::home::home;
use nota_ui::EN;

use nota_core::transcribe::session::GlyphState;

use super::{battery, now, tx, widest_date};
use crate::Fixture;

fn stats() -> Option<HomeStats> {
    Some(HomeStats {
        tasks: 4,
        events: 3,
    })
}

pub(super) fn view() -> HomeView {
    HomeView {
        now: Some(now()),
        memos: MemoCount::Count(47),
        stats: stats(),
        battery: battery(82),
        web: None,
        rail: Rail::Expanded,
        shortcuts: nota_core::nav::LabelState::default().shortcuts,
        glyph: Default::default(),
        timeline: Vec::new(),
        zone_missing: false,
        plain_card: false,
        saver: false,
        update: false,
    }
}

pub fn fixtures() -> Vec<Fixture> {
    let mut list: Vec<(&str, HomeView, Theme)> = vec![
        ("home", view(), Theme::NORMAL),
        (
            "home_slim",
            HomeView {
                rail: Rail::Slim,
                ..view()
            },
            Theme::NORMAL,
        ),
        ("home_inverted", view(), Theme::INVERTED),
        (
            "home_zone_missing",
            HomeView {
                zone_missing: true,
                plain_card: false,
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "home_zone_missing_slim",
            HomeView {
                zone_missing: true,
                plain_card: false,
                rail: Rail::Slim,
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "home_shortcuts_memos_off",
            HomeView {
                shortcuts: [
                    nota_core::nav::Shortcut::Memos,
                    nota_core::nav::Shortcut::Off,
                ],
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "home_shortcuts_memos_off_slim",
            HomeView {
                shortcuts: [
                    nota_core::nav::Shortcut::Off,
                    nota_core::nav::Shortcut::Memos,
                ],
                rail: Rail::Slim,
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "home_clock_not_set",
            HomeView {
                now: None,
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "home_no_card",
            HomeView {
                memos: MemoCount::NoCard,
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "home_0_memos",
            HomeView {
                memos: MemoCount::Count(0),
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "home_1000_memos",
            HomeView {
                memos: MemoCount::Count(1000),
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "home_widest_date",
            HomeView {
                now: Some(widest_date()),
                battery: battery(100),
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "home_web",
            HomeView {
                web: Some(WebIcon::Web),
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "home_hotspot",
            HomeView {
                web: Some(WebIcon::Hotspot),
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "home_tx_waiting",
            HomeView {
                glyph: tx(GlyphState::Waiting, 3),
                web: Some(WebIcon::Web),
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "home_tx_working_12",
            HomeView {
                glyph: tx(GlyphState::Working, 12),
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "home_tx_attention",
            HomeView {
                glyph: tx(GlyphState::Attention, 0),
                web: Some(WebIcon::Hotspot),
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "home_tx_attention_inverted",
            HomeView {
                glyph: tx(GlyphState::Attention, 0),
                web: Some(WebIcon::Hotspot),
                ..view()
            },
            Theme::INVERTED,
        ),
        (
            "home_no_stats",
            HomeView {
                stats: None,
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "home_battery_none",
            HomeView {
                battery: BatteryReading::none(),
                ..view()
            },
            Theme::NORMAL,
        ),
    ];
    let steps: Vec<(String, HomeView)> = [0, 10, 30, 50, 70, 90]
        .into_iter()
        .map(|percent| {
            (
                format!("home_battery_{percent}"),
                HomeView {
                    battery: battery(percent),
                    ..view()
                },
            )
        })
        .collect();
    let mut out: Vec<Fixture> = list
        .drain(..)
        .map(|(name, view, theme)| Fixture::themed(name, home(&view, &EN), theme))
        .collect();
    out.extend(
        steps
            .iter()
            .map(|(name, view)| Fixture::themed(name, home(view, &EN), Theme::NORMAL)),
    );
    out
}

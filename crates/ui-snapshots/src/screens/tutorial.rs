// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tutorial: each of the five cards, one with the slim rail and
//! one inverted.

use nota_core::nav::Rail;
use nota_core::params::P_TUTORIAL_CARDS;
use nota_core::view::TutorialView;
use nota_core::Theme;
use nota_ui::screens::tutorial::tutorial;
use nota_ui::EN;

use super::battery;
use crate::Fixture;

fn view(card: usize, rail: Rail) -> TutorialView {
    TutorialView {
        card,
        cards: P_TUTORIAL_CARDS,
        battery: battery(82),
        rail,
        glyph: Default::default(),
    }
}

pub fn fixtures() -> Vec<Fixture> {
    let mut list: Vec<(String, TutorialView, Theme)> = (0..P_TUTORIAL_CARDS)
        .map(|card| {
            (
                format!("tutorial_{}", card + 1),
                view(card, Rail::Expanded),
                Theme::NORMAL,
            )
        })
        .collect();
    list.push((
        "tutorial_4_slim".to_string(),
        view(3, Rail::Slim),
        Theme::NORMAL,
    ));
    list.push((
        "tutorial_1_inverted".to_string(),
        view(0, Rail::Expanded),
        Theme::INVERTED,
    ));
    list.into_iter()
        .map(|(name, view, theme)| Fixture::themed(&name, tutorial(&view, &EN), theme))
        .collect()
}

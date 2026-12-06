// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Menu: the cursor on each entry, the
//! counts not yet at hand, no card, 1 000 memos, inverted and the slim rail.

use nota_core::nav::Rail;
use nota_core::view::{MemoCount, MenuCounts, MenuView};
use nota_core::Theme;
use nota_ui::screens::menu::menu;
use nota_ui::EN;

use super::battery;
use crate::Fixture;

/// Open tasks, today's events, projects, waiting questions.
const COUNTS: MenuCounts = MenuCounts {
    tasks: 4,
    events: 3,
    projects: 3,
    questions: 2,
};

fn view(memos: MemoCount, counts: Option<MenuCounts>, cursor: usize, rail: Rail) -> MenuView {
    MenuView {
        counts,
        ..MenuView::new(memos, cursor, battery(82), rail)
    }
}

pub fn fixtures() -> Vec<Fixture> {
    let names = [
        "menu",
        "menu_tasks",
        "menu_calendar",
        "menu_projects",
        "menu_questions",
        "menu_settings",
    ];
    let mut list: Vec<(String, MenuView, Theme)> = names
        .iter()
        .enumerate()
        .map(|(cursor, name)| {
            (
                name.to_string(),
                view(MemoCount::Count(47), Some(COUNTS), cursor, Rail::Expanded),
                Theme::NORMAL,
            )
        })
        .collect();
    let more = [
        (
            "menu_slim",
            view(MemoCount::Count(47), Some(COUNTS), 2, Rail::Slim),
            Theme::NORMAL,
        ),
        (
            "menu_inverted",
            view(MemoCount::Count(47), Some(COUNTS), 0, Rail::Expanded),
            Theme::INVERTED,
        ),
        (
            "menu_no_card",
            view(MemoCount::NoCard, Some(COUNTS), 0, Rail::Expanded),
            Theme::NORMAL,
        ),
        (
            "menu_1000_memos",
            view(MemoCount::Count(1000), Some(COUNTS), 0, Rail::Expanded),
            Theme::NORMAL,
        ),
        (
            "menu_no_counts",
            view(MemoCount::Count(47), None, 1, Rail::Expanded),
            Theme::NORMAL,
        ),
    ];
    list.extend(more.map(|(name, view, theme)| (name.to_string(), view, theme)));
    list.into_iter()
        .map(|(name, view, theme)| Fixture::themed(&name, menu(&view, &EN), theme))
        .collect()
}

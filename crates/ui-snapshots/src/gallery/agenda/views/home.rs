// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Home's now mark and fixed stat strip and `Clarify`, drawn by the real `screens::home`: a caret
//! over the band at the time the screen was drawn; Standby's band has none. The strip
//! keeps `TASKS`, `EVENTS` and `BAT` in fixed places and leaves out a count of zero with its
//! label. `Clarify` is the Menu's row, `CLR` Home's shortcut word and `CLARIFY` the list's header.

use nota_core::nav::{LabelState, Rail, Shortcut};
use nota_core::time::LocalTime;
use nota_core::view::{HomeStats, HomeView, MemoCount, MenuCounts, MenuView, Span};
use nota_core::{BatteryReading, Theme};
use nota_ui::screens::{home::home, menu::menu, question_list::question_list};
use nota_ui::{Scene, Strings, EN};

use super::super::{chrome, lists};
use super::Fallible;
use crate::{need, Fixture};

fn hm(h: u16, m: u16) -> u16 {
    h * 60 + m
}

fn usual_day() -> Vec<Span> {
    [
        (hm(10, 0), hm(11, 0)),
        (hm(12, 30), hm(13, 30)),
        (hm(15, 0), hm(15, 30)),
        (hm(17, 0), hm(17, 1)),
    ]
    .map(|(start, end)| Span { start, end })
    .to_vec()
}

struct Home {
    now: (u8, u8),
    stats: (u32, u32),
    timeline: Vec<Span>,
    shortcut: Shortcut,
}

impl Home {
    fn at(h: u8, m: u8) -> Home {
        Home {
            now: (h, m),
            stats: (3, 2),
            timeline: usual_day(),
            shortcut: LabelState::default().shortcuts[0],
        }
    }

    fn view(&self) -> Fallible<HomeView> {
        let mut shortcuts = LabelState::default().shortcuts;
        shortcuts[0] = self.shortcut;
        let (h, m) = self.now;
        Ok(HomeView {
            now: Some(need(LocalTime::new(2026, 10, 22, h, m, 0), "now")?),
            memos: MemoCount::Count(47),
            stats: Some(HomeStats {
                tasks: self.stats.0,
                events: self.stats.1,
            }),
            battery: BatteryReading::new(3900, 80).unwrap_or_else(BatteryReading::none),
            web: None,
            rail: Rail::Expanded,
            shortcuts,
            glyph: Default::default(),
            timeline: self.timeline.clone(),
            zone_missing: false,
            plain_card: false,
            saver: false,
            update: false,
        })
    }
}

/// Home as the real drawer draws it: the now mark, the strip in fixed places, a zero count left out.
fn sheet(sample: &Home, strings: &Strings) -> Fallible<Scene> {
    Ok(home(&sample.view()?, strings))
}

fn menu_sheet(cursor: usize) -> Scene {
    let mut view = MenuView::new(
        MemoCount::Count(47),
        cursor,
        chrome().battery,
        Rail::Expanded,
    );
    view.counts = Some(MenuCounts {
        tasks: 5,
        events: 4,
        projects: 3,
        questions: 3,
    });
    menu(&view, &EN)
}

pub(super) fn fixtures() -> Fallible<Vec<Fixture>> {
    let mut out: Vec<(String, Scene, Theme)> = Vec::new();
    let usual = Home::at(14, 32);
    out.push(("now".to_string(), sheet(&usual, &EN)?, Theme::NORMAL));
    out.push((
        "now_inverted".to_string(),
        sheet(&usual, &EN)?,
        Theme::INVERTED,
    ));
    out.push((
        "now_in_event".to_string(),
        sheet(&Home::at(12, 50), &EN)?,
        Theme::NORMAL,
    ));
    out.push((
        "now_early".to_string(),
        sheet(&Home::at(7, 40), &EN)?,
        Theme::NORMAL,
    ));
    let free_day = Home {
        timeline: Vec::new(),
        ..Home::at(14, 32)
    };
    out.push((
        "now_no_events".to_string(),
        sheet(&free_day, &EN)?,
        Theme::NORMAL,
    ));
    for (stats, name) in [
        ((0, 2), "0_2"),
        ((3, 0), "3_0"),
        ((0, 0), "0_0"),
        ((12, 1), "12_1"),
        ((130, 15), "130_15"),
    ] {
        let home = Home {
            stats,
            ..Home::at(14, 32)
        };
        out.push((format!("strip_{name}"), sheet(&home, &EN)?, Theme::NORMAL));
    }

    let clr = Home {
        shortcut: Shortcut::Questions,
        ..Home::at(14, 32)
    };
    out.push(("home_clr".to_string(), sheet(&clr, &EN)?, Theme::NORMAL));
    out.push(("menu_clarify".to_string(), menu_sheet(4), Theme::NORMAL));
    out.push((
        "menu_clarify_inverted".to_string(),
        menu_sheet(4),
        Theme::INVERTED,
    ));
    out.push((
        "clarify".to_string(),
        question_list(&lists::questions_view(0)?, &EN),
        Theme::NORMAL,
    ));
    Ok(out
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(&format!("views_{name}"), scene, theme))
        .collect())
}

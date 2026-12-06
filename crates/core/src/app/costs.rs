// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `COSTS ›` in the application:
//! the card with this month's and the total estimated cost.
//!
//! The usage lives in `NOTA/STATS.JSN`, which only the `store` thread reads. Opening the card sends
//! `StatsStore::Read` and the press waits for the answer (`busy()`, as the transcript view does), so
//! the card is drawn once with its numbers and the `app` thread never touches the card. What is
//! kept is the two usages (the month and everything), not the file; they are dropped as soon as
//! the card is left, and the money is worked out at every draw from the prices in force, so a
//! price changed on the page while the card is open shows at the next draw. The month is the
//! local one of the moment the answer arrived, the same rule that counted into it
//! (`usage_counted`: an unset clock counts in `Month::FIRST`).
//!
//! `COSTS ›`: `SettingKey::Costs` sits after `ORGANISE`, `Screen::Costs` and
//! `ViewModel::Costs(CostsView { month, total: Cost, .. })` show it; `StatsStore::Read` is always answered
//! with `StoreEvent::Stats(Box<Stats>)` and `nota_storage::stats::read` is the one reader (the page
//! reuses it). This file keeps the month's and the total's `Usage` while the card is open (the press waits,
//! `busy()`); the money is `usage::cost` at every draw.
//!
//! The steps are `costs_open` (B long on `SettingKey::Costs`), `costs_loading` (`busy()` holds the
//! press), `on_stats_read` (keeps only the month's and the total's `Usage`), `costs_settle` (frees
//! them with the screen) and `costs_view` (prices them with `App::prices()` at every draw).

use super::{App, Effect, Screen, StatsStore, StoreCmd};
use crate::stats::Stats;
use crate::time::Millis;
use crate::usage::{cost, Month, Usage};
use crate::view::CostsView;

/// What the application keeps of the `COSTS ›` card.
#[derive(Debug, Default)]
pub(super) struct CostsFlow {
    /// `StatsStore::Read` went out and its answer has not come.
    asked: bool,
    /// The month and the total as the file held them when the answer came.
    held: Option<Held>,
}

#[derive(Debug, Clone, Copy)]
struct Held {
    month: Usage,
    total: Usage,
}

impl App {
    /// Opens the card: asks the `store` for the file and holds the draw until it answers.
    pub(super) fn costs_open(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.costs = CostsFlow {
            asked: true,
            held: None,
        };
        fx.push(Effect::Store(StoreCmd::Stats(StatsStore::Read)));
        self.open(now, Screen::Costs, fx);
    }

    /// The file arrived: the card is drawn if it is still the screen on show.
    pub(super) fn on_stats_read(&mut self, now: Millis, stats: &Stats, fx: &mut Vec<Effect>) {
        if !std::mem::take(&mut self.costs.asked) || self.screen != Screen::Costs {
            return;
        }
        let month = self
            .tx_clock(now)
            .utc
            .map_or(Month::FIRST, |at| Month::of(at, &self.tz));
        self.costs.held = Some(Held {
            month: stats.months.month(month),
            total: stats.months.total(),
        });
        self.render_if_ready(now, fx);
    }

    /// The card waits for the file: the press is held and nothing is drawn.
    pub(super) fn costs_loading(&self) -> bool {
        self.costs.asked
    }

    /// The card's view; the amounts of an empty file are zero.
    pub(super) fn costs_view(&self) -> CostsView {
        let held = self.costs.held.unwrap_or(Held {
            month: Usage::ZERO,
            total: Usage::ZERO,
        });
        CostsView {
            month: cost(&held.month, &self.prices),
            total: cost(&held.total, &self.prices),
            battery: self.shown_battery(),
            rail: self.rail,
            glyph: Default::default(),
        }
    }

    /// Runs at the end of every event: what the card held is freed with the screen.
    pub(super) fn costs_settle(&mut self) {
        if self.screen != Screen::Costs {
            self.costs = CostsFlow::default();
        }
    }
}

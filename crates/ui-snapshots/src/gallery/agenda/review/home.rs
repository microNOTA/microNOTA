// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Home and Standby after the review: the real drawer's shell, date, clock, stat strip (`TASKS` at
//! the column's left edge, `BAT` at its right edge, equal gaps, a raised `+` above 99) and its band.
//! The band is today's timeline: the timed events as ink blocks over the hours of the calendar day widened to the
//! day's events, no text, no tick, no now mark; overlapping events share the band's height in
//! lanes. The band keeps the dot raster behind the blocks, each block with a paper ring; a day without a timed event, or without a clock, is the
//! plain raster. Standby's dotted band shows the same timeline with the blocks as outlines on
//! paper.

use nota_core::nav::{LabelState, Rail};
use nota_core::time::LocalTime;
use nota_core::view::{HomeStats, HomeView, MemoCount, NextEvent, Span, StandbyView};
use nota_core::{BatteryReading, Theme};
use nota_ui::screens::home::home;
use nota_ui::screens::standby::standby;
use nota_ui::{Scene, EN};

use crate::{need, Fallible, Fixture};

fn now() -> Fallible<LocalTime> {
    need(LocalTime::new(2026, 10, 22, 14, 32, 0), "now")
}

fn hm(h: u16, m: u16) -> u16 {
    h * 60 + m
}

/// The days of the band's fixtures: today's timed events as spans, ordered by start.
pub(super) fn day(name: &str) -> Vec<Span> {
    let spans: &[(u16, u16)] = match name {
        "one" => &[(hm(10, 0), hm(11, 0))],
        "usual" => &[
            (hm(10, 0), hm(11, 0)),
            (hm(12, 30), hm(13, 30)),
            (hm(15, 0), hm(15, 30)),
            (hm(17, 0), hm(17, 1)),
        ],
        "overlap" => &[
            (hm(10, 0), hm(11, 30)),
            (hm(11, 0), hm(12, 0)),
            (hm(11, 15), hm(11, 45)),
            (hm(15, 0), hm(16, 0)),
        ],
        "short" => &[(hm(15, 0), hm(15, 5)), (hm(17, 0), hm(17, 1))],
        "midnight" => &[(hm(9, 0), hm(10, 0)), (hm(22, 0), hm(24, 0))],
        "crowded" => &[
            (hm(7, 30), hm(8, 0)),
            (hm(9, 0), hm(9, 15)),
            (hm(9, 30), hm(10, 30)),
            (hm(10, 0), hm(11, 0)),
            (hm(11, 30), hm(12, 0)),
            (hm(12, 30), hm(13, 30)),
            (hm(14, 0), hm(14, 1)),
            (hm(14, 30), hm(16, 0)),
            (hm(15, 0), hm(15, 30)),
            (hm(16, 30), hm(17, 0)),
            (hm(18, 0), hm(20, 30)),
        ],
        _ => &[],
    };
    spans
        .iter()
        .map(|&(start, end)| Span { start, end })
        .collect()
}

/// What one Home fixture shows.
pub(super) struct Home {
    pub clock: bool,
    pub stats: Option<(u32, u32)>,
    pub battery: Option<u8>,
    pub events: Vec<Span>,
    pub rail: Rail,
}

impl Home {
    pub(super) fn usual() -> Fallible<Home> {
        Ok(Home {
            clock: true,
            stats: Some((3, 2)),
            battery: Some(80),
            events: day("usual"),
            rail: Rail::Expanded,
        })
    }

    pub(super) fn scene(&self) -> Fallible<Scene> {
        let battery = match self.battery {
            Some(p) => need(BatteryReading::new(3900, p), "battery")?,
            None => BatteryReading::none(),
        };
        let view = HomeView {
            now: if self.clock { Some(now()?) } else { None },
            memos: MemoCount::Count(47),
            stats: self
                .stats
                .map(|(tasks, events)| HomeStats { tasks, events }),
            battery,
            web: None,
            rail: self.rail,
            shortcuts: LabelState::default().shortcuts,
            glyph: Default::default(),
            timeline: if self.clock {
                self.events.clone()
            } else {
                Vec::new()
            },
            zone_missing: false,
            plain_card: false,
            saver: false,
            update: false,
        };
        Ok(home(&view, &EN))
    }
}

/// Standby with today's timeline in its band, the next line a reminder.
fn standby_sheet(events: &[Span], clock: bool) -> Fallible<Scene> {
    let view = StandbyView {
        battery_pct: Some(80),
        now: if clock { Some(now()?) } else { None },
        next_event: clock.then(|| NextEvent::Reminder {
            days_ahead: 0,
            minute: 15 * 60,
            title: "Call the dentist".to_string(),
        }),
        to_transcribe: 0,
        saver: false,
        timeline: if clock { events.to_vec() } else { Vec::new() },
    };
    Ok(standby(&view, &EN))
}

pub(super) fn fixtures() -> Fallible<Vec<Fixture>> {
    let usual = || Home::usual();
    let mut sheets: Vec<(String, Home, Theme)> = Vec::new();
    for (rail, suffix) in [(Rail::Expanded, ""), (Rail::Slim, "_slim")] {
        let with = |stats, battery| -> Fallible<Home> {
            Ok(Home {
                stats,
                battery,
                rail,
                ..usual()?
            })
        };
        sheets.push((
            format!("rv_home{suffix}"),
            with(Some((3, 2)), Some(80))?,
            Theme::NORMAL,
        ));
        sheets.push((
            format!("rv_home_two_digits{suffix}"),
            with(Some((12, 15)), Some(100))?,
            Theme::NORMAL,
        ));
        sheets.push((
            format!("rv_home_over_99{suffix}"),
            with(Some((130, 99)), Some(90))?,
            Theme::NORMAL,
        ));
        sheets.push((
            format!("rv_home_bat_0{suffix}"),
            with(Some((0, 0)), Some(0))?,
            Theme::NORMAL,
        ));
        sheets.push((
            format!("rv_home_no_clock{suffix}"),
            Home {
                clock: false,
                stats: None,
                battery: Some(100),
                rail,
                ..usual()?
            },
            Theme::NORMAL,
        ));
    }
    sheets.push((
        "rv_home_no_battery".to_string(),
        Home {
            battery: None,
            ..usual()?
        },
        Theme::NORMAL,
    ));
    for name in [
        "none", "one", "usual", "overlap", "short", "midnight", "crowded",
    ] {
        sheets.push((
            format!("rv_band_{name}"),
            Home {
                events: day(name),
                ..usual()?
            },
            Theme::NORMAL,
        ));
    }
    sheets.push((
        "rv_band_overlap_inverted".to_string(),
        Home {
            events: day("overlap"),
            ..usual()?
        },
        Theme::INVERTED,
    ));
    let mut fixtures = sheets
        .into_iter()
        .map(|(name, home, theme)| Ok(Fixture::themed(&name, home.scene()?, theme)))
        .collect::<Fallible<Vec<_>>>()?;
    for (name, day_name, clock, theme) in [
        ("rv_standby", "usual", true, Theme::NORMAL),
        ("rv_standby_none", "none", true, Theme::NORMAL),
        ("rv_standby_one", "one", true, Theme::NORMAL),
        ("rv_standby_overlap", "overlap", true, Theme::NORMAL),
        ("rv_standby_short", "short", true, Theme::NORMAL),
        ("rv_standby_midnight", "midnight", true, Theme::NORMAL),
        ("rv_standby_crowded", "crowded", true, Theme::NORMAL),
        ("rv_standby_no_clock", "usual", false, Theme::NORMAL),
        (
            "rv_standby_overlap_inverted",
            "overlap",
            true,
            Theme::INVERTED,
        ),
    ] {
        let scene = standby_sheet(&day(day_name), clock)?;
        fixtures.push(Fixture::themed(name, scene, theme));
    }
    Ok(fixtures)
}

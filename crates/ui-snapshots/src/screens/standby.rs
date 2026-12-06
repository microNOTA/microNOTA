// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Standby: full and empty battery, with and without the next event, the
//! widest date, the clock not set, and the theme inverted (the body dark, Standby light).

use nota_core::view::{NextEvent, StandbyView};
use nota_core::Theme;
use nota_ui::screens::standby::standby;
use nota_ui::EN;

use super::{now, widest_date};
use crate::Fixture;

/// The afternoon's dentist, the usual next event of the sample Thursday.
fn next_event() -> Option<NextEvent> {
    Some(NextEvent::Event {
        days_ahead: 0,
        minute: Some(15 * 60 + 30),
        title: "Dentist".to_string(),
    })
}

pub(super) fn view() -> StandbyView {
    StandbyView {
        battery_pct: Some(82),
        now: Some(now()),
        next_event: next_event(),
        to_transcribe: 0,
        saver: false,
        timeline: Vec::new(),
    }
}

pub fn fixtures() -> Vec<Fixture> {
    let list: Vec<(&str, StandbyView, Theme)> = vec![
        ("standby", view(), Theme::NORMAL),
        ("standby_inverted", view(), Theme::INVERTED),
        (
            "standby_full_battery",
            StandbyView {
                battery_pct: Some(100),
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "standby_empty_battery",
            StandbyView {
                battery_pct: Some(0),
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "standby_no_reading",
            StandbyView {
                battery_pct: None,
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "standby_no_event",
            StandbyView {
                next_event: None,
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "standby_to_transcribe",
            StandbyView {
                to_transcribe: 3,
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "standby_to_transcribe_99plus_no_event",
            StandbyView {
                to_transcribe: 250,
                next_event: None,
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "standby_to_transcribe_inverted",
            StandbyView {
                to_transcribe: 3,
                ..view()
            },
            Theme::INVERTED,
        ),
        (
            "standby_widest_date",
            StandbyView {
                now: Some(widest_date()),
                ..view()
            },
            Theme::NORMAL,
        ),
        (
            "standby_clock_not_set",
            StandbyView {
                now: None,
                ..view()
            },
            Theme::NORMAL,
        ),
    ];
    list.into_iter()
        .map(|(name, view, theme)| Fixture::themed(name, standby(&view, &EN), theme))
        .collect()
}

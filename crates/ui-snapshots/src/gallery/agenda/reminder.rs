// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Reminder, drawn by the real `nota_ui::screens::reminder` from the sample views below: in ink inside the shell (labels `A: LATER /
//! CLOSE`, `B: - / DONE` or `OK`) and inverted as a whole at the end, like Recording, so it is
//! unmistakable whatever the theme. The bell and `REMINDER 14:00` on top with `1/2` right, the
//! item's title in TITLE (two lines), its due time or start and place below, no cursor.

use nota_core::view::ReminderView;
use nota_core::Theme;
use nota_ui::screens::reminder::reminder;
use nota_ui::EN;

use super::{chrome, date, Fallible};
use crate::Fixture;

fn task_reminder() -> Fallible<ReminderView> {
    Ok(ReminderView {
        event: false,
        title: "Call the dentist".to_string(),
        at: Some((date(10, 22)?, 14 * 60)),
        date: Some(date(10, 22)?),
        minute: Some(14 * 60),
        place: None,
        position: (1, 1),
        chrome: chrome(),
    })
}

fn event_reminder() -> Fallible<ReminderView> {
    Ok(ReminderView {
        event: true,
        title: "Dentist, the check-up with the night guard".to_string(),
        at: Some((date(10, 22)?, 14 * 60)),
        date: Some(date(10, 22)?),
        minute: Some(15 * 60),
        place: Some("Praxis Dr. Meier, Hauptstr. 12".to_string()),
        position: (2, 2),
        chrome: chrome(),
    })
}

/// An event alerted alone, its title longer than two lines.
fn long_title() -> Fallible<ReminderView> {
    Ok(ReminderView {
        title: "Quarterly planning review with the whole product and engineering teams".to_string(),
        position: (1, 1),
        ..event_reminder()?
    })
}

/// A task that has no due date, alerted after a snooze.
fn no_date() -> Fallible<ReminderView> {
    Ok(ReminderView {
        date: None,
        minute: None,
        ..task_reminder()?
    })
}

pub(super) fn fixtures() -> Fallible<Vec<Fixture>> {
    let sheets = vec![
        (
            "ag_reminder",
            reminder(&task_reminder()?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_reminder_event_2of2",
            reminder(&event_reminder()?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_reminder_event_long_title",
            reminder(&long_title()?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_reminder_no_date",
            reminder(&no_date()?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_reminder_inverted",
            reminder(&task_reminder()?, &EN),
            Theme::INVERTED,
        ),
    ];
    Ok(sheets
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(name, scene, theme))
        .collect())
}

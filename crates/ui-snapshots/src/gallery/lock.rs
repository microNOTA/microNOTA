// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The lock screens: Standby as the lock screen (the lock before `STANDBY`, `UNLOCK` for `HOME`, a hatched bar where
//! a hidden title would stand, the lock inverted on a chip while the device takes presses, `WRONG PATTERN` on a chip in
//! the top line); the combination lock in its own frame (with `3 TRIES LEFT`); the wait on Standby's frame; the setup's
//! symbols as two dots for A over B; the `LOCK` options; a reminder with a hatched bar for its title. Every picture is
//! drawn by `nota_ui::screens::lock` from a `LockCard`.

use nota_core::date::CivilDate;
use nota_core::lock::input::Symbol;
use nota_core::lock::policy::Wipe;
use nota_core::lock::setup::{Note, Options, Row};
use nota_core::nav::Rail;
use nota_core::time::{LocalTime, Millis};
use nota_core::transcribe::session::Glyph;
use nota_core::view::{
    Chrome, LockCard, LockMark, LockView, NextEvent, PatternName, PinName, ReminderView, Span,
    StandbyView,
};
use nota_core::{BatteryReading, Theme};
use nota_ui::screens::lock::lock as lock_screen_of;
use nota_ui::screens::reminder::reminder;
use nota_ui::{Scene, EN};

use crate::{need, Fallible, Fixture};

// --- The combination lock's entries ----------------------------------------------------------------

/// The combination lock's entry: the wheels' digits and the active one.
#[derive(Clone, Copy)]
struct Wheels {
    digits: [u8; 4],
    active: usize,
}

const FRESH: Wheels = Wheels {
    digits: [0; 4],
    active: 0,
};

const MIDWAY: Wheels = Wheels {
    digits: [4, 2, 7, 0],
    active: 2,
};

fn battery() -> BatteryReading {
    BatteryReading::new(3900, 80).unwrap_or_else(BatteryReading::none)
}

fn standby_view(title: &str) -> Fallible<StandbyView> {
    Ok(StandbyView {
        battery_pct: Some(80),
        now: Some(need(LocalTime::new(2026, 10, 22, 14, 32, 0), "now")?),
        next_event: Some(NextEvent::Reminder {
            days_ahead: 0,
            minute: 15 * 60,
            title: title.to_string(),
        }),
        to_transcribe: 0,
        saver: false,
        timeline: vec![
            Span {
                start: 9 * 60,
                end: 10 * 60,
            },
            Span {
                start: 15 * 60,
                end: 16 * 60,
            },
        ],
    })
}

// --- Standby as the lock screen, the wait, a reminder: the real drawers -----------------------------

fn lock_screen(mark: LockMark, titles: bool) -> Fallible<Scene> {
    let mut standby = standby_view("Call the dentist")?;
    if !titles {
        standby.next_event = standby.next_event.map(NextEvent::untitled);
    }
    Ok(drawn(LockCard::Screen {
        mark,
        standby,
        hidden: !titles,
    }))
}

fn wait() -> Scene {
    drawn(LockCard::Wait {
        left: Millis::from_secs(15 * 60),
        failures: 6,
    })
}

fn pin_tries(entry: Wheels) -> Scene {
    drawn(pin_card(PinName::Current, entry, Some(Note::TriesLeft(3))))
}

// --- Setup (the real drawers) ---------------------------------------------------------------------

fn view(card: LockCard) -> LockView {
    LockView {
        card,
        battery: battery(),
        rail: Rail::Slim,
        glyph: Glyph::ABSENT,
    }
}

fn drawn(card: LockCard) -> Scene {
    lock_screen_of(&view(card), &EN)
}

const PRESSED: [Symbol; 3] = [Symbol::A, Symbol::Both, Symbol::B];

fn pattern_card(name: PatternName, shown: &[Symbol], note: Option<Note>) -> LockCard {
    LockCard::Pattern {
        name,
        places: 4,
        shown: shown.to_vec(),
        note,
    }
}

fn pin_card(name: PinName, entry: Wheels, note: Option<Note>) -> LockCard {
    LockCard::Pin {
        name,
        digits: entry.digits,
        active: entry.active,
        note,
    }
}

fn form_card(row: Row, change: bool, wipe: Option<u8>) -> LockCard {
    LockCard::Form {
        options: Options {
            n: 4,
            titles: false,
            wipe: wipe.and_then(Wipe::at).unwrap_or(Wipe::OFF),
        },
        row,
        change,
    }
}

// --- A reminder while locked -----------------------------------------------------------------------

fn reminder_view(title: &str) -> Fallible<ReminderView> {
    Ok(ReminderView {
        event: false,
        title: title.to_string(),
        at: Some((need(CivilDate::new(2026, 10, 22), "date")?, 14 * 60)),
        date: Some(need(CivilDate::new(2026, 10, 22), "date")?),
        minute: Some(14 * 60),
        place: None,
        position: (1, 1),
        chrome: Chrome {
            battery: battery(),
            web: None,
            rail: Rail::Expanded,
            glyph: Glyph::ABSENT,
        },
    })
}

/// The real reminder drawn while locked: the title and the place cleared, a bar in the title's place.
fn reminder_hidden() -> Fallible<Scene> {
    let mut view = reminder_view("")?;
    view.place = None;
    Ok(drawn(LockCard::Reminder(view)))
}

// --- The sheet -------------------------------------------------------------------------------------

pub(crate) fn fixtures() -> Fallible<Vec<Fixture>> {
    let normal: Vec<(&str, Scene)> = vec![
        ("lock_screen", lock_screen(LockMark::Asleep, false)?),
        ("lock_screen_titles", lock_screen(LockMark::Asleep, true)?),
        ("lock_ready", lock_screen(LockMark::Ready, false)?),
        ("lock_wrong", lock_screen(LockMark::Wrong, false)?),
        ("lock_pin", drawn(pin_card(PinName::Current, MIDWAY, None))),
        (
            "lock_pin_fresh",
            drawn(pin_card(PinName::Current, FRESH, None)),
        ),
        ("lock_pin_tries", pin_tries(MIDWAY)),
        (
            "lock_pin_wrong",
            drawn(pin_card(PinName::Current, FRESH, Some(Note::Wrong))),
        ),
        ("lock_wait", wait()),
        (
            "lock_setup_pattern",
            drawn(pattern_card(PatternName::New, &PRESSED, None)),
        ),
        (
            "lock_setup_pattern_again",
            drawn(pattern_card(PatternName::Again, &PRESSED, None)),
        ),
        (
            "lock_setup_pattern_simple",
            drawn(pattern_card(PatternName::New, &[], Some(Note::Simple))),
        ),
        (
            "lock_setup_pattern_differs",
            drawn(pattern_card(PatternName::New, &[], Some(Note::Differs))),
        ),
        (
            "lock_setup_pattern_full",
            drawn(pattern_card(
                PatternName::New,
                &[Symbol::A, Symbol::Both, Symbol::B, Symbol::B],
                None,
            )),
        ),
        (
            "lock_current_pattern",
            drawn(pattern_card(PatternName::Current, &[], None)),
        ),
        (
            "lock_current_pattern_wrong",
            drawn(pattern_card(PatternName::Current, &[], Some(Note::Wrong))),
        ),
        ("lock_setup_pin", drawn(pin_card(PinName::New, FRESH, None))),
        (
            "lock_setup_pin_again",
            drawn(pin_card(PinName::Again, MIDWAY, None)),
        ),
        (
            "lock_setup_pin_simple",
            drawn(pin_card(PinName::New, FRESH, Some(Note::Simple))),
        ),
        (
            "lock_setup_pin_differs",
            drawn(pin_card(PinName::New, FRESH, Some(Note::Differs))),
        ),
        (
            "lock_setup_options",
            drawn(form_card(Row::Pattern, false, Some(12))),
        ),
        (
            "lock_setup_options_off",
            drawn(form_card(Row::Wipe, false, None)),
        ),
        (
            "lock_setup_options_next",
            drawn(form_card(Row::Next, false, None)),
        ),
        (
            "lock_change_options",
            drawn(form_card(Row::Next, true, Some(12))),
        ),
        (
            "lock_change_options_off",
            drawn(form_card(Row::TurnOff, true, Some(12))),
        ),
        ("lock_reminder", reminder_hidden()?),
        (
            "lock_reminder_titles",
            reminder(&reminder_view("Call the dentist")?, &EN),
        ),
    ];
    let inverted: Vec<(&str, Scene)> = vec![
        (
            "lock_pin_inverted",
            drawn(pin_card(PinName::Current, MIDWAY, None)),
        ),
        (
            "lock_setup_pattern_inverted",
            drawn(pattern_card(PatternName::New, &PRESSED, None)),
        ),
        (
            "lock_setup_options_inverted",
            drawn(form_card(Row::Pattern, false, Some(12))),
        ),
        ("lock_reminder_inverted", reminder_hidden()?),
    ];
    Ok(normal
        .into_iter()
        .map(|(name, scene)| Fixture::themed(name, scene, Theme::NORMAL))
        .chain(
            inverted
                .into_iter()
                .map(|(name, scene)| Fixture::themed(name, scene, Theme::INVERTED)),
        )
        .collect())
}

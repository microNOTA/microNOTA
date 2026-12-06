// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The hello screen (drawn by `screens::hello`), the chords taught and the Recording screen
//! without markers. The hello screen is a card on the dotted backdrop with `HELLO` very big,
//! `from microNOTA` under it and `A+B START` at the lower right, no chrome, and stays on the
//! panel while the device sleeps. The tutorial's chord card teaches the short chord (the next
//! view, a note `ON HOME: WEB`) and the long one (Home, a note `ON HOME: SETTINGS`); its
//! recording card loses `set a mark`. Standby's footer names where the chord lands: `A+B HOME`.

use nota_core::nav::Rail;
use nota_core::params::P_TUTORIAL_CARDS;
use nota_core::time::LocalTime;
use nota_core::view::{Band, NextEvent, RecordingView, Span, StandbyView, TutorialView};
use nota_core::{BatteryReading, Theme};
use nota_ui::components::{self, GLYPH_SLOT};
use nota_ui::font::Face;
use nota_ui::screens::{hello::hello, standby::standby, tutorial::tutorial};
use nota_ui::shell;
use nota_ui::strings::CardText;
use nota_ui::{Align, GestureGlyph, Item, Scene, Strings, EN};

use super::Fallible;
use crate::{id, need, Fixture};

// --- Standby's footer --------------------------------------------------------------------------

fn standby_view() -> Fallible<StandbyView> {
    let span = |start: u16, end: u16| Span { start, end };
    Ok(StandbyView {
        battery_pct: Some(80),
        now: Some(need(LocalTime::new(2026, 10, 22, 14, 32, 0), "now")?),
        next_event: Some(NextEvent::Reminder {
            days_ahead: 0,
            minute: 15 * 60,
            title: "Call the dentist".to_string(),
        }),
        to_transcribe: 0,
        saver: false,
        timeline: vec![span(600, 660), span(750, 810), span(900, 930)],
    })
}

// --- the tutorial ------------------------------------------------------------------------------

/// The lines of a card below the top of the card's inner box (`screens::tutorial`).
const LINES_DY: i32 = 33;
const LINE_PITCH: i32 = 15;
const GLYPH_DX: i32 = 20;
const TEXT_DX: i32 = 32;

/// One line of a card: the button word, its glyph and the meaning in BODY.
enum Line {
    Press(&'static str, GestureGlyph, &'static str),
}

/// The real chord card (3/5): both chords, their notes under them.
fn chord_card() -> Scene {
    let view = TutorialView {
        card: 2,
        cards: P_TUTORIAL_CARDS,
        battery: BatteryReading::new(3900, 80).unwrap_or_else(BatteryReading::none),
        rail: Rail::Expanded,
        glyph: Default::default(),
    };
    tutorial(&view, &EN)
}

/// Tutorial card `index` with `heading` and `lines` drawn over the real card's frame.
fn card(index: usize, heading: &'static str, lines: &[Line]) -> Scene {
    let mut cards = EN.tutorial_cards;
    cards[index] = CardText {
        heading,
        lines: &[],
    };
    let strings = Strings {
        tutorial_cards: cards,
        ..EN
    };
    let view = TutorialView {
        card: index,
        cards: P_TUTORIAL_CARDS,
        battery: BatteryReading::new(3900, 80).unwrap_or_else(BatteryReading::none),
        rail: Rail::Expanded,
        glyph: Default::default(),
    };
    let mut scene = tutorial(&view, &strings);
    let content = shell::content_box(Rail::Expanded);
    let rect = components::dialog_rect((content.x, content.y, content.w, content.h));
    let (x, y, w, _) = components::dialog_inner_of(rect);
    let mut line_y = y + LINES_DY;
    let body = Face::Body.metrics().line_height;
    let label = Face::Label.metrics().line_height;
    for line in lines {
        match *line {
            Line::Press(button, glyph, meaning) => {
                scene.push(Item::line(
                    x,
                    line_y + (body - label) / 2,
                    GLYPH_DX,
                    Align::Left,
                    Face::Label,
                    button,
                    false,
                ));
                scene.push(components::gesture_glyph(
                    x + GLYPH_DX,
                    line_y + (body - GLYPH_SLOT) / 2,
                    glyph,
                    false,
                ));
                scene.push(Item::line(
                    x + TEXT_DX,
                    line_y,
                    w - TEXT_DX,
                    Align::Left,
                    Face::Body,
                    meaning,
                    false,
                ));
                line_y += LINE_PITCH;
            }
        }
    }
    scene
}

// --- the Recording screen ----------------------------------------------------------------------

/// The Recording screen as `screens::recording` draws it: no `MARK` (A short does nothing)
/// and no ticks in the band.
fn recording_unmarked(elapsed_secs: u64) -> Fallible<Scene> {
    let mut band = Band::EMPTY;
    for i in 0..60_usize {
        band.push((i * 7 % 41) as u8);
    }
    let view = RecordingView {
        id: id(49)?,
        elapsed_secs,
        band,
        glyph: Default::default(),
    };
    Ok(nota_ui::screens::recording::recording(&view, &EN))
}

pub(super) fn fixtures() -> Fallible<Vec<Fixture>> {
    use GestureGlyph::Long;
    let record = [
        Line::Press("A", Long, "record"),
        Line::Press("A", Long, "stop"),
    ];
    let out: Vec<(&str, Scene, Theme)> = vec![
        ("hello", hello(&EN), Theme::NORMAL),
        ("hello_inverted", hello(&EN), Theme::INVERTED),
        ("tutorial_chords", chord_card(), Theme::NORMAL),
        ("tutorial_chords_inverted", chord_card(), Theme::INVERTED),
        (
            "tutorial_record",
            card(3, "Record on Home", &record),
            Theme::NORMAL,
        ),
        ("standby", standby(&standby_view()?, &EN), Theme::NORMAL),
        ("recording", recording_unmarked(754)?, Theme::NORMAL),
        (
            "recording_inverted",
            recording_unmarked(754)?,
            Theme::INVERTED,
        ),
    ];
    Ok(out
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(&format!("views_{name}"), scene, theme))
        .collect())
}

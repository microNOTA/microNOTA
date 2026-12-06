// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tutorial card: the shell with the card's
//! labels, the content box covered by the dot backdrop, and over it a box in the dialog's look
//! with the LABEL title and the position (`TUTORIAL 1/5`), the TITLE heading and one line per
//! gesture: the button (`A`, `B`, `A+B`), its drawn glyph and the meaning in BODY. The chord
//! card's two lines carry a LABEL note under them, where Home acts differently.

use nota_core::format::fmt_ratio;
use nota_core::nav::{self, LabelState, Screen};
use nota_core::params::P_TUTORIAL_CARDS;
use nota_core::refresh::Tone;
use nota_core::view::TutorialView;

use crate::components;
use crate::font::Face;
use crate::scene::{Align, GestureGlyph, Item, Scene};
use crate::shell::{self, HeaderRight};
use crate::strings::Strings;

/// The lines below the top of the card's inner box.
const HEADING_DY: i32 = 13;
const LINES_DY: i32 = 33;
const LINE_PITCH: i32 = 15;
/// The glyph slot and the meaning, right of the button word.
const GLYPH_DX: i32 = 20;
const TEXT_DX: i32 = 32;

/// Which button a gesture line is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Button {
    A,
    B,
    Chord,
}

/// The gestures of each card, in the order of its lines (`Strings::tutorial_cards`).
const PRESSES: [&[(Button, GestureGlyph)]; P_TUTORIAL_CARDS] = {
    use Button::{Chord, A, B};
    use GestureGlyph::{Long, Short};
    [
        &[(A, Short), (B, Short)],
        &[(A, Long), (B, Long)],
        &[(Chord, Short), (Chord, Long)],
        &[(A, Long), (A, Long)],
        &[(Chord, Short), (A, Long)],
    ]
};

/// The card that teaches the chords, and the note under each of its lines.
const CHORD_CARD: usize = 2;

/// The LABEL note under line `line` of card `index`, drawn at the glyph's x.
fn note(strings: &Strings, index: usize, line: usize) -> Option<&'static str> {
    match (index, line) {
        (CHORD_CARD, 0) => Some(strings.tutorial_note_short),
        (CHORD_CARD, 1) => Some(strings.tutorial_note_long),
        _ => None,
    }
}

pub fn tutorial(view: &TutorialView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let labels = nav::labels(&Screen::Tutorial, &LabelState::default());
    let right = HeaderRight {
        context: strings.tutorial_title,
        battery: shell::battery_step(&view.battery),
        glyph: view.glyph,
        ..HeaderRight::default()
    };
    scene.extend(shell::frame(&labels, view.rail, &right, strings));
    let content = shell::content_box(view.rail);
    let backdrop = (content.x, content.y, content.w, content.h);
    let rect = components::dialog_rect(backdrop);
    scene.extend(components::dialog_box_at(rect, backdrop));

    let index = view.card.min(P_TUTORIAL_CARDS - 1);
    let card = &strings.tutorial_cards[index];
    let (x, y, w, _) = components::dialog_inner_of(rect);
    let title = strings.tutorial_title;
    scene.push(Item::line(x, y, w, Align::Left, Face::Label, title, false));
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let position = fmt_ratio(count(index + 1), count(view.cards));
    scene.push(Item::line(
        x,
        y,
        w,
        Align::Right,
        Face::Label,
        &position,
        false,
    ));
    scene.push(Item::line(
        x,
        y + HEADING_DY,
        w,
        Align::Left,
        Face::Title,
        card.heading,
        false,
    ));
    let label_h = Face::Label.metrics().line_height;
    let mut notes = 0;
    for (i, (&(button, glyph), &meaning)) in PRESSES[index].iter().zip(card.lines).enumerate() {
        let line_y = y + LINES_DY + i as i32 * LINE_PITCH + notes * label_h;
        let word = match button {
            Button::A => strings.button_a,
            Button::B => strings.button_b,
            Button::Chord => strings.button_chord,
        };
        let label_y =
            line_y + (Face::Body.metrics().line_height - Face::Label.metrics().line_height) / 2;
        scene.push(Item::line(
            x,
            label_y,
            GLYPH_DX,
            Align::Left,
            Face::Label,
            word,
            false,
        ));
        let slot_y = line_y + (Face::Body.metrics().line_height - components::GLYPH_SLOT) / 2;
        scene.push(components::gesture_glyph(
            x + GLYPH_DX,
            slot_y,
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
        if let Some(text) = note(strings, index, i) {
            scene.push(Item::line(
                x + GLYPH_DX,
                line_y + LINE_PITCH - 1,
                w - GLYPH_DX,
                Align::Left,
                Face::Label,
                text,
                false,
            ));
            notes += 1;
        }
    }
    scene
}

#[cfg(test)]
mod tests {
    use nota_core::nav::Rail;
    use nota_core::BatteryReading;

    use super::*;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid, bounds};

    fn view(card: usize, rail: Rail) -> TutorialView {
        TutorialView {
            card,
            cards: P_TUTORIAL_CARDS,
            battery: BatteryReading::new(3900, 80).expect("reading"),
            rail,
            glyph: Default::default(),
        }
    }

    fn words(scene: &Scene) -> Vec<String> {
        scene
            .texts()
            .filter_map(|i| match i {
                Item::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn every_card_has_a_gesture_per_line_and_nothing_is_cut() {
        for (index, card) in EN.tutorial_cards.iter().enumerate() {
            assert_eq!(PRESSES[index].len(), card.lines.len(), "card {index}");
            for rail in [Rail::Expanded, Rail::Slim] {
                let scene = tutorial(&view(index, rail), &EN);
                assert_valid(&scene);
                let labels = nav::labels(&Screen::Tutorial, &LabelState::default());
                let right = HeaderRight {
                    context: EN.tutorial_title,
                    battery: shell::battery_step(&view(index, rail).battery),
                    ..HeaderRight::default()
                };
                assert_shell_rule(&scene, &shell::frame(&labels, rail, &right, &EN), rail);
                let found = words(&scene);
                assert!(found.contains(&card.heading.to_string()), "{found:?}");
                for line in card.lines {
                    assert!(
                        found.contains(&line.to_string()),
                        "{line:?} is cut: {found:?}"
                    );
                }
                let position = format!("{}/{}", index + 1, P_TUTORIAL_CARDS);
                assert!(found.contains(&position), "{found:?}");
                let glyphs = scene
                    .items
                    .iter()
                    .filter(|i| {
                        matches!(i, Item::Glyph { .. })
                            && crate::test_support::bounds(i).0 > shell::RAIL_W
                    })
                    .count();
                assert_eq!(glyphs, card.lines.len(), "card {index}");
            }
        }
    }

    #[test]
    fn a_card_lists_a_before_b_and_the_standby_card_has_two_lines() {
        assert_eq!(PRESSES[1][0], (Button::A, GestureGlyph::Long));
        assert_eq!(PRESSES[1][1], (Button::B, GestureGlyph::Long));
        assert_eq!(EN.tutorial_cards[1].lines, ["back", "open, act"]);
        let last = P_TUTORIAL_CARDS - 1;
        assert_eq!(PRESSES[last].len(), 2);
        assert_eq!(EN.tutorial_cards[last].lines, ["wake", "wake, record"]);
    }

    #[test]
    fn the_lines_stay_inside_the_card() {
        let content = shell::content_box(Rail::Expanded);
        let rect = components::dialog_rect((content.x, content.y, content.w, content.h));
        let edge = rect.1 + rect.3 - components::DIALOG_BORDER;
        for index in 0..P_TUTORIAL_CARDS {
            let scene = tutorial(&view(index, Rail::Expanded), &EN);
            let bottom = scene
                .items
                .iter()
                .filter(|i| matches!(i, Item::Text { .. } | Item::Glyph { .. }))
                .map(|i| bounds(i).1 + bounds(i).3)
                .max()
                .unwrap_or(0);
            assert!(bottom <= edge, "card {index}: {bottom} > {edge}");
        }
    }

    #[test]
    fn the_chord_card_notes_say_where_home_differs() {
        let found = words(&tutorial(&view(CHORD_CARD, Rail::Expanded), &EN));
        for text in ["next view", "ON HOME: WEB", "Home", "ON HOME: SETTINGS"] {
            assert!(found.contains(&text.to_string()), "{text:?}: {found:?}");
        }
        for index in (0..P_TUTORIAL_CARDS).filter(|&i| i != CHORD_CARD) {
            let found = words(&tutorial(&view(index, Rail::Expanded), &EN));
            assert!(found.iter().all(|t| !t.starts_with("ON HOME")), "{index}");
        }
    }
}

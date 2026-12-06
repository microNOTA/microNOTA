// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The hello screen of a new owner: drawn once at the
//! first power-on after a reset of settings and left on the panel while the device sleeps. A card
//! as the transcript's (`card::big_card`: frame, hard shadow, dotted backdrop), no chrome (no
//! button does anything but the chord): `HELLO` very big in DISPLAY XL, the logo (`Icon::Logo`,
//! the product's name drawn) under it and the chord's hint, glyph and
//! `A+B START`, very small at the lower right.
//!
//! `standby::{footer, group_at, group_width}` are shared with the standby screen; the screen is
//! `Screen::Hello`, woken by `Wake::Hello`, slept with `SleepReason::Hello`, kept by the RTC flag `HELLO`.

use nota_core::refresh::Tone;

use crate::font::Face;
use crate::icons::Icon;
use crate::scene::{Align, GestureGlyph, Item, Scene};
use crate::screens::card::big_card_at;
use crate::screens::standby::{group_at, group_width};
use crate::shell::Rect;
use crate::strings::Strings;
use crate::SCREEN;

/// The card's frame, shorter than the content box so that the dots show above and below it.
const CARD: Rect = Rect {
    x: 4,
    y: 30,
    w: 184,
    h: 132,
};
const SCREEN_BOX: Rect = Rect {
    x: 0,
    y: 0,
    w: SCREEN,
    h: SCREEN,
};
/// The `HELLO` line box starts this far above its capitals' top.
const CAPS_DY: i32 = 17;
/// Capitals' top below the card's inner top; the logo's top below it too.
const CAPS_TOP: i32 = 10;
const LOGO_TOP: i32 = 68;
/// Gap between the card's inner edge and the hint.
const HINT_PAD: i32 = 1;

pub fn hello(strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let (card, (x, y, w, h)) = big_card_at(SCREEN_BOX, CARD);
    scene.extend(card);
    let word_y = y + CAPS_TOP - CAPS_DY;
    scene.push(Item::line(
        x,
        word_y,
        w,
        Align::Center,
        Face::DisplayXl,
        strings.hello_word,
        false,
    ));
    let (logo_w, _) = Icon::Logo.dimensions();
    scene.push(Item::icon(
        x + (w - logo_w) / 2,
        y + LOGO_TOP,
        Icon::Logo,
        false,
    ));
    let (button, word) = (strings.button_chord, strings.word_start);
    group_at(
        &mut scene,
        x + w - group_width(button, word) - HINT_PAD,
        y + h - Face::Label.metrics().line_height - HINT_PAD,
        GestureGlyph::Short,
        button,
        word,
    );
    scene
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font;
    use crate::icons::Icon;
    use crate::strings::EN;
    use crate::test_support::{assert_valid, icons};

    fn texts(scene: &Scene) -> Vec<(i32, i32, String)> {
        scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text { x, y, text, .. } => Some((*x, *y, text.clone())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_screen_is_a_card_with_hello_the_logo_and_the_chord_hint() {
        let scene = hello(&EN);
        assert_valid(&scene);
        assert_eq!(scene.tone, Tone::Light);
        assert!(
            !scene.items.iter().any(|i| matches!(i, Item::Invert { .. })),
            "no header, no inverted frame"
        );
        let words: Vec<String> = texts(&scene).into_iter().map(|t| t.2).collect();
        assert_eq!(words, ["HELLO", "A+B", "START"]);
        assert_eq!(icons(&scene), [(18, 108, Icon::Logo)]);
    }

    #[test]
    fn the_big_word_and_the_logo_fit_inside_the_card() {
        let (_, (_, _, w, h)) = big_card_at(SCREEN_BOX, CARD);
        let word = font::measure(Face::DisplayXl, EN.hello_word);
        assert!(word <= w, "{word} px of {w}");
        let (logo_w, logo_h) = Icon::Logo.dimensions();
        assert!(logo_w <= w, "{logo_w} px of {w}");
        assert!(LOGO_TOP + logo_h <= h, "the logo ends inside the card");
    }

    #[test]
    fn the_logo_stands_between_the_big_word_and_the_hint() {
        let scene = hello(&EN);
        let (_, logo_y, _) = icons(&scene)[0];
        let hint_y = texts(&scene).iter().map(|t| t.1).max().expect("the hint");
        assert!(
            logo_y + Icon::Logo.dimensions().1 < hint_y,
            "{logo_y} against {hint_y}"
        );
    }

    #[test]
    fn the_hint_stands_at_the_lower_right_inside_the_card() {
        let scene = hello(&EN);
        let (_, (x, y, w, h)) = big_card_at(SCREEN_BOX, CARD);
        let hint: Vec<_> = texts(&scene)
            .into_iter()
            .filter(|t| t.2 == "A+B" || t.2 == "START")
            .collect();
        assert_eq!(hint.len(), 2);
        for (tx, ty, text) in hint {
            let right = tx + font::measure(Face::Label, &text);
            assert!(right <= x + w, "{text} ends at {right}");
            assert!(ty > y + h / 2, "{text} at {ty}");
        }
    }
}

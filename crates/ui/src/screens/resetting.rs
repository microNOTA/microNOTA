// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `RESETTING` screen: the one frame the boot that erases
//! the device draws before any thread runs. No chrome (no button does anything while it runs):
//! two TITLE lines and two BODY lines, centred, like the unsupported-hardware screen.

use nota_core::refresh::Tone;

use crate::font::Face;
use crate::scene::{Align, Item, Scene};
use crate::strings::Strings;
use crate::SCREEN;

const TITLE_Y: i32 = 62;
const BODY_Y: i32 = 116;
/// Margin left and right of the centred lines.
const EDGE: i32 = 6;

/// Where the running count of erased files stands, under the two BODY lines.
const COUNT_Y: i32 = 168;

/// The screen; `erased` is the number of card files removed so far, shown once there is one (a
/// wipe of a full card takes minutes).
pub fn resetting(strings: &Strings, erased: Option<u32>) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    if let Some(erased) = erased {
        scene.push(Item::line(
            EDGE,
            COUNT_Y,
            SCREEN - 2 * EDGE,
            Align::Center,
            Face::Body,
            &strings.fmt_erased(erased),
            false,
        ));
    }
    let lines = [
        (TITLE_Y, Face::Title, strings.resetting_title),
        (BODY_Y, Face::Body, strings.resetting_body),
    ];
    for (top, face, texts) in lines {
        let pitch = face.metrics().line_height;
        for (i, text) in texts.iter().enumerate() {
            scene.push(Item::line(
                EDGE,
                top + i as i32 * pitch,
                SCREEN - 2 * EDGE,
                Align::Center,
                face,
                text,
                false,
            ));
        }
    }
    scene
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font;
    use crate::strings::EN;
    use crate::test_support::assert_valid;

    #[test]
    fn the_screen_has_no_chrome_and_every_line_is_centred_and_whole() {
        let scene = resetting(&EN, None);
        assert_valid(&scene);
        assert_eq!(scene.tone, Tone::Light);
        assert!(
            !scene.items.iter().any(|i| matches!(i, Item::Invert { .. })),
            "no header"
        );
        let lines: Vec<&str> = scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text { align, text, .. } => {
                    assert_eq!(*align, Align::Center);
                    assert!(!text.contains(font::ELLIPSIS), "{text:?}");
                    Some(text.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            lines,
            [
                "Resetting",
                "the device",
                "Do not switch it off.",
                "It restarts by itself."
            ]
        );
    }
}

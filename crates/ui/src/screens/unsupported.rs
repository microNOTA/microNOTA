// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The unsupported-hardware screen: the one fault that
//! stays a full screen and never times out. No chrome (no button does anything): the symbol, two
//! TITLE lines and two BODY lines, centred.

use nota_core::refresh::Tone;

use crate::font::Face;
use crate::icons::Icon;
use crate::scene::{Align, Item, Scene};
use crate::strings::Strings;
use crate::SCREEN;

const ICON_Y: i32 = 30;
const TITLE_Y: i32 = 76;
const BODY_Y: i32 = 124;
/// Margin left and right of the centred lines.
const EDGE: i32 = 6;

pub fn unsupported(strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let icon = Icon::NoEntry;
    scene.push(Item::icon((SCREEN - icon.size()) / 2, ICON_Y, icon, false));
    let lines = [
        (TITLE_Y, Face::Title, strings.unsupported_title),
        (BODY_Y, Face::Body, strings.unsupported_body),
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
    use crate::test_support::{assert_valid, icons};

    #[test]
    fn the_screen_has_no_chrome_and_every_line_is_centred_and_whole() {
        let scene = unsupported(&EN);
        assert_valid(&scene);
        assert_eq!(scene.tone, Tone::Light);
        assert!(
            !scene.items.iter().any(|i| matches!(i, Item::Invert { .. })),
            "no header"
        );
        assert_eq!(icons(&scene), [(84, ICON_Y, Icon::NoEntry)]);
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
                "Unsupported",
                "hardware",
                "Needs 8 MB flash and",
                "8 MB PSRAM."
            ]
        );
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `USB FLASH` screen: drawn once after YES on the `USB FLASH` question and left on
//! the panel, which does not change in the ROM's loader. No chrome (no button does anything): one TITLE
//! line and five BODY lines, centred; the BODY says that the computer can install firmware, how to leave
//! (unplug and replug the USB cable) and that the picture stays.

use nota_core::refresh::Tone;

use crate::font::Face;
use crate::scene::{Align, Item, Scene};
use crate::strings::Strings;
use crate::SCREEN;

const TITLE_Y: i32 = 30;
const BODY_Y: i32 = 72;
/// Margin left and right of the centred lines.
const EDGE: i32 = 6;

pub fn download(strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let title = [strings.usb_flash_title];
    for (top, face, texts) in [
        (TITLE_Y, Face::Title, &title[..]),
        (BODY_Y, Face::Body, &strings.usb_flash_body[..]),
    ] {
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
        let scene = download(&EN);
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
                "USB flash",
                "The computer can install",
                "firmware now. To leave:",
                "unplug and replug the USB",
                "cable. The screen stays as",
                "it is."
            ]
        );
    }

    #[test]
    fn the_body_tells_how_to_leave() {
        let body = EN.usb_flash_body.join(" ");
        assert!(
            body.contains("unplug") && body.contains("USB cable"),
            "{body}"
        );
    }
}

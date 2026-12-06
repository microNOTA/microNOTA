// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The USB drive's screen: the big card under the header context `USB DRIVE`, `CARD ON THE
//! COMPUTER`, the free space in TITLE, `OF` the volume's size, a bar of what is used and the foot `EJECT IT ON THE COMPUTER` (an encrypted card
//! adds `ENCRYPTED CARD` above it). No button is labelled; "Eject first" is a toast over it (`screens::toast`).

use nota_core::nav::{Labels, Rail};
use nota_core::refresh::Tone;
use nota_core::view::DriveView;

use crate::components::{self, PROGRESS_SEGMENTS};
use crate::font::Face;
use crate::scene::Scene;
use crate::screens::card::{big_card, Flow};
use crate::shell::{self, HeaderRight};
use crate::strings::Strings;

/// The bar's distance under the card's last line (the flow has added its line gap already).
const BAR_DY: i32 = 2;

pub fn drive(view: &DriveView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let right = HeaderRight {
        context: strings.setting_usb_drive,
        battery: shell::battery_step(&view.battery),
        glyph: view.glyph,
        ..HeaderRight::default()
    };
    scene.extend(shell::frame(&Labels::NONE, Rail::Slim, &right, strings));
    let (card, inner) = big_card(shell::content_box(Rail::Slim));
    scene.extend(card);

    let mut flow = Flow::new(inner);
    flow.top(&mut scene, strings.drive_top, None);
    flow.line(&mut scene, Face::Title, &strings.fmt_drive_free(view.free));
    flow.line(&mut scene, Face::Label, &strings.fmt_drive_of(view.total));
    let (x, y) = flow.at();
    let filled = components::segments_of(view.used_percent(), PROGRESS_SEGMENTS);
    scene.extend(components::progress(x, y + BAR_DY, filled));
    if view.encrypted {
        flow.foot(&mut scene, strings.drive_encrypted, 1);
    }
    flow.foot(&mut scene, strings.drive_foot, 0);
    scene
}

#[cfg(test)]
mod tests {
    use nota_core::view::ToastKind;
    use nota_core::BatteryReading;

    use super::*;
    use crate::scene::Item;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid};

    const GIB: u64 = 1 << 30;

    fn view(free: u64, total: u64, encrypted: bool) -> DriveView {
        DriveView {
            free,
            total,
            encrypted,
            battery: BatteryReading::none(),
            glyph: Default::default(),
        }
    }

    fn texts(scene: &Scene) -> Vec<String> {
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Text { text, .. } => Some(text.to_string()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_card_says_the_free_space_the_size_and_how_to_leave() {
        let scene = drive(&view(5 * GIB + GIB / 5, 7 * GIB + 2 * GIB / 5, false), &EN);
        let words = texts(&scene);
        assert!(words.contains(&"CARD ON THE COMPUTER".to_string()));
        assert!(words.contains(&"5.2 GB free".to_string()), "{words:?}");
        assert!(words.contains(&"OF 7.4 GB".to_string()), "{words:?}");
        assert!(words.contains(&"EJECT IT ON THE COMPUTER".to_string()));
        assert!(
            words.contains(&"USB DRIVE".to_string()),
            "the header context"
        );
        assert!(!words.contains(&"ENCRYPTED CARD".to_string()));
        assert_valid(&scene);
        let shell = shell::frame(
            &Labels::NONE,
            Rail::Slim,
            &HeaderRight {
                context: EN.setting_usb_drive,
                battery: shell::battery_step(&BatteryReading::none()),
                ..HeaderRight::default()
            },
            &EN,
        );
        assert_shell_rule(&scene, &shell, Rail::Slim);
    }

    #[test]
    fn an_encrypted_card_says_so_above_the_foot() {
        let scene = drive(&view(GIB, 4 * GIB, true), &EN);
        assert!(texts(&scene).contains(&"ENCRYPTED CARD".to_string()));
        assert_valid(&scene);
    }

    #[test]
    fn a_full_and_an_empty_card_draw_and_the_bar_follows_the_used_share() {
        for (free, total) in [(0, 8 * GIB), (8 * GIB, 8 * GIB), (0, 0), (GIB, 0)] {
            assert_valid(&drive(&view(free, total, false), &EN));
        }
        let empty = drive(&view(8 * GIB, 8 * GIB, false), &EN);
        let third = drive(&view(5 * GIB, 8 * GIB, false), &EN);
        let full = drive(&view(0, 8 * GIB, false), &EN);
        assert_ne!(empty.items, third.items, "filled segments are drawn");
        assert_ne!(third.items, full.items);
        assert_ne!(empty.items, full.items);
        let again = drive(&view(5 * GIB, 8 * GIB, false), &EN);
        assert_eq!(third.items, again.items, "a pure function of the view");
    }

    #[test]
    fn eject_first_is_a_toast_over_the_drive() {
        let under = drive(&view(GIB, 4 * GIB, false), &EN);
        let toast = crate::screens::toast::over(
            under,
            &nota_core::view::ToastView::new(ToastKind::EjectFirst),
            &EN,
        );
        let words = texts(&toast);
        assert!(words.contains(&"Eject first".to_string()), "{words:?}");
        assert!(words.contains(&"THEN RECORD".to_string()), "{words:?}");
        assert_valid(&toast);
    }
}

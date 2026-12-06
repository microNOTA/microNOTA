// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `ABOUT ›`: the big card of `SENDING ›` with the context
//! `ABOUT` and its pages. Page 1 `DEVICE`: the state in TITLE (`Open`, `Locked`, `Partly locked`), its note in BODY, the dotted
//! rule, then `FIRMWARE` (A's version) and `UPDATER` (B's, `NONE` while the second slot holds none). Then `TRUSTED KEYS`, three a
//! page: each key's name and its fingerprint (16 hex digits in fours), a dotted rule between two keys. B short the next page, A
//! short the previous, A long closes; the slim rail.

use nota_core::nav::{self, Screen};
use nota_core::refresh::Tone;
use nota_core::view::AboutView;

use crate::font::Face;
use crate::scene::Scene;
use crate::screens::card::{big_card, Flow};
use crate::shell::{self, HeaderRight};
use crate::strings::Strings;

pub fn about(view: &AboutView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let labels = nav::labels(&Screen::About, &view.label_state());
    let right = HeaderRight {
        context: strings.setting_about,
        battery: shell::battery_step(&view.battery),
        glyph: view.glyph,
        ..HeaderRight::default()
    };
    scene.extend(shell::frame(&labels, view.rail, &right, strings));
    let (card, inner) = big_card(shell::content_box(view.rail));
    scene.extend(card);

    let mut flow = Flow::new(inner);
    let pages = view.facts.pages();
    let page = view.page.min(pages - 1);
    let ratio = Some((page as u32 + 1, pages as u32));
    if page == 0 {
        device(&mut scene, &mut flow, view, ratio, strings);
    } else {
        keys(&mut scene, &mut flow, view, page, ratio, strings);
    }
    scene
}

/// Page 1: the chip's state and the two versions.
fn device(
    scene: &mut Scene,
    flow: &mut Flow,
    view: &AboutView,
    ratio: Option<(u32, u32)>,
    strings: &Strings,
) {
    flow.top(scene, strings.about_device, ratio);
    let (state, note) = strings.about_state(view.facts.lock());
    flow.line(scene, Face::Title, state);
    flow.line(scene, Face::Body, note);
    flow.rule(scene);
    flow.pair(
        scene,
        Face::Label,
        strings.about_firmware,
        view.facts.firmware,
    );
    let updater = view
        .facts
        .updater
        .map_or_else(|| strings.about_none.to_string(), |v| v.to_string());
    flow.pair(scene, Face::Label, strings.about_updater, &updater);
}

/// A page of keys: the name, the fingerprint, a rule between two.
fn keys(
    scene: &mut Scene,
    flow: &mut Flow,
    view: &AboutView,
    page: usize,
    ratio: Option<(u32, u32)>,
    strings: &Strings,
) {
    flow.top(scene, strings.about_keys, ratio);
    let keys = view.facts.keys_on(page);
    if keys.is_empty() {
        flow.line(scene, Face::Label, strings.about_none);
    }
    for (i, key) in keys.iter().enumerate() {
        if i > 0 {
            flow.rule(scene);
        }
        flow.line(scene, Face::Label, &strings.key_name(key.name));
        flow.line(scene, Face::Label, &key.fingerprint());
    }
}

#[cfg(test)]
mod tests {
    use nota_core::about::{trusted_keys, AboutFacts, KeyName};
    use nota_core::chip::{ChipState, Fuses, KeyBlock, PURPOSE_DIGEST0};
    use nota_core::nav::Rail;
    use nota_core::BatteryReading;

    use super::*;
    use crate::scene::Item;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid};

    fn built_in() -> [(KeyName, [u8; 32]); 3] {
        [
            (KeyName::Project, [0x3F; 32]),
            (KeyName::Backup, [0x91; 32]),
            (KeyName::Development, [0x7B; 32]),
        ]
    }

    fn view(chip: Option<ChipState>, owner: bool, page: usize, rail: Rail) -> AboutView {
        let keys = trusted_keys(chip.as_ref(), &built_in(), owner.then_some([0xE1; 32]));
        AboutView {
            facts: AboutFacts {
                chip,
                firmware: "0.1.0",
                updater: Some(1),
                keys,
            },
            page,
            battery: BatteryReading::new(3900, 82).unwrap_or_else(BatteryReading::none),
            rail,
            glyph: Default::default(),
        }
    }

    fn open() -> Option<ChipState> {
        Some(ChipState::from_fuses(&Fuses::default()))
    }

    fn locked() -> Option<ChipState> {
        let mut fuses = Fuses {
            secure_boot_en: true,
            spi_boot_crypt_cnt: 1,
            dis_pad_jtag: true,
            dis_usb_jtag: true,
            enable_security_download: true,
            ..Fuses::default()
        };
        fuses.key_blocks[0] = KeyBlock {
            purpose: PURPOSE_DIGEST0,
            digest: Some([0x3F; 32]),
        };
        fuses.key_blocks[1] = KeyBlock {
            purpose: PURPOSE_DIGEST0 + 1,
            digest: Some([0x05; 32]),
        };
        Some(ChipState::from_fuses(&fuses))
    }

    fn texts(scene: &Scene) -> Vec<String> {
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_device_page_says_the_state_and_both_versions() {
        let shown = texts(&about(&view(open(), false, 0, Rail::Slim), &EN));
        assert_eq!(
            shown,
            [
                "BACK",
                "ABOUT",
                "DEVICE",
                "1/2",
                "Open",
                "Any firmware runs",
                "FIRMWARE",
                "0.1.0",
                "UPDATER",
                "1"
            ]
        );
        let mut none = view(locked(), false, 0, Rail::Slim);
        none.facts.updater = None;
        let shown = texts(&about(&none, &EN));
        for want in ["Locked", "Signed only", "NONE"] {
            assert!(shown.iter().any(|t| t == want), "{want:?} in {shown:?}");
        }
        let unread = texts(&about(&view(None, false, 0, Rail::Slim), &EN));
        assert!(unread.contains(&"Unknown".to_string()), "{unread:?}");
    }

    #[test]
    fn the_keys_come_three_a_page_with_their_fingerprints() {
        let shown = texts(&about(&view(open(), true, 1, Rail::Slim), &EN));
        assert_eq!(
            shown,
            [
                "UP",
                "BACK",
                "ABOUT",
                "TRUSTED KEYS",
                "2/3",
                "PROJECT",
                "3F3F 3F3F 3F3F 3F3F",
                "BACKUP",
                "9191 9191 9191 9191",
                "DEVELOPMENT",
                "7B7B 7B7B 7B7B 7B7B"
            ]
        );
        let last = texts(&about(&view(open(), true, 2, Rail::Slim), &EN));
        assert!(last.contains(&"OWNER".to_string()), "{last:?}");
        let chip = texts(&about(&view(locked(), false, 1, Rail::Slim), &EN));
        assert!(chip.contains(&"PROJECT".to_string()));
        assert!(chip.contains(&"OWNER".to_string()), "{chip:?}");
    }

    #[test]
    fn every_page_is_valid_at_both_rails_and_fits_the_card() {
        for rail in [Rail::Slim, Rail::Expanded] {
            for (chip, owner) in [(open(), true), (locked(), false), (None, false)] {
                let pages = view(chip.clone(), owner, 0, rail).facts.pages();
                for page in 0..pages {
                    let view = view(chip.clone(), owner, page, rail);
                    let scene = about(&view, &EN);
                    assert_valid(&scene);
                    let shell = shell::frame(
                        &nav::labels(&Screen::About, &view.label_state()),
                        rail,
                        &HeaderRight {
                            context: EN.setting_about,
                            battery: shell::battery_step(&view.battery),
                            ..HeaderRight::default()
                        },
                        &EN,
                    );
                    assert_shell_rule(&scene, &shell, rail);
                    let inner = big_card(shell::content_box(rail)).1;
                    for item in &scene.items {
                        if let Item::Text { y, face, text, .. } = item {
                            if *y >= inner.1 {
                                let bottom = y + face.metrics().line_height;
                                assert!(bottom <= inner.1 + inner.3, "{text:?} ends at {bottom}");
                            }
                        }
                    }
                }
            }
        }
    }
}

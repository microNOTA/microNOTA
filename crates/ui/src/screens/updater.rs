// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! B's screens: the updater's progress with its bar and its last resort, in
//! the BODY face alone, centred, with no chrome. B draws these and nothing else of `nota-ui`: this module uses only `components::progress`,
//! the BODY face, the scene and the strings (a test reads the `use` lines), so B's image carries no other screen. `Installing` is
//! shown again for every segment of the bar that fills; the foot of the last resort names B's version.

use nota_core::params::{K_CARD_FILE, K_UPDATER_VERSION};
use nota_core::refresh::Tone;
use nota_core::update::updater::{Need, Screen};

use crate::components::{self, PROGRESS_W};
use crate::font::Face;
use crate::scene::{Align, Item, Scene};
use crate::strings::Strings;
use crate::SCREEN;

/// B's one face.
const FACE: Face = Face::Body;
const MARGIN: i32 = 6;
/// Where the first line of the progress screen stands, and where its bar does.
const INSTALLING_TOP: i32 = 34;
const BAR_Y: i32 = 176;
/// The last resort's first line when it asks for a file (the card is in) and when it asks for the card.
const PUT_FILE_TOP: i32 = 36;
const INSERT_TOP: i32 = 70;
const FOOT_Y: i32 = 178;

/// What B shows for `screen`.
pub fn updater(screen: &Screen, strings: &Strings) -> Scene {
    match screen {
        Screen::Installing {
            from,
            to,
            back,
            done,
        } => installing(from, to, *back, *done, strings),
        Screen::LastResort { need, refused } => {
            let reason = refused.map(|why| strings.refusal(why));
            last_resort(*need, reason, strings)
        }
    }
}

/// Centred lines from `top`; a `None` is half a line of space.
fn lines(top: i32, lines: &[Option<&str>]) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let pitch = FACE.metrics().line_height;
    let mut y = top;
    for line in lines {
        let Some(line) = line else {
            y += pitch / 2;
            continue;
        };
        scene.push(Item::line(
            MARGIN,
            y,
            SCREEN - 2 * MARGIN,
            Align::Center,
            FACE,
            line,
            false,
        ));
        y += pitch;
    }
    scene
}

/// The copy: the versions, "do not remove the card", and the bar of the 4 KiB pieces written; `back` puts the previous version back
/// (`to` is then the previous version and `from` the one that did not start).
fn installing(
    from: &nota_core::update::version::Version,
    to: &nota_core::update::version::Version,
    back: bool,
    done: u8,
    strings: &Strings,
) -> Scene {
    let mut scene = if back {
        lines(
            INSTALLING_TOP,
            &[
                Some(strings.updater_going_back),
                Some(&strings.fmt_updater_back_to(to)),
                None,
                Some(&strings.fmt_updater_failed(from)),
                None,
                Some(strings.updater_dont_remove),
                Some(strings.updater_the_card),
            ],
        )
    } else {
        lines(
            INSTALLING_TOP,
            &[
                Some(strings.updater_installing),
                Some(&strings.fmt_updater_versions(from, to)),
                None,
                Some(strings.updater_dont_remove),
                Some(strings.updater_the_card),
                None,
                Some(strings.updater_restarts),
            ],
        )
    };
    scene.extend(components::progress((SCREEN - PROGRESS_W) / 2, BAR_Y, done));
    scene
}

/// What B needs (a card, or a file on it), the refusal of a file it found, the button that tries again, and B's version.
fn last_resort(need: Need, refused: Option<&str>, strings: &Strings) -> Scene {
    let mut text: Vec<Option<&str>> = match need {
        Need::PutFile => vec![
            Some(strings.updater_put_file),
            Some(strings.updater_on_the_card),
            Some(K_CARD_FILE),
            None,
            Some(strings.updater_then_press_a),
        ],
        Need::InsertCard => vec![Some(strings.updater_insert), Some(strings.updater_then_a)],
    };
    if let Some(why) = refused {
        text.extend([None, Some(strings.updater_file_there), Some(why)]);
    }
    let top = match need {
        Need::PutFile => PUT_FILE_TOP,
        Need::InsertCard => INSERT_TOP,
    };
    let mut scene = lines(top, &text);
    scene.push(Item::line(
        MARGIN,
        FOOT_Y,
        SCREEN - 2 * MARGIN,
        Align::Center,
        FACE,
        &strings.fmt_updater_version(K_UPDATER_VERSION),
        false,
    ));
    scene
}

#[cfg(test)]
mod tests {
    use nota_core::update::check::Refusal;
    use nota_core::update::version::Version;

    use super::*;
    use crate::font;
    use crate::strings::EN;
    use crate::test_support::assert_valid;

    fn installing_screen(back: bool, done: u8) -> Screen {
        Screen::Installing {
            from: Version::new(0, 1, 0),
            to: Version::new(0, 2, 0),
            back,
            done,
        }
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
    fn the_copy_names_both_versions_and_the_card() {
        let shown = texts(&updater(&installing_screen(false, 4), &EN));
        assert_eq!(
            shown,
            [
                "Updating",
                "0.1.0 to 0.2.0",
                "Do not remove",
                "the card.",
                "It restarts by itself."
            ]
        );
        let back = Screen::Installing {
            from: Version::new(0, 2, 0),
            to: Version::new(0, 1, 0),
            back: true,
            done: 7,
        };
        let shown = texts(&updater(&back, &EN));
        assert_eq!(shown[0], "Going back");
        assert_eq!(shown[1], "to 0.1.0");
        assert_eq!(shown[2], "0.2.0 did not start.");
    }

    #[test]
    fn the_last_resort_asks_for_the_card_or_a_file_and_names_a_refusal() {
        let card = texts(&updater(
            &Screen::LastResort {
                need: Need::InsertCard,
                refused: None,
            },
            &EN,
        ));
        assert_eq!(card, ["Insert the card,", "then press A.", "Updater 1"]);
        let file = texts(&updater(
            &Screen::LastResort {
                need: Need::PutFile,
                refused: Some(Refusal::BadSignature),
            },
            &EN,
        ));
        assert!(file.contains(&K_CARD_FILE.to_owned()), "{file:?}");
        assert!(file.contains(&"The file there:".to_owned()), "{file:?}");
        assert!(file.contains(&EN.refuse_signature.to_owned()), "{file:?}");
    }

    #[test]
    fn every_line_fits_the_screen_in_the_one_face() {
        let mut screens = vec![];
        for back in [false, true] {
            for done in [0, 5, 10] {
                screens.push(installing_screen(back, done));
            }
        }
        for need in [Need::InsertCard, Need::PutFile] {
            screens.push(Screen::LastResort {
                need,
                refused: None,
            });
            for why in Refusal::ALL {
                screens.push(Screen::LastResort {
                    need,
                    refused: Some(why),
                });
            }
        }
        for screen in screens {
            let scene = updater(&screen, &EN);
            assert_valid(&scene);
            for item in &scene.items {
                if let Item::Text { face, text, w, .. } = item {
                    assert_eq!(*face, FACE, "{screen:?}: B draws one face");
                    assert!(
                        font::measure(FACE, text) <= SCREEN - 2 * MARGIN,
                        "{screen:?}: {text:?} is {w} px"
                    );
                }
            }
            assert!(
                scene.items.iter().all(|item| match item {
                    Item::Text { y, face, .. } => y + face.metrics().line_height <= SCREEN,
                    _ => true,
                }),
                "{screen:?} stays on the panel"
            );
        }
    }

    /// The bar is `done` segments of the progress bar's ten, nothing else drawn but text.
    #[test]
    fn the_bar_fills_with_the_copy() {
        let ink = |done| {
            updater(&installing_screen(false, done), &EN)
                .items
                .iter()
                .filter(|item| matches!(item, Item::Rect { .. }))
                .count()
        };
        assert_eq!(ink(0), 10, "ten outlined segments");
        assert!(ink(10) >= ink(0));
        assert_eq!(
            nota_core::update::updater::BAR_SEGMENTS,
            components::PROGRESS_SEGMENTS
        );
    }

    /// B links the renderer, the BODY face and these screens only: this module names no other screen, icon or
    /// shell part, so none is pulled into B's image through it.
    #[test]
    fn this_module_uses_only_what_b_links() {
        let source = include_str!("updater.rs");
        let body = source.split("#[cfg(test)]").next().unwrap_or_default();
        let allowed = [
            "crate::components::{self, PROGRESS_W}",
            "crate::font::Face",
            "crate::scene::{Align, Item, Scene}",
            "crate::strings::Strings",
            "crate::SCREEN",
        ];
        for line in body
            .lines()
            .filter(|l| l.trim_start().starts_with("use crate"))
        {
            let path = line.trim().trim_start_matches("use ").trim_end_matches(';');
            assert!(allowed.contains(&path), "B must not link {path}");
        }
        assert!(!body.contains("shell::") && !body.contains("Icon"));
    }
}

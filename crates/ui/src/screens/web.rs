// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The joining and the web ready screens under the shell, the wifi icon right.
//!
//! **Joining** has Home's shape (its only label is A long `CANCEL`): the LABEL `CONNECTING TO` at the top of the
//! column, the whole network name in TITLE below it (broken over up to three lines), and a
//! hatched band where Home has its dotted one: the join is busy.
//! **Web ready** is centred on the column: the LABEL caption, the page code (the numeric address) at the largest module size that leaves room for the two TITLE lines below it, the name
//! (`nota.local` or the fallback name) and the number.

use nota_core::nav::{self, LabelState, Screen};
use nota_core::refresh::Tone;
use nota_core::view::{JoiningView, WebReadyView};
use nota_core::web::page_code_text;

use crate::font::{self, Face};
use crate::icons::Icon;
use crate::qr::MIN_MODULE_PX;
use crate::scene::{Align, Item, Paint, Scene};
use crate::shell::{self, HeaderRight, Rect};
use crate::strings::Strings;

use super::code_in;

/// Top of the LABEL caption of both screens.
pub const TOP_Y: i32 = 24;
/// Joining: the first TITLE line of the name, at most this many lines, and the busy band (Home's
/// band position and height).
const NAME_Y: i32 = 36;
const NAME_LINES: usize = 3;
const BAND_Y: i32 = 137;
const BAND_H: i32 = 12;
/// Web ready: the name and the number lines; the number's line box ends on the column's
/// bottom edge.
const READY_NAME_Y: i32 = 156;
const READY_NUMBER_Y: i32 = 175;

pub fn joining(view: &JoiningView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let labels = nav::labels(&Screen::Joining, &LabelState::default());
    scene.extend(shell::frame(&labels, view.rail, &header(view), strings));
    let inner = shell::content_inner(view.rail);
    scene.push(Item::line(
        inner.x,
        TOP_Y,
        inner.w,
        Align::Left,
        Face::Label,
        strings.joining_caption,
        false,
    ));
    let name = match &view.ssid {
        Some(ssid) => ssid.as_str(),
        None => strings.joining_any,
    };
    let pitch = Face::Title.metrics().line_height;
    for (i, line) in name_lines(Face::Title, name, inner.w, NAME_LINES)
        .iter()
        .enumerate()
    {
        scene.push(Item::line(
            inner.x,
            NAME_Y + pitch * i as i32,
            inner.w,
            Align::Left,
            Face::Title,
            line,
            false,
        ));
    }
    scene.push(Item::Rect {
        x: inner.x,
        y: BAND_Y,
        w: inner.w,
        h: BAND_H,
        paint: Paint::Hatch,
        outline: false,
    });
    scene
}

fn header(view: &JoiningView) -> HeaderRight<'static> {
    HeaderRight {
        icon: Some(Icon::Wifi),
        battery: shell::battery_step(&view.battery),
        glyph: view.glyph,
        ..HeaderRight::default()
    }
}

/// `text` in lines of `face` that each measure at most `width`, broken at the last space that
/// fits or, in a word wider than the line, after the last character that fits; the network name
/// is shown whole where the lines hold it. The last allowed line ends in an
/// ellipsis when text is left over.
fn name_lines(face: Face, text: &str, width: i32, max_lines: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() && lines.len() < max_lines {
        if lines.len() + 1 == max_lines || font::measure(face, rest) <= width {
            lines.push(font::fit(face, rest, width).into_owned());
            break;
        }
        let ends: Vec<usize> = rest
            .char_indices()
            .map(|(i, c)| i + c.len_utf8())
            .take_while(|&end| font::measure(face, &rest[..end]) <= width)
            .collect();
        let Some(&hard) = ends.last() else {
            lines.push(font::fit(face, rest, width).into_owned());
            break;
        };
        let cut = if rest[hard..].starts_with(' ') {
            hard
        } else {
            rest[..hard].rfind(' ').filter(|&at| at > 0).unwrap_or(hard)
        };
        lines.push(rest[..cut].trim_end().to_string());
        rest = rest[cut..].trim_start();
    }
    lines
}

pub fn ready(view: &WebReadyView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let labels = nav::labels(&Screen::WebReady, &LabelState::default());
    let right = HeaderRight {
        icon: Some(Icon::Wifi),
        battery: shell::battery_step(&view.battery),
        glyph: view.glyph,
        ..HeaderRight::default()
    };
    scene.extend(shell::frame(&labels, view.rail, &right, strings));
    let content = shell::content_box(view.rail);
    let inner = shell::content_inner(view.rail);
    let centred = |y: i32, face: Face, text: &str| {
        Item::line(inner.x, y, inner.w, Align::Center, face, text, false)
    };
    let caption = if view.first_run {
        strings.first_run_caption
    } else {
        strings.ready_caption
    };
    scene.push(centred(TOP_Y, Face::Label, caption));
    let top = TOP_Y + Face::Label.metrics().line_height;
    let area = Rect {
        x: content.x,
        y: top,
        w: content.w,
        h: READY_NAME_Y - top,
    };
    scene.extend(code_in(&page_code_text(view.addr), area, MIN_MODULE_PX));
    let name = [view.name.as_str(), strings.local_suffix].concat();
    scene.push(centred(READY_NAME_Y, Face::Title, &name));
    scene.push(centred(READY_NUMBER_Y, Face::Title, &view.addr.to_string()));
    scene
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qr::encode;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid, bounds};
    use nota_core::nav::Rail;
    use nota_core::settings::Ssid;
    use nota_core::BatteryReading;
    use std::net::Ipv4Addr;

    fn battery() -> BatteryReading {
        BatteryReading::new(3900, 82).expect("reading")
    }

    fn ready_view(name: &str, addr: Ipv4Addr, rail: Rail) -> WebReadyView {
        WebReadyView {
            name: name.to_string(),
            addr,
            first_run: false,
            battery: battery(),
            rail,
            glyph: Default::default(),
        }
    }

    fn joining_view(ssid: Option<&str>, rail: Rail) -> JoiningView {
        JoiningView {
            ssid: ssid.map(|s| Ssid::parse(s).expect("valid name")),
            battery: battery(),
            rail,
            glyph: Default::default(),
        }
    }

    fn check_ready(view: &WebReadyView) -> Scene {
        let scene = ready(view, &EN);
        assert_valid(&scene);
        let right = HeaderRight {
            icon: Some(Icon::Wifi),
            battery: shell::battery_step(&view.battery),
            ..HeaderRight::default()
        };
        let labels = nav::labels(&Screen::WebReady, &LabelState::default());
        let chrome = shell::frame(&labels, view.rail, &right, &EN);
        assert_shell_rule(&scene, &chrome, view.rail);
        assert!(chrome.iter().all(|item| scene.items.contains(item)));
        scene
    }

    fn check_joining(view: &JoiningView) -> Scene {
        let scene = joining(view, &EN);
        assert_valid(&scene);
        let labels = nav::labels(&Screen::Joining, &LabelState::default());
        let chrome = shell::frame(&labels, view.rail, &header(view), &EN);
        assert_shell_rule(&scene, &chrome, view.rail);
        assert!(chrome.iter().all(|item| scene.items.contains(item)));
        scene
    }

    /// The content texts as (y, face, text), top to bottom.
    fn lines(scene: &Scene) -> Vec<(i32, Face, String)> {
        scene
            .texts()
            .filter_map(|item| match item {
                Item::Text {
                    x, y, face, text, ..
                } if *y >= shell::HEADER_H && *x >= shell::content_inner(Rail::Slim).x => {
                    Some((*y, *face, text.clone()))
                }
                _ => None,
            })
            .collect()
    }

    fn line(y: i32, face: Face, text: &str) -> (i32, Face, String) {
        (y, face, text.to_string())
    }

    fn assert_no_overlap(scene: &Scene) {
        let mut spans: Vec<_> = scene
            .items
            .iter()
            .filter(|item| {
                matches!(item, Item::Text { x, y, .. } | Item::Modules { x, y, .. } | Item::Rect { x, y, .. }
                    if *y >= shell::HEADER_H && *x >= shell::content_inner(Rail::Slim).x)
            })
            .map(|item| {
                let (_, y, _, h) = bounds(item);
                (y, y + h)
            })
            .collect();
        spans.sort_unstable();
        for pair in spans.windows(2) {
            assert!(pair[0].1 <= pair[1].0, "{pair:?}");
        }
    }

    #[test]
    fn the_ready_screen_says_to_set_up_on_the_page_until_the_first_setup_is_done() {
        for rail in [Rail::Expanded, Rail::Slim] {
            let addr = Ipv4Addr::new(192, 168, 1, 37);
            let view = WebReadyView {
                first_run: true,
                ..ready_view("nota", addr, rail)
            };
            let scene = check_ready(&view);
            assert_eq!(
                lines(&scene),
                [
                    line(TOP_Y, Face::Label, EN.first_run_caption),
                    line(READY_NAME_Y, Face::Title, "nota.local"),
                    line(READY_NUMBER_Y, Face::Title, "192.168.1.37"),
                ],
                "the caption alone changes, the address stays"
            );
            assert_eq!(EN.first_run_caption, "SET UP ON THE PAGE");
        }
    }

    #[test]
    fn the_ready_screen_shows_the_page_by_name_by_number_and_as_a_code(
    ) -> Result<(), crate::qr::QrError> {
        for rail in [Rail::Expanded, Rail::Slim] {
            let addr = Ipv4Addr::new(192, 168, 1, 37);
            let scene = check_ready(&ready_view("nota", addr, rail));
            assert_eq!(scene.tone, Tone::Light);
            assert_eq!(
                lines(&scene),
                [
                    line(TOP_Y, Face::Label, EN.ready_caption),
                    line(READY_NAME_Y, Face::Title, "nota.local"),
                    line(READY_NUMBER_Y, Face::Title, "192.168.1.37"),
                ]
            );
            let code = scene.items.iter().find_map(|item| match item {
                Item::Modules {
                    module_px, code, ..
                } => Some((*module_px, code.clone())),
                _ => None,
            });
            let (module_px, code) = code.expect("the page code");
            assert_eq!(code, encode("http://192.168.1.37/")?);
            assert_eq!(module_px, MIN_MODULE_PX, "{rail:?}");
            assert_no_overlap(&scene);
            assert!(scene.items.iter().any(|i| matches!(
                i,
                Item::Bitmap {
                    icon: Icon::Wifi,
                    ..
                }
            )));
        }
        Ok(())
    }

    #[test]
    fn the_fallback_name_and_the_longest_address_fit_whole() {
        for rail in [Rail::Expanded, Rail::Slim] {
            let view = ready_view("nota-3f2a", Ipv4Addr::new(192, 168, 100, 200), rail);
            let scene = check_ready(&view);
            assert_no_overlap(&scene);
            let shown = lines(&scene);
            assert_eq!(shown[1], line(READY_NAME_Y, Face::Title, "nota-3f2a.local"));
            assert_eq!(
                shown[2],
                line(READY_NUMBER_Y, Face::Title, "192.168.100.200")
            );
        }
    }

    #[test]
    fn joining_names_the_network_in_full_over_as_many_lines_as_it_needs() {
        for rail in [Rail::Expanded, Rail::Slim] {
            let scene = check_joining(&joining_view(Some("Home"), rail));
            assert_eq!(
                lines(&scene),
                [
                    line(TOP_Y, Face::Label, EN.joining_caption),
                    line(NAME_Y, Face::Title, "Home")
                ]
            );
            assert_no_overlap(&scene);
            assert!(scene.items.contains(&Item::Rect {
                x: shell::content_inner(rail).x,
                y: BAND_Y,
                w: shell::content_inner(rail).w,
                h: BAND_H,
                paint: Paint::Hatch,
                outline: false,
            }));
        }
        let long = check_joining(&joining_view(
            Some("Thirty-two bytes of network name"),
            Rail::Expanded,
        ));
        let names: Vec<String> = lines(&long)[1..].iter().map(|l| l.2.clone()).collect();
        assert_eq!(names.join(" "), "Thirty-two bytes of network name");
        assert!(names.len() >= 2);
        assert_no_overlap(&long);
        let foreign = check_joining(&joining_view(Some("Caf\u{e9} \u{1f600}"), Rail::Expanded));
        assert_eq!(
            lines(&foreign)[1].2,
            "Caf\u{e9} \u{1f600}",
            "drawn as `?` by the face"
        );
    }

    #[test]
    fn joining_without_a_name_says_a_saved_network_and_labels_only_cancel() {
        let scene = check_joining(&joining_view(None, Rail::Expanded));
        assert_eq!(lines(&scene)[1], line(NAME_Y, Face::Title, EN.joining_any));
        let labels = nav::labels(&Screen::Joining, &LabelState::default());
        assert_eq!(labels.a, [None, Some(nota_core::nav::Label::Cancel)]);
        assert!(!labels.has_b());
    }

    /// The 6-letter word is drawn whole beside the wifi icon, the battery and the
    /// transcription glyph of the real header, on both rails.
    #[test]
    fn the_cancel_label_is_drawn_whole_in_the_joining_header() {
        for rail in [Rail::Expanded, Rail::Slim] {
            let mut view = joining_view(Some("Home"), rail);
            view.glyph = nota_core::transcribe::session::Glyph {
                state: nota_core::transcribe::session::GlyphState::Waiting,
                count: 12,
            };
            let scene = check_joining(&view);
            let words: Vec<_> = scene
                .texts()
                .filter_map(|item| match item {
                    Item::Text { text, y, .. } if *y < shell::HEADER_H => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            assert!(words.contains(&"CANCEL"), "{rail:?}: {words:?}");
        }
    }

    #[test]
    fn names_break_at_a_space_or_inside_a_word_that_is_wider_than_the_line() {
        let w = font::measure(Face::Row, "abcd");
        assert_eq!(name_lines(Face::Row, "Home", w, 3), ["Home"]);
        assert_eq!(
            name_lines(Face::Row, "abcdefghij", w, 3),
            ["abcd", "efgh", "ij"]
        );
        assert_eq!(
            name_lines(Face::Row, "ab cdefgh", w, 3),
            ["ab", "cdef", "gh"]
        );
        assert_eq!(name_lines(Face::Row, "abc defg", w, 3), ["abc", "defg"]);
        assert_eq!(name_lines(Face::Row, "abcd efg", w, 3), ["abcd", "efg"]);
        assert_eq!(name_lines(Face::Row, "", w, 3), Vec::<String>::new());
        let cut = name_lines(Face::Row, "abcdefghijklmnop", w, 2);
        assert_eq!(cut.len(), 2);
        assert_eq!(cut[0], "abcd");
        assert!(cut[1].ends_with(font::ELLIPSIS) && font::measure(Face::Row, &cut[1]) <= w);
        for text in [
            "FRITZ!Box 7590 XY",
            "Thirty-two bytes of network name",
            "a b  c",
        ] {
            for line in name_lines(Face::Title, text, 139, 3) {
                assert!(font::measure(Face::Title, &line) <= 139, "{line}");
            }
        }
    }

    #[test]
    fn the_same_view_always_gives_the_same_scene() {
        let view = ready_view("nota", Ipv4Addr::new(192, 168, 1, 37), Rail::Expanded);
        assert_eq!(ready(&view, &EN), ready(&view, &EN));
        let view = joining_view(Some("Home"), Rail::Slim);
        assert_eq!(joining(&view, &EN), joining(&view, &EN));
    }
}

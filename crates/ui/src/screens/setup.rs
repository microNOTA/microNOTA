// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The setup and hotspot screens under the shell: three views cycled by B short, the view number
//! (`1/3`) as the header context and the hotspot icon right. Each view starts with LABEL lines
//! centred on the column (the hotspot screen's first line says the home network was not found;
//! on the join view it replaces the caption, the code needs the room); below them the join or
//! the page code centred at the largest module size the column holds (the join code is 4 px
//! while the rail is expanded and 5 px once it collapses, the page code 5 px), or the text view's
//! key / value rows. A code that does not fit even at `MIN_MODULE_PX` gives way to the text view.
//! A failed setup join is the `SetupJoinFailed` toast over the screen (`crate::view_with`).

use nota_core::format::fmt_ratio;
use nota_core::nav::{self, LabelState, Screen};
use nota_core::refresh::Tone;
use nota_core::view::{SetupPage, SetupView};
use nota_core::web::{join_code_text, page_code_text, HotspotReason};

use crate::font::{self, Face};
use crate::icons::Icon;
use crate::qr::MIN_MODULE_PX;
use crate::scene::{Align, Item, Scene};
use crate::shell::{self, HeaderRight, Rect};
use crate::strings::Strings;
use crate::SCREEN;

use super::code_in;

/// Top of the first LABEL line; the lines follow at the LABEL line height.
pub const TOP_Y: i32 = 24;
/// The text view: the gap under the lines, and one row of a LABEL key over its TITLE value with
/// a dotted rule as its last pixel row.
const ROWS_GAP: i32 = 2;
pub const ROW_H: i32 = 34;
const KEY_DY: i32 = 1;
const VALUE_DY: i32 = 12;

pub fn setup(view: &SetupView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let screen = Screen::Setup {
        kind: view.kind,
        page: view.page,
    };
    let labels = nav::labels(&screen, &LabelState::default());
    let number = fmt_ratio(view.page.number() as u32, SetupPage::ALL.len() as u32);
    let right = HeaderRight {
        context: &number,
        icon: Some(Icon::Hotspot),
        battery: shell::battery_step(&view.battery),
        todo: false,
        glyph: view.glyph,
        update: false,
    };
    scene.extend(shell::frame(&labels, view.rail, &right, strings));
    let fallback = (view.kind == HotspotReason::Fallback).then_some(strings.setup_fallback);
    let drawn = match view.page {
        SetupPage::Join => {
            let lines = [fallback.unwrap_or(strings.setup_join_caption)];
            let text = join_code_text(&view.ap);
            code_view(&mut scene, view, &lines, text.expose())
        }
        SetupPage::Page => {
            let caption = if view.first_run {
                strings.first_run_caption
            } else {
                strings.setup_page_caption
            };
            let lines: Vec<&str> = fallback.into_iter().chain([caption]).collect();
            code_view(&mut scene, view, &lines, &page_code_text(view.ap.addr))
        }
        SetupPage::Text => false,
    };
    if !drawn {
        text_view(&mut scene, view, fallback, strings);
    }
    scene
}

/// The LABEL lines centred on the column from [`TOP_Y`]; returns the y below them.
fn lines(scene: &mut Scene, view: &SetupView, lines: &[&str]) -> i32 {
    let inner = shell::content_inner(view.rail);
    let pitch = Face::Label.metrics().line_height;
    let mut y = TOP_Y;
    for line in lines {
        scene.push(Item::line(
            inner.x,
            y,
            inner.w,
            Align::Center,
            Face::Label,
            line,
            false,
        ));
        y += pitch;
    }
    y
}

/// The lines and the code of `text` centred in the column below them; `false`, with nothing
/// drawn, when the code does not fit.
fn code_view(scene: &mut Scene, view: &SetupView, captions: &[&str], text: &str) -> bool {
    let content = shell::content_box(view.rail);
    let top = TOP_Y + Face::Label.metrics().line_height * captions.len() as i32;
    let area = Rect {
        x: content.x,
        y: top,
        w: content.w,
        h: SCREEN - top,
    };
    let Some(code) = code_in(text, area, MIN_MODULE_PX) else {
        return false;
    };
    lines(scene, view, captions);
    scene.push(code);
    true
}

/// Hotspot name, password and address, each a LABEL key over its value in TITLE (or ROW when
/// TITLE is too wide), large enough to type from.
fn text_view(scene: &mut Scene, view: &SetupView, fallback: Option<&str>, strings: &Strings) {
    let captions: Vec<&str> = fallback
        .into_iter()
        .chain([strings.setup_text_caption])
        .collect();
    let mut y = lines(scene, view, &captions) + ROWS_GAP;
    let content = shell::content_box(view.rail);
    let inner = shell::content_inner(view.rail);
    let addr = view.ap.addr.to_string();
    let rows = [
        (strings.setup_key_ssid, view.ap.ssid.as_str()),
        (strings.setup_key_pass, view.ap.pass.expose().as_str()),
        (strings.setup_key_addr, addr.as_str()),
    ];
    for (key, value) in rows {
        scene.push(Item::line(
            inner.x,
            y + KEY_DY,
            inner.w,
            Align::Center,
            Face::Label,
            key,
            false,
        ));
        let face = if font::measure(Face::Title, value) <= inner.w {
            Face::Title
        } else {
            Face::Row
        };
        scene.push(Item::line(
            inner.x,
            y + VALUE_DY,
            inner.w,
            Align::Center,
            face,
            value,
            false,
        ));
        scene.push(Item::Rule {
            x: content.x,
            y: y + ROW_H - 1,
            w: content.w,
            thickness: 1,
            dotted: true,
        });
        y += ROW_H;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qr::{encode, QrModules, JOIN_MODULE_PX, QUIET_MODULES};
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid, bounds};
    use nota_core::nav::Rail;
    use nota_core::settings::Secret;
    use nota_core::web::ApInfo;
    use nota_core::BatteryReading;
    use std::net::Ipv4Addr;

    const PASS: &str = "k7mq2xpa9d";

    fn ap(ssid: &str, addr: Ipv4Addr) -> ApInfo {
        ApInfo {
            ssid: ssid.to_string(),
            pass: Secret::new(PASS.to_string()),
            addr,
        }
    }

    fn view(kind: HotspotReason, page: SetupPage, rail: Rail) -> SetupView {
        SetupView {
            kind,
            page,
            ap: ap("NOTA-3F2A", Ipv4Addr::new(192, 168, 4, 1)),
            first_run: false,
            battery: BatteryReading::new(3900, 82).expect("reading"),
            rail,
            glyph: Default::default(),
        }
    }

    fn all_views() -> Vec<SetupView> {
        let mut views = Vec::new();
        for kind in [HotspotReason::Setup, HotspotReason::Fallback] {
            for rail in [Rail::Expanded, Rail::Slim] {
                views.extend(SetupPage::ALL.map(|page| view(kind, page, rail)));
            }
        }
        views
    }

    /// The scene, checked: valid, inside the shell, and its chrome as returned.
    fn check(view: &SetupView) -> Scene {
        let scene = setup(view, &EN);
        assert_valid(&scene);
        let screen = Screen::Setup {
            kind: view.kind,
            page: view.page,
        };
        let number = fmt_ratio(view.page.number() as u32, 3);
        let right = HeaderRight {
            context: &number,
            icon: Some(Icon::Hotspot),
            battery: shell::battery_step(&view.battery),
            todo: false,
            glyph: view.glyph,
            update: false,
        };
        let labels = nav::labels(&screen, &LabelState::default());
        let chrome = shell::frame(&labels, view.rail, &right, &EN);
        assert_shell_rule(&scene, &chrome, view.rail);
        assert!(chrome.iter().all(|item| scene.items.contains(item)));
        scene
    }

    /// The code item: (x, y, module_px, quiet, code).
    fn code(scene: &Scene) -> Option<(i32, i32, i32, i32, QrModules)> {
        let mut codes = scene.items.iter().filter_map(|item| match item {
            Item::Modules {
                x,
                y,
                module_px,
                quiet,
                code,
            } => Some((*x, *y, *module_px, *quiet, code.clone())),
            _ => None,
        });
        let first = codes.next();
        assert!(codes.next().is_none(), "at most one code");
        first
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

    #[test]
    fn every_view_is_light_with_its_number_and_the_hotspot_icon_in_the_header() {
        for view in all_views() {
            let scene = check(&view);
            assert_eq!(scene.tone, Tone::Light);
            let number = format!("{}/3", view.page.number());
            assert!(
                scene.texts().any(|i| matches!(
                    i,
                    Item::Text { y, text, .. } if *y < shell::HEADER_H && *text == number
                )),
                "{view:?}"
            );
            assert!(scene.items.iter().any(
                |i| matches!(i, Item::Bitmap { icon: Icon::Hotspot, y, .. } if *y < shell::HEADER_H)
            ));
        }
    }

    #[test]
    fn the_join_code_is_five_pixels_once_the_rail_collapses_and_four_while_it_is_expanded(
    ) -> Result<(), crate::qr::QrError> {
        for (rail, px) in [(Rail::Slim, JOIN_MODULE_PX), (Rail::Expanded, 4)] {
            let view = view(HotspotReason::Setup, SetupPage::Join, rail);
            let scene = check(&view);
            let (x, y, module_px, quiet, modules) = code(&scene).expect("a code");
            assert_eq!(modules, encode(join_code_text(&view.ap).expose())?);
            assert_eq!((module_px, quiet, modules.size()), (px, QUIET_MODULES, 29));
            let side = Item::modules_side(29, px, QUIET_MODULES);
            let content = shell::content_box(rail);
            assert_eq!(x, content.x + (content.w - side) / 2, "{rail:?}");
            assert!(y >= TOP_Y + 11 && y + side <= SCREEN, "{rail:?}");
            assert_eq!(
                lines(&scene),
                [(TOP_Y, Face::Label, EN.setup_join_caption.to_string())]
            );
        }
        let collapsed = check(&view(HotspotReason::Setup, SetupPage::Join, Rail::Slim));
        assert_eq!(
            code(&collapsed).map(|c| c.1),
            Some(35),
            "165 px fill 35..200"
        );
        Ok(())
    }

    #[test]
    fn the_page_screen_says_to_set_up_on_the_page_until_the_first_setup_is_done() {
        for kind in [HotspotReason::Setup, HotspotReason::Fallback] {
            let first = SetupView {
                first_run: true,
                ..view(kind, SetupPage::Page, Rail::Expanded)
            };
            let said = lines(&check(&first));
            let usual = lines(&check(&view(kind, SetupPage::Page, Rail::Expanded)));
            assert_eq!(
                said.last().map(|l| l.2.as_str()),
                Some(EN.first_run_caption)
            );
            assert_eq!(
                usual.last().map(|l| l.2.as_str()),
                Some(EN.setup_page_caption)
            );
            assert_eq!(said.len(), usual.len(), "{kind:?}: the same lines");
        }
    }

    #[test]
    fn the_page_code_holds_the_address_at_five_pixels_at_both_rail_widths(
    ) -> Result<(), crate::qr::QrError> {
        for addr in [
            Ipv4Addr::new(192, 168, 4, 1),
            Ipv4Addr::new(192, 168, 100, 200),
        ] {
            for kind in [HotspotReason::Setup, HotspotReason::Fallback] {
                for rail in [Rail::Expanded, Rail::Slim] {
                    let view = SetupView {
                        ap: ap("NOTA-3F2A", addr),
                        ..view(kind, SetupPage::Page, rail)
                    };
                    let scene = check(&view);
                    let (_, y, px, quiet, modules) = code(&scene).expect("a code");
                    assert_eq!(modules, encode(&format!("http://{addr}/"))?);
                    assert_eq!((px, quiet), (5, QUIET_MODULES), "{kind:?} {rail:?}");
                    let below = lines(&scene).last().map(|l| l.0 + 11).unwrap_or(0);
                    assert!(y >= below, "the code starts below the lines");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn the_text_view_shows_name_password_and_address_under_their_keys() {
        for rail in [Rail::Expanded, Rail::Slim] {
            let scene = check(&view(HotspotReason::Setup, SetupPage::Text, rail));
            assert!(code(&scene).is_none());
            let top = TOP_Y + 11 + ROWS_GAP;
            let expected = [
                (TOP_Y, Face::Label, EN.setup_text_caption),
                (top + KEY_DY, Face::Label, EN.setup_key_ssid),
                (top + VALUE_DY, Face::Title, "NOTA-3F2A"),
                (top + ROW_H + KEY_DY, Face::Label, EN.setup_key_pass),
                (top + ROW_H + VALUE_DY, Face::Title, PASS),
                (top + 2 * ROW_H + KEY_DY, Face::Label, EN.setup_key_addr),
                (top + 2 * ROW_H + VALUE_DY, Face::Title, "192.168.4.1"),
            ]
            .map(|(y, face, text)| (y, face, text.to_string()));
            assert_eq!(lines(&scene), expected, "{rail:?}");
            let rules = scene
                .items
                .iter()
                .filter(|i| matches!(i, Item::Rule { dotted: true, .. }))
                .count();
            assert_eq!(rules, 3);
        }
    }

    #[test]
    fn the_hotspot_screen_says_the_home_network_was_not_found_first_on_every_view() {
        for page in SetupPage::ALL {
            let fallback = lines(&check(&view(HotspotReason::Fallback, page, Rail::Expanded)));
            assert_eq!(
                fallback[0],
                (TOP_Y, Face::Label, EN.setup_fallback.to_string())
            );
            let normal = lines(&check(&view(HotspotReason::Setup, page, Rail::Expanded)));
            assert!(normal.iter().all(|l| l.2 != EN.setup_fallback));
        }
        let page = lines(&check(&view(
            HotspotReason::Fallback,
            SetupPage::Page,
            Rail::Slim,
        )));
        assert_eq!(
            page[1],
            (TOP_Y + 11, Face::Label, EN.setup_page_caption.to_string())
        );
        let join = check(&view(HotspotReason::Fallback, SetupPage::Join, Rail::Slim));
        assert_eq!(
            code(&join).map(|c| c.2),
            Some(5),
            "the join code keeps its size"
        );
        assert_eq!(lines(&join).len(), 1, "the line replaces the caption");
    }

    #[test]
    fn a_long_hotspot_name_fits_at_four_pixels_and_a_longer_one_gives_way_to_the_text() {
        let longest = "Thirty-two bytes of network name";
        for rail in [Rail::Expanded, Rail::Slim] {
            let view = SetupView {
                ap: ap(longest, Ipv4Addr::new(192, 168, 4, 1)),
                ..view(HotspotReason::Setup, SetupPage::Join, rail)
            };
            let scene = check(&view);
            assert_eq!(code(&scene).map(|c| c.2), Some(4), "version 4 at 4 px");
        }
        let name = "A hotspot name of far more than thirty-two bytes, no real device has one";
        let view = SetupView {
            ap: ap(name, Ipv4Addr::new(192, 168, 4, 1)),
            ..view(HotspotReason::Setup, SetupPage::Join, Rail::Expanded)
        };
        let scene = check(&view);
        assert!(code(&scene).is_none(), "the text instead");
        let shown = lines(&scene);
        assert_eq!(shown[0].2, EN.setup_text_caption);
        let value = shown
            .iter()
            .find(|l| l.2.starts_with("A hotspot"))
            .expect("the name");
        assert_eq!(value.1, Face::Row, "too wide for TITLE");
        assert!(value.2.ends_with(font::ELLIPSIS));
        assert!(shown.iter().any(|l| l.2 == PASS));
        let page = SetupView {
            page: SetupPage::Page,
            ..view
        };
        assert!(
            code(&setup(&page, &EN)).is_some(),
            "the page code does not hold the name"
        );
    }

    #[test]
    fn nothing_overlaps_the_code_and_every_line_is_centred_on_the_column() {
        for view in all_views() {
            let scene = check(&view);
            let inner = shell::content_inner(view.rail);
            let mut spans: Vec<(i32, i32)> = scene
                .items
                .iter()
                .filter(|item| {
                    matches!(item, Item::Text { x, y, .. } | Item::Modules { x, y, .. }
                        if *y >= shell::HEADER_H && *x >= shell::content_inner(Rail::Slim).x)
                })
                .map(|item| {
                    let (_, y, _, h) = bounds(item);
                    (y, y + h)
                })
                .collect();
            spans.sort_unstable();
            for pair in spans.windows(2) {
                assert!(pair[0].1 <= pair[1].0, "{view:?}: {pair:?}");
            }
            for item in scene.texts() {
                if let Item::Text { x, w, align, y, .. } = item {
                    if *y >= shell::HEADER_H && *x >= shell::content_inner(Rail::Slim).x {
                        assert_eq!((*x, *w, *align), (inner.x, inner.w, Align::Center));
                    }
                }
            }
        }
    }

    #[test]
    fn the_same_view_always_gives_the_same_scene() {
        for view in all_views() {
            assert_eq!(setup(&view, &EN), setup(&view, &EN));
        }
    }
}

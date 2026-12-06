// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The component sheets of the gallery: the component
//! vocabulary and the 10 px icons laid out in rows on a 200 × 200 frame, once in the normal theme
//! and once inverted. The dialog and the toast sheets show the overlays over a list-like body.
//! The sheets are not screens.

use nota_core::{Theme, Tone};
use nota_ui::components::{self, CheckState};
use nota_ui::font::Face;
use nota_ui::{Align, GestureGlyph, Icon, Item, Paint, Scene};

use crate::Fixture;

fn rect(x: i32, y: i32, w: i32, h: i32, paint: Paint) -> Item {
    Item::Rect {
        x,
        y,
        w,
        h,
        paint,
        outline: false,
    }
}

fn label(x: i32, y: i32, text: &str, invert: bool) -> Item {
    Item::line(x, y, 192, Align::Left, Face::Label, text, invert)
}

fn sheet_components() -> Scene {
    let mut scene = Scene::new(Tone::Light);
    scene.push(label(4, 2, "CHECK  PILL", false));
    for (i, state) in [CheckState::Open, CheckState::Done, CheckState::Pending]
        .into_iter()
        .enumerate()
    {
        scene.push(components::checkbox(4 + i as i32 * 14, 14, state));
    }
    scene.push(components::pill(60, 13, true, "2 TASKS"));
    scene.push(components::pill(
        60 + components::pill_width("2 TASKS") + 6,
        13,
        false,
        "1 EVENTS",
    ));
    scene.push(label(4, 26, "PROGRESS 3/10  COUNTDOWN 5 3 0", false));
    scene.extend(components::progress(4, 38, 3));
    scene.extend(components::countdown(4, 52, 5));
    scene.extend(components::countdown(76, 52, 3));
    scene.extend(components::countdown(4, 64, 0));
    scene.push(label(4, 76, "TOGGLE  STEPPER  BATTERY 0-5", false));
    scene.extend(components::toggle(4, 88, false));
    scene.extend(components::toggle(26, 88, true));
    scene.extend(components::stepper(52, 88, 3, 5));
    scene.extend(components::stepper(76, 88, 5, 5));
    scene.extend(components::stepper(100, 88, 0, 5));
    for step in 0..=components::BATTERY_STEPS {
        scene.extend(components::battery(4 + i32::from(step) * 17, 100, step));
    }
    scene.push(label(4, 110, "GLYPHS IN SLOTS, ICONS", false));
    // The header is drawn in ink on paper and inverted as a region, so the battery
    // and the `TODO` chip need no inverted variants.
    let glyphs = [
        (GestureGlyph::Pointer, ""),
        (GestureGlyph::Short, "MARK"),
        (GestureGlyph::Long, "STOP"),
    ];
    let mut x = 4;
    for (kind, word) in glyphs {
        scene.push(components::gesture_glyph(x, 127, kind, false));
        x += components::GLYPH_SLOT + 2;
        if !word.is_empty() {
            scene.push(label(x, 125, word, false));
            x += nota_ui::font::measure(Face::Label, word) + 5;
        }
    }
    scene.extend(components::todo_chip(
        194 - 2 - 13 - 4 - 10 - 4 - components::todo_chip_width("TODO"),
        124,
        "TODO",
    ));
    scene.push(Item::icon(194 - 13 - 4 - 10, 126, Icon::Wifi, false));
    scene.extend(components::battery(194 - 13, 127, 4));
    scene.push(Item::Invert {
        x: 0,
        y: 122,
        w: 200,
        h: 18,
    });
    for (i, icon) in Icon::GRID_10.into_iter().enumerate() {
        scene.push(Item::icon(4 + i as i32 * 14, 144, icon, false));
    }
    for (i, icon) in Icon::GRID_10.into_iter().enumerate() {
        scene.push(rect(4 + i as i32 * 14, 158, 10, 10, Paint::Ink));
        scene.push(Item::icon(4 + i as i32 * 14, 158, icon, true));
    }
    for (i, icon) in Icon::TASK_MARKS_7.into_iter().enumerate() {
        scene.push(Item::icon(176 + i as i32 * 8, 160, icon, false));
    }
    scene.push(label(4, 170, "TODO CHIP, TEXT ON HATCH, NOW-LINE", false));
    scene.extend(components::todo_chip(4, 182, "TODO"));
    scene.push(rect(48, 180, 80, 18, Paint::Hatch));
    scene.extend(components::paper_chip(52, 184, Face::Row, "Review"));
    scene.extend(components::now_line(134, 189, 62));
    scene
}

fn body_rows() -> Vec<Item> {
    let mut items = vec![
        rect(0, 0, 200, 18, Paint::Ink),
        components::gesture_glyph(4, 5, GestureGlyph::Pointer, true),
        label(14, 4, "OPEN", true),
        Item::VRule {
            x: 48,
            y: 18,
            h: 182,
            thickness: 1,
            dotted: false,
        },
        rect(0, 40, 4, 22, Paint::Ink),
    ];
    let titles = [
        "Memo 048",
        "Standup notes",
        "Call with Ana",
        "Groceries",
        "Weekly review",
    ];
    for (i, title) in titles.into_iter().enumerate() {
        let y = 22 + i as i32 * 30;
        items.push(label(55, y + 2, "048  THU 22 OCT 14:32", false));
        items.push(Item::line(
            55,
            y + 13,
            139,
            Align::Left,
            Face::Row,
            title,
            false,
        ));
        items.push(Item::Rule {
            x: 49,
            y: y + 29,
            w: 151,
            thickness: 1,
            dotted: true,
        });
    }
    items.push(Item::Invert {
        x: 49,
        y: 52,
        w: 151,
        h: 29,
    });
    items
}

fn sheet_band_and_scroll() -> Scene {
    let mut scene = Scene::new(Tone::Light);
    scene.extend(body_rows());
    scene.extend(components::scroll_indicator(1, 5, 12));
    scene.push(rect(49, 140, 151, 60, Paint::Paper));
    let bars: Vec<u8> = [
        2, 5, 9, 14, 22, 31, 40, 36, 27, 18, 12, 8, 20, 33, 25, 10, 4,
    ]
    .to_vec();
    scene.extend(components::level_band(58, 186, &bars));
    scene
}

fn sheet_dialog() -> Scene {
    let mut scene = Scene::new(Tone::Light);
    scene.extend(body_rows());
    scene.extend(components::dialog_box((49, 18, 151, 182)));
    let (x, y, w, _) = components::dialog_inner();
    scene.push(Item::line(
        x,
        y,
        w,
        Align::Left,
        Face::Label,
        "DELETE",
        false,
    ));
    scene.push(Item::line(
        x,
        y + 14,
        w,
        Align::Left,
        Face::Title,
        "Delete memo?",
        false,
    ));
    scene.push(components::gesture_glyph(
        x,
        y + 62,
        GestureGlyph::Short,
        false,
    ));
    scene.push(components::pill(x + 12, y + 60, true, "YES"));
    scene.push(components::gesture_glyph(
        x + 60,
        y + 62,
        GestureGlyph::Long,
        false,
    ));
    scene.push(components::pill(x + 72, y + 60, false, "NO"));
    scene
}

fn sheet_toast() -> Scene {
    let mut scene = Scene::new(Tone::Light);
    scene.extend(body_rows());
    let (x, y, w, _) = components::toast_inner();
    let content = vec![
        Item::line(
            x + 4,
            y + 4,
            w - 8,
            Align::Left,
            Face::Label,
            "MEMO 048 DONE",
            false,
        ),
        Item::line(
            x + 4,
            y + 18,
            w - 8,
            Align::Left,
            Face::Title,
            "2 tasks, 1 event",
            false,
        ),
        label(x + 4, y + 37, "LONG  SHOW", false),
    ];
    let mut content = content;
    content.extend(components::countdown(
        x + w - 4 - components::COUNTDOWN_W,
        y + 37,
        3,
    ));
    scene.extend(components::toast_panel(content));
    scene
}

pub fn fixtures() -> Vec<Fixture> {
    let sheets = [
        ("comp_components", sheet_components(), Theme::NORMAL),
        (
            "comp_components_inverted",
            sheet_components(),
            Theme::INVERTED,
        ),
        ("comp_band_scroll", sheet_band_and_scroll(), Theme::NORMAL),
        ("comp_dialog", sheet_dialog(), Theme::NORMAL),
        ("comp_dialog_inverted", sheet_dialog(), Theme::INVERTED),
        ("comp_toast", sheet_toast(), Theme::NORMAL),
        ("comp_toast_inverted", sheet_toast(), Theme::INVERTED),
    ];
    sheets
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(name, scene, theme))
        .collect()
}

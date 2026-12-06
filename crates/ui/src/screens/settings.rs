// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Settings: under the shell, 22 px rows from `ROWS_TOP` with the key in LABEL at the left and the value at
//! the right (a text, a toggle, a stepper, or the sign of a sub-menu), seven to a page; a dotted
//! rule under every row but the cursor row, which is inverted. The `WIFI` value is hatched while
//! web mode is off; a `ZONE` row with no zone says plain `NOT SET`. The status line holds
//! `FW <version>` left and the position `n/N` right; the header context names the level
//! (`SETTINGS`, `DISPLAY`). A sub-menu row ends in the drawn `›`. The levels share one look.

use nota_core::format::{fmt_count, fmt_counted, fmt_ratio};
use nota_core::nav::{self, LabelState, RailMode, Screen};
use nota_core::refresh::Tone;
use nota_core::settings::DrawMode;
use nota_core::view::{
    SettingKey, SettingRow, SettingValue, SettingsLevel, SettingsView, WebUi, WifiState,
};
use nota_core::VolumeLevel;

use crate::components::{self, CHIP_PAD, STEPPER_CELL_H, TODO_CHIP_H, TOGGLE_H, TOGGLE_W};
use crate::font::{self, Face};
use crate::scene::{Align, Item, Paint, Scene};
use crate::shell::{self, HeaderRight, Rect, ROWS_TOP, STATUS_Y};
use crate::strings::{build_mark, fmt_event_len, fmt_with_unit, Strings};

use super::page;

/// Height of a settings row; the rule is its last pixel row.
pub const ROW_H: i32 = 22;
const RULE_DY: i32 = ROW_H - 1;
/// Rows on a page: as many as fit above the status line (seven, so the real rows are one page
/// and the placeholders the next).
pub const PER_PAGE: usize = ((STATUS_Y - ROWS_TOP) / ROW_H) as usize;
/// Least space between the key and its value.
const VALUE_GAP: i32 = 8;
/// The sub-menu sign's size.
const SIGN_W: i32 = 4;
const SIGN_H: i32 = 7;
/// Ink around the offered version's capitals.
const INK_CHIP_PAD: i32 = 2;

/// What the labels depend on: the row under the cursor (`WIFI` has no action, `TUTORIAL` and a
/// sub-menu open).
fn label_state(view: &SettingsView) -> LabelState {
    LabelState {
        settings_row: view.settings_row(),
        ..LabelState::default()
    }
}

pub fn settings(view: &SettingsView, strings: &Strings) -> Scene {
    settings_marked(view, strings, build_mark())
}

/// Settings with the field-test build's `mark` in the header of the top level only; an empty `mark` draws none.
pub fn settings_marked(view: &SettingsView, strings: &Strings, mark: &str) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let state = label_state(view);
    let labels = nav::labels(&Screen::Settings(view.level), &state);
    let title = strings.fmt_settings_title(view.level);
    let right = HeaderRight {
        context: &title,
        battery: shell::battery_step(&view.battery),
        glyph: view.glyph,
        ..HeaderRight::default()
    };
    let mark = if view.level == SettingsLevel::Top {
        mark
    } else {
        Default::default()
    };
    scene.extend(shell::frame_marked(
        &labels, view.rail, &right, strings, mark,
    ));
    let content = shell::content_box(view.rail);
    let inner = shell::content_inner(view.rail);
    let shown = page(view.cursor, view.rows.len(), PER_PAGE);
    let mut cursor_band = None;
    for (slot, index) in shown.clone().enumerate() {
        let y = ROWS_TOP + ROW_H * slot as i32;
        row(&mut scene, &view.rows[index], inner, y, strings);
        if index == view.cursor {
            cursor_band = Some(Item::Invert {
                x: content.x,
                y,
                w: content.w,
                h: RULE_DY,
            });
        } else {
            scene.push(Item::Rule {
                x: content.x,
                y: y + RULE_DY,
                w: content.w,
                thickness: 1,
                dotted: true,
            });
        }
    }
    footer(&mut scene, view, inner, strings);
    scene.extend(components::scroll_indicator(
        shown.start,
        shown.len(),
        view.rows.len(),
    ));
    scene.extend(cursor_band);
    scene
}

/// `FW 0.1.0` left and `3/10` right on the status line; the row `DRAW MODE` says
/// `EXPERIMENTAL` in place of the version (its help text).
fn footer(scene: &mut Scene, view: &SettingsView, inner: Rect, strings: &Strings) {
    let position = fmt_ratio(view.cursor as u32 + 1, view.rows.len() as u32);
    let position_w = font::measure(Face::Label, &position);
    scene.push(Item::line(
        inner.right() - position_w,
        STATUS_Y,
        position_w,
        Align::Right,
        Face::Label,
        &position,
        false,
    ));
    let left = match view.rows.get(view.cursor).map(|row| row.key) {
        Some(SettingKey::DrawMode) => strings.help_experimental.to_string(),
        _ => strings.fmt_firmware(view.fw),
    };
    scene.push(Item::line(
        inner.x,
        STATUS_Y,
        inner.w - position_w - VALUE_GAP,
        Align::Left,
        Face::Label,
        &left,
        false,
    ));
}

/// The LABEL line top of a row at `y`: its capitals centred above the rule.
fn label_y(y: i32) -> i32 {
    shell::label_y_centred(y, RULE_DY)
}

/// The top of a control `h` pixels tall centred in a row at `y`.
fn control_y(y: i32, h: i32) -> i32 {
    y + (RULE_DY - h) / 2
}

/// What the value side draws.
enum Shown {
    Text(String),
    /// A text on a hatched chip: the `WIFI` value while web mode is off.
    Hatched(String),
    Toggle(bool),
    Stepper {
        value: u8,
        cells: u8,
    },
    /// An action row (those of `RESET ›`): the key only.
    Nothing,
    /// A sub-menu row: the drawn `›` at the right edge.
    Menu,
    /// `UPDATE ›`: a version left of the `›`, the offered one on an ink chip.
    Version {
        text: String,
        offered: bool,
    },
}

fn shown(value: &SettingValue, strings: &Strings) -> Shown {
    match value {
        SettingValue::Wifi(WifiState::Joined(ssid)) => Shown::Text(ssid.as_str().to_string()),
        SettingValue::Wifi(WifiState::Joining) => Shown::Text(strings.value_joining.to_string()),
        SettingValue::Wifi(WifiState::Hotspot) => Shown::Text(strings.value_hotspot.to_string()),
        SettingValue::Wifi(WifiState::Off { saved: 0 }) => {
            Shown::Hatched(strings.value_not_set_up.to_string())
        }
        SettingValue::Wifi(WifiState::Off { saved }) => {
            Shown::Hatched(fmt_counted(*saved as u32, strings.value_saved))
        }
        SettingValue::Zone(Some(zone)) => Shown::Text(zone.as_str().to_string()),
        SettingValue::Zone(None) => Shown::Text(strings.value_zone_none.to_string()),
        SettingValue::Web(WebUi::Off) => Shown::Text(strings.value_off.to_string()),
        SettingValue::Web(WebUi::Starting) => Shown::Text(strings.value_on.to_string()),
        SettingValue::Web(WebUi::On(addr)) => Shown::Text(strings.fmt_web_on(*addr)),
        SettingValue::Volume(level) => Shown::Stepper {
            value: level.index() + 1,
            cells: VolumeLevel::COUNT,
        },
        SettingValue::Millis(ms) => Shown::Text(fmt_with_unit(ms.get(), strings.unit_ms)),
        SettingValue::Seconds(ms) => Shown::Text(fmt_with_unit(ms.get() / 1000, strings.unit_s)),
        SettingValue::Toggle(on) => Shown::Toggle(*on),
        SettingValue::EventLen(length) => Shown::Text(fmt_event_len(strings, *length)),
        SettingValue::Morning(clock) => Shown::Text(clock.to_string()),
        SettingValue::Count(n) => Shown::Text(fmt_count(u32::from(*n))),
        SettingValue::Draw(DrawMode::Normal) => Shown::Text(strings.value_normal.to_string()),
        SettingValue::Draw(DrawMode::Fast) => Shown::Text(strings.value_fast.to_string()),
        SettingValue::Draw(DrawMode::SuperFast) => {
            Shown::Text(strings.value_super_fast.to_string())
        }
        SettingValue::RailMode(RailMode::Auto) => Shown::Text(strings.value_auto.to_string()),
        SettingValue::RailMode(RailMode::Slim) => Shown::Text(strings.value_slim.to_string()),
        SettingValue::Shortcut(shortcut) => Shown::Text(
            shortcut
                .label()
                .map_or(strings.value_off, |label| strings.label(label))
                .to_string(),
        ),
        SettingValue::Tutorial { seen: true } => Shown::Text(strings.value_seen.to_string()),
        SettingValue::Tutorial { seen: false } => Shown::Text(strings.value_new.to_string()),
        SettingValue::Key(state) => Shown::Text(strings.fmt_key_state(*state).to_string()),
        SettingValue::Action => Shown::Nothing,
        SettingValue::Menu => Shown::Menu,
        SettingValue::Update { running, offered } => Shown::Version {
            text: offered.as_ref().unwrap_or(running).to_string(),
            offered: offered.is_some(),
        },
    }
}

fn row(scene: &mut Scene, row: &SettingRow, inner: Rect, y: i32, strings: &Strings) {
    let key = strings.setting(row.key);
    let key_w = font::measure(Face::Label, key);
    text(scene, inner.x, label_y(y), key_w, Align::Left, key);
    let room = inner.w - key_w - VALUE_GAP;
    match shown(&row.value, strings) {
        Shown::Nothing => {}
        Shown::Menu => scene.extend(sub_menu_sign(inner.right(), label_y(y))),
        Shown::Version { text, offered } => {
            scene.extend(sub_menu_sign(inner.right(), label_y(y)));
            let right = inner.right() - SIGN_W - VALUE_GAP;
            let w = font::measure(Face::Label, &text).min(room - SIGN_W - VALUE_GAP);
            if offered {
                scene.extend(ink_chip(right - w, label_y(y), w, &text));
            } else {
                self::text(scene, right - w, label_y(y), w, Align::Right, &text);
            }
        }
        Shown::Text(value) => {
            let w = font::measure(Face::Label, &value).min(room);
            text(
                scene,
                inner.right() - w,
                label_y(y),
                w,
                Align::Right,
                &value,
            );
        }
        Shown::Hatched(value) => {
            let w = components::todo_chip_width(&value);
            let (top, _) = components::cap_box(Face::Label);
            let paper_y = label_y(y) + top - CHIP_PAD;
            let chip_y = paper_y - (TODO_CHIP_H - components::chip_height(Face::Label)) / 2;
            scene.extend(components::todo_chip(inner.right() - w, chip_y, &value));
        }
        Shown::Toggle(on) => {
            let (x, cy) = (inner.right() - TOGGLE_W, control_y(y, TOGGLE_H));
            scene.extend(components::toggle(x, cy, on));
        }
        Shown::Stepper { value, cells } => {
            let w = components::stepper_width(cells);
            let (x, cy) = (inner.right() - w, control_y(y, STEPPER_CELL_H));
            scene.extend(components::stepper(x, cy, value, cells));
        }
    }
}

/// The sub-menu sign `›`: `SIGN_W` × `SIGN_H`, 1 px strokes, a pixel above and below the
/// LABEL capitals of the line at `line_y`, its right edge at `right`. The font has no `›`.
fn sub_menu_sign(right: i32, line_y: i32) -> impl Iterator<Item = Item> {
    let (top, cap) = components::cap_box(Face::Label);
    let sign_top = line_y + top + (cap - SIGN_H) / 2;
    (0..SIGN_H).map(move |dy| {
        let dx = SIGN_H / 2 - (SIGN_H / 2 - dy).abs();
        Item::Rect {
            x: right - SIGN_W + dx,
            y: sign_top + dy,
            w: 1,
            h: 1,
            paint: Paint::Ink,
            outline: false,
        }
    })
}

/// `text` in LABEL inside `INK_CHIP_PAD` px of ink around its capitals (the offered version): the
/// box inverts its ground: paper text on ink, and on the cursor's inverted band an ink text on a paper box.
fn ink_chip(x: i32, line_y: i32, w: i32, text: &str) -> Vec<Item> {
    let (top, cap) = components::cap_box(Face::Label);
    vec![
        Item::line(x, line_y, w, Align::Left, Face::Label, text, false),
        Item::Invert {
            x: x - INK_CHIP_PAD,
            y: line_y + top - INK_CHIP_PAD,
            w: w + 2 * INK_CHIP_PAD,
            h: cap + 2 * INK_CHIP_PAD,
        },
    ]
}

/// A LABEL text.
fn text(scene: &mut Scene, x: i32, line_y: i32, w: i32, align: Align, text: &str) {
    scene.push(Item::line(x, line_y, w, align, Face::Label, text, false));
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use nota_core::nav::{Label, Rail};
    use nota_core::settings::{Ssid, UiSettings};
    use nota_core::view::{SettingKey, SettingState, SettingsLevel, FIRMWARE_VERSION};
    use nota_core::{BatteryReading, Millis};

    use super::*;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid, bounds};

    /// The top level's rows; `advanced` shows `ADVANCED ›`.
    fn rows(wifi: WifiState, web: WebUi, advanced: bool) -> Vec<SettingRow> {
        let mut state = SettingState::new(wifi, web);
        state.ui.advanced = advanced;
        state.rows(SettingsLevel::Top)
    }

    fn view(rows: Vec<SettingRow>, cursor: usize, rail: Rail) -> SettingsView {
        at(SettingsLevel::Top, rows, cursor, rail)
    }

    fn at(level: SettingsLevel, rows: Vec<SettingRow>, cursor: usize, rail: Rail) -> SettingsView {
        SettingsView {
            level,
            rows,
            cursor,
            fw: FIRMWARE_VERSION,
            battery: BatteryReading::new(3900, 82).expect("reading"),
            rail,
            glyph: Default::default(),
        }
    }

    fn usual(cursor: usize) -> SettingsView {
        view(
            rows(WifiState::Off { saved: 2 }, WebUi::Off, true),
            cursor,
            Rail::Expanded,
        )
    }

    fn check(view: &SettingsView) -> Scene {
        let scene = settings(view, &EN);
        assert_valid(&scene);
        let state = label_state(view);
        let title = EN.fmt_settings_title(view.level);
        let right = HeaderRight {
            context: &title,
            battery: shell::battery_step(&view.battery),
            ..HeaderRight::default()
        };
        let chrome = shell::frame_marked(
            &nav::labels(&Screen::Settings(view.level), &state),
            view.rail,
            &right,
            &EN,
            if view.level == SettingsLevel::Top {
                build_mark()
            } else {
                Default::default()
            },
        );
        assert_shell_rule(&scene, &chrome, view.rail);
        scene
    }

    /// The texts of the rows (not the header, not the footer) as (x, y, text, right edge).
    fn row_texts(scene: &Scene) -> Vec<(i32, i32, String, i32)> {
        scene
            .texts()
            .filter_map(|item| match item {
                Item::Text { x, y, w, text, .. }
                    if *y > shell::HEADER_H
                        && *y < STATUS_Y
                        && *x >= shell::content_inner(Rail::Slim).x =>
                {
                    Some((*x, *y, text.clone(), x + w))
                }
                _ => None,
            })
            .collect()
    }

    fn slot_of(y: i32) -> i32 {
        (y - ROWS_TOP) / ROW_H
    }

    #[test]
    fn the_transcription_rows_show_the_toggle_and_the_key_state_in_words() {
        use nota_core::settings::KeyState;
        let mut state = SettingState::new(WifiState::Off { saved: 2 }, WebUi::Off);
        state.transcribe = true;
        state.key = KeyState::Rejected;
        let scene = check(&view(state.rows(SettingsLevel::Top), 5, Rail::Expanded));
        let texts: Vec<String> = row_texts(&scene).into_iter().map(|t| t.2).collect();
        assert!(texts.contains(&"TRANSCRIBE".to_string()), "{texts:?}");
        let advanced = at(
            SettingsLevel::Advanced,
            state.rows(SettingsLevel::Advanced),
            0,
            Rail::Expanded,
        );
        let texts: Vec<String> = row_texts(&check(&advanced))
            .into_iter()
            .map(|t| t.2)
            .collect();
        // the `fieldlog` build adds `MARK` below
        assert_eq!(texts[..4], ["API KEY", "REJECTED", "DRAW MODE", "NORMAL"]);
    }

    /// The field-test build's mark stands in the header of the top level only,
    /// before the title, which stays whole.
    #[test]
    fn the_field_mark_is_in_the_top_header_only_and_the_title_stays() {
        let state = SettingState::new(WifiState::Hotspot, WebUi::Off);
        let header = |scene: &Scene| -> Vec<String> {
            scene
                .texts()
                .filter_map(|i| match i {
                    Item::Text { y, text, .. } if *y < shell::HEADER_H => Some(text.clone()),
                    _ => None,
                })
                .collect()
        };
        for level in [SettingsLevel::Top, SettingsLevel::Display] {
            let shown = at(level, state.rows(level), 0, Rail::Expanded);
            let plain = settings_marked(&shown, &EN, "");
            for mark in ["FIELD", "FIELD+"] {
                let marked = settings_marked(&shown, &EN, mark);
                if level == SettingsLevel::Top {
                    let words = header(&marked);
                    assert!(words.contains(&mark.to_string()), "{words:?}");
                    assert!(words.contains(&"SETTINGS".to_string()), "{words:?}");
                    assert_ne!(marked, plain);
                } else {
                    assert_eq!(marked, plain, "a deeper level has no mark");
                }
            }
        }
    }

    /// `UPDATE ›` after `WEB UI` shows the running version, or the offered one on an ink chip, left of the
    /// sign; `ABOUT ›` is the last row. Without their facts neither row is drawn.
    #[test]
    fn the_update_row_shows_a_version_and_an_offer_on_an_ink_chip() {
        use nota_core::params::UpdateChannel;
        use nota_core::update::shown::{Offer, Source, UpdateShown};
        use nota_core::update::version::Version;
        let plain = SettingState::new(WifiState::Hotspot, WebUi::Off);
        assert!(!plain
            .rows(SettingsLevel::Top)
            .iter()
            .any(|r| matches!(r.key, SettingKey::Update | SettingKey::About)));
        let mut state = plain.clone();
        state.about = true;
        state.update = Some(UpdateShown {
            running: Version::new(0, 1, 0),
            channel: UpdateChannel::Stable,
            look: None,
            result: None,
            offer: None,
        });
        let rows = state.rows(SettingsLevel::Top);
        assert_eq!(rows[3].key, SettingKey::Update, "after WEB UI");
        assert_eq!(rows.last().map(|r| r.key), Some(SettingKey::About));
        let inverts = |scene: &Scene| {
            scene
                .items
                .iter()
                .filter(|i| matches!(i, Item::Invert { y, .. } if *y > ROWS_TOP + 3 * ROW_H && *y < ROWS_TOP + 4 * ROW_H))
                .count()
        };
        let running = check(&view(rows.clone(), 0, Rail::Expanded));
        let texts = row_texts(&running);
        let version = texts.iter().find(|t| t.2 == "0.1.0").expect("the version");
        assert!(
            version.3 < shell::content_inner(Rail::Expanded).right() - SIGN_W,
            "left of the sign"
        );
        assert_eq!(inverts(&running), 0);
        state.update = state.update.map(|u| UpdateShown {
            offer: Some(Offer {
                version: Version::new(0, 2, 0),
                source: Source::CardFile,
            }),
            ..u
        });
        for rail in [Rail::Expanded, Rail::Slim] {
            for cursor in [0, 3] {
                let offered = check(&view(state.rows(SettingsLevel::Top), cursor, rail));
                let texts = row_texts(&offered);
                assert!(texts.iter().any(|t| t.2 == "0.2.0"), "{texts:?}");
                assert!(!texts.iter().any(|t| t.2 == "0.1.0"));
                assert_eq!(inverts(&offered), 1, "the chip ({cursor})");
            }
        }
    }

    /// The header names the level; a sub-menu row shows its sign at the right.
    #[test]
    fn the_header_names_the_level_and_a_sub_menu_row_shows_its_sign() {
        let state = SettingState::new(WifiState::Hotspot, WebUi::Off);
        for level in [
            SettingsLevel::Top,
            SettingsLevel::Display,
            SettingsLevel::Reset,
        ] {
            for rail in [Rail::Expanded, Rail::Slim] {
                let scene = check(&at(level, state.rows(level), 0, rail));
                let header: Vec<String> = scene
                    .texts()
                    .filter_map(|i| match i {
                        Item::Text { y, text, .. } if *y < shell::HEADER_H => Some(text.clone()),
                        _ => None,
                    })
                    .collect();
                let title = EN.fmt_settings_title(level);
                assert!(
                    header
                        .iter()
                        .any(|t| *t == title || t.ends_with(font::ELLIPSIS)),
                    "{level:?} {rail:?}: {header:?}"
                );
            }
        }
        assert_eq!(EN.fmt_settings_title(SettingsLevel::Top), "SETTINGS");
        assert_eq!(EN.fmt_settings_title(SettingsLevel::Display), "DISPLAY");
        let top = state.rows(SettingsLevel::Top);
        let display = top
            .iter()
            .position(|r| r.key == SettingKey::Menu(SettingsLevel::Display))
            .expect("DISPLAY ›");
        let scene = check(&view(top, display, Rail::Expanded));
        let slot = (display % PER_PAGE) as i32;
        let (row_top, right) = (
            ROWS_TOP + ROW_H * slot,
            shell::content_inner(Rail::Expanded).right(),
        );
        let strokes: Vec<(i32, i32)> = scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Rect {
                    x,
                    y,
                    w: 1,
                    h: 1,
                    paint: Paint::Ink,
                    ..
                } if *y >= row_top && *y < row_top + ROW_H => Some((*x, *y)),
                _ => None,
            })
            .collect();
        assert_eq!(strokes.len(), SIGN_H as usize, "the sign is seven pixels");
        let xs: Vec<i32> = strokes.iter().map(|s| s.0 - (right - SIGN_W)).collect();
        assert_eq!(xs, [0, 1, 2, 3, 2, 1, 0], "a pointing `›`, 4 wide, 7 tall");
        let (top, cap) = components::cap_box(Face::Label);
        let first = label_y(row_top) + top + (cap - SIGN_H) / 2;
        assert_eq!(strokes[0].1, first);
        assert!(!row_texts(&scene)
            .iter()
            .any(|t| slot_of(t.1) == slot && t.0 != shell::content_inner(Rail::Expanded).x));
    }

    #[test]
    fn the_first_page_holds_the_seven_real_rows_keys_left_values_right() {
        let scene = check(&usual(1));
        let inner = shell::content_inner(Rail::Expanded);
        let texts = row_texts(&scene);
        let keys: Vec<&str> = texts
            .iter()
            .filter(|t| t.0 == inner.x)
            .map(|t| t.2.as_str())
            .collect();
        assert_eq!(
            keys,
            [
                "WIFI",
                "ZONE",
                "WEB UI",
                "VOLUME",
                "SLEEP",
                "TRANSCRIBE",
                "SENDING"
            ]
        );
        let values: Vec<(i32, &str)> = texts
            .iter()
            .filter(|t| t.0 != inner.x)
            .map(|t| (slot_of(t.1), t.2.as_str()))
            .collect();
        assert_eq!(
            values,
            [(0, "2 SAVED"), (1, "NOT SET"), (2, "OFF"), (4, "20 S"),]
        );
        // the hatched chips of WIFI and ZONE keep a margin right of the edge
        for t in texts.iter().filter(|t| t.0 != inner.x && slot_of(t.1) > 1) {
            assert_eq!(t.3, inner.right(), "{} ends on the column's edge", t.2);
        }
        for t in &texts {
            let (top, cap) = components::cap_box(Face::Label);
            let row_y = ROWS_TOP + ROW_H * slot_of(t.1);
            assert_eq!(t.1 + top - row_y, (RULE_DY - cap) / 2, "{} is centred", t.2);
        }
    }

    #[test]
    fn the_rows_turn_pages_of_seven_with_the_scroll_indicator_and_the_position() {
        let all = usual(0).rows.len();
        assert_eq!(all, 18, "the top level with ADVANCED on");
        assert_eq!(all.div_ceil(7), 3);
        for cursor in 0..all {
            let scene = check(&usual(cursor));
            let keys: Vec<String> = row_texts(&scene)
                .into_iter()
                .filter(|t| t.0 == shell::content_inner(Rail::Expanded).x)
                .map(|t| t.2)
                .collect();
            let first = cursor / 7 * 7;
            let shown = (all - first).min(7);
            assert_eq!(keys.len(), shown, "cursor {cursor}");
            assert_eq!(keys[0], EN.setting(usual(0).rows[first].key));
            let expected = components::scroll_indicator(first, shown, all);
            assert!(expected.iter().all(|i| scene.items.contains(i)));
            let footer: Vec<String> = scene
                .texts()
                .filter_map(|i| match i {
                    Item::Text { y, text, .. } if *y == STATUS_Y => Some(text.clone()),
                    _ => None,
                })
                .collect();
            assert_eq!(
                footer,
                [
                    fmt_ratio(cursor as u32 + 1, all as u32),
                    EN.fmt_firmware(FIRMWARE_VERSION)
                ]
            );
        }
        let real = check(&view(
            rows(WifiState::Hotspot, WebUi::Off, false),
            6,
            Rail::Expanded,
        ));
        let expected = components::scroll_indicator(0, 7, 17);
        assert!(
            expected.iter().all(|i| real.items.contains(i)),
            "the seventeen rows with ADVANCED off take three pages"
        );
    }

    #[test]
    fn the_cursor_row_is_inverted_over_the_content_box_drawn_last_without_a_rule() {
        for (cursor, rail) in [(0, Rail::Expanded), (4, Rail::Slim), (9, Rail::Expanded)] {
            let mut v = usual(cursor);
            v.rail = rail;
            let scene = check(&v);
            let content = shell::content_box(rail);
            let y = ROWS_TOP + ROW_H * (cursor % PER_PAGE) as i32;
            assert_eq!(
                scene.items.last(),
                Some(&Item::Invert {
                    x: content.x,
                    y,
                    w: content.w,
                    h: RULE_DY
                })
            );
            assert!(!scene.items.iter().any(|i| matches!(
                i,
                Item::Rule { y: ry, dotted: true, .. } if *ry == y + RULE_DY
            )));
        }
    }

    #[test]
    fn only_the_wifi_value_while_web_mode_is_off_is_hatched_and_a_missing_zone_is_plain() {
        let hatches = |scene: &Scene| -> Vec<(i32, i32)> {
            scene
                .items
                .iter()
                .filter(|i| {
                    matches!(
                        i,
                        Item::Rect {
                            paint: Paint::Hatch,
                            ..
                        }
                    )
                })
                .map(|i| {
                    let (_, y, w, _) = bounds(i);
                    (slot_of(y), w)
                })
                .collect()
        };
        let off = hatches(&check(&usual(1)));
        assert_eq!(off.len(), 1, "the WIFI value only");
        assert_eq!(off[0].0, 0);
        assert!(off[0].1 < shell::content_inner(Rail::Expanded).w / 2);
        assert!(hatches(&check(&usual(8))).is_empty(), "the second page");
        for wifi in [WifiState::Hotspot, WifiState::Joining] {
            let on = check(&view(rows(wifi, WebUi::Starting, true), 1, Rail::Expanded));
            assert!(hatches(&on).is_empty(), "no hatch while WIFI is on");
        }
        let nothing_saved = check(&view(
            rows(WifiState::Off { saved: 0 }, WebUi::Off, true),
            1,
            Rail::Expanded,
        ));
        assert!(row_texts(&nothing_saved)
            .iter()
            .any(|t| t.2 == EN.value_not_set_up));
    }

    /// The volume row is a stepper of `VolumeLevel::COUNT` cells filled to the level.
    #[test]
    fn the_volume_is_a_stepper_filled_to_the_level() {
        let cells = |level: VolumeLevel| -> usize {
            let mut rows = rows(WifiState::Hotspot, WebUi::Off, false);
            rows[3].value = SettingValue::Volume(level);
            let scene = check(&view(rows, 0, Rail::Expanded));
            let y = ROWS_TOP + 3 * ROW_H + (RULE_DY - STEPPER_CELL_H) / 2;
            scene
                .items
                .iter()
                .filter(|i| {
                    matches!(i, Item::Rect { y: ry, paint: Paint::Ink, outline: true, .. } if *ry == y)
                })
                .count()
        };
        for index in 0..VolumeLevel::COUNT {
            let level = VolumeLevel::new(index).expect("level");
            assert_eq!(cells(level), usize::from(index) + 1, "{level:?}");
        }
    }

    #[test]
    fn the_values_follow_the_settings() {
        let ui = UiSettings {
            hold: Millis::new(800),
            sleep: Millis::from_secs(60),
            invert: true,
            rail: RailMode::Slim,
            shortcuts: [
                nota_core::nav::Shortcut::Memos,
                nota_core::nav::Shortcut::Off,
            ],
            tutorial_seen: true,
            refresh: 30,
            advanced: false,
            ..UiSettings::DEFAULT
        };
        let mut state = SettingState::new(
            WifiState::Joined(Ssid::parse("HomeNet").expect("name")),
            WebUi::On(Ipv4Addr::new(192, 168, 1, 37)),
        );
        state.ui = ui;
        let scene = check(&view(state.rows(SettingsLevel::Top), 0, Rail::Expanded));
        let values: Vec<String> = row_texts(&scene)
            .into_iter()
            .filter(|t| t.0 != shell::content_inner(Rail::Expanded).x)
            .map(|t| t.2)
            .collect();
        assert_eq!(values, ["HomeNet", "NOT SET", "ON 192.168.1.37", "60 S"]);
        let level = |level| check(&at(level, state.rows(level), 0, Rail::Expanded));
        let buttons = level(SettingsLevel::Buttons);
        assert!(row_texts(&buttons).iter().any(|t| t.2 == "800 MS"), "HOLD");
        let scene = level(SettingsLevel::Display);
        assert!(row_texts(&scene).iter().any(|t| t.2 == "30"), "REFRESH");
        assert!(
            row_texts(&scene).iter().any(|t| t.2 == EN.value_slim),
            "RAIL"
        );
        let knob_x = shell::content_inner(Rail::Expanded).right() - TOGGLE_W + 11;
        assert!(scene.items.iter().any(|i| matches!(
            i,
            Item::Rect { x, paint: Paint::Ink, outline: false, .. } if *x == knob_x
        )));
    }

    /// The longest address a page can have is shown whole at the expanded rail; a 32-byte
    /// network name is cut with an ellipsis and never runs into its key.
    #[test]
    fn the_longest_address_fits_and_the_longest_name_is_cut() {
        let widest = (0..=255u8)
            .max_by_key(|o| font::measure(Face::Label, &o.to_string()))
            .expect("octets");
        let addr = Ipv4Addr::new(widest, widest, widest, widest);
        let name = "W".repeat(nota_core::params::P_SSID_MAX);
        let rows = rows(
            WifiState::Joined(Ssid::parse(&name).expect("name")),
            WebUi::On(addr),
            false,
        );
        let scene = check(&view(rows, 1, Rail::Expanded));
        let texts = row_texts(&scene);
        assert!(
            texts.iter().any(|t| t.2 == EN.fmt_web_on(addr)),
            "{texts:?}"
        );
        let wifi_value = texts
            .iter()
            .find(|t| slot_of(t.1) == 0 && t.0 != shell::content_inner(Rail::Expanded).x)
            .expect("the name");
        assert!(wifi_value.2.ends_with(font::ELLIPSIS), "{}", wifi_value.2);
        let key_right =
            shell::content_inner(Rail::Expanded).x + font::measure(Face::Label, EN.setting_wifi);
        assert!(wifi_value.0 >= key_right + VALUE_GAP);
    }

    /// The widest zone name of the table never runs into the `ZONE` key.
    #[test]
    fn the_widest_zone_name_stays_clear_of_its_key() {
        let widest = nota_core::tzdb::ZONES
            .iter()
            .map(|&(name, _)| name)
            .max_by_key(|name| font::measure(Face::Label, name))
            .expect("zones");
        let mut all = rows(WifiState::Hotspot, WebUi::Off, false);
        all[1].value = SettingValue::Zone(nota_core::settings::ZoneName::parse(widest).ok());
        let scene = check(&view(all, 0, Rail::Expanded));
        let value = row_texts(&scene)
            .into_iter()
            .find(|t| slot_of(t.1) == 1 && t.0 != shell::content_inner(Rail::Expanded).x)
            .expect("the zone");
        let key_right =
            shell::content_inner(Rail::Expanded).x + font::measure(Face::Label, EN.setting_zone);
        assert!(value.0 >= key_right + VALUE_GAP, "{widest}: {value:?}");
        assert_eq!(value.3, shell::content_inner(Rail::Expanded).right());
    }

    /// `DRAW MODE` shows its mode in words, and while the cursor is on it the
    /// status line says `EXPERIMENTAL` where the firmware version is; every other row keeps the
    /// version. Every value fits its row at both rail widths.
    #[test]
    fn draw_mode_shows_its_word_and_says_experimental_on_the_status_line() {
        let footer_left = |scene: &Scene| -> String {
            scene
                .texts()
                .find_map(|i| match i {
                    Item::Text { x, y, text, .. }
                        if *y == STATUS_Y && *x == shell::content_inner(Rail::Expanded).x =>
                    {
                        Some(text.clone())
                    }
                    _ => None,
                })
                .expect("the left of the status line")
        };
        for (mode, word) in [
            (DrawMode::Normal, "NORMAL"),
            (DrawMode::Fast, "FAST"),
            (DrawMode::SuperFast, "SUPER FAST"),
        ] {
            let mut state = SettingState::new(WifiState::Hotspot, WebUi::Off);
            state.ui.draw = mode;
            let rows = state.rows(SettingsLevel::Advanced);
            for rail in [Rail::Expanded, Rail::Slim] {
                let on_row = check(&at(SettingsLevel::Advanced, rows.clone(), 1, rail));
                let texts: Vec<String> = row_texts(&on_row).into_iter().map(|t| t.2).collect();
                assert_eq!(
                    texts[..4],
                    ["API KEY", "NOT SET", "DRAW MODE", word],
                    "{rail:?}"
                );
            }
            let on_row = check(&at(
                SettingsLevel::Advanced,
                rows.clone(),
                1,
                Rail::Expanded,
            ));
            assert_eq!(footer_left(&on_row), EN.help_experimental);
            let on_key = check(&at(SettingsLevel::Advanced, rows, 0, Rail::Expanded));
            assert_eq!(footer_left(&on_key), EN.fmt_firmware(FIRMWARE_VERSION));
        }
    }

    #[test]
    fn the_wifi_and_zone_rows_have_no_set_label_and_the_openers_say_open() {
        let mut state = SettingState::new(WifiState::Off { saved: 2 }, WebUi::Off);
        state.ui.advanced = true;
        for level in SettingsLevel::ALL {
            let rows = state.rows(level);
            for cursor in 0..rows.len() {
                let v = at(level, rows.clone(), cursor, Rail::Expanded);
                let word = nav::labels(&Screen::Settings(level), &label_state(&v)).b[1];
                let expected = match v.rows[cursor].key {
                    SettingKey::Wifi | SettingKey::Zone => None,
                    SettingKey::Tutorial
                    | SettingKey::Menu(_)
                    | SettingKey::Sending
                    | SettingKey::Costs
                    | SettingKey::ResetSettings
                    | SettingKey::ResetAll
                    | SettingKey::ResetPassword
                    | SettingKey::UsbFlash => Some(Label::Open),
                    _ => Some(Label::Set),
                };
                assert_eq!(word, expected, "{level:?} row {cursor}");
                check(&v);
            }
        }
    }

    #[test]
    fn every_state_is_valid_at_both_rail_widths() {
        let states = [
            (WifiState::Off { saved: 0 }, WebUi::Off),
            (WifiState::Off { saved: 5 }, WebUi::Off),
            (WifiState::Joining, WebUi::Starting),
            (WifiState::Hotspot, WebUi::On(Ipv4Addr::new(192, 168, 4, 1))),
        ];
        for rail in [Rail::Expanded, Rail::Slim] {
            for (wifi, web) in states.clone() {
                for cursor in [0, 6, 7, 12] {
                    check(&view(rows(wifi.clone(), web, true), cursor, rail));
                }
            }
        }
    }

    #[test]
    fn the_same_view_always_gives_the_same_scene() {
        assert_eq!(settings(&usual(3), &EN), settings(&usual(3), &EN));
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Menu: under the shell, numbered 24 px rows from
//! `ROWS_TOP`, each with the LABEL number, the entry's name in ROW and its count right: the
//! memo count (or `NO CARD`), the real count of an agenda row (tasks, today's
//! events, projects, waiting questions; plain, not hatched; none while they are not at hand),
//! none for Settings. The waiting-questions count is emphasised over 0: a 1 px dotted frame 3 px
//! around the digits, which keep their place. A dotted rule under every row but the cursor row, which is inverted. The
//! number, the name and the count share one baseline. The header context is `MENU`.

use nota_core::format::{fmt_count, fmt_entry_number};
use nota_core::nav::{self, LabelState, Screen};
use nota_core::refresh::Tone;
use nota_core::view::{MemoCount, MenuCount, MenuEntry, MenuView};

use crate::components;
use crate::font::{self, Face};
use crate::scene::{Align, Item, Scene};
use crate::shell::{self, HeaderRight, Rect, ROWS_TOP, STATUS_Y};
use crate::strings::Strings;

use super::{line_on_baseline, page};

/// Height of a one-line row; the rule is its last pixel row.
pub const ROW_H: i32 = 24;
const RULE_DY: i32 = ROW_H - 1;
/// Rows on a page: as many as fit above the status line.
const PER_PAGE: usize = ((STATUS_Y - ROWS_TOP) / ROW_H) as usize;
/// The name starts this far right of the number (two LABEL digits and a gap).
const NAME_DX: i32 = 18;

pub fn menu(view: &MenuView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let labels = nav::labels(&Screen::Menu, &LabelState::default());
    let right = HeaderRight {
        context: strings.menu_title,
        battery: shell::battery_step(&view.battery),
        glyph: view.glyph,
        ..HeaderRight::default()
    };
    scene.extend(shell::frame(&labels, view.rail, &right, strings));
    let content = shell::content_box(view.rail);
    let inner = shell::content_inner(view.rail);
    let shown = page(view.cursor, view.rows.len(), PER_PAGE);
    let mut cursor_band = None;
    for (slot, index) in shown.clone().enumerate() {
        let y = ROWS_TOP + ROW_H * slot as i32;
        row(&mut scene, view, index, inner, y, strings);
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
    scene.extend(components::scroll_indicator(
        shown.start,
        shown.len(),
        view.rows.len(),
    ));
    scene.extend(cursor_band);
    scene
}

/// The baseline of a row at `y`: the ROW capitals centred in the row above its rule.
fn baseline(y: i32) -> i32 {
    let (_, cap) = components::cap_box(Face::Row);
    y + (RULE_DY - cap) / 2 + cap
}

fn row(scene: &mut Scene, view: &MenuView, index: usize, inner: Rect, y: i32, strings: &Strings) {
    let row = view.rows[index];
    let count = view.count_of(&row);
    let base = baseline(y);
    let number = fmt_entry_number(index as u32 + 1);
    scene.push(Item::line(
        inner.x,
        line_on_baseline(Face::Label, base),
        NAME_DX,
        Align::Left,
        Face::Label,
        &number,
        false,
    ));
    let hot = row.entry == MenuEntry::Questions;
    let count_w = match count {
        Some(count) => count_items(scene, count, inner, base, hot, strings),
        None => 0,
    };
    let name_x = inner.x + NAME_DX;
    scene.push(Item::line(
        name_x,
        line_on_baseline(Face::Row, base),
        inner.right() - count_w - name_x,
        Align::Left,
        Face::Row,
        strings.menu_entry(row.entry),
        false,
    ));
}

/// The count at the right end of the row; returns the width it takes with its gap. A `hot` count
/// over 0 is framed.
fn count_items(
    scene: &mut Scene,
    count: MenuCount,
    inner: Rect,
    base: i32,
    hot: bool,
    strings: &Strings,
) -> i32 {
    const GAP: i32 = 6;
    let text = match count {
        MenuCount::Memos(MemoCount::Count(n)) | MenuCount::Real(n) => fmt_count(n),
        MenuCount::Memos(MemoCount::NoCard) => strings.home_no_card.to_string(),
        MenuCount::Memos(MemoCount::Loading) => return 0,
    };
    let w = font::measure(Face::Label, &text);
    scene.push(Item::line(
        inner.right() - w,
        line_on_baseline(Face::Label, base),
        w,
        Align::Right,
        Face::Label,
        &text,
        false,
    ));
    if hot && matches!(count, MenuCount::Real(n) if n > 0) {
        frame_count(scene, inner.right() - w, w, base);
    }
    w + GAP
}

/// The emphasis: a dotted frame `FRAME_PAD` around the digits at `x` (`w` wide) on `base`.
fn frame_count(scene: &mut Scene, x: i32, w: i32, base: i32) {
    const FRAME_PAD: i32 = 3;
    let (_, cap) = components::cap_box(Face::Label);
    let (left, top) = (x - FRAME_PAD, base - cap - FRAME_PAD);
    let (width, height) = (w + 2 * FRAME_PAD, cap + 2 * FRAME_PAD);
    for y in [top, top + height - 1] {
        scene.push(Item::Rule {
            x: left,
            y,
            w: width,
            thickness: 1,
            dotted: true,
        });
    }
    for x in [left, left + width - 1] {
        scene.push(Item::VRule {
            x,
            y: top,
            h: height,
            thickness: 1,
            dotted: true,
        });
    }
}

#[cfg(test)]
mod tests {
    use nota_core::nav::Rail;
    use nota_core::view::{MenuCounts, MenuEntry};
    use nota_core::BatteryReading;

    use super::*;
    use crate::scene::Paint;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid};

    const COUNTS: MenuCounts = MenuCounts {
        tasks: 4,
        events: 3,
        projects: 3,
        questions: 0,
    };

    fn view(cursor: usize, rail: Rail) -> MenuView {
        MenuView::new(
            MemoCount::Count(47),
            cursor,
            BatteryReading::new(3900, 82).expect("reading"),
            rail,
        )
    }

    fn check(view: &MenuView) -> Scene {
        let scene = menu(view, &EN);
        assert_valid(&scene);
        let right = HeaderRight {
            context: EN.menu_title,
            battery: shell::battery_step(&view.battery),
            ..HeaderRight::default()
        };
        let labels = nav::labels(&Screen::Menu, &LabelState::default());
        let chrome = shell::frame(&labels, view.rail, &right, &EN);
        assert_shell_rule(&scene, &chrome, view.rail);
        scene
    }

    /// The content texts as (x, y, face, text), sorted top to bottom, then left to right.
    fn texts(scene: &Scene) -> Vec<(i32, i32, Face, String)> {
        let mut texts: Vec<_> = scene
            .texts()
            .filter_map(|item| match item {
                Item::Text {
                    x, y, face, text, ..
                } if *y >= shell::HEADER_H && *x >= shell::content_inner(Rail::Slim).x => {
                    Some((*x, *y, *face, text.clone()))
                }
                _ => None,
            })
            .collect();
        texts.sort_by_key(|t| (t.1 / ROW_H, t.0));
        texts
    }

    #[test]
    fn the_rows_are_numbered_with_the_name_and_the_count_on_one_baseline() {
        let mut counted = view(0, Rail::Expanded);
        counted.counts = Some(COUNTS);
        let scene = check(&counted);
        let words: Vec<String> = texts(&scene).into_iter().map(|t| t.3).collect();
        assert_eq!(
            words,
            [
                "01", "Memos", "47", "02", "Tasks", "4", "03", "Calendar", "3", "04", "Projects",
                "3", "05", "Clarify", "0", "06", "Settings"
            ]
        );
        for (i, slot) in [0, 1, 4].into_iter().enumerate() {
            let base = baseline(ROWS_TOP + ROW_H * slot);
            let row: Vec<_> = texts(&scene)
                .into_iter()
                .filter(|t| t.1 >= ROWS_TOP + ROW_H * slot && t.1 < ROWS_TOP + ROW_H * (slot + 1))
                .collect();
            assert!(!row.is_empty(), "row {i}");
            for (_, y, face, text) in row {
                let (top, cap) = components::cap_box(face);
                assert_eq!(y + top + cap, base, "{text}");
            }
        }
    }

    #[test]
    fn the_real_counts_are_plain_never_hatched() {
        let mut counted = view(1, Rail::Expanded);
        counted.counts = Some(MenuCounts {
            tasks: 5,
            events: 4,
            projects: 3,
            questions: 2,
        });
        let scene = check(&counted);
        let words: Vec<String> = texts(&scene).into_iter().map(|t| t.3).collect();
        assert_eq!(
            words,
            [
                "01", "Memos", "47", "02", "Tasks", "5", "03", "Calendar", "4", "04", "Projects",
                "3", "05", "Clarify", "2", "06", "Settings"
            ]
        );
        assert!(
            !scene.items.iter().any(|i| matches!(
                i,
                Item::Rect {
                    paint: Paint::Hatch,
                    ..
                }
            )),
            "a real count is not hatched"
        );
        counted.counts = Some(MenuCounts {
            tasks: 0,
            events: 0,
            projects: 0,
            questions: 0,
        });
        let zero = texts(&check(&counted));
        assert!(zero.iter().filter(|t| t.3 == "0").count() == 4, "{zero:?}");
    }

    /// The dotted items of the content that are not the row rules: the frame's four sides.
    fn frame_of(scene: &Scene) -> Vec<Item> {
        scene
            .items
            .iter()
            .filter(|i| {
                matches!(i, Item::VRule { dotted: true, .. })
                    || matches!(i, Item::Rule { dotted: true, w, .. } if *w < shell::content_box(Rail::Expanded).w - 8)
            })
            .cloned()
            .collect()
    }

    #[test]
    fn a_waiting_question_count_is_framed_three_pixels_around_its_digits_and_zero_is_plain() {
        for (questions, digits) in [(1, "1"), (3, "3"), (12, "12")] {
            for cursor in [0, 4] {
                let mut counted = view(cursor, Rail::Expanded);
                counted.counts = Some(MenuCounts {
                    questions,
                    ..COUNTS
                });
                let scene = check(&counted);
                let frame = frame_of(&scene);
                assert_eq!(frame.len(), 4, "{questions} {cursor}");
                let row = ROWS_TOP + ROW_H * 4;
                let count = scene
                    .texts()
                    .find_map(|i| match i {
                        Item::Text { x, y, w, text, .. }
                            if text == digits && *y >= row && *y < row + ROW_H =>
                        {
                            Some((*x, *y, *w))
                        }
                        _ => None,
                    })
                    .expect("the digits");
                let (top, cap) = components::cap_box(Face::Label);
                let inner = shell::content_inner(Rail::Expanded);
                assert_eq!(
                    count.0 + count.2,
                    inner.right(),
                    "the digits keep the right edge"
                );
                assert!(frame.contains(&Item::VRule {
                    x: count.0 - 3,
                    y: count.1 + top - 3,
                    h: cap + 6,
                    thickness: 1,
                    dotted: true
                }));
                assert!(frame.contains(&Item::Rule {
                    x: count.0 - 3,
                    y: count.1 + top - 3,
                    w: count.2 + 6,
                    thickness: 1,
                    dotted: true
                }));
            }
        }
        let mut none = view(4, Rail::Slim);
        none.counts = Some(COUNTS);
        assert!(frame_of(&check(&none)).is_empty(), "0 is plain");
    }

    #[test]
    fn only_the_questions_count_is_framed() {
        let mut counted = view(0, Rail::Expanded);
        counted.counts = Some(MenuCounts {
            tasks: 9,
            events: 9,
            projects: 9,
            questions: 0,
        });
        assert!(frame_of(&check(&counted)).is_empty());
    }

    #[test]
    fn the_agenda_rows_have_no_count_until_the_counts_are_at_hand() {
        let words: Vec<String> = texts(&check(&view(0, Rail::Expanded)))
            .into_iter()
            .map(|t| t.3)
            .collect();
        assert_eq!(
            words,
            [
                "01", "Memos", "47", "02", "Tasks", "03", "Calendar", "04", "Projects", "05",
                "Clarify", "06", "Settings"
            ]
        );
    }

    #[test]
    fn the_cursor_row_is_inverted_over_the_content_box_drawn_last_without_a_rule() {
        for cursor in 0..6 {
            let scene = check(&view(cursor, Rail::Slim));
            let content = shell::content_box(Rail::Slim);
            let y = ROWS_TOP + ROW_H * cursor as i32;
            assert_eq!(
                scene.items.last(),
                Some(&Item::Invert {
                    x: content.x,
                    y,
                    w: content.w,
                    h: RULE_DY
                })
            );
            let rules: Vec<i32> = scene
                .items
                .iter()
                .filter_map(|i| match i {
                    Item::Rule {
                        y, dotted: true, ..
                    } => Some(*y),
                    _ => None,
                })
                .collect();
            assert_eq!(rules.len(), 5);
            assert!(!rules.contains(&(y + RULE_DY)));
        }
    }

    #[test]
    fn the_memo_count_says_no_card_or_caps_at_999() {
        for (memos, shown) in [
            (MemoCount::NoCard, EN.home_no_card.to_string()),
            (MemoCount::Count(1000), fmt_count(1000)),
        ] {
            let view = MenuView::new(memos, 0, BatteryReading::none(), Rail::Expanded);
            let scene = check(&view);
            assert!(texts(&scene).iter().any(|t| t.3 == shown), "{shown}");
        }
    }

    #[test]
    fn six_rows_need_no_scroll_indicator_and_the_header_names_the_menu() {
        let scene = check(&view(5, Rail::Expanded));
        assert!(!scene
            .items
            .iter()
            .any(|i| matches!(i, Item::VRule { dotted: true, .. })));
        assert!(scene.texts().any(|i| matches!(
            i,
            Item::Text { y, text, .. } if *y < shell::HEADER_H && text == EN.menu_title
        )));
        assert_eq!(MenuEntry::Memos.screen(), Screen::Memos);
    }

    #[test]
    fn the_same_view_always_gives_the_same_scene() {
        let v = view(3, Rail::Expanded);
        assert_eq!(menu(&v, &EN), menu(&v, &EN));
    }
}

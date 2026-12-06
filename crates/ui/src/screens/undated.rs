// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Calendar's list of undated events: the events whose
//! date was dropped, kept apart and never put on a day. It is the Calendar
//! stepped past its last day, so it has the day view's labels and a header that says `NO DATE`;
//! the rows are Tasks' (22 px, a dotted rule, the cursor's row inverted, a scroll indicator when
//! the list is longer than the window). It is
//! the least that is needed to show them, drawn in the other screens' vocabulary.

use nota_core::nav::{self, LabelState, Screen};
use nota_core::refresh::Tone;
use nota_core::view::UndatedView;

use super::rows::{band, left_title, row_baseline, rule};
use crate::components;
use crate::scene::Scene;
use crate::shell::{self, HeaderRight, ROWS_TOP, STATUS_Y};
use crate::strings::Strings;

const ROW_H: i32 = 22;

pub fn undated(view: &UndatedView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let state = LabelState {
        alone: view.alone,
        chord: view.chord,
        ..LabelState::default()
    };
    let labels = nav::labels(&Screen::Calendar, &state);
    let right = HeaderRight {
        context: strings.group_no_date,
        icon: view.chrome.web.map(shell::web_icon),
        battery: shell::battery_step(&view.chrome.battery),
        todo: false,
        glyph: view.chrome.glyph,
        update: false,
    };
    scene.extend(shell::frame(&labels, view.chrome.rail, &right, strings));
    let content = shell::content_box(view.chrome.rail);
    let inner = shell::content_inner(view.chrome.rail);
    let mut cursor_band = None;
    let mut shown = 0;
    for (index, line) in view.rows.iter().enumerate() {
        let y = ROWS_TOP + ROW_H * index as i32;
        if y + ROW_H > STATUS_Y {
            break;
        }
        let base = row_baseline(y, ROW_H - 1);
        left_title(&mut scene, inner.x, inner.right(), base, &line.title);
        if view.window.cursor == Some(view.window.first + index) {
            cursor_band = Some(band(content, y, ROW_H - 1));
        } else {
            rule(&mut scene, content, y + ROW_H - 1);
        }
        shown += 1;
    }
    scene.extend(components::scroll_indicator(
        view.window.first,
        shown,
        view.window.total,
    ));
    scene.extend(cursor_band);
    scene
}

#[cfg(test)]
mod tests {
    use nota_core::agenda::model::EventId;
    use nota_core::agenda::screens::window_of;
    use nota_core::nav::Rail;
    use nota_core::transcribe::session::Glyph;
    use nota_core::view::{Chrome, UndatedLine};
    use nota_core::BatteryReading;

    use super::*;
    use crate::scene::Item;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid};

    fn view(count: usize, cursor: usize) -> UndatedView {
        let all: Vec<UndatedLine> = (1..=count)
            .map(|n| UndatedLine {
                id: EventId::new(n as u32).expect("id"),
                title: format!("Event number {n}"),
            })
            .collect();
        let (first, end, window) = window_of(all.len(), cursor, 5);
        UndatedView {
            rows: all[first..end].to_vec(),
            window,
            alone: count == 1,
            chord: None,
            chrome: Chrome {
                battery: BatteryReading::new(3900, 80).expect("reading"),
                web: None,
                rail: Rail::Expanded,
                glyph: Glyph::ABSENT,
            },
        }
    }

    fn check(view: &UndatedView) -> Scene {
        let scene = undated(view, &EN);
        assert_valid(&scene);
        let labels = nav::labels(
            &Screen::Calendar,
            &LabelState {
                alone: view.alone,
                ..LabelState::default()
            },
        );
        let right = HeaderRight {
            context: EN.group_no_date,
            icon: None,
            battery: shell::battery_step(&view.chrome.battery),
            todo: false,
            glyph: view.chrome.glyph,
            update: false,
        };
        let chrome = shell::frame(&labels, view.chrome.rail, &right, &EN);
        assert_shell_rule(&scene, &chrome, view.chrome.rail);
        scene
    }

    fn words(scene: &Scene) -> Vec<String> {
        scene
            .texts()
            .filter_map(|item| match item {
                Item::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    fn bands(scene: &Scene) -> Vec<i32> {
        let content = shell::content_box(Rail::Expanded);
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Invert { x, y, .. } if *x >= content.x => Some(*y),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_rows_are_the_windows_and_the_cursor_row_is_the_one_band() {
        for count in [1, 3, 5, 8] {
            for cursor in 0..count {
                let scene = check(&view(count, cursor));
                let title = format!("Event number {}", cursor + 1);
                assert!(words(&scene).contains(&title), "{title}");
                assert_eq!(bands(&scene).len(), 1, "{count} rows, cursor {cursor}");
                let shown = words(&scene)
                    .iter()
                    .filter(|w| w.starts_with("Event number"))
                    .count();
                assert_eq!(shown, count.min(5));
            }
        }
    }

    #[test]
    fn a_list_longer_than_the_window_has_the_scroll_indicator() {
        let track = |scene: &Scene| {
            scene
                .items
                .iter()
                .any(|i| matches!(i, Item::VRule { x, .. } if *x == components::SCROLL_X))
        };
        assert!(track(&check(&view(8, 0))));
        assert!(!track(&check(&view(5, 0))));
    }

    #[test]
    fn the_header_says_no_date_and_the_labels_follow_the_view() {
        let has = |scene: &Scene, word: &str| words(scene).iter().any(|w| w == word);
        let many = check(&view(3, 0));
        assert!(has(&many, "NO DATE"));
        assert!(has(&many, "UP") && has(&many, "DOWN") && has(&many, "OPEN"));
        let alone = check(&view(1, 0));
        assert!(has(&alone, "OPEN") && !has(&alone, "DOWN") && !has(&alone, "UP"));
    }

    #[test]
    fn a_long_title_is_cut_inside_its_row() {
        let mut shown = view(2, 0);
        shown.rows[0].title = "Return the drill to Peter, long title that cannot fit".to_string();
        check(&shown);
    }
}

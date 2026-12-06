// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Questions list: 27 px
//! rows, the day the question was raised above its first line in LABEL and the model's words in
//! ROW below it (the device's own words where the model gave none); the cursor's row is inverted.
//! An empty list says `Nothing to clarify`. The header says `CLARIFY`.

use nota_core::nav::{self, Screen};
use nota_core::refresh::Tone;
use nota_core::view::{QuestionLine, QuestionsView};

use super::day::day_context;
use super::rows::{band, rule};
use crate::components;
use crate::font::Face;
use crate::scene::{Align, Item, Scene};
use crate::shell::{self, HeaderRight, Rect, ROWS_TOP, STATUS_Y};
use crate::strings::Strings;

const QUESTION_H: i32 = 27;
/// The two lines of a row.
const LINE1_DY: i32 = 2;
const LINE2_DY: i32 = 14;
/// The empty words sit a little below the rows' top.
const EMPTY_Y: i32 = ROWS_TOP + 6;

pub fn question_list(view: &QuestionsView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let right = HeaderRight {
        context: strings.word_questions,
        icon: view.chrome.web.map(shell::web_icon),
        battery: shell::battery_step(&view.chrome.battery),
        todo: false,
        glyph: view.chrome.glyph,
        update: false,
    };
    let labels = nav::labels(&Screen::Questions, &view.label_state());
    scene.extend(shell::frame(&labels, view.chrome.rail, &right, strings));
    let content = shell::content_box(view.chrome.rail);
    let inner = shell::content_inner(view.chrome.rail);
    if view.rows.is_empty() {
        scene.push(Item::line(
            inner.x,
            EMPTY_Y,
            inner.w,
            Align::Left,
            Face::Body,
            strings.questions_empty,
            false,
        ));
        return scene;
    }
    let mut cursor_band = None;
    let mut shown = 0;
    for (index, question) in view.rows.iter().enumerate() {
        let y = ROWS_TOP + QUESTION_H * index as i32;
        if y + QUESTION_H > STATUS_Y {
            break;
        }
        let cursor = view.window.cursor == Some(view.window.first + index);
        question_row(&mut scene, question, inner, y, cursor, strings);
        if cursor {
            cursor_band = Some(band(content, y, QUESTION_H - 1));
        } else {
            rule(&mut scene, content, y + QUESTION_H - 1);
        }
        shown += 1;
    }
    scene.extend(components::scroll_indicator(
        view.window.first,
        shown,
        view.window.total,
    ));
    if view.window.first + shown < view.window.total && shown > 0 {
        let last = ROWS_TOP + QUESTION_H * (shown as i32 - 1);
        shell::next_row_hint(&mut scene, inner, (last, QUESTION_H), QUESTION_H);
    }
    scene.extend(cursor_band);
    scene
}

fn question_row(
    scene: &mut Scene,
    question: &QuestionLine,
    inner: Rect,
    y: i32,
    cursor: bool,
    s: &Strings,
) {
    if let Some(asked) = question.asked {
        scene.push(Item::line(
            inner.x,
            y + LINE1_DY,
            inner.w,
            Align::Left,
            Face::Label,
            &day_context(asked).to_uppercase(),
            false,
        ));
    }
    let asked = question.day.map(|ask| s.fmt_day_question(&ask));
    let text = question.text.as_deref().or(asked.as_deref());
    scene.push(Item::title(
        inner.x,
        y + LINE2_DY - 2,
        inner.w,
        Face::Row,
        text.unwrap_or(s.question_fallback),
        cursor,
    ));
}

#[cfg(test)]
mod tests {
    use nota_core::agenda::model::QuestionId;
    use nota_core::date::CivilDate;
    use nota_core::nav::{Label, Rail};
    use nota_core::transcribe::session::Glyph;
    use nota_core::view::{Chrome, Window};
    use nota_core::BatteryReading;

    use super::*;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid, hint_blocks};

    fn chrome() -> Chrome {
        Chrome {
            battery: BatteryReading::new(3900, 80).expect("reading"),
            web: None,
            rail: Rail::Expanded,
            glyph: Glyph::ABSENT,
        }
    }

    fn line(n: u32, text: Option<&str>, day: Option<u8>) -> QuestionLine {
        QuestionLine {
            id: QuestionId::new(n).expect("id"),
            text: text.map(str::to_string),
            asked: day.map(|d| CivilDate::new(2026, 10, d).expect("date")),
            day: None,
        }
    }

    fn view(rows: Vec<QuestionLine>, first: usize, total: usize, cursor: usize) -> QuestionsView {
        QuestionsView {
            rows,
            window: Window {
                first,
                total,
                cursor: Some(cursor),
            },
            chrome: chrome(),
        }
    }

    fn check(view: &QuestionsView) -> Scene {
        let scene = question_list(view, &EN);
        assert_valid(&scene);
        let right = HeaderRight {
            context: EN.word_questions,
            icon: None,
            battery: shell::battery_step(&view.chrome.battery),
            todo: false,
            glyph: view.chrome.glyph,
            update: false,
        };
        let labels = nav::labels(&Screen::Questions, &view.label_state());
        let frame = shell::frame(&labels, view.chrome.rail, &right, &EN);
        assert_shell_rule(&scene, &frame, view.chrome.rail);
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

    fn inverts(scene: &Scene) -> Vec<(i32, i32)> {
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Invert { y, h, .. } => Some((*y, *h)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_row_says_the_day_asked_and_the_models_words_or_the_devices() {
        let rows = vec![
            line(1, Some("Which dentist?"), Some(22)),
            line(2, None, Some(23)),
            line(3, Some("Sprint review?"), None),
        ];
        let scene = check(&view(rows, 0, 3, 0));
        let words = words(&scene);
        for expected in [
            "THU 22 OCT",
            "Which dentist?",
            "FRI 23 OCT",
            "Which one did you mean?",
            "Sprint review?",
        ] {
            assert!(words.iter().any(|w| w == expected), "{expected}: {words:?}");
        }
        assert!(!words.iter().any(|w| w.is_empty()), "no empty day line");
    }

    #[test]
    fn the_cursor_row_is_inverted_and_only_that_one() {
        let rows = vec![line(1, Some("A"), Some(22)), line(2, Some("B"), Some(22))];
        let scene = check(&view(rows, 0, 2, 1));
        let rows: Vec<(i32, i32)> = inverts(&scene)
            .into_iter()
            .filter(|(y, _)| *y >= ROWS_TOP)
            .collect();
        assert_eq!(rows, vec![(ROWS_TOP + QUESTION_H, QUESTION_H - 1)]);
    }

    #[test]
    fn an_empty_list_says_so_and_labels_only_back() {
        let empty = view(Vec::new(), 0, 0, 0);
        let scene = check(&empty);
        assert!(words(&scene).iter().any(|w| w == EN.questions_empty));
        let labels = nav::labels(&Screen::Questions, &empty.label_state());
        assert_eq!(labels.a[1], Some(Label::Back));
        assert_eq!(labels.a[0], None);
        assert_eq!(labels.b, [None, None]);
    }

    #[test]
    fn one_row_alone_has_no_shorts_but_opens() {
        let one = view(vec![line(1, Some("A"), Some(22))], 0, 1, 0);
        check(&one);
        let labels = nav::labels(&Screen::Questions, &one.label_state());
        assert_eq!(labels.a[0], None);
        assert_eq!(labels.b, [None, Some(Label::Open)]);
    }

    #[test]
    fn a_window_in_the_middle_of_a_long_list_draws_the_scroll_indicator() {
        let rows: Vec<QuestionLine> = (0..5)
            .map(|n| line(n + 10, Some("Question"), Some(22)))
            .collect();
        let scene = check(&view(rows, 10, 40, 12));
        let thumb = components::scroll_indicator(10, 5, 40);
        assert!(!thumb.is_empty());
        for item in thumb {
            assert!(scene.items.contains(&item), "{item:?}");
        }
    }

    #[test]
    fn six_rows_fill_the_screen_and_the_seventh_is_not_drawn() {
        const _: () = assert!(ROWS_TOP + 6 * QUESTION_H <= STATUS_Y);
        const _: () = assert!(ROWS_TOP + 7 * QUESTION_H > STATUS_Y);
        let rows: Vec<QuestionLine> = (1..=7).map(|n| line(n, Some("Which?"), Some(20))).collect();
        let scene = check(&view(rows, 0, 7, 2));
        let rules = scene
            .items
            .iter()
            .filter(|i| matches!(i, Item::Rule { dotted: true, .. }))
            .count();
        assert_eq!(rules, 5, "six rows, a rule under all but the cursor's");
    }

    #[test]
    fn a_list_longer_than_its_rows_hints_the_next_row_and_one_that_fits_does_not() {
        let rows = |n| {
            (1..=n)
                .map(|n| line(n, Some("Which?"), Some(20)))
                .collect::<Vec<_>>()
        };
        let blocks = hint_blocks(&check(&view(rows(6), 0, 9, 2)));
        assert_eq!(
            blocks.len(),
            1,
            "the question; the day line is under the edge"
        );
        assert!(blocks
            .iter()
            .all(|&(_, y, _, _)| y >= ROWS_TOP + 6 * QUESTION_H));
        assert!(hint_blocks(&check(&view(rows(6), 0, 6, 2))).is_empty());
        assert!(hint_blocks(&check(&view(rows(6), 3, 9, 5))).is_empty());
    }
}

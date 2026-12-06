// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A question: the text in BODY
//! (three lines), what the question is waiting to do in a LABEL line, the candidates numbered in
//! 18 px rows when there are several (so an answer can say "the second"), the state of the answer
//! recording, and the cursor's items as a row of pills at the bottom (`ANSWER` or `PLAY`, `YES`
//! when offered, `DROP`), the cursor's pill filled. The B long label follows the item.

use nota_core::nav::{self, Screen};
use nota_core::refresh::Tone;
use nota_core::view::{AnswerState, CandidateLine, PendingView, QuestionItem, QuestionView};

use super::rows::{
    left_text, left_title, paragraph, right_text, row_baseline, rule, GAP, ROW_18, RULE_DY,
};
use crate::components;
use crate::font::Face;
use crate::scene::{Align, Item, Scene};
use crate::shell::{self, HeaderRight, Rect, ROWS_TOP};
use crate::strings::Strings;

const TEXT_LINES: usize = 3;
const BLOCK_GAP: i32 = 4;
/// The number's column of a candidate row.
const NUMBER_W: i32 = 12;
/// The items' pills.
const ITEMS_Y: i32 = 172;
const PILL_GAP: i32 = 4;

fn item_word(item: QuestionItem, strings: &Strings) -> &'static str {
    match item {
        QuestionItem::Answer => strings.item_answer,
        QuestionItem::Retry => strings.label_retry,
        QuestionItem::Play => strings.label_play,
        QuestionItem::Yes => strings.label_yes,
        QuestionItem::Drop => strings.label_drop,
    }
}

fn candidate_row(
    scene: &mut Scene,
    candidate: &CandidateLine,
    inner: Rect,
    y: i32,
    strings: &Strings,
) {
    let base = row_baseline(y, RULE_DY);
    left_text(
        scene,
        inner.x,
        inner.x + NUMBER_W,
        base,
        Face::Label,
        &candidate.number.to_string(),
    );
    let when = strings.fmt_candidate_when(candidate);
    let right = if when.is_empty() {
        inner.right()
    } else {
        right_text(scene, inner.right(), base, Face::Label, &when) - GAP
    };
    left_title(scene, inner.x + NUMBER_W, right, base, &candidate.title);
}

pub fn question(view: &QuestionView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let right = HeaderRight {
        context: strings.word_question,
        icon: view.chrome.web.map(shell::web_icon),
        battery: shell::battery_step(&view.chrome.battery),
        todo: false,
        glyph: view.chrome.glyph,
        update: false,
    };
    let labels = nav::labels(&Screen::Question(view.id), &view.label_state());
    scene.extend(shell::frame(&labels, view.chrome.rail, &right, strings));
    let content = shell::content_box(view.chrome.rail);
    let inner = shell::content_inner(view.chrome.rail);
    let asked = match view.pending {
        PendingView::Day(ask) => Some(strings.fmt_day_question(&ask)),
        _ => None,
    };
    let text = view
        .text
        .as_deref()
        .or(asked.as_deref())
        .unwrap_or(strings.question_fallback);
    let mut y = paragraph(&mut scene, inner, ROWS_TOP + 2, text, TEXT_LINES) + BLOCK_GAP;
    scene.push(Item::line(
        inner.x,
        y,
        inner.w,
        Align::Left,
        Face::Label,
        &strings.fmt_pending(&view.pending),
        false,
    ));
    y += Face::Label.metrics().line_height + BLOCK_GAP;
    if view.candidates.len() > 1 {
        for candidate in &view.candidates {
            if y + ROW_18 > ITEMS_Y - BLOCK_GAP {
                break;
            }
            candidate_row(&mut scene, candidate, inner, y, strings);
            rule(&mut scene, content, y + RULE_DY);
            y += ROW_18;
        }
        y += BLOCK_GAP;
    }
    let state = match view.answer {
        AnswerState::None => None,
        AnswerState::Waiting => Some(strings.answer_waiting),
        AnswerState::Failed => Some(strings.answer_failed),
        AnswerState::SetAside => Some(strings.answer_set_aside),
    };
    if let Some(state) = state {
        if y + Face::Body.metrics().line_height <= ITEMS_Y - BLOCK_GAP {
            paragraph(&mut scene, inner, y, state, 1);
        }
    }
    let mut x = inner.x;
    for (index, item) in view.items.iter().enumerate() {
        let word = item_word(*item, strings);
        scene.push(components::pill(x, ITEMS_Y, index == view.cursor, word));
        x += components::pill_width(word) + PILL_GAP;
    }
    scene
}

#[cfg(test)]
mod tests {
    use nota_core::agenda::model::{ChangeKind, QuestionId};
    use nota_core::date::CivilDate;
    use nota_core::nav::{Action, Label, Rail};
    use nota_core::transcribe::session::Glyph;
    use nota_core::view::{Chrome, PendingView};
    use nota_core::BatteryReading;

    use super::*;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid};

    fn date(day: u8) -> CivilDate {
        CivilDate::new(2026, 10, day).expect("date")
    }

    fn candidate(number: u8, title: &str, day: Option<u8>, minute: Option<u16>) -> CandidateLine {
        CandidateLine {
            number,
            title: title.to_string(),
            is_event: true,
            day: day.map(date),
            minute,
        }
    }

    fn view(
        candidates: Vec<CandidateLine>,
        items: Vec<QuestionItem>,
        cursor: usize,
    ) -> QuestionView {
        QuestionView {
            id: QuestionId::new(1).expect("id"),
            text: Some("Which dentist appointment did you mean to move?".to_string()),
            pending: PendingView::Change {
                kind: ChangeKind::RescheduleEvent,
                new_date: Some(date(29)),
                new_minute: Some(15 * 60),
            },
            candidates,
            answer: AnswerState::None,
            items,
            cursor,
            playing: false,
            chrome: Chrome {
                battery: BatteryReading::new(3900, 80).expect("reading"),
                web: None,
                rail: Rail::Expanded,
                glyph: Glyph::ABSENT,
            },
        }
    }

    fn several() -> Vec<CandidateLine> {
        vec![
            candidate(1, "Dentist", Some(22), Some(15 * 60)),
            candidate(2, "Dentist 2", Some(26), None),
            candidate(3, "Dentist for Ana", None, None),
        ]
    }

    fn check(view: &QuestionView) -> Scene {
        let scene = question(view, &EN);
        assert_valid(&scene);
        let right = HeaderRight {
            context: EN.word_question,
            icon: None,
            battery: shell::battery_step(&view.chrome.battery),
            todo: false,
            glyph: view.chrome.glyph,
            update: false,
        };
        let labels = nav::labels(&Screen::Question(view.id), &view.label_state());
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

    fn pills(scene: &Scene) -> Vec<(String, bool)> {
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Pill { text, filled, .. } => Some((text.clone(), *filled)),
                _ => None,
            })
            .collect()
    }

    fn b_long(view: &QuestionView) -> Option<Label> {
        nav::labels(&Screen::Question(view.id), &view.label_state()).b[1]
    }

    #[test]
    fn candidates_are_numbered_with_their_day_and_the_pending_change_is_worded() {
        let scene = check(&view(
            several(),
            vec![QuestionItem::Answer, QuestionItem::Drop],
            0,
        ));
        let words = words(&scene);
        for expected in [
            "MOVE TO THU 29 OCT 15:00",
            "1",
            "2",
            "3",
            "Dentist 2",
            "THU 15:00",
            "MON 26 OCT",
        ] {
            assert!(words.iter().any(|w| w == expected), "{expected}: {words:?}");
        }
        let items: Vec<String> = pills(&scene).into_iter().map(|(text, _)| text).collect();
        assert_eq!(items, ["ANSWER", "DROP"]);
    }

    #[test]
    fn one_candidate_or_none_draws_no_rows() {
        let one = check(&view(
            vec![candidate(1, "Invoice", Some(21), None)],
            vec![QuestionItem::Answer, QuestionItem::Drop],
            0,
        ));
        assert!(!words(&one).iter().any(|w| w == "Invoice"));
        let none = check(&view(
            Vec::new(),
            vec![QuestionItem::Answer, QuestionItem::Drop],
            0,
        ));
        assert!(!words(&none).iter().any(|w| w == "1"));
    }

    #[test]
    fn the_models_words_or_the_devices_stand_on_top() {
        let mut shown = view(Vec::new(), vec![QuestionItem::Answer], 0);
        shown.text = None;
        let scene = check(&shown);
        let top = words(&scene)[..8].join(" ");
        assert!(top.contains("Which one did you"), "{top}");
    }

    #[test]
    fn the_small_hours_question_names_the_word_and_both_days() {
        let mut shown = view(Vec::new(), vec![QuestionItem::Answer], 0);
        shown.text = None;
        shown.pending = PendingView::Day(nota_core::view::DayAsk {
            word: nota_core::agenda::model::DayWord::Tomorrow,
            began: date(21),
            other: date(22),
        });
        let words = words(&check(&shown)).join(" ");
        assert!(words.contains("Tomorrow"), "{words}");
        assert!(words.contains("Wed 21 Oct or Thu 22 Oct"), "{words}");
        assert!(words.contains("WED 21 OCT OR THU 22 OCT"), "{words}");
        assert!(!words.contains(EN.question_fallback), "{words}");
    }

    #[test]
    fn the_answers_state_is_said_in_words() {
        for (answer, expected) in [
            (AnswerState::Waiting, Some(EN.answer_waiting)),
            (AnswerState::Failed, Some(EN.answer_failed)),
            (AnswerState::None, None),
        ] {
            let mut shown = view(Vec::new(), vec![QuestionItem::Answer], 0);
            shown.answer = answer;
            let words = words(&check(&shown));
            for state in [EN.answer_waiting, EN.answer_failed] {
                assert_eq!(
                    words.iter().any(|w| w == state),
                    Some(state) == expected,
                    "{state}"
                );
            }
        }
    }

    #[test]
    fn the_rail_says_what_b_long_does_on_each_item() {
        let cases = [
            (
                vec![QuestionItem::Answer, QuestionItem::Yes, QuestionItem::Drop],
                false,
            ),
            (
                vec![QuestionItem::Play, QuestionItem::Yes, QuestionItem::Drop],
                false,
            ),
        ];
        let expected = [
            [Label::Rec, Label::Yes, Label::Drop],
            [Label::Play, Label::Yes, Label::Drop],
        ];
        for ((items, playing), labels) in cases.into_iter().zip(expected) {
            for (cursor, label) in labels.into_iter().enumerate() {
                let mut shown = view(several(), items.clone(), cursor);
                shown.playing = playing;
                check(&shown);
                assert_eq!(b_long(&shown), Some(label), "{items:?} item {cursor}");
            }
        }
        let mut playing = view(several(), vec![QuestionItem::Play, QuestionItem::Drop], 0);
        playing.playing = true;
        check(&playing);
        assert_eq!(playing.action(), Action::Is(Label::Pause));
        assert_eq!(b_long(&playing), Some(Label::Pause));
    }

    #[test]
    fn the_cursor_item_is_the_filled_pill() {
        let items = vec![QuestionItem::Answer, QuestionItem::Yes, QuestionItem::Drop];
        for cursor in 0..3 {
            let scene = check(&view(Vec::new(), items.clone(), cursor));
            let filled: Vec<usize> = pills(&scene)
                .iter()
                .enumerate()
                .filter_map(|(at, (_, filled))| filled.then_some(at))
                .collect();
            assert_eq!(filled, [cursor]);
        }
    }

    #[test]
    fn a_long_candidate_list_stops_above_the_items() {
        let many: Vec<CandidateLine> = (1..=10)
            .map(|n| candidate(n, "Dentist", Some(22), Some(15 * 60)))
            .collect();
        let scene = check(&view(
            many,
            vec![QuestionItem::Answer, QuestionItem::Drop],
            0,
        ));
        assert_eq!(pills(&scene).len(), 2);
    }
}

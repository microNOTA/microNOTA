// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Standby: the one
//! frame without chrome, drawn once before deep sleep and left on the powerless panel. `STANDBY`
//! and the battery percent on top, the date in two DISPLAY XL lines (or `Clock` / `not set`),
//! the dotted band with today's timeline on it as outlined blocks, the
//! line of what comes next (a bell and the time of the next reminder or the time of the next
//! event; when memos wait for transcription, `3 TO TRANSCRIBE`
//! in its place; waiting questions are the Menu's alone),
//! and the footer `▪ A+B HOME  ▬ A REC` (where the chord lands).
//! Everything is drawn in ink and the whole frame is inverted at the end: the screen is the
//! body's opposite, whatever the theme (the renderer applies the theme after it).

use nota_core::battery::shown::low;
use nota_core::format::{date_lines, fmt_minutes};
use nota_core::refresh::Tone;
use nota_core::shown_percent;
use nota_core::view::{NextEvent, StandbyView};

use crate::components::{self, GLYPH_SLOT};
use crate::font::{self, Face};
use crate::icons::Icon;
use crate::scene::{Align, GestureGlyph, Item, Paint, Scene};
use crate::screens::home::{band, Blocks};
use crate::screens::rows;
use crate::shell::Rect;
use crate::strings::{build_mark, fmt_percent, Strings};
use crate::SCREEN;

/// Margin of the top line and the footer.
const EDGE: i32 = 6;
/// The date lines start closer to the edge: `30 May` is 194 px at DISPLAY XL.
const DATE_X: i32 = 3;
const TOP_Y: i32 = 4;
/// Between Standby's `SAVER` and the percent: 4 px clear of the box the low mark draws 2 px
/// around the percent.
const SAVER_GAP: i32 = 6;
/// How far the low-battery box reaches around the percent.
const LOW_PAD: i32 = 2;
/// Between `STANDBY` and the field-test build's mark.
const MARK_GAP: i32 = 8;
/// Top of the first DISPLAY XL line (the digits start 17 px down, the line box is 78 px).
const DATE_Y: i32 = 18;
/// Pitch of the two lines: the weekday has no descenders, the first line's `p` ends 5 px above
/// the weekday's capitals.
const DATE_PITCH: i32 = 60;
const BAND_Y: i32 = 146;
const BAND_H: i32 = 12;
/// The next line's top and height, and the gap between the bell and the time.
const EVENT_Y: i32 = 162;
const LINE_H: i32 = 14;
const BELL_GAP: i32 = 4;
/// The footer LABEL line; the glyph slots sit 3 px lower, as in the header.
const FOOTER_Y: i32 = 186;
const SLOT_DY: i32 = 3;
/// Between a glyph slot and its button name, between the name and the word, between groups.
const GLYPH_GAP: i32 = 2;
const WORD_GAP: i32 = 5;
const GROUP_GAP: i32 = 12;

/// A line of text alone on the strip's height, as `3 TO TRANSCRIBE` is drawn:
/// the line box centred.
fn next_line(scene: &mut Scene, text: &str, w: i32) {
    scene.push(Item::line(
        EDGE,
        EVENT_Y + (LINE_H - Face::Label.metrics().line_height) / 2,
        w,
        Align::Left,
        Face::Label,
        text,
        false,
    ));
}

/// The line of what comes next: a bell and the time before the
/// title of a reminder, the time before the title of an event; a LABEL line centred on the
/// strip's height.
fn next_event(scene: &mut Scene, event: &NextEvent, w: i32) {
    let text_y = rows::centred(Face::Label, EVENT_Y, LINE_H);
    let mut x = EDGE;
    let (minute, title) = match event {
        NextEvent::Reminder { minute, title, .. } => {
            scene.push(Item::icon(
                x,
                EVENT_Y + (LINE_H - rows::MARK) / 2,
                Icon::TaskBell,
                false,
            ));
            x += rows::MARK + BELL_GAP;
            (Some(*minute), title.clone())
        }
        NextEvent::Event { minute, title, .. } => (*minute, title.clone()),
    };
    if let Some(minute) = minute {
        let time = fmt_minutes(minute);
        scene.push(Item::line(
            x,
            text_y,
            font::measure(Face::Label, &time),
            Align::Left,
            Face::Label,
            &time,
            false,
        ));
        x += font::measure(Face::Label, &time) + WORD_GAP;
    }
    scene.push(Item::line(
        x,
        text_y,
        w + EDGE - x,
        Align::Left,
        Face::Label,
        &title,
        false,
    ));
}

/// How wide the lock screen's bar is where a hidden title would stand.
const HIDDEN_W: i32 = 92;

/// The hatched bar that stands in the next line's title place on the lock screen: after the bell and the time (an event without a
/// time: at the edge), the LABEL capitals' height. `None` when the line holds no title (memos wait for transcription, or nothing is next).
pub(crate) fn hidden_title(view: &StandbyView) -> Option<Item> {
    if view.to_transcribe > 0 {
        return None;
    }
    let (x, minute) = match view.next_event.as_ref()? {
        NextEvent::Reminder { minute, .. } => (EDGE + rows::MARK + BELL_GAP, Some(*minute)),
        NextEvent::Event { minute, .. } => (EDGE, *minute),
    };
    let x = x + minute.map_or(0, |m| {
        font::measure(Face::Label, &fmt_minutes(m)) + WORD_GAP
    });
    let (top, cap) = components::cap_box(Face::Label);
    Some(Item::Rect {
        x,
        y: rows::centred(Face::Label, EVENT_Y, LINE_H) + top,
        w: HIDDEN_W,
        h: cap,
        paint: Paint::Hatch,
        outline: false,
    })
}

pub fn standby(view: &StandbyView, strings: &Strings) -> Scene {
    standby_marked(view, strings, build_mark())
}

/// Standby with the field-test build's `mark` in a box after `STANDBY`;
/// an empty `mark` draws none. Only the build's own mark is ever passed outside the snapshots.
pub fn standby_marked(view: &StandbyView, strings: &Strings, mark: &str) -> Scene {
    let mut scene = Scene::new(Tone::Inverted);
    let w = SCREEN - 2 * EDGE;
    scene.push(Item::line(
        EDGE,
        TOP_Y,
        w,
        Align::Left,
        Face::Label,
        strings.standby,
        false,
    ));
    if !mark.is_empty() {
        let x = EDGE + font::measure(Face::Label, strings.standby) + MARK_GAP;
        scene.extend(components::field_chip(x, TOP_Y, mark));
    }
    if let Some(percent) = view.battery_pct {
        let shown = shown_percent(percent);
        let text = fmt_percent(shown);
        scene.push(Item::line(
            EDGE,
            TOP_Y,
            w,
            Align::Right,
            Face::Label,
            &text,
            false,
        ));
        if low(shown) {
            let text_w = font::measure(Face::Label, &text);
            let (top, cap) = components::cap_box(Face::Label);
            scene.push(Item::Invert {
                x: EDGE + w - text_w - LOW_PAD,
                y: TOP_Y + top - LOW_PAD,
                w: text_w + 2 * LOW_PAD,
                h: cap + 2 * LOW_PAD,
            });
        }
        if view.saver {
            let word = strings.caption_saver;
            let word_w = font::measure(Face::Label, word);
            let x = EDGE + w - font::measure(Face::Label, &text) - SAVER_GAP - word_w;
            scene.push(Item::line(
                x,
                TOP_Y,
                word_w,
                Align::Left,
                Face::Label,
                word,
                false,
            ));
        }
    }

    let (day, weekday) = date_lines(view.now.as_ref());
    for (i, text) in [day, weekday].iter().enumerate() {
        scene.push(Item::line(
            DATE_X,
            DATE_Y + i as i32 * DATE_PITCH,
            SCREEN - DATE_X,
            Align::Left,
            Face::DisplayXl,
            text,
            false,
        ));
    }

    let area = Rect {
        x: EDGE,
        y: BAND_Y,
        w,
        h: BAND_H,
    };
    scene.extend(band(area, &view.timeline, Blocks::Outlined));

    if view.to_transcribe > 0 {
        next_line(
            &mut scene,
            &strings.fmt_to_transcribe(view.to_transcribe),
            w,
        );
    } else if let Some(event) = &view.next_event {
        next_event(&mut scene, event, w);
    }

    footer(
        &mut scene,
        &[
            (GestureGlyph::Short, strings.button_chord, strings.word_home),
            (GestureGlyph::Long, strings.button_a, strings.label_rec),
        ],
    );

    scene.push(Item::Invert {
        x: 0,
        y: 0,
        w: SCREEN,
        h: SCREEN,
    });
    scene
}

/// The footer: groups of a gesture glyph, the button's name and the word for what it does, left
/// to right (`▪ A+B HOME  ▬ A REC`). The hello screen's hint is drawn the same way.
pub(super) fn footer(scene: &mut Scene, groups: &[(GestureGlyph, &str, &str)]) {
    let mut x = EDGE;
    for &(glyph, button, word) in groups {
        group_at(scene, x, FOOTER_Y, glyph, button, word);
        x += group_width(button, word) + GROUP_GAP;
    }
}

/// One footer group with its left edge at `x` and its text line at `y`.
pub(super) fn group_at(
    scene: &mut Scene,
    x: i32,
    y: i32,
    glyph: GestureGlyph,
    button: &str,
    word: &str,
) {
    scene.push(components::gesture_glyph(x, y + SLOT_DY, glyph, false));
    let mut x = x + GLYPH_SLOT + GLYPH_GAP;
    for text in [button, word] {
        let text_w = font::measure(Face::Label, text);
        scene.push(Item::line(
            x,
            y,
            text_w,
            Align::Left,
            Face::Label,
            text,
            false,
        ));
        x += text_w + WORD_GAP;
    }
}

/// The width of a footer group (the glyph, the button and the word).
pub(super) fn group_width(button: &str, word: &str) -> i32 {
    GLYPH_SLOT
        + GLYPH_GAP
        + font::measure(Face::Label, button)
        + WORD_GAP
        + font::measure(Face::Label, word)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Paint;
    use crate::strings::EN;
    use crate::test_support::{assert_valid, bounds, icons};
    use nota_core::time::LocalTime;

    fn at(month: u8, day: u8) -> LocalTime {
        LocalTime::new(2026, month, day, 14, 32, 0).expect("valid time")
    }

    fn view(now: Option<LocalTime>, battery_pct: Option<u8>, event: bool) -> StandbyView {
        StandbyView {
            battery_pct,
            now,
            next_event: event.then(|| NextEvent::Event {
                days_ahead: 0,
                minute: Some(16 * 60 + 30),
                title: "Dentist".to_string(),
            }),
            to_transcribe: 0,
            saver: false,
            timeline: Vec::new(),
        }
    }

    fn texts(scene: &Scene) -> Vec<(i32, i32, Face, String)> {
        scene
            .texts()
            .filter_map(|item| match item {
                Item::Text {
                    x, y, face, text, ..
                } => Some((*x, *y, *face, text.clone())),
                _ => None,
            })
            .collect()
    }

    fn text_of(scene: &Scene, face: Face) -> Vec<String> {
        texts(scene)
            .into_iter()
            .filter(|t| t.2 == face)
            .map(|t| t.3)
            .collect()
    }

    /// The screen without the field-test build's mark, whatever the build.
    fn plain(view: &StandbyView) -> Scene {
        standby_marked(view, &EN, "")
    }

    fn check(view: &StandbyView) -> Scene {
        let scene = plain(view);
        assert_valid(&scene);
        assert_eq!(scene.tone, Tone::Inverted);
        assert_eq!(
            scene.items.last(),
            Some(&Item::Invert {
                x: 0,
                y: 0,
                w: SCREEN,
                h: SCREEN
            }),
            "the whole frame is inverted last"
        );
        scene
    }

    #[test]
    fn the_date_pair_comes_from_format_and_the_top_line_names_the_state() {
        let scene = check(&view(Some(at(10, 22)), Some(82), true));
        let (day, weekday) = date_lines(Some(&at(10, 22)));
        assert_eq!(text_of(&scene, Face::DisplayXl), [day, weekday]);
        let labels = text_of(&scene, Face::Label);
        assert_eq!(labels[..2], ["STANDBY".to_string(), "80%".to_string()]);
    }

    #[test]
    fn the_percent_is_shown_in_steps_of_ten() {
        for (exact, shown) in [
            (0, "0%"),
            (4, "0%"),
            (5, "10%"),
            (94, "90%"),
            (95, "100%"),
            (100, "100%"),
        ] {
            let scene = check(&view(Some(at(10, 22)), Some(exact), false));
            assert_eq!(text_of(&scene, Face::Label)[1], shown, "{exact}");
        }
        let scene = check(&view(Some(at(10, 22)), None, false));
        assert_eq!(text_of(&scene, Face::Label)[0], "STANDBY");
        assert!(!text_of(&scene, Face::Label)
            .iter()
            .any(|t| t.ends_with('%')));
    }

    #[test]
    fn a_clock_that_is_not_set_shows_the_two_words() {
        let scene = check(&view(None, Some(82), false));
        assert_eq!(text_of(&scene, Face::DisplayXl), ["Clock", "not set"]);
    }

    #[test]
    fn without_a_reading_there_is_no_percent() {
        let scene = check(&view(Some(at(10, 22)), None, false));
        assert!(!text_of(&scene, Face::Label).iter().any(|t| t.contains('%')));
    }

    #[test]
    fn an_event_is_its_time_and_title_and_absent_without_one() {
        let with = check(&view(Some(at(10, 22)), Some(82), true));
        let labels = text_of(&with, Face::Label);
        assert!(labels.contains(&"16:30".to_string()), "{labels:?}");
        assert!(labels.contains(&"Dentist".to_string()), "{labels:?}");
        assert!(
            !labels.contains(&"TODO".to_string()),
            "real data is not marked"
        );
        assert!(icons(&with).is_empty(), "no bell before an event");
        let without = check(&view(Some(at(10, 22)), Some(82), false));
        let labels = text_of(&without, Face::Label);
        assert!(!labels.iter().any(|t| t == "16:30"), "{labels:?}");
    }

    #[test]
    fn a_reminder_has_a_bell_before_its_time() {
        let mut shown = view(Some(at(10, 22)), Some(82), false);
        shown.next_event = Some(NextEvent::Reminder {
            days_ahead: 0,
            minute: 14 * 60,
            title: "Call the dentist".to_string(),
        });
        let scene = check(&shown);
        let bell = icons(&scene);
        assert_eq!(bell.len(), 1, "{bell:?}");
        assert_eq!((bell[0].0, bell[0].2), (EDGE, Icon::TaskBell));
        let line = texts(&scene)
            .into_iter()
            .find(|t| t.3 == "14:00")
            .expect("the time");
        assert_eq!(
            line.0,
            EDGE + rows::MARK + BELL_GAP,
            "the time follows the bell"
        );
        assert!(text_of(&scene, Face::Label).contains(&"Call the dentist".to_string()));
    }

    #[test]
    fn the_queue_count_takes_the_next_event_line_and_stays_one_line() {
        for (count, text) in [
            (1, "1 TO TRANSCRIBE"),
            (12, "12 TO TRANSCRIBE"),
            (250, "99+ TO TRANSCRIBE"),
        ] {
            let mut counted = view(Some(at(10, 22)), Some(82), true);
            counted.to_transcribe = count;
            let scene = check(&counted);
            let labels = text_of(&scene, Face::Label);
            assert!(labels.contains(&text.to_string()), "{labels:?}");
            assert!(
                !labels.contains(&"Dentist".to_string()),
                "the next event gives way"
            );
            let line = texts(&scene)
                .into_iter()
                .find(|t| t.3 == text)
                .expect("the count");
            assert_eq!(line.0, EDGE);
            assert!(line.1 >= EVENT_Y && line.1 < FOOTER_Y);
            let width = font::measure(Face::Label, text);
            assert!(width <= SCREEN - 2 * EDGE, "{text} is {width} px");
        }
        let nothing = check(&view(Some(at(10, 22)), Some(82), false));
        assert!(!text_of(&nothing, Face::Label)
            .iter()
            .any(|t| t.contains("TRANSCRIBE")));
    }

    fn band_items(scene: &Scene) -> Vec<&Item> {
        scene
            .items
            .iter()
            .filter(|item| {
                let (_, y, _, h) = bounds(item);
                matches!(item, Item::Rect { .. }) && y >= BAND_Y && y + h <= BAND_Y + BAND_H
            })
            .collect()
    }

    fn span(start_h: u16, end_h: u16) -> nota_core::view::Span {
        nota_core::view::Span {
            start: start_h * 60,
            end: end_h * 60,
        }
    }

    #[test]
    fn the_band_is_todays_timeline_as_outlines_filled_with_paper() {
        let mut shown = view(Some(at(10, 22)), Some(82), false);
        let plain = check(&shown);
        assert!(
            matches!(
                band_items(&plain)[..],
                [Item::Rect {
                    paint: Paint::Dots,
                    ..
                }]
            ),
            "no timed event: the plain raster"
        );
        shown.timeline = vec![span(10, 11), span(15, 17)];
        let scene = check(&shown);
        let outlines: Vec<_> = band_items(&scene)
            .into_iter()
            .filter(|i| {
                matches!(
                    i,
                    Item::Rect {
                        paint: Paint::Paper,
                        outline: true,
                        ..
                    }
                )
            })
            .map(bounds)
            .collect();
        // 08 to 18 over the 188 px of the band: 10:00 to 11:00 and 15:00 to 17:00
        let x = |minute: i32| EDGE + (minute - 480) * (SCREEN - 2 * EDGE) / 600;
        assert_eq!(
            outlines,
            [
                (x(600), BAND_Y, x(660) - x(600), BAND_H),
                (x(900), BAND_Y, x(1020) - x(900), BAND_H)
            ]
        );
        assert!(
            !band_items(&scene).iter().any(|i| matches!(
                i,
                Item::Rect {
                    paint: Paint::Ink,
                    ..
                }
            )),
            "outlines, not solid blocks"
        );
    }

    #[test]
    fn the_timeline_never_touches_the_rest_of_the_screen() {
        let mut shown = view(Some(at(10, 22)), Some(82), true);
        let without = check(&shown);
        shown.timeline = vec![span(9, 10), span(9, 11), span(22, 24)];
        let with = check(&shown);
        let outside = |scene: &Scene| -> Vec<Item> {
            scene
                .items
                .iter()
                .filter(|i| !band_items(scene).contains(i))
                .cloned()
                .collect()
        };
        assert_eq!(outside(&with), outside(&without));
    }

    #[test]
    fn the_footer_reads_chord_home_then_long_a_rec_left_to_right() {
        let scene = check(&view(Some(at(10, 22)), Some(82), false));
        let mut footer: Vec<_> = texts(&scene)
            .into_iter()
            .filter(|t| t.1 == FOOTER_Y)
            .collect();
        footer.sort_by_key(|t| t.0);
        let words: Vec<_> = footer.iter().map(|t| t.3.as_str()).collect();
        assert_eq!(words, ["A+B", "HOME", "A", "REC"]);
        let glyphs: Vec<_> = scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Glyph { x, kind, .. } => Some((*x, *kind)),
                _ => None,
            })
            .collect();
        assert_eq!(glyphs.len(), 2);
        assert_eq!(glyphs[0].1, GestureGlyph::Short);
        assert_eq!(glyphs[1].1, GestureGlyph::Long);
        assert!(
            glyphs[0].0 < footer[0].0 && footer[1].0 < glyphs[1].0 && glyphs[1].0 < footer[2].0
        );
        let last = footer.last().expect("REC");
        assert!(last.0 + font::measure(Face::Label, &last.3) <= SCREEN - EDGE);
    }

    #[test]
    fn the_widest_date_and_the_longest_event_title_fit_without_a_cut() {
        for month in 1..=12 {
            for day in [1, 10, 30, 31] {
                let Some(now) = LocalTime::new(2026, month, day, 0, 0, 0) else {
                    continue;
                };
                let scene = check(&view(Some(now), Some(100), true));
                let (expected, _) = date_lines(Some(&now));
                assert_eq!(text_of(&scene, Face::DisplayXl)[0], expected);
            }
        }
        let mut long = view(Some(at(9, 30)), Some(100), true);
        long.next_event = Some(NextEvent::Event {
            days_ahead: 0,
            minute: Some(9 * 60),
            title: "A title far longer than the line of the standby screen".to_string(),
        });
        let scene = check(&long);
        assert!(text_of(&scene, Face::Label)
            .iter()
            .any(|t| t.ends_with(font::ELLIPSIS)));
    }

    #[test]
    fn nothing_but_the_inversion_covers_the_whole_frame() {
        let scene = check(&view(Some(at(10, 22)), Some(82), true));
        for item in &scene.items[..scene.items.len() - 1] {
            let (_, _, w, h) = bounds(item);
            assert!(w < SCREEN || h < SCREEN, "{item:?}");
        }
    }

    /// The mark is a box after `STANDBY` and nothing else moves; a product build
    /// passes none.
    #[test]
    fn the_field_mark_is_a_box_after_the_state_word_and_moves_nothing() {
        let shown = view(Some(at(10, 22)), Some(82), true);
        let plain = standby_marked(&shown, &EN, "");
        #[cfg(not(feature = "fieldlog"))]
        assert_eq!(plain, standby(&shown, &EN), "a product build draws no mark");
        for mark in ["FIELD", "FIELD+"] {
            let marked = standby_marked(&shown, &EN, mark);
            assert_valid(&marked);
            let texts = text_of(&marked, Face::Label);
            assert_eq!(texts[..3], ["STANDBY", mark, "80%"]);
            let end = EDGE + font::measure(Face::Label, "STANDBY");
            let chip = marked
                .items
                .iter()
                .find_map(|i| match i {
                    Item::Invert { x, w, .. } if *w < SCREEN => Some((*x, *w)),
                    _ => None,
                })
                .expect("the box");
            assert!(chip.0 >= end + 4, "{chip:?} clear of STANDBY");
            let right = EDGE + SCREEN - 2 * EDGE - font::measure(Face::Label, "80%");
            assert!(
                chip.0 + chip.1 + 8 <= right,
                "{chip:?} clear of the percent"
            );
            let rest = |scene: &Scene| -> Vec<Item> {
                scene
                    .items
                    .iter()
                    .filter(|i| !matches!(i, Item::Invert { w, .. } if *w < SCREEN))
                    .filter(|i| !matches!(i, Item::Text { text, .. } if text == mark))
                    .cloned()
                    .collect()
            };
            assert_eq!(rest(&marked), rest(&plain));
        }
    }

    #[test]
    fn the_same_view_always_gives_the_same_scene() {
        let v = view(Some(at(10, 22)), Some(82), true);
        assert_eq!(standby(&v, &EN), standby(&v, &EN));
    }

    #[test]
    fn the_percent_is_inverted_at_or_below_p_bat_warn_and_only_then() {
        let boxes = |pct: u8| {
            plain(&view(Some(at(10, 22)), Some(pct), false))
                .items
                .into_iter()
                .filter(|item| matches!(item, Item::Invert { w, .. } if *w < SCREEN))
                .collect::<Vec<_>>()
        };
        for pct in [0, 4, 5, 14] {
            assert_eq!(boxes(pct).len(), 1, "{pct} %");
        }
        for pct in [15, 20, 100] {
            assert!(boxes(pct).is_empty(), "{pct} %");
        }
        // the box is 2 px around the percent text, which ends at the right margin
        let Some(Item::Invert { x, w, .. }) = boxes(10).first().cloned() else {
            panic!("no box");
        };
        assert_eq!(x + w, SCREEN - EDGE + 2);
        let saver = StandbyView {
            saver: true,
            ..view(Some(at(10, 22)), Some(10), false)
        };
        let scene = plain(&saver);
        let word = scene
            .items
            .iter()
            .find_map(|item| match item {
                Item::Text { x, w, text, .. } if text == EN.caption_saver => Some(x + w),
                _ => None,
            })
            .expect("SAVER");
        assert!(x - word >= 4, "SAVER stays 4 px clear of the box");
    }
}

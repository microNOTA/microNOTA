// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo detail: under the shell, a LABEL line with the date and time (or the number) and the
//! length, the TITLE, a rule, the playback strip (the state's icon, the 10-segment position bar,
//! the elapsed time), the transcript's first BODY lines or the memo's state in words; last the
//! `DELETE` row in the status line's place. The cursor item (the strip or `DELETE`) is inverted. The header context is the memo number. The volume is not shown.
//! The summary has no block here: the summary view is its place. The chord's rail entry names the next view.

use nota_core::format::{fmt_duration, fmt_number, StatusWord};
use nota_core::nav::{self, DetailItem, LabelState, Screen};
use nota_core::params::P_TX_PREVIEW;
use nota_core::refresh::Tone;
use nota_core::transcribe::preview::preview;
use nota_core::view::{play_segments, MemoDetailView, PlayState, Preview};

use crate::components::{self, POSITION_H, POSITION_W};
use crate::font::{self, Face};
use crate::icons::Icon;
use crate::scene::{Align, Item, Scene};
use crate::shell::{self, HeaderRight, Rect, STATUS_Y};
use crate::strings::Strings;

const TOP_Y: i32 = 24;
const TITLE_Y: i32 = 36;
const RULE_Y: i32 = 58;
/// The playback strip: icon, bar, time on one line of `POSITION_H`.
const STRIP_Y: i32 = 62;
/// The transcript's first line (or the state's), under the strip.
const BLOCK_Y: i32 = 77;
const ICON_GAP: i32 = 4;
/// Width of the elapsed time box at the strip's right (`1:02:03` is 35 px).
const TIME_W: i32 = 36;
/// The `DELETE` row: a dotted rule, then the word in the status line's place; its cursor band
/// runs from the rule to the bottom edge.
const DELETE_RULE_Y: i32 = STATUS_Y - 3;
/// The `RETRY` row's height: its rule is this far above `DELETE`'s.
const RETRY_DY: i32 = 15;
/// The cursor band around the playback strip.
const STRIP_BAND_PAD: i32 = 2;

pub fn memo_detail(view: &MemoDetailView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let state = LabelState {
        playing: view.play == PlayState::Playing,
        detail_item: DetailItem::of(view.cursor, view.retry()),
        chord: view.chord,
        ..LabelState::default()
    };
    let labels = nav::labels(&Screen::MemoDetail, &state);
    let number = fmt_number(view.subject.id.number());
    let right = HeaderRight {
        context: &number,
        icon: view.web.map(shell::web_icon),
        battery: shell::battery_step(&view.battery),
        todo: false,
        glyph: view.glyph,
        update: false,
    };
    scene.extend(shell::frame(&labels, view.rail, &right, strings));
    let inner = shell::content_inner(view.rail);

    let when = view.subject.date_time().unwrap_or(number);
    scene.push(Item::line(
        inner.x,
        TOP_Y,
        inner.w,
        Align::Left,
        Face::Label,
        &when,
        false,
    ));
    scene.push(Item::line(
        inner.x,
        TOP_Y,
        inner.w,
        Align::Right,
        Face::Label,
        &fmt_duration(view.length_secs),
        false,
    ));
    scene.push(Item::line(
        inner.x,
        TITLE_Y,
        inner.w,
        Align::Left,
        Face::Title,
        &view.title,
        false,
    ));
    scene.push(Item::Rule {
        x: inner.x,
        y: RULE_Y,
        w: inner.w,
        thickness: 1,
        dotted: false,
    });
    strip(&mut scene, view, inner);
    preview_block(&mut scene, view, inner, strings);
    if view.retry() {
        retry_row(&mut scene, view, inner, strings);
    }
    delete_row(&mut scene, view, inner, strings);
    let content = shell::content_box(view.rail);
    if view.cursor == 0 {
        scene.push(Item::Invert {
            x: content.x,
            y: STRIP_Y - STRIP_BAND_PAD,
            w: content.w,
            h: POSITION_H + 2 * STRIP_BAND_PAD,
        });
    }
    scene
}

/// A set-aside memo's `RETRY`: a row above `DELETE`, built like it, a
/// dotted rule and the word in LABEL, and the cursor's band to `DELETE`'s rule.
fn retry_row(scene: &mut Scene, view: &MemoDetailView, inner: Rect, s: &Strings) {
    scene.push(Item::Rule {
        x: inner.x,
        y: DELETE_RULE_Y - RETRY_DY,
        w: inner.w,
        thickness: 1,
        dotted: true,
    });
    scene.push(Item::line(
        inner.x,
        STATUS_Y - RETRY_DY,
        inner.w,
        Align::Left,
        Face::Label,
        s.label_retry,
        false,
    ));
    if DetailItem::of(view.cursor, true) == DetailItem::Retry {
        let content = shell::content_box(view.rail);
        scene.push(Item::Invert {
            x: content.x,
            y: DELETE_RULE_Y - RETRY_DY + 1,
            w: content.w,
            h: RETRY_DY - 1,
        });
    }
}

/// The last cursor item: B long on it opens the delete dialog.
fn delete_row(scene: &mut Scene, view: &MemoDetailView, inner: Rect, s: &Strings) {
    scene.push(Item::Rule {
        x: inner.x,
        y: DELETE_RULE_Y,
        w: inner.w,
        thickness: 1,
        dotted: true,
    });
    scene.push(shell::status_line(view.rail, s.dialog_delete));
    if DetailItem::of(view.cursor, view.retry()) == DetailItem::Delete {
        let content = shell::content_box(view.rail);
        scene.push(Item::Invert {
            x: content.x,
            y: DELETE_RULE_Y + 1,
            w: content.w,
            h: crate::SCREEN - DELETE_RULE_Y - 1,
        });
    }
}

/// The icon is what B long does next: *pause* while it plays, *play* when stopped or paused.
fn state_icon(play: PlayState) -> Icon {
    match play {
        PlayState::Playing => Icon::Pause,
        PlayState::Paused | PlayState::Stopped => Icon::Play,
    }
}

fn strip(scene: &mut Scene, view: &MemoDetailView, inner: Rect) {
    let icon = state_icon(view.play);
    scene.push(Item::icon(inner.x, STRIP_Y, icon, false));
    let bar_x = inner.x + icon.size() + ICON_GAP;
    scene.extend(components::position_bar(
        bar_x,
        STRIP_Y,
        play_segments(view.elapsed_secs, view.length_secs),
        view.play,
    ));
    let time_y = shell::label_y_centred(STRIP_Y, POSITION_H);
    let time_x = inner.right() - TIME_W;
    debug_assert!(time_x >= bar_x + POSITION_W);
    scene.push(Item::line(
        time_x,
        time_y,
        TIME_W,
        Align::Right,
        Face::Label,
        &fmt_duration(view.elapsed_secs),
        false,
    ));
}

/// The transcript's first lines or the state in words, from `BLOCK_Y`, in BODY.
fn preview_block(scene: &mut Scene, view: &MemoDetailView, inner: Rect, s: &Strings) {
    let lines = match &view.preview {
        Preview::Text(excerpt) => preview(excerpt.as_str(), P_TX_PREVIEW, inner.w, |t| {
            font::measure(Face::Body, t)
        }),
        // a service's reason is one long word: it is cut with an ellipsis, not broken
        Preview::State(state) => s.status_lines(StatusWord::of(*state), inner.w, P_TX_PREVIEW),
        Preview::WillRetry(class) => {
            s.status_lines(StatusWord::WillRetry(*class), inner.w, P_TX_PREVIEW)
        }
        Preview::BatterySaver => s.status_lines(StatusWord::WaitingForSaver, inner.w, P_TX_PREVIEW),
        Preview::OrganiseFailed(reason) => {
            s.status_lines(StatusWord::organise(*reason), inner.w, P_TX_PREVIEW)
        }
    };
    let line_h = Face::Body.metrics().line_height;
    for (i, line) in lines.iter().enumerate() {
        scene.push(Item::line(
            inner.x,
            BLOCK_Y + line_h * i as i32,
            inner.w,
            Align::Left,
            Face::Body,
            line,
            false,
        ));
    }
}

#[cfg(test)]
mod tests {
    use nota_core::nav::Rail;
    use nota_core::time::{LocalTime, UnixSecs};
    use nota_core::tz::{unix_from_civil, UTC};
    use nota_core::view::Subject;
    use nota_core::web::WebIcon;
    use nota_core::{BatteryReading, RecordingId};

    use super::*;
    use crate::scene::Paint;
    use crate::strings::EN;
    use crate::test_support::{assert_header_only_change, assert_shell_rule, assert_valid, bounds};

    fn recorded_at() -> Option<UnixSecs> {
        let local = LocalTime::new(2026, 10, 22, 14, 32, 0).expect("valid time");
        Some(unix_from_civil(&local))
    }

    fn view(play: PlayState, elapsed_secs: u64, length_secs: u64) -> MemoDetailView {
        let subject = Subject {
            id: RecordingId::new(48).expect("valid id"),
            recorded_at: recorded_at(),
            tz: UTC,
        };
        MemoDetailView {
            title: subject.title(),
            subject,
            length_secs,
            play,
            elapsed_secs,
            cursor: 0,
            battery: BatteryReading::new(3900, 80).expect("reading"),
            web: None,
            rail: Rail::Expanded,
            glyph: Default::default(),
            preview: Default::default(),
            chord: Some(nota_core::nav::Label::Text),
        }
    }

    fn playing() -> MemoDetailView {
        view(PlayState::Playing, 75, 161)
    }

    fn check(view: &MemoDetailView) -> Scene {
        let scene = memo_detail(view, &EN);
        assert_valid(&scene);
        let state = LabelState {
            playing: view.play == PlayState::Playing,
            detail_item: DetailItem::of(view.cursor, view.retry()),
            chord: view.chord,
            ..LabelState::default()
        };
        let number = fmt_number(view.subject.id.number());
        let right = HeaderRight {
            context: &number,
            icon: view.web.map(shell::web_icon),
            battery: shell::battery_step(&view.battery),
            todo: false,
            glyph: view.glyph,
            update: false,
        };
        let labels = nav::labels(&Screen::MemoDetail, &state);
        let chrome = shell::frame(&labels, view.rail, &right, &EN);
        assert_shell_rule(&scene, &chrome, view.rail);
        scene
    }

    fn texts(scene: &Scene) -> Vec<(i32, i32, Face, String)> {
        scene
            .texts()
            .filter_map(|item| match item {
                Item::Text {
                    x, y, face, text, ..
                } if *y >= shell::HEADER_H && *x >= shell::content_inner(Rail::Slim).x => {
                    Some((*x, *y, *face, text.clone()))
                }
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

    fn icons(scene: &Scene) -> Vec<Icon> {
        scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Bitmap { icon, y, .. } if *y >= shell::HEADER_H => Some(*icon),
                _ => None,
            })
            .collect()
    }

    fn filled_segments(scene: &Scene) -> usize {
        scene
            .items
            .iter()
            .filter(|i| {
                matches!(
                    i,
                    Item::Rect {
                        y: STRIP_Y,
                        w: components::POSITION_SEGMENT_W,
                        paint: Paint::Ink,
                        outline: true,
                        ..
                    }
                )
            })
            .count()
    }

    fn hatched_segments(scene: &Scene) -> usize {
        scene
            .items
            .iter()
            .filter(|i| {
                matches!(
                    i,
                    Item::Rect {
                        y: STRIP_Y,
                        w: components::POSITION_SEGMENT_W,
                        paint: Paint::Hatch,
                        outline: true,
                        ..
                    }
                )
            })
            .count()
    }

    #[test]
    fn the_bar_is_ten_segments_and_a_segment_counts_once_its_share_is_over() {
        assert_eq!(
            components::PROGRESS_SEGMENTS,
            nota_core::view::PLAY_SEGMENTS
        );
        // a stopped bar is all empty, 30 % of 185 s (55 s) is two segments, 56 s three
        let stopped = check(&view(PlayState::Stopped, 0, 185));
        assert_eq!(
            (filled_segments(&stopped), hatched_segments(&stopped)),
            (0, 0)
        );
        let at_55 = check(&view(PlayState::Playing, 55, 185));
        assert_eq!((filled_segments(&at_55), hatched_segments(&at_55)), (2, 1));
        let at_56 = check(&view(PlayState::Playing, 56, 185));
        assert_eq!(filled_segments(&at_56), 3);
        let over = check(&view(PlayState::Playing, 400, 185));
        assert_eq!((filled_segments(&over), hatched_segments(&over)), (10, 0));
    }

    #[test]
    fn the_top_line_has_the_date_time_and_the_length_and_the_title_follows() {
        let scene = check(&playing());
        let labels = text_of(&scene, Face::Label);
        assert_eq!(
            labels[..2],
            ["Thu 22 Oct 14:32".to_string(), "02:41".to_string()]
        );
        assert_eq!(text_of(&scene, Face::Title), ["Memo 048"]);
        let header: Vec<_> = scene
            .texts()
            .filter_map(|i| match i {
                Item::Text { y, text, .. } if *y < shell::HEADER_H => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert!(header.contains(&"048".to_string()), "{header:?}");
        assert!(rail_words(&scene).contains(&"PAUSE".to_string()));
    }

    #[test]
    fn an_unknown_date_shows_the_number_instead() {
        let mut view = playing();
        view.subject.recorded_at = None;
        let scene = check(&view);
        assert_eq!(text_of(&scene, Face::Label)[0], "048");
    }

    #[test]
    fn the_strip_shows_the_next_action_the_position_and_the_elapsed_time() {
        // Pause while it plays, play when stopped or paused; the played
        // segments solid, the one being played hatched only while a playback runs or is paused in it
        for (play, icon, hatched) in [
            (PlayState::Playing, Icon::Pause, 1),
            (PlayState::Paused, Icon::Play, 1),
            (PlayState::Stopped, Icon::Play, 0),
        ] {
            let scene = check(&view(play, 75, 161));
            assert_eq!(icons(&scene), [icon]);
            assert_eq!(filled_segments(&scene), 4, "75 of 161 s is 46 %");
            assert_eq!(hatched_segments(&scene), hatched, "{play:?}");
            assert!(text_of(&scene, Face::Label).contains(&"01:15".to_string()));
        }
        let stopped = check(&view(PlayState::Stopped, 0, 161));
        assert_eq!(
            (filled_segments(&stopped), hatched_segments(&stopped)),
            (0, 0)
        );
        assert_eq!(text_of(&stopped, Face::Label)[2], "00:00");
        let started = check(&view(PlayState::Playing, 0, 161));
        assert_eq!(
            (filled_segments(&started), hatched_segments(&started)),
            (0, 1)
        );
        for play in [PlayState::Paused, PlayState::Stopped, PlayState::Playing] {
            let end = check(&view(play, 161, 161));
            assert_eq!(
                (filled_segments(&end), hatched_segments(&end)),
                (10, 0),
                "{play:?}"
            );
        }
        assert!(rail_words(&stopped).contains(&"PLAY".to_string()));
    }

    fn set_aside() -> MemoDetailView {
        use nota_core::transcribe::answer::{Class, NetKind};
        use nota_core::transcribe::state::{MemoState, Reason};
        let reason = Reason::Transient(Class::Net(NetKind::Timeout));
        MemoDetailView {
            preview: Preview::State(MemoState::SetAside(reason)),
            ..view(PlayState::Stopped, 0, 185)
        }
    }

    /// The cursor's bands: the inverted boxes below the header.
    fn band_spans(scene: &Scene) -> Vec<(i32, i32)> {
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Invert { y, h, .. } if *y >= shell::HEADER_H => Some((*y, *h)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_set_aside_memo_has_two_state_lines_and_a_retry_row_above_delete() {
        let scene = check(&set_aside());
        assert_eq!(
            text_of(&scene, Face::Body),
            ["Set aside", "No answer in time"]
        );
        let labels = text_of(&scene, Face::Label);
        let retry = labels.iter().position(|t| t == "RETRY");
        let delete = labels.iter().position(|t| t == "DELETE");
        assert!(retry.is_some() && retry < delete, "{labels:?}");
        let plain = check(&view(PlayState::Stopped, 0, 185));
        assert!(!text_of(&plain, Face::Label).contains(&"RETRY".to_string()));
    }

    #[test]
    fn the_cursor_walks_play_retry_delete_with_one_band_each() {
        let mut shown = set_aside();
        let strip = (STRIP_Y - STRIP_BAND_PAD, POSITION_H + 2 * STRIP_BAND_PAD);
        let retry = (DELETE_RULE_Y - RETRY_DY + 1, RETRY_DY - 1);
        let delete = (DELETE_RULE_Y + 1, crate::SCREEN - DELETE_RULE_Y - 1);
        for (cursor, band, word) in [(0, strip, "PLAY"), (1, retry, "RETRY"), (2, delete, "DEL")] {
            shown.cursor = cursor;
            let scene = check(&shown);
            assert_eq!(band_spans(&scene), [band], "cursor {cursor}");
            assert!(rail_words(&scene).contains(&word.to_string()), "{word}");
        }
    }

    /// The B words of the expanded rail.
    fn rail_words(scene: &Scene) -> Vec<String> {
        scene
            .texts()
            .filter_map(|i| match i {
                Item::Text { x, y, text, .. } if *x < shell::RAIL_W && *y >= shell::HEADER_H => {
                    Some(text.clone())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn an_hour_long_memo_fits_the_strip_and_the_top_line() {
        let scene = check(&view(PlayState::Playing, 3725, 7384));
        let labels = text_of(&scene, Face::Label);
        assert!(labels.contains(&"2:03:04".to_string()), "{labels:?}");
        assert!(labels.contains(&"1:02:05".to_string()), "{labels:?}");
        assert_eq!(filled_segments(&scene), 5);
        check(&view(PlayState::Playing, 359_999, 359_999));
    }

    #[test]
    fn a_long_title_is_cut_with_an_ellipsis() {
        let mut view = playing();
        view.title = "A memo title far longer than the column".to_string();
        let scene = check(&view);
        assert!(text_of(&scene, Face::Title)[0].ends_with(font::ELLIPSIS));
    }

    fn bands(scene: &Scene) -> Vec<(i32, i32, i32, i32)> {
        scene
            .items
            .iter()
            .filter(|i| matches!(i, Item::Invert { .. }) && bounds(i).1 >= shell::HEADER_H)
            .map(bounds)
            .collect()
    }

    /// There is no summary block; the preview is the only text under the strip.
    #[test]
    fn the_memo_detail_has_no_summary_block() {
        let scene = check(&playing());
        assert_eq!(text_of(&scene, Face::Body), ["Not transcribed"]);
        assert!(!text_of(&scene, Face::Label).contains(&"TODO".to_string()));
        assert!(!scene.items.iter().any(|i| matches!(i, Item::Pill { .. })));
        assert!(!scene
            .items
            .iter()
            .any(|i| matches!(i, Item::Rect { w: 4, h: 4, .. })));
    }

    /// The short chord's rail entry names the view it leads to.
    #[test]
    fn the_chord_entry_names_the_next_view_and_is_absent_without_one() {
        let with = check(&playing());
        let mut bare = playing();
        bare.chord = None;
        let without = check(&bare);
        assert!(with.items.len() > without.items.len());
        assert!(rail_words(&with).contains(&"TEXT".to_string()));
        assert!(!rail_words(&without).contains(&"TEXT".to_string()));
    }

    #[test]
    fn the_cursor_inverts_its_item_and_only_that_one() {
        let content = shell::content_box(Rail::Expanded);
        // 0: the playback strip
        let scene = check(&playing());
        let strip = bands(&scene);
        assert_eq!(strip.len(), 1);
        assert_eq!((strip[0].0, strip[0].2), (content.x, content.w));
        assert!(strip[0].1 <= STRIP_Y && strip[0].1 + strip[0].3 >= STRIP_Y + POSITION_H);
        // 1: DELETE
        let mut view = playing();
        view.cursor = 1;
        let scene = check(&view);
        let found = bands(&scene);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1 + found[0].3, crate::SCREEN);
        assert!(text_of(&scene, Face::Label).contains(&EN.dialog_delete.to_string()));
    }

    #[test]
    fn a_change_of_the_web_icon_or_the_battery_changes_the_header_only() {
        let with = |web, percent: Option<u8>| {
            let mut view = playing();
            view.web = web;
            view.battery = percent
                .and_then(|p| BatteryReading::new(3900, p))
                .unwrap_or_else(BatteryReading::none);
            memo_detail(&view, &EN)
        };
        let off = with(None, Some(80));
        for web in [WebIcon::Web, WebIcon::Hotspot] {
            assert_header_only_change(&off, &with(Some(web), Some(80)));
        }
        assert_header_only_change(&off, &with(None, Some(10)));
        assert_header_only_change(&off, &with(None, None));
    }

    #[test]
    fn every_state_is_valid_at_both_rail_widths() {
        for rail in [Rail::Expanded, Rail::Slim] {
            for play in [PlayState::Playing, PlayState::Paused, PlayState::Stopped] {
                for cursor in [0, 1] {
                    let mut v = view(play, 3725, 7384);
                    v.rail = rail;
                    v.cursor = cursor;
                    check(&v);
                }
            }
        }
    }

    const LONG: &str = "Okay so for the sprint review on Thursday we need the demo build on the \
        board by noon, Ana takes the slides and I will write up the open questions about the \
        battery numbers.";

    fn with_preview(preview: Preview) -> MemoDetailView {
        let mut view = playing();
        view.preview = preview;
        view
    }

    #[test]
    fn a_transcript_shows_its_first_lines_with_an_ellipsis() {
        let text = Preview::Text(nota_core::transcribe::preview::Excerpt::new(LONG));
        let scene = check(&with_preview(text));
        let body = text_of(&scene, Face::Body);
        assert!(body[0].starts_with("Okay so for"), "{body:?}");
        assert!(
            body[2].ends_with(font::ELLIPSIS),
            "the third line is cut: {body:?}"
        );
        let inner = shell::content_inner(Rail::Expanded);
        let lines = texts(&scene)
            .into_iter()
            .filter(|t| t.2 == Face::Body && t.0 == inner.x && t.1 < BLOCK_Y + 3 * 16)
            .count();
        assert_eq!(lines, 3, "{body:?}");
    }

    #[test]
    fn the_state_in_words_stands_where_the_transcript_would() {
        use nota_core::transcribe::state::{MemoState, Reason};
        for (state, word) in [
            (MemoState::NotQueued, "Not transcribed"),
            (MemoState::Queued, "Waiting for Wi-Fi"),
            (MemoState::Working, "Transcribing"),
            (MemoState::NoSpeech, "No speech"),
            (
                MemoState::Failed(Reason::RejectedAudio),
                "Failed: Rejected audio",
            ),
        ] {
            let scene = check(&with_preview(Preview::State(state)));
            let first = texts(&scene)
                .into_iter()
                .find(|t| t.2 == Face::Body)
                .expect("a body line");
            assert!(word.starts_with(&first.3), "{word}: {}", first.3);
            assert_eq!(first.1, BLOCK_Y, "{word}");
        }
    }

    #[test]
    fn the_same_view_always_gives_the_same_scene() {
        assert_eq!(memo_detail(&playing(), &EN), memo_detail(&playing(), &EN));
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo list: under
//! the shell, 27 px rows from `ROWS_TOP`, each with a LABEL line (the short number left in a
//! fixed column, the length right, the date and time between them; a hatched square before the
//! length while a memo is processed or waits for transcription, the *failed* and *no speech*
//! marks in its place) and a ROW title line; a dotted rule under every row but the cursor row, which is
//! inverted; the scroll indicator when the list is longer than the page. The header context is
//! the position `n/N`. The empty list says `No memos yet` (no hint: a memo is recorded from Home); a
//! missing card `No memory card`.
//!
//! A page holds the weekday in its dates only when every row of the page has room for it
//! (an hour-long length takes the room), so that the rows of one page line up. The number is cut
//! to `..27` from 1 000 on, so the weekday survives on every page with ordinary
//! lengths.

use nota_core::format::{fmt_date_time, fmt_day_time, fmt_duration, fmt_number_short, fmt_ratio};
use nota_core::nav::{self, LabelState, Screen};
use nota_core::refresh::Tone;
use nota_core::view::{Mark, MemoRow, MemosKind, MemosView};

use crate::components;
use crate::font::{self, Face};
use crate::icons::Icon;
use crate::scene::{Align, Item, Paint, Scene};
use crate::shell::{self, HeaderRight, Rect, ROWS_TOP};
use crate::strings::Strings;

/// Height of a two-line row (six rows fill the screen); the rule is
/// its last pixel row.
pub const ROW_H: i32 = 27;
/// The LABEL line and the ROW title line below the row's top (the M1 gallery's rows).
const LABEL_DY: i32 = 2;
const TITLE_DY: i32 = 12;
const RULE_DY: i32 = ROW_H - 1;
/// Space between the number, the date and the length.
const GAP: i32 = 5;
/// The square before the length: hatched for a processing or queued memo, the failed and no
/// speech marks (7 px icons in its place), on the LABEL line's capitals.
const SQUARE: i32 = 7;
const SQUARE_DY: i32 = LABEL_DY + 3;
const SQUARE_GAP: i32 = 3;
/// The empty and no-card states: the TITLE line.
const STATE_TITLE_Y: i32 = 80;

pub fn memos(view: &MemosView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let state = LabelState {
        list_empty: view.kind != MemosKind::Normal,
        ..LabelState::default()
    };
    let labels = nav::labels(&Screen::Memos, &state);
    let context = view
        .position
        .map(|(n, total)| fmt_ratio(n as u32, total as u32))
        .unwrap_or_default();
    let right = HeaderRight {
        context: &context,
        icon: view.header.web.map(shell::web_icon),
        battery: shell::battery_step(&view.header.battery),
        todo: false,
        glyph: view.header.glyph,
        update: false,
    };
    scene.extend(shell::frame(&labels, view.rail, &right, strings));
    match view.kind {
        MemosKind::Normal => rows(&mut scene, view, strings),
        MemosKind::Empty => {
            let inner = shell::content_inner(view.rail);
            scene.push(title(inner, strings.memos_empty));
        }
        MemosKind::NoCard => {
            scene.push(title(
                shell::content_inner(view.rail),
                strings.no_card_title,
            ));
        }
    }
    scene
}

fn title(inner: Rect, text: &str) -> Item {
    Item::line(
        inner.x,
        STATE_TITLE_Y,
        inner.w,
        Align::Center,
        Face::Title,
        text,
        false,
    )
}

/// The width of the number column: the widest short number, so that the dates of a page line up.
fn number_col_w() -> i32 {
    [999, 1000]
        .into_iter()
        .map(|n| font::measure(Face::Label, &fmt_number_short(n)))
        .max()
        .unwrap_or(0)
}

/// The length column of a row: the duration, or the placeholder while the metadata loads.
fn length_text(row: &MemoRow, strings: &Strings) -> String {
    row.meta.map_or_else(
        || strings.length_unknown.to_string(),
        |m| fmt_duration(m.length_secs()),
    )
}

/// The date column of a row, with or without the weekday; `None` when the clock was not set at
/// the capture or the metadata is not loaded (the number identifies the memo).
fn date_text(row: &MemoRow, view: &MemosView, weekday: bool) -> Option<String> {
    let recorded_at = row.meta.and_then(|m| m.recorded_at());
    let local = nota_core::format::recorded_local(recorded_at, &view.tz)?;
    Some(if weekday {
        fmt_date_time(&local)
    } else {
        fmt_day_time(&local)
    })
}

/// Whether the LABEL line of `row` holds its three parts with `weekday` in the date.
fn fits(row: &MemoRow, view: &MemosView, width: i32, weekday: bool, strings: &Strings) -> bool {
    let Some(date) = date_text(row, view, weekday) else {
        return true;
    };
    let length = font::measure(Face::Label, &length_text(row, strings));
    let square = if has_square(row) {
        SQUARE + SQUARE_GAP
    } else {
        0
    };
    number_col_w() + GAP + font::measure(Face::Label, &date) + GAP + square + length <= width
}

fn rows(scene: &mut Scene, view: &MemosView, strings: &Strings) {
    let content = shell::content_box(view.rail);
    let inner = shell::content_inner(view.rail);
    let weekday = view
        .rows
        .iter()
        .all(|row| fits(row, view, inner.w, true, strings));
    let mut cursor_band = None;
    for (index, row) in view.rows.iter().enumerate() {
        let y = ROWS_TOP + ROW_H * index as i32;
        label_line(scene, view, row, inner, y + LABEL_DY, weekday, strings);
        scene.push(Item::title(
            inner.x,
            y + TITLE_DY,
            inner.w,
            Face::Row,
            &row.title,
            view.cursor == Some(index),
        ));
        if view.cursor == Some(index) {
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
    if let (Some((position, total)), Some(cursor)) = (view.position, view.cursor) {
        let first = position.saturating_sub(1).saturating_sub(cursor);
        scene.extend(components::scroll_indicator(first, view.rows.len(), total));
    }
    if view.more_below && !view.rows.is_empty() {
        let last = ROWS_TOP + ROW_H * (view.rows.len() as i32 - 1);
        shell::next_row_hint(scene, inner, (last, ROW_H), ROW_H);
    }
    scene.extend(cursor_band);
}

/// Whether the row has a square before its length: the placeholder's processing flag, or a
/// real transcription state worth showing (*queued*, *working*, *failed*, *no speech*).
fn has_square(row: &MemoRow) -> bool {
    row.processing || row.mark != Mark::None
}

/// The square at (`x`, `y`): the failed and no speech icons, else the hatched square of a memo
/// that is waiting or being worked on.
fn mark_item(row: &MemoRow, x: i32, y: i32) -> Item {
    match row.mark {
        Mark::Failed => Item::icon(x, y, Icon::MarkFailed, false),
        Mark::NoSpeech => Item::icon(x, y, Icon::MarkNoSpeech, false),
        Mark::SetAside => Item::icon(x, y, Icon::MarkSetAside, false),
        Mark::None | Mark::Pending => Item::Rect {
            x,
            y,
            w: SQUARE,
            h: SQUARE,
            paint: Paint::Hatch,
            outline: true,
        },
    }
}

/// The number left, the length right, the processing square before it, the date between.
fn label_line(
    scene: &mut Scene,
    view: &MemosView,
    row: &MemoRow,
    inner: Rect,
    y: i32,
    weekday: bool,
    strings: &Strings,
) {
    let number = fmt_number_short(row.id.number());
    let number_w = number_col_w();
    scene.push(Item::line(
        inner.x,
        y,
        number_w,
        Align::Left,
        Face::Label,
        &number,
        false,
    ));
    let length = length_text(row, strings);
    let length_w = font::measure(Face::Label, &length);
    let mut right = inner.right() - length_w;
    scene.push(Item::line(
        right,
        y,
        length_w,
        Align::Right,
        Face::Label,
        &length,
        false,
    ));
    right -= GAP;
    if has_square(row) {
        right -= SQUARE;
        scene.push(mark_item(row, right, y - LABEL_DY + SQUARE_DY));
        right -= SQUARE_GAP;
    }
    if let Some(date) = date_text(row, view, weekday) {
        let x = inner.x + number_w + GAP;
        if right > x {
            scene.push(Item::line(
                x,
                y,
                right - x,
                Align::Left,
                Face::Label,
                &date,
                false,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use nota_core::nav::Rail;
    use nota_core::time::{LocalTime, UnixSecs};
    use nota_core::tz::{unix_from_civil, UTC};
    use nota_core::view::ListHeader;
    use nota_core::web::WebIcon;
    use nota_core::{BatteryReading, ListModel, Meta, RecordingId, Select};

    use super::*;
    use crate::strings::EN;
    use crate::test_support::{
        assert_header_only_change, assert_shell_rule, assert_valid, bounds, hint_blocks,
    };

    fn id(n: u32) -> RecordingId {
        RecordingId::new(n).expect("valid id")
    }

    fn at(day: u8, hour: u8, minute: u8) -> UnixSecs {
        let local = LocalTime::new(2026, 10, day, hour, minute, 0).expect("valid time");
        unix_from_civil(&local)
    }

    fn header(percent: Option<u8>) -> ListHeader {
        ListHeader {
            battery: percent
                .and_then(|p| BatteryReading::new(3900, p))
                .unwrap_or_else(BatteryReading::none),
            web: None,
            glyph: Default::default(),
        }
    }

    /// `total` memos, number `selected` on the cursor, `secs` seconds each; row `n` of October
    /// `n % 28 + 1`, number 8 without a date, metadata only when `with_meta`.
    fn list(total: u32, selected: u32, secs: u64, with_meta: bool) -> MemosView {
        let mut model = ListModel::new();
        model.load((1..=total).map(id), Select::Id(id(selected)));
        if with_meta {
            for n in 1..=total {
                let recorded_at = (n != 8).then(|| at((n % 28 + 1) as u8, 14, (n % 60) as u8));
                let meta = Meta::new(id(n), 44 + 32_000 * secs, recorded_at);
                model.insert_meta(meta.expect("meta"));
            }
        }
        MemosView::from_model(
            MemosKind::Normal,
            &model,
            header(Some(80)),
            Rail::Expanded,
            UTC,
        )
    }

    fn twelve() -> MemosView {
        list(12, 7, 161, true)
    }

    #[test]
    fn a_cut_title_under_the_cursor_is_a_marquee_and_the_others_are_cut_lines() {
        let mut view = twelve();
        let cursor = view.cursor.expect("a cursor row");
        let long = "Take the old television set to the tip";
        for row in &mut view.rows {
            row.title = long.to_string();
        }
        let scene = memos(&view, &EN);
        let marquees: Vec<_> = scene
            .items
            .iter()
            .filter(|i| matches!(i, Item::Marquee { .. }))
            .collect();
        assert_eq!(marquees.len(), 1, "one row scrolls");
        let Some(Item::Marquee { y, text, .. }) = marquees.first() else {
            unreachable!("counted above")
        };
        assert_eq!(text, long, "the whole title");
        assert_eq!(*y, ROWS_TOP + ROW_H * cursor as i32 + TITLE_DY);
        let cut = crate::cut(&nota_core::ViewModel::Memos(view)).expect("a cut");
        assert!(cut.text > cut.area);
    }

    fn check(view: &MemosView) -> Scene {
        let scene = memos(view, &EN);
        assert_valid(&scene);
        let state = LabelState {
            list_empty: view.kind != MemosKind::Normal,
            ..LabelState::default()
        };
        let context = view
            .position
            .map(|(n, t)| fmt_ratio(n as u32, t as u32))
            .unwrap_or_default();
        let right = HeaderRight {
            context: &context,
            icon: view.header.web.map(shell::web_icon),
            battery: shell::battery_step(&view.header.battery),
            todo: false,
            glyph: view.header.glyph,
            update: false,
        };
        let chrome = shell::frame(&nav::labels(&Screen::Memos, &state), view.rail, &right, &EN);
        assert_shell_rule(&scene, &chrome, view.rail);
        scene
    }

    /// The content texts as (x, y, face, text), in drawing order.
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

    /// The texts of row `row`, left to right then top to bottom.
    fn row_texts(scene: &Scene, row: usize) -> Vec<String> {
        let y = ROWS_TOP + ROW_H * row as i32;
        let mut in_row: Vec<_> = texts(scene)
            .into_iter()
            .filter(|t| t.1 >= y && t.1 < y + ROW_H)
            .collect();
        in_row.sort_by_key(|t| (t.1, t.0));
        in_row.into_iter().map(|t| t.3).collect()
    }

    #[test]
    fn rows_sit_on_the_27_px_grid_with_number_date_length_and_title() {
        let scene = check(&twelve());
        // the sixth row, Mon 05 Oct, is two pixels too wide with its weekday: the page drops it
        assert_eq!(
            row_texts(&scene, 0),
            ["009", "10 Oct 14:09", "02:41", "Memo 009"]
        );
        assert_eq!(
            row_texts(&scene, 1),
            ["008", "02:41", "Memo 008"],
            "no date when the clock was not set at the capture"
        );
        let all = texts(&scene);
        let rows: Vec<_> = all.iter().filter(|t| t.2 == Face::Row).collect();
        assert_eq!(rows.len(), 6);
        for (i, row) in rows.iter().enumerate() {
            assert_eq!(row.1, ROWS_TOP + ROW_H * i as i32 + TITLE_DY);
        }
        let inner = shell::content_inner(Rail::Expanded);
        let length = all.iter().find(|t| t.3 == "02:41").expect("length");
        assert_eq!(
            length.0 + font::measure(Face::Label, "02:41"),
            inner.right()
        );
    }

    #[test]
    fn the_cursor_row_is_inverted_over_the_content_box_and_has_no_rule() {
        let scene = check(&twelve());
        let content = shell::content_box(Rail::Expanded);
        let cursor_y = ROWS_TOP + ROW_H * 2;
        let bands: Vec<_> = scene
            .items
            .iter()
            .filter(|i| matches!(i, Item::Invert { .. }))
            .filter(|i| bounds(i).1 >= shell::HEADER_H)
            .collect();
        assert_eq!(
            bands,
            [&Item::Invert {
                x: content.x,
                y: cursor_y,
                w: content.w,
                h: RULE_DY
            }]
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
        assert!(!rules.contains(&(cursor_y + RULE_DY)));
        assert_eq!(scene.items.last(), Some(bands[0]), "the band is drawn last");
    }

    #[test]
    fn the_position_is_the_header_context_and_the_scroll_indicator_follows_it() {
        let scene = check(&twelve());
        let header: Vec<_> = scene
            .texts()
            .filter_map(|i| match i {
                Item::Text { y, text, .. } if *y < shell::HEADER_H => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert!(header.contains(&"6/12".to_string()), "{header:?}");
        let expected = components::scroll_indicator(3, 6, 12);
        assert!(expected.iter().all(|i| scene.items.contains(i)));
        let three = check(&list(3, 2, 61, true));
        assert!(
            !three
                .items
                .iter()
                .any(|i| matches!(i, Item::VRule { dotted: true, .. })),
            "no indicator when every row is visible"
        );
    }

    #[test]
    fn a_page_drops_the_weekday_when_one_of_its_rows_needs_the_room() {
        let scene = check(&list(1000, 998, 61, true));
        assert_eq!(
            row_texts(&scene, 0)[1],
            "Wed 21 Oct 14:40",
            "four-digit numbers are cut to ..27 and keep the weekday"
        );
        let hour_long = check(&list(12, 7, 3725, true));
        assert_eq!(row_texts(&hour_long, 0)[1], "10 Oct 14:09");
        assert_eq!(row_texts(&hour_long, 0)[2], "1:02:05");
        let widest = {
            let mut model = ListModel::new();
            let ids = (RecordingId::MAX - 4..=RecordingId::MAX).filter_map(RecordingId::new);
            model.load(ids, Select::First);
            for n in RecordingId::MAX - 4..=RecordingId::MAX {
                let meta = Meta::new(id(n), 44 + 32_000 * 359_999, Some(at(3, 23, 59)));
                model.insert_meta(meta.expect("meta"));
            }
            MemosView::from_model(MemosKind::Normal, &model, header(None), Rail::Expanded, UTC)
        };
        let scene = check(&widest);
        let row = row_texts(&scene, 0);
        assert_eq!(row[0], "..99");
        assert_eq!(row[2], "99:59:59");
        assert_eq!(
            row[1], "03 Oct 23:59",
            "the widest row loses the weekday, not the time"
        );
    }

    #[test]
    fn a_processing_memo_has_the_hatched_square_before_its_length() {
        let mut view = twelve();
        view.rows[1].processing = true;
        let scene = check(&view);
        let y = ROWS_TOP + ROW_H + SQUARE_DY;
        let squares: Vec<_> = scene
            .items
            .iter()
            .filter(|i| {
                matches!(
                    i,
                    Item::Rect {
                        paint: Paint::Hatch,
                        outline: true,
                        ..
                    }
                )
            })
            .collect();
        assert_eq!(squares.len(), 1);
        let (x, sy, w, h) = bounds(squares[0]);
        assert_eq!((sy, w, h), (y, SQUARE, SQUARE));
        let length_x =
            shell::content_inner(Rail::Expanded).right() - font::measure(Face::Label, "02:41");
        assert_eq!(x + SQUARE + GAP, length_x);
        assert_eq!(row_texts(&scene, 1), ["008", "02:41", "Memo 008"]);
    }

    #[test]
    fn each_transcription_mark_stands_where_the_square_stands() {
        use nota_core::view::Mark;
        let hatched = |scene: &Scene| {
            scene
                .items
                .iter()
                .filter(|i| {
                    matches!(
                        i,
                        Item::Rect {
                            paint: Paint::Hatch,
                            outline: true,
                            ..
                        }
                    )
                })
                .map(bounds)
                .collect::<Vec<_>>()
        };
        let icon = |scene: &Scene, wanted: Icon| {
            scene
                .items
                .iter()
                .filter(|i| matches!(i, Item::Bitmap { icon, .. } if *icon == wanted))
                .map(bounds)
                .collect::<Vec<_>>()
        };
        let mut view = twelve();
        view.rows[0].mark = Mark::Pending;
        view.rows[1].mark = Mark::Failed;
        view.rows[2].mark = Mark::NoSpeech;
        view.rows[3].mark = Mark::None;
        let scene = check(&view);
        let at = |row: i32| (ROWS_TOP + ROW_H * row + SQUARE_DY, SQUARE, SQUARE);
        let found = |bounds: Vec<(i32, i32, i32, i32)>| -> Vec<(i32, i32, i32)> {
            bounds.into_iter().map(|(_, y, w, h)| (y, w, h)).collect()
        };
        assert_eq!(found(hatched(&scene)), [at(0)]);
        assert_eq!(found(icon(&scene, Icon::MarkFailed)), [at(1)]);
        assert_eq!(found(icon(&scene, Icon::MarkNoSpeech)), [at(2)]);
        let length_x =
            shell::content_inner(Rail::Expanded).right() - font::measure(Face::Label, "02:41");
        for (row, wanted) in [(1, Icon::MarkFailed), (2, Icon::MarkNoSpeech)] {
            let (x, ..) = icon(&scene, wanted)[0];
            assert_eq!(
                x + SQUARE + GAP,
                length_x,
                "row {row} keeps the length where it was"
            );
        }
    }

    #[test]
    fn rows_without_metadata_show_the_number_the_placeholder_and_the_title() {
        let scene = check(&list(12, 7, 61, false));
        assert_eq!(row_texts(&scene, 0), ["009", "--:--", "Memo 009"]);
    }

    #[test]
    fn an_empty_list_names_itself_and_offers_no_recording() {
        let view = MemosView::from_model(
            MemosKind::Empty,
            &ListModel::new(),
            header(Some(80)),
            Rail::Expanded,
            UTC,
        );
        let scene = check(&view);
        let content = texts(&scene);
        assert_eq!(content.len(), 1, "the title and no hint");
        assert_eq!(content[0].3, "No memos yet");
        assert_eq!(content[0].2, Face::Title);
        assert!(
            !scene
                .items
                .iter()
                .any(|i| matches!(i, Item::Glyph { .. }) && bounds(i).0 >= shell::RAIL_W),
            "no glyph in the content column"
        );
        assert!(
            !scene
                .items
                .iter()
                .any(|i| matches!(i, Item::Invert { .. } if bounds(i).1 >= shell::HEADER_H)),
            "no cursor band"
        );
    }

    #[test]
    fn a_missing_card_says_so_and_nothing_else() {
        let view = MemosView::from_model(
            MemosKind::NoCard,
            &ListModel::new(),
            header(Some(80)),
            Rail::Slim,
            UTC,
        );
        let scene = check(&view);
        let content = texts(&scene);
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].3, "No memory card");
    }

    /// The icon or the battery changing changes the header only.
    #[test]
    fn showing_or_removing_the_web_icon_changes_the_header_only() {
        for kind in [MemosKind::Normal, MemosKind::Empty, MemosKind::NoCard] {
            let scene = |web, percent| {
                let mut header = header(percent);
                header.web = web;
                let mut model = ListModel::new();
                model.load((1..=3).map(id), Select::First);
                memos(
                    &MemosView::from_model(kind, &model, header, Rail::Expanded, UTC),
                    &EN,
                )
            };
            let off = scene(None, Some(80));
            for web in [WebIcon::Web, WebIcon::Hotspot] {
                assert_header_only_change(&off, &scene(Some(web), Some(80)));
            }
            assert_header_only_change(
                &scene(Some(WebIcon::Web), Some(80)),
                &scene(Some(WebIcon::Hotspot), Some(80)),
            );
            assert_header_only_change(&off, &scene(None, Some(20)));
            assert_header_only_change(&off, &scene(None, None));
        }
    }

    #[test]
    fn every_state_is_valid_at_both_rail_widths() {
        for rail in [Rail::Expanded, Rail::Slim] {
            for (total, selected, secs) in
                [(1, 1, 5), (12, 12, 161), (12, 1, 161), (1000, 500, 3725)]
            {
                let mut view = list(total, selected, secs, true);
                view.rail = rail;
                check(&view);
            }
        }
    }

    #[test]
    fn the_same_view_always_gives_the_same_scene() {
        assert_eq!(memos(&twelve(), &EN), memos(&twelve(), &EN));
    }

    #[test]
    fn a_list_longer_than_its_rows_hints_the_next_row_and_one_that_fits_does_not() {
        let blocks = hint_blocks(&check(&list(12, 7, 161, true)));
        assert_eq!(blocks.len(), 3, "the number, the date and the length");
        assert!(blocks.iter().all(|&(_, y, _, _)| y >= ROWS_TOP + 6 * ROW_H));
        assert!(
            hint_blocks(&check(&list(6, 3, 161, true))).is_empty(),
            "six fit"
        );
        assert!(
            hint_blocks(&check(&list(12, 1, 161, true))).is_empty(),
            "the end"
        );
        assert!(!list(7, 7, 161, true).rows.is_empty());
        assert!(
            !hint_blocks(&check(&list(7, 7, 161, true))).is_empty(),
            "one more"
        );
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The workbench: the memo detail of a memo with a result. The top (date, length, the generated title,
//! the playback strip) is the memo detail's, then the pills (`3 TASKS`, `2 EVENTS`, `3 EDITS`,
//! 3 px padded, equal gaps, a lone one at the column's left edge), one panel and the `DELETE` row. The pill the cursor is in
//! (or whose item it is on) is filled; the panel rows are 18 px with a dotted rule and the
//! cursor's row inverted; the summary and the preview keep the memo detail's BODY look. The title
//! is one TITLE line when it fits, else two ROW lines. A pill with no items is not drawn.

use nota_core::agenda::model::ChangeKind;
use nota_core::agenda::screens::window_of;
use nota_core::format::{fmt_duration, fmt_number, fmt_weekday_minutes, weekday_name};
use nota_core::nav::{self, DetailItem, LabelState, Rail, Screen};
use nota_core::paging::Fit;
use nota_core::params::P_TX_PREVIEW;
use nota_core::refresh::Tone;
use nota_core::transcribe::preview;
use nota_core::view::{
    play_segments, Bench, ChangeWhat, Panel, PanelChange, PanelEvent, PanelTask, Pill, PlayState,
    Preview, Stop, WorkbenchView,
};

use super::rows::{
    band, bottom_row, centred, due_caps, left_text, right_text, row_baseline, rule, title_text,
    BOTTOM_RULE_Y, GAP, ROW_18, RULE_DY,
};
use crate::components::{self, CheckState, CHECKBOX, PILL_H, POSITION_H, POSITION_W};
use crate::font::{self, Face};
use crate::icons::Icon;
use crate::scene::{Align, Item, Paint, Scene};
use crate::shell::{self, HeaderRight, Rect};
use crate::strings::Strings;

const TOP_Y: i32 = 24;
const TITLE_Y: i32 = 36;
/// The second ROW line of a wrapped title.
const TITLE_PITCH: i32 = 11;
const RULE_Y: i32 = 58;
const STRIP_Y: i32 = 62;
const STRIP_BAND_PAD: i32 = 2;
const ICON_GAP: i32 = 4;
const TIME_W: i32 = 36;
/// The pills' line; the pills are padded less than `components::PILL_PAD` so three fit.
const PILLS_Y: i32 = 77;
/// The least gap between two pills before `EDITS` gives up its number.
const PILL_GAP_MIN: i32 = 3;
const PILL_PAD: i32 = 3;
/// The panel below the pills, or where the pills would be when a memo has none.
const PANEL_Y: i32 = PILLS_Y + PILL_H + 4;
const SQUARE: i32 = 4;
const SQUARE_DY: i32 = 6;
const INDENT: i32 = 8;
/// The kind word's column in a change row.
const KIND_W: i32 = 38;

pub fn workbench(view: &WorkbenchView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let number = fmt_number(view.subject.id.number());
    let right = HeaderRight {
        context: &number,
        icon: view.chrome.web.map(shell::web_icon),
        battery: shell::battery_step(&view.chrome.battery),
        todo: false,
        glyph: view.chrome.glyph,
        update: false,
    };
    let labels = nav::labels(&Screen::MemoDetail, &label_state(view));
    scene.extend(shell::frame(&labels, view.chrome.rail, &right, strings));
    let inner = shell::content_inner(view.chrome.rail);
    let when = view.subject.date_time().unwrap_or(number);
    let top = centred(Face::Label, TOP_Y, Face::Label.metrics().line_height);
    scene.push(Item::line(
        inner.x,
        top,
        inner.w,
        Align::Left,
        Face::Label,
        &when,
        false,
    ));
    scene.push(Item::line(
        inner.x,
        top,
        inner.w,
        Align::Right,
        Face::Label,
        &fmt_duration(view.length_secs),
        false,
    ));
    title(&mut scene, view, inner);
    scene.push(Item::Rule {
        x: inner.x,
        y: RULE_Y,
        w: inner.w,
        thickness: 1,
        dotted: false,
    });
    strip(&mut scene, view, inner);
    pills(&mut scene, view, inner, strings);
    panel(&mut scene, view, inner, strings);
    bottom_row(
        &mut scene,
        view.chrome.rail,
        strings.dialog_delete,
        view.bench == Bench::Main(Stop::Delete),
    );
    if view.bench == Bench::Main(Stop::Play) {
        let content = shell::content_box(view.chrome.rail);
        scene.push(band(
            content,
            STRIP_Y - STRIP_BAND_PAD,
            POSITION_H + 2 * STRIP_BAND_PAD,
        ));
    }
    scene
}

/// The labels' state: the memo detail's own, with B long as the view says for the stop.
fn label_state(view: &WorkbenchView) -> LabelState {
    LabelState {
        playing: view.play == PlayState::Playing,
        detail_item: match view.bench {
            Bench::Main(Stop::Play) => DetailItem::Play,
            Bench::Main(Stop::Delete) => DetailItem::Delete,
            Bench::Main(Stop::Pill(_)) | Bench::List(..) => DetailItem::Summary,
        },
        action: view.action,
        chord: view.chord,
        ..LabelState::default()
    }
}

/// The icon is what B long does next: *pause* while it plays, *play* when stopped or paused.
fn state_icon(play: PlayState) -> Icon {
    match play {
        PlayState::Playing => Icon::Pause,
        PlayState::Paused | PlayState::Stopped => Icon::Play,
    }
}

fn strip(scene: &mut Scene, view: &WorkbenchView, inner: Rect) {
    let icon = state_icon(view.play);
    scene.push(Item::icon(inner.x, STRIP_Y, icon, false));
    let bar_x = inner.x + icon.size() + ICON_GAP;
    scene.extend(components::position_bar(
        bar_x,
        STRIP_Y,
        play_segments(view.elapsed_secs, view.length_secs),
        view.play,
    ));
    let time_x = inner.right() - TIME_W;
    debug_assert!(time_x >= bar_x + POSITION_W);
    scene.push(Item::line(
        time_x,
        shell::label_y_centred(STRIP_Y, POSITION_H),
        TIME_W,
        Align::Right,
        Face::Label,
        &fmt_duration(view.elapsed_secs),
        false,
    ));
}

/// The title: one TITLE line when it fits the column, else two ROW lines.
fn title(scene: &mut Scene, view: &WorkbenchView, inner: Rect) {
    if font::measure(Face::Title, &view.title) <= inner.w {
        scene.push(Item::line(
            inner.x,
            TITLE_Y,
            inner.w,
            Align::Left,
            Face::Title,
            &view.title,
            false,
        ));
        return;
    }
    for (i, line) in font::wrap(Face::Row, &view.title, inner.w, 2)
        .iter()
        .enumerate()
    {
        scene.push(Item::line(
            inner.x,
            TITLE_Y + TITLE_PITCH * i as i32,
            inner.w,
            Align::Left,
            Face::Row,
            line,
            false,
        ));
    }
}

fn pill_word(pill: Pill, count: u32, s: &Strings) -> String {
    let word = match pill {
        Pill::Tasks => s.section_tasks,
        Pill::Events => s.caption_events,
        Pill::Changes => s.pill_edits,
    };
    s.fmt_plural(count, word)
}

fn pill_w(text: &str) -> i32 {
    font::measure(Face::Label, text) + 2 * PILL_PAD
}

/// The pills' words: `EDITS` without its number when the gaps of the numbered row would be under
/// `PILL_GAP_MIN`.
fn pill_words(view: &WorkbenchView, content: Rect, s: &Strings) -> Vec<(Pill, String)> {
    let numbered: Vec<(Pill, String)> = view
        .pills
        .iter()
        .map(|(pill, count)| (*pill, pill_word(*pill, *count, s)))
        .collect();
    if numbered.len() < 2 || pill_gap(&numbered, content) >= PILL_GAP_MIN {
        return numbered;
    }
    numbered
        .into_iter()
        .map(|(pill, text)| match pill {
            Pill::Changes => (pill, s.pill_edits.to_string()),
            _ => (pill, text),
        })
        .collect()
}

/// The equal gap between the pills and to both edges of the content box.
fn pill_gap(pills: &[(Pill, String)], content: Rect) -> i32 {
    let width: i32 = pills.iter().map(|(_, text)| pill_w(text)).sum();
    (content.w - width) / (pills.len() as i32 + 1)
}

/// One pill stands at the column's left edge under the title; two or three are spaced with equal
/// gaps between them and to both sides of the content box (the whole remainder of the division goes
/// to the outer gaps, split evenly).
fn pills(scene: &mut Scene, view: &WorkbenchView, inner: Rect, s: &Strings) {
    let content = shell::content_box(view.chrome.rail);
    let shown = pill_words(view, content, s);
    let (mut x, gap) = if shown.len() < 2 {
        (inner.x, 0)
    } else {
        let gap = pill_gap(&shown, content);
        let width: i32 = shown.iter().map(|(_, text)| pill_w(text)).sum();
        let between = gap * (shown.len() as i32 - 1);
        (content.x + (content.w - width - between) / 2, gap)
    };
    for (pill, text) in shown {
        let w = pill_w(&text);
        scene.push(Item::Pill {
            x,
            y: PILLS_Y,
            w,
            h: PILL_H,
            filled: view.bench.pill() == Some(pill),
            text,
        });
        x += w + gap;
    }
}

/// The summary's bullets wrapped in full (no line cap): a line is whole or not
/// shown, and a bullet's first line carries its square.
fn bullet_lines(bullets: &[String], inner: Rect) -> Vec<(bool, String)> {
    bullets
        .iter()
        .flat_map(|bullet| {
            font::wrap(Face::Body, bullet, inner.w - INDENT, usize::MAX)
                .into_iter()
                .enumerate()
                .map(|(i, line)| (i == 0, line))
        })
        .collect()
}

/// Where the middle starts: under the pills, or where they would be when a memo has none.
const fn middle_y(pills: bool) -> i32 {
    if pills {
        PANEL_Y
    } else {
        PILLS_Y
    }
}

/// The summary lines at the middle's width and the rows the middle has: the scroll's measure
/// (`nota_ui::pager().bench`).
pub fn fit(rail: Rail, pills: bool, bullets: &[String]) -> Fit {
    let inner = shell::content_inner(rail);
    Fit {
        lines: bullet_lines(bullets, inner).len(),
        rows: middle_rows(middle_y(pills)),
    }
}

/// The 16 px lines the middle holds from `y` down to the `DELETE` rule.
fn middle_rows(y: i32) -> usize {
    let line_h = Face::Body.metrics().line_height;
    usize::try_from((BOTTOM_RULE_Y - 1 - y) / line_h).unwrap_or(0)
}

/// The summary bullets from `y` down to the `DELETE` rule, from line `first` (the scroll's step, clamped
/// to the last that fills the middle); more lines than rows add the list's track cut to the middle's height.
fn bullets(scene: &mut Scene, bullets: &[String], first: usize, inner: Rect, y: i32) {
    let line_h = Face::Body.metrics().line_height;
    let rows = middle_rows(y);
    let lines = bullet_lines(bullets, inner);
    let first = first.min(lines.len().saturating_sub(rows));
    scene.extend(components::scroll_indicator_in(
        y,
        line_h * rows as i32,
        first,
        rows,
        lines.len(),
    ));
    for (k, (begins, line)) in lines.iter().skip(first).take(rows).enumerate() {
        let top = y + line_h * k as i32;
        if *begins {
            scene.push(Item::Rect {
                x: inner.x,
                y: top + SQUARE_DY,
                w: SQUARE,
                h: SQUARE,
                paint: Paint::Ink,
                outline: false,
            });
        }
        scene.push(Item::line(
            inner.x + INDENT,
            top,
            inner.w - INDENT,
            Align::Left,
            Face::Body,
            line,
            false,
        ));
    }
}

/// The preview block in the panel's place: the transcript's first lines or the state.
fn preview_lines(scene: &mut Scene, shown: &Preview, inner: Rect, y: i32, s: &Strings) {
    let lines = match shown {
        Preview::Text(excerpt) => preview::preview(excerpt.as_str(), P_TX_PREVIEW, inner.w, |t| {
            font::measure(Face::Body, t)
        }),
        Preview::State(state) => s.status_lines(
            nota_core::format::StatusWord::of(*state),
            inner.w,
            P_TX_PREVIEW,
        ),
        Preview::WillRetry(class) => s.status_lines(
            nota_core::format::StatusWord::WillRetry(*class),
            inner.w,
            P_TX_PREVIEW,
        ),
        Preview::BatterySaver => s.status_lines(
            nota_core::format::StatusWord::WaitingForSaver,
            inner.w,
            P_TX_PREVIEW,
        ),
        Preview::OrganiseFailed(reason) => s.status_lines(
            nota_core::format::StatusWord::organise(*reason),
            inner.w,
            P_TX_PREVIEW,
        ),
    };
    let line_h = Face::Body.metrics().line_height;
    for (i, line) in lines.iter().enumerate() {
        scene.push(Item::line(
            inner.x,
            y + line_h * i as i32,
            inner.w,
            Align::Left,
            Face::Body,
            line,
            false,
        ));
    }
}

fn task_row(scene: &mut Scene, task: &PanelTask, inner: Rect, y: i32, at: bool, s: &Strings) {
    let base = row_baseline(y, RULE_DY);
    let state = if task.done {
        CheckState::Done
    } else {
        CheckState::Open
    };
    scene.push(components::checkbox(
        inner.x,
        y + (RULE_DY - CHECKBOX) / 2,
        state,
    ));
    let due = due_caps(task.due, s);
    let right = if due.is_empty() {
        inner.right()
    } else {
        right_text(scene, inner.right(), base, Face::Label, &due) - GAP
    };
    let x = inner.x + CHECKBOX + GAP;
    title_text(scene, (x, right), base, &task.title, (at, task.done));
}

/// `THU 14:00` or `THU` for an all-day event, right of the title.
fn event_when(event: &PanelEvent) -> String {
    match (event.day, event.minute) {
        (Some(day), Some(minute)) => fmt_weekday_minutes(day.weekday(), minute).to_uppercase(),
        (Some(day), None) => weekday_name(day.weekday()).to_uppercase(),
        (None, _) => String::new(),
    }
}

fn event_row(scene: &mut Scene, event: &PanelEvent, inner: Rect, y: i32, at: bool) {
    let base = row_baseline(y, RULE_DY);
    let when = event_when(event);
    let right = if when.is_empty() {
        inner.right()
    } else {
        right_text(scene, inner.right(), base, Face::Label, &when) - GAP
    };
    title_text(scene, (inner.x, right), base, &event.title, (at, false));
}

fn kind_word(kind: ChangeKind, s: &Strings) -> &'static str {
    match kind {
        ChangeKind::Done => s.label_done,
        ChangeKind::Reopen => s.label_open,
        ChangeKind::RescheduleTask | ChangeKind::RescheduleEvent => s.word_moved,
        // `Deleted` is seven letters, one over `P_LABEL_MAX`.
        ChangeKind::Delete => s.word_deleted,
    }
}

fn change_row(scene: &mut Scene, change: &PanelChange, inner: Rect, y: i32, at: bool, s: &Strings) {
    let base = row_baseline(y, RULE_DY);
    left_text(
        scene,
        inner.x,
        inner.x + KIND_W,
        base,
        Face::Label,
        kind_word(change.kind, s),
    );
    let (word, struck) = match change.what {
        ChangeWhat::Applied { undone: true, .. } => (Some(s.word_undone), true),
        ChangeWhat::Applied { undone: false, .. } => (None, false),
        ChangeWhat::Asked(_) => (Some(s.word_asked), false),
    };
    let mut right = match word {
        Some(word) => right_text(scene, inner.right(), base, Face::Label, word) - GAP,
        None => inner.right(),
    };
    if change.more > 0 {
        let count = s.fmt_more(change.more);
        right = right_text(scene, right, base, Face::Label, &count) - GAP;
    }
    let x = inner.x + KIND_W;
    title_text(scene, (x, right), base, &change.title, (at, struck));
}

fn panel(scene: &mut Scene, view: &WorkbenchView, inner: Rect, s: &Strings) {
    let content = shell::content_box(view.chrome.rail);
    let y = middle_y(!view.pills.is_empty());
    let rows = match &view.panel {
        Panel::Summary(lines) => return bullets(scene, lines, view.scroll, inner, y),
        Panel::Preview(shown) => return preview_lines(scene, shown, inner, y, s),
        Panel::Tasks(tasks) => tasks.len(),
        Panel::Events(events) => events.len(),
        Panel::Changes(changes) => changes.len(),
    };
    let room = usize::try_from((BOTTOM_RULE_Y - y) / ROW_18).unwrap_or(0);
    let cursor = match view.bench {
        Bench::List(_, i) => Some(i),
        Bench::Main(_) => None,
    };
    let (first, end, _) = window_of(rows, cursor.unwrap_or(0), room);
    let mut cursor_band = None;
    for index in first..end {
        let row_y = y + ROW_18 * (index - first) as i32;
        let at = cursor == Some(index);
        match &view.panel {
            Panel::Tasks(tasks) => task_row(scene, &tasks[index], inner, row_y, at, s),
            Panel::Events(events) => event_row(scene, &events[index], inner, row_y, at),
            Panel::Changes(changes) => change_row(scene, &changes[index], inner, row_y, at, s),
            Panel::Summary(_) | Panel::Preview(_) => {}
        }
        if cursor == Some(index) {
            cursor_band = Some(band(content, row_y, RULE_DY));
        } else {
            rule(scene, content, row_y + RULE_DY);
        }
    }
    scene.extend(cursor_band);
    scene.extend(components::scroll_indicator(first, end - first, rows));
}

#[cfg(test)]
mod tests {
    use nota_core::agenda::model::{ChangeId, EventId, QuestionId, TaskId};
    use nota_core::nav::{Action, Label, Rail};
    use nota_core::transcribe::session::Glyph;
    use nota_core::tz::UTC;
    use nota_core::view::{Chrome, DueLabel, Subject};
    use nota_core::web::WebIcon;
    use nota_core::{BatteryReading, RecordingId};

    use super::*;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid, bounds};

    fn chrome() -> Chrome {
        Chrome {
            battery: BatteryReading::new(3900, 80).expect("reading"),
            web: None,
            rail: Rail::Expanded,
            glyph: Glyph::ABSENT,
        }
    }

    fn tasks(n: u32) -> Vec<PanelTask> {
        (1..=n)
            .map(|k| PanelTask {
                id: TaskId::new(k).expect("id"),
                title: format!("Task number {k}"),
                done: k == 3,
                due: DueLabel::None,
            })
            .collect()
    }

    fn events() -> Vec<PanelEvent> {
        vec![PanelEvent {
            id: EventId::new(1).expect("id"),
            title: "Dentist".to_string(),
            day: None,
            minute: None,
        }]
    }

    fn changes() -> Vec<PanelChange> {
        let applied = |n: u32, undone| ChangeWhat::Applied {
            id: ChangeId::new(n).expect("id"),
            undone,
        };
        [
            (applied(1, false), ChangeKind::Done),
            (
                ChangeWhat::Asked(QuestionId::new(1).expect("id")),
                ChangeKind::RescheduleEvent,
            ),
            (applied(2, true), ChangeKind::Reopen),
        ]
        .into_iter()
        .map(|(what, kind)| PanelChange {
            what,
            kind,
            title: "A change".to_string(),
            more: 0,
        })
        .collect()
    }

    fn view(at: impl Into<Bench>, task_count: u32) -> WorkbenchView {
        let at = at.into();
        let (events, changes) = (events(), changes());
        let pills = [
            (Pill::Tasks, task_count),
            (Pill::Events, events.len() as u32),
            (Pill::Changes, changes.len() as u32),
        ]
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .collect();
        let panel = match at.pill() {
            None => Panel::Summary(vec!["A point".to_string()]),
            Some(Pill::Tasks) => Panel::Tasks(tasks(task_count)),
            Some(Pill::Events) => Panel::Events(events),
            Some(Pill::Changes) => Panel::Changes(changes),
        };
        WorkbenchView {
            subject: Subject {
                id: RecordingId::new(48).expect("id"),
                recorded_at: None,
                tz: UTC,
            },
            title: "Sprint review".to_string(),
            length_secs: 185,
            play: PlayState::Stopped,
            elapsed_secs: 0,
            pills,
            panel,
            scroll: 0,
            bench: at,
            action: Action::Usual,
            chord: Some(nav::Label::Text),
            chrome: chrome(),
        }
    }

    fn check(view: &WorkbenchView) -> Scene {
        let scene = workbench(view, &EN);
        assert_valid(&scene);
        let number = fmt_number(view.subject.id.number());
        let right = HeaderRight {
            context: &number,
            icon: view.chrome.web.map(shell::web_icon),
            battery: shell::battery_step(&view.chrome.battery),
            todo: false,
            glyph: view.chrome.glyph,
            update: false,
        };
        let labels = nav::labels(&Screen::MemoDetail, &label_state(view));
        let chrome = shell::frame(&labels, view.chrome.rail, &right, &EN);
        assert_shell_rule(&scene, &chrome, view.chrome.rail);
        scene
    }

    fn texts(scene: &Scene) -> Vec<String> {
        scene
            .texts()
            .filter_map(|item| match item {
                Item::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    fn pill_texts(scene: &Scene) -> Vec<(String, bool)> {
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Pill { text, filled, .. } => Some((text.clone(), *filled)),
                _ => None,
            })
            .collect()
    }

    /// The cursor bands of the content box (the rail's own bar is not one of them).
    fn inverted_rows(scene: &Scene) -> Vec<(i32, i32)> {
        let content = shell::content_box(Rail::Expanded);
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Invert { x, y, h, .. } if *x >= content.x => Some((*y, *h)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn every_stop_draws_inside_the_content_box_and_every_text_fits() {
        let stops = [
            Bench::Main(Stop::Play),
            Bench::Main(Stop::Pill(Pill::Tasks)),
            Bench::List(Pill::Tasks, 2),
            Bench::Main(Stop::Pill(Pill::Events)),
            Bench::List(Pill::Events, 0),
            Bench::Main(Stop::Pill(Pill::Changes)),
            Bench::List(Pill::Changes, 2),
            Bench::Main(Stop::Delete),
        ];
        for rail in [Rail::Expanded, Rail::Slim] {
            for stop in stops {
                let mut shown = view(stop, 3);
                shown.chrome.rail = rail;
                check(&shown);
            }
        }
    }

    #[test]
    fn the_pills_count_what_the_memo_made_with_a_singular_and_the_cursor_pill_is_filled() {
        let mut shown = view(Bench::List(Pill::Events, 0), 1);
        shown.pills = vec![(Pill::Tasks, 1), (Pill::Events, 1), (Pill::Changes, 1)];
        let pills = pill_texts(&check(&shown));
        assert_eq!(
            pills,
            [
                ("1 TASK".to_string(), false),
                ("1 EVENT".to_string(), true),
                ("1 EDIT".to_string(), false),
            ]
        );
        let pills = pill_texts(&check(&view(Stop::Play, 3)));
        let words: Vec<&str> = pills.iter().map(|p| p.0.as_str()).collect();
        assert_eq!(words, ["3 TASKS", "1 EVENT", "3 EDITS"]);
        assert!(pills.iter().all(|p| !p.1), "no pill on PLAY");
    }

    fn pill_boxes(scene: &Scene) -> Vec<(i32, i32)> {
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Pill { x, w, .. } => Some((*x, *w)),
                _ => None,
            })
            .collect()
    }

    /// The gaps before, between and after the pills.
    fn pill_gaps(boxes: &[(i32, i32)], content: Rect) -> Vec<i32> {
        let mut gaps = vec![boxes[0].0 - content.x];
        gaps.extend(boxes.windows(2).map(|p| p[1].0 - (p[0].0 + p[0].1)));
        let last = boxes[boxes.len() - 1];
        gaps.push(content.right() - (last.0 + last.1));
        gaps
    }

    #[test]
    fn no_pill_touches_the_columns_edge_for_every_count_from_1_to_99() {
        for rail in [Rail::Expanded, Rail::Slim] {
            let content = shell::content_box(rail);
            for count in 1..=99u32 {
                for pills in [
                    vec![(Pill::Tasks, count), (Pill::Events, count)],
                    vec![(Pill::Tasks, count), (Pill::Changes, 15)],
                    vec![(Pill::Events, count), (Pill::Changes, 2)],
                    vec![
                        (Pill::Tasks, count),
                        (Pill::Events, 99 - count + 1),
                        (Pill::Changes, count),
                    ],
                ] {
                    let mut shown = view(Stop::Play, 3);
                    shown.chrome.rail = rail;
                    shown.pills = pills.clone();
                    let boxes = pill_boxes(&check(&shown));
                    let gaps = pill_gaps(&boxes, content);
                    assert!(
                        gaps.iter().all(|g| *g >= 1),
                        "{pills:?} on {rail:?}: gaps {gaps:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn two_and_three_pills_have_equal_gaps_and_a_lone_one_stands_at_the_left_edge() {
        for rail in [Rail::Expanded, Rail::Slim] {
            let content = shell::content_box(rail);
            for pills in [
                vec![(Pill::Tasks, 2), (Pill::Events, 1)],
                vec![(Pill::Events, 1), (Pill::Changes, 1)],
                vec![(Pill::Tasks, 3), (Pill::Events, 2), (Pill::Changes, 3)],
                vec![(Pill::Tasks, 10), (Pill::Events, 10), (Pill::Changes, 15)],
            ] {
                let mut shown = view(Stop::Play, 3);
                shown.chrome.rail = rail;
                shown.pills = pills.clone();
                let boxes = pill_boxes(&check(&shown));
                let gaps = pill_gaps(&boxes, content);
                let inner_gaps = &gaps[1..gaps.len() - 1];
                assert!(
                    inner_gaps.windows(2).all(|g| g[0] == g[1]),
                    "{pills:?} on {rail:?}: gaps {gaps:?}"
                );
                // The division's remainder (at most 3 px) goes to the two outer gaps.
                assert!(
                    gaps.iter().all(|g| (g - inner_gaps[0]).abs() <= 2),
                    "{pills:?} on {rail:?}: gaps {gaps:?}"
                );
            }
            for lone in [Pill::Tasks, Pill::Events, Pill::Changes] {
                let mut shown = view(Stop::Play, 3);
                shown.chrome.rail = rail;
                shown.pills = vec![(lone, 7)];
                let boxes = pill_boxes(&check(&shown));
                assert_eq!(boxes.len(), 1);
                assert_eq!(boxes[0].0, shell::content_inner(rail).x, "{lone:?}");
            }
        }
    }

    #[test]
    fn edits_drops_its_number_when_the_three_do_not_fit_and_keeps_it_when_they_do() {
        let words = |tasks, events, edits, rail| {
            let mut shown = view(Stop::Play, 3);
            shown.chrome.rail = rail;
            shown.pills = vec![
                (Pill::Tasks, tasks),
                (Pill::Events, events),
                (Pill::Changes, edits),
            ];
            let words: Vec<String> = pill_texts(&check(&shown))
                .into_iter()
                .map(|p| p.0)
                .collect();
            words
        };
        assert_eq!(
            words(3, 2, 3, Rail::Expanded),
            ["3 TASKS", "2 EVENTS", "3 EDITS"]
        );
        assert_eq!(
            words(10, 10, 15, Rail::Expanded),
            ["10 TASKS", "10 EVENTS", "EDITS"]
        );
        assert_eq!(
            words(10, 10, 2, Rail::Expanded),
            ["10 TASKS", "10 EVENTS", "EDITS"]
        );
        assert_eq!(
            words(3, 2, 3, Rail::Slim),
            ["3 TASKS", "2 EVENTS", "3 EDITS"]
        );
        assert_eq!(
            words(10, 10, 15, Rail::Slim),
            ["10 TASKS", "10 EVENTS", "15 EDITS"],
            "the slim rail's wider column has room"
        );
    }

    #[test]
    fn a_memo_without_a_result_has_no_pill_and_its_preview_takes_their_place() {
        let mut shown = view(Stop::Play, 0);
        shown.pills.clear();
        shown.panel = Panel::Preview(Preview::default());
        let scene = check(&shown);
        assert!(pill_texts(&scene).is_empty());
    }

    #[test]
    fn the_cursor_row_is_in_the_window_for_every_item_of_a_long_panel() {
        let count = 9;
        let room = ((BOTTOM_RULE_Y - PANEL_Y) / ROW_18) as usize;
        assert_eq!(room, 5, "five rows below the pills");
        for at in 0..count as usize {
            let scene = check(&view(Bench::List(Pill::Tasks, at), count));
            let title = format!("Task number {}", at + 1);
            assert!(texts(&scene).contains(&title), "{title} is shown");
            let rows: Vec<_> = inverted_rows(&scene)
                .into_iter()
                .filter(|(y, _)| *y >= PANEL_Y)
                .collect();
            assert_eq!(rows.len(), 1, "one cursor row at item {at}");
            assert!(rows[0].0 + rows[0].1 <= BOTTOM_RULE_Y, "{rows:?}");
            let task_rows = texts(&scene)
                .iter()
                .filter(|t| t.starts_with("Task number"))
                .count();
            assert_eq!(task_rows, room, "the window is full");
        }
        let track = |scene: &Scene| {
            scene
                .items
                .iter()
                .any(|i| matches!(i, Item::VRule { x, .. } if *x == components::SCROLL_X))
        };
        assert!(track(&check(&view(Bench::List(Pill::Tasks, 8), count))));
        assert!(!track(&check(&view(Bench::List(Pill::Tasks, 2), 3))));
    }

    #[test]
    fn a_title_that_fits_is_one_title_line_and_a_longer_one_two_row_lines() {
        let line = |scene: &Scene, face: Face| {
            scene
                .texts()
                .filter(|i| matches!(i, Item::Text { face: f, y, .. } if *f == face && *y >= TITLE_Y && *y < RULE_Y))
                .count()
        };
        let scene = check(&view(Stop::Play, 3));
        assert_eq!((line(&scene, Face::Title), line(&scene, Face::Row)), (1, 0));
        let mut long = view(Stop::Play, 3);
        long.title = "Sprint review, slides, dentist and train".to_string();
        let scene = check(&long);
        assert_eq!((line(&scene, Face::Title), line(&scene, Face::Row)), (0, 2));
    }

    /// A bullet has no line cap, only its first line has the square, and a line that
    /// does not fit above `DELETE` is not drawn at all (never cut, never ended with an ellipsis).
    #[test]
    fn a_long_bullet_is_wrapped_in_full_with_one_square_and_no_ellipsis() {
        let long =
            "Dentist moved to next Thursday at 15:00, so leave the review early and bring the card";
        let mut shown = view(Stop::Play, 3);
        shown.panel = Panel::Summary(vec![long.to_string(), "Ana takes the slides".to_string()]);
        let scene = check(&shown);
        let body: Vec<&str> = scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text {
                    face: Face::Body,
                    text,
                    ..
                } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(body.len() > 3, "{body:?}");
        assert!(
            body.join(" ").starts_with(long),
            "every word of the bullet: {body:?}"
        );
        assert!(body.iter().all(|l| !l.contains('\u{2026}')), "{body:?}");
        let squares = scene
            .items
            .iter()
            .filter(|i| {
                matches!(
                    i,
                    Item::Rect {
                        w: SQUARE,
                        h: SQUARE,
                        ..
                    }
                )
            })
            .count();
        assert!(squares <= 2, "one square per bullet shown");
        let rows =
            usize::try_from((BOTTOM_RULE_Y - 1 - PANEL_Y) / Face::Body.metrics().line_height)
                .unwrap();
        assert!(body.len() <= rows, "{} lines in {rows} rows", body.len());
    }

    const THREE_LONG: [&str; 3] = [
        "Demo build on the board by noon, Ana brings the slides",
        "Dentist moved to next Thursday at 15:00, so leave the review early and bring the insurance card",
        "Book the early train to Hamburg on Monday, two seats",
    ];

    fn summary_of(bullets: &[&str], scroll: usize) -> WorkbenchView {
        let mut shown = view(Stop::Play, 3);
        shown.panel = Panel::Summary(bullets.iter().map(|b| (*b).to_string()).collect());
        shown.scroll = scroll;
        shown
    }

    fn body_lines(scene: &Scene) -> Vec<&str> {
        scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text {
                    face: Face::Body,
                    text,
                    ..
                } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    /// The thumb of the summary's track: its top and bottom, `None` without a track.
    fn thumb(scene: &Scene) -> Option<(i32, i32)> {
        scene.items.iter().find_map(|i| match i {
            Item::Rect {
                x,
                y,
                h,
                w: components::SCROLL_THUMB_W,
                ..
            } if *x == components::SCROLL_X - 1 => Some((*y, *y + *h)),
            _ => None,
        })
    }

    /// The measure the application scrolls by is the drawer's own: the lines of
    /// the wrapped bullets and the rows of the middle, a row more without pills.
    #[test]
    fn the_fit_counts_the_wrapped_lines_and_the_rows_of_the_middle() {
        let bullets: Vec<String> = THREE_LONG.iter().map(|b| (*b).to_string()).collect();
        let with = fit(Rail::Expanded, true, &bullets);
        let without = fit(Rail::Expanded, false, &bullets);
        assert_eq!((with.rows, without.rows), (5, 6));
        assert_eq!(with.lines, without.lines);
        assert_eq!(with.lines, 12, "three long bullets");
        assert_eq!(with.overflow(), 7);
        let slim = fit(Rail::Slim, true, &bullets);
        assert!(slim.lines < with.lines, "the slim rail's lines are wider");
        let short = fit(Rail::Expanded, true, &bullets[..1]);
        assert_eq!(short.overflow(), 0, "a summary that fits has no step");
    }

    /// Workbench half: the first step shows lines 1 to 5 with the thumb at the top of the
    /// middle's track, the last shows the last five (the last line on the bottom row) with the thumb at
    /// its end, a middle step moves by one line each, and a step beyond the last stays there.
    #[test]
    fn a_step_shows_the_lines_from_its_first_and_the_track_follows_it_to_the_end() {
        let all = fit(Rail::Expanded, true, &THREE_LONG.map(str::to_string));
        let y = PANEL_Y;
        let rows_h = 16 * all.rows as i32;
        let first = workbench(&summary_of(&THREE_LONG, 0), &EN);
        let last = workbench(&summary_of(&THREE_LONG, all.overflow()), &EN);
        let (first_lines, last_lines) = (body_lines(&first), body_lines(&last));
        assert_eq!(first_lines.len(), all.rows);
        assert_eq!(last_lines.len(), all.rows);
        assert_eq!(first_lines[0], "Demo build on the");
        assert_eq!(last_lines[all.rows - 1], "Monday, two seats");
        assert_eq!(
            thumb(&first).map(|t| t.0),
            Some(y),
            "the thumb starts at the top"
        );
        assert_eq!(
            thumb(&last).map(|t| t.1),
            Some(y + rows_h),
            "and ends at the bottom"
        );
        let shifted = workbench(&summary_of(&THREE_LONG, 1), &EN);
        assert_eq!(body_lines(&shifted)[..4], first_lines[1..]);
        let beyond = workbench(&summary_of(&THREE_LONG, 99), &EN);
        assert_eq!(body_lines(&beyond), last_lines);
        for scene in [&first, &last, &shifted] {
            assert_valid(scene);
        }
        let fits = workbench(&summary_of(&THREE_LONG[..1], 0), &EN);
        assert_eq!(thumb(&fits), None, "no track when the summary fits");
    }

    #[test]
    fn b_long_is_labelled_as_the_view_says_for_the_stop() {
        let word = |action, at: Bench| {
            let mut shown = view(at, 3);
            shown.action = action;
            let labels = nav::labels(&Screen::MemoDetail, &label_state(&shown));
            check(&shown);
            labels.b[1]
        };
        let item = Bench::List(Pill::Changes, 0);
        assert_eq!(word(Action::Is(Label::Undo), item), Some(Label::Undo));
        let pill = Bench::Main(Stop::Pill(Pill::Tasks));
        assert_eq!(word(Action::Is(Label::Open), pill), Some(Label::Open));
        assert_eq!(word(Action::Nothing, item), None);
        assert_eq!(word(Action::Usual, Stop::Play.into()), Some(Label::Play));
        assert_eq!(word(Action::Usual, Stop::Delete.into()), Some(Label::Del));
        let mut playing = view(Stop::Play, 3);
        playing.play = PlayState::Playing;
        assert_eq!(
            nav::labels(&Screen::MemoDetail, &label_state(&playing)).b[1],
            Some(Label::Pause)
        );
        let words = texts(&{
            let mut shown = view(item, 3);
            shown.action = Action::Is(Label::Undo);
            workbench(&shown, &EN)
        });
        assert!(words.contains(&"UNDO".to_string()), "{words:?}");
    }

    #[test]
    fn the_strip_shows_the_next_action_and_hatches_the_segment_being_played() {
        // Played solid, the one being played hatched (running or paused), the rest empty
        for (play, icon, hatched) in [
            (PlayState::Playing, Icon::Pause, 1),
            (PlayState::Paused, Icon::Play, 1),
            (PlayState::Stopped, Icon::Play, 0),
        ] {
            let mut shown = view(Stop::Play, 3);
            (shown.play, shown.elapsed_secs, shown.length_secs) = (play, 55, 185);
            let scene = check(&shown);
            let icons: Vec<_> = scene
                .items
                .iter()
                .filter_map(|i| match i {
                    Item::Bitmap { icon, y, .. } if *y == STRIP_Y => Some(*icon),
                    _ => None,
                })
                .collect();
            assert_eq!(icons, [icon]);
            let bar = |paint| {
                scene
                    .items
                    .iter()
                    .filter(|i| {
                        matches!(i, Item::Rect { y: STRIP_Y, w: components::POSITION_SEGMENT_W, paint: p, .. } if *p == paint)
                    })
                    .count()
            };
            assert_eq!(
                (bar(Paint::Ink), bar(Paint::Hatch)),
                (2, hatched),
                "55 of 185 s, {play:?}"
            );
        }
    }

    #[test]
    fn a_change_row_says_its_kind_and_what_became_of_it() {
        let scene = check(&view(Stop::Pill(Pill::Changes), 3));
        let words = texts(&scene);
        for word in ["DONE", "MOVED", "ASKED", "OPEN", "UNDONE"] {
            assert!(words.contains(&word.to_string()), "{word}: {words:?}");
        }
        let strikes = |scene: &Scene| {
            scene
                .items
                .iter()
                .filter(|i| matches!(i, Item::Rule { y, dotted: false, .. } if *y >= PANEL_Y && *y < BOTTOM_RULE_Y))
                .count()
        };
        assert_eq!(strikes(&scene), 1, "the undone change is struck through");
        let tasks = check(&view(Stop::Pill(Pill::Tasks), 3));
        assert_eq!(strikes(&tasks), 1, "so is the done task");
    }

    /// A delete says `GONE` and its title, a change over several items
    /// the count of the further ones.
    #[test]
    fn a_delete_row_says_gone_and_a_change_over_several_items_their_count() {
        let mut shown = view(Stop::Pill(Pill::Changes), 3);
        let Panel::Changes(changes) = &mut shown.panel else {
            panic!("the changes panel");
        };
        changes[0].kind = ChangeKind::Delete;
        changes[0].title = "Climbing".to_string();
        let plain = texts(&check(&shown));
        assert!(plain.contains(&"GONE".to_string()), "{plain:?}");
        assert!(plain.contains(&"Climbing".to_string()), "{plain:?}");
        assert!(!plain.iter().any(|t| t.starts_with('+')), "{plain:?}");

        let Panel::Changes(changes) = &mut shown.panel else {
            panic!("the changes panel");
        };
        changes[0].more = 1;
        changes[2].more = 12;
        let counted = texts(&check(&shown));
        for word in ["+1", "+12", "UNDONE"] {
            assert!(counted.contains(&word.to_string()), "{word}: {counted:?}");
        }
    }

    #[test]
    fn the_header_shows_the_memo_number_and_the_web_icon() {
        let mut shown = view(Stop::Play, 3);
        shown.chrome.web = Some(WebIcon::Web);
        let scene = check(&shown);
        assert!(texts(&scene).contains(&"048".to_string()));
        assert!(scene.items.iter().any(
            |i| matches!(i, Item::Bitmap { icon: Icon::Wifi, y, .. } if *y < shell::HEADER_H)
        ));
        let plain = check(&view(Stop::Play, 3));
        assert!(!plain.items.iter().any(|i| matches!(
            i,
            Item::Bitmap {
                icon: Icon::Wifi,
                ..
            }
        )));
    }

    #[test]
    fn the_playback_strip_is_inverted_on_play_and_only_there() {
        let strip = |stop| {
            inverted_rows(&check(&view(stop, 3)))
                .into_iter()
                .filter(|(y, _)| *y == STRIP_Y - STRIP_BAND_PAD)
                .count()
        };
        assert_eq!(strip(Stop::Play), 1);
        assert_eq!(strip(Stop::Pill(Pill::Tasks)), 0);
        assert_eq!(strip(Stop::Delete), 0);
        let delete = check(&view(Stop::Delete, 3));
        let (_, y, _, _) = bounds(
            delete
                .items
                .iter()
                .find(|i| matches!(i, Item::Invert { y, .. } if *y > BOTTOM_RULE_Y - 1))
                .expect("DELETE is inverted"),
        );
        assert_eq!(y, BOTTOM_RULE_Y + 1);
    }

    #[test]
    fn the_same_view_always_gives_the_same_scene() {
        let shown = view(Bench::List(Pill::Tasks, 1), 3);
        assert_eq!(workbench(&shown, &EN), workbench(&shown, &EN));
    }
}

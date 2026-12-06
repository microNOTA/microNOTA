// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tasks and a project's tasks: a 14 px LABEL heading opens each group, the rows are 22 px (checkbox, title,
//! the marks, the due label), a done row's title is struck through and the cursor's row is
//! inverted. The marks sit between the title and the due label, right to left: the missed bell
//! or the bell, then the priority chevrons (priority 3 and above). The header context is the
//! open count (`5 OPEN`) or, in a project, its title. The first row drawn always has its
//! heading, also when the window starts inside a group; when the headings leave no room for the
//! cursor's row the rows above it give way, so the cursor is always on the screen.

use nota_core::nav::{self, Screen};
use nota_core::refresh::Tone;
use nota_core::view::{TaskGroup, TaskLine, TasksScope, TasksView};

use super::rows::{
    band, centred, due_caps, right_text, row_baseline, rule, title_text, GAP, MARK, MARK_GAP,
};
use crate::components::{self, CheckState, CHECKBOX};
use crate::font::{self, Face};
use crate::icons::Icon;
use crate::scene::{Align, Item, Scene};
use crate::shell::{self, HeaderRight, Rect, ROWS_TOP, STATUS_Y};
use crate::strings::Strings;

/// A group heading: the LABEL word.
const HEADING_H: i32 = 14;
/// A task row; its dotted rule is the last pixel row.
const TASK_H: i32 = 22;
/// The empty list's words sit a little below the rows' top.
const EMPTY_Y: i32 = ROWS_TOP + 6;

/// The header context: the view and its open count (`TODAY · 3`) or the project's title.
fn context(view: &TasksView, strings: &Strings) -> String {
    match &view.scope {
        TasksScope::View(filter) => {
            strings.fmt_tasks_title(strings.label(filter.label()), view.open)
        }
        TasksScope::Project(title) => title.to_uppercase(),
    }
}

pub fn task_list(view: &TasksView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let context = context(view, strings);
    let right = HeaderRight {
        context: &context,
        icon: view.chrome.web.map(shell::web_icon),
        battery: shell::battery_step(&view.chrome.battery),
        todo: false,
        glyph: view.chrome.glyph,
        update: false,
    };
    let labels = nav::labels(&Screen::Tasks, &view.label_state());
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
            strings.tasks_empty,
            false,
        ));
        return scene;
    }
    let skip = rows_given_way(view);
    let mut y = ROWS_TOP;
    let mut cursor_band = None;
    let mut shown = 0;
    for (index, task) in view.rows.iter().enumerate().skip(skip) {
        let starts = index == skip || task.starts_group;
        let h = TASK_H + if starts { HEADING_H } else { 0 };
        if y + h > STATUS_Y {
            break;
        }
        if starts {
            heading(&mut scene, inner, y, &heading_word(task, strings));
            y += HEADING_H;
        }
        let cursor = view.window.cursor == Some(view.window.first + index);
        task_row(&mut scene, task, inner, y, cursor, strings);
        if cursor {
            cursor_band = Some(band(content, y, TASK_H - 1));
        } else {
            rule(&mut scene, content, y + TASK_H - 1);
        }
        y += TASK_H;
        shown += 1;
    }
    scene.extend(components::scroll_indicator(
        view.window.first + skip,
        shown,
        view.window.total,
    ));
    if shown > 0 && view.window.first + skip + shown < view.window.total {
        next_row_hint(&mut scene, view, (skip + shown, y), inner, strings);
    }
    scene.extend(cursor_band);
    scene
}

/// The hint of the next row: `y` is where it starts and `next` its index in the
/// window. The last row's shape stands one row lower; a next row that opens a group (when the
/// window holds it) is preceded by its heading's block, as it will be drawn.
fn next_row_hint(
    scene: &mut Scene,
    view: &TasksView,
    (next, y): (usize, i32),
    inner: Rect,
    strings: &Strings,
) {
    let mut drop = TASK_H;
    if let Some(task) = view.rows.get(next).filter(|task| task.starts_group) {
        let word = heading_word(task, strings);
        let label_y = centred(Face::Label, y, HEADING_H);
        scene.extend(shell::hint_block(
            Face::Label,
            inner.x,
            label_y,
            font::measure(Face::Label, &word),
        ));
        drop += HEADING_H;
    }
    shell::next_row_hint(scene, inner, (y - TASK_H, TASK_H), drop);
}

/// How many leading rows of the window must stay undrawn for the cursor's row to fit: the
/// window holds five rows, and the headings of five groups would push the fifth off the screen.
fn rows_given_way(view: &TasksView) -> usize {
    let cursor = view
        .window
        .cursor
        .and_then(|at| at.checked_sub(view.window.first))
        .unwrap_or(0)
        .min(view.rows.len().saturating_sub(1));
    let height = |skip: usize| -> i32 {
        view.rows[skip..=cursor]
            .iter()
            .enumerate()
            .map(|(i, task)| {
                TASK_H
                    + if i == 0 || task.starts_group {
                        HEADING_H
                    } else {
                        0
                    }
            })
            .sum()
    };
    (0..cursor)
        .find(|&skip| ROWS_TOP + height(skip) <= STATUS_Y)
        .unwrap_or(cursor)
}

/// A sub-project's section opens with its name, any other with its group.
fn heading_word(task: &TaskLine, strings: &Strings) -> String {
    match &task.under {
        Some(name) => name.to_uppercase(),
        None => group_word(task.group, strings).to_string(),
    }
}

fn group_word(group: TaskGroup, strings: &Strings) -> &'static str {
    match group {
        TaskGroup::Overdue => strings.group_overdue,
        TaskGroup::Today => strings.group_today,
        TaskGroup::Upcoming => strings.group_upcoming,
        TaskGroup::NoDate => strings.group_no_date,
        TaskGroup::Done => strings.group_done,
    }
}

fn heading(scene: &mut Scene, inner: Rect, y: i32, word: &str) {
    scene.push(Item::line(
        inner.x,
        centred(Face::Label, y, HEADING_H),
        inner.w,
        Align::Left,
        Face::Label,
        word,
        false,
    ));
}

/// The marks right of the title, from the right: the due label, then the missed or bell mark,
/// then the priority mark; returns where the title must end.
fn task_marks(scene: &mut Scene, task: &TaskLine, inner: Rect, y: i32, strings: &Strings) -> i32 {
    let base = row_baseline(y, TASK_H - 1);
    let due = due_caps(task.due, strings);
    let mut right = inner.right();
    if !due.is_empty() {
        right = right_text(scene, right, base, Face::Label, &due) - MARK_GAP;
    }
    let mark_y = y + (TASK_H - 1 - MARK) / 2;
    let bell = if task.missed {
        Some(Icon::TaskMissed)
    } else if task.bell {
        Some(Icon::TaskBell)
    } else {
        None
    };
    for icon in bell
        .into_iter()
        .chain((task.priority >= 3).then_some(Icon::TaskPriority))
    {
        right -= MARK;
        scene.push(Item::icon(right, mark_y, icon, false));
        right -= MARK_GAP;
    }
    right + MARK_GAP - GAP
}

fn task_row(scene: &mut Scene, task: &TaskLine, inner: Rect, y: i32, cursor: bool, s: &Strings) {
    let base = row_baseline(y, TASK_H - 1);
    let state = if task.done {
        CheckState::Done
    } else {
        CheckState::Open
    };
    scene.push(components::checkbox(
        inner.x,
        y + (TASK_H - 1 - CHECKBOX) / 2,
        state,
    ));
    let right = task_marks(scene, task, inner, y, s);
    let x = inner.x + CHECKBOX + GAP;
    title_text(scene, (x, right), base, &task.title, (cursor, task.done));
}

#[cfg(test)]
mod tests {
    use nota_core::agenda::model::TaskId;
    use nota_core::date::CivilDate;
    use nota_core::nav::Rail;
    use nota_core::time::Weekday;
    use nota_core::transcribe::session::Glyph;
    use nota_core::view::{Chrome, DueLabel, TasksFilter, Window};
    use nota_core::BatteryReading;

    use super::*;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid, hint_blocks, icons};

    fn chrome() -> Chrome {
        Chrome {
            battery: BatteryReading::new(3900, 80).expect("reading"),
            web: None,
            rail: Rail::Expanded,
            glyph: Glyph::ABSENT,
        }
    }

    fn task(n: u32, title: &str, group: TaskGroup) -> TaskLine {
        TaskLine {
            id: TaskId::new(n).expect("id"),
            title: title.to_string(),
            done: group == TaskGroup::Done,
            group,
            starts_group: false,
            under: None,
            due: DueLabel::None,
            priority: 0,
            bell: false,
            missed: false,
        }
    }

    /// `rows` as the builder gives them: a heading where the group changes.
    fn view(mut rows: Vec<TaskLine>, first: usize, total: usize, cursor: usize) -> TasksView {
        let mut previous = None;
        for row in &mut rows {
            row.starts_group = previous != Some(row.group);
            previous = Some(row.group);
        }
        TasksView {
            scope: TasksScope::View(TasksFilter::All),
            window: Window {
                first,
                total,
                cursor: Some(cursor),
            },
            open: rows.iter().filter(|t| !t.done).count() as u32,
            rows,
            chrome: chrome(),
        }
    }

    fn check(view: &TasksView) -> Scene {
        let scene = task_list(view, &EN);
        assert_valid(&scene);
        let context = context(view, &EN);
        let right = HeaderRight {
            context: &context,
            icon: None,
            battery: shell::battery_step(&view.chrome.battery),
            todo: false,
            glyph: view.chrome.glyph,
            update: false,
        };
        let labels = nav::labels(&Screen::Tasks, &view.label_state());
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

    /// The words of the content box: the rail's chord word `TODAY` is not a heading.
    fn content_words(scene: &Scene) -> Vec<String> {
        let content = shell::content_box(Rail::Expanded);
        scene
            .texts()
            .filter_map(|item| match item {
                Item::Text { x, text, .. } if *x >= content.x => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// The cursor bands of the content box (the rail's own bar is not one of them).
    fn bands(scene: &Scene) -> Vec<(i32, i32)> {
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

    fn marks(scene: &Scene) -> Vec<Icon> {
        icons(scene)
            .into_iter()
            .map(|(_, _, icon)| icon)
            .filter(|icon| Icon::TASK_MARKS_7.contains(icon))
            .collect()
    }

    #[test]
    fn each_group_has_its_heading_above_its_first_row() {
        let rows = vec![
            task(1, "Invoice", TaskGroup::Overdue),
            task(2, "Dentist", TaskGroup::Today),
            task(3, "Dentist again", TaskGroup::Today),
            task(4, "Review", TaskGroup::Upcoming),
        ];
        let scene = check(&view(rows, 0, 4, 1));
        let words = content_words(&scene);
        for heading in ["OVERDUE", "TODAY", "UPCOMING"] {
            assert_eq!(
                words.iter().filter(|w| *w == heading).count(),
                1,
                "{heading}"
            );
        }
        assert!(!words.iter().any(|w| w == EN.group_no_date));
    }

    #[test]
    fn a_window_that_starts_inside_a_group_still_names_the_group() {
        let mut rows = vec![
            task(5, "Fifth", TaskGroup::Today),
            task(6, "Sixth", TaskGroup::Today),
        ];
        rows[0].starts_group = false;
        let mut view = view(rows, 4, 6, 5);
        view.rows[0].starts_group = false;
        let scene = check(&view);
        assert!(words(&scene).iter().any(|w| w == "TODAY"));
    }

    #[test]
    fn the_marks_are_a_priority_from_three_and_the_bell_or_the_missed_bell() {
        let mut plain = task(1, "Plain", TaskGroup::Today);
        plain.priority = 2;
        let mut urgent = task(2, "Urgent", TaskGroup::Today);
        urgent.priority = 3;
        let mut belled = task(3, "Belled", TaskGroup::Today);
        belled.bell = true;
        let mut missed = task(4, "Missed", TaskGroup::Today);
        missed.bell = true;
        missed.missed = true;
        missed.priority = 5;
        for (row, expected) in [
            (plain, vec![]),
            (urgent, vec![Icon::TaskPriority]),
            (belled, vec![Icon::TaskBell]),
            (missed, vec![Icon::TaskMissed, Icon::TaskPriority]),
        ] {
            let title = row.title.clone();
            let scene = check(&view(vec![row], 0, 1, 0));
            assert_eq!(marks(&scene), expected, "{title}");
        }
    }

    #[test]
    fn the_due_label_stands_at_the_far_right_and_the_title_gives_way() {
        let mut row = task(
            1,
            "A title that is far too long to share the line",
            TaskGroup::Upcoming,
        );
        row.due = DueLabel::Weekday(Weekday::Fri);
        row.priority = 4;
        row.bell = true;
        let scene = check(&view(
            vec![row, task(2, "Next", TaskGroup::Upcoming)],
            0,
            2,
            1,
        ));
        let inner = shell::content_inner(Rail::Expanded);
        let right = scene
            .texts()
            .filter_map(|item| match item {
                Item::Text { text, x, w, .. } if text == "FRI" => Some(x + w),
                _ => None,
            })
            .next();
        assert_eq!(right, Some(inner.right()));
        let title = words(&scene)
            .into_iter()
            .find(|w| w.starts_with("A title"))
            .expect("the title");
        assert!(
            title.ends_with('\u{2026}') || title.ends_with("..."),
            "{title}"
        );
    }

    #[test]
    fn the_cursors_cut_title_is_the_whole_title_for_the_scroll_and_a_done_one_carries_its_strike() {
        let title = "A title that is far too long to share the line";
        let mut done = task(1, title, TaskGroup::Done);
        done.due = DueLabel::Weekday(Weekday::Fri);
        let scene = check(&view(vec![done], 0, 1, 0));
        let marquee = scene.items.iter().find_map(|item| match item {
            Item::Marquee {
                text,
                offset,
                strike,
                w,
                ..
            } => Some((text.as_str(), *offset, *strike, *w)),
            _ => None,
        });
        let Some((text, offset, strike, w)) = marquee else {
            panic!("the cursor's row is cut");
        };
        assert_eq!((text, offset), (title, 0));
        assert!(strike.is_some(), "struck through what is shown");
        assert!(crate::font::measure(Face::Row, title) > w);
        assert!(
            !scene
                .items
                .iter()
                .any(|i| matches!(i, Item::Rule { dotted: false, .. })),
            "the renderer draws the strike of a marquee"
        );
    }

    #[test]
    fn a_done_row_is_struck_through_as_far_as_its_title_reaches() {
        let rows = vec![
            task(1, "Open one", TaskGroup::Today),
            task(2, "Order oat milk", TaskGroup::Done),
        ];
        let scene = check(&view(rows, 0, 2, 0));
        let strikes: Vec<i32> = scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Rule {
                    w, dotted: false, ..
                } if *w == crate::font::measure(Face::Row, "Order oat milk") => Some(*w),
                _ => None,
            })
            .collect();
        assert_eq!(strikes.len(), 1);
        let open_strikes = scene.items.iter().filter(|item| {
            matches!(item, Item::Rule { w, dotted: false, .. } if *w == crate::font::measure(Face::Row, "Open one"))
        });
        assert_eq!(open_strikes.count(), 0, "an open task is not struck");
    }

    #[test]
    fn the_cursor_row_is_inverted_and_carries_no_rule() {
        let rows = vec![
            task(1, "One", TaskGroup::Today),
            task(2, "Two", TaskGroup::Today),
            task(3, "Three", TaskGroup::Today),
        ];
        let scene = check(&view(rows, 0, 3, 1));
        assert_eq!(
            bands(&scene),
            vec![(ROWS_TOP + HEADING_H + TASK_H, TASK_H - 1)]
        );
        assert_eq!(
            rule_ys(&scene).len(),
            2,
            "a rule under every row but the cursor's"
        );
    }

    #[test]
    fn an_empty_list_says_so_and_labels_only_back() {
        let view = TasksView {
            scope: TasksScope::View(TasksFilter::All),
            rows: Vec::new(),
            window: Window {
                first: 0,
                total: 0,
                cursor: None,
            },
            open: 0,
            chrome: chrome(),
        };
        let scene = check(&view);
        let words = words(&scene);
        assert!(words.iter().any(|w| w == EN.tasks_empty));
        assert!(words.iter().any(|w| w == "BACK"));
        assert!(!words
            .iter()
            .any(|w| w == "UP" || w == "DOWN" || w == "DONE"));
        assert!(bands(&scene).is_empty());
    }

    #[test]
    fn b_long_says_open_on_a_done_task_and_done_on_an_open_one() {
        let mut closed = task(2, "Closed one", TaskGroup::Today);
        closed.done = true;
        let rows = vec![task(1, "Open one", TaskGroup::Today), closed];
        let on_open = words(&check(&view(rows.clone(), 0, 2, 0)));
        assert!(on_open.iter().any(|w| w == "DONE"));
        let on_done = words(&check(&view(rows, 0, 2, 1)));
        assert!(on_done.iter().any(|w| w == "OPEN"));
        assert!(!on_done.iter().any(|w| w == "DONE"));
    }

    #[test]
    fn a_project_names_itself_in_the_header() {
        let mut view = view(vec![task(1, "One", TaskGroup::Today)], 0, 1, 0);
        view.scope = TasksScope::Project("microNOTA".to_string());
        let words = words(&check(&view));
        assert!(words.iter().any(|w| w == "MICRONOTA"));
    }

    #[test]
    fn the_cursor_row_stays_on_the_screen_when_five_groups_fill_the_window() {
        let groups = [
            TaskGroup::Overdue,
            TaskGroup::Today,
            TaskGroup::Upcoming,
            TaskGroup::NoDate,
            TaskGroup::Done,
        ];
        let rows: Vec<TaskLine> = groups
            .into_iter()
            .enumerate()
            .map(|(i, group)| task(i as u32 + 1, &format!("Task {i}"), group))
            .collect();
        for cursor in 0..groups.len() {
            let scene = check(&view(rows.clone(), 0, groups.len(), cursor));
            let bands = bands(&scene);
            assert_eq!(bands.len(), 1, "cursor {cursor}");
            let (y, h) = bands[0];
            assert!(
                y >= ROWS_TOP && y + h < STATUS_Y,
                "cursor {cursor}: {y} {h}"
            );
        }
    }

    #[test]
    fn rows_given_way_follow_the_headings_and_the_cursor() {
        let one_each: Vec<TaskLine> = [
            TaskGroup::Overdue,
            TaskGroup::Today,
            TaskGroup::Upcoming,
            TaskGroup::NoDate,
            TaskGroup::Done,
        ]
        .into_iter()
        .enumerate()
        .map(|(i, g)| task(i as u32 + 1, "T", g))
        .collect();
        assert_eq!(rows_given_way(&view(one_each.clone(), 0, 5, 3)), 0);
        assert_eq!(rows_given_way(&view(one_each, 0, 5, 4)), 1);
        let one_group: Vec<TaskLine> = (1..=5).map(|n| task(n, "T", TaskGroup::Today)).collect();
        assert_eq!(rows_given_way(&view(one_group, 0, 5, 4)), 0);
    }

    /// The dotted rules of the content box (the rail's chord entry has one of its own).
    fn rule_ys(scene: &Scene) -> Vec<i32> {
        let content = shell::content_box(Rail::Expanded);
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Rule {
                    x, y, dotted: true, ..
                } if *x >= content.x => Some(*y),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn six_rows_of_one_group_all_fit_under_the_one_heading() {
        let rows: Vec<TaskLine> = (1..=6).map(|n| task(n, "T", TaskGroup::Today)).collect();
        const _: () = assert!(ROWS_TOP + HEADING_H + 6 * TASK_H <= STATUS_Y);
        let scene = check(&view(rows, 0, 6, 2));
        assert_eq!(
            rule_ys(&scene).len(),
            5,
            "a rule under every row but the cursor's"
        );
        assert_eq!(bands(&scene).len(), 1);
        assert_eq!(
            bands(&scene)[0],
            (ROWS_TOP + HEADING_H + 2 * TASK_H, TASK_H - 1)
        );
    }

    #[test]
    fn a_window_of_six_draws_only_whole_rows_and_keeps_the_cursor_on_the_screen() {
        let groups = [
            TaskGroup::Overdue,
            TaskGroup::Today,
            TaskGroup::Upcoming,
            TaskGroup::NoDate,
            TaskGroup::Done,
            TaskGroup::Done,
        ];
        let rows: Vec<TaskLine> = groups
            .into_iter()
            .enumerate()
            .map(|(i, group)| task(i as u32 + 1, &format!("Task {i}"), group))
            .collect();
        for cursor in 0..groups.len() {
            let scene = check(&view(rows.clone(), 0, 20, cursor));
            let bands = bands(&scene);
            assert_eq!(bands.len(), 1, "cursor {cursor}");
            assert!(
                bands[0].0 >= ROWS_TOP && bands[0].0 + bands[0].1 < STATUS_Y,
                "cursor {cursor}: {bands:?}"
            );
            assert!(
                rule_ys(&scene).iter().all(|&y| y < STATUS_Y),
                "cursor {cursor}: a row is cut at the bottom"
            );
        }
    }

    #[test]
    fn a_long_list_shows_the_scroll_indicator_and_a_short_one_does_not() {
        let rows: Vec<TaskLine> = (1..=5).map(|n| task(n, "T", TaskGroup::Today)).collect();
        let short = check(&view(rows.clone(), 0, 5, 2));
        let long = check(&view(rows, 3, 12, 5));
        let tracks = |scene: &Scene| {
            scene
                .items
                .iter()
                .filter(|item| matches!(item, Item::VRule { dotted: true, .. }))
                .count()
        };
        assert_eq!(tracks(&short), 0);
        assert_eq!(tracks(&long), 1);
    }

    #[test]
    fn a_date_after_the_week_reads_day_and_month() {
        let mut row = task(1, "Later", TaskGroup::Upcoming);
        row.due = DueLabel::Date(CivilDate::new(2026, 11, 3).expect("date"));
        let words = words(&check(&view(vec![row], 0, 1, 0)));
        assert!(words.iter().any(|w| w == "03 NOV"), "{words:?}");
    }

    #[test]
    fn the_view_model_is_dispatched_to_the_drawer() {
        let view = view(vec![task(1, "One", TaskGroup::Today)], 0, 1, 0);
        let model = nota_core::view::ViewModel::TaskList(view.clone());
        assert_eq!(crate::view_with(&model, &EN), task_list(&view, &EN));
    }

    fn today_rows(n: u32) -> Vec<TaskLine> {
        (1..=n)
            .map(|n| task(n, "Call the dentist", TaskGroup::Today))
            .collect()
    }

    #[test]
    fn a_list_longer_than_its_rows_hints_the_next_row_and_one_that_fits_does_not() {
        let scene = check(&view(today_rows(8), 0, 12, 2));
        // One heading and six rows fill the screen; the seventh would end under the edge.
        let end = ROWS_TOP + HEADING_H + 6 * TASK_H;
        let blocks = hint_blocks(&scene);
        assert_eq!(blocks.len(), 1, "the title of the next row");
        assert!(blocks.iter().all(|&(_, y, _, _)| y >= end), "{blocks:?}");
        assert!(hint_blocks(&check(&view(today_rows(5), 0, 5, 2))).is_empty());
        assert!(hint_blocks(&check(&view(today_rows(6), 0, 6, 2))).is_empty());
    }

    #[test]
    fn a_next_row_that_opens_a_group_is_hinted_with_its_heading() {
        let mut rows = today_rows(6);
        rows.push(task(7, "Order oat milk", TaskGroup::Upcoming));
        let blocks = hint_blocks(&check(&view(rows, 0, 9, 2)));
        let heading_w = font::measure(Face::Label, EN.group_upcoming);
        let inner = shell::content_inner(Rail::Expanded);
        assert_eq!(blocks.len(), 2, "the heading's word and the row's title");
        assert_eq!(
            (blocks[0].0, blocks[0].2),
            (inner.x, heading_w),
            "{blocks:?}"
        );
    }
    /// A parent's list; the rows of a sub-project's section carry its name, the
    /// section opens with it in place of a group's word and a window that starts inside the
    /// section draws it too.
    fn parent_view(first: usize, cursor: usize) -> TasksView {
        let mut rows = vec![
            task(1, "Own open", TaskGroup::Upcoming),
            task(2, "Own done", TaskGroup::Done),
            task(3, "Alpha one", TaskGroup::NoDate),
            task(4, "Alpha two", TaskGroup::Done),
            task(5, "Beta one", TaskGroup::Upcoming),
        ];
        for (at, under) in [(2, "Alpha"), (3, "Alpha"), (4, "Beta")] {
            rows[at].under = Some(under.to_string());
        }
        for (at, starts) in [(0, true), (1, true), (2, true), (3, false), (4, true)] {
            rows[at].starts_group = starts;
        }
        TasksView {
            scope: TasksScope::Project("Work".to_string()),
            window: Window {
                first,
                total: 5,
                cursor: Some(cursor),
            },
            open: 3,
            rows: rows.split_off(first),
            chrome: chrome(),
        }
    }

    #[test]
    fn a_sub_projects_section_opens_with_its_name_and_has_no_group_headings() {
        let scene = check(&parent_view(0, 0));
        let words = content_words(&scene);
        for heading in ["UPCOMING", "DONE", "ALPHA", "BETA"] {
            assert_eq!(
                words.iter().filter(|w| *w == heading).count(),
                1,
                "{heading}: {words:?}"
            );
        }
        assert!(!words.iter().any(|w| w == "NO DATE"), "{words:?}");
        assert!(
            words.iter().any(|w| w == "WORK"),
            "the header names the parent"
        );
    }

    #[test]
    fn a_window_that_starts_inside_a_section_draws_the_sections_name() {
        let scene = check(&parent_view(3, 3));
        let words = content_words(&scene);
        assert!(words.iter().any(|w| w == "ALPHA"), "{words:?}");
        assert!(!words.iter().any(|w| w == "DONE"), "{words:?}");
    }
}

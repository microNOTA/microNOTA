// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Projects: 27 px
//! rows, the title on the first line, the 10-segment bar with `done/total` on the second and the
//! open count at the right (`4 OPEN`); the cursor's row is inverted. The header says `PROJECTS`. A
//! sub-project's row stands below its parent's, its title and bar `CHILD_INDENT` px further in.

use nota_core::format::fmt_ratio;
use nota_core::nav::{self, Screen};
use nota_core::refresh::Tone;
use nota_core::view::{ProjectLine, ProjectsView};

use super::rows::{band, rule, GAP};
use crate::components::{self, PROJECT_BAR_W, PROJECT_CELL_H};
use crate::font::{self, Face};
use crate::scene::{Align, Item, Scene};
use crate::shell::{self, HeaderRight, Rect, ROWS_TOP, STATUS_Y};
use crate::strings::Strings;

const PROJECT_H: i32 = 27;
/// The two lines of a row.
const LINE1_DY: i32 = 2;
const LINE2_DY: i32 = 15;
/// How far a sub-project's title and bar stand in from its parent's.
const CHILD_INDENT: i32 = 8;
/// The room for `done/total`.
const RATIO_W: i32 = 40;

pub fn project_list(view: &ProjectsView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let right = HeaderRight {
        context: strings.section_projects,
        icon: view.chrome.web.map(shell::web_icon),
        battery: shell::battery_step(&view.chrome.battery),
        todo: false,
        glyph: view.chrome.glyph,
        update: false,
    };
    let labels = nav::labels(&Screen::Projects, &view.label_state());
    scene.extend(shell::frame(&labels, view.chrome.rail, &right, strings));
    let content = shell::content_box(view.chrome.rail);
    let inner = shell::content_inner(view.chrome.rail);
    let mut cursor_band = None;
    let mut shown = 0;
    for (index, project) in view.rows.iter().enumerate() {
        let y = ROWS_TOP + PROJECT_H * index as i32;
        if y + PROJECT_H > STATUS_Y {
            break;
        }
        let cursor = view.window.cursor == Some(view.window.first + index);
        project_row(&mut scene, project, inner, y, cursor, strings);
        if cursor {
            cursor_band = Some(band(content, y, PROJECT_H - 1));
        } else {
            rule(&mut scene, content, y + PROJECT_H - 1);
        }
        shown += 1;
    }
    scene.extend(components::scroll_indicator(
        view.window.first,
        shown,
        view.window.total,
    ));
    if view.window.first + shown < view.window.total && shown > 0 {
        let last = ROWS_TOP + PROJECT_H * (shown as i32 - 1);
        shell::next_row_hint(&mut scene, inner, (last, PROJECT_H), PROJECT_H);
    }
    scene.extend(cursor_band);
    scene
}

fn project_row(
    scene: &mut Scene,
    project: &ProjectLine,
    inner: Rect,
    y: i32,
    cursor: bool,
    strings: &Strings,
) {
    let indent = if project.child { CHILD_INDENT } else { 0 };
    scene.push(Item::title(
        inner.x + indent,
        y + LINE1_DY,
        inner.w - indent,
        Face::Row,
        &project.title,
        cursor,
    ));
    let bar_y = y + LINE2_DY;
    scene.extend(components::project_bar(
        inner.x + indent,
        bar_y,
        project.segments,
    ));
    let label_y = shell::label_y_centred(bar_y, PROJECT_CELL_H);
    let ratio = fmt_ratio(project.done, project.total);
    scene.push(Item::line(
        inner.x + indent + PROJECT_BAR_W + GAP,
        label_y,
        RATIO_W,
        Align::Left,
        Face::Label,
        &ratio,
        false,
    ));
    let open = strings.fmt_plural(project.open, strings.caption_open);
    let open_w = font::measure(Face::Label, &open);
    scene.push(Item::line(
        inner.right() - open_w,
        label_y,
        open_w,
        Align::Right,
        Face::Label,
        &open,
        false,
    ));
}

#[cfg(test)]
mod tests {
    use nota_core::agenda::model::ProjectId;
    use nota_core::nav::Rail;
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

    fn project(n: u32, title: &str, done: u32, total: u32) -> ProjectLine {
        ProjectLine {
            id: ProjectId::new(n).expect("id"),
            title: title.to_string(),
            done,
            total,
            open: total - done,
            segments: (done * 10).checked_div(total).unwrap_or(0) as u8,
            child: false,
        }
    }

    fn view(rows: Vec<ProjectLine>, first: usize, total: usize, cursor: usize) -> ProjectsView {
        ProjectsView {
            rows,
            window: Window {
                first,
                total,
                cursor: Some(cursor),
            },
            chrome: chrome(),
        }
    }

    fn check(view: &ProjectsView) -> Scene {
        let scene = project_list(view, &EN);
        assert_valid(&scene);
        let right = HeaderRight {
            context: EN.section_projects,
            icon: None,
            battery: shell::battery_step(&view.chrome.battery),
            todo: false,
            glyph: view.chrome.glyph,
            update: false,
        };
        let labels = nav::labels(&Screen::Projects, &view.label_state());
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

    fn sample() -> Vec<ProjectLine> {
        vec![
            project(1, "Inbox", 2, 5),
            project(2, "microNOTA", 7, 12),
            project(3, "House", 0, 3),
            project(4, "Holiday in Portugal", 4, 4),
        ]
    }

    #[test]
    fn a_row_has_its_title_the_ratio_and_the_open_count() {
        let scene = check(&view(sample(), 0, 4, 1));
        let words = words(&scene);
        for word in [
            "Inbox",
            "microNOTA",
            "2/5",
            "7/12",
            "3 OPEN",
            "5 OPEN",
            "0 OPEN",
        ] {
            assert!(words.iter().any(|w| w == word), "{word}: {words:?}");
        }
        assert!(words.iter().any(|w| w == EN.section_projects));
    }

    #[test]
    fn a_row_draws_the_bar_of_its_segments() {
        let x = shell::content_inner(Rail::Expanded).x;
        let bar = |segments| components::project_bar(x, ROWS_TOP + LINE2_DY, segments);
        let scene = check(&view(vec![project(1, "Half", 5, 10)], 0, 1, 0));
        assert!(bar(5).iter().all(|item| scene.items.contains(item)));
        assert!(!bar(4).iter().all(|item| scene.items.contains(item)));
        assert!(!bar(6).iter().all(|item| scene.items.contains(item)));
    }

    #[test]
    fn the_cursor_row_is_inverted_and_the_others_carry_a_rule() {
        let scene = check(&view(sample(), 0, 4, 2));
        let content = shell::content_box(Rail::Expanded);
        let bands: Vec<_> = scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Invert { x, y, h, .. } if *x >= content.x => Some((*y, *h)),
                _ => None,
            })
            .collect();
        assert_eq!(bands, vec![(ROWS_TOP + 2 * PROJECT_H, PROJECT_H - 1)]);
        let rules = scene
            .items
            .iter()
            .filter(|item| matches!(item, Item::Rule { dotted: true, .. }))
            .count();
        assert_eq!(rules, 3);
    }

    #[test]
    fn a_lone_project_labels_only_back_and_open() {
        let words = words(&check(&view(vec![project(1, "Inbox", 0, 0)], 0, 1, 0)));
        assert!(words.iter().any(|w| w == "BACK"));
        assert!(words.iter().any(|w| w == "OPEN"));
        assert!(!words.iter().any(|w| w == "UP" || w == "DOWN"));
    }

    #[test]
    fn more_projects_than_rows_show_the_scroll_indicator() {
        let scene = check(&view(sample(), 2, 9, 4));
        assert!(scene
            .items
            .iter()
            .any(|item| matches!(item, Item::VRule { dotted: true, .. })));
    }

    #[test]
    fn the_view_model_is_dispatched_to_the_drawer() {
        let view = view(sample(), 0, 4, 0);
        let model = nota_core::view::ViewModel::ProjectList(view.clone());
        assert_eq!(crate::view_with(&model, &EN), project_list(&view, &EN));
    }

    #[test]
    fn six_rows_fill_the_screen_and_the_seventh_is_not_drawn() {
        const _: () = assert!(ROWS_TOP + 6 * PROJECT_H <= STATUS_Y);
        const _: () = assert!(ROWS_TOP + 7 * PROJECT_H > STATUS_Y);
        let rows: Vec<ProjectLine> = (1..=7).map(|n| project(n, "P", 1, 4)).collect();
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
        let rows = |n| (1..=n).map(|n| project(n, "P", 1, 4)).collect::<Vec<_>>();
        let blocks = hint_blocks(&check(&view(rows(6), 0, 9, 2)));
        assert_eq!(
            blocks.len(),
            1,
            "the title; the second line is under the edge"
        );
        assert!(blocks
            .iter()
            .all(|&(_, y, _, _)| y >= ROWS_TOP + 6 * PROJECT_H));
        assert!(hint_blocks(&check(&view(rows(6), 0, 6, 2))).is_empty());
        assert!(hint_blocks(&check(&view(rows(6), 3, 9, 5))).is_empty());
    }

    /// A sub-project's title and bar stand `CHILD_INDENT` further in; its
    /// ratio and open count follow the bar, the open count keeps the right edge.
    #[test]
    fn a_sub_project_stands_in_below_its_parent() {
        let child = ProjectLine {
            child: true,
            ..project(3, "Alpha", 1, 4)
        };
        let rows = vec![project(2, "Work", 3, 9), child, project(4, "Home", 0, 0)];
        let scene = check(&view(rows, 0, 3, 0));
        let x = shell::content_inner(Rail::Expanded).x;
        let title_x = |text: &str| {
            scene.items.iter().find_map(|item| match item {
                Item::Text { x, text: t, .. } if t == text => Some(*x),
                Item::Marquee { x, text: t, .. } if t == text => Some(*x),
                _ => None,
            })
        };
        assert_eq!(title_x("Work"), Some(x));
        assert_eq!(title_x("Alpha"), Some(x + CHILD_INDENT));
        assert_eq!(title_x("Home"), Some(x));
        let bar =
            |at, segments| components::project_bar(at, ROWS_TOP + PROJECT_H + LINE2_DY, segments);
        assert!(bar(x + CHILD_INDENT, 2)
            .iter()
            .all(|item| scene.items.contains(item)));
        assert!(!bar(x, 2).iter().all(|item| scene.items.contains(item)));
        let ratio_x = scene.items.iter().find_map(|item| match item {
            Item::Text { x, text, .. } if text == "1/4" => Some(*x),
            _ => None,
        });
        assert_eq!(ratio_x, Some(x + CHILD_INDENT + PROJECT_BAR_W + GAP));
    }
}

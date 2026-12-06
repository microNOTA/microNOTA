// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Reminder: drawn in ink inside the shell (labels `A: LATER / CLOSE`, `B: - / DONE` or `OK`) and inverted
//! as a whole at the end, like Recording, so it is unmistakable whatever the theme. The bell and
//! `REMINDER 14:00` on top with `1/2` right when several are due, the item's title in TITLE (two
//! lines), its due time or start and place below, no cursor.

use nota_core::format::fmt_ratio;
use nota_core::nav::{self, LabelState, Screen};
use nota_core::refresh::Tone;
use nota_core::view::ReminderView;

use super::rows::{paragraph, MARK, MARK_GAP};
use crate::components;
use crate::font::{self, Face};
use crate::icons::Icon;
use crate::scene::{Align, Item, Paint, Scene};
use crate::shell::{self, HeaderRight};
use crate::strings::Strings;

const TOP_Y: i32 = 26;
const TITLE_Y: i32 = 44;
const TITLE_LINES: usize = 2;
const PLACE_LINES: usize = 2;
const GAP: i32 = 6;
/// The bell's distance from `REMINDER` (the mark gap and the glyph's own side bearing).
const BELL_TEXT_GAP: i32 = 2;

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// How wide the bar is that stands where a hidden title would.
const HIDDEN_W: i32 = 110;

/// The hatched bar of a reminder while locked: the first title line's capitals, in the title's place.
pub(crate) fn hidden_title(view: &ReminderView) -> Item {
    let (top, cap) = components::cap_box(Face::Title);
    Item::Rect {
        x: shell::content_inner(view.chrome.rail).x,
        y: TITLE_Y + top,
        w: HIDDEN_W,
        h: cap,
        paint: Paint::Hatch,
        outline: false,
    }
}

/// The header names nothing: the screen is its own title.
pub fn reminder(view: &ReminderView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Inverted);
    let labels = nav::labels(
        &Screen::Reminder { event: view.event },
        &LabelState::default(),
    );
    let right = HeaderRight {
        context: Default::default(),
        icon: view.chrome.web.map(shell::web_icon),
        battery: shell::battery_step(&view.chrome.battery),
        todo: false,
        glyph: view.chrome.glyph,
        update: false,
    };
    scene.extend(shell::frame(&labels, view.chrome.rail, &right, strings));
    let inner = shell::content_inner(view.chrome.rail);
    let label_h = Face::Label.metrics().line_height;
    scene.push(Item::icon(
        inner.x,
        TOP_Y + (label_h - MARK) / 2,
        Icon::TaskBell,
        false,
    ));
    let head_x = inner.x + MARK + MARK_GAP + BELL_TEXT_GAP;
    scene.push(Item::line(
        head_x,
        TOP_Y,
        inner.right() - head_x,
        Align::Left,
        Face::Label,
        &strings.fmt_reminder_head(view.at),
        false,
    ));
    if view.several() {
        scene.push(Item::line(
            inner.x,
            TOP_Y,
            inner.w,
            Align::Right,
            Face::Label,
            &fmt_ratio(count(view.position.0), count(view.position.1)),
            false,
        ));
    }
    let title_h = Face::Title.metrics().line_height;
    let lines = font::wrap(Face::Title, &view.title, inner.w, TITLE_LINES);
    for (i, line) in lines.iter().enumerate() {
        scene.push(Item::line(
            inner.x,
            TITLE_Y + title_h * i as i32,
            inner.w,
            Align::Left,
            Face::Title,
            line,
            false,
        ));
    }
    let mut y = TITLE_Y + title_h * lines.len().max(1) as i32 + GAP;
    if let Some(when) = strings.fmt_reminder_item_when(view.event, view.date, view.minute) {
        scene.push(Item::line(
            inner.x,
            y,
            inner.w,
            Align::Left,
            Face::Label,
            &when,
            false,
        ));
        y += label_h + GAP;
    }
    if let Some(place) = &view.place {
        paragraph(&mut scene, inner, y, place, PLACE_LINES);
    }
    scene.push(Item::Invert {
        x: 0,
        y: 0,
        w: crate::SCREEN,
        h: crate::SCREEN,
    });
    scene
}

#[cfg(test)]
mod tests {
    use nota_core::date::CivilDate;
    use nota_core::nav::{Label, Rail};
    use nota_core::transcribe::session::Glyph;
    use nota_core::view::Chrome;
    use nota_core::BatteryReading;

    use super::*;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid};

    fn date(day: u8) -> CivilDate {
        CivilDate::new(2026, 10, day).expect("date")
    }

    fn task() -> ReminderView {
        ReminderView {
            event: false,
            title: "Call the dentist".to_string(),
            at: Some((date(22), 14 * 60)),
            date: Some(date(22)),
            minute: Some(14 * 60),
            place: None,
            position: (1, 1),
            chrome: Chrome {
                battery: BatteryReading::new(3900, 80).expect("reading"),
                web: None,
                rail: Rail::Expanded,
                glyph: Glyph::ABSENT,
            },
        }
    }

    fn event() -> ReminderView {
        ReminderView {
            event: true,
            title: "Dentist, the check-up with the night guard".to_string(),
            minute: Some(15 * 60),
            place: Some("Praxis Dr. Meier, Hauptstr. 12".to_string()),
            position: (2, 2),
            ..task()
        }
    }

    fn check(view: &ReminderView) -> Scene {
        let scene = reminder(view, &EN);
        assert_valid(&scene);
        let right = HeaderRight {
            context: Default::default(),
            icon: None,
            battery: shell::battery_step(&view.chrome.battery),
            todo: false,
            glyph: view.chrome.glyph,
            update: false,
        };
        let labels = nav::labels(
            &Screen::Reminder { event: view.event },
            &LabelState::default(),
        );
        let frame = shell::frame(&labels, view.chrome.rail, &right, &EN);
        // the last item inverts the whole screen, the shell included
        let mut body = scene.clone();
        body.items.pop();
        assert_shell_rule(&body, &frame, view.chrome.rail);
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

    #[test]
    fn a_task_says_when_it_was_due_and_an_event_when_it_starts_and_where() {
        let task = words(&check(&task()));
        for expected in ["REMINDER 14:00", "Call the dentist", "DUE THU 14:00"] {
            assert!(task.iter().any(|w| w == expected), "{expected}: {task:?}");
        }
        let event = words(&check(&event()));
        for expected in ["REMINDER 14:00", "THU 15:00"] {
            assert!(event.iter().any(|w| w == expected), "{expected}: {event:?}");
        }
        assert!(event.join(" ").contains("Praxis Dr. Meier, Hauptstr. 12"));
        assert!(!event.iter().any(|w| w.starts_with("DUE")), "{event:?}");
    }

    #[test]
    fn the_position_is_drawn_only_when_several_are_due() {
        assert!(!words(&check(&task())).iter().any(|w| w == "1/1"));
        assert!(words(&check(&event())).iter().any(|w| w == "2/2"));
    }

    #[test]
    fn the_whole_screen_is_inverted_as_the_last_item() {
        for view in [task(), event()] {
            let scene = check(&view);
            assert_eq!(scene.tone, Tone::Inverted);
            assert!(matches!(
                scene.items.last(),
                Some(Item::Invert { x: 0, y: 0, w, h }) if *w == crate::SCREEN && *h == crate::SCREEN
            ));
        }
    }

    #[test]
    fn the_rail_says_later_close_and_done_or_ok() {
        for (view, last) in [(task(), Label::Done), (event(), Label::Ok)] {
            let labels = nav::labels(
                &Screen::Reminder { event: view.event },
                &LabelState::default(),
            );
            assert_eq!(labels.a, [Some(Label::Later), Some(Label::Dismiss)]);
            assert_eq!(labels.b, [None, Some(last)]);
        }
        assert_eq!(EN.label_dismiss, "CLOSE");
    }

    #[test]
    fn an_item_with_no_date_draws_no_due_line_and_no_clock_no_time() {
        let mut view = task();
        view.date = None;
        view.minute = None;
        view.at = None;
        let words = words(&check(&view));
        assert!(words.iter().any(|w| w == EN.reminder_title));
        assert!(!words.iter().any(|w| w.starts_with("DUE")), "{words:?}");
    }
}

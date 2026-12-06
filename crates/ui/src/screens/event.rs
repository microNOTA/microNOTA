// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The event detail, read-only. The title in TITLE up to two lines, the day and time span in LABEL (empty for an
//! undated event: its header says `NO DATE`), then each that is set: the place, the people, the
//! notes (BODY, at most three lines, cut with an ellipsis), and the reminders, each with a bell (the
//! missed bell, struck through, for one that was missed). The bottom row is `MEMO 048`, the screen's one cursor item, when a memo
//! made the event, `source deleted` when it was deleted, and nothing for an event of the page.

use nota_core::agenda::model::ReminderState;
use nota_core::nav::{self, Screen};
use nota_core::refresh::Tone;
use nota_core::view::{EventSpan, EventView, ItemSource};

use super::day::day_context;
use super::rows::{bottom_row, paragraph, MARK, MARK_GAP};
use crate::font::{self, Face};
use crate::icons::Icon;
use crate::scene::{Align, Item, Scene};
use crate::shell::{self, HeaderRight};
use crate::strings::Strings;

const TITLE_Y: i32 = 24;
const TITLE_LINES: usize = 2;
const GAP: i32 = 4;
const NOTES_LINES: usize = 3;
/// A span over midnight (`THU 22 OCT  22:30 - FRI 06:45`) is wider than the column.
const SPAN_LINES: usize = 2;
/// The bell's distance from the reminder's words (the mark gap and the glyph's own side bearing).
const BELL_TEXT_GAP: i32 = 2;

pub fn event(view: &EventView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let labels = nav::labels(&Screen::Event(view.id), &view.label_state());
    let context = match view.span {
        EventSpan::Timed { date, .. } | EventSpan::AllDay { first: date, .. } => day_context(date),
        EventSpan::Undated => strings.group_no_date.to_string(),
    };
    let right = HeaderRight {
        context: &context,
        icon: view.chrome.web.map(shell::web_icon),
        battery: shell::battery_step(&view.chrome.battery),
        todo: false,
        glyph: view.chrome.glyph,
        update: false,
    };
    scene.extend(shell::frame(&labels, view.chrome.rail, &right, strings));
    let inner = shell::content_inner(view.chrome.rail);
    let title_h = Face::Title.metrics().line_height;
    let title = font::wrap(Face::Title, &view.title, inner.w, TITLE_LINES);
    for (i, line) in title.iter().enumerate() {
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
    let mut y = TITLE_Y + title_h * title.len().max(1) as i32 + GAP;
    let label_h = Face::Label.metrics().line_height;
    let span_text = strings.fmt_event_span(view.span);
    // one line as written (its double space is deliberate); only a span over midnight wraps
    let span = if span_text.is_empty() {
        Vec::new()
    } else if font::measure(Face::Label, &span_text) <= inner.w {
        vec![span_text]
    } else {
        font::wrap(Face::Label, &span_text, inner.w, SPAN_LINES)
    };
    for line in &span {
        scene.push(Item::line(
            inner.x,
            y,
            inner.w,
            Align::Left,
            Face::Label,
            line,
            false,
        ));
        y += label_h;
    }
    if !span.is_empty() {
        y += GAP;
    }
    if let Some(place) = &view.place {
        y = paragraph(&mut scene, inner, y, place, 1);
    }
    if !view.people.is_empty() {
        y = paragraph(&mut scene, inner, y, &strings.fmt_people(&view.people), 1);
    }
    if let Some(notes) = &view.notes {
        y = paragraph(&mut scene, inner, y, notes, NOTES_LINES);
    }
    y += GAP;
    for reminder in &view.reminders {
        let icon = if reminder.state == ReminderState::Missed {
            Icon::TaskMissed
        } else {
            Icon::TaskBell
        };
        scene.push(Item::icon(inner.x, y + (label_h - MARK) / 2, icon, false));
        let text_x = inner.x + MARK + MARK_GAP + BELL_TEXT_GAP;
        scene.push(Item::line(
            text_x,
            y,
            inner.right() - text_x,
            Align::Left,
            Face::Label,
            &strings.fmt_reminder_when(reminder.when),
            false,
        ));
        y += label_h;
    }
    match view.source {
        ItemSource::Memo(id) => {
            bottom_row(
                &mut scene,
                view.chrome.rail,
                &strings.fmt_memo_item(id),
                true,
            );
        }
        ItemSource::Deleted => {
            bottom_row(&mut scene, view.chrome.rail, strings.source_deleted, false);
        }
        ItemSource::Page => {}
    }
    scene
}

#[cfg(test)]
mod tests {
    use nota_core::agenda::model::EventId;
    use nota_core::date::CivilDate;
    use nota_core::nav::Rail;
    use nota_core::transcribe::session::Glyph;
    use nota_core::view::{Chrome, ReminderLine, ReminderWhen};
    use nota_core::web::WebIcon;
    use nota_core::{BatteryReading, RecordingId};

    use super::*;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid};

    fn date(day: u8) -> CivilDate {
        CivilDate::new(2026, 10, day).expect("date")
    }

    fn view(span: EventSpan, source: ItemSource) -> EventView {
        EventView {
            id: EventId::new(4).expect("id"),
            title: "Dentist".to_string(),
            span,
            place: None,
            people: Vec::new(),
            notes: None,
            reminders: Vec::new(),
            source,
            chrome: Chrome {
                battery: BatteryReading::new(3900, 80).expect("reading"),
                web: None,
                rail: Rail::Expanded,
                glyph: Glyph::ABSENT,
            },
        }
    }

    fn timed() -> EventSpan {
        EventSpan::Timed {
            date: date(22),
            start_min: 15 * 60,
            end: Some((date(22), 15 * 60 + 30)),
        }
    }

    fn memo(n: u32) -> ItemSource {
        ItemSource::Memo(RecordingId::new(n).expect("id"))
    }

    fn check(view: &EventView) -> Scene {
        let scene = event(view, &EN);
        assert_valid(&scene);
        let labels = nav::labels(&Screen::Event(view.id), &view.label_state());
        let context = match view.span {
            EventSpan::Timed { date, .. } | EventSpan::AllDay { first: date, .. } => {
                day_context(date)
            }
            EventSpan::Undated => EN.group_no_date.to_string(),
        };
        let right = HeaderRight {
            context: &context,
            icon: view.chrome.web.map(shell::web_icon),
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

    fn full() -> EventView {
        let mut shown = view(timed(), memo(48));
        shown.place = Some("Praxis Dr. Meier, Hauptstr. 12".to_string());
        shown.people = vec!["Ana".to_string(), "Jonas".to_string()];
        shown.notes = Some("Bring the insurance card and ask about the night guard.".to_string());
        shown.reminders = vec![
            ReminderLine {
                when: ReminderWhen::Before(60),
                state: ReminderState::Pending,
            },
            ReminderLine {
                when: ReminderWhen::At {
                    date: date(21),
                    minute: 18 * 60,
                },
                state: ReminderState::Missed,
            },
        ];
        shown
    }

    #[test]
    fn a_span_wider_than_the_column_wraps_to_a_second_line_and_a_short_one_stays_whole() {
        let over_midnight = EventSpan::Timed {
            date: date(22),
            start_min: 22 * 60 + 30,
            end: Some((date(23), 6 * 60 + 45)),
        };
        let long = check(&view(over_midnight, memo(52)));
        let line = |scene: &Scene| {
            words(scene)
                .iter()
                .filter(|w| w.contains("22:30") || w.contains("06:45"))
                .count()
        };
        assert_eq!(line(&long), 2, "{:?}", words(&long));
        let short = check(&view(timed(), memo(52)));
        assert_eq!(line(&short), 0);
        assert!(words(&short).contains(&"THU 22 OCT  15:00-15:30".to_string()));
    }

    #[test]
    fn everything_that_is_set_is_drawn_and_nothing_else() {
        let scene = check(&full());
        let words = words(&scene);
        for word in [
            "Dentist",
            "THU 22 OCT  15:00-15:30",
            "Ana, Jonas",
            "1 H BEFORE",
            "WED 18:00",
        ] {
            assert!(words.contains(&word.to_string()), "{word}: {words:?}");
        }
        let bare = self::words(&check(&view(timed(), memo(48))));
        assert!(
            bare.iter()
                .all(|w| !w.contains("BEFORE") && w != "Ana, Jonas"),
            "{bare:?}"
        );
    }

    #[test]
    fn a_missed_reminder_has_the_struck_bell_and_the_others_the_bell() {
        let scene = check(&full());
        let bells: Vec<Icon> = scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Bitmap { icon, .. } => Some(*icon),
                _ => None,
            })
            .filter(|icon| matches!(icon, Icon::TaskBell | Icon::TaskMissed))
            .collect();
        assert_eq!(bells, [Icon::TaskBell, Icon::TaskMissed]);
    }

    #[test]
    fn the_bottom_row_is_the_memo_with_the_cursor_source_deleted_or_nothing() {
        let band = |scene: &Scene| {
            scene
                .items
                .iter()
                .any(|i| matches!(i, Item::Invert { y, .. } if *y > crate::screens::rows::BOTTOM_RULE_Y - 1))
        };
        let with_memo = check(&view(timed(), memo(48)));
        assert!(words(&with_memo).contains(&"MEMO 048".to_string()));
        assert!(band(&with_memo), "the cursor item is inverted");
        let deleted = check(&view(timed(), ItemSource::Deleted));
        assert!(words(&deleted).contains(&"source deleted".to_string()));
        assert!(!band(&deleted));
        let page = check(&view(timed(), ItemSource::Page));
        assert!(!words(&page)
            .iter()
            .any(|w| w.starts_with("MEMO") || w == "source deleted"));
    }

    #[test]
    fn the_labels_say_only_back_without_a_source_memo_and_open_with_one() {
        let has = |scene: &Scene, word: &str| words(scene).iter().any(|w| w == word);
        let with = check(&view(timed(), memo(48)));
        assert!(has(&with, "UP") && has(&with, "DOWN") && has(&with, "OPEN"));
        for source in [ItemSource::Deleted, ItemSource::Page] {
            let without = check(&view(timed(), source));
            assert!(has(&without, "BACK"));
            assert!(!has(&without, "UP") && !has(&without, "DOWN") && !has(&without, "OPEN"));
        }
    }

    #[test]
    fn the_header_is_the_day_or_no_date_for_an_undated_event() {
        assert!(words(&event(&view(timed(), memo(48)), &EN)).contains(&"Thu 22 Oct".to_string()));
        let undated = event(&view(EventSpan::Undated, memo(48)), &EN);
        assert!(words(&undated).contains(&"NO DATE".to_string()));
        let trip = EventSpan::AllDay {
            first: date(22),
            last: date(25),
        };
        assert!(words(&event(&view(trip, memo(48)), &EN)).contains(&"Thu 22 Oct".to_string()));
    }

    #[test]
    fn a_long_title_takes_two_lines_and_long_notes_three_with_an_ellipsis() {
        let mut shown = full();
        shown.title =
            "Appointment with the dentist about the night guard and the crown".to_string();
        shown.notes = Some("word ".repeat(60));
        let scene = check(&shown);
        let lines = |face: Face| {
            scene
                .items
                .iter()
                .filter(|i| matches!(i, Item::Text { face: f, .. } if *f == face))
                .count()
        };
        assert_eq!(lines(Face::Title), 2);
        // the place, the people and three lines of notes
        assert_eq!(lines(Face::Body), 5);
    }

    #[test]
    fn the_web_icon_shows_in_the_header() {
        let mut shown = view(timed(), memo(48));
        shown.chrome.web = Some(WebIcon::Web);
        let scene = check(&shown);
        assert!(scene.items.iter().any(
            |i| matches!(i, Item::Bitmap { icon: Icon::Wifi, y, .. } if *y < shell::HEADER_H)
        ));
    }
}

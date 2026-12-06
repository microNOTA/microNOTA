// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The connections sheet: `SENDING ›`'s connection page as a third page after the outlet (the `connections_page_*` goldens, over pairs of
//! states: not connected, not read yet, read with and without changes waiting, each problem, device full, not synced), the
//! toast of a read that changed items (`connections_changes_*`: the provider over `3 changes`), both drawn by the real card and toast drawers; the
//! Calendar's marker of a read-only subscription's event (`connections_read_only_*`: a 7 px lock at the box's right end) over the real day view and
//! the event detail's bottom row `READ-ONLY · <name>`, composed here until the day view draws them.

use nota_core::agenda::model::EventId;
use nota_core::connect::{Kind, Kinds, Line, Problem, Slot, Status};
use nota_core::date::CivilDate;
use nota_core::nav::{Label, LabelState, Rail};
use nota_core::outlet::state::{Line as OutletLine, Note, Status as OutletStatus};
use nota_core::settings::sending::{ConnCard, Day, Hm, OutletCard, Stamp, Stops};
use nota_core::time::LocalTime;
use nota_core::transcribe::session::Glyph;
use nota_core::view::{
    CalendarView, Chrome, DayEvent, EventSpan, EventView, HomeStats, HomeView, ItemSource,
    MemoCount, SendingView, Span, ToastKind, ToastView,
};
use nota_core::{BatteryReading, Theme};
use nota_ui::scene::{Align, Item, Paint};
use nota_ui::screens::card::sending;
use nota_ui::screens::home::home;
use nota_ui::screens::rows::bottom_row;
use nota_ui::screens::{day, event, toast};
use nota_ui::{Scene, EN};

use crate::{need, Fallible, Fixture};

fn battery() -> BatteryReading {
    BatteryReading::new(3900, 82).unwrap_or_else(BatteryReading::none)
}

// --- the connection page ------------------------------------------------------------------------

/// The real card's third page over `conns`.
fn connection_page(conns: &[ConnCard; 2]) -> Scene {
    let view = SendingView {
        stops: Stops::none(),
        outlet: OutletCard {
            status: OutletStatus {
                line: OutletLine::Idle,
                note: Note::None,
            },
            stamp: None,
        },
        conns: *conns,
        page: 2,
        battery: battery(),
        rail: Rail::Slim,
        glyph: Glyph::ABSENT,
    };
    sending(&view, &EN)
}

fn stamp(day: Day, hour: u8, minute: u8) -> Stamp {
    Stamp {
        day,
        at: Hm { hour, minute },
    }
}

fn not_connected(slot: Slot) -> ConnCard {
    ConnCard::not_connected(slot)
}

fn card(slot: Slot, kind: Kind, line: Line, read: Option<Stamp>) -> ConnCard {
    ConnCard {
        slot,
        kind: Some(kind),
        status: Status {
            line,
            full: 0,
            not_synced: 0,
        },
        read,
    }
}

fn connected(slot: Slot, kind: Kind, read: Option<Stamp>, waiting: u32) -> ConnCard {
    let line = Line::Connected {
        last_read: None,
        waiting,
    };
    card(slot, kind, line, read)
}

fn problem(slot: Slot, kind: Kind, cause: Problem, held: u32) -> ConnCard {
    let line = Line::Problem {
        cause,
        waiting: held,
    };
    card(slot, kind, line, None)
}

fn counts(mut conn: ConnCard, full: u32, not_synced: u32) -> ConnCard {
    conn.status.full = full;
    conn.status.not_synced = not_synced;
    conn
}

/// A pair of states: its name and the two rows.
type Pair = (&'static str, [ConnCard; 2]);

fn pairs() -> Vec<Pair> {
    use Kind::{CalDav, Google, Microsoft};
    use Slot::{Cal, Task};
    let today = Some(stamp(Day::Today, 14, 32));
    let yesterday = Some(stamp(Day::Yesterday, 9, 5));
    let older = Some(stamp(Day::On { day: 21, month: 10 }, 18, 40));
    vec![
        ("none", [not_connected(Cal), not_connected(Task)]),
        (
            "first",
            [connected(Cal, Google, None, 0), not_connected(Task)],
        ),
        (
            "fresh",
            [
                connected(Cal, Google, today, 0),
                connected(Task, Google, today, 2),
            ],
        ),
        (
            "older",
            [
                connected(Cal, Microsoft, yesterday, 12),
                connected(Task, Microsoft, older, 1),
            ],
        ),
        (
            "revoked",
            [
                problem(Cal, Google, Problem::Revoked, 3),
                problem(Task, Google, Problem::Revoked, 0),
            ],
        ),
        (
            "password_server",
            [
                problem(Cal, CalDav, Problem::Password, 0),
                problem(Task, CalDav, Problem::Server, 0),
            ],
        ),
        (
            "certificate_gone",
            [
                problem(Cal, CalDav, Problem::Certificate, 0),
                problem(Task, Microsoft, Problem::Gone, 2),
            ],
        ),
        (
            "gone_permission",
            [
                problem(Cal, Google, Problem::Gone, 0),
                problem(Task, Microsoft, Problem::Permission, 0),
            ],
        ),
        (
            "full",
            [
                counts(connected(Cal, Google, today, 2), 40, 0),
                counts(connected(Task, Google, today, 0), 0, 3),
            ],
        ),
        (
            "worst",
            [
                counts(connected(Cal, Microsoft, yesterday, 12), 40, 3),
                problem(Task, CalDav, Problem::Server, 5),
            ],
        ),
    ]
}

// --- the toast --------------------------------------------------------------------------------------

fn home_scene() -> Fallible<Scene> {
    let view = HomeView {
        now: Some(need(LocalTime::new(2026, 10, 22, 14, 32, 0), "now")?),
        memos: MemoCount::Count(47),
        stats: Some(HomeStats {
            tasks: 6,
            events: 2,
        }),
        battery: battery(),
        web: None,
        rail: Rail::Expanded,
        shortcuts: LabelState::default().shortcuts,
        glyph: Glyph::ABSENT,
        timeline: [(10 * 60, 11 * 60), (15 * 60, 16 * 60)]
            .map(|(start, end)| Span { start, end })
            .to_vec(),
        zone_missing: false,
        plain_card: false,
        saver: false,
        update: false,
    };
    Ok(home(&view, &EN))
}

/// The real toast of a read that changed `n` items, over Home.
fn toast_over(home: &Scene, kinds: Kinds, n: u32) -> Scene {
    toast::over(
        home.clone(),
        &ToastView::new(ToastKind::Synced(n, kinds)),
        &EN,
    )
}

// --- the Calendar's marker --------------------------------------------------------------------------

const SUBSCRIBED: [&str; 2] = ["School holiday", "Yoga class"];

fn chrome() -> Chrome {
    Chrome {
        battery: battery(),
        web: None,
        rail: Rail::Expanded,
        glyph: Glyph::ABSENT,
    }
}

fn thursday() -> Fallible<CivilDate> {
    need(CivilDate::new(2026, 10, 22), "date")
}

fn day_event(n: u32, title: &str, span: Option<(u16, u16)>) -> Fallible<DayEvent> {
    let (start_min, end_min) = span.unwrap_or((0, 24 * 60));
    Ok(DayEvent {
        id: need(EventId::new(n), "event id")?,
        title: title.to_string(),
        all_day: span.is_none(),
        start_min,
        end_min,
        point: false,
        began_before: false,
        ends_after: false,
    })
}

/// Thursday with an own and a subscribed all-day event and a subscribed class among the own events.
fn day_view(cursor: Option<usize>) -> Fallible<CalendarView> {
    Ok(CalendarView {
        day: Some(thursday()?),
        is_today: true,
        events: vec![
            day_event(1, "Ana's birthday", None)?,
            day_event(2, SUBSCRIBED[0], None)?,
            day_event(3, "Sprint review", Some((10 * 60, 11 * 60)))?,
            day_event(4, SUBSCRIBED[1], Some((12 * 60 + 30, 13 * 60 + 30)))?,
            day_event(5, "Dentist", Some((15 * 60, 15 * 60 + 30)))?,
        ],
        cursor,
        hours: (8, 18),
        now_min: Some(14 * 60 + 32),
        due: 2,
        still: false,
        alone: false,
        chord: Some(Label::Week),
        chrome: chrome(),
    })
}

/// The smallest outline box around the title `title`: its index and rectangle.
fn box_of(scene: &Scene, title: &str) -> Option<(usize, i32, i32, i32, i32)> {
    let (tx, ty) = scene.items.iter().find_map(|item| match item {
        // the band's titles arrive cut (`School h…`)
        Item::Text { x, y, text, .. } if title.starts_with(text.trim_end_matches('…')) => {
            Some((*x, *y))
        }
        _ => None,
    })?;
    scene
        .items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| match item {
            Item::Rect {
                x,
                y,
                w,
                h,
                outline: true,
                ..
            // a title's top sits above its box by the face's top bearing
            } if tx > *x && tx < x + w && ty + 4 >= *y && ty < y + h => Some((i, *x, *y, *w, *h)),
            _ => None,
        })
        .min_by_key(|&(_, _, _, w, h)| w * h)
}

/// A 7 px lock, the list marks' size.
const LOCK: [&str; 7] = [
    "..###..", ".#...#.", ".#...#.", "#######", "###.###", "###.###", "#######",
];

/// R2: a lock at the right end of the subscription's boxes, the title shortened to leave it room.
fn lock_marks(mut scene: Scene) -> Scene {
    for title in SUBSCRIBED {
        let Some((i, x, y, w, h)) = box_of(&scene, title) else {
            continue;
        };
        let right = x + w - 3;
        for item in &mut scene.items {
            if let Item::Text {
                x,
                y,
                w,
                face,
                text,
                ..
            } = item
            {
                if title.starts_with(text.trim_end_matches('…')) {
                    *item = Item::line(*x, *y, *w - 7 - 3, Align::Left, *face, title, false);
                }
            }
        }
        let top = y + (h.min(18) - 7) / 2;
        let mut pixels = Vec::new();
        for (row, line) in LOCK.iter().enumerate() {
            for (col, c) in line.chars().enumerate() {
                if c == '#' {
                    pixels.push(Item::Rect {
                        x: right - 7 + col as i32,
                        y: top + row as i32,
                        w: 1,
                        h: 1,
                        paint: Paint::Ink,
                        outline: false,
                    });
                }
            }
        }
        scene.items.splice(i + 1..i + 1, pixels);
    }
    scene
}

/// The subscribed class's detail: an event of no memo, the bottom row naming the subscription.
fn class_detail(row: &str) -> Fallible<Scene> {
    let view = EventView {
        id: need(EventId::new(4), "event id")?,
        title: SUBSCRIBED[1].to_string(),
        span: EventSpan::Timed {
            date: thursday()?,
            start_min: 12 * 60 + 30,
            end: Some((thursday()?, 13 * 60 + 30)),
        },
        place: Some("Studio Nord".to_string()),
        people: Vec::new(),
        notes: Some("Bring a mat.".to_string()),
        reminders: Vec::new(),
        source: ItemSource::Page,
        chrome: Chrome {
            rail: Rail::Slim,
            ..chrome()
        },
    };
    let mut scene = event::event(&view, &EN);
    bottom_row(&mut scene, Rail::Slim, row, false);
    Ok(scene)
}

// --- the fixtures -------------------------------------------------------------------------------------

pub fn fixtures() -> Fallible<Vec<Fixture>> {
    let mut sheets: Vec<(String, Scene, Theme)> = Vec::new();
    let mut add = |name: &str, scene: Scene, theme: Theme| {
        sheets.push((format!("connections_{name}"), scene, theme));
    };

    for (name, conns) in pairs() {
        add(
            &format!("page_{name}"),
            connection_page(&conns),
            Theme::NORMAL,
        );
        if matches!(name, "fresh" | "revoked") {
            add(
                &format!("page_{name}_inverted"),
                connection_page(&conns),
                Theme::INVERTED,
            );
        }
    }

    let home = home_scene()?;
    let changes_toast = |kinds, n| toast_over(&home, kinds, n);
    let google = || Kinds::one(Kind::Google);
    add("changes_google", changes_toast(google(), 3), Theme::NORMAL);
    add(
        "changes_google_inverted",
        changes_toast(google(), 3),
        Theme::INVERTED,
    );
    add(
        "changes_google_one",
        changes_toast(google(), 1),
        Theme::NORMAL,
    );
    add(
        "changes_microsoft_12",
        changes_toast(Kinds::one(Kind::Microsoft), 12),
        Theme::NORMAL,
    );
    add(
        "changes_caldav_120",
        changes_toast(Kinds::one(Kind::CalDav), 120),
        Theme::NORMAL,
    );
    add(
        "changes_both",
        changes_toast(Kinds::two(Kind::Google, Kind::Microsoft), 5),
        Theme::NORMAL,
    );

    let plain = || -> Fallible<Scene> { Ok(day::day(&day_view(Some(2))?, &EN)) };
    let on_class = || -> Fallible<Scene> { Ok(day::day(&day_view(Some(3))?, &EN)) };
    let on_holiday = || -> Fallible<Scene> { Ok(day::day(&day_view(Some(1))?, &EN)) };
    add("read_only_day", lock_marks(plain()?), Theme::NORMAL);
    add(
        "read_only_day_inverted",
        lock_marks(plain()?),
        Theme::INVERTED,
    );
    add(
        "read_only_day_on_class",
        lock_marks(on_class()?),
        Theme::NORMAL,
    );
    add(
        "read_only_day_on_holiday",
        lock_marks(on_holiday()?),
        Theme::NORMAL,
    );
    add(
        "read_only_event",
        class_detail("READ-ONLY · GYM")?,
        Theme::NORMAL,
    );
    add(
        "read_only_event_long",
        class_detail("READ-ONLY · FAMILY AND SCHOOL HOLIDAYS")?,
        Theme::NORMAL,
    );

    Ok(sheets
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(&name, scene, theme))
        .collect())
}

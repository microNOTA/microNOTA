// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The settings sheet: every settings level with the level's name in the header, the taller thin `›` of a sub-menu row,
//! the plain `NOT SET` of the `ZONE` row and Home's inverted `NO ZONE`, the big card with `SENDING`'s text, and the
//! words of battery saver (`SAVER`) and the inverted percent of the low level on Home and Standby. Composed from the
//! real drawers' scenes (the settings tree, Home, Standby); the levels' headers, the `›`, `NOT SET`, Home's `NO ZONE`,
//! the `SENDING ›` row and card (`nota_ui::screens::card`) and the marks of the saver and the low level are the real
//! drawers' own. Still composed here: the rows that have no real row yet (stand-in keys).

use nota_core::nav::Rail;
use nota_core::outlet::state::{Line, Note, Status};
use nota_core::settings::sending::{Hm, OutletCard, Stop, Stops};
use nota_core::settings::ZoneName;
use nota_core::time::LocalTime;
use nota_core::view::{
    HomeStats, HomeView, MemoCount, SendingView, SettingKey, SettingRow, SettingState,
    SettingValue, SettingsLevel, SettingsView, Span, StandbyView, WebUi, WifiState,
    FIRMWARE_VERSION,
};
use nota_core::{BatteryReading, Theme};
use nota_ui::font::{self, Face};
use nota_ui::screens::card;
use nota_ui::screens::home::home;
use nota_ui::screens::settings::{settings, PER_PAGE, ROW_H};
use nota_ui::screens::standby::standby;
use nota_ui::shell::{self, ROWS_TOP};
use nota_ui::{Item, Scene, EN};

use crate::{need, Fallible, Fixture};

// --- the rows of the whole tree ----------------------------------------------------------------

/// What a row shows where the drawer does not draw it yet.
#[derive(Clone, Copy)]
enum Value {
    Text(&'static str),
}

/// A row of the settings tree: the real row, or a stand-in of the same kind of value drawn with
/// the key (and value) the sheet names.
struct Row {
    row: SettingRow,
    key: Option<&'static str>,
    value: Option<Value>,
}

fn real(row: SettingRow) -> Row {
    Row {
        row,
        key: None,
        value: None,
    }
}

fn stand_in(key: SettingKey, value: SettingValue, shown: &'static str) -> Row {
    Row {
        row: SettingRow { key, value },
        key: Some(shown),
        value: None,
    }
}

fn with_value(mut row: Row, value: &'static str) -> Row {
    row.value = Some(Value::Text(value));
    row
}

fn state(zone: Option<ZoneName>) -> SettingState {
    let mut state = SettingState::new(WifiState::Off { saved: 2 }, WebUi::Off);
    state.zone = zone;
    state.transcribe = true;
    state.ui.advanced = true;
    state
}

fn berlin() -> Fallible<ZoneName> {
    Ok(ZoneName::parse("Europe/Berlin").map_err(|_| "zone")?)
}

/// The top level in its order: the tree's own rows (`DEFAULTS ›`, `REMINDERS`,
/// `BAT SAVER` and `SENDING ›` are real).
fn top_rows(state: &SettingState) -> Vec<Row> {
    let mut rows: Vec<Row> = state
        .rows(SettingsLevel::Top)
        .into_iter()
        .map(real)
        .collect();
    let at = |rows: &Vec<Row>, key: SettingKey| rows.iter().position(|r| r.row.key == key);
    let menu = SettingValue::Menu;
    let defaults = SettingKey::Menu(SettingsLevel::Defaults);
    if at(&rows, defaults).is_none() {
        if let Some(i) = at(&rows, SettingKey::Menu(SettingsLevel::Display)) {
            let value = menu.clone();
            rows.insert(
                i,
                real(SettingRow {
                    key: defaults,
                    value,
                }),
            );
        }
    }
    rows
}

/// `DEFAULTS ›`: `EVENT LENGTH` and `MORNING` at their defaults.
fn defaults_rows() -> Vec<Row> {
    let text = SettingValue::Count(0);
    vec![
        with_value(
            stand_in(SettingKey::Refresh, text.clone(), "EVENT LENGTH"),
            "1 H",
        ),
        with_value(stand_in(SettingKey::Refresh, text, "MORNING"), "09:00"),
    ]
}

fn level_rows(state: &SettingState, level: SettingsLevel) -> Vec<Row> {
    match level {
        SettingsLevel::Top => top_rows(state),
        SettingsLevel::Defaults => defaults_rows(),
        _ => state.rows(level).into_iter().map(real).collect(),
    }
}

// --- settings levels ---------------------------------------------------------------------------

struct Level {
    level: SettingsLevel,
    rows: Vec<Row>,
    cursor: usize,
}

impl Level {
    fn new(state: &SettingState, level: SettingsLevel, cursor: usize) -> Level {
        Level {
            level,
            rows: level_rows(state, level),
            cursor,
        }
    }

    fn scene(&self) -> Scene {
        let view = SettingsView {
            level: self.level,
            rows: self.rows.iter().map(|r| r.row.clone()).collect(),
            cursor: self.cursor,
            fw: FIRMWARE_VERSION,
            battery: battery(82),
            rail: Rail::Expanded,
            glyph: Default::default(),
        };
        let mut scene = settings(&view, &EN);
        let first = self.cursor / PER_PAGE * PER_PAGE;
        for (slot, row) in self.rows.iter().enumerate().skip(first).take(PER_PAGE) {
            let slot = slot - first;
            if let Some(key) = row.key {
                set_key(&mut scene, slot, key);
            }
            if let Some(Value::Text(value)) = row.value {
                set_value(&mut scene, slot, value);
            }
        }
        scene
    }
}

fn battery(percent: u8) -> BatteryReading {
    BatteryReading::new(3900, percent).unwrap_or_else(BatteryReading::none)
}

/// The rows' LABEL texts of `slot`, by drawing order: the key first, the value after it.
fn slot_texts(scene: &Scene, slot: usize) -> Vec<usize> {
    let top = ROWS_TOP + ROW_H * slot as i32;
    let left = shell::content_inner(Rail::Slim).x;
    scene
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            matches!(item, Item::Text { x, y, .. } if *y >= top && *y < top + ROW_H && *x >= left)
        })
        .map(|(i, _)| i)
        .collect()
}

fn set_key(scene: &mut Scene, slot: usize, key: &str) {
    if let Some(&i) = slot_texts(scene, slot).first() {
        if let Item::Text { w, text, .. } = &mut scene.items[i] {
            *w = font::measure(Face::Label, key);
            *text = key.to_string();
        }
    }
}

/// The value text of `slot` replaced, its right edge kept.
fn set_value(scene: &mut Scene, slot: usize, value: &str) {
    if let Some(&i) = slot_texts(scene, slot).get(1) {
        if let Item::Text { x, w, text, .. } = &mut scene.items[i] {
            let new_w = font::measure(Face::Label, value);
            *x += *w - new_w;
            *w = new_w;
            *text = value.to_string();
        }
    }
}

// --- the big card and SENDING ------------------------------------------------------------------

/// `SENDING ›`'s card over Settings, the real drawer's, with `stops` and
/// the battery `percent` of the header.
fn sending(stops: &[Stop], percent: u8) -> Scene {
    let mut list = Stops::none();
    for stop in stops {
        list.push(*stop);
    }
    let view = SendingView {
        conns: nota_core::settings::sending::ConnCard::NONE,
        stops: list,
        outlet: OutletCard {
            status: Status {
                line: Line::Idle,
                note: Note::None,
            },
            stamp: None,
        },
        page: 0,
        battery: battery(percent),
        rail: Rail::Slim,
        glyph: Default::default(),
    };
    card::sending(&view, &EN)
}

// --- Home and Standby --------------------------------------------------------------------------

fn now() -> Fallible<LocalTime> {
    need(LocalTime::new(2026, 10, 22, 14, 32, 0), "now")
}

fn timeline() -> Vec<Span> {
    [
        (10 * 60, 11 * 60),
        (12 * 60 + 30, 13 * 60),
        (15 * 60, 15 * 60 + 5),
    ]
    .map(|(start, end)| Span { start, end })
    .to_vec()
}

fn home_view(percent: u8, zone_missing: bool) -> Fallible<HomeView> {
    Ok(HomeView {
        now: Some(now()?),
        memos: MemoCount::Count(47),
        stats: Some(HomeStats {
            tasks: 3,
            events: 2,
        }),
        battery: battery(percent),
        web: None,
        rail: Rail::Expanded,
        shortcuts: nota_core::nav::LabelState::default().shortcuts,
        glyph: Default::default(),
        timeline: timeline(),
        zone_missing,
        plain_card: false,
        saver: false,
        update: false,
    })
}

/// Home with `NO ZONE` marked (the real drawer inverts it).
fn home_zone() -> Fallible<Scene> {
    Ok(home(&home_view(80, true)?, &EN))
}

/// Home at `percent` with battery saver on or off: while saving the caption reads `SAVER`
/// instead of `BAT`, at or below the low-battery level the percent is inverted (both the real drawer's).
fn home_marks(percent: u8, saver: bool) -> Fallible<Scene> {
    let view = HomeView {
        saver,
        ..home_view(percent, false)?
    };
    Ok(home(&view, &EN))
}

/// Standby at `percent`: `SAVER` before the percent while saving, the percent inverted at
/// or below the low-battery level (the real drawer's).
fn standby_marks(percent: u8, saver: bool) -> Fallible<Scene> {
    let view = StandbyView {
        battery_pct: Some(percent),
        now: Some(now()?),
        next_event: None,
        to_transcribe: 0,
        timeline: timeline(),
        saver,
    };
    Ok(standby(&view, &EN))
}

// --- the fixtures ------------------------------------------------------------------------------

pub fn fixtures() -> Fallible<Vec<Fixture>> {
    let saved = state(Some(berlin()?));
    let unset = state(None);
    let mut sheets: Vec<(String, Scene, Theme)> = Vec::new();
    let mut add = |name: &str, scene: Scene, theme: Theme| {
        sheets.push((format!("levels_{name}"), scene, theme));
    };

    // The top level, page by page; the cursor on the zone, on `SENDING ›`, on `DEFAULTS ›`.
    let top = |cursor| Level::new(&saved, SettingsLevel::Top, cursor);
    add("top_1", top(1).scene(), Theme::NORMAL);
    add("top_1_inverted", top(1).scene(), Theme::INVERTED);
    add("top_1_sending", top(6).scene(), Theme::NORMAL);
    add("top_2", top(11).scene(), Theme::NORMAL);
    add("top_3", top(17).scene(), Theme::NORMAL);

    // Every deeper level, its name in the header.
    for level in [
        SettingsLevel::Defaults,
        SettingsLevel::Display,
        SettingsLevel::Buttons,
        SettingsLevel::Advanced,
        SettingsLevel::Reset,
    ] {
        let name = EN.settings_level(level).to_lowercase();
        let scene = Level::new(&saved, level, 0).scene();
        add(&name, scene, Theme::NORMAL);
    }
    let display = Level::new(&saved, SettingsLevel::Display, 1).scene();
    add("display_cursor_inverted", display.clone(), Theme::INVERTED);
    add("display_cursor", display, Theme::NORMAL);
    add("top_2_inverted", top(11).scene(), Theme::INVERTED);

    // The `ZONE` row and Home's mark.
    add(
        "zone_not_set",
        Level::new(&unset, SettingsLevel::Top, 0).scene(),
        Theme::NORMAL,
    );
    let cursor = Level::new(&unset, SettingsLevel::Top, 1).scene();
    add("zone_not_set_cursor", cursor, Theme::NORMAL);
    add("home_zone", home_zone()?, Theme::NORMAL);
    add("home_zone_inverted", home_zone()?, Theme::INVERTED);

    // The big card with `SENDING`'s text.
    add("sending_on", sending(&[], 82), Theme::NORMAL);
    add("sending_on_inverted", sending(&[], 82), Theme::INVERTED);
    add(
        "sending_saver",
        sending(&[Stop::Saver(20)], 20),
        Theme::NORMAL,
    );
    // 18 % with `BAT SAVER` on; the card names the level on show, 20 %
    add(
        "sending_saver_18",
        sending(&[Stop::Saver(20)], 18),
        Theme::NORMAL,
    );
    add(
        "sending_saver_inverted",
        sending(&[Stop::Saver(20)], 20),
        Theme::INVERTED,
    );
    for (name, stops, percent) in [
        ("sending_transcribe_off", &[Stop::TranscribeOff][..], 82),
        ("sending_no_key", &[Stop::NoKey][..], 82),
        ("sending_no_network", &[Stop::NoNetwork][..], 82),
        ("sending_low", &[Stop::BatteryLow, Stop::Saver(10)][..], 10),
        (
            "sending_cooldown",
            &[Stop::Cooldown(Some(Hm {
                hour: 14,
                minute: 47,
            }))][..],
            82,
        ),
        (
            "sending_three",
            &[Stop::TranscribeOff, Stop::NoKey, Stop::NoNetwork][..],
            82,
        ),
    ] {
        add(name, sending(stops, percent), Theme::NORMAL);
    }

    // Battery saver and the low level on Home and Standby.
    for (percent, saver, what) in [
        (80, false, "80"),
        (20, true, "saver"),
        (10, true, "low"),
        (10, false, "low_saver_off"),
    ] {
        add(
            &format!("home_{what}"),
            home_marks(percent, saver)?,
            Theme::NORMAL,
        );
        add(
            &format!("standby_{what}"),
            standby_marks(percent, saver)?,
            Theme::NORMAL,
        );
    }
    add(
        "home_saver_inverted",
        home_marks(20, true)?,
        Theme::INVERTED,
    );

    Ok(sheets
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(&name, scene, theme))
        .collect())
}

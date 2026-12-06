// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sending sheet: `SENDING ›` as two pages (the outlet on page 2), the pull's toast, `RESET › PAGE PASSWORD` (the
//! last row) and its question, the `COSTS ›` row after `ORGANISE` and its card of two blocks. Every fixture calls the
//! real tree or drawer.

use nota_core::boot::ResetScope;
use nota_core::nav::Rail;
use nota_core::outlet::answer::{Class, Problem as Refusal};
use nota_core::outlet::state::{Line, Note, Status};
use nota_core::params::P_PULL_MAX;
use nota_core::settings::sending::{Day, Hm, OutletCard, Stamp, Stop, Stops};
use nota_core::time::{LocalTime, UnixSecs};
use nota_core::usage::{cost, Cost, Prices, Usage};
use nota_core::view::{
    CostsView, HomeStats, HomeView, MemoCount, ResetDialogView, SendingView, SettingKey,
    SettingRow, SettingState, SettingsLevel, SettingsView, Span, ToastKind, ToastView, ViewModel,
    WebUi, WifiState, FIRMWARE_VERSION,
};
use nota_core::{BatteryReading, Theme};
use nota_ui::font::{self, Face};
use nota_ui::screens::card;
use nota_ui::screens::costs::costs;
use nota_ui::screens::dialog::reset_dialog;
use nota_ui::screens::home::home;
use nota_ui::screens::settings::{settings, PER_PAGE, ROW_H};
use nota_ui::screens::toast;
use nota_ui::shell::{self, ROWS_TOP};
use nota_ui::{Item, Scene, EN};

use crate::{need, Fallible, Fixture};

fn battery() -> BatteryReading {
    BatteryReading::new(3900, 82).unwrap_or_else(BatteryReading::none)
}

// --- SENDING › -----------------------------------------------------------------------------------

fn stamp(day: Day, hour: u8, minute: u8) -> Stamp {
    Stamp {
        day,
        at: Hm { hour, minute },
    }
}

/// The real card, on `page`, with `stops` and the outlet's `status` (and the last delivery's time).
fn sending_card(page: usize, stops: &[Stop], status: Status, stamp: Option<Stamp>) -> Scene {
    let mut list = Stops::none();
    for stop in stops {
        list.push(*stop);
    }
    let view = SendingView {
        conns: nota_core::settings::sending::ConnCard::NONE,
        stops: list,
        outlet: OutletCard { status, stamp },
        page,
        battery: battery(),
        rail: Rail::Slim,
        glyph: Default::default(),
    };
    card::sending(&view, &EN)
}

/// The states of page 2: the name of the golden, the status and the last delivery's time.
fn outlet_states() -> Vec<(&'static str, Status, Option<Stamp>)> {
    let last = |class| Note::Last {
        at: UnixSecs::new(0),
        class,
    };
    let today = Some(stamp(Day::Today, 14, 32));
    let waiting = Line::Waiting(12);
    let states = [
        ("off", Line::Off, Note::None, None),
        ("on_new", Line::Idle, Note::None, None),
        ("idle", Line::Idle, last(Class::Delivered), today),
        ("waiting", waiting, last(Class::Delivered), today),
        (
            "waiting_one",
            Line::Waiting(1),
            last(Class::Delivered),
            Some(stamp(Day::Yesterday, 9, 5)),
        ),
        (
            "older",
            waiting,
            last(Class::Delivered),
            Some(stamp(Day::On { day: 21, month: 10 }, 18, 40)),
        ),
        ("try_again", waiting, last(Class::TryAgain), today),
        // the words where no local time can be made, and a refusal that is over
        ("no_time", Line::Idle, last(Class::Delivered), None),
        ("no_time_try_again", waiting, last(Class::TryAgain), None),
        (
            "refused_before",
            waiting,
            last(Class::Problem(Refusal::Token)),
            today,
        ),
        ("token", waiting, Note::Problem(Refusal::Token), None),
        ("not_found", waiting, Note::Problem(Refusal::NotFound), None),
        (
            "certificate",
            waiting,
            Note::Problem(Refusal::Certificate),
            None,
        ),
        ("too_large", waiting, Note::Problem(Refusal::TooLarge), None),
        (
            "unreadable",
            waiting,
            Note::Problem(Refusal::Unreadable),
            None,
        ),
        ("gap", waiting, Note::Gap(Some(34)), None),
        ("gap_unknown", waiting, Note::Gap(None), None),
    ];
    states
        .into_iter()
        .map(|(name, line, note, stamp)| (name, Status { line, note }, stamp))
        .collect()
}

// --- the pull's toast ----------------------------------------------------------------------------

fn now() -> Fallible<LocalTime> {
    need(LocalTime::new(2026, 10, 22, 14, 32, 0), "now")
}

fn home_scene() -> Fallible<Scene> {
    let view = HomeView {
        now: Some(now()?),
        memos: MemoCount::Count(47),
        stats: Some(HomeStats {
            tasks: 6,
            events: 2,
        }),
        battery: battery(),
        web: None,
        rail: Rail::Expanded,
        shortcuts: nota_core::nav::LabelState::default().shortcuts,
        glyph: Default::default(),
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

// --- RESET › and COSTS › rows ---------------------------------------------------------------------

fn state() -> SettingState {
    let mut state = SettingState::new(WifiState::Off { saved: 2 }, WebUi::Off);
    state.transcribe = true;
    state
}

/// The texts of `slot` (key first, value after it).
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

/// A Settings level of `rows` with the cursor on `cursor`; `renamed` gives a stand-in row its key.
fn level(
    level: SettingsLevel,
    rows: Vec<SettingRow>,
    cursor: usize,
    renamed: &[(usize, &str)],
) -> Scene {
    let view = SettingsView {
        level,
        rows,
        cursor,
        fw: FIRMWARE_VERSION,
        battery: battery(),
        rail: Rail::Expanded,
        glyph: Default::default(),
    };
    let mut scene = settings(&view, &EN);
    let first = cursor / PER_PAGE * PER_PAGE;
    for &(row, key) in renamed {
        if row >= first && row < first + PER_PAGE {
            set_key(&mut scene, row - first, key);
        }
    }
    scene
}

/// The row of `PAGE PASSWORD` in `RESET ›` (`USB FLASH` follows it).
fn password_row(rows: &[nota_core::view::SettingRow]) -> usize {
    rows.iter()
        .position(|row| row.key == SettingKey::ResetPassword)
        .unwrap_or_default()
}

/// `RESET ›` with `PAGE PASSWORD` under the cursor: the product's drawer and tree.
fn reset_level() -> Scene {
    let rows = state().rows(SettingsLevel::Reset);
    let cursor = password_row(&rows);
    level(SettingsLevel::Reset, rows, cursor, &[])
}

/// The page password's question over `RESET ›`: the product's reset dialog.
fn password_question() -> Scene {
    let rows = state().rows(SettingsLevel::Reset);
    let under = ViewModel::Settings(SettingsView {
        level: SettingsLevel::Reset,
        cursor: password_row(&rows),
        rows,
        fw: FIRMWARE_VERSION,
        battery: battery(),
        rail: Rail::Expanded,
        glyph: Default::default(),
    });
    reset_dialog(
        &ResetDialogView {
            scope: ResetScope::Password,
            encrypted: false,
            under: Box::new(under),
        },
        &EN,
    )
}

/// The top level with the cursor on `COSTS ›`: the product's drawer and tree.
fn costs_row() -> Fallible<Scene> {
    let rows = state().rows(SettingsLevel::Top);
    let at = need(
        rows.iter().position(|r| r.key == SettingKey::Costs),
        "costs row",
    )?;
    Ok(level(SettingsLevel::Top, rows, at, &[]))
}

// --- the COSTS card --------------------------------------------------------------------------------

/// The money of a block as the sheet shows it: the parts in millionths of a dollar and which of
/// them hold estimated use.
fn money(tx_micro: u64, org_micro: u64, tx_estimated: bool, org_estimated: bool) -> Cost {
    Cost {
        tx_micro,
        org_micro,
        tx_estimated,
        org_estimated,
    }
}

/// The real card over `month` and `total`.
fn costs_card(month: Cost, total: Cost) -> Scene {
    let view = CostsView {
        month,
        total,
        battery: battery(),
        rail: Rail::Slim,
        glyph: Default::default(),
    };
    costs(&view, &EN)
}

/// The usage priced at the reference prices: this month 42 audio minutes and 1.8 M input
/// and 0.6 M output tokens, everything 82 minutes and 2.0 M and 0.7 M.
fn priced_usage() -> (Cost, Cost) {
    let mut month = Usage::transcribed(42 * 60);
    month.add(&Usage::tokens(1_800_000, 600_000));
    let mut total = month;
    total.add(&Usage::transcribed(40 * 60));
    total.add(&Usage::tokens(200_000, 100_000));
    let prices = Prices::REFERENCE;
    (cost(&month, &prices), cost(&total, &prices))
}

// --- the fixtures ----------------------------------------------------------------------------------

pub fn fixtures() -> Fallible<Vec<Fixture>> {
    let mut sheets: Vec<(String, Scene, Theme)> = Vec::new();
    let mut add = |name: &str, scene: Scene, theme: Theme| {
        sheets.push((format!("sending_{name}"), scene, theme));
    };

    // SENDING ›: two pages, the outlet on the second.
    let idle = Status {
        line: Line::Idle,
        note: Note::None,
    };
    let three = [Stop::TranscribeOff, Stop::NoKey, Stop::NoNetwork];
    add("page_1", sending_card(0, &[], idle, None), Theme::NORMAL);
    add(
        "page_1_inverted",
        sending_card(0, &[], idle, None),
        Theme::INVERTED,
    );
    add(
        "page_1_three",
        sending_card(0, &three, idle, None),
        Theme::NORMAL,
    );
    for (name, status, stamp) in outlet_states() {
        let page_2 = || sending_card(1, &[], status, stamp);
        add(name, page_2(), Theme::NORMAL);
        if name == "token" {
            add("token_inverted", page_2(), Theme::INVERTED);
        }
    }

    // The pull's toast over Home; 50 is the most one pull takes.
    let home = home_scene()?;
    for (name, count, theme) in [
        ("toast_pulled", 3, Theme::NORMAL),
        ("toast_pulled_inverted", 3, Theme::INVERTED),
        ("toast_pulled_one", 1, Theme::NORMAL),
        ("toast_pulled_max", P_PULL_MAX, Theme::NORMAL),
    ] {
        // the product's drawer, not a copy of it
        let view = ToastView::new(ToastKind::Pulled(count));
        add(name, toast::over(home.clone(), &view, &EN), theme);
    }

    // RESET › with PAGE PASSWORD last, and its question.
    add("reset", reset_level(), Theme::NORMAL);
    add("reset_inverted", reset_level(), Theme::INVERTED);
    for (name, theme) in [
        ("reset_question", Theme::NORMAL),
        ("reset_question_inverted", Theme::INVERTED),
    ] {
        add(name, password_question(), theme);
    }

    // COSTS › after ORGANISE, and its card: `$1.37` and `$12.40` with their parts, an empty month,
    // and the same with the estimated parts marked.
    add("costs_row", costs_row()?, Theme::NORMAL);
    let (month, total) = (
        money(250_000, 1_120_000, false, false),
        money(3_100_000, 9_300_000, false, false),
    );
    add("costs", costs_card(month, total), Theme::NORMAL);
    add(
        "costs_empty",
        costs_card(Cost::default(), total),
        Theme::NORMAL,
    );
    let guessed = || {
        costs_card(
            money(250_000, 1_120_000, false, true),
            money(3_100_000, 9_300_000, false, true),
        )
    };
    add("costs_guessed", guessed(), Theme::NORMAL);
    add("costs_guessed_inverted", guessed(), Theme::INVERTED);

    // 42 audio minutes and known token counts this month (September), 82 minutes in all;
    // the card says `$0.67` (0.19 and 0.48) and `$0.92`. `ui`'s test works the amounts out.
    let (month, total) = priced_usage();
    add("costs_priced", costs_card(month, total), Theme::NORMAL);
    add(
        "costs_priced_inverted",
        costs_card(month, total),
        Theme::INVERTED,
    );

    Ok(sheets
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(&name, scene, theme))
        .collect())
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The settings tree
//! a level holds rows, a row is a setting, an action or a sub-menu that opens the next level.
//!
//! The rows of a level are fixed lists; only `ADVANCED ›` depends on a value (`adv`, shown while
//! the `ADVANCED` toggle is on). A level appears as a row once it has rows of its own: `SENDING ›`
//!  joins the top level after `TRANSCRIBE` and opens the card, not a level (`COSTS ›` is the second such card, after `ORGANISE`; then `REMINDERS` and `BAT SAVER`),
//! `DRAW MODE` is the second row of `ADVANCED ›`. `UPDATE ›` after `WEB UI` and
//! `ABOUT ›` last, two cards like `SENDING ›`; each joins the tree only once the device has what it shows ([`Present`]: no row
//! before it works), so `rows` picks one of the top level's sixteen forms. `LOCK` (`OFF`/`ON`, before `ADVANCED`) joins with
//! `App::set_lock`, `USB DRIVE` with its task.
//!
//! `SettingsLevel`, `SettingKey` and `rows(level, &UiSettings, Present)` are the tree as data;
//! `Screen::Settings(level)` shows a level, NVS `adv` keeps the advanced switch. `SettingKey::ResetPassword`
//! is the third row of `RESET ›`, `UsbFlash` the last.
//!
//! `SettingKey::Menu(level)` is a sub-menu row, `Advanced` the toggle, `ResetSettings`/`ResetAll`
//! the two reset rows; `row_kind()` gives the B long label for the App and the drawer. `SettingKey`
//! is re-exported by `view`. `Screen::SETTINGS` is the top level and `is_settings()` any level (a
//! const cannot be a match pattern: write `Screen::Settings(_)`). There are no row counts any more
//! (`SettingKey::ALL`/`REAL`/`PRODUCT` and `SettingRow::real(..)` are gone): a test finds a row by
//! `tree::rows(..).position(..)`. A new row: add it to its level's array here, its value to
//! `SettingState::value`, its action to `app/settings.rs::set_row` and its word to
//! `nota_ui::strings`. Each reset row asks one question (`open_reset_dialog(now, scope)`).

use super::UiSettings;
use crate::nav::SettingsRow;

/// A level of the tree; the screen is `Screen::Settings(level)`, its header names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsLevel {
    /// `SETTINGS`, the level the long chord and the Menu open.
    Top,
    Defaults,
    Display,
    Buttons,
    Advanced,
    Reset,
}

impl SettingsLevel {
    pub const ALL: [SettingsLevel; 6] = [
        SettingsLevel::Top,
        SettingsLevel::Defaults,
        SettingsLevel::Display,
        SettingsLevel::Buttons,
        SettingsLevel::Advanced,
        SettingsLevel::Reset,
    ];
}

/// A row of Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKey {
    Wifi,
    /// The saved zone, read-only (`NOT SET` while none is saved).
    Zone,
    WebUi,
    Volume,
    Sleep,
    Invert,
    Hold,
    Refresh,
    Rail,
    ShortcutA,
    ShortcutB,
    Tutorial,
    /// The on/off setting of transcription.
    Transcribe,
    /// The state of the API key, read-only (the page sets it).
    ApiKey,
    /// Opens the card that says when recordings go online and what stops it;
    /// not a level (it holds no rows), a sub-menu-like row.
    Sending,
    /// The on/off setting of organising.
    Organise,
    /// Opens the card with this month's and the total estimated cost; a card,
    /// not a level.
    Costs,
    /// Reminders on or off.
    Reminders,
    /// Battery saver on or off.
    BatterySaver,
    /// The toggle that shows `ADVANCED ›`.
    Advanced,
    /// How a partial refresh drives the panel (`ADVANCED ›`).
    DrawMode,
    /// How long an event lasts that names a start and no end.
    EventLen,
    /// The time of "morning", of a day without a time and of the weekend.
    Morning,
    /// A sub-menu row: B long opens the level.
    Menu(SettingsLevel),
    /// `SETTINGS ONLY`: the reset of the device, the card kept.
    ResetSettings,
    /// `SETTINGS AND CARD`: the reset of the device and the card.
    ResetAll,
    /// `PAGE PASSWORD`: erases the page password and the API tokens only.
    ResetPassword,
    /// `USB FLASH` restarts the board into the ROM's download mode (behind a question); it is left out on a chip that is not open.
    UsbFlash,
    /// The running version or the offered one; opens the `UPDATE` card.
    Update,
    /// `USB DRIVE` in `ADVANCED ›` of developer builds only; B long `OPEN` asks the application to start the drive once the device is idle.
    UsbDrive,
    /// `OFF` or `ON`; B long `SET` starts the flow that turns the lock on, changes it or turns it off.
    Lock,
    /// Opens the card of the chip's state, the versions and the trusted keys.
    About,
    /// `MARK`: sets a numbered marker in the field log; the last row of
    /// `ADVANCED ›` in the `fieldlog` build only.
    #[cfg(feature = "fieldlog")]
    Mark,
}

impl SettingKey {
    /// What B long does on the row, for its label.
    pub const fn row_kind(self) -> SettingsRow {
        match self {
            SettingKey::Wifi | SettingKey::Zone => SettingsRow::ReadOnly,
            SettingKey::Tutorial => SettingsRow::Tutorial,
            SettingKey::Menu(_)
            | SettingKey::Sending
            | SettingKey::Costs
            | SettingKey::Update
            | SettingKey::About => SettingsRow::SubMenu,
            SettingKey::ResetSettings
            | SettingKey::ResetAll
            | SettingKey::ResetPassword
            | SettingKey::UsbFlash
            | SettingKey::UsbDrive => SettingsRow::Reset,
            _ => SettingsRow::Normal,
        }
    }
}

/// The top level with every row.
const TOP: [SettingKey; 21] = [
    SettingKey::Wifi,
    SettingKey::Zone,
    SettingKey::WebUi,
    SettingKey::Update,
    SettingKey::Volume,
    SettingKey::Sleep,
    SettingKey::Transcribe,
    SettingKey::Sending,
    SettingKey::Organise,
    SettingKey::Costs,
    SettingKey::Reminders,
    SettingKey::BatterySaver,
    SettingKey::Menu(SettingsLevel::Defaults),
    SettingKey::Menu(SettingsLevel::Display),
    SettingKey::Menu(SettingsLevel::Buttons),
    SettingKey::Tutorial,
    SettingKey::Lock,
    SettingKey::Advanced,
    SettingKey::Menu(SettingsLevel::Advanced),
    SettingKey::Menu(SettingsLevel::Reset),
    SettingKey::About,
];

/// The rows that join the tree only once the device has what they show (none before it works).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Present {
    /// `UPDATE ›`: the executor gave the update's state (`App::set_update`).
    pub update: bool,
    /// `ABOUT ›`: the executor gave the chip's state, the versions and the keys (`App::set_about`).
    pub about: bool,
    /// `LOCK`: the executor gave the lock's state (`App::set_lock`).
    pub lock: bool,
    /// The chip is known and not open (locked, or a lock-down not finished): `RESET ›` leaves `USB FLASH` out.
    pub chip_closed: bool,
    /// A developer build: `ADVANCED ›` has the `USB DRIVE` row.
    pub drive_row: bool,
}

impl Present {
    pub const NONE: Present = Present {
        update: false,
        about: false,
        lock: false,
        chip_closed: false,
        drive_row: false,
    };
    pub const ALL: Present = Present {
        update: true,
        about: true,
        lock: true,
        chip_closed: false,
        drive_row: false,
    };
}

/// [`TOP`] without the rows a form leaves out, and its length.
const fn top_form(
    advanced: bool,
    update: bool,
    about: bool,
    lock: bool,
) -> ([SettingKey; 21], usize) {
    let mut rows = [SettingKey::Wifi; 21];
    let (mut i, mut n) = (0, 0);
    while i < TOP.len() {
        let key = TOP[i];
        let left_out = match key {
            SettingKey::Menu(SettingsLevel::Advanced) => !advanced,
            SettingKey::Update => !update,
            SettingKey::About => !about,
            SettingKey::Lock => !lock,
            _ => false,
        };
        if !left_out {
            rows[n] = key;
            n += 1;
        }
        i += 1;
    }
    (rows, n)
}

/// The sixteen forms of the top level, indexed by [`form_index`].
static TOP_FORMS: [([SettingKey; 21], usize); 16] = {
    let mut forms = [([SettingKey::Wifi; 21], 0); 16];
    let mut i = 0;
    while i < forms.len() {
        forms[i] = top_form(i & 1 != 0, i & 2 != 0, i & 4 != 0, i & 8 != 0);
        i += 1;
    }
    forms
};

const fn form_index(advanced: bool, present: Present) -> usize {
    advanced as usize
        | (present.update as usize) << 1
        | (present.about as usize) << 2
        | (present.lock as usize) << 3
}

const DEFAULTS: [SettingKey; 2] = [SettingKey::EventLen, SettingKey::Morning];
const DISPLAY: [SettingKey; 3] = [SettingKey::Invert, SettingKey::Rail, SettingKey::Refresh];
const BUTTONS: [SettingKey; 3] = [
    SettingKey::Hold,
    SettingKey::ShortcutA,
    SettingKey::ShortcutB,
];
#[cfg(not(feature = "fieldlog"))]
const ADVANCED: [SettingKey; 2] = [SettingKey::ApiKey, SettingKey::DrawMode];
#[cfg(feature = "fieldlog")]
const ADVANCED: [SettingKey; 3] = [SettingKey::ApiKey, SettingKey::DrawMode, SettingKey::Mark];
/// `ADVANCED ›` of a developer build: the drive's row after `DRAW MODE`, the field log's `MARK` still last.
#[cfg(not(feature = "fieldlog"))]
const ADVANCED_DRIVE: [SettingKey; 3] = [
    SettingKey::ApiKey,
    SettingKey::DrawMode,
    SettingKey::UsbDrive,
];
#[cfg(feature = "fieldlog")]
const ADVANCED_DRIVE: [SettingKey; 4] = [
    SettingKey::ApiKey,
    SettingKey::DrawMode,
    SettingKey::UsbDrive,
    SettingKey::Mark,
];
const RESET: [SettingKey; 4] = [
    SettingKey::ResetSettings,
    SettingKey::ResetAll,
    SettingKey::ResetPassword,
    SettingKey::UsbFlash,
];
/// `RESET ›` on a chip that is not open: no way into the ROM's download mode.
const RESET_CLOSED: [SettingKey; 3] = [
    SettingKey::ResetSettings,
    SettingKey::ResetAll,
    SettingKey::ResetPassword,
];

/// The rows of `level` in the order of the screen; `ADVANCED ›` only while the
/// `ADVANCED` toggle is on, `UPDATE ›` and `ABOUT ›` only when `present`, `USB FLASH` unless the chip is closed, `USB DRIVE` only in a developer build.
pub fn rows(level: SettingsLevel, ui: &UiSettings, present: Present) -> &'static [SettingKey] {
    match level {
        SettingsLevel::Top => {
            let (rows, len) = &TOP_FORMS[form_index(ui.advanced, present)];
            &rows[..*len]
        }
        SettingsLevel::Defaults => &DEFAULTS,
        SettingsLevel::Display => &DISPLAY,
        SettingsLevel::Buttons => &BUTTONS,
        SettingsLevel::Advanced if present.drive_row => &ADVANCED_DRIVE,
        SettingsLevel::Advanced => &ADVANCED,
        SettingsLevel::Reset if present.chip_closed => &RESET_CLOSED,
        SettingsLevel::Reset => &RESET,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_advanced(on: bool) -> UiSettings {
        UiSettings {
            advanced: on,
            ..UiSettings::DEFAULT
        }
    }

    fn top(advanced: bool) -> &'static [SettingKey] {
        rows(SettingsLevel::Top, &with_advanced(advanced), Present::ALL)
    }

    fn at(rows: &[SettingKey], key: SettingKey) -> Option<usize> {
        rows.iter().position(|k| *k == key)
    }

    #[test]
    fn advanced_menu_is_listed_only_while_the_toggle_is_on() {
        let menu = SettingKey::Menu(SettingsLevel::Advanced);
        assert!(!top(false).contains(&menu));
        let on = top(true);
        let place = at(on, menu).expect("listed");
        assert_eq!(
            on[place - 1],
            SettingKey::Advanced,
            "right below its toggle"
        );
        assert_eq!(
            on[place + 1],
            SettingKey::Menu(SettingsLevel::Reset),
            "RESET › follows it"
        );
    }

    #[test]
    fn every_form_of_the_top_level_is_the_full_one_without_the_rows_it_leaves_out() {
        for advanced in [false, true] {
            for update in [false, true] {
                for about in [false, true] {
                    for lock in [false, true] {
                        let present = Present {
                            update,
                            about,
                            lock,
                            ..Present::NONE
                        };
                        let full: Vec<_> = TOP
                            .iter()
                            .filter(|key| match key {
                                SettingKey::Menu(SettingsLevel::Advanced) => advanced,
                                SettingKey::Update => update,
                                SettingKey::About => about,
                                SettingKey::Lock => lock,
                                _ => true,
                            })
                            .copied()
                            .collect();
                        assert_eq!(
                            rows(SettingsLevel::Top, &with_advanced(advanced), present),
                            &full[..],
                            "{advanced} {present:?}"
                        );
                    }
                }
            }
        }
        assert_eq!(top(true), TOP);
    }

    /// `UPDATE ›` after `WEB UI`, `ABOUT ›` the last row, `RESET ›` before it.
    #[test]
    fn update_follows_web_ui_and_about_is_the_last_row() {
        for advanced in [false, true] {
            let top = top(advanced);
            let web = at(top, SettingKey::WebUi).expect("listed");
            assert_eq!(top[web + 1], SettingKey::Update);
            assert_eq!(top[web + 2], SettingKey::Volume);
            assert_eq!(top.last(), Some(&SettingKey::About));
            assert_eq!(top[top.len() - 2], SettingKey::Menu(SettingsLevel::Reset));
        }
        assert_eq!(SettingKey::Update.row_kind(), SettingsRow::SubMenu);
        assert_eq!(SettingKey::About.row_kind(), SettingsRow::SubMenu);
        let without = rows(SettingsLevel::Top, &UiSettings::DEFAULT, Present::NONE);
        assert_eq!(
            without.last(),
            Some(&SettingKey::Menu(SettingsLevel::Reset)),
            "no row before it works: RESET › is last again"
        );
        assert!(!without.contains(&SettingKey::Update));
    }

    #[test]
    fn the_rows_of_feature_003_keep_their_values_and_only_move() {
        let ui = with_advanced(true);
        let mut every: Vec<SettingKey> = SettingsLevel::ALL
            .iter()
            .flat_map(|level| rows(*level, &ui, Present::ALL).iter().copied())
            .collect();
        for key in [
            SettingKey::Wifi,
            SettingKey::Zone,
            SettingKey::WebUi,
            SettingKey::Volume,
            SettingKey::Sleep,
            SettingKey::Invert,
            SettingKey::Hold,
            SettingKey::Refresh,
            SettingKey::Rail,
            SettingKey::ShortcutA,
            SettingKey::ShortcutB,
            SettingKey::Tutorial,
            SettingKey::Transcribe,
            SettingKey::Sending,
            SettingKey::ApiKey,
            SettingKey::Organise,
            SettingKey::Costs,
            SettingKey::Reminders,
            SettingKey::BatterySaver,
            SettingKey::EventLen,
            SettingKey::Morning,
            SettingKey::DrawMode,
            SettingKey::Update,
            SettingKey::About,
        ] {
            let at = every.iter().position(|k| *k == key).expect("in the tree");
            every.remove(at);
            assert!(!every.contains(&key), "{key:?} is in the tree once");
        }
    }

    #[test]
    fn every_level_with_rows_is_opened_by_one_sub_menu_row() {
        let ui = with_advanced(true);
        for level in SettingsLevel::ALL {
            let openers = SettingsLevel::ALL
                .iter()
                .flat_map(|parent| rows(*parent, &ui, Present::ALL))
                .filter(|key| **key == SettingKey::Menu(level))
                .count();
            let expected = usize::from(level != SettingsLevel::Top);
            assert_eq!(openers, expected, "{level:?}");
            assert!(!rows(level, &ui, Present::ALL).is_empty(), "{level:?}");
        }
    }

    #[test]
    fn defaults_holds_event_length_then_morning_and_sits_below_bat_saver() {
        assert_eq!(
            rows(SettingsLevel::Defaults, &UiSettings::DEFAULT, Present::ALL),
            [SettingKey::EventLen, SettingKey::Morning]
        );
        let top = top(false);
        let organise = at(top, SettingKey::Organise);
        assert_eq!(
            organise.and_then(|i| top.get(i + 2)),
            Some(&SettingKey::Reminders),
            "REMINDERS follows COSTS, which follows ORGANISE"
        );
        assert_eq!(
            organise.and_then(|i| top.get(i + 3)),
            Some(&SettingKey::BatterySaver),
            "BAT SAVER follows REMINDERS"
        );
        assert_eq!(
            organise.and_then(|i| top.get(i + 4)),
            Some(&SettingKey::Menu(SettingsLevel::Defaults))
        );
    }

    #[test]
    fn costs_follows_organise_and_opens_a_card_not_a_level() {
        let top = top(false);
        let organise = at(top, SettingKey::Organise);
        assert_eq!(
            organise.and_then(|i| top.get(i + 1)),
            Some(&SettingKey::Costs),
            "COSTS › follows ORGANISE"
        );
        assert_eq!(SettingKey::Costs.row_kind(), SettingsRow::SubMenu);
    }

    #[test]
    fn sending_follows_transcribe_and_opens_a_card_not_a_level() {
        let top = top(false);
        let transcribe = at(top, SettingKey::Transcribe);
        assert_eq!(
            transcribe.and_then(|i| top.get(i + 1)),
            Some(&SettingKey::Sending),
            "SENDING › follows TRANSCRIBE"
        );
        assert_eq!(SettingKey::Sending.row_kind(), SettingsRow::SubMenu);
    }

    #[test]
    fn the_sub_menus_are_opened_from_the_top_level_only() {
        let ui = with_advanced(true);
        for level in SettingsLevel::ALL.into_iter().skip(1) {
            assert!(rows(level, &ui, Present::ALL)
                .iter()
                .all(|key| !matches!(key, SettingKey::Menu(_))));
        }
    }

    #[test]
    fn advanced_holds_the_key_state_then_draw_mode() {
        let rows = rows(SettingsLevel::Advanced, &UiSettings::DEFAULT, Present::ALL);
        assert_eq!(rows[..2], [SettingKey::ApiKey, SettingKey::DrawMode]);
        assert_eq!(SettingKey::DrawMode.row_kind(), SettingsRow::Normal);
    }

    #[cfg(feature = "fieldlog")]
    #[test]
    fn the_mark_row_is_the_last_of_advanced_and_in_no_other_level() {
        let ui = with_advanced(true);
        assert_eq!(
            rows(SettingsLevel::Advanced, &ui, Present::ALL).last(),
            Some(&SettingKey::Mark)
        );
        let others = SettingsLevel::ALL
            .iter()
            .filter(|level| **level != SettingsLevel::Advanced)
            .flat_map(|level| rows(*level, &ui, Present::ALL));
        assert!(others.into_iter().all(|k| *k != SettingKey::Mark));
        assert_eq!(SettingKey::Mark.row_kind(), SettingsRow::Normal);
    }

    #[cfg(not(feature = "fieldlog"))]
    #[test]
    fn a_product_build_has_no_mark_row() {
        assert_eq!(
            rows(SettingsLevel::Advanced, &UiSettings::DEFAULT, Present::ALL).len(),
            2,
            "the MARK row exists only with the feature `fieldlog`"
        );
    }

    #[test]
    fn a_closed_chip_leaves_usb_flash_out_of_reset_and_changes_no_other_level() {
        let closed = Present {
            chip_closed: true,
            ..Present::ALL
        };
        let reset = rows(SettingsLevel::Reset, &UiSettings::DEFAULT, closed);
        assert_eq!(
            reset,
            [
                SettingKey::ResetSettings,
                SettingKey::ResetAll,
                SettingKey::ResetPassword
            ]
        );
        for level in SettingsLevel::ALL {
            if level != SettingsLevel::Reset {
                assert_eq!(
                    rows(level, &UiSettings::DEFAULT, closed),
                    rows(level, &UiSettings::DEFAULT, Present::ALL),
                    "{level:?}"
                );
            }
        }
    }

    #[test]
    fn the_reset_level_holds_the_three_choices_and_usb_flash() {
        let rows = rows(SettingsLevel::Reset, &UiSettings::DEFAULT, Present::ALL);
        assert_eq!(
            rows,
            [
                SettingKey::ResetSettings,
                SettingKey::ResetAll,
                SettingKey::ResetPassword,
                SettingKey::UsbFlash
            ]
        );
        assert!(rows.iter().all(|k| k.row_kind() == SettingsRow::Reset));
    }

    #[test]
    fn a_sub_menu_row_opens_and_the_read_only_rows_have_no_action() {
        assert_eq!(
            SettingKey::Menu(SettingsLevel::Display).row_kind(),
            SettingsRow::SubMenu
        );
        assert_eq!(SettingKey::Zone.row_kind(), SettingsRow::ReadOnly);
        assert_eq!(SettingKey::Advanced.row_kind(), SettingsRow::Normal);
    }
}

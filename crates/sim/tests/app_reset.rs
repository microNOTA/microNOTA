// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The reset from Settings and the empty card, in virtual time.
//!
//! The walk through `RESET ›` and a row's question ends in `Effect::Reset`; `World::reset_boot` is the next start (the steps of
//! `nota_core::boot::reset_plan` on the fakes) and, cut after each step in turn, must leave the request in place until the settings
//! erase and finish on the next start. An empty card (no entry at all, not even `NOTA`) is walked through every screen, the first
//! recording, its playback and delete, a journal record and an alarm wake, and the same walk runs after a reset with and without
//! the card part.

mod common;

use common::*;
use nota_core::agenda::journal::{Op, ProjectRow};
use nota_core::app::{Counted, Effect, Screen, StatsStore};
use nota_core::auth::{token_hash, PasswordHash, Tokens};
use nota_core::boot::{reset_plan, ResetScope, ResetStep};
use nota_core::chip::{ChipState, Fuses, Lock};
use nota_core::connect::{
    ConnEvent, ConnSettings, ConnState, ConnStore, Epoch, Fresh, Kind, Seen, Slot,
};
use nota_core::params::K_AUTH_SALT;
use nota_core::settings::tree;
use nota_core::settings::UiSettings;
use nota_core::sleep::SleepReason;
use nota_core::stats::{Stats, SyncKind};
use nota_core::transcribe::session::TxCmd;
use nota_core::usage::{Month, Usage};
use nota_core::view::{SettingKey, SettingsLevel, ToastKind, ViewModel};
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_core::{Button, ClockState, Settings, UnixSecs};
use nota_sim::{card_with, home, ms, Script, World};
use nota_storage::{conn, stats, MemVfs, Persistence};

/// The rows the sim's executor gives the tree: `LOCK`, since it tells the application the lock (empty keys: none).
const WORLD_PRESENT: tree::Present = tree::Present {
    lock: true,
    ..tree::Present::NONE
};

/// The row of `RESET ›` on the top level, `ADVANCED` off.
fn reset_row() -> usize {
    tree::rows(SettingsLevel::Top, &UiSettings::DEFAULT, WORLD_PRESENT)
        .iter()
        .position(|key| *key == SettingKey::Menu(SettingsLevel::Reset))
        .expect("RESET ›")
}

/// A device on Home with a used card (three memos) and a saved network, tutorial seen.
fn used() -> World {
    device(true, true)
}

/// The reset question that is up: its scope.
fn question(world: &World) -> Option<ResetScope> {
    match world.frames.items().last() {
        Some(ViewModel::ResetDialog(view)) => Some(view.scope),
        _ => None,
    }
}

/// Settings open, `RESET ›` open, B long on `SETTINGS ONLY` or (`card`) `SETTINGS AND CARD`: its
/// question is up.
fn open_question(world: &mut World, card: bool) {
    open_scope(
        world,
        if card {
            ResetScope::DeviceAndCard
        } else {
            ResetScope::Device
        },
    );
}

/// The question of `scope`, up: B long on its row of `RESET ›`.
fn open_scope(world: &mut World, scope: ResetScope) {
    chord_long(world);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    world.run_for(ms(4_000));
    for _ in 0..reset_row() {
        short(world, Button::B);
    }
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::Settings(SettingsLevel::Reset));
    let row = match scope {
        ResetScope::Device => 0,
        ResetScope::DeviceAndCard => 1,
        ResetScope::Password => 2,
        ResetScope::Download => 3,
    };
    for _ in 0..row {
        short(world, Button::B);
    }
    long(world, Button::B);
    assert_eq!(question(world), Some(scope), "the row's question");
}

/// The row's question answered YES once its guard has passed.
fn ask_reset(world: &mut World, card: bool) {
    open_question(world, card);
    world.run_for(ms(700));
    short(world, Button::A);
}

/// A reset device draws the hello screen and sleeps on it; the short chord starts it: the device
/// returned shows the tutorial first.
fn start_new_device(mut world: World) -> World {
    world.start();
    world.run_for(ms(1_000));
    assert_eq!(
        world.app.screen(),
        Screen::Hello,
        "a reset device says hello"
    );
    assert_eq!(world.frames.items(), [ViewModel::Hello], "drawn once");
    assert_eq!(world.sleeps.len(), 1, "and sleeps on it");
    assert_eq!(world.sleeps[0].1, SleepReason::Hello);
    let mut woken = world.wake_from_hello(Persistence::Written);
    woken.start();
    woken.run_for(ms(1_000));
    // the chord that woke the board is let go; the release does nothing
    woken.play(&Script::new().up(Button::A).up(Button::B));
    woken.run_for(ms(500));
    woken
}

/// A new device shows the tutorial first, then the setup screen (no network): A long leaves each.
fn leave_new_device_screens(world: &mut World) {
    for _ in 0..3 {
        if world.app.screen() == Screen::Home {
            return;
        }
        long(world, Button::A);
    }
    assert_eq!(world.app.screen(), Screen::Home);
}

fn the_request(world: &World) -> Option<ResetScope> {
    world.asked().into_iter().find_map(|e| match e {
        Effect::Reset(scope) => Some(scope),
        _ => None,
    })
}

fn stored_request(world: &World) -> Option<u8> {
    world.settings.clone().reset_request().expect("readable")
}

#[test]
fn no_and_back_on_either_question_change_nothing() {
    for card in [false, true] {
        let mut world = used();
        let (files, settings) = (world.card().snapshot(), world.settings.snapshot());
        open_question(&mut world, card);
        short(&mut world, Button::B);
        assert_eq!(world.app.screen(), Screen::Settings(SettingsLevel::Reset));
        assert_eq!(the_request(&world), None);

        world = used();
        open_question(&mut world, card);
        world.run_for(ms(700));
        long(&mut world, Button::A);
        assert_eq!(
            world.app.screen(),
            Screen::Settings(SettingsLevel::Reset),
            "A long leaves"
        );
        assert_eq!(the_request(&world), None);
        assert_eq!(world.reset_requested, None);
        assert_eq!(world.card().snapshot(), files);
        assert_eq!(world.settings.snapshot(), settings, "nothing was written");
    }
}

#[test]
fn an_unanswered_question_times_out_and_resets_nothing() {
    for card in [false, true] {
        let mut world = used();
        open_question(&mut world, card);
        world.run_for(ms(nota_core::params::P_DELETE_TIMEOUT.get() + 500));
        assert_eq!(world.app.screen(), Screen::Settings(SettingsLevel::Reset));
        assert_eq!(the_request(&world), None);
    }
}

#[test]
fn the_device_only_reset_keeps_the_card_and_starts_as_a_new_device() {
    let mut world = used();
    let card = world.card().snapshot();
    ask_reset(&mut world, false);
    assert_eq!(the_request(&world), Some(ResetScope::Device));
    assert_eq!(stored_request(&world), Some(1), "the executor's write");

    let next = world.reset_boot(Persistence::Written, None);
    assert_eq!(next.card().snapshot(), card, "the card is kept");
    assert!(next.settings.is_blank(), "every entry and the request went");
    let mut next = start_new_device(next);
    assert_eq!(next.app.clock(), ClockState::NotSet, "the clock is not set");
    assert_eq!(next.alarm, None);
    assert_eq!(
        next.app.screen(),
        Screen::Tutorial,
        "a new device shows the tutorial"
    );
    leave_new_device_screens(&mut next);
    assert!(next.selected().is_some(), "the memos are still listed");
    assert!(
        next.settings.clone().networks().unwrap().is_empty(),
        "no network"
    );
}

#[test]
fn the_reset_with_the_card_leaves_nothing_on_it_not_even_files_that_are_not_ours() {
    let mut world = used();
    world.card().put("NOTES.TXT", b"not ours, and goes too");
    ask_reset(&mut world, true);
    assert_eq!(the_request(&world), Some(ResetScope::DeviceAndCard));
    let next = world.reset_boot(Persistence::Written, None);
    let snapshot = next.card().snapshot();
    assert!(
        snapshot.dirs.is_empty() && snapshot.files.is_empty(),
        "{snapshot:?}"
    );
    assert!(next.settings.is_blank());
}

/// The usage and the last-sync times are on the card, so a reset of the settings keeps them and the
/// card's wipe is what clears them.
#[test]
fn the_stats_file_survives_the_reset_of_the_device_and_goes_with_the_card() {
    let seed = |world: &World| {
        let mut card = world.card().clone();
        for cmd in [
            StatsStore::Add(Counted {
                month: Month::new(2026, 11).unwrap(),
                usage: Usage::transcribed(90),
            }),
            StatsStore::Stamp(SyncKind::Clock, UnixSecs::new(1_790_000_000)),
        ] {
            stats::run(&mut card, &cmd).unwrap();
        }
    };
    let mut world = used();
    seed(&world);
    let before = world.stats();
    assert_eq!(before.months.total().tx_s, 90);
    ask_reset(&mut world, false);
    let next = world.reset_boot(Persistence::Written, None);
    assert!(next.settings.is_blank());
    assert_eq!(next.stats(), before, "the device-only reset keeps the file");

    let mut world = used();
    seed(&world);
    ask_reset(&mut world, true);
    let next = world.reset_boot(Persistence::Written, None);
    assert!(next.card().contents(stats::STATS_PATH).is_none());
    assert_eq!(next.stats(), Stats::new(), "the card's wipe clears it");
    assert_eq!(next.last_times().clock, None);
}

/// The connections' card files go with the card's wipe; a reset of the device alone keeps them, and the next
/// Connect (another epoch) reads them as a first sync.
#[test]
fn the_connection_files_go_with_the_cards_wipe_and_are_foreign_after_the_devices() {
    let epoch = |n| Epoch::new(n).unwrap();
    let state = ConnState::new(Kind::CalDav, epoch(7), UnixSecs::new(1_790_000_000));
    let seed = |world: &mut World| {
        let save = ConnStore::Save {
            slot: Slot::Cal,
            state: Box::new(state.clone()),
        };
        assert_eq!(world.store_conn(&save), ConnEvent::Saved(Slot::Cal));
        let seen = ConnStore::Seen {
            slot: Slot::Cal,
            lines: vec![Seen {
                href: "/a.ics".to_owned(),
                etag: "1".to_owned(),
            }],
        };
        assert_eq!(
            world.store_conn(&seen),
            ConnEvent::Kept {
                slot: Slot::Cal,
                full: false
            }
        );
    };
    let load = |world: &mut World, n| {
        let settings = ConnSettings::new(Kind::CalDav, epoch(n));
        world.store_conn(&ConnStore::Load {
            slot: Slot::Cal,
            settings,
        })
    };
    let mut world = used();
    seed(&mut world);
    ask_reset(&mut world, false);
    let mut next = world.reset_boot(Persistence::Written, None);
    assert_eq!(
        load(&mut next, 7),
        ConnEvent::Loaded {
            slot: Slot::Cal,
            state: Ok(Box::new(state.clone()))
        },
        "the card is kept"
    );
    assert_eq!(
        load(&mut next, 8),
        ConnEvent::Loaded {
            slot: Slot::Cal,
            state: Err(Fresh::Foreign)
        },
        "a new Connect is a first sync"
    );

    let mut world = used();
    seed(&mut world);
    ask_reset(&mut world, true);
    let mut next = world.reset_boot(Persistence::Written, None);
    assert!(next.card().contents(conn::state_path(Slot::Cal)).is_none());
    assert!(next.card().contents(conn::seen_path(Slot::Cal)).is_none());
    assert_eq!(
        load(&mut next, 7),
        ConnEvent::Loaded {
            slot: Slot::Cal,
            state: Err(Fresh::Missing)
        }
    );
}

#[test]
fn a_power_cut_after_any_step_is_finished_by_the_next_start() {
    for card in [false, true] {
        let steps = reset_plan(Some(if card { 2 } else { 1 })).len();
        assert_eq!(steps, if card { 6 } else { 4 });
        for cut in 0..=steps {
            let mut world = used();
            ask_reset(&mut world, card);
            world
                .settings
                .clone()
                .set_reset_request(if card {
                    ResetScope::DeviceAndCard
                } else {
                    ResetScope::Device
                })
                .expect("the executor's write");
            let interrupted = world.reset_boot(Persistence::Synced, Some(cut));
            let still_asking = stored_request(&interrupted).is_some();
            assert_eq!(still_asking, cut < steps, "card {card}, cut after {cut}");
            let finished = if still_asking {
                interrupted.reset_boot(Persistence::Synced, None)
            } else {
                interrupted
            };
            assert!(finished.settings.is_blank(), "card {card}, cut {cut}");
            assert_eq!(finished.alarm, None);
            assert_eq!(
                finished.card().snapshot().files.is_empty(),
                card,
                "card {card}, cut {cut}"
            );
        }
    }
}

/// The page password and two API tokens stored, as a device that has used the page holds them.
fn with_page_auth(world: &World) {
    let hash = PasswordHash::new("correct horse", [3; K_AUTH_SALT], 2).unwrap();
    let mut tokens = Tokens::new();
    tokens.add("n8n", token_hash("nota_a"), 10).unwrap();
    tokens.add("phone", token_hash("nota_b"), 20).unwrap();
    world
        .settings
        .clone()
        .with_password_hash(&hash)
        .with_api_tokens(&tokens);
    assert!(world.settings.stored_pwh().is_some() && world.settings.stored_apitok().is_some());
}

/// `RESET › PAGE PASSWORD` erases `pwh` and `apitok` and nothing else: no request in the settings,
/// no restart, the card and every other entry as they were.
#[test]
fn the_password_reset_erases_the_password_and_tokens_only_and_does_not_restart() {
    let mut world = used();
    with_page_auth(&world);
    let (card, others) = (world.card().snapshot(), world.settings.snapshot());
    open_scope(&mut world, ResetScope::Password);
    world.run_for(ms(700));
    short(&mut world, Button::A);
    assert_eq!(the_request(&world), Some(ResetScope::Password));
    assert_eq!(world.settings.stored_pwh(), None);
    assert_eq!(world.settings.stored_apitok(), None);
    assert_eq!(stored_request(&world), None, "no request for a boot");
    assert_eq!(world.reset_requested, None, "nothing restarts");
    assert_eq!(world.password_resets, 1);
    assert_eq!(world.app.screen(), Screen::Settings(SettingsLevel::Reset));
    assert_eq!(world.card().snapshot(), card, "the card is untouched");
    // the entries without the write counters, which the two erases moved
    let entries = |s: &str| s.split(" writes ").next().unwrap_or_default().to_owned();
    assert_eq!(
        entries(&world.settings.snapshot()),
        entries(&others).replace("auth true true", "auth false false"),
        "every other entry is as it was"
    );
    assert!(!world.settings.is_blank(), "the wifi, volume … stay");
    assert!(world.sleeps.is_empty());
}

/// `RESET › USB FLASH` asks, and YES restarts into the ROM's download mode: no request in the
/// settings, nothing erased, no setting or file written.
#[test]
fn the_usb_flash_row_restarts_without_erasing_or_writing() {
    let mut world = used();
    let (card, settings) = (world.card().snapshot(), world.settings.snapshot());
    open_scope(&mut world, ResetScope::Download);
    world.run_for(ms(700));
    short(&mut world, Button::A);
    assert_eq!(the_request(&world), Some(ResetScope::Download));
    assert_eq!(world.download_restarts, 1);
    assert_eq!(
        world.frames.items().last(),
        Some(&ViewModel::UsbFlash),
        "the panel says what happens before the restart"
    );
    assert_eq!(stored_request(&world), None, "no request for a boot");
    assert_eq!(world.reset_requested, None, "nothing is erased");
    assert_eq!(world.card().snapshot(), card);
    assert_eq!(world.settings.snapshot(), settings);
}

#[test]
fn no_and_the_timeout_on_the_usb_flash_question_do_nothing() {
    for how in ["no", "back", "timeout"] {
        let mut world = used();
        let before = world.settings.snapshot();
        open_scope(&mut world, ResetScope::Download);
        match how {
            "no" => short(&mut world, Button::B),
            "back" => {
                world.run_for(ms(700));
                long(&mut world, Button::A);
            }
            _ => world.run_for(ms(nota_core::params::P_DELETE_TIMEOUT.get() + 500)),
        }
        assert_eq!(world.app.screen(), Screen::Settings(SettingsLevel::Reset));
        assert_eq!(the_request(&world), None, "{how}");
        assert_eq!(world.download_restarts, 0, "{how}");
        assert_eq!(world.settings.snapshot(), before, "{how}");
    }
}

/// A device whose chip the executor read as `chip` at start, on Home with a used card.
fn used_with_chip(chip: ChipState) -> World {
    let card = card_with(&[(1, recording_bytes(30)), (2, recording_bytes(30))]);
    let mut world = World::new(boot(true, true), Some(card));
    world.net.in_range = vec![home()];
    world.about.chip = Some(chip);
    world.start();
    world.run_for(ms(1_000));
    world
}

/// The keys on the `RESET ›` level as drawn.
fn reset_level_keys(world: &mut World) -> Vec<SettingKey> {
    chord_long(world);
    world.run_for(ms(4_000));
    for _ in 0..reset_row() {
        short(world, Button::B);
    }
    long(world, Button::B);
    match world.frames.items().last() {
        Some(ViewModel::Settings(view)) if view.level == SettingsLevel::Reset => {
            view.rows.iter().map(|row| row.key).collect()
        }
        other => panic!("expected RESET ›, got {other:?}"),
    }
}

/// A locked chip, or one whose lock-down is not finished, has no way into the ROM's download mode from Settings: the
/// row is not on `RESET ›`, B long on any row of it never asks that question, and the open chip of the other tests
/// still has it.
#[test]
fn a_chip_that_is_not_open_has_no_usb_flash_row() {
    let locked = ChipState::from_fuses(&Fuses {
        secure_boot_en: true,
        spi_boot_crypt_cnt: 0b001,
        dis_pad_jtag: true,
        dis_usb_jtag: true,
        enable_security_download: true,
        ..Fuses::default()
    });
    assert_eq!(locked.lock(), Lock::Locked);
    let unfinished = ChipState::from_fuses(&Fuses {
        secure_boot_en: true,
        ..Fuses::default()
    });
    assert_eq!(unfinished.lock(), Lock::Partial);
    for chip in [locked, unfinished] {
        let mut world = used_with_chip(chip);
        let keys = reset_level_keys(&mut world);
        assert_eq!(
            keys,
            [
                SettingKey::ResetSettings,
                SettingKey::ResetAll,
                SettingKey::ResetPassword
            ]
        );
        for _ in 0..keys.len() + 1 {
            short(&mut world, Button::B);
            long(&mut world, Button::B);
            assert_ne!(question(&world), Some(ResetScope::Download));
            long(&mut world, Button::A);
            world.run_for(ms(700));
        }
        assert_eq!(world.download_restarts, 0);
    }
    let mut open = used_with_chip(ChipState::from_fuses(&Fuses::default()));
    assert_eq!(
        reset_level_keys(&mut open).last(),
        Some(&SettingKey::UsbFlash)
    );
}

#[test]
fn no_and_the_timeout_on_the_password_question_keep_the_password() {
    for how in ["no", "back", "timeout"] {
        let mut world = used();
        with_page_auth(&world);
        let before = world.settings.snapshot();
        open_scope(&mut world, ResetScope::Password);
        match how {
            "no" => short(&mut world, Button::B),
            "back" => {
                world.run_for(ms(700));
                long(&mut world, Button::A);
            }
            _ => world.run_for(ms(nota_core::params::P_DELETE_TIMEOUT.get() + 500)),
        }
        assert_eq!(world.app.screen(), Screen::Settings(SettingsLevel::Reset));
        assert_eq!(the_request(&world), None, "{how}");
        assert_eq!(world.settings.snapshot(), before, "{how}");
    }
}

#[test]
fn a_full_reset_still_clears_the_password_and_the_tokens() {
    for card in [false, true] {
        let mut world = used();
        with_page_auth(&world);
        ask_reset(&mut world, card);
        let next = world.reset_boot(Persistence::Written, None);
        assert_eq!(next.settings.stored_pwh(), None, "card {card}");
        assert_eq!(next.settings.stored_apitok(), None, "card {card}");
        assert!(next.settings.is_blank());
    }
}

#[test]
fn the_steps_run_in_their_order_with_the_settings_last() {
    let steps = reset_plan(Some(2));
    assert_eq!(steps.first(), Some(&ResetStep::ShowScreen));
    let wipe = steps.iter().position(|s| *s == ResetStep::WipeCard);
    let clock = steps.iter().position(|s| *s == ResetStep::ClearClock);
    assert!(wipe < clock);
    assert_eq!(steps.last(), Some(&ResetStep::EraseSettings));
}

#[test]
fn the_page_resets_after_its_answer_with_the_chosen_scope() {
    let mut world = used();
    let ticket = Ticket::new(41);
    world.request(WebEvent::Reset {
        ticket,
        scope: ResetScope::Device,
    });
    world.run_for(ms(100));
    assert_eq!(world.reply_to(ticket), Some(WebReply::Saved));
    assert_eq!(the_request(&world), Some(ResetScope::Device));
    let asked = world.effects.items();
    let reply = asked
        .iter()
        .position(|e| matches!(e, Effect::WebReply(..)))
        .expect("the answer");
    let reset = asked
        .iter()
        .position(|e| matches!(e, Effect::Reset(_)))
        .expect("the reset");
    assert!(reply < reset, "the answer leaves before the restart");
}

// --- the empty card  ----------------------------------------------------

/// A card that has been formatted: no entry, not even `NOTA`.
fn blank() -> MemVfs {
    MemVfs::new()
}

fn blank_world() -> World {
    let mut world = World::new(boot(true, true), Some(blank()));
    world.net.in_range = vec![home()];
    world.start();
    world.run_for(ms(1_000));
    world
}

/// No toast of a failure was drawn so far.
fn no_error_toast(world: &World) {
    for view in world.frames.items() {
        if let ViewModel::Toast { toast, .. } = view {
            assert!(
                !matches!(
                    toast.kind,
                    ToastKind::NoCard
                        | ToastKind::SaveFailed
                        | ToastKind::DeleteFailed
                        | ToastKind::CannotPlay
                        | ToastKind::CardFull { .. }
                ),
                "an error toast on an empty card: {:?}",
                toast.kind
            );
        }
    }
}

/// From Home to the Menu row `row`, B long, the screen it opens, then back to Home.
fn visit(world: &mut World, row: usize, screen: Screen) {
    assert_eq!(world.app.screen(), Screen::Home);
    long(world, Button::B);
    for _ in 0..row {
        short(world, Button::B);
    }
    long(world, Button::B);
    assert_eq!(world.app.screen(), screen, "menu row {row}");
    long(world, Button::A);
    long(world, Button::A);
    assert_eq!(world.app.screen(), Screen::Home, "back from menu row {row}");
}

/// The whole walk of the task's item (5): every screen, web mode, the first recording with its
/// playback and delete, and a journal record. `empty` says whether the card held no memo before
/// it (the first recording is then number 1).
fn walk(world: &mut World, empty: bool) {
    assert_eq!(world.app.screen(), Screen::Home);
    if empty {
        assert_eq!(world.selected(), None, "no memo is listed");
    }
    for (row, screen) in [
        (0, Screen::Memos),
        (1, Screen::Tasks),
        (2, Screen::Calendar),
        (3, Screen::Projects),
        (4, Screen::Questions),
    ] {
        visit(world, row, screen);
    }
    chord_long(world);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    world.run_for(ms(4_000));
    let tutorial = tree::rows(SettingsLevel::Top, &UiSettings::DEFAULT, WORLD_PRESENT)
        .iter()
        .position(|key| *key == SettingKey::Tutorial)
        .expect("TUTORIAL");
    for _ in 0..tutorial {
        short(world, Button::B);
    }
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::Tutorial);
    long(world, Button::A);
    long(world, Button::A);
    assert_eq!(world.app.screen(), Screen::Home);

    combo(world);
    assert_ne!(
        world.app.screen(),
        Screen::Home,
        "web mode shows its screen"
    );
    stop_web(world);
    chord_short(world);
    assert_eq!(world.app.screen(), Screen::Home);

    record(world, 3);
    let first = if empty { 1 } else { 4 };
    let name = format!("{}/R{first:07}.WAV", nota_core::card_root!());
    assert!(
        world.card().contents(&name).is_some(),
        "{name} is on the card"
    );
    open_new_memo(world);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    long(world, Button::B);
    world.run_for(ms(1_000));
    long(world, Button::B);
    ask_delete(world);
    world.run_for(ms(700));
    short(world, Button::A);
    world.run_for(ms(1_000));
    assert!(
        world.card().contents(&name).is_none(),
        "the memo is deleted"
    );
    assert_eq!(world.app.screen(), Screen::Memos);
    long(world, Button::A);
    long(world, Button::A);
    assert_eq!(world.app.screen(), Screen::Home);

    world.run_for(ms(2_000));
    let sent = world.commit(Op::ProjectSet {
        project: ProjectRow {
            id: 2,
            title: "First".to_owned(),
            description: String::new(),
            aliases: Vec::new(),
            parent: None,
            archived: false,
            order: 1,
            changed: 1,
            link: None,
        },
    });
    assert!(sent.is_ok(), "{sent:?}");
    world.run_for(ms(500));
    assert!(
        world
            .card()
            .snapshot()
            .files
            .iter()
            .any(|f| f.0.starts_with(nota_core::card_path!("DATA/"))),
        "the agenda's folder was made"
    );
    no_error_toast(world);
}

#[test]
fn a_card_with_no_entry_is_a_working_card_on_every_screen() {
    let mut world = blank_world();
    assert!(world.card().snapshot().files.is_empty());
    walk(&mut world, true);
}

#[test]
fn a_sync_session_and_the_queues_with_nothing_queued_do_nothing_on_an_empty_card() {
    let mut world = tx_world(blank(), true);
    world.run_for(ms(60_000));
    assert!(
        !world
            .asked()
            .iter()
            .any(|e| matches!(e, Effect::Tx(TxCmd::Begin) | Effect::Org(_))),
        "no session, no request"
    );
    assert!(
        world.card().snapshot().files.is_empty(),
        "nothing is created by looking"
    );
    no_error_toast(&world);
}

#[test]
fn an_alarm_wake_on_an_empty_card_is_an_ordinary_wake() {
    let world = blank_world();
    let mut woken = world.wake_alarm(Persistence::Written, UnixSecs::new(1_760_000_600));
    woken.start();
    woken.run_for(ms(5_000));
    assert!(
        matches!(woken.app.screen(), Screen::Standby | Screen::Home),
        "{:?}",
        woken.app.screen()
    );
    no_error_toast(&woken);
}

#[test]
fn the_same_walk_after_a_reset_with_the_card() {
    let mut world = used();
    ask_reset(&mut world, true);
    let mut next = start_new_device(world.reset_boot(Persistence::Written, None));
    assert_eq!(next.app.screen(), Screen::Tutorial);
    leave_new_device_screens(&mut next);
    walk(&mut next, true);
}

#[test]
fn the_same_walk_after_a_reset_without_the_card() {
    let mut world = used();
    ask_reset(&mut world, false);
    let mut next = start_new_device(world.reset_boot(Persistence::Written, None));
    assert_eq!(next.app.screen(), Screen::Tutorial);
    leave_new_device_screens(&mut next);
    walk(&mut next, false);
}

#[test]
fn recording_numbers_start_again_only_when_the_card_went() {
    for (card, left) in [(false, true), (true, false)] {
        let mut world = World::new(boot(true, true), Some(card_with(&[(7, 32_000)])));
        world.start();
        world.run_for(ms(1_000));
        ask_reset(&mut world, card);
        let next = world.reset_boot(Persistence::Written, None);
        assert_eq!(
            next.card()
                .contents(nota_core::card_path!("R0000007.WAV"))
                .is_some(),
            left,
            "card part {card}"
        );
    }
}

/// The vocabulary list is a settings entry, so a reset of the settings erases it and the new device
/// starts with an empty list (the card is not involved).
#[test]
fn the_reset_erases_the_vocabulary_list() {
    let mut world = used();
    world
        .settings
        .clone()
        .with_vocab_text("Anneliese\nMüller\nGraz");
    assert!(!world.settings.is_blank());
    ask_reset(&mut world, false);
    let next = world.reset_boot(Persistence::Written, None);
    assert!(next.settings.is_blank(), "the entry went with the rest");
    assert_eq!(next.settings.stored_vocab_text(), None);
    let next = start_new_device(next);
    assert!(next.app.vocab().is_empty());
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Boot, time sync, empty and no-card states and the card poll, end to end: the real `App` and
//! `Library` on an in-memory card in virtual time.

use nota_core::app::{BootInfo, Effect, Screen};
use nota_core::settings::Networks;
use nota_core::tz::UTC;
use nota_core::view::{HomeView, MemoCount, MemosKind, MemosView, ToastKind, ViewModel};
use nota_core::web::NetCmd;
use nota_core::{Button, ClockState, TimeSyncError, UnixSecs, VolumeLevel};
use nota_sim::{card_with, home_network, ms, World};
use nota_storage::MemVfs;

mod common;
use common::{last_frame, last_toast, long, short};

fn boot(clock: ClockState, sync_allowed: bool) -> BootInfo {
    BootInfo {
        clock,
        sync_allowed,
        networks: home_network(),
        wake: nota_core::app::Wake::PowerOn,
        tz: UTC,
        volume: VolumeLevel::DEFAULT,
        // the tutorial of the first boot has its own scenario (app_map)
        ui_settings: nota_core::settings::UiSettings {
            tutorial_seen: true,
            ..nota_core::settings::UiSettings::DEFAULT
        },
        wake_press: Vec::new(),
        supported: true,
    }
}

const SECOND: u64 = 32_000;

fn three_recordings() -> MemVfs {
    card_with(&[(1, 5 * SECOND), (2, 12 * SECOND), (3, 20 * SECOND)])
}

/// Every frame the device drew, with a toast taken off.
fn frames(world: &World) -> Vec<ViewModel> {
    world
        .frames
        .items()
        .into_iter()
        .map(|f| match f {
            ViewModel::Toast { under, .. } => *under,
            other => other,
        })
        .collect()
}

fn lists(world: &World) -> Vec<MemosView> {
    frames(world)
        .into_iter()
        .filter_map(|f| match f {
            ViewModel::Memos(v) => Some(v),
            _ => None,
        })
        .collect()
}

fn homes(world: &World) -> Vec<HomeView> {
    frames(world)
        .into_iter()
        .filter_map(|f| match f {
            ViewModel::Home(v) => Some(v),
            _ => None,
        })
        .collect()
}

/// The Memos screen through the Menu: B long on Home, then B long on the `Memos` row.
fn open_memos(world: &mut World) {
    long(world, Button::B);
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::Memos);
}

fn count(world: &World, wanted: &Effect) -> usize {
    world.asked().iter().filter(|e| *e == wanted).count()
}

#[test]
fn a_set_clock_shows_home_at_once_and_never_syncs() {
    let mut world = World::new(boot(ClockState::Set, true), Some(three_recordings()));
    world.start();
    world.run_for(ms(1_000));
    let first = world.frames.entries_snapshot().remove(0);
    assert!(first.at.get() <= 20, "home drawn at {} ms", first.at.get());
    let ViewModel::Home(home) = first.item else {
        panic!("first frame is not Home");
    };
    assert_eq!(home.memos, MemoCount::Count(3));
    assert!(home.now.is_some(), "the clock is set: the date is shown");
    assert_eq!(world.app.screen(), Screen::Home);

    // the memo list is two gestures away and shows every row with its metadata
    open_memos(&mut world);
    let view = lists(&world).pop().expect("a list frame");
    assert_eq!(view.kind, MemosKind::Normal);
    assert_eq!(view.rows.len(), 3);
    assert!(
        view.rows.iter().all(|r| r.meta.is_some()),
        "rows drawn with their metadata"
    );
    assert_eq!(view.cursor, Some(0));
    assert_eq!(view.position, Some((1, 3)));

    world.run_for(ms(3 * 3_600_000));
    assert_eq!(count(&world, &Effect::Net(NetCmd::SyncClock)), 0);
    assert!(world.sync.runs().is_empty());
}

#[test]
fn an_unset_clock_with_an_open_gate_syncs_once_and_then_shows_home() {
    let mut world = World::new(boot(ClockState::NotSet, true), Some(three_recordings()));
    world.sync.set_result(Ok(UnixSecs::new(1_760_000_000)));
    world.start();
    world.run_for(ms(10_000));
    assert_eq!(world.app.screen(), Screen::Home);
    world.run_for(ms(50_000));
    assert_eq!(count(&world, &Effect::Net(NetCmd::SyncClock)), 1);
    assert_eq!(world.sync.runs().len(), 1);
    assert_eq!(world.rtc.writes(), [UnixSecs::new(1_760_000_000)]);
    assert_eq!(world.settings.stored_sync_failure(), None);
    let frames = world.frames.entries_snapshot();
    assert_eq!(frames[0].at.get(), 0);
    let ViewModel::Toast { under, toast } = &frames[0].item else {
        panic!("first frame is not the sync toast");
    };
    assert_eq!(toast.kind, ToastKind::SettingClock);
    assert_eq!(toast.countdown, None, "the sync toast has no timeout");
    assert!(matches!(**under, ViewModel::Home(_)));
    let ViewModel::Home(home) = &frames[1].item else {
        panic!("second frame is not Home");
    };
    assert!(frames[1].at.get() >= 5_000, "after the sync");
    assert_eq!(home.memos, MemoCount::Count(3));
    assert!(home.now.is_some(), "the clock is set after the sync");
}

/// No clock and no sync, so no alarm can be set; Home says `Clock` / `not set` and nothing more (no
/// numbers, an empty band).
#[test]
fn home_has_no_numbers_and_no_timeline_while_the_clock_is_not_set() {
    let mut world = World::new(boot(ClockState::NotSet, false), Some(three_recordings()));
    world.start();
    world.run_for(ms(1_000));
    let ViewModel::Home(home) = world.app.view() else {
        panic!("Home is on show: {:?}", world.app.screen());
    };
    assert!(home.now.is_none() && home.timeline.is_empty());
    assert_eq!(home.stats, None, "no clock, no numbers");
}

#[test]
fn presses_during_the_time_sync_are_dropped() {
    let mut world = World::new(boot(ClockState::NotSet, true), Some(three_recordings()));
    world.sync.set_result(Ok(UnixSecs::new(1_760_000_000)));
    world.start();
    world.run_for(ms(500));
    assert_eq!(world.app.screen(), Screen::TimeSync);
    for button in [Button::A, Button::B] {
        world.press(button, ms(800));
        world.run_for(ms(1_000));
        assert_eq!(
            world.app.screen(),
            Screen::TimeSync,
            "{button:?} did nothing"
        );
    }
    world.run_for(ms(10_000));
    assert_eq!(world.app.screen(), Screen::Home, "the sync ended on Home");
    assert!(
        world
            .asked()
            .iter()
            .all(|e| !matches!(e, Effect::Store(nota_core::app::StoreCmd::BeginCapture))),
        "the long A of the sync did not start a recording"
    );
}

#[test]
fn a_press_that_began_during_the_boot_does_not_act_on_home() {
    let mut world = World::new(boot(ClockState::Set, false), Some(three_recordings()));
    world.store_latency = ms(300);
    world.start();
    world.press(Button::B, ms(700));
    world.run_for(ms(2_000));
    assert_eq!(
        world.app.screen(),
        Screen::Home,
        "no Menu from a boot press"
    );
    assert_eq!(world.app.path().depth(), 1, "Home is the only place");
}

#[test]
fn a_failed_sync_stores_the_failure_time_and_home_says_the_clock_is_not_set() {
    let mut world = World::new(boot(ClockState::NotSet, true), Some(three_recordings()));
    world.sync.set_result(Err(TimeSyncError::Wifi));
    world.sync_duration = ms(19_000);
    world.start();
    world.run_for(ms(60_000));
    assert_eq!(count(&world, &Effect::Net(NetCmd::SyncClock)), 1);
    assert_eq!(count(&world, &Effect::RecordSyncFailure), 1);
    assert_eq!(world.settings.stored_sync_failure(), Some(19));
    let home = homes(&world)
        .into_iter()
        .find(|h| h.memos == MemoCount::Count(3))
        .expect("Home after the sync");
    assert_eq!(home.now, None, "the clock is not set");
    assert_eq!(world.app.clock(), ClockState::NotSet);
}

#[test]
fn a_clock_chip_that_refuses_the_time_stores_no_failure_and_stays_not_set() {
    let mut world = World::new(boot(ClockState::NotSet, true), Some(three_recordings()));
    world.sync.set_result(Ok(UnixSecs::new(1_760_000_000)));
    world.rtc.set_failing(true);
    world.start();
    world.run_for(ms(60_000));
    assert_eq!(count(&world, &Effect::RecordSyncFailure), 0);
    assert_eq!(world.settings.stored_sync_failure(), None);
    let home = homes(&world)
        .into_iter()
        .find(|h| h.memos == MemoCount::Count(3))
        .expect("Home after the sync");
    assert_eq!(home.now, None, "the clock is not set");
}

#[test]
fn behind_a_closed_gate_home_comes_first_and_nothing_syncs() {
    let mut world = World::new(boot(ClockState::NotSet, false), Some(three_recordings()));
    world.start();
    world.run_for(ms(60_000));
    assert_eq!(count(&world, &Effect::Net(NetCmd::SyncClock)), 0);
    let frames = world.frames.items();
    assert!(matches!(frames[0], ViewModel::Home(_)));
    assert!(
        frames.iter().all(|f| !matches!(f, ViewModel::Toast { .. })),
        "no sync toast"
    );
}

#[test]
fn without_a_saved_network_the_boot_sync_is_skipped() {
    // The clock is not set and the gate is open, but there is no network to sync over (a wake, so
    // that setup mode does not start either)
    let unconfigured = BootInfo {
        networks: Networks::new(),
        wake: nota_core::app::Wake::Reset,
        ..boot(ClockState::NotSet, true)
    };
    let mut world = World::new(unconfigured, Some(three_recordings()));
    world.sync.set_result(Ok(UnixSecs::new(1_760_000_000)));
    world.start();
    world.run_for(ms(60_000));
    assert_eq!(count(&world, &Effect::Net(NetCmd::SyncClock)), 0);
    assert!(world.sync.runs().is_empty());
    assert_eq!(world.settings.stored_sync_failure(), None);
    let homes = homes(&world);
    assert_eq!(homes[0].now, None);
    assert_eq!(homes[0].memos, MemoCount::Count(3));
    assert_eq!(
        world.frames.entries_snapshot()[0].at.get(),
        5,
        "Home comes at once"
    );
}

#[test]
fn an_empty_card_and_a_folder_of_foreign_files_both_show_the_empty_list() {
    let foreign = MemVfs::new();
    foreign.put(nota_core::card_path!("NOTES.TXT"), b"not a recording");
    foreign.put(
        nota_core::card_path!("R0000001.TMP"),
        b"not a recording either",
    );
    for card in [MemVfs::new(), foreign] {
        let mut world = World::new(boot(ClockState::Set, false), Some(card));
        world.start();
        world.run_for(ms(1_000));
        assert_eq!(homes(&world)[0].memos, MemoCount::Count(0));
        assert!(lists(&world).is_empty(), "the list is not drawn on its own");
        open_memos(&mut world);
        let views = lists(&world);
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].kind, MemosKind::Empty);
        assert!(views[0].rows.is_empty());

        // an empty list has no memo to move to or open: the shorts and B long do nothing
        let frames = world.frames.len();
        short(&mut world, Button::A);
        short(&mut world, Button::B);
        world.press(Button::B, ms(700));
        world.run_for(ms(1_000));
        assert_eq!(world.app.screen(), Screen::Memos);
        assert_eq!(world.frames.len(), frames, "nothing was drawn");
    }
}

#[test]
fn no_card_is_shown_on_home_and_a_card_put_in_later_is_picked_up_without_a_reset() {
    let mut world = World::new(boot(ClockState::Set, false), None);
    world.start();
    world.run_for(ms(1_000));
    assert_eq!(homes(&world)[0].memos, MemoCount::NoCard);
    world.run_for(ms(12_000));
    assert_eq!(
        homes(&world).len(),
        1,
        "nothing is drawn while nothing changes"
    );
    world.insert_card(three_recordings());
    world.run_for(ms(6_000));
    let views = homes(&world);
    assert_eq!(views.len(), 2);
    assert_eq!(views[1].memos, MemoCount::Count(3));
    assert_eq!(world.selected(), Some(3));
    assert_eq!(world.app.screen(), Screen::Home);
}

#[test]
fn no_card_is_shown_on_the_list_and_a_card_put_in_later_is_picked_up_without_a_reset() {
    let mut world = World::new(boot(ClockState::Set, false), None);
    world.start();
    world.run_for(ms(1_000));
    open_memos(&mut world);
    world.run_for(ms(3_000));
    assert_eq!(
        lists(&world).last().map(|v| v.kind),
        Some(MemosKind::NoCard)
    );
    let drawn = lists(&world).len();
    world.run_for(ms(10_000));
    assert_eq!(
        lists(&world).len(),
        drawn,
        "nothing is drawn while nothing changes"
    );
    world.insert_card(three_recordings());
    world.run_for(ms(6_000));
    let views = lists(&world);
    assert_eq!(views.len(), drawn + 1);
    let last = views.last().unwrap();
    assert_eq!(last.kind, MemosKind::Normal);
    assert_eq!(last.rows.len(), 3);
    assert_eq!(world.selected(), Some(3));
    assert_eq!(world.app.screen(), Screen::Memos);
}

#[test]
fn a_card_taken_out_while_the_list_is_shown_is_noticed_and_coming_back_recovers_the_selection() {
    let card = three_recordings();
    let mut world = World::new(boot(ClockState::Set, false), Some(card.clone()));
    world.start();
    world.run_for(ms(1_000));
    open_memos(&mut world);
    short(&mut world, Button::B);
    assert_eq!(world.selected(), Some(2));
    world.remove_card();
    world.run_for(ms(6_000));
    assert_eq!(
        lists(&world).last().map(|v| v.kind),
        Some(MemosKind::NoCard)
    );
    world.insert_card(card.reboot(nota_storage::Persistence::Written));
    world.run_for(ms(6_000));
    let last = lists(&world).pop().unwrap();
    assert_eq!(last.kind, MemosKind::Normal);
    assert_eq!(world.selected(), Some(2), "the selection is kept");
}

#[test]
fn a_toast_on_home_is_dismissed_by_a_short_a_without_acting() {
    let mut world = World::new(boot(ClockState::Set, false), None);
    world.start();
    world.run_for(ms(1_000));
    long(&mut world, Button::A);
    assert_eq!(last_toast(&world), Some(ToastKind::NoCard));
    assert!(
        world
            .asked()
            .iter()
            .all(|e| !matches!(e, Effect::Store(nota_core::app::StoreCmd::BeginCapture))),
        "no recording without a card"
    );
    short(&mut world, Button::A);
    assert_eq!(last_toast(&world), None);
    assert!(matches!(last_frame(&world), ViewModel::Home(_)));
    assert_eq!(world.app.screen(), Screen::Home);
}

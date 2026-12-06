// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Page requests in the application, in virtual time: deletes and their conflicts, settings, the
//! setup join, the clock from the browser, the sync of a home join, and no password in any event or
//! effect.

mod common;

use common::*;
use nota_core::app::{AudioCmd, Effect, Screen, StoreCmd};
use nota_core::list::Select;
use nota_core::params::{K_AP_LINGER, P_HOLD_STEPS, P_SLEEP_STEPS, P_WEB_SYNC};
use nota_core::ports::Settings;
use nota_core::settings::{Invalid, NetworkInput, SettingsChange, Ssid, ZoneName};
use nota_core::view::{MemoCount, ToastKind, ViewModel};
use nota_core::web::{NetCmd, Ticket, WebEvent, WebIcon, WebReply, WebState};
use nota_core::{Button, ClockState, RecordingId, TimeSyncError, UnixSecs, VolumeLevel};
use nota_sim::{card_with, ms, network, saved, Radio, World};

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).unwrap()
}

fn ticket(n: u32) -> Ticket {
    Ticket::new(n)
}

/// A device on its home network, back on Home (recordings 3, 2, 1).
fn on_home() -> World {
    let mut world = ready();
    chord_short(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    world
}

/// A device on its home network, on the memo list (recordings 3, 2, 1; 3 selected).
fn on_memos() -> World {
    let mut world = on_home();
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Menu);
    long(&mut world, Button::B);
    assert_eq!(
        (world.app.screen(), world.selected()),
        (Screen::Memos, Some(3))
    );
    world
}

fn delete(world: &mut World, n: u32, at: u32) -> Option<WebReply> {
    world.request(WebEvent::DeleteRequested {
        ticket: ticket(at),
        id: id(n),
    });
    world.run_for(ms(500));
    world.reply_to(ticket(at))
}

fn settings(world: &mut World, n: u32, change: SettingsChange) -> Option<WebReply> {
    world.request(WebEvent::Settings {
        ticket: ticket(n),
        change,
    });
    world.run_for(ms(10));
    world.reply_to(ticket(n))
}

fn save_network(ssid: &str, pass: &str) -> SettingsChange {
    SettingsChange::SaveNetwork(NetworkInput::parse(ssid, pass).unwrap())
}

/// The zone setup saves with the network.
fn save_zone(world: &mut World, n: u32) {
    let berlin = ZoneName::parse("Europe/Berlin").unwrap();
    assert_eq!(
        settings(world, n, SettingsChange::SetZone(berlin)),
        Some(WebReply::Saved)
    );
}

fn remove_network(ssid: &str) -> SettingsChange {
    SettingsChange::RemoveNetwork(Ssid::parse(ssid).unwrap())
}

fn saved_names(world: &World) -> Vec<String> {
    let mut settings = world.settings.clone();
    let networks = settings.networks().unwrap();
    networks.iter().map(|n| n.ssid.to_string()).collect()
}

/// On the memo list: B long opens the selected memo.
fn open_detail_here(world: &mut World) {
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
}

fn store_deletes(world: &World) -> usize {
    world
        .asked()
        .iter()
        .filter(|e| matches!(e, Effect::Store(StoreCmd::Delete(_))))
        .count()
}

fn list_ids(world: &World) -> Vec<u32> {
    match last_frame(world) {
        ViewModel::Memos(view) => view.rows.iter().map(|r| r.id.number()).collect(),
        other => panic!("not the list: {other:?}"),
    }
}

#[test]
fn a_delete_of_what_the_device_shows_plays_pauses_or_prompts_for_is_refused() {
    let mut world = on_memos();
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert_eq!(delete(&mut world, 3, 1), Some(WebReply::InUse), "shown");
    long(&mut world, Button::B);
    assert_eq!(delete(&mut world, 3, 2), Some(WebReply::InUse), "playing");
    long(&mut world, Button::B);
    assert_eq!(delete(&mut world, 3, 3), Some(WebReply::InUse), "paused");
    ask_delete(&mut world);
    assert!(matches!(world.app.screen(), Screen::Dialog { .. }));
    assert_eq!(delete(&mut world, 3, 4), Some(WebReply::InUse), "dialog");
    assert_eq!(store_deletes(&world), 0);
    // another recording may go meanwhile
    assert_eq!(delete(&mut world, 1, 5), Some(WebReply::Deleted));
    assert_eq!(
        world.card().contents(nota_core::card_path!("R0000001.WAV")),
        None
    );
    assert!(
        matches!(world.app.screen(), Screen::Dialog { .. }),
        "the dialog stays"
    );
    // the device's own delete still works after it
    short(&mut world, Button::A);
    world.run_for(ms(1_000));
    assert_eq!(world.app.screen(), Screen::Memos);
    assert_eq!(list_ids(&world), [2]);
}

#[test]
fn a_delete_of_what_a_dialog_asks_about_is_refused_until_the_detail_is_left() {
    let mut world = on_memos();
    open_detail_here(&mut world);
    ask_delete(&mut world);
    assert!(matches!(world.app.screen(), Screen::Dialog { .. }));
    assert_eq!(delete(&mut world, 3, 1), Some(WebReply::InUse), "dialog");
    assert_eq!(store_deletes(&world), 0);
    short(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail, "NO");
    assert_eq!(delete(&mut world, 3, 2), Some(WebReply::InUse), "shown");
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Memos);
    assert_eq!(delete(&mut world, 3, 3), Some(WebReply::Deleted), "no more");
}

#[test]
fn a_delete_of_the_recording_being_opened_or_recorded_is_refused() {
    let mut world = on_memos();
    world.store_latency = ms(400);
    world.press(Button::B, ms(600));
    world.run_for(ms(700));
    assert_eq!(world.app.screen(), Screen::PlayStarting);
    assert_eq!(delete(&mut world, 3, 1), Some(WebReply::InUse), "starting");
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    world.store_latency = ms(5);
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Memos);
    chord_short(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Recording);
    assert_eq!(delete(&mut world, 4, 2), Some(WebReply::InUse), "recording");
    assert_eq!(store_deletes(&world), 0);
}

#[test]
fn a_delete_of_a_missing_recording_is_already_gone_and_reloads_the_list() {
    let mut world = on_memos();
    let loads = |w: &World| {
        w.asked()
            .iter()
            .filter(|e| matches!(e, Effect::Store(StoreCmd::LoadList { .. })))
            .count()
    };
    let before = loads(&world);
    assert_eq!(delete(&mut world, 9, 1), Some(WebReply::AlreadyGone));
    assert_eq!(loads(&world), before + 1, "the list is reloaded");
    assert_eq!(store_deletes(&world), 0);
    // the second of two deletes of the same recording, while the first is under way
    world.store_latency = ms(300);
    world.request(WebEvent::DeleteRequested {
        ticket: ticket(2),
        id: id(1),
    });
    world.request(WebEvent::DeleteRequested {
        ticket: ticket(3),
        id: id(1),
    });
    world.run_for(ms(1_000));
    assert_eq!(world.reply_to(ticket(2)), Some(WebReply::Deleted));
    assert_eq!(world.reply_to(ticket(3)), Some(WebReply::AlreadyGone));
    assert_eq!(store_deletes(&world), 1);
}

#[test]
fn a_page_delete_reloads_the_shown_list_with_the_neighbor_within_p_web_sync() {
    let mut world = on_memos();
    short(&mut world, Button::B);
    assert_eq!(world.selected(), Some(2));
    // a store round trip that is slow, like the card with a capture running
    world.store_latency = ms(300);
    let asked = world.now();
    world.request(WebEvent::DeleteRequested {
        ticket: ticket(1),
        id: id(2),
    });
    world.run_for(P_WEB_SYNC);
    assert_eq!(world.reply_to(ticket(1)), Some(WebReply::Deleted));
    let shown = world
        .frames
        .entries_snapshot()
        .into_iter()
        .find(|f| {
            f.at >= asked
                && matches!(&f.item, ViewModel::Memos(v) if v.rows.iter().all(|r| r.id != id(2)))
        })
        .expect("the list without the recording");
    assert!(
        shown.at.get() - asked.get() <= P_WEB_SYNC.get(),
        "{} ms",
        shown.at.get() - asked.get()
    );
    assert_eq!(world.selected(), Some(1), "the older neighbor");
    assert_eq!(list_ids(&world), [3, 1]);
    assert!(world.asked().contains(&Effect::Store(StoreCmd::LoadList {
        select: Select::Neighbor(id(2))
    })));
    // a recording that is not selected: the selection stays
    assert_eq!(delete(&mut world, 3, 2), Some(WebReply::Deleted));
    world.run_for(ms(1_000));
    assert_eq!((world.selected(), list_ids(&world)), (Some(1), vec![1]));
}

#[test]
fn a_page_delete_on_another_screen_shows_when_the_list_comes_back() {
    let mut world = on_memos();
    short(&mut world, Button::B); // 2
    long(&mut world, Button::B);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert_eq!(delete(&mut world, 3, 1), Some(WebReply::Deleted));
    assert_eq!(
        world.app.screen(),
        Screen::MemoDetail,
        "the playback goes on"
    );
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Memos);
    assert_eq!(list_ids(&world), [2, 1]);
    assert_eq!(world.selected(), Some(2));
}

#[test]
fn a_page_delete_changes_the_memo_count_of_home() {
    let mut world = on_home();
    let ViewModel::Home(before) = last_frame(&world) else {
        panic!("home");
    };
    assert_eq!(before.memos, MemoCount::Count(3));
    assert_eq!(delete(&mut world, 2, 1), Some(WebReply::Deleted));
    world.run_for(ms(1_000));
    let ViewModel::Home(after) = last_frame(&world) else {
        panic!("home: {:?}", last_frame(&world));
    };
    assert_eq!(after.memos, MemoCount::Count(2));
    assert_eq!(world.app.screen(), Screen::Home);
}

#[test]
fn invalid_input_never_becomes_a_change_and_nothing_is_written() {
    // The page builds a change only through the validating constructors; a rejected input names its
    // reason (the page answers `Invalid(reason)`) and no request reaches the application.
    let rejected = [
        NetworkInput::parse("", "12345678").map(|_| ()),
        NetworkInput::parse(&"x".repeat(33), "12345678").map(|_| ()),
        NetworkInput::parse("Home\n", "12345678").map(|_| ()),
        NetworkInput::parse("Home", "1234567").map(|_| ()),
        NetworkInput::parse("Home", &"x".repeat(64)).map(|_| ()),
        NetworkInput::parse("Home", "pässwört").map(|_| ()),
        ZoneName::parse("Mars/Olympus").map(|_| ()),
    ];
    let reasons: Vec<Invalid> = rejected.into_iter().map(|r| r.unwrap_err()).collect();
    assert_eq!(reasons.len(), 7);
    let world = on_memos();
    assert_eq!(world.settings.settings_writes(), 0);
    assert!(!world
        .asked()
        .iter()
        .any(|e| matches!(e, Effect::PersistSettings(_))));
}

#[test]
fn a_change_the_flash_does_not_take_is_failed_and_not_applied() {
    let mut world = on_memos();
    world.settings.set_failing(true);
    let berlin = ZoneName::parse("Europe/Berlin").unwrap();
    let frames = world.frames.len();
    assert_eq!(
        settings(&mut world, 1, SettingsChange::SetZone(berlin)),
        Some(WebReply::Failed)
    );
    assert_eq!(world.frames.len(), frames, "the times did not change");
    assert_eq!(
        settings(&mut world, 2, remove_network("Home")),
        Some(WebReply::Failed)
    );
    world.settings.set_failing(false);
    stop_web(&mut world);
    world.run_for(ms(1_000));
    combo(&mut world);
    assert!(
        matches!(net_commands(&world).last(), Some(NetCmd::StartHome { .. })),
        "the network is still saved: {:?}",
        net_commands(&world)
    );
}

#[test]
fn a_valid_change_is_one_write_then_saved() {
    let mut world = on_memos();
    let before = world.asked().len();
    assert_eq!(
        settings(&mut world, 1, save_network("Office", "office-pass")),
        Some(WebReply::Saved)
    );
    let effects = world.asked()[before..].to_vec();
    assert_eq!(
        effects,
        [
            Effect::PersistSettings(save_network("Office", "office-pass")),
            Effect::WebReply(ticket(1), WebReply::Saved),
        ]
    );
    assert_eq!(world.settings.settings_writes(), 1);
    // The running web mode stays on its network
    assert_eq!(world.app.web().state(), WebState::Home);
    assert!(!net_commands(&world)
        .iter()
        .any(|c| matches!(c, NetCmd::StartHome { networks } if networks.len() == 2)));
    // ...and the next join carries both saved networks, the old one first
    assert_eq!(saved_names(&world), ["Home", "Office"]);
    stop_web(&mut world);
    world.run_for(ms(1_000));
    combo(&mut world);
    assert_eq!(
        net_commands(&world).last(),
        Some(&NetCmd::StartHome {
            networks: saved(&[("Home", "12345678"), ("Office", "office-pass")]).unwrap()
        })
    );
}

#[test]
fn several_networks_are_saved_updated_removed_and_the_sixth_is_refused() {
    let mut world = on_memos();
    for (n, name) in ["Office", "Cafe", "Phone", "Parents"]
        .into_iter()
        .enumerate()
    {
        assert_eq!(
            settings(&mut world, n as u32 + 1, save_network(name, "")),
            Some(WebReply::Saved)
        );
    }
    assert_eq!(
        saved_names(&world),
        ["Home", "Office", "Cafe", "Phone", "Parents"]
    );
    let writes = world.settings.settings_writes();
    // The page refuses a sixth name; a change that reaches the store anyway fails
    assert_eq!(
        settings(&mut world, 9, save_network("Sixth", "")),
        Some(WebReply::Failed)
    );
    assert_eq!(world.settings.settings_writes(), writes, "nothing written");
    assert_eq!(
        saved_names(&world),
        ["Home", "Office", "Cafe", "Phone", "Parents"]
    );
    // a known name still updates in place, and the empty field keeps the password
    assert_eq!(
        settings(&mut world, 10, save_network("Home", "")),
        Some(WebReply::Saved)
    );
    let mut stored = world.settings.clone();
    let networks = stored.networks().unwrap();
    let first = networks.iter().next().unwrap();
    assert_eq!(
        (first.ssid.as_str(), first.pass.expose()),
        ("Home", "12345678")
    );
    // removing one leaves the others and the device set up
    assert_eq!(
        settings(&mut world, 11, remove_network("Cafe")),
        Some(WebReply::Saved)
    );
    assert_eq!(saved_names(&world), ["Home", "Office", "Phone", "Parents"]);
    stop_web(&mut world);
    world.run_for(ms(1_000));
    combo(&mut world);
    assert!(matches!(
        net_commands(&world).last(),
        Some(NetCmd::StartHome { networks }) if networks.len() == 4
    ));
}

#[test]
fn a_network_saved_in_setup_mode_is_joined_then_synced_the_hotspot_lingers_and_ready_shows() {
    let mut world = World::new(boot(false, true), Some(card_with(&[(1, 64)])));
    world.net.in_range = network("Cafe", "s3cret-Pass").into_iter().collect();
    world.sync.set_result(Ok(UnixSecs::new(1_800_000_000)));
    world.start();
    world.run_for(ms(2_000));
    assert!(matches!(world.app.screen(), Screen::Setup { .. }));
    save_zone(&mut world, 9);
    assert_eq!(
        settings(&mut world, 1, save_network("Cafe", "s3cret-Pass")),
        Some(WebReply::Saved)
    );
    assert_eq!(
        net_commands(&world).last(),
        Some(&NetCmd::JoinFromSetup {
            network: network("Cafe", "s3cret-Pass").unwrap()
        })
    );
    assert_eq!(world.app.web().state(), WebState::SetupJoining);
    assert_eq!(world.net.radio(), Radio::Both);
    world.run_for(ms(3_500));
    assert_eq!(world.app.screen(), Screen::WebReady);
    assert_eq!(world.app.web().state(), WebState::Home);
    assert!(net_commands(&world).contains(&NetCmd::SyncClock));
    world.run_for(K_AP_LINGER);
    assert_eq!(net_commands(&world).last(), Some(&NetCmd::CloseHotspot));
    assert_eq!(world.net.radio(), Radio::Station);
    // the network is saved: the next power-on is not setup mode
    let mut next = world.reboot(nota_storage::Persistence::Synced);
    next.start();
    next.run_for(ms(2_000));
    assert_eq!(next.app.screen(), Screen::Home);
}

#[test]
fn setup_does_not_end_on_utc_a_network_saved_without_a_zone_starts_no_join_until_one_is_saved() {
    let mut world = World::new(boot(false, true), Some(card_with(&[(1, 64)])));
    world.net.in_range = network("Cafe", "s3cret-Pass").into_iter().collect();
    world.sync.set_result(Ok(UnixSecs::new(1_800_000_000)));
    world.start();
    world.run_for(ms(2_000));
    assert!(matches!(world.app.screen(), Screen::Setup { .. }));
    let setup = WebState::Hotspot(nota_core::web::HotspotReason::Setup);
    assert_eq!(
        settings(&mut world, 1, save_network("Cafe", "s3cret-Pass")),
        Some(WebReply::Saved)
    );
    world.run_for(ms(4_000));
    assert_eq!(world.app.web().state(), setup, "still setup");
    assert!(
        !net_commands(&world)
            .iter()
            .any(|c| matches!(c, NetCmd::JoinFromSetup { .. })),
        "no join: {:?}",
        net_commands(&world)
    );
    save_zone(&mut world, 2);
    settings(&mut world, 3, save_network("Cafe", "s3cret-Pass"));
    assert_eq!(world.app.web().state(), WebState::SetupJoining);
}

#[test]
fn a_failed_setup_join_keeps_the_setup_screen_and_says_so_in_a_toast() {
    let mut world = World::new(boot(false, true), Some(card_with(&[(1, 64)])));
    world.start();
    world.run_for(ms(2_000));
    save_zone(&mut world, 9);
    assert_eq!(
        settings(&mut world, 1, save_network("Cafe", "wrong-pass")),
        Some(WebReply::Saved)
    );
    world.run_for(ms(3_500));
    assert!(
        matches!(world.app.screen(), Screen::Setup { .. }),
        "{:?}",
        world.app.screen()
    );
    assert!(matches!(last_frame(&world), ViewModel::Setup(_)));
    assert_eq!(
        last_toast(&world),
        Some(ToastKind::SetupJoinFailed(Ssid::parse("Cafe").unwrap()))
    );
    assert_eq!(
        world.app.web().state(),
        WebState::Hotspot(nota_core::web::HotspotReason::Setup)
    );
    assert_eq!(world.net.radio(), Radio::Hotspot);
    assert_eq!(world.app.web().icon(), Some(WebIcon::Hotspot));
}

#[test]
fn removing_the_network_keeps_the_session_and_the_next_start_is_setup_mode() {
    let mut world = on_memos();
    assert_eq!(
        settings(&mut world, 1, remove_network("Home")),
        Some(WebReply::Saved)
    );
    assert_eq!(world.app.web().state(), WebState::Home);
    assert_eq!(world.settings.stored_wifi_blob(), None);
    stop_web(&mut world);
    world.run_for(ms(1_000));
    combo(&mut world);
    world.run_for(ms(1_000));
    assert!(matches!(
        net_commands(&world).last(),
        Some(NetCmd::StartHotspot { .. })
    ));
    assert!(matches!(world.app.screen(), Screen::Setup { .. }));
}

fn home_of(world: &World) -> nota_core::view::HomeView {
    let ViewModel::Home(view) = last_frame(world) else {
        panic!("home");
    };
    view
}

fn zone_row(world: &World) -> nota_core::view::SettingValue {
    let ViewModel::Settings(view) = last_frame(world) else {
        panic!("settings");
    };
    view.rows
        .into_iter()
        .find(|row| row.key == nota_core::view::SettingKey::Zone)
        .map(|row| row.value)
        .expect("the ZONE row")
}

#[test]
fn with_the_clock_set_and_no_zone_home_shows_the_mark_and_settings_says_not_set() {
    let mut world = on_home();
    assert!(home_of(&world).now.is_some(), "the clock is set");
    assert!(home_of(&world).zone_missing);
    chord_long(&mut world);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    assert_eq!(zone_row(&world), nota_core::view::SettingValue::Zone(None));

    let berlin = ZoneName::parse("Europe/Berlin").unwrap();
    short(&mut world, Button::A);
    chord_short(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    save_zone(&mut world, 5);
    assert!(!home_of(&world).zone_missing, "the mark is gone");
    chord_long(&mut world);
    assert_eq!(
        zone_row(&world),
        nota_core::view::SettingValue::Zone(Some(berlin)),
        "the name"
    );
}

#[test]
fn a_zone_change_redraws_a_shown_list_in_the_new_zone() {
    let mut world = on_memos();
    let berlin = ZoneName::parse("Europe/Berlin").unwrap();
    let frames = world.frames.len();
    assert_eq!(
        settings(&mut world, 1, SettingsChange::SetZone(berlin)),
        Some(WebReply::Saved)
    );
    assert_eq!(world.frames.len(), frames + 1, "one redraw");
    let ViewModel::Memos(view) = last_frame(&world) else {
        panic!("list");
    };
    assert_eq!(view.tz, berlin.rule());
    assert_eq!(
        world.settings.stored_zone_text().as_deref(),
        Some("Europe/Berlin")
    );
}

#[test]
fn a_zone_change_redraws_home_and_the_dialog_but_not_a_screen_without_a_time() {
    let mut world = on_home();
    let berlin = ZoneName::parse("Europe/Berlin").unwrap();
    let ViewModel::Home(before) = last_frame(&world) else {
        panic!("home");
    };
    let frames = world.frames.len();
    assert_eq!(
        settings(&mut world, 1, SettingsChange::SetZone(berlin)),
        Some(WebReply::Saved)
    );
    assert_eq!(world.frames.len(), frames + 1, "one redraw");
    let ViewModel::Home(after) = last_frame(&world) else {
        panic!("home");
    };
    assert!(before.now.is_some() && after.now.is_some());
    assert_ne!(before.now, after.now, "the time of the new zone");
    // a dialog shows the date of its memo
    open_detail(&mut world);
    ask_delete(&mut world);
    assert!(matches!(world.app.screen(), Screen::Dialog { .. }));
    let frames = world.frames.len();
    let utc = ZoneName::parse("UTC").unwrap();
    assert_eq!(
        settings(&mut world, 2, SettingsChange::SetZone(utc)),
        Some(WebReply::Saved)
    );
    assert_eq!(world.frames.len(), frames + 1, "the dialog is redrawn");
    // the Menu shows no time
    short(&mut world, Button::B);
    long(&mut world, Button::A);
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Menu);
    let frames = world.frames.len();
    assert_eq!(
        settings(&mut world, 3, SettingsChange::SetZone(berlin)),
        Some(WebReply::Saved)
    );
    assert_eq!(world.frames.len(), frames, "nothing to redraw");
}

#[test]
fn the_device_settings_of_the_page_are_stored_applied_and_shown_within_p_web_sync() {
    let mut world = on_memos();
    open_settings(&mut world);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    let level = VolumeLevel::new(1).unwrap();
    let changes = [
        SettingsChange::Volume(level),
        SettingsChange::Hold(P_HOLD_STEPS[0]),
        SettingsChange::Sleep(P_SLEEP_STEPS[0]),
        SettingsChange::Invert(true),
        SettingsChange::Refresh(30),
    ];
    for (n, change) in changes.into_iter().enumerate() {
        let before = world.asked().len();
        let frames = world.frames.len();
        let asked_at = world.now();
        assert_eq!(
            settings(&mut world, n as u32 + 1, change.clone()),
            Some(WebReply::Saved),
            "{change:?}"
        );
        let asked = world.asked()[before..].to_vec();
        assert_eq!(asked[0], Effect::PersistSettings(change.clone()));
        assert!(asked.contains(&Effect::WebReply(ticket(n as u32 + 1), WebReply::Saved)));
        assert_eq!(
            matches!(change, SettingsChange::Volume(_)),
            asked.contains(&Effect::Audio(AudioCmd::SetVolume(level))),
            "only a volume goes to the audio thread: {asked:?}"
        );
        assert_eq!(
            world.frames.len(),
            frames + 1,
            "{change:?}: Settings redrawn"
        );
        let drawn = world.frames.entries_snapshot().pop().unwrap().at;
        assert!(drawn.saturating_since(asked_at) <= P_WEB_SYNC, "{change:?}");
    }
    let ui = world.app.ui_settings();
    assert_eq!(
        (ui.hold, ui.sleep, ui.invert, ui.refresh),
        (P_HOLD_STEPS[0], P_SLEEP_STEPS[0], true, 30)
    );
    assert_eq!(world.app.volume(), level);
    assert!(world.app.theme().invert);
    let stored = world.settings.stored_ui();
    assert_eq!(stored.invert, Some(1), "the theme is in the flash");
    assert_eq!(
        stored.refresh,
        Some(30),
        "the refresh count is in the flash"
    );
    assert_eq!(world.settings.stored_volume(), Some(1));

    // the screen is left: nothing is written twice
    let writes = world.settings.settings_writes();
    long(&mut world, Button::A);
    world.run_for(ms(5_000));
    assert_eq!(world.settings.settings_writes(), writes);
}

#[test]
fn the_clock_from_the_browser_is_taken_only_while_it_is_not_set() {
    let mut world = World::new(unset_clock(), Some(card_with(&[(1, 64)])));
    world.start();
    world.run_for(ms(1_000));
    let set = |w: &mut World, n: u32, utc: i64| {
        w.request(WebEvent::SetClock {
            ticket: ticket(n),
            utc: UnixSecs::new(utc),
        });
        w.run_for(ms(10));
        w.reply_to(ticket(n))
    };
    let ViewModel::Home(view) = last_frame(&world) else {
        panic!("home");
    };
    assert_eq!(view.now, None, "the clock is not set");
    assert_eq!(set(&mut world, 1, 1_800_000_000), Some(WebReply::Saved));
    assert_eq!(world.rtc.writes(), [UnixSecs::new(1_800_000_000)]);
    assert_eq!(world.app.clock(), ClockState::Set);
    let ViewModel::Home(view) = last_frame(&world) else {
        panic!("home");
    };
    assert!(view.now.is_some(), "the date is there");
    assert_eq!(set(&mut world, 2, 1_900_000_000), Some(WebReply::Failed));
    assert_eq!(world.rtc.writes().len(), 1, "a set clock is not changed");
    // a chip that does not take it
    let mut failing = World::new(unset_clock(), Some(card_with(&[(1, 64)])));
    failing.rtc.set_failing(true);
    failing.start();
    failing.run_for(ms(1_000));
    assert_eq!(set(&mut failing, 1, 1_800_000_000), Some(WebReply::Failed));
    assert_eq!(failing.app.clock(), ClockState::NotSet);
}

/// A set-up device whose clock is not set.
fn unset_clock() -> nota_core::app::BootInfo {
    let mut boot = boot(true, true);
    boot.clock = ClockState::NotSet;
    boot
}

#[test]
fn the_sync_of_a_home_join_sets_the_clock_and_its_failure_changes_nothing() {
    // success: a clock that was not set is set
    let mut world = World::new(unset_clock(), Some(card_with(&[(1, 64)])));
    world.net.in_range = vec![nota_sim::home()];
    world.sync.set_result(Ok(UnixSecs::new(1_800_000_000)));
    world.start();
    world.run_for(ms(1_000));
    combo(&mut world);
    world.run_for(ms(10_000));
    assert_eq!(world.app.clock(), ClockState::Set);
    // failure: web mode goes on, no cool-down time is stored
    let mut world = World::new(unset_clock(), Some(card_with(&[(1, 64)])));
    world.net.in_range = vec![nota_sim::home()];
    world.sync.set_result(Err(TimeSyncError::Ntp));
    world.start();
    world.run_for(ms(1_000));
    combo(&mut world);
    world.run_for(ms(10_000));
    assert_eq!(world.app.web().state(), WebState::Home);
    assert_eq!(world.app.clock(), ClockState::NotSet);
    assert_eq!(world.settings.stored_sync_failure(), None);
    assert!(!world.asked().contains(&Effect::RecordSyncFailure));
}

#[test]
fn no_event_or_effect_shows_a_password() {
    // A trace build logs every event and effect with {:?}
    let mut world = World::new(boot(false, true), Some(card_with(&[(1, 64)])));
    world.net.in_range = network("Cafe", "s3cret-Pass").into_iter().collect();
    world.start();
    world.run_for(ms(2_000));
    let hotspot = world.net.ap().unwrap().pass.expose().clone();
    for _ in 0..3 {
        short(&mut world, Button::B);
    }
    save_zone(&mut world, 9);
    settings(&mut world, 1, save_network("Cafe", "s3cret-Pass"));
    world.run_for(ms(15_000));
    chord_short(&mut world);
    stop_web(&mut world);
    world.run_for(ms(1_000));
    combo(&mut world);
    world.run_for(ms(5_000));
    assert_eq!(world.app.web().state(), WebState::Home);
    let mut text = String::new();
    for e in world.events.items() {
        text += &format!("{e:?}\n{e:#?}\n");
    }
    for e in world.asked() {
        text += &format!("{e:?}\n{e:#?}\n");
    }
    assert!(!text.contains("Cafe"), "a network name is not for a log");
    for f in world.frames.items() {
        text += &format!("{f:?}\n");
    }
    text += &format!("{:?}", world.replies.items());
    assert!(text.contains("NOTA-3F2A"), "the log has the hotspot name");
    assert!(text.contains("JoinFromSetup") && text.contains("HotspotUp"));
    for secret in ["s3cret-Pass", hotspot.as_str()] {
        assert!(!text.contains(secret), "{secret} leaked");
    }
}

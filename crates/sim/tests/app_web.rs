// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Web mode in the application, end to end in virtual time: the real `App` and `Library` with
//! `SimNet` as the radio.

mod common;

use common::*;
use nota_core::app::{Effect, Screen, StoreCmd};
use nota_core::params::P_TOAST;
use nota_core::view::{
    PlayState, SettingKey, SettingValue, SetupPage, ToastKind, ViewModel, WebUi, WifiState,
};
use nota_core::web::{HotspotReason, NetCmd, NetEvent, WebIcon, WebState};
use nota_core::Button;
use nota_sim::{card_with, ms, network, saved, Radio, World};

#[test]
fn a_power_on_that_is_not_set_up_shows_the_setup_screen_first_and_starts_the_hotspot() {
    let mut world = World::new(boot(false, true), Some(card_with(&[(1, 64)])));
    world.start();
    world.run_for(ms(2_000));
    let frames = world.frames.items();
    let ViewModel::Setup(view) = &frames[0] else {
        panic!("first frame: {:?}", frames[0]);
    };
    assert_eq!(
        (view.kind, view.page),
        (HotspotReason::Setup, SetupPage::Join)
    );
    assert_eq!(view.ap.ssid, "NOTA-3F2A");
    assert_eq!(world.net.radio(), Radio::Hotspot);
    assert_eq!(
        net_commands(&world),
        [NetCmd::StartHotspot {
            reason: HotspotReason::Setup
        }]
    );
    assert_eq!(world.app.web().icon(), Some(WebIcon::Hotspot));
}

#[test]
fn a_wake_that_is_not_set_up_shows_home_and_starts_no_radio() {
    let world = device(false, false);
    assert!(matches!(world.frames.items()[0], ViewModel::Home(_)));
    assert_eq!(world.app.screen(), Screen::Home);
    assert!(net_commands(&world).is_empty());
    assert_eq!(world.net.radio(), Radio::Off);
}

#[test]
fn a_set_up_device_boots_to_home_without_radio() {
    let world = device(true, true);
    assert_eq!(world.app.screen(), Screen::Home);
    assert!(net_commands(&world).is_empty());
}

#[test]
fn the_short_chord_on_home_joins_the_home_network_and_shows_the_ready_screen() {
    let mut world = device(true, true);
    combo(&mut world);
    assert_eq!(world.app.screen(), Screen::Joining);
    let ViewModel::Joining(joining) = last_frame(&world) else {
        panic!("joining screen");
    };
    assert_eq!(joining.ssid.as_ref().map(|s| s.as_str()), Some("Home"));
    world.run_for(ms(4_000));
    let ViewModel::Ready(view) = last_frame(&world) else {
        panic!("ready screen");
    };
    assert_eq!((view.name.as_str(), view.addr), ("nota", world.net.ip));
    assert_eq!(world.net.radio(), Radio::Station);
    assert_eq!(world.app.web().state(), WebState::Home);
    assert!(net_commands(&world).contains(&NetCmd::SyncClock));
}

#[test]
fn with_several_saved_networks_the_scan_chooses_and_the_joining_screen_names_none() {
    let mut boot = boot(true, true);
    boot.networks = saved(&[("Home", "12345678"), ("Work", "work-pass-1"), ("Phone", "")]).unwrap();
    let mut world = World::new(boot, Some(card_with(&[(1, 64)])));
    // Home is saved first, but Work is stronger; Cafe is in range and not saved.
    world.net.in_range = ["Cafe", "Work", "Home"]
        .map(|name| {
            network(
                name,
                if name == "Work" {
                    "work-pass-1"
                } else {
                    "12345678"
                },
            )
            .unwrap()
        })
        .into();
    world.net.in_range[0] = network("Cafe", "").unwrap();
    world.start();
    world.run_for(ms(1_000));
    combo(&mut world);
    assert_eq!(world.app.screen(), Screen::Joining);
    let ViewModel::Joining(joining) = last_frame(&world) else {
        panic!("joining screen");
    };
    assert_eq!(joining.ssid, None, "the scan has not chosen yet");
    world.run_for(ms(4_000));
    assert_eq!(world.app.web().state(), WebState::Home);
    assert!(matches!(last_frame(&world), ViewModel::Ready(_)));
    assert!(net_commands(&world).iter().any(|c| matches!(
        c,
        NetCmd::StartHome { networks } if networks.len() == 3
    )));
}

#[test]
fn when_none_of_several_saved_networks_is_in_range_the_hotspot_opens() {
    let mut boot = boot(true, true);
    boot.networks = saved(&[("Home", "12345678"), ("Work", "work-pass-1")]).unwrap();
    let mut world = World::new(boot, Some(card_with(&[(1, 64)])));
    world.net.in_range = vec![network("Cafe", "").unwrap()];
    world.start();
    world.run_for(ms(1_000));
    combo(&mut world);
    world.run_for(ms(5_000));
    let ViewModel::Setup(view) = last_frame(&world) else {
        panic!("hotspot screen");
    };
    assert_eq!(view.kind, HotspotReason::Fallback);
}

#[test]
fn the_ready_screen_names_the_fallback_name_when_nota_is_taken() {
    let mut world = device(true, true);
    world.net.mdns_name = Some("nota-3f2a".to_string());
    combo(&mut world);
    world.run_for(ms(4_000));
    let ViewModel::Ready(view) = last_frame(&world) else {
        panic!("ready screen");
    };
    assert_eq!(view.name, "nota-3f2a");
}

#[test]
fn the_short_chord_on_a_device_that_is_not_set_up_starts_setup_mode() {
    let mut world = device(false, false);
    combo(&mut world);
    world.run_for(ms(1_000));
    let ViewModel::Setup(view) = last_frame(&world) else {
        panic!("setup screen");
    };
    assert_eq!(view.kind, HotspotReason::Setup);
}

#[test]
fn a_join_failure_opens_the_hotspot_screen() {
    let mut world = device(true, true);
    world.net.in_range.clear();
    combo(&mut world);
    world.run_for(ms(5_000));
    let ViewModel::Setup(view) = last_frame(&world) else {
        panic!("hotspot screen: {:?}", last_frame(&world));
    };
    assert_eq!(view.kind, HotspotReason::Fallback);
    assert_eq!(world.net.radio(), Radio::Hotspot);
    assert_eq!(world.app.web().icon(), Some(WebIcon::Hotspot));
}

#[test]
fn the_shorts_cycle_the_three_views_ok_leaves_the_chord_shows_them_again_a_long_stops() {
    let mut world = device(false, false);
    combo(&mut world);
    world.run_for(ms(1_000));
    let page = |world: &World| match last_frame(world) {
        ViewModel::Setup(view) => view.page,
        other => panic!("{other:?}"),
    };
    let mut pages = Vec::new();
    for _ in 0..3 {
        short(&mut world, Button::B);
        pages.push(page(&world));
    }
    assert_eq!(pages, [SetupPage::Page, SetupPage::Text, SetupPage::Join]);
    let mut back = Vec::new();
    for _ in 0..3 {
        short(&mut world, Button::A);
        back.push(page(&world));
    }
    assert_eq!(back, [SetupPage::Text, SetupPage::Page, SetupPage::Join]);
    // B long (OK) leaves to Home with web mode running
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(list_icon(&world), Some(WebIcon::Hotspot));
    assert_eq!(world.net.radio(), Radio::Hotspot, "web mode keeps running");
    assert!(!world
        .asked()
        .iter()
        .any(|e| matches!(e, Effect::Store(StoreCmd::BeginCapture))));
    // the short chord on Home shows the setup screen again, with the same password
    combo(&mut world);
    assert!(matches!(world.app.screen(), Screen::Setup { .. }));
    assert!(!net_commands(&world).contains(&NetCmd::Stop));
    // A long stops web mode and shows Home; it does not record here
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(net_commands(&world).last(), Some(&NetCmd::Stop));
    assert_eq!(world.app.web().state(), WebState::Off);
}

#[test]
fn web_mode_stops_by_a_long_on_its_screens_and_by_the_web_ui_row_anywhere() {
    // setup, hotspot and ready screens: A long (STOP), to Home
    let mut setup = device(false, false);
    combo(&mut setup);
    setup.run_for(ms(1_000));
    let mut fallback = device(true, true);
    fallback.net.in_range.clear();
    combo(&mut fallback);
    fallback.run_for(ms(5_000));
    for (name, mut world) in [("setup", setup), ("hotspot", fallback), ("ready", ready())] {
        assert!(
            matches!(world.app.screen(), Screen::Setup { .. } | Screen::WebReady),
            "{name}"
        );
        long(&mut world, Button::A);
        assert_eq!(world.app.screen(), Screen::Home, "{name}");
        assert_stopped(&world, name);
        assert_eq!(list_icon(&world), None, "{name}: the icon is gone");
    }
    // Home and Memos: the WEB UI row of Settings
    let mut home = ready();
    chord_short(&mut home);
    assert_eq!(home.app.screen(), Screen::Home);
    let mut memos = ready();
    chord_short(&mut memos);
    open_memos(&mut memos);
    assert_eq!(memos.app.screen(), Screen::Memos);
    for (name, mut world) in [("home", home), ("memos", memos)] {
        assert_ne!(world.app.web().state(), WebState::Off, "{name}");
        stop_web(&mut world);
        assert_eq!(world.app.screen(), Screen::SETTINGS, "{name}");
        assert_stopped(&world, name);
        chord_short(&mut world);
        assert_eq!(list_icon(&world), None, "{name}: the icon is gone");
    }
}

fn assert_stopped(world: &World, name: &str) {
    assert_eq!(net_commands(world).last(), Some(&NetCmd::Stop), "{name}");
    assert_eq!(
        world.app.web().state(),
        WebState::Off,
        "{name}: Stopped arrived"
    );
    assert_eq!(world.net.radio(), Radio::Off, "{name}");
    assert!(!world.server.is_running(), "{name}");
}

#[test]
fn the_short_chord_is_no_web_mode_in_a_dialog_while_recording_or_off_home() {
    let mut world = device(true, true);
    open_detail(&mut world);
    // the delete dialog
    ask_delete(&mut world);
    assert!(matches!(world.app.screen(), Screen::Dialog { .. }));
    chord_short(&mut world);
    assert!(matches!(world.app.screen(), Screen::Dialog { .. }));
    short(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    // off Home it is the next view (the memo screen's transcript), it does not start web mode; the
    // long chord goes Home
    chord_short(&mut world);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert!(net_commands(&world).is_empty());
    chord_long(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    assert!(net_commands(&world).is_empty());
    // recording (started on Home)
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Recording);
    chord_short(&mut world);
    assert_eq!(world.app.screen(), Screen::Recording);
    assert!(net_commands(&world).is_empty(), "nothing started");
    assert_eq!(world.app.web().state(), WebState::Off);
}
#[test]
fn a_memo_plays_while_web_mode_runs_and_shows_the_icon() {
    let mut world = ready();
    chord_short(&mut world);
    open_detail(&mut world);
    long(&mut world, Button::B);
    let ViewModel::MemoDetail(view) = last_frame(&world) else {
        panic!("detail");
    };
    assert_eq!(
        (view.play, view.web),
        (PlayState::Playing, Some(WebIcon::Web))
    );
    assert_eq!(world.app.web().state(), WebState::Home);
}
#[test]
fn below_the_battery_floor_the_toast_comes_and_nothing_starts() {
    let card = card_with(&[(1, recording_bytes(30))]);
    let mut world = World::new(boot(true, true), Some(card));
    // 3.6 V: 12 %, below P_WEB_BAT_MIN and above the recording cut-off
    world.battery.set_pin_mv(1_800);
    world.start();
    world.run_for(ms(1_000));
    combo(&mut world);
    assert_eq!(last_toast(&world), Some(ToastKind::WebBatteryTooLow));
    assert_eq!(world.app.toast(), Some(&ToastKind::WebBatteryTooLow));
    assert!(matches!(last_frame(&world), ViewModel::Home(_)));
    assert!(net_commands(&world).is_empty());
    world.run_for(P_TOAST);
    assert_eq!(last_toast(&world), None, "the toast timed out");
    assert_eq!(world.app.screen(), Screen::Home, "back on Home");
    assert_eq!(world.app.web().state(), WebState::Off);
}

#[test]
fn a_b_gesture_dismisses_the_battery_toast_and_does_nothing_else() {
    let card = card_with(&[(1, recording_bytes(30))]);
    let mut world = World::new(boot(true, true), Some(card));
    world.battery.set_pin_mv(1_800);
    world.start();
    world.run_for(ms(1_000));
    combo(&mut world);
    assert_eq!(world.app.toast(), Some(&ToastKind::WebBatteryTooLow));
    long(&mut world, Button::B);
    assert_eq!(world.app.toast(), None);
    assert_eq!(world.app.screen(), Screen::Home, "the Menu did not open");
    assert_eq!(last_toast(&world), None);
}

#[test]
fn ok_or_the_short_chord_on_the_ready_screen_lead_home_and_a_short_and_b_long_do_nothing() {
    for way in 0..2 {
        let mut world = ready();
        let selected = world.selected();
        match way {
            0 => short(&mut world, Button::B),
            _ => chord_short(&mut world),
        }
        assert_eq!(world.app.screen(), Screen::Home, "way {way}");
        assert_eq!(world.selected(), selected, "the press did not navigate");
        assert_eq!(list_icon(&world), Some(WebIcon::Web));
    }
    let mut world = ready();
    world.run_for(ms(4_000));
    let frames = world.frames.len();
    short(&mut world, Button::A);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::WebReady);
    assert_eq!(world.frames.len(), frames, "no label, no redraw");
}
#[test]
fn the_icon_shows_on_home_the_memo_list_and_the_memo_detail() {
    let mut world = ready();
    chord_short(&mut world);
    assert_eq!(list_icon(&world), Some(WebIcon::Web));
    open_memos(&mut world);
    assert_eq!(world.app.screen(), Screen::Memos);
    assert_eq!(list_icon(&world), Some(WebIcon::Web));
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert_eq!(list_icon(&world), Some(WebIcon::Web));
}

#[test]
fn the_ready_screen_comes_once_by_itself_and_again_by_the_short_chord_on_home() {
    let mut world = ready();
    chord_short(&mut world);
    // the connection drops and comes back: no second ready screen by itself
    world.net_event(NetEvent::Lost);
    world.run_for(ms(500));
    world.net_event(NetEvent::Rejoined);
    world.run_for(ms(500));
    let readies = |w: &World| {
        w.frames
            .items()
            .iter()
            .filter(|f| matches!(f, ViewModel::Ready(_)))
            .count()
    };
    assert_eq!(readies(&world), 1);
    assert_eq!(world.app.screen(), Screen::Home);
    // the short chord on Home shows it again (rev 1.13), web mode untouched
    combo(&mut world);
    assert_eq!(world.app.screen(), Screen::WebReady);
    assert_eq!(readies(&world), 2);
    assert!(!net_commands(&world).contains(&NetCmd::Stop));
    // a new web mode offers it again
    stop_web(&mut world);
    world.run_for(ms(1_000));
    combo(&mut world);
    world.run_for(ms(4_000));
    assert_eq!(readies(&world), 3);
}
#[test]
fn only_a_long_acts_on_the_joining_screen_and_the_chord_leaves_it_with_the_join_going_on() {
    let mut world = device(true, true);
    world.net.join_latency = ms(8_000);
    combo(&mut world);
    assert_eq!(world.app.screen(), Screen::Joining);
    // The shortcuts, B long and the rest do nothing there
    short(&mut world, Button::B);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Joining);
    // the chord goes Home, the join goes on in the background
    chord_short(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(list_icon(&world), Some(WebIcon::Web));
    // the join finishes while Home is shown: the ready screen comes
    world.run_for(ms(8_000));
    assert_eq!(world.app.screen(), Screen::WebReady);
}

#[test]
fn the_ready_screen_replaces_a_menu_opened_while_the_join_went_on() {
    let mut world = device(true, true);
    world.net.join_latency = ms(8_000);
    combo(&mut world);
    assert_eq!(world.app.screen(), Screen::Joining);
    chord_short(&mut world);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Menu);
    assert_eq!(world.app.path().depth(), 2, "Home, then the Menu");
    world.run_for(ms(8_000));
    assert_eq!(world.app.screen(), Screen::WebReady);
    short(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Menu, "back to where it was");
    assert_eq!(world.app.path().depth(), 2);
    chord_short(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
}

/// A join result during a capture, a playback or a dialog changes the header icon only.
#[test]
fn a_join_result_during_a_capture_changes_only_the_icon() {
    let mut world = device(true, true);
    world.net.join_latency = ms(6_000);
    combo(&mut world);
    // the chord leaves the joining screen, the long A records from Home
    chord_short(&mut world);
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Recording);
    world.run_for(ms(6_000));
    assert_eq!(world.app.web().state(), WebState::Home, "joined meanwhile");
    assert_eq!(world.app.screen(), Screen::Recording);
    assert!(!world
        .frames
        .items()
        .iter()
        .any(|f| matches!(f, ViewModel::Ready(_))));
    long(&mut world, Button::A);
    world.run_for(ms(1_000));
    open_new_memo(&mut world);
    assert_eq!(world.app.screen(), Screen::MemoDetail, "the new memo opens");
    assert_eq!(list_icon(&world), Some(WebIcon::Web));
    chord_long(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(list_icon(&world), Some(WebIcon::Web));
}

#[test]
fn a_fallback_during_a_playback_or_the_dialog_changes_only_the_icon() {
    for dialog in [false, true] {
        let mut world = device(true, true);
        world.net.in_range.clear();
        world.net.join_latency = ms(10_000);
        combo(&mut world);
        chord_short(&mut world);
        open_detail(&mut world);
        long(&mut world, Button::B);
        let ViewModel::MemoDetail(view) = last_frame(&world) else {
            panic!("detail");
        };
        assert_eq!(view.play, PlayState::Playing);
        if dialog {
            ask_delete(&mut world);
            assert!(matches!(world.app.screen(), Screen::Dialog { .. }));
        }
        assert_eq!(world.app.web().state(), WebState::Joining, "not yet");
        let frames = world.frames.len();
        world.run_for(ms(8_000));
        assert_eq!(world.app.web().icon(), Some(WebIcon::Hotspot));
        assert!(
            !world.frames.items()[frames..]
                .iter()
                .any(|f| matches!(f, ViewModel::Setup(_))),
            "no hotspot screen"
        );
        if dialog {
            assert!(matches!(world.app.screen(), Screen::Dialog { .. }));
        } else {
            let ViewModel::MemoDetail(view) = last_frame(&world) else {
                panic!("playback");
            };
            assert_eq!(
                view.web,
                Some(WebIcon::Hotspot),
                "the icon changed in the header"
            );
        }
    }
}

#[test]
fn record_play_and_delete_work_while_web_mode_runs() {
    let mut world = ready();
    chord_short(&mut world);
    let file = nota_core::card_path!("R0000004.WAV");
    // record 3 s
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Recording);
    world.run_for(ms(3_000));
    long(&mut world, Button::A);
    world.run_for(ms(1_000));
    open_new_memo(&mut world);
    assert_eq!(world.app.screen(), Screen::MemoDetail, "the new memo opens");
    assert_eq!(world.selected(), Some(4), "the new recording");
    assert!(
        world.card().contents(file).is_some(),
        "the recording is on the card"
    );
    // play it and delete it
    long(&mut world, Button::B);
    assert!(matches!(
        last_frame(&world),
        ViewModel::MemoDetail(view) if view.play == PlayState::Playing
    ));
    ask_delete(&mut world);
    assert!(matches!(world.app.screen(), Screen::Dialog { .. }));
    short(&mut world, Button::A);
    world.run_for(ms(1_000));
    assert_eq!(world.app.screen(), Screen::Memos);
    assert_eq!(world.card().contents(file), None, "deleted");
    assert!(world
        .card()
        .contents(nota_core::card_path!("R0000003.WAV"))
        .is_some());
    assert_eq!(
        world.app.web().state(),
        WebState::Home,
        "web mode ran through"
    );
    assert_eq!(list_icon(&world), Some(WebIcon::Web));
}

#[test]
fn a_hotspot_that_does_not_start_at_power_on_leaves_home() {
    let mut world = World::new(boot(false, true), Some(card_with(&[(1, 64)])));
    world.net.hotspot_fails = true;
    world.start();
    world.run_for(ms(2_000));
    assert!(matches!(world.frames.items()[0], ViewModel::Home(_)));
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(world.app.web().state(), WebState::Off);
}

// --- the `WEB UI` row of Settings ---------------------------------------------

/// Settings by the long chord, the cursor on `WEB UI` (the third row, after `WIFI` and `ZONE`).
fn on_the_web_ui_row(world: &mut World) {
    open_settings(world);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    short(world, Button::B);
    short(world, Button::B);
    assert_eq!(world.app.path().current().cursor, 2);
}

/// The value of a Settings row on the last frame.
fn row(world: &World, key: SettingKey) -> SettingValue {
    match last_frame(world) {
        ViewModel::Settings(view) => view
            .rows
            .into_iter()
            .find(|r| r.key == key)
            .map(|r| r.value)
            .expect("the row"),
        other => panic!("expected Settings, got {other:?}"),
    }
}

#[test]
fn b_long_on_the_web_ui_row_starts_and_stops_web_mode_like_the_chord_and_stop() {
    let mut world = device(true, true);
    on_the_web_ui_row(&mut world);
    assert_eq!(
        row(&world, SettingKey::WebUi),
        SettingValue::Web(WebUi::Off)
    );
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Joining, "as the chord does");
    world.run_for(ms(4_000));
    assert_eq!(world.app.screen(), Screen::WebReady);
    let started: Vec<_> = net_commands(&world);

    let mut by_chord = device(true, true);
    combo(&mut by_chord);
    by_chord.run_for(ms(4_000));
    assert_eq!(net_commands(&by_chord), started, "the same commands");

    // the row shows the address and the network, the second press stops web mode
    short(&mut world, Button::B);
    assert_eq!(
        world.app.screen(),
        Screen::SETTINGS,
        "where web mode was started"
    );
    let SettingValue::Web(WebUi::On(addr)) = row(&world, SettingKey::WebUi) else {
        panic!("ON <address>");
    };
    assert_eq!(Some(addr), world.app.web().addr());
    assert!(matches!(
        row(&world, SettingKey::Wifi),
        SettingValue::Wifi(WifiState::Joined(_))
    ));
    long(&mut world, Button::B);
    assert_eq!(net_commands(&world).last(), Some(&NetCmd::Stop));
    assert_eq!(world.app.screen(), Screen::SETTINGS, "Settings stays");
    assert_eq!(world.app.web().state(), WebState::Off);
    assert_eq!(world.net.radio(), Radio::Off);
    assert_eq!(
        row(&world, SettingKey::WebUi),
        SettingValue::Web(WebUi::Off)
    );
    assert!(matches!(
        row(&world, SettingKey::Wifi),
        SettingValue::Wifi(WifiState::Off { saved: 1 })
    ));
}

#[test]
fn the_web_ui_row_on_a_device_that_is_not_set_up_starts_setup_mode() {
    let mut world = device(false, false);
    on_the_web_ui_row(&mut world);
    long(&mut world, Button::B);
    world.run_for(ms(1_000));
    assert!(matches!(world.app.screen(), Screen::Setup { .. }));
    assert_eq!(world.net.radio(), Radio::Hotspot);
    assert_eq!(
        net_commands(&world),
        [NetCmd::StartHotspot {
            reason: HotspotReason::Setup
        }]
    );
}

#[test]
fn below_the_floor_the_web_ui_row_shows_the_battery_toast_over_settings() {
    let card = card_with(&[(1, recording_bytes(30))]);
    let mut world = World::new(boot(true, true), Some(card));
    world.battery.set_pin_mv(1_800);
    world.start();
    world.run_for(ms(1_000));
    on_the_web_ui_row(&mut world);
    long(&mut world, Button::B);
    assert_eq!(world.app.toast(), Some(&ToastKind::WebBatteryTooLow));
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    assert!(net_commands(&world).is_empty());
    assert_eq!(
        row(&world, SettingKey::WebUi),
        SettingValue::Web(WebUi::Off)
    );
}

#[test]
fn the_long_chord_over_a_running_web_mode_shows_the_row_on_and_stopping_follows() {
    let mut world = ready();
    chord_short(&mut world);
    chord_long(&mut world);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    assert!(matches!(
        row(&world, SettingKey::WebUi),
        SettingValue::Web(WebUi::On(_))
    ));
    short(&mut world, Button::B);
    short(&mut world, Button::B);
    long(&mut world, Button::B);
    world.run_for(ms(800));
    assert_eq!(world.app.web().state(), WebState::Off);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    assert_eq!(
        row(&world, SettingKey::WebUi),
        SettingValue::Web(WebUi::Off)
    );
}
#[test]
fn the_setup_screen_leaves_to_home_with_the_hotspot_up_and_the_device_stays_awake() {
    let mut world = device(false, true);
    assert!(matches!(world.app.screen(), Screen::Setup { .. }));
    chord_short(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(
        world.app.web().icon(),
        Some(WebIcon::Hotspot),
        "seen in the icon"
    );
    assert_eq!(world.net.radio(), Radio::Hotspot);
    assert!(!net_commands(&world).contains(&NetCmd::Stop));
    // web mode keeps the device awake until its own idle close (`P_WEB_IDLE`): no Standby before
    world.run_for(ms(4 * 60_000));
    assert!(!world
        .frames
        .items()
        .iter()
        .any(|f| matches!(f, ViewModel::Standby(_))));
}

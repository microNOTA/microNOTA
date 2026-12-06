// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The first run on the device's own screen and `RESET › PAGE PASSWORD`: the web ready screen and the hotspot's screens say "Set up on
//! the page" until the password and the zone are set (or the stored mark says so), the page's own writes end it at once, clearing a
//! forgotten password brings it back only on a device that never reached the mark, and the factory reset clears the password, the tokens
//! and the mark.

mod common;

use common::*;
use nota_core::app::Screen;
use nota_core::auth::{token_hash, PasswordHash, Tokens};
use nota_core::boot::ResetScope;
use nota_core::params::K_AUTH_SALT;
use nota_core::ports::Settings as _;
use nota_core::settings::{SettingsChange, ZoneName};
use nota_core::view::{SettingKey, SettingsLevel, ViewModel};
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_core::Button;
use nota_sim::{card_with, home, ms, World};
use nota_storage::Persistence;

/// What a device already holds of the setup before it starts.
#[derive(Clone, Copy, Default)]
struct Held {
    password: bool,
    zone: bool,
    done: bool,
}

fn hash() -> PasswordHash {
    PasswordHash::new("correct horse", [3; K_AUTH_SALT], 2).unwrap()
}

fn tokens() -> Tokens {
    let mut tokens = Tokens::new();
    tokens.add("n8n", token_hash("nota_a"), 10).unwrap();
    tokens
}

fn world(held: Held, set_up: bool) -> World {
    let card = card_with(&[(1, recording_bytes(30))]);
    let mut world = World::new(boot(set_up, true), Some(card));
    world.net.in_range = vec![home()];
    let settings = world.settings.clone();
    if held.password {
        settings.clone().with_password_hash(&hash());
        settings.clone().with_api_tokens(&tokens());
    }
    if held.zone {
        settings.clone().with_zone_text("Europe/Berlin");
    }
    if held.done {
        settings.clone().apply(SettingsChange::SetupDone).unwrap();
    }
    world.start();
    world.run_for(ms(1_000));
    world
}

/// Whether the ready screen says to set up on the page, after web mode started from Home.
fn ready_says_so(world: &mut World) -> bool {
    combo(world);
    world.run_for(ms(4_000));
    assert_eq!(world.app.screen(), Screen::WebReady);
    match last_frame(world) {
        ViewModel::Ready(view) => view.first_run,
        other => panic!("expected the ready screen, got {other:?}"),
    }
}

fn page(world: &mut World, n: u32, change: SettingsChange) {
    world.request(WebEvent::Settings {
        ticket: Ticket::new(n),
        change,
    });
    world.run_for(ms(100));
    assert_eq!(world.reply_to(Ticket::new(n)), Some(WebReply::Saved));
}

/// The cursor of the Settings level on show to `key`.
fn to_row(world: &mut World, key: SettingKey) {
    for _ in 0..30 {
        let ViewModel::Settings(view) = last_frame(world) else {
            panic!("Settings expected");
        };
        if view.rows[view.cursor].key == key {
            return;
        }
        short(world, Button::B);
    }
    panic!("no row {key:?}");
}

/// `RESET ›`, the `PAGE PASSWORD` row, its question answered YES.
fn reset_password(world: &mut World) {
    if world.app.screen() != Screen::Home {
        chord_long(world);
    }
    chord_long(world);
    world.run_for(ms(4_000));
    to_row(world, SettingKey::Menu(SettingsLevel::Reset));
    long(world, Button::B);
    to_row(world, SettingKey::ResetPassword);
    long(world, Button::B);
    world.run_for(ms(700));
    short(world, Button::A);
}

#[test]
fn a_blank_device_says_set_up_on_the_page_on_the_ready_screen() {
    assert!(ready_says_so(&mut world(Held::default(), true)));
}

#[test]
fn the_hotspot_screens_say_it_too() {
    let card = card_with(&[(1, recording_bytes(30))]);
    let mut world = World::new(boot(false, true), Some(card));
    world.start();
    world.run_for(ms(2_000));
    let ViewModel::Setup(view) = last_frame(&world) else {
        panic!("the setup screen");
    };
    assert!(view.first_run);
}

#[test]
fn a_device_with_its_password_and_zone_does_not_say_it() {
    let held = Held {
        password: true,
        zone: true,
        done: false,
    };
    assert!(!ready_says_so(&mut world(held, true)));
}

#[test]
fn a_password_alone_or_a_zone_alone_still_says_it() {
    for held in [
        Held {
            password: true,
            ..Held::default()
        },
        Held {
            zone: true,
            ..Held::default()
        },
    ] {
        assert!(ready_says_so(&mut world(held, true)));
    }
}

#[test]
fn the_stored_mark_alone_ends_it() {
    let held = Held {
        done: true,
        ..Held::default()
    };
    assert!(!ready_says_so(&mut world(held, true)));
}

#[test]
fn the_pages_password_and_zone_end_it_on_the_screen_in_either_order() {
    let berlin = || SettingsChange::SetZone(ZoneName::parse("Europe/Berlin").unwrap());
    for password_first in [true, false] {
        let mut world = world(Held::default(), true);
        assert!(ready_says_so(&mut world));
        let drawn = world.frames.items().len();
        let steps = if password_first {
            [SettingsChange::SetPassword(hash()), berlin()]
        } else {
            [berlin(), SettingsChange::SetPassword(hash())]
        };
        page(&mut world, 1, steps[0].clone());
        assert!(
            matches!(last_frame(&world), ViewModel::Ready(v) if v.first_run),
            "one step is not the setup"
        );
        page(&mut world, 2, steps[1].clone());
        assert!(
            matches!(last_frame(&world), ViewModel::Ready(v) if !v.first_run),
            "password first {password_first}"
        );
        assert!(world.frames.items().len() > drawn, "the screen was redrawn");
    }
}

#[test]
fn clearing_a_forgotten_password_brings_the_line_back_only_before_the_mark() {
    for (done, back) in [(false, true), (true, false)] {
        let held = Held {
            password: true,
            zone: true,
            done,
        };
        let mut world = world(held, true);
        assert!(!ready_says_so(&mut world));
        stop_web(&mut world);
        reset_password(&mut world);
        assert_eq!(world.password_resets, 1, "done {done}");
        assert_eq!(world.settings.stored_pwh(), None);
        assert_eq!(world.settings.stored_apitok(), None, "the tokens go too");
        assert_eq!(ready_says_so_after(&mut world), back, "done {done}");
    }
}

/// The ready screen once more, from wherever the device is.
fn ready_says_so_after(world: &mut World) -> bool {
    chord_long(world);
    ready_says_so(world)
}

#[test]
fn the_pages_removal_of_the_password_brings_the_line_back_before_the_mark() {
    let held = Held {
        password: true,
        zone: true,
        done: false,
    };
    let mut world = world(held, true);
    assert!(!ready_says_so(&mut world));
    page(&mut world, 1, SettingsChange::RemovePassword);
    assert!(matches!(last_frame(&world), ViewModel::Ready(v) if v.first_run));
}

#[test]
fn the_factory_reset_clears_the_password_the_tokens_and_the_mark() {
    for scope in [ResetScope::Device, ResetScope::DeviceAndCard] {
        let held = Held {
            password: true,
            zone: true,
            done: true,
        };
        let world = world(held, true);
        assert!(world.settings.stored_pwh().is_some());
        assert!(world.settings.stored_apitok().is_some());
        assert_eq!(world.settings.clone().setup_done(), Ok(true));
        world.settings.clone().set_reset_request(scope).unwrap();
        let next = world.reset_boot(Persistence::Written, None);
        assert_eq!(next.settings.stored_pwh(), None, "{scope:?}");
        assert_eq!(next.settings.stored_apitok(), None, "{scope:?}");
        assert_eq!(next.settings.clone().setup_done(), Ok(false), "{scope:?}");
        assert!(next.settings.is_blank(), "{scope:?}");
    }
}

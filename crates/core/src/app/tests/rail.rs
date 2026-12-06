// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The rail of a visit: with `RAIL` = `AUTO` expanded on entering, slim
//! `P_RAIL_COLLAPSE` later with one draw, never re-armed by a press, fresh on the next screen;
//! with `RAIL` = `SLIM` slim from the start with no timer; a screen whose labels
//! give B no gesture is slim from its first frame with no timer in both modes.

use super::navigation::{collect, delete_from_detail, open_detail, recording};
use super::*;
use crate::nav::Rail;
use crate::params::{P_RAIL_COLLAPSE, P_SLEEP_LIST};
use crate::view::ViewModel;

fn menu() -> Rig {
    let mut rig = Rig::with_list(3, 1_000);
    rig.long(Button::B, 1_500);
    assert_eq!(rig.app.screen(), Screen::Menu);
    rig
}

fn collapse_at(rig: &Rig) -> Option<Millis> {
    rig.app.timers.get(Timer::RailCollapse)
}

#[test]
fn a_screen_starts_expanded_and_collapses_after_p_rail_collapse_with_one_draw() {
    let mut rig = menu();
    assert_eq!(rig.app.rail(), Rail::Expanded);
    let entered = rig.app.entered;
    let end = entered.saturating_add(P_RAIL_COLLAPSE);
    assert_eq!(collapse_at(&rig), Some(end));
    collect(&mut rig, end.get() - 1);
    assert_eq!(rig.app.rail(), Rail::Expanded);
    let fx = collect(&mut rig, end.get());
    assert_eq!(fx, [Effect::Render]);
    assert_eq!(rig.app.rail(), Rail::Slim);
    let fx = collect(&mut rig, entered.get() + P_SLEEP_LIST.get() - 1);
    assert!(
        fx.is_empty(),
        "it stays so while the screen is shown: {fx:?}"
    );
}

#[test]
fn a_press_on_the_same_screen_does_not_re_arm_the_collapse() {
    let mut rig = menu();
    let armed = collapse_at(&rig);
    rig.short(Button::B, 2_400);
    assert_eq!(collapse_at(&rig), armed, "the step did not move it");
    let fx = collect(&mut rig, armed.expect("armed").get());
    assert_eq!(Rig::renders(&fx), 1);
    assert_eq!(rig.app.rail(), Rail::Slim);
    let at = rig.now.get() + 500;
    let fx = rig.short(Button::B, at);
    assert_eq!(Rig::renders(&fx), 1, "the step only");
    assert_eq!(rig.app.rail(), Rail::Slim);
    assert_eq!(collapse_at(&rig), None);
}

#[test]
fn the_next_screen_starts_expanded_again() {
    let mut rig = menu();
    let end = rig.app.entered.get() + P_RAIL_COLLAPSE.get();
    collect(&mut rig, end);
    assert_eq!(rig.app.rail(), Rail::Slim);
    let at = rig.now.get() + 500;
    rig.long(Button::B, at);
    assert_eq!(rig.app.screen(), Screen::Memos);
    assert_eq!(rig.app.rail(), Rail::Expanded);
    let end = rig.app.entered.saturating_add(P_RAIL_COLLAPSE);
    assert_eq!(collapse_at(&rig), Some(end));
    let before = rig.effects.len();
    rig.advance_to(end.get());
    assert_eq!(Rig::renders(&rig.effects[before..]), 1);
    assert_eq!(rig.app.rail(), Rail::Slim);
}

#[test]
fn home_does_not_collapse() {
    let mut rig = Rig::with_list(3, 1_000);
    assert_eq!(collapse_at(&rig), None);
    let fx = collect(&mut rig, 5_500);
    assert!(fx.is_empty(), "nothing redraws Home by itself: {fx:?}");
    assert_ne!(rig.app.rail(), Rail::Slim);
}

#[test]
fn the_recording_has_no_rail_and_nothing_collapses() {
    let mut rig = recording();
    assert_eq!(rig.app.rail(), Rail::None);
    assert_eq!(collapse_at(&rig), None);
    rig.advance_to(13_500);
    assert_eq!(rig.app.rail(), Rail::None);
    assert_eq!(collapse_at(&rig), None);
}

#[test]
fn a_dialog_keeps_the_rail_of_the_screen_under_it() {
    let mut rig = Rig::on_memos(3, 1_000);
    open_detail(&mut rig, 3_000);
    let end = rig.app.entered.get() + P_RAIL_COLLAPSE.get();
    collect(&mut rig, end);
    assert_eq!(rig.app.rail(), Rail::Slim);
    let at = rig.now.get() + 500;
    delete_from_detail(&mut rig, at);
    assert_eq!(rig.app.rail(), Rail::Slim);
    assert_eq!(collapse_at(&rig), None);
}

#[test]
fn an_idle_settings_screen_shows_one_collapse_and_then_standby() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.chord_long(1_500);
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
    let entered = rig.app.entered;
    let idle = entered.saturating_add(P_SLEEP_LIST);
    let fx = collect(&mut rig, idle.get() - 1);
    assert_eq!(fx, [Effect::Render], "the collapse, once");
    assert_eq!(rig.app.rail(), Rail::Slim);
    let fx = collect(&mut rig, idle.get());
    assert_eq!(
        fx,
        [Effect::Render, Effect::EnterDeepSleep(SleepReason::Idle)]
    );
    assert_eq!(rig.app.screen(), Screen::Standby);
    assert_eq!(rig.app.rail(), Rail::None);
}

fn slim() -> Rig {
    let mut info = boot();
    info.ui_settings.rail = RailMode::Slim;
    let mut rig = Rig::new(info);
    rig.start(0);
    rig.load(1_000, 3);
    rig
}

#[test]
fn with_rail_slim_every_screen_is_slim_from_the_start_and_nothing_collapses() {
    let mut rig = slim();
    assert_eq!(rig.app.rail(), Rail::Slim, "Home too");
    rig.long(Button::B, 1_500);
    assert_eq!(rig.app.screen(), Screen::Menu);
    assert_eq!(rig.app.rail(), Rail::Slim);
    assert_eq!(collapse_at(&rig), None);
    let fx = collect(&mut rig, 1_500 + 500 + P_RAIL_COLLAPSE.get() + 1_000);
    assert!(fx.is_empty(), "no partial for a collapse: {fx:?}");
}

#[test]
fn changing_the_rail_setting_applies_to_the_screen_on_show() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.chord_long(1_500);
    assert_eq!(rig.app.rail(), Rail::Expanded);
    // WIFI, ZONE, WEB UI, VOLUME, SLEEP, TRANSCRIBE, SENDING ›, ORGANISE, COSTS ›, REMINDERS,
    // BAT SAVER, DEFAULTS ›, DISPLAY ›: twelve steps down, then INVERT, RAIL in DISPLAY
    for i in 0..12 {
        rig.short(Button::B, 2_500 + i * 300);
    }
    rig.long(Button::B, 5_900);
    rig.short(Button::B, 6_700);
    let fx = rig.long(Button::B, 7_100);
    assert_eq!(rig.app.ui_settings().rail, RailMode::Slim);
    assert_eq!(rig.app.rail(), Rail::Slim);
    assert_eq!(collapse_at(&rig), None);
    assert!(Rig::renders(&fx) >= 1);
    rig.long(Button::B, 7_900);
    assert_eq!(rig.app.ui_settings().rail, RailMode::Auto);
    assert_eq!(rig.app.rail(), Rail::Expanded);
    assert!(collapse_at(&rig).is_some(), "the timer runs again");
}

#[test]
fn a_screen_whose_labels_give_b_no_gesture_is_slim_from_its_first_frame_with_no_timer() {
    let mut rig = Rig::on_memos(0, 1_000);
    assert!(!rig.app.labels().has_b(), "an empty list: only BACK");
    assert_eq!(rig.app.rail(), Rail::Slim);
    assert_eq!(collapse_at(&rig), None);
    let ViewModel::Memos(view) = rig.view() else {
        panic!("the list is on show");
    };
    assert_eq!(view.rail, Rail::Slim, "the first frame already has it");
    let entered = rig.app.entered.get();
    let fx = collect(&mut rig, entered + P_RAIL_COLLAPSE.get() + 500);
    assert!(fx.is_empty(), "no collapse draw, no timer effect: {fx:?}");
}

#[test]
fn with_rail_slim_a_screen_without_a_b_gesture_is_slim_and_has_no_timer_too() {
    let mut rig = slim();
    rig.store(1_100, StoreEvent::NoCard);
    rig.long(Button::B, 1_500);
    rig.long(Button::B, 2_800);
    assert_eq!(rig.app.screen(), Screen::Memos);
    assert!(!rig.app.labels().has_b());
    assert_eq!(rig.app.rail(), Rail::Slim);
    assert_eq!(collapse_at(&rig), None);
}

#[test]
fn a_screen_still_waiting_for_the_agenda_is_judged_when_it_is_there() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.short(Button::B, 1_500);
    assert_eq!(rig.app.screen(), Screen::Calendar);
    assert!(rig.app.agenda().is_none(), "the rig has no store");
    assert_eq!(rig.app.rail(), Rail::Expanded, "not judged without data");
    assert!(collapse_at(&rig).is_some());
}

#[test]
fn a_list_that_fills_while_shown_keeps_its_slim_rail_like_a_collapsed_one() {
    let mut rig = Rig::on_memos(0, 1_000);
    assert_eq!(rig.app.rail(), Rail::Slim);
    rig.load(2_000, 3);
    assert!(rig.app.labels().has_b());
    assert_eq!(rig.app.rail(), Rail::Slim);
    assert_eq!(collapse_at(&rig), None);
}

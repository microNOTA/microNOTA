// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The empty and no-card states and the card poll (`K_CARD_POLL`).

use super::*;
use crate::view::{MemoCount, MemosKind, MemosView};

fn home_count(rig: &Rig) -> MemoCount {
    match rig.view() {
        ViewModel::Home(view) => view.memos,
        other => panic!("expected Home, got {other:?}"),
    }
}

fn memos_view(rig: &Rig) -> MemosView {
    match rig.view() {
        ViewModel::Memos(view) => view,
        other => panic!("expected Memos, got {other:?}"),
    }
}

/// Home to Memos through the Menu, the Menu opened at `t`.
fn open_memos(rig: &mut Rig, t: u64) {
    rig.long(Button::B, t);
    rig.long(Button::B, t + 1_000);
    assert_eq!(rig.app.screen(), Screen::Memos);
}

fn probes(rig: &Rig) -> usize {
    rig.effects
        .iter()
        .filter(|e| **e == Effect::Store(StoreCmd::Probe))
        .count()
}

#[test]
fn an_empty_card_shows_home_straight_away_and_the_empty_list() {
    let mut rig = Rig::new(boot());
    rig.start(0);
    let fx = rig.store(300, StoreEvent::ListLoaded { ids: Vec::new() });
    assert_eq!(fx, [Effect::Render]);
    assert_eq!(
        rig.frame_done(400),
        [Effect::Store(StoreCmd::Agenda(AgendaStore::Load))]
    );
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(home_count(&rig), MemoCount::Count(0));
    open_memos(&mut rig, 1_000);
    assert_eq!(memos_view(&rig).kind, MemosKind::Empty);
}

#[test]
fn a_missing_card_shows_no_card_and_a_card_that_appears_is_picked_up_without_a_reset() {
    let mut rig = Rig::new(boot());
    rig.start(0);
    let fx = rig.store(300, StoreEvent::NoCard);
    assert_eq!(fx, [Effect::Render]);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(home_count(&rig), MemoCount::NoCard);
    // each poll tries to mount again
    let before = rig.effects.len();
    rig.advance_to(5_300);
    assert_eq!(rig.effects[before..], [Effect::Store(StoreCmd::Mount)]);
    rig.advance_to(10_300);
    assert_eq!(
        rig.effects[before..],
        [
            Effect::Store(StoreCmd::Mount),
            Effect::Store(StoreCmd::Mount)
        ]
    );
    let fx = rig.store(11_000, StoreEvent::CardAppeared);
    assert_eq!(
        fx,
        [Effect::Store(StoreCmd::LoadList {
            select: Select::Keep
        })]
    );
    rig.store(
        11_050,
        StoreEvent::ListLoaded {
            ids: vec![id(2), id(1)],
        },
    );
    rig.deliver_meta(11_100);
    assert_eq!(home_count(&rig), MemoCount::Count(2));
    open_memos(&mut rig, 12_000);
    assert_eq!(memos_view(&rig).kind, MemosKind::Normal);
    assert_eq!(rig.selected(), Some(2));
}

#[test]
fn the_memos_screen_without_a_card_answers_only_back() {
    let mut rig = Rig::new(boot());
    rig.start(0);
    rig.store(300, StoreEvent::NoCard);
    open_memos(&mut rig, 1_000);
    assert_eq!(memos_view(&rig).kind, MemosKind::NoCard);
    let at = rig.now.get() + 200;
    assert!(rig.short(Button::A, at).is_empty(), "A short is unlabelled");
    let at = rig.now.get() + 200;
    assert!(rig.long(Button::B, at).is_empty(), "B long is unlabelled");
    let at = rig.now.get() + 200;
    assert!(rig.short(Button::B, at).is_empty(), "nothing to step to");
    assert_eq!(rig.app.screen(), Screen::Memos);
}

#[test]
fn a_card_lost_during_idle_is_found_by_the_probe_and_shown() {
    let mut rig = Rig::with_list(3, 1_000);
    let before = rig.effects.len();
    rig.advance_to(6_000);
    assert_eq!(rig.effects[before..], [Effect::Store(StoreCmd::Probe)]);
    let fx = rig.store(6_002, StoreEvent::CardLost);
    assert_eq!(fx, [Effect::Render]);
    assert_eq!(home_count(&rig), MemoCount::NoCard);
    let before = rig.effects.len();
    rig.advance_to(11_100);
    assert_eq!(rig.effects[before..], [Effect::Store(StoreCmd::Mount)]);
}

#[test]
fn the_card_poll_is_periodic_on_home_and_memos_only() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.advance_to(1_000 + 3 * 5_000);
    assert_eq!(probes(&rig), 3, "Home polls");
    rig.long(Button::B, 16_100);
    assert_eq!(rig.app.screen(), Screen::Menu);
    let before = probes(&rig);
    rig.advance_to(16_100 + 15_000);
    assert_eq!(probes(&rig), before, "the Menu does not poll");
    rig.long(Button::B, 32_000);
    assert_eq!(rig.app.screen(), Screen::Memos);
    let before = probes(&rig);
    let entered = rig.app.entered.get();
    rig.advance_to(entered + 2 * 5_000);
    assert_eq!(probes(&rig) - before, 2, "Memos polls");
}

#[test]
fn a_poll_skips_a_load_in_flight_but_is_armed_again() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.advance_to(6_000);
    rig.store(6_002, StoreEvent::CardLost);
    rig.advance_to(11_000);
    rig.store(11_050, StoreEvent::CardAppeared);
    let polls = |rig: &Rig| {
        rig.effects
            .iter()
            .filter(|e| matches!(e, Effect::Store(StoreCmd::Probe | StoreCmd::Mount)))
            .count()
    };
    let before = polls(&rig);
    rig.advance_to(16_100);
    assert_eq!(polls(&rig), before, "the rescan is still running");
    assert_eq!(
        rig.app.timers.get(Timer::CardPoll),
        Some(at(21_000)),
        "armed again"
    );
}

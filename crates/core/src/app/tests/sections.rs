// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sections in the application: the default shortcuts, the Menu rows, Home after a recording, the Settings rows
//! that are still placeholders. Tasks, the Calendar and Projects
//! walk the agenda and are drawn from it in both builds: their
//! gestures are in `agenda_nav.rs`'s tests and `crates/sim/tests/app_nav.rs`.

use super::navigation::recording;
use super::*;

/// A moment 300 ms after the last one the rig reached: a new press is clear of the old ones.
fn later(rig: &Rig) -> u64 {
    rig.now.get() + 300
}

fn press_b(rig: &mut Rig) -> Vec<Effect> {
    let t = later(rig);
    rig.press(Button::B, t, t + 100)
}

/// B long: the action on the row under the cursor.
fn act(rig: &mut Rig) -> Vec<Effect> {
    let t = later(rig);
    rig.long(Button::B, t)
}

/// A long: BACK.
fn back(rig: &mut Rig) {
    let t = later(rig);
    rig.long(Button::A, t);
}

fn path(rig: &Rig) -> Vec<Screen> {
    rig.app
        .path()
        .places()
        .iter()
        .map(|place| place.screen.clone())
        .collect()
}

/// Home → the Menu → the row of `screen`, opened.
fn open_from_menu(rig: &mut Rig, screen: &Screen) {
    let t = later(rig);
    rig.long(Button::B, t);
    assert_eq!(rig.app.screen(), Screen::Menu);
    let ViewModel::Menu(view) = rig.view() else {
        panic!("the Menu is not on show");
    };
    let row = view
        .rows
        .iter()
        .position(|row| row.entry.screen() == *screen)
        .expect("the Menu has the row");
    for _ in 0..row {
        press_b(rig);
    }
    act(rig);
    assert_eq!(rig.app.screen(), *screen);
}

// --- the shortcuts and the cursor ------------------------------------------------------------

#[test]
fn the_default_shortcuts_open_tasks_and_the_calendar_over_home() {
    let mut rig = Rig::with_list(3, 1_000);
    let t = later(&rig);
    let fx = rig.short(Button::A, t);
    assert_eq!(rig.app.screen(), Screen::Tasks);
    assert_eq!(path(&rig), [Screen::Home, Screen::Tasks]);
    assert_eq!(Rig::renders(&fx), 1);
    back(&mut rig);
    assert_eq!(rig.app.screen(), Screen::Home);
    let t = later(&rig);
    rig.short(Button::B, t);
    assert_eq!(rig.app.screen(), Screen::Calendar);
    assert_eq!(
        rig.app.labels().a,
        [None, Some(crate::nav::Label::Back)],
        "the agenda is not in memory: nothing to walk to"
    );
}

// --- the Menu --------------------------------------------------------------------------------

#[test]
fn the_menu_has_six_rows_and_every_row_opens_its_screen() {
    let mut rig = Rig::with_list(3, 1_000);
    let t = later(&rig);
    rig.long(Button::B, t);
    let ViewModel::Menu(view) = rig.view() else {
        panic!("the Menu is not on show");
    };
    let entries: Vec<_> = view.rows.iter().map(|row| row.entry.screen()).collect();
    assert_eq!(
        entries,
        [
            Screen::Memos,
            Screen::Tasks,
            Screen::Calendar,
            Screen::Projects,
            Screen::Questions,
            Screen::SETTINGS
        ]
    );
    for screen in entries {
        let mut rig = Rig::with_list(3, 1_000);
        open_from_menu(&mut rig, &screen);
    }
}

#[test]
fn the_menu_has_no_count_for_the_agenda_rows_until_the_agenda_is_at_hand() {
    let mut rig = Rig::with_list(3, 1_000);
    let t = later(&rig);
    rig.long(Button::B, t);
    let ViewModel::Menu(view) = rig.view() else {
        panic!("the Menu is not on show");
    };
    assert_eq!(view.counts, None, "no agenda, no index: no number");
    let counts: Vec<_> = view.rows.iter().map(|row| view.count_of(row)).collect();
    assert!(matches!(counts[0], Some(crate::view::MenuCount::Memos(_))));
    assert!(counts[1..].iter().all(Option::is_none), "{counts:?}");
}

// --- after a recording: Home --------------------------------------

fn finished(kept: bool) -> Event {
    Event::Audio(AudioEvent::CaptureFinished {
        id: id(4),
        samples: 17 * 16_000,
        end: crate::recording::CaptureEnd::User,
        kept,
    })
}

/// A kept recording stopped by the user, the list reloaded with the new memo.
fn stopped(transcribe: bool) -> (Rig, Vec<Effect>) {
    let mut rig = recording();
    if transcribe {
        rig.app.set_transcription(super::tx::on());
    }
    rig.long(Button::A, 20_000);
    rig.send(20_500, finished(true));
    let ids: Vec<_> = (1..=4).rev().map(id).collect();
    let mut fx = rig.store(20_510, StoreEvent::ListLoaded { ids });
    fx.extend(rig.deliver_meta(20_520));
    (rig, fx)
}

#[test]
fn a_kept_recording_returns_to_home_with_transcription_on_and_off() {
    for transcribe in [true, false] {
        let (rig, fx) = stopped(transcribe);
        assert_eq!(rig.app.screen(), Screen::Home, "transcribe {transcribe}");
        assert_eq!(rig.app.path().depth(), 1);
        assert_eq!(
            rig.selected(),
            Some(4),
            "the new memo is selected in the list"
        );
        assert!(has(&fx, &Effect::Render), "Home is drawn");
        assert!(
            !fx.iter()
                .any(|e| matches!(e, Effect::Store(StoreCmd::OpenPlayback(_)))),
            "no detail opens by itself"
        );
        assert!(matches!(rig.view(), ViewModel::Home(_)));
    }
}

#[test]
fn home_waits_for_the_reloaded_list_and_the_recording_screen_stays_until_then() {
    let mut rig = recording();
    rig.long(Button::A, 20_000);
    let fx = rig.send(20_500, finished(true));
    assert!(
        !has(&fx, &Effect::Render),
        "no picture before the list: {fx:?}"
    );
    let ids: Vec<_> = (1..=4).rev().map(id).collect();
    let fx = rig.store(20_510, StoreEvent::ListLoaded { ids });
    assert!(has(&fx, &Effect::Render));
    assert_eq!(rig.app.screen(), Screen::Home);
}

#[test]
fn the_short_chord_on_tasks_switches_the_view_and_is_never_home() {
    let mut rig = Rig::with_list(3, 1_000);
    open_from_menu(&mut rig, &Screen::Tasks);
    for _ in 0..8 {
        let t = later(&rig);
        rig.chord_short(t);
        assert_eq!(rig.app.screen(), Screen::Tasks);
    }
    assert!(!rig.app.web().is_on(), "web mode is the chord on Home only");
}

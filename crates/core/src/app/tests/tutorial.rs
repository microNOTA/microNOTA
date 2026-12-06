// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tutorial: the cards wrap both
//! ways, leaving marks them seen, and a power-on of a device that has not seen them shows them
//! first, before the setup screen or Home.

use super::*;
use crate::params::P_TUTORIAL_CARDS;
use crate::view::TutorialView;

fn first_boot(networks: Networks) -> Rig {
    let mut info = boot();
    info.networks = networks;
    info.ui_settings.tutorial_seen = false;
    // a device with nothing saved starts from the hello screen's chord
    if info.networks.is_empty() {
        info.wake = Wake::Hello;
    }
    Rig::new(info)
}

fn card(rig: &Rig) -> TutorialView {
    match rig.view() {
        ViewModel::Tutorial(view) => view,
        other => panic!("expected the tutorial, got {other:?}"),
    }
}

fn written(rig: &Rig) -> Vec<SettingsChange> {
    rig.effects
        .iter()
        .filter_map(|e| match e {
            Effect::PersistSettings(change) => Some(change.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_power_on_that_has_not_seen_the_tutorial_shows_it_first() {
    let mut rig = first_boot(home());
    let fx = rig.start(0);
    assert_eq!(rig.app.screen(), Screen::Tutorial);
    assert!(fx.contains(&Effect::Render));
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Store(StoreCmd::LoadList { .. }))),
        "the boot goes on underneath: {fx:?}"
    );
    rig.load(500, 3);
    assert_eq!(
        rig.app.screen(),
        Screen::Tutorial,
        "the list does not replace it"
    );
    assert_eq!(card(&rig).card, 0);
    assert_eq!(card(&rig).cards, P_TUTORIAL_CARDS);
}

#[test]
fn the_cards_wrap_both_ways_with_one_draw_each() {
    let mut rig = first_boot(home());
    rig.start(0);
    rig.load(500, 3);
    rig.advance_to(3_500);
    for step in 1..=P_TUTORIAL_CARDS {
        // after the rail's collapse at 3 s, so that the step is the only frame
        let fx = rig.short(Button::B, 3_500 + step as u64 * 400);
        assert_eq!(Rig::renders(&fx), 1);
        assert_eq!(card(&rig).card, step % P_TUTORIAL_CARDS);
    }
    rig.short(Button::A, 6_000);
    assert_eq!(card(&rig).card, P_TUTORIAL_CARDS - 1);
    assert!(rig.long(Button::B, 7_000).is_empty(), "B long has no label");
}

#[test]
fn leaving_the_first_boot_tutorial_goes_on_to_home_and_marks_it_seen() {
    let mut rig = first_boot(home());
    rig.start(0);
    rig.load(500, 3);
    rig.long(Button::A, 2_000);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.app.path().depth(), 1);
    assert!(rig.app.ui_settings().tutorial_seen);
    rig.advance_to(5_000);
    assert_eq!(written(&rig), [SettingsChange::TutorialSeen(true)]);
    assert!(
        !rig.effects.contains(&Effect::Store(StoreCmd::BeginCapture)),
        "the A long left the tutorial, it did not record"
    );
}

#[test]
fn the_short_chord_leaves_it_too() {
    let mut rig = first_boot(home());
    rig.start(0);
    rig.load(500, 3);
    rig.chord_short(2_000);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert!(rig.app.ui_settings().tutorial_seen);
    assert!(
        !rig.app.web().is_on(),
        "the chord on the tutorial is not web mode"
    );
}

#[test]
fn a_device_started_from_the_hello_screen_shows_the_tutorial_then_the_setup_screen() {
    let mut rig = first_boot(Networks::new());
    let fx = rig.start(0);
    assert_eq!(rig.app.screen(), Screen::Tutorial);
    assert!(
        fx.iter().any(|e| matches!(e, Effect::Net(_))),
        "setup mode starts: {fx:?}"
    );
    rig.load(500, 0);
    let ap = crate::web::ApInfo {
        ssid: "NOTA-ab12".to_string(),
        pass: crate::settings::Secret::new("abcdefghjk".to_string()),
        addr: crate::params::K_AP_ADDR,
    };
    rig.send(800, Event::Net(NetEvent::HotspotUp { ap }));
    assert_eq!(rig.app.screen(), Screen::Tutorial, "the setup screen waits");
    rig.long(Button::A, 2_000);
    assert!(
        matches!(rig.app.screen(), Screen::Setup { .. }),
        "{:?}",
        rig.app.screen()
    );
}

#[test]
fn a_wake_and_a_device_that_saw_it_never_show_it() {
    let mut info = boot();
    info.ui_settings.tutorial_seen = false;
    info.wake = Wake::Chord;
    let mut rig = Rig::new(info);
    rig.start(0);
    rig.load(500, 3);
    assert_eq!(rig.app.screen(), Screen::Home);

    let mut rig = Rig::new(boot());
    rig.start(0);
    rig.load(500, 3);
    assert_eq!(rig.app.screen(), Screen::Home);
}

#[test]
fn the_long_chord_on_the_tutorial_from_settings_is_home_and_marks_it_seen() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.chord_long(1_500);
    // WIFI, ZONE ... SENDING ›, ORGANISE, COSTS ›, REMINDERS, BAT SAVER, DEFAULTS ›, DISPLAY ›,
    // BUTTONS ›, TUTORIAL: fourteen rows down
    for i in 0..14 {
        rig.short(Button::B, 2_500 + i * 300);
    }
    assert_eq!(rig.app.labels().b[1], Some(crate::nav::Label::Open));
    rig.long(Button::B, 6_900);
    assert_eq!(rig.app.screen(), Screen::Tutorial);
    rig.chord_long(8_300);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.app.path().depth(), 1);
    assert!(rig.app.ui_settings().tutorial_seen);
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! `SENDING ›` shows the outlet in the whole device: the real `App` with the sim's store, the fake
//! n8n and the card's two pages. A failed try, a refused token and a delivery appear on the card's
//! second page in the status words of the page, and none of them is ever a toast.

mod common;

use common::outlet::{outlet_device, started};
use common::{open_settings, record, short, toast_frames};
use nota_core::nav::Label;
use nota_core::outlet::answer::{Class, Problem};
use nota_core::outlet::state::{Line, Note};
use nota_core::params::P_OUT_TRIES;
use nota_core::settings::sending::{Day, OutletNote};
use nota_core::settings::tree::{self, SettingsLevel};
use nota_core::view::{SendingView, SettingKey, ViewModel};
use nota_core::{Button, Screen};
use nota_sim::{card_with, ms, OutletSaid, Slot, World};

/// Wakes the device if it sleeps, then Settings, the cursor on `SENDING ›`, B long: the card on
/// its first page.
fn open_card(world: &mut World) {
    if world.app.screen() == Screen::Standby {
        common::chord_short(world);
    }
    open_settings(world);
    let rows = tree::rows(
        SettingsLevel::Top,
        &world.app.ui_settings(),
        world.app.settings_present(),
    );
    let row = rows
        .iter()
        .position(|key| *key == SettingKey::Sending)
        .expect("SENDING › is a row");
    while world.app.path().current().cursor < row {
        short(world, Button::B);
    }
    common::long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::Sending);
}

fn card(world: &World) -> SendingView {
    match world.app.view() {
        ViewModel::Sending(view) => view,
        other => panic!("expected the SENDING card, got {other:?}"),
    }
}

fn note(view: &SendingView) -> OutletNote {
    view.outlet.note().expect("the outlet has a note")
}

#[test]
fn a_lost_answer_is_no_toast_and_the_card_counts_what_waits() {
    let mut world = started(outlet_device(card_with(&[]), false, false));
    // the wake that opens the card runs a session too: it loses its answers as well
    world.outlet.script(
        Slot::Delivery,
        (0..2 * P_OUT_TRIES).map(|_| OutletSaid::Dropped),
    );
    record(&mut world, 3);
    world.run_for(ms(300_000));
    assert_eq!(world.app.outlet_waiting(), 1, "the event waits");
    assert!(toast_frames(&world).is_empty(), "no toast at a failed try");
    assert_eq!(world.app.toast(), None);

    open_card(&mut world);
    short(&mut world, Button::B);
    let view = card(&world);
    assert_eq!(view.page, 1);
    assert_eq!(view.outlet.state(), "On, 1 waiting");
    assert!(toast_frames(&world).is_empty());
}

#[test]
fn a_refused_token_shows_on_the_second_page_and_never_as_a_toast() {
    let mut world = started(outlet_device(card_with(&[]), false, false));
    world
        .outlet
        .script(Slot::Delivery, [OutletSaid::Status(401)]);
    record(&mut world, 3);
    world.run_for(ms(60_000));
    assert!(toast_frames(&world).is_empty(), "no toast");

    open_card(&mut world);
    assert_eq!(card(&world).page, 0, "opens on the transcription's page");
    assert_eq!(world.app.labels().b[0], Some(Label::Down));
    assert_eq!(world.app.labels().a[0], None);
    short(&mut world, Button::B);
    let view = card(&world);
    assert_eq!(view.page, 1);
    assert_eq!(view.outlet.status.note, Note::Problem(Problem::Token));
    assert_eq!(view.outlet.state(), "On, 1 waiting");
    let note = note(&view);
    assert_eq!(note.head, "STOPPED BY");
    assert_eq!(note.lines, ["Token refused", "Test it on the page"]);
    let labels = world.app.labels();
    assert_eq!(labels.a[0], Some(Label::Up));
    assert_eq!(
        labels.b[0],
        Some(Label::Down),
        "the connections' page follows"
    );

    // A short walks back; A long closes, and the card opens on its first page again
    short(&mut world, Button::A);
    assert_eq!(card(&world).page, 0);
    short(&mut world, Button::B);
    common::long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    open_card(&mut world);
    assert_eq!(card(&world).page, 0);
    assert!(toast_frames(&world).is_empty());
}

#[test]
fn a_delivery_shows_its_day_and_time_in_the_zone() {
    let mut world = started(outlet_device(card_with(&[]), false, false));
    record(&mut world, 3);
    world.run_for(ms(120_000));
    assert_eq!(world.app.outlet_waiting(), 0);

    open_card(&mut world);
    short(&mut world, Button::B);
    let view = card(&world);
    assert_eq!(view.outlet.status.line, Line::Idle);
    assert!(matches!(
        view.outlet.status.note,
        Note::Last {
            class: Class::Delivered,
            ..
        }
    ));
    assert_eq!(view.outlet.state(), "On, nothing waiting");
    let stamp = view.outlet.stamp.expect("the clock and the zone are set");
    assert_eq!(stamp.day, Day::Today);
    let note = note(&view);
    assert_eq!(note.head, "LAST DELIVERY");
    assert_eq!(note.lines, [stamp.text()]);
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The settings the data file takes from the application.

use super::*;
use crate::agenda::model::Agenda;
use crate::data::export::{front, Head};
use crate::outlet::derive::Switches;
use crate::outlet::settings::{OutletForm, OutletSettings, OutletUrl};

fn rig() -> Rig {
    let mut rig = Rig::new(boot());
    rig.app.set_organise(true);
    rig.app.set_outlet(OutletSettings {
        form: OutletForm {
            on: true,
            url: Some(OutletUrl::parse("https://n8n.example.com/webhook/PATH-4711").unwrap()),
            switches: Switches::NONE,
            transcripts: false,
            audio: true,
            pull: false,
        },
        token_set: true,
    });
    rig
}

#[test]
fn the_settings_are_the_applications_own_and_leave_the_outlet_s_address_behind() {
    let rig = rig();
    let settings = rig.app.export_settings();
    assert!(settings.organise && !settings.transcribe);
    assert_eq!(settings.volume, VolumeLevel::DEFAULT);
    assert!(settings.ui.tutorial_seen);
    assert!(!settings.outlet.transcripts && settings.outlet.audio && !settings.outlet.pull);
    assert_eq!(settings.outlet.switches, Switches::NONE);
}

#[test]
fn nothing_the_application_holds_in_secret_reaches_the_file() {
    let rig = rig();
    let head = Head {
        device: rig.app.export_device(),
        exported: None,
    };
    let bytes = front(&head, &rig.app.export_settings(), &Agenda::new()).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    // the outlet's address, its switch, and the saved home network's password
    for needle in [
        "PATH-4711",
        "n8n.example.com",
        "12345678",
        "\"url\"",
        "token",
    ] {
        assert!(!text.contains(needle), "{needle}");
    }
    assert!(text.contains("\"device\":\"nota\""), "{text}");
}

#[test]
fn the_prices_in_the_file_are_the_ones_the_page_saved() {
    use crate::settings::SettingsChange;
    use crate::usage::Prices;
    use crate::web::{Ticket, WebEvent};

    let mut rig = rig();
    assert_eq!(rig.app.export_settings().prices, Prices::REFERENCE);
    let prices = Prices {
        tx: crate::params::MicroUsd::new(6_000),
        ..Prices::REFERENCE
    };
    let ticket = Ticket::new(3);
    let change = SettingsChange::Prices(prices);
    rig.send(1_000, Event::Web(WebEvent::Settings { ticket, change }));
    // the running value changes after the write, not before
    assert_eq!(rig.app.prices(), &Prices::REFERENCE);
    rig.send(1_010, Event::SettingsWritten(Ok(())));
    assert_eq!(rig.app.prices(), &prices);
    assert_eq!(rig.app.export_settings().prices, prices);
}

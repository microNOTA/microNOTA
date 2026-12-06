// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The sign-in on the whole device: the client app the page saves reaches the settings and the application, Connect makes the
//! address, and the browser's return (the page's finish and its paste make the same event) is accepted once with the state that
//! was made; the code and its verifier are the redeem's. Web mode ending forgets a Connect that waits.

mod common;

use common::conn::device;
use common::outlet::web_on_home;
use nota_core::connect::oauth::Connect;
use nota_core::connect::{Back, Kind, Seeds, SignView, Slot};
use nota_core::settings::{Secret, SettingsChange};
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_sim::{ms, World};

const CAL: Connect = Connect {
    slot: Slot::Cal,
    kind: Kind::Microsoft,
    both: false,
};

fn home() -> World {
    let mut world = device(vec![], [None, None]);
    web_on_home(&mut world);
    world
}

fn ask(world: &mut World, n: u32, event: WebEvent) -> Option<WebReply> {
    world.request(event);
    world.run_for(ms(300));
    world.reply_to(Ticket::new(n))
}

fn save_app(world: &mut World, n: u32, kind: Kind, id: &str, tenant: &str) -> Option<WebReply> {
    let change = SettingsChange::ClientApp {
        kind,
        id: id.to_owned(),
        tenant: tenant.to_owned(),
        secret: None,
    };
    ask(
        world,
        n,
        WebEvent::Settings {
            ticket: Ticket::new(n),
            change,
        },
    )
}

fn connect(world: &mut World, n: u32, connect: Connect) -> Option<WebReply> {
    let event = WebEvent::ConnConnect {
        ticket: Ticket::new(n),
        connect,
        host: Some("nota.local".to_owned()),
        own: "192.168.1.9".to_owned(),
        seeds: Seeds::new(std::array::from_fn(|i| u64::from(n) * 1000 + i as u64)),
    };
    ask(world, n, event)
}

fn finish(world: &mut World, n: u32, state: &str, back: Back) -> Option<WebReply> {
    let event = WebEvent::ConnFinish {
        ticket: Ticket::new(n),
        state: Secret::new(state.to_owned()),
        back,
    };
    ask(world, n, event)
}

fn state_of(world: &World) -> String {
    let url = world.app.conn_authorize_url().expect("an address");
    url.split('&')
        .find_map(|pair| pair.strip_prefix("state="))
        .expect("a state")
        .replace("%2E", ".")
}

#[test]
fn a_client_app_is_saved_to_the_settings_and_the_application_and_survives_a_reboot() {
    let mut world = home();
    assert_eq!(
        save_app(&mut world, 1, Kind::Microsoft, "ms-client", "contoso.com"),
        Some(WebReply::Saved)
    );
    assert_eq!(world.client_ids.get(Kind::Microsoft), Some("ms-client"));
    assert_eq!(world.client_ids.tenant(), "contoso.com");
    assert_eq!(
        world.app.client_ids().get(Kind::Microsoft),
        Some("ms-client")
    );
    let mut rebooted = world.reboot(nota_sim::Persistence::Synced);
    rebooted.start();
    rebooted.run_for(ms(500));
    assert_eq!(rebooted.app.client_ids().tenant(), "contoso.com");
}

#[test]
fn a_client_app_that_cannot_be_used_is_refused_and_nothing_is_stored() {
    let mut world = home();
    assert_eq!(
        save_app(&mut world, 1, Kind::Google, "has a space", ""),
        Some(WebReply::Failed)
    );
    assert_eq!(
        save_app(&mut world, 2, Kind::Microsoft, "ms-client", "bad/tenant"),
        Some(WebReply::Failed)
    );
    assert_eq!(world.client_ids, nota_core::connect::ClientIds::default());
    assert_eq!(world.app.client_ids().get(Kind::Google), None);
}

#[test]
fn a_connect_then_the_browsers_return_gives_the_redeem_its_code() {
    let mut world = home();
    save_app(&mut world, 1, Kind::Microsoft, "ms-client", "contoso.com");
    assert_eq!(connect(&mut world, 2, CAL), Some(WebReply::Saved));
    let url = world
        .app
        .conn_authorize_url()
        .expect("an address")
        .to_owned();
    assert!(url.starts_with("https://login.microsoftonline.com/contoso.com/oauth2/v2.0/authorize?"));
    assert_eq!(world.app.conn_sign(), SignView::Waiting(CAL));
    let state = state_of(&world);
    assert_eq!(
        finish(
            &mut world,
            3,
            &state,
            Back::Code(Secret::new("the-code".to_owned()))
        ),
        Some(WebReply::Saved)
    );
    let redeem = world.app.conn_redeem().expect("a redeem");
    assert_eq!(
        (redeem.connect, redeem.code.expose().as_str()),
        (CAL, "the-code")
    );
    assert_eq!(world.app.conn_sign(), SignView::Redeeming(CAL));
    assert_eq!(
        finish(
            &mut world,
            4,
            &state,
            Back::Code(Secret::new("again".to_owned()))
        ),
        Some(WebReply::Failed),
        "a state is used once"
    );
    assert!(world.app.conn_redeem().is_none());
}

#[test]
fn a_return_with_another_state_is_refused_and_the_wait_goes_on() {
    let mut world = home();
    save_app(&mut world, 1, Kind::Microsoft, "ms-client", "");
    connect(&mut world, 2, CAL);
    let state = state_of(&world);
    let other = state.replace(char::from(state.as_bytes()[0]), "~");
    let forged = if other == state {
        "x.nota.local".to_owned()
    } else {
        other
    };
    assert_eq!(
        finish(
            &mut world,
            3,
            &forged,
            Back::Code(Secret::new("c".to_owned()))
        ),
        Some(WebReply::Failed)
    );
    assert_eq!(world.app.conn_sign(), SignView::Waiting(CAL));
    assert_eq!(
        finish(
            &mut world,
            4,
            &state,
            Back::Code(Secret::new("c".to_owned()))
        ),
        Some(WebReply::Saved)
    );
}

#[test]
fn ending_web_mode_forgets_a_connect_that_waits() {
    let mut world = home();
    save_app(&mut world, 1, Kind::Microsoft, "ms-client", "");
    connect(&mut world, 2, CAL);
    let state = state_of(&world);
    common::stop_web(&mut world);
    world.run_for(ms(3_000));
    assert_eq!(world.app.conn_sign(), SignView::Idle, "web mode ended");
    assert_eq!(
        finish(
            &mut world,
            3,
            &state,
            Back::Code(Secret::new("c".to_owned()))
        ),
        Some(WebReply::Failed)
    );
}

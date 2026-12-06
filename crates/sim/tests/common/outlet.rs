// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Helpers of the outlet's session scenarios: a device with the outlet on, the scripts of a memo,
//! and readers of what the user's n8n got.

use nota_core::outlet::derive::Switches;
use nota_core::outlet::settings::{OutletForm, OutletUrl};
use nota_core::outlet::state::OutletState;
use nota_core::outlet::wire::{EventKind, Operation};
use nota_core::web::WebState;
use nota_sim::model::draft;
use nota_sim::{ms, OutletSeen, Reply, Said, World};
use nota_storage::outbox::STATE_PATH;
use nota_storage::MemVfs;

use super::id;
use super::org::{unstarted_org_device, MONDAY};

pub const URL: &str = "https://n8n.example.com/webhook/0123-secret-path";
pub const TOKEN: &str = "n8n-secret-token-0123";

/// The outlet on with the URL and all seven kinds; transcripts included, no audio, pull off (a pull
/// has its own scenarios).
pub fn form() -> OutletForm {
    OutletForm {
        on: true,
        url: Some(OutletUrl::parse(URL).expect("a URL")),
        switches: Switches::ALL,
        transcripts: true,
        audio: false,
        pull: false,
    }
}

/// A device with `card`, `TRANSCRIBE` and `ORGANISE` as asked, the outlet on with URL and token and
/// the home network in reach; not started.
pub fn outlet_device(card: MemVfs, transcribe: bool, organise: bool) -> World {
    outlet_device_with(card, transcribe, organise, &form())
}

pub fn outlet_device_with(
    card: MemVfs,
    transcribe: bool,
    organise: bool,
    outlet: &OutletForm,
) -> World {
    let world = unstarted_org_device(card, MONDAY, organise, true);
    world
        .settings
        .clone()
        .with_transcribe(transcribe)
        .with_outlet(outlet)
        .with_outlet_token(TOKEN);
    world
}

pub fn started(mut world: World) -> World {
    world.start();
    world.run_for(ms(2_000));
    world
}

/// What the service and the model answer for memo `n`: these words, one task named like them.
pub fn script_memo(world: &mut World, n: u32, words: &str) {
    world.service.script(id(n), [Reply::Text(words.to_owned())]);
    world.model.script(
        id(n),
        1,
        [Said::Round1(nota_core::organise::schema::Round1 {
            tasks: vec![draft::task(words)],
            ..draft::round1(words)
        })],
    );
}

/// The events the n8n got, in order, as `(kind, operation)`.
pub fn kinds(world: &World) -> Vec<(EventKind, Option<Operation>)> {
    world.outlet.event_kinds()
}

/// The deliveries the n8n got (every request that reached it, in order).
pub fn deliveries(world: &World) -> Vec<&OutletSeen> {
    world
        .outlet
        .requests_of(nota_sim::Slot::Delivery)
        .into_iter()
        .filter(|r| r.received)
        .collect()
}

/// The outlet's state file on the card.
pub fn state(world: &World) -> OutletState {
    let bytes = world.card().contents(STATE_PATH).expect("a state file");
    OutletState::decode(&bytes).expect("a state")
}

/// Web mode on the home network, from Home, and the join done (the sequence of
/// `app_org_capture.rs`: the first chord is taken at a wake only after the other).
pub fn web_on_home(world: &mut World) {
    super::combo(world);
    world.run_for(ms(4_000));
    super::chord_short(world);
    for _ in 0..40 {
        if world.app.web().state() == WebState::Home {
            return;
        }
        world.run_for(ms(500));
    }
    panic!(
        "web mode did not reach the home network: {:?}",
        world.app.web().state()
    );
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The page's side of the outlet in the whole device: the real `App` with the sim's store on an
//! in-memory card. The page's Clear empties the outbox on the card, the status the page shows is
//! what the card says after a boot, and a changed URL or token forgets a stored problem so the next
//! session may try again.

mod common;

use common::org::{agenda_of, seed, task_named, task_op, unstarted_org_device, MONDAY};
use common::recording_bytes;
use nota_core::agenda::edit::Edit;
use nota_core::outlet::answer::Problem;
use nota_core::outlet::derive::Switches;
use nota_core::outlet::settings::{OutletForm, OutletUrl};
use nota_core::outlet::state::{Line, Note, OutletState, Status};
use nota_core::settings::{Secret, SettingsChange};
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_core::UnixSecs;
use nota_sim::{card_with, ms, World};
use nota_storage::outbox::STATE_PATH;
use nota_storage::MemVfs;

const URL: &str = "https://n8n.example.com/webhook/0123-secret-path";
const OTHER: &str = "https://n8n.example.net/webhook/zzz";

fn form(address: &str) -> OutletForm {
    OutletForm {
        on: true,
        url: Some(OutletUrl::parse(address).unwrap()),
        switches: Switches::ALL,
        transcripts: true,
        audio: false,
        pull: true,
    }
}

fn card() -> MemVfs {
    let mut card = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(&mut card, [task_op(1, "Call the dentist", None)]);
    card
}

/// A started device with the outlet on at `URL`.
fn device(card: MemVfs) -> World {
    let mut world = unstarted_org_device(card, MONDAY, false, false);
    world.settings.clone().with_outlet(&form(URL));
    world.start();
    world.run_for(ms(2_000));
    world
}

fn state(card: &MemVfs) -> OutletState {
    OutletState::decode(&card.contents(STATE_PATH).expect("a state file")).expect("a state")
}

fn waiting(card: &MemVfs) -> usize {
    card.contents(nota_storage::outbox::OUTBOX_PATH)
        .map_or(0, |bytes| bytes.iter().filter(|b| **b == b'\n').count())
}

/// One task change in the outbox.
fn with_a_line(world: &mut World) {
    let task = task_named(world, "Call the dentist").expect("the task");
    world.request(WebEvent::Edit {
        ticket: Ticket::new(1),
        edit: Box::new(Edit::TaskDone {
            id: task.id,
            seen: task.changed,
            done: true,
        }),
    });
    world.run_for(ms(3_000));
    assert_eq!(waiting(world.card()), 1);
}

#[test]
fn clear_empties_the_outbox_on_the_card_and_the_status_follows() {
    let mut world = device(card());
    with_a_line(&mut world);
    assert_eq!(
        world.app.outlet_status(),
        Status {
            line: Line::Waiting(1),
            note: Note::None
        }
    );
    world.request(WebEvent::OutletClear {
        ticket: Ticket::new(9),
    });
    world.run_for(ms(2_000));
    assert!(world
        .replies
        .items()
        .contains(&(Ticket::new(9), WebReply::Saved)));
    assert_eq!(waiting(world.card()), 0, "the card's outbox");
    assert_eq!(world.app.outlet_waiting(), 0);
    assert_eq!(world.app.outlet_status().line, Line::Idle);
    assert!(agenda_of(&world).tasks().count() >= 1, "no data was lost");
}

#[test]
fn a_stored_problem_shows_after_a_boot_and_a_changed_url_forgets_it_on_the_card() {
    // an earlier boot left a refused token and a waiting line
    let seeded = {
        let mut world = device(card());
        with_a_line(&mut world);
        world.card().clone()
    };
    let mut problem = state(&seeded);
    problem.problem_found(UnixSecs::new(1_790_000_000), Problem::Token, Some(401));
    seeded.put(STATE_PATH, &problem.encode());

    let mut world = device(seeded.clone());
    assert_eq!(
        world.app.outlet_status(),
        Status {
            line: Line::Waiting(1),
            note: Note::Problem(Problem::Token)
        },
        "the status is what the card says, after a boot"
    );
    // the same address saved again keeps the problem
    world.request(WebEvent::Settings {
        ticket: Ticket::new(2),
        change: SettingsChange::Outlet(form(URL)),
    });
    world.run_for(ms(2_000));
    assert!(state(world.card()).is_blocked());
    // a new address forgets it
    world.request(WebEvent::Settings {
        ticket: Ticket::new(3),
        change: SettingsChange::Outlet(form(OTHER)),
    });
    world.run_for(ms(2_000));
    assert!(!state(world.card()).is_blocked());
    assert_eq!(world.app.outlet_status().note, Note::None);
    assert_eq!(
        waiting(world.card()),
        1,
        "the lines wait for the new address"
    );
}

#[test]
fn a_new_token_forgets_the_problem_on_the_card() {
    let seeded = {
        let mut world = device(card());
        with_a_line(&mut world);
        world.card().clone()
    };
    let mut problem = state(&seeded);
    problem.problem_found(UnixSecs::new(1_790_000_000), Problem::Token, Some(401));
    seeded.put(STATE_PATH, &problem.encode());
    let mut world = device(seeded);
    assert!(state(world.card()).is_blocked());
    world.request(WebEvent::Settings {
        ticket: Ticket::new(4),
        change: SettingsChange::SetOutletToken(Secret::new("a-new-token".to_string())),
    });
    world.run_for(ms(2_000));
    assert!(!state(world.card()).is_blocked());
    assert_eq!(world.app.outlet_status().note, Note::None);
}

#[test]
fn a_device_that_never_had_the_outlet_on_says_off_and_writes_nothing() {
    let mut world = unstarted_org_device(card(), MONDAY, false, false);
    world.start();
    world.run_for(ms(2_000));
    assert_eq!(
        world.app.outlet_status(),
        Status {
            line: Line::Off,
            note: Note::None
        }
    );
    world.request(WebEvent::OutletClear {
        ticket: Ticket::new(1),
    });
    world.run_for(ms(1_000));
    assert!(
        world.card().contents(STATE_PATH).is_none(),
        "a clear makes no outbox"
    );
}

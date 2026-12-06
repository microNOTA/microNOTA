// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! What the page's Connections group changes in a row (the switch for the other side's reminders, the first-sync
//! answer, Disconnect): the settings the executor stores, the state on the card, the links in the agenda, and the reset.

mod common;

use common::conn::{device, device_set, linked, state, EDITED, SYNCED};
use nota_core::boot::ResetScope;
use nota_core::connect::First;
use nota_core::connect::{ConnEvent, ConnStore, Fresh, Kind, Slot};
use nota_core::ports::Settings;
use nota_core::web::{ConnAsk, Ticket, WebEvent, WebReply};
use nota_sim::{ms, World};
use nota_storage::Persistence;

fn ask(world: &mut World, n: u32, slot: Slot, ask: ConnAsk) -> Option<WebReply> {
    world.request(WebEvent::Conn {
        ticket: Ticket::new(n),
        slot,
        ask,
    });
    world.run_for(ms(2_000));
    world.reply_to(Ticket::new(n))
}

fn tasks(kind: Kind, read: Option<i64>) -> World {
    device(
        vec![
            linked(1, "Water plants", "r1", "v1", EDITED),
            linked(2, "Old news", "r2", "v1", SYNCED - 10),
        ],
        [None, Some((kind, Some(state(kind, read))))],
    )
}

fn card_state(world: &mut World, slot: Slot) -> Result<(), Fresh> {
    let settings = world.conn_settings[usize::from(slot.number()) - 1]
        .clone()
        .unwrap_or_else(|| common::conn::settings(Kind::CalDav));
    match world.store_conn(&ConnStore::Load { slot, settings }) {
        ConnEvent::Loaded { state, .. } => state.map(|_| ()),
        other => panic!("{other:?}"),
    }
}

fn linked_tasks(world: &World) -> usize {
    world
        .app
        .agenda()
        .expect("an agenda")
        .tasks()
        .filter(|task| task.link.is_some())
        .count()
}

// --- the switch for the other side's reminders ------------------------------------------------------------------

#[test]
fn the_reminders_switch_is_stored_and_the_app_follows_it() {
    let mut world = tasks(Kind::CalDav, Some(SYNCED));
    assert!(!world.app.connection(Slot::Task).unwrap().remind);
    assert_eq!(
        ask(&mut world, 1, Slot::Task, ConnAsk::Remind(true)),
        Some(WebReply::Saved)
    );
    assert!(world.conn_settings[1].as_ref().unwrap().remind, "stored");
    assert!(world.app.connection(Slot::Task).unwrap().remind, "applied");
    assert_eq!(
        ask(&mut world, 2, Slot::Task, ConnAsk::Remind(false)),
        Some(WebReply::Saved)
    );
    assert!(!world.conn_settings[1].as_ref().unwrap().remind);
    assert!(!world.app.connection(Slot::Task).unwrap().remind);
}

#[test]
fn the_switch_of_a_row_that_is_not_connected_is_refused() {
    let mut world = tasks(Kind::CalDav, Some(SYNCED));
    assert_eq!(
        ask(&mut world, 1, Slot::Cal, ConnAsk::Remind(true)),
        Some(WebReply::Failed)
    );
    assert_eq!(world.conn_settings[0], None);
}

// --- the first-sync answer ----------------------------------------------------------------------------------------

#[test]
fn the_first_sync_answer_is_kept_in_the_state_on_the_card_until_the_first_read_ends() {
    let mut world = tasks(Kind::CalDav, None);
    assert_eq!(world.app.conn_state(Slot::Task).unwrap().first, None);
    assert_eq!(
        ask(&mut world, 1, Slot::Task, ConnAsk::First(First::New)),
        Some(WebReply::Saved)
    );
    assert_eq!(
        world.app.conn_state(Slot::Task).unwrap().first,
        Some(First::New)
    );
    let settings = world.conn_settings[1].clone().unwrap();
    match world.store_conn(&ConnStore::Load {
        slot: Slot::Task,
        settings,
    }) {
        ConnEvent::Loaded { state, .. } => {
            assert_eq!(state.ok().and_then(|s| s.first), Some(First::New));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        ask(&mut world, 2, Slot::Task, ConnAsk::First(First::Send)),
        Some(WebReply::Saved),
        "it can be changed before the first read"
    );
    assert_eq!(
        world.app.conn_state(Slot::Task).unwrap().first,
        Some(First::Send)
    );
}

#[test]
fn the_question_is_open_until_the_first_read_has_ended() {
    let mut world = tasks(Kind::CalDav, None);
    assert_eq!(world.app.conn_first_asked(Slot::Task), Some(None));
    assert_eq!(world.app.conn_first_asked(Slot::Cal), None, "no such row");
    ask(&mut world, 1, Slot::Task, ConnAsk::First(First::New));
    assert_eq!(
        world.app.conn_first_asked(Slot::Task),
        Some(Some(First::New))
    );
    let read = tasks(Kind::CalDav, Some(SYNCED));
    assert_eq!(read.app.conn_first_asked(Slot::Task), None);
}

#[test]
fn the_answer_after_the_first_read_changes_nothing_and_says_so() {
    let mut world = tasks(Kind::CalDav, Some(SYNCED));
    assert_eq!(
        ask(&mut world, 1, Slot::Task, ConnAsk::First(First::New)),
        Some(WebReply::Failed)
    );
    assert_eq!(world.app.conn_state(Slot::Task).unwrap().first, None);
}

// --- Disconnect ------------------------------------------------------------------------------------------------------

#[test]
fn disconnect_removes_the_settings_and_the_state_unlinks_every_item_and_asks_nothing_of_the_other_side(
) {
    let mut world = tasks(Kind::CalDav, Some(SYNCED));
    assert_eq!(linked_tasks(&world), 2);
    let requests = world.remotes[1].requests().len();
    assert_eq!(
        ask(&mut world, 1, Slot::Task, ConnAsk::Disconnect),
        Some(WebReply::Saved)
    );
    assert_eq!(world.conn_settings[1], None, "the settings are gone");
    assert!(world.app.connection(Slot::Task).is_none());
    assert_eq!(card_state(&mut world, Slot::Task), Err(Fresh::Missing));
    let agenda = world.app.agenda().expect("an agenda");
    assert_eq!(agenda.tasks().count(), 2, "every item stays");
    assert_eq!(linked_tasks(&world), 0, "and none is linked");
    assert_eq!(world.remotes[1].requests().len(), requests, "no request");
    assert_eq!(
        world.app.conn_cards()[1],
        nota_core::settings::sending::ConnCard::not_connected(Slot::Task)
    );
}

#[test]
fn disconnect_of_the_calendar_leaves_the_tasks_row_on_the_same_account_working() {
    let mut world = device_set(
        Vec::new(),
        [
            Some((Kind::Microsoft, Some(state(Kind::Microsoft, Some(SYNCED))))),
            Some((Kind::Microsoft, Some(state(Kind::Microsoft, Some(SYNCED))))),
        ],
        false,
        &|slot, row| row.same_account = slot == Slot::Task,
    );
    assert_eq!(
        ask(&mut world, 1, Slot::Cal, ConnAsk::Disconnect),
        Some(WebReply::Saved)
    );
    assert!(world.app.connection(Slot::Cal).is_none());
    let task = world.app.connection(Slot::Task).expect("still connected");
    assert!(!task.same_account, "with a secret of its own");
}

#[test]
fn a_row_that_is_not_connected_has_nothing_to_disconnect() {
    let mut world = tasks(Kind::CalDav, Some(SYNCED));
    assert_eq!(
        ask(&mut world, 1, Slot::Cal, ConnAsk::Disconnect),
        Some(WebReply::Failed)
    );
}

// --- the data file -------------------------------------------------------------------------------------------------

#[test]
fn the_data_file_shows_the_connected_rows_and_no_secret() {
    let world = tasks(Kind::CalDav, Some(SYNCED));
    let settings = world.app.export_settings();
    assert_eq!(settings.connections[0], None);
    assert_eq!(settings.connections[1], world.conn_settings[1]);
}

// --- the reset ---------------------------------------------------------------------------------------------------------

#[test]
fn the_reset_removes_every_connection_and_keeps_the_other_side() {
    let world = tasks(Kind::CalDav, Some(SYNCED));
    world
        .settings
        .clone()
        .set_reset_request(ResetScope::Device)
        .expect("a request");
    let next = world.reset_boot(Persistence::Written, None);
    assert_eq!(next.conn_settings, [None, None]);
    assert_eq!(
        next.remotes[1].requests().len(),
        world.remotes[1].requests().len()
    );
}

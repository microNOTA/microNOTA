// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! No memo is lost between the steps: `R0000010`'s card (a transcript, no organise state, no result)
//! is queued and organised by the next session, and a power cut at any write between the memo's
//! transcript and its commit leaves a memo that the next boot organises. The real `App`, store and
//! card, the service and the model scripted.

mod common;

use common::org::{memo_op, memo_title, org_device, said, seed, unstarted_org_device, MONDAY};
use common::{id, record, recording_bytes};
use nota_core::transcribe::state::{Stored, StoredState};
use nota_core::UnixSecs;
use nota_sim::model::draft;
use nota_sim::{card_with, home, ms, World};
use nota_storage::{transcript, MemVfs, Persistence};

/// The memo of the case: recorded and transcribed, organised by nobody.
const LOST: u32 = 4;

/// `R0000010`'s card: memo 1 was organised by an earlier session (its commit is in the agenda), memo
/// 2 has its recording, its transcript and its done line, and no `.OGS`, no `.ORG`, no commit.
fn r0000010s_card() -> MemVfs {
    let mut card = card_with(&[1, 2].map(|n| (n, recording_bytes(30))));
    seed(&mut card, [memo_op(1, &[(1, "Buy milk")], &[])]);
    transcript::write_transcript(&mut card, id(2), "Call the dentist tomorrow").unwrap();
    let done = Stored::new(
        StoredState::Done,
        Some(UnixSecs::new(MONDAY - 600)),
        "gpt-4o-mini-transcribe",
    );
    transcript::write_state(&mut card, id(2), &done).unwrap();
    card
}

#[test]
fn a_transcript_without_an_organise_state_is_queued_at_boot_and_organised() {
    let mut world = unstarted_org_device(r0000010s_card(), MONDAY, true, true);
    world.model.script(id(2), 1, [draft::round1("Dentist")]);
    world.start();
    world.run_for(ms(180_000));

    assert_eq!(
        memo_title(&world, 2).as_deref(),
        Some("Dentist"),
        "the memo is queued again and organised"
    );
}

/// A device on a fresh card that records memo `LOST`, then loses the card's power after `cut`
/// writes (`None`: never) and runs three minutes; returns it with the number of writes that
/// followed the recording.
fn run_with_cut(cut: Option<usize>) -> (World, usize) {
    let mut world = org_device(
        card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30)))),
        MONDAY,
        true,
        true,
    );
    world.model.script(id(LOST), 1, [draft::round1("Invoice")]);
    said(&mut world, LOST, "Send the invoice tomorrow");
    record(&mut world, 5);
    let before = world.card().events();
    if let Some(cut) = cut {
        world.card().cut_power_after(cut, false);
    }
    world.run_for(ms(180_000));
    let writes = world.card().events() - before;
    (world, writes)
}

/// The same card after the power came back and a power-on boot with the network in reach.
fn rebooted(world: &World) -> World {
    let mut back = world.reboot(Persistence::Synced);
    back.utc_at_boot = Some(UnixSecs::new(MONDAY + 3_600));
    back.net.in_range = vec![home()];
    back.store_latency = ms(100);
    back.model.script(id(LOST), 1, [draft::round1("Invoice")]);
    said(&mut back, LOST, "Send the invoice tomorrow");
    back.start();
    back.run_for(ms(180_000));
    back
}

#[test]
fn a_power_cut_at_any_write_between_the_steps_loses_no_memo() {
    let (whole, writes) = run_with_cut(None);
    assert_eq!(
        memo_title(&whole, LOST).as_deref(),
        Some("Invoice"),
        "the control: without a cut the memo is organised"
    );
    assert!(writes > 4, "the flow writes the steps one by one: {writes}");

    let mut lost = Vec::new();
    for cut in 0..=writes {
        let (cut_short, _) = run_with_cut(Some(cut));
        let back = rebooted(&cut_short);
        if memo_title(&back, LOST).as_deref() != Some("Invoice") {
            lost.push(cut);
        }
    }
    assert!(
        lost.is_empty(),
        "the memo is never organised after a cut at write {lost:?} of {writes}"
    );
}

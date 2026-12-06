// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Creates without a key, end to end in virtual time: Google Tasks gives no id of ours to a create, so a create whose answer
//! is lost is found again by its list and title, and one that never arrived is sent again after a read that did not find it.
//! The real `App`, the sim's store and `tx`, and the generic `FakeRemote` with `keyless` (it keeps no key, and its read cursor
//! names the time of the read as Google's does).

mod common;

use common::conn::{device, fields, remote_titles, session, state, titles};
use common::org::{agenda_of, task_named, task_op, MONDAY};
use nota_core::connect::{Kind, Slot};
use nota_core::time::UnixSecs;
use nota_sim::connect::{Call, Said};
use nota_sim::World;

const SYNCED: i64 = common::conn::SYNCED;

fn google(titles: &[&str]) -> World {
    let ops = titles
        .iter()
        .zip(1..)
        .map(|(title, n)| task_op(n, title, None))
        .collect::<Vec<_>>();
    let mut world = device(
        ops,
        [
            None,
            Some((Kind::Google, Some(state(Kind::Google, Some(SYNCED))))),
        ],
    );
    world.remotes[1].keyless = true;
    // the other side's clock is the device's, a little ahead
    world.remotes[1].set_utc(UnixSecs::new(MONDAY + 3_600));
    world
}

fn linked(world: &World, title: &str) -> bool {
    task_named(world, title).is_some_and(|t| t.link.is_some())
}

fn pending(world: &World) -> usize {
    agenda_of(world).pending_creates().len()
}

#[test]
fn a_create_whose_answer_is_lost_is_found_by_its_list_and_title_and_not_sent_again() {
    let mut world = google(&["Call Anna"]);
    world.remotes[1].script(Call::Push, [Said::Dropped]);
    session(&mut world);
    assert_eq!(
        remote_titles(&world, Slot::Task),
        ["Call Anna"],
        "once there"
    );
    assert_eq!(titles(&world), ["Call Anna"], "once here");
    assert_eq!(world.remotes[1].applied().len(), 1, "the create went once");
    assert_eq!(
        world.remotes[1].pushes().len(),
        1,
        "and was not tried again"
    );
    assert!(linked(&world, "Call Anna"), "the read linked it");
    assert_eq!(pending(&world), 0, "the link took the row away");
}

#[test]
fn a_create_that_never_arrived_is_held_until_a_read_has_not_found_it_then_sent_again_once() {
    let mut world = google(&["Call Anna"]);
    world.remotes[1].script(Call::Push, [Said::TryAgain]);
    session(&mut world);
    assert!(
        remote_titles(&world, Slot::Task).is_empty(),
        "nothing arrived"
    );
    assert!(!linked(&world, "Call Anna"));
    assert_eq!(pending(&world), 1, "the row was written before the request");
    let tries = world.remotes[1].pushes().len();
    // the read of this session ended whole after the row and found nothing: the next session sends the create again
    session(&mut world);
    assert_eq!(remote_titles(&world, Slot::Task), ["Call Anna"]);
    assert_eq!(world.remotes[1].applied().len(), 1);
    assert_eq!(world.remotes[1].pushes().len(), tries + 1);
    assert!(linked(&world, "Call Anna"));
    assert_eq!(titles(&world), ["Call Anna"]);
    assert_eq!(pending(&world), 0);
}

#[test]
fn a_create_held_for_a_read_is_not_sent_while_the_reads_fail() {
    let mut world = google(&["Call Anna"]);
    world.remotes[1].script(Call::Push, [Said::TryAgain]);
    world.remotes[1].script(Call::Read, [Said::TryAgain, Said::TryAgain, Said::TryAgain]);
    session(&mut world);
    let pushes = world.remotes[1].pushes().len();
    // no read ended whole since the row: nothing tells whether the create went through
    world.remotes[1].script(Call::Read, [Said::TryAgain, Said::TryAgain, Said::TryAgain]);
    session(&mut world);
    assert_eq!(world.remotes[1].pushes().len(), pushes, "held");
    assert_eq!(pending(&world), 1);
}

#[test]
fn a_task_the_other_user_made_before_the_create_is_not_taken_for_it() {
    let mut world = google(&["Call Anna"]);
    // "Call Anna" made by the other user hours before the device's create
    world.remotes[1].set_utc(UnixSecs::new(MONDAY - 7_200));
    world.remotes[1].add(fields("Call Anna"));
    world.remotes[1].set_utc(UnixSecs::new(MONDAY + 3_600));
    world.remotes[1].script(Call::Push, [Said::Dropped]);
    session(&mut world);
    // the device's own is found by the read (the later one), the old one comes in as a task of its own
    assert_eq!(world.remotes[1].applied().len(), 1, "one create");
    assert_eq!(
        remote_titles(&world, Slot::Task),
        ["Call Anna", "Call Anna"]
    );
    assert_eq!(titles(&world), ["Call Anna", "Call Anna"]);
}

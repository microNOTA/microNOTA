// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The `World` holds one other side per connection row: each is its own, and the sim's slot lookup agrees with
//! the array.

mod common;

use common::device;
use nota_core::connect::conv::RemoteFields;
use nota_core::connect::Slot;
use nota_sim::connect::Order;
use nota_sim::ms;

fn titled(title: &str) -> RemoteFields {
    RemoteFields {
        title: title.to_owned(),
        ..RemoteFields::default()
    }
}

#[test]
fn the_world_holds_one_other_side_per_slot() {
    let mut world = device(true, true);
    world.remote(Slot::Cal).add(titled("event"));
    assert_eq!(world.remote(Slot::Cal).live(), 1);
    assert_eq!(world.remote(Slot::Task).live(), 0);
    world.remote(Slot::Task).add(titled("task"));
    world.remote(Slot::Task).add(titled("task 2"));
    assert_eq!(world.remotes[0].live(), 1);
    assert_eq!(world.remotes[1].live(), 2);

    let got = world
        .remote(Slot::Task)
        .serve(ms(10), &Order::read(None))
        .settle();
    assert_eq!(got.items.len(), 2);
}

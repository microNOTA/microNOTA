// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The update look in the sessions, end to end in virtual time: the end of a sync session looks last and then the radio goes down, web
//! mode at home looks once and keeps the radio, the hotspot never looks, Check now joins for the look alone and turns the radio off, a
//! recording that comes while the look runs waits for it (never two TLS clients, never the radio stopped under one). The real `App`, the
//! sim's `tx` and `net`, `FakeReleases`.

mod common;

use common::outlet::web_on_home;
use common::{boot, queue_on, uploads, KEY};
use nota_core::app::{Effect, LookSeen};
use nota_core::time::UnixSecs;
use nota_core::update::flow::{Moment, Skip};
use nota_core::update::version::Version;
use nota_core::web::{NetCmd, Ticket, WebEvent, WebReply};
use nota_sim::{card_with, home, ms, Radio, UpdateJobLog, World};

const BASE: i64 = 1_790_000_000;

fn version(text: &str) -> Version {
    Version::parse(text).expect("version")
}

/// A device running 0.1.0 with the update state, a newer release on the fake GitHub, the clock set, the home network in range and
/// `TRANSCRIBE` on; memo 1 waits on the card when `queued`. Started.
fn rig(queued: bool) -> World {
    let mut card = card_with(&[(1, common::recording_bytes(30))]);
    if queued {
        queue_on(&mut card, &[1]);
    }
    let mut world = World::new(boot(true, true), Some(card));
    world.net.in_range = vec![home()];
    world
        .settings
        .clone()
        .with_transcribe(true)
        .with_api_key(KEY)
        .with_organise(false);
    world.utc_at_boot = Some(UnixSecs::new(BASE));
    world.update_run = Some(version("0.1.0"));
    world.releases.publish("v0.2.0", false).expect("a tag");
    world.start();
    world
}

fn looks(world: &World) -> Vec<Moment> {
    world
        .update_jobs
        .iter()
        .filter_map(|job| match job {
            UpdateJobLog::Look(moment) => Some(*moment),
            UpdateJobLog::Scan | UpdateJobLog::Install(..) => None,
        })
        .collect()
}

fn scans(world: &World) -> usize {
    world.update_jobs.len() - looks(world).len()
}

fn index_of(world: &World, find: impl Fn(&Effect) -> bool) -> Option<usize> {
    world.asked().iter().position(find)
}

fn offered(world: &World) -> Option<Version> {
    let parts = world.app.update_parts().expect("the update state");
    parts.flow.offers(parts.running).release.map(|o| o.version)
}

fn assert_clean(world: &World) {
    assert_eq!(world.tls.overlaps(), 0, "one client at a time");
    assert_eq!(
        world.tls.stopped_under(),
        0,
        "the radio never stops under a client"
    );
    assert_eq!(world.tls.now(), 0, "every client is dropped");
}

#[test]
fn a_session_after_a_recording_looks_last_and_the_radio_goes_down_after_it() {
    let mut world = rig(true);
    world.run_for(ms(120_000));
    assert_eq!(uploads(&world), [(1, 0)]);
    assert_eq!(looks(&world), [Moment::SessionEnd]);
    assert_eq!(world.releases.requests().lists, 1);
    let upload = index_of(&world, |e| matches!(e, Effect::Tx(_))).expect("an upload");
    let look = index_of(&world, |e| matches!(e, Effect::UpdateLook(_))).expect("a look");
    let down = index_of(&world, |e| matches!(e, Effect::Net(NetCmd::Stop))).expect("a stop");
    assert!(
        upload < look && look < down,
        "the look is the last step: {upload} {look} {down}"
    );
    assert_eq!(world.net.radio(), Radio::Off);
    assert_eq!(
        offered(&world),
        Some(version("0.2.0")),
        "Home's mark and the row follow"
    );
    assert!(
        world.upd_kv.writes().contains(&"upd.look"),
        "{:?}",
        world.upd_kv.writes()
    );
    assert_clean(&world);
}

#[test]
fn a_second_session_in_the_same_boot_makes_no_look() {
    let mut world = rig(true);
    world.run_for(ms(120_000));
    assert_eq!(looks(&world).len(), 1);
    common::record(&mut world, 3);
    world.run_for(ms(120_000));
    assert_eq!(uploads(&world).len(), 2, "the second memo was sent");
    assert_eq!(looks(&world).len(), 1, "once, not at every session");
    assert_eq!(world.releases.requests().lists, 1);
    assert_eq!(world.net.radio(), Radio::Off);
    assert_eq!(
        world.app.look_seen(),
        Some(LookSeen::Skip(Skip::AlreadyLooked)),
        "the device says why it did not look the second time"
    );
    assert_clean(&world);
}

#[test]
fn web_mode_at_home_looks_once_and_keeps_the_radio() {
    let mut world = rig(false);
    world.run_for(ms(2_000));
    web_on_home(&mut world);
    world.run_for(ms(20_000));
    assert_eq!(looks(&world), [Moment::WebMode]);
    assert_eq!(
        world.net.radio(),
        Radio::Station,
        "web mode keeps the radio"
    );
    assert_eq!(offered(&world), Some(version("0.2.0")));
    common::stop_web(&mut world);
    world.run_for(ms(10_000));
    web_on_home(&mut world);
    world.run_for(ms(20_000));
    assert_eq!(looks(&world).len(), 1, "once per boot");
    assert_eq!(world.releases.requests().lists, 1);
}

#[test]
fn the_hotspot_never_looks_and_the_page_cannot_ask_for_one_there() {
    let mut world = rig(false);
    world.net.in_range.clear();
    world.run_for(ms(2_000));
    common::combo(&mut world);
    world.run_for(ms(4_000));
    common::chord_short(&mut world);
    world.run_for(ms(30_000));
    assert!(
        matches!(
            world.app.web().state(),
            nota_core::web::WebState::Hotspot(_)
        ),
        "{:?}",
        world.app.web().state()
    );
    world.request(WebEvent::UpdateCheck {
        ticket: Ticket::new(5),
    });
    world.run_for(ms(10_000));
    assert_eq!(world.reply_to(Ticket::new(5)), Some(WebReply::Failed));
    assert!(looks(&world).is_empty());
    assert_eq!(world.releases.requests().lists, 0);
}

#[test]
fn check_now_joins_for_the_look_alone_scans_the_card_and_turns_the_radio_off() {
    let mut world = rig(false);
    world.run_for(ms(2_000));
    let starts_before = common::starts(&world);
    world.request(WebEvent::UpdateCheck {
        ticket: Ticket::new(7),
    });
    world.run_for(ms(30_000));
    assert_eq!(world.reply_to(Ticket::new(7)), Some(WebReply::Saved));
    assert_eq!(
        common::starts(&world),
        starts_before + 1,
        "joined like the time sync"
    );
    assert_eq!(looks(&world), [Moment::CheckNow]);
    assert!(scans(&world) >= 1, "the card file is scanned on Check now");
    assert_eq!(offered(&world), Some(version("0.2.0")));
    assert_eq!(world.net.radio(), Radio::Off, "the radio is off after it");
    assert_clean(&world);

    world.request(WebEvent::UpdateCheck {
        ticket: Ticket::new(8),
    });
    world.run_for(ms(30_000));
    assert_eq!(
        looks(&world),
        [Moment::CheckNow, Moment::CheckNow],
        "Check now is not held to the period"
    );
    assert_eq!(world.net.radio(), Radio::Off);
    assert_clean(&world);
}

#[test]
fn a_recording_that_comes_while_the_look_runs_waits_for_it() {
    let mut world = rig(false);
    world.look_time = ms(30_000);
    world.run_for(ms(2_000));
    world.request(WebEvent::UpdateCheck {
        ticket: Ticket::new(9),
    });
    world.run_for(ms(6_000));
    assert_eq!(looks(&world), [Moment::CheckNow], "the look is out");
    assert_eq!(world.tls.now(), 1);
    common::record(&mut world, 3);
    world.run_for(ms(10_000));
    assert!(
        uploads(&world).is_empty(),
        "no upload beside the look's client"
    );
    world.run_for(ms(120_000));
    assert_eq!(uploads(&world).len(), 1, "the session ran after the look");
    assert_eq!(
        looks(&world).len(),
        1,
        "and no second look: Check now's was this boot's"
    );
    assert_eq!(world.net.radio(), Radio::Off);
    assert_clean(&world);
}

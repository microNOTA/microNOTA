// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The recordings' audio to the outlet, end to end in virtual time: the real `App`, the sim's store on
//! `nota_storage::outbox`, the fake n8n. The limit `P_OUT_AUDIO_MAX` is tested where a 30-minute
//! recording costs nothing (`app/tests/outlet.rs`). The bytes of a request are the card file's size; the
//! pieces and the multipart framing are tested in `nota_core::outlet::audio` and, against the LAN fake,
//! by `tools/fakeservice/selftest.sh`.

mod common;

use common::org::{unstarted_org_device, MONDAY};
use common::outlet::{deliveries, form, kinds, outlet_device_with, started};
use common::{id, record, starts};
use nota_core::outlet::settings::OutletForm;
use nota_core::outlet::wire::EventKind;
use nota_core::params::{P_OUT_TRIES, P_TX_RETRY_WAIT};
use nota_core::settings::SettingsChange;
use nota_core::web::{Ticket, WebEvent};
use nota_sim::{card_with, ms, Http, OutletSaid, Radio, Slot, World};

fn audio_form() -> OutletForm {
    OutletForm {
        audio: true,
        ..form()
    }
}

fn device(outlet: &OutletForm) -> World {
    started(outlet_device_with(card_with(&[]), false, false, outlet))
}

fn wav_len(world: &World, n: u32) -> u64 {
    let path = format!("{}/R{n:07}.WAV", nota_core::card_root!());
    world.card().contents(&path).expect("the recording").len() as u64
}

/// How many entries of audio the outbox file holds.
fn entries_on_card(world: &World) -> usize {
    let bytes = world
        .card()
        .contents(nota_storage::outbox::OUTBOX_PATH)
        .unwrap_or_default();
    String::from_utf8_lossy(&bytes)
        .lines()
        .filter(|line| line.contains(r#""kind":"audio""#))
        .count()
}

fn assert_clean(world: &World) {
    assert_eq!(world.tls.beside_outlet(), 0);
    assert_eq!(world.tls.now(), 0);
    assert_eq!(world.net.radio(), Radio::Off);
}

fn save(world: &mut World, n: u32, form: &OutletForm) {
    world.request(WebEvent::Settings {
        ticket: Ticket::new(n),
        change: SettingsChange::Outlet(form.clone()),
    });
    world.run_for(ms(100));
}

#[test]
fn the_audio_follows_the_events_once_whole_and_names_its_event() {
    let mut world = device(&audio_form());
    record(&mut world, 5);
    assert_eq!(world.app.outlet_waiting(), 2, "memo.recorded and its audio");
    world.run_for(ms(60_000));

    let seen = world.outlet.audio();
    assert_eq!(seen.len(), 1, "once");
    assert_eq!(seen[0].memo, id(1));
    assert_eq!(seen[0].bytes, wav_len(&world, 1), "the card's file, whole");
    assert_eq!(seen[0].length_s, 5);
    let events = world.outlet.event_ids();
    assert_eq!(events.len(), 1);
    assert_eq!(
        seen[0].event, events[0],
        "the id of its memo.recorded event"
    );

    let slots: Vec<Slot> = world.outlet.requests().iter().map(|r| r.slot).collect();
    assert_eq!(
        slots,
        [Slot::Delivery, Slot::Audio(id(1))],
        "the audio comes after the event deliveries"
    );
    assert_eq!(kinds(&world), [(EventKind::MemoRecorded, None)]);
    assert_eq!(world.app.outlet_waiting(), 0);
    assert_eq!(entries_on_card(&world), 0, "the entry left the outbox");
    assert_eq!(starts(&world), 1);
    assert_clean(&world);
}

#[test]
fn several_recordings_go_one_request_each_in_recording_order() {
    let mut world = device(&audio_form());
    world
        .outlet
        .script(Slot::Delivery, [OutletSaid::Status(503)]);
    record(&mut world, 3);
    record(&mut world, 4);
    world.run_for(ms(120_000));
    let seen = world.outlet.audio();
    assert_eq!(
        seen.iter().map(|a| (a.memo, a.bytes)).collect::<Vec<_>>(),
        [(id(1), wav_len(&world, 1)), (id(2), wav_len(&world, 2))]
    );
    let events = world.outlet.event_ids();
    assert_eq!(seen[0].event, events[0]);
    assert_eq!(seen[1].event, events[1]);
    assert_eq!(world.app.outlet_waiting(), 0);
    assert_clean(&world);
}

#[test]
fn without_send_audio_nothing_is_queued_or_sent() {
    let mut world = device(&form());
    record(&mut world, 5);
    assert_eq!(world.app.outlet_waiting(), 1, "memo.recorded alone");
    world.run_for(ms(60_000));
    assert!(world.outlet.audio().is_empty());
    assert_eq!(deliveries(&world).len(), 1);
    assert_eq!(entries_on_card(&world), 0);
    assert_clean(&world);
}

#[test]
fn without_memo_recorded_the_audio_still_goes_with_no_event_id() {
    let mut form = audio_form();
    form.switches = form.switches.with(EventKind::MemoRecorded, false);
    let mut world = device(&form);
    record(&mut world, 5);
    assert_eq!(world.app.outlet_waiting(), 1, "the audio entry alone");
    world.run_for(ms(60_000));
    let seen = world.outlet.audio();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].event, "");
    assert_clean(&world);
}

// --- failures and tries ----------------------------------------------

#[test]
fn a_failed_audio_request_is_sent_again_whole_in_the_session() {
    let mut world = device(&audio_form());
    world.outlet.script(
        Slot::Audio(id(1)),
        [OutletSaid::Status(500), OutletSaid::Dropped],
    );
    record(&mut world, 5);
    world.run_for(ms(300_000));
    let requests = world.outlet.requests_of(Slot::Audio(id(1)));
    assert_eq!(requests.len(), 3, "two failures, then the third try");
    let size = wav_len(&world, 1);
    assert!(
        requests.iter().all(|r| r.bytes == size),
        "no resume: the whole file every time"
    );
    assert_eq!(world.app.outlet_waiting(), 0);
    assert_eq!(starts(&world), 1, "one session");
    assert_clean(&world);
}

#[test]
fn audio_failures_count_against_the_tries_and_the_entry_waits_for_the_next_session() {
    let mut world = device(&audio_form());
    let failures = vec![OutletSaid::Status(500); P_OUT_TRIES as usize];
    world.outlet.script(Slot::Audio(id(1)), failures);
    record(&mut world, 5);
    world.run_for(ms(300_000));
    assert_eq!(
        world.outlet.requests_of(Slot::Audio(id(1))).len(),
        P_OUT_TRIES as usize,
        "P_OUT_TRIES requests, no more in the session"
    );
    assert_eq!(world.app.outlet_waiting(), 1, "the entry waits");
    assert_eq!(entries_on_card(&world), 1);
    assert_clean(&world);

    // the next session sends it, whole (the script has nothing left: success)
    record(&mut world, 3);
    world.run_for(ms(300_000));
    let audio = world.outlet.requests_of(Slot::Audio(id(1)));
    assert_eq!(audio.len(), P_OUT_TRIES as usize + 1);
    assert!(audio.last().unwrap().received);
    assert_eq!(
        world.outlet.requests_of(Slot::Audio(id(2))).len(),
        1,
        "memo 2's audio too"
    );
    assert_eq!(world.app.outlet_waiting(), 0);
    assert_clean(&world);
}

#[test]
fn a_problem_answer_to_audio_stops_the_outlet_and_keeps_the_entry() {
    let mut world = device(&audio_form());
    world
        .outlet
        .script(Slot::Audio(id(1)), [OutletSaid::Status(413)]);
    record(&mut world, 5);
    world.run_for(ms(120_000));
    assert_eq!(
        world.outlet.requests_of(Slot::Audio(id(1))).len(),
        1,
        "not tried again"
    );
    assert_eq!(world.app.outlet_waiting(), 1);
    assert_clean(&world);
}

#[test]
fn the_answers_body_is_not_read_beyond_its_class() {
    let mut world = device(&audio_form());
    let garbage = Http::new(200, b"{\"format\":1,\"commands\":\"not a batch\"}\x00\xff");
    world
        .outlet
        .script(Slot::Audio(id(1)), [OutletSaid::Http(garbage)]);
    record(&mut world, 5);
    world.run_for(ms(120_000));
    assert_eq!(world.outlet.requests_of(Slot::Audio(id(1))).len(), 1);
    assert_eq!(
        world.app.outlet_waiting(),
        0,
        "a 2xx is delivered whatever it says"
    );
    assert_clean(&world);
}

// --- the switch -----------------------------------------------------

#[test]
fn turning_send_audio_off_drops_what_waits_of_it() {
    // no token: the outlet cannot send, so the entries wait
    let world = unstarted_org_device(card_with(&[]), MONDAY, false, true);
    world
        .settings
        .clone()
        .with_transcribe(false)
        .with_outlet(&audio_form());
    let mut world = started(world);
    record(&mut world, 5);
    record(&mut world, 3);
    world.run_for(ms(60_000));
    assert_eq!(starts(&world), 0, "no token, no session");
    assert_eq!(entries_on_card(&world), 2);
    save(&mut world, 1, &form());
    assert_eq!(entries_on_card(&world), 0, "every waiting entry is dropped");
    assert_eq!(
        world.app.outlet_waiting(),
        2,
        "the two memo.recorded lines stay"
    );
}

#[test]
fn the_switch_is_looked_at_again_before_a_try_that_follows_a_failure() {
    let mut world = device(&audio_form());
    world
        .outlet
        .script(Slot::Audio(id(1)), [OutletSaid::Status(500)]);
    record(&mut world, 5);
    // the delivery and the first audio try happen; the retry waits P_TX_RETRY_WAIT
    for _ in 0..200 {
        if !world.outlet.requests_of(Slot::Audio(id(1))).is_empty() {
            break;
        }
        world.run_for(ms(250));
    }
    assert_eq!(world.outlet.requests_of(Slot::Audio(id(1))).len(), 1);
    save(&mut world, 1, &form());
    world.run_for(ms(P_TX_RETRY_WAIT.get() + 60_000));
    assert_eq!(
        world.outlet.requests_of(Slot::Audio(id(1))).len(),
        1,
        "no retry after the switch is off"
    );
    assert_eq!(world.app.outlet_waiting(), 0);
    assert_eq!(entries_on_card(&world), 0);
    assert_clean(&world);
}

#[test]
fn recordings_made_after_the_switch_is_off_bring_no_audio() {
    let mut world = device(&audio_form());
    record(&mut world, 3);
    world.run_for(ms(60_000));
    assert_eq!(world.outlet.audio().len(), 1);
    save(&mut world, 1, &form());
    record(&mut world, 3);
    world.run_for(ms(60_000));
    assert_eq!(
        world.outlet.audio().len(),
        1,
        "the next memo's audio is not sent"
    );
    assert_clean(&world);
}

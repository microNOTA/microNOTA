// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used)] // helpers of a test file, outside `#[test]` functions

//! Transcription over the home network in virtual time: the real `App`, `Library`, store writes and
//! `Sync` against the `FakeService`, with the radio of `SimNet`.

mod common;

use common::{
    boot, chord_short, glyph, id, long, net_commands, queue_on, record, recording_bytes,
    start_recording, starts, state_of, stop_recording, transcript_of, tx_world, uploads, KEY,
};
use nota_core::app::{Effect, Screen};
use nota_core::settings::{validate_key, SettingsChange};
use nota_core::transcribe::session::{GlyphState, TxCmd};
use nota_core::transcribe::state::MemoState;
use nota_core::web::{NetCmd, Ticket, WebEvent, WebReply};
use nota_core::{Button, Millis, UnixSecs};
use nota_sim::{card_with, home, ms, Radio, World};
use nota_storage::{MemVfs, Persistence};

fn three() -> MemVfs {
    card_with(&[
        (1, recording_bytes(5)),
        (2, recording_bytes(5)),
        (3, recording_bytes(5)),
    ])
}

#[test]
fn a_recording_is_transcribed_over_the_home_network_and_the_radio_goes_off() {
    let mut world = tx_world(
        card_with(&[(1, recording_bytes(5)), (2, recording_bytes(5))]),
        true,
    );
    world.run_for(ms(1_000));
    assert_eq!(glyph(&world), GlyphState::Absent, "nothing queued");
    record(&mut world, 20);
    assert_eq!(glyph(&world), GlyphState::Working, "a session runs");
    assert_eq!(world.app.tx().counts().pending(), 1);
    world.run_for(ms(8_000));
    assert_eq!(world.net.radio(), Radio::Station, "joined, sending");
    world.run_for(ms(40_000));

    assert_eq!(
        transcript_of(&world, 3).as_deref(),
        Some("Transcript of memo 3."),
        "next to the recording"
    );
    assert!(world
        .card()
        .contents(nota_core::card_path!("R0000003.WAV"))
        .is_some());
    assert_eq!(state_of(&world, 3), MemoState::Done);
    assert_eq!(glyph(&world), GlyphState::Absent);
    assert_eq!(world.net.radio(), Radio::Off, "the radio is off afterwards");
    assert_eq!(starts(&world), 1);
    assert_eq!(world.service.requests().len(), 1);
    let begin = world
        .asked()
        .iter()
        .position(|e| *e == Effect::Tx(TxCmd::Begin))
        .expect("the thread started");
    let join = world
        .asked()
        .iter()
        .position(|e| matches!(e, Effect::Net(NetCmd::StartSync { .. })))
        .expect("the join");
    assert!(join < begin, "the join comes first");
    assert!(
        world.asked().contains(&Effect::Net(NetCmd::SyncClock)),
        "the clock is synced once in the session"
    );
}

#[test]
fn the_device_is_usable_at_once_after_a_recording_and_the_transcript_arrives() {
    let mut world = tx_world(card_with(&[(1, recording_bytes(5))]), true);
    world.run_for(ms(1_000));
    start_recording(&mut world);
    world.run_for(ms(180_000));
    stop_recording(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Menu, "the buttons work");
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Memos);
    assert_eq!(glyph(&world), GlyphState::Working);
    world.run_for(ms(60_000));
    assert_eq!(
        transcript_of(&world, 2).as_deref(),
        Some("Transcript of memo 2.")
    );
    assert_eq!(glyph(&world), GlyphState::Absent);
}

#[test]
fn offline_memos_wait_without_a_toast_and_go_newest_first_when_home() {
    let mut world = tx_world(card_with(&[(1, recording_bytes(5))]), false);
    world.run_for(ms(1_000));
    for _ in 0..3 {
        record(&mut world, 3);
        world.run_for(ms(2_000));
    }
    assert_eq!(world.app.tx().counts().queued, 3, "each is queued");
    assert_eq!(glyph(&world), GlyphState::Waiting);
    assert_eq!(starts(&world), 1, "one attempt, then the cooldown");
    assert!(world.tx_cooldown.is_some());
    assert!(
        world
            .frames
            .items()
            .iter()
            .all(|f| !matches!(f, nota_core::view::ViewModel::Toast { .. })),
        "no toast"
    );

    world.run_for(ms(120_000));
    let mut inside = world.wake(nota_storage::Persistence::Written);
    inside.start();
    inside.run_for(ms(10_000));
    assert!(
        net_commands(&inside).is_empty(),
        "inside the cooldown a wake leaves the radio alone"
    );

    let mut home_again = world.wake(nota_storage::Persistence::Written);
    home_again.net.in_range = vec![home()];
    home_again.utc_at_boot = home_again
        .utc_at_boot
        .map(|t| UnixSecs::new(t.get() + 2 * 3_600));
    home_again.start();
    home_again.run_for(ms(120_000));
    let order: Vec<u32> = uploads(&home_again).into_iter().map(|(n, _)| n).collect();
    assert_eq!(order, [4, 3, 2], "newest first");
    for n in 2..=4 {
        assert_eq!(state_of(&home_again, n), MemoState::Done, "memo {n}");
    }
    assert_eq!(home_again.net.radio(), Radio::Off);
}

#[test]
fn the_device_stays_awake_for_the_queue_then_shows_standby_and_sleeps() {
    let mut card = card_with(&[
        (1, recording_bytes(5)),
        (2, recording_bytes(5)),
        (3, recording_bytes(5)),
        (4, recording_bytes(5)),
        (5, recording_bytes(5)),
    ]);
    queue_on(&mut card, &[1, 2, 3, 4, 5]);
    let mut world = World::new(boot(true, false), Some(card));
    world.net.in_range = vec![home()];
    world
        .settings
        .clone()
        .with_transcribe(true)
        .with_api_key(KEY)
        .with_organise(false);
    world.service.service_time = ms(6_000);
    world.start();
    world.run_for(ms(nota_core::params::P_SLEEP_LIST.get() + 5_000));
    assert!(world.sleeps.is_empty(), "awake past the idle time");
    assert_eq!(world.app.screen(), Screen::Home);
    world.run_for(ms(120_000));
    assert_eq!(uploads(&world).len(), 5);
    for n in 1..=5 {
        assert_eq!(state_of(&world, n), MemoState::Done);
    }
    assert_eq!(world.sleeps.len(), 1, "then the usual sleep");
    let (at, _) = world.sleeps[0];
    assert!(at.get() > nota_core::params::P_SLEEP_LIST.get() + 20_000);
    assert_eq!(world.net.radio(), Radio::Off);
}

#[test]
fn the_awake_limit_ends_a_queue_that_does_not_end() {
    let mut card = card_with(&[(1, recording_bytes(5)), (2, recording_bytes(5))]);
    queue_on(&mut card, &[1, 2]);
    let mut world = World::new(boot(true, false), Some(card));
    world.net.in_range = vec![home()];
    world
        .settings
        .clone()
        .with_transcribe(true)
        .with_api_key(KEY)
        .with_organise(false);
    world.service.service_time = Millis::from_secs(20 * 60);
    world.start();
    world.run_for(ms(nota_core::params::P_SLEEP_LIST.get() + 60_000));
    assert!(world.sleeps.is_empty());
    world.run_for(nota_core::params::P_TX_AWAKE_MAX);
    world.run_for(ms(nota_core::params::P_SLEEP_LIST.get() + 10_000));
    assert_eq!(
        world.sleeps.len(),
        1,
        "at most P_TX_AWAKE_MAX past the idle time"
    );
    assert!(world.asked().contains(&Effect::Tx(TxCmd::Cancel(id(2)))));
    assert_eq!(world.net.radio(), Radio::Off);
    assert_eq!(
        state_of(&world, 2),
        MemoState::Queued,
        "waits for the next trigger"
    );
}

fn web_world(service_time: Millis) -> World {
    let mut card = card_with(&[(1, recording_bytes(5)), (2, recording_bytes(5))]);
    queue_on(&mut card, &[1, 2]);
    let mut world = World::new(boot(true, false), Some(card));
    world.net.in_range = vec![home()];
    world
        .settings
        .clone()
        .with_transcribe(true)
        .with_api_key(KEY)
        .with_organise(false);
    // a join that failed a minute ago keeps the wake trigger quiet
    world.tx_cooldown = Some(UnixSecs::new(1_760_000_000 + 900));
    world.service.service_time = service_time;
    world.start();
    world.run_for(ms(1_000));
    world
}

#[test]
fn web_mode_works_the_queue_off_while_the_page_is_open() {
    let mut world = web_world(ms(2_000));
    assert!(
        net_commands(&world).is_empty(),
        "the cooldown held the wake trigger back"
    );
    chord_short(&mut world);
    world.run_for(ms(60_000));
    assert_eq!(
        uploads(&world).iter().map(|(n, _)| *n).collect::<Vec<_>>(),
        [2, 1]
    );
    assert_eq!(state_of(&world, 1), MemoState::Done);
    assert_eq!(state_of(&world, 2), MemoState::Done);
    assert_eq!(starts(&world), 0, "over web mode's own connection");
    assert_eq!(
        world.net.radio(),
        Radio::Station,
        "web mode keeps the radio"
    );
    assert_eq!(
        transcript_of(&world, 2).as_deref(),
        Some("Transcript of memo 2."),
        "the page shows it at its next load"
    );
}

#[test]
fn ending_web_mode_during_a_session_lets_the_session_finish() {
    let mut world = web_world(ms(30_000));
    chord_short(&mut world);
    world.run_for(ms(12_000));
    assert_eq!(world.service.in_flight(), Some(id(2)), "a request is out");
    common::stop_web(&mut world);
    assert_eq!(world.app.web().state(), nota_core::web::WebState::Off);
    assert!(
        net_commands(&world).contains(&NetCmd::CloseWeb),
        "the station stays"
    );
    assert!(!net_commands(&world).contains(&NetCmd::Stop));
    assert_eq!(world.net.radio(), Radio::Station);
    world.run_for(ms(120_000));
    assert_eq!(state_of(&world, 2), MemoState::Done);
    assert_eq!(state_of(&world, 1), MemoState::Done);
    assert_eq!(world.net.radio(), Radio::Off, "the session ended the radio");
}

#[test]
fn a_key_saved_on_the_page_is_set_and_appears_nowhere() {
    let mut world = World::new(boot(true, true), Some(three()));
    world.net.in_range = vec![home()];
    world.start();
    world.run_for(ms(1_000));
    assert!(!world.app.tx_config().key_set);
    common::combo(&mut world);
    let change = SettingsChange::SetApiKey(validate_key(KEY).expect("valid"));
    world.request(WebEvent::Settings {
        ticket: Ticket::new(1),
        change,
    });
    world.request(WebEvent::Settings {
        ticket: Ticket::new(2),
        change: SettingsChange::Transcribe(true),
    });
    world.run_for(ms(1_000));
    assert_eq!(world.reply_to(Ticket::new(1)), Some(WebReply::Saved));
    assert_eq!(world.reply_to(Ticket::new(2)), Some(WebReply::Saved));
    let cfg = world.app.tx_config();
    assert!(cfg.transcribe && cfg.key_set);
    let mut settings = world.settings.clone();
    use nota_core::Settings;
    assert_eq!(
        settings.key_state(),
        Ok(nota_core::settings::KeyState::Set),
        "the row says SET"
    );
    assert_eq!(world.settings.stored_api_key().as_deref(), Some(KEY));

    let mut everything = format!(
        "{:?} {:?} {:?} {}",
        world.asked(),
        world.events.items(),
        world.frames.items(),
        world.settings.snapshot()
    );
    let card = world.card();
    let mut vfs = card.clone();
    for dir in [
        "",
        nota_core::card_root!(),
        nota_core::card_path!("TX"),
        nota_core::card_path!("LOG"),
    ] {
        use nota_storage::Vfs;
        for name in vfs.list_names(dir).unwrap_or_default() {
            let path = if dir.is_empty() {
                name
            } else {
                format!("{dir}/{name}")
            };
            if let Some(bytes) = card.contents(&path) {
                everything.push_str(&String::from_utf8_lossy(&bytes[..bytes.len().min(2_000)]));
            }
        }
    }
    for piece in [KEY, "Zq3x9", "ONLINEKEY"] {
        assert!(!everything.contains(piece), "{piece} shows");
    }
}

#[test]
fn a_long_memo_is_sent_in_parts_and_joined_in_order() {
    // Twelve parts of `K_TX_FORMAT` (4 min of µ-law, 3.84 MB each); before, three of 20 minutes.
    let secs = 45 * 60;
    let mut card = card_with(&[(1, recording_bytes(secs))]);
    queue_on(&mut card, &[1]);
    let mut world = World::new(boot(true, false), Some(card));
    world.net.in_range = vec![home()];
    world
        .settings
        .clone()
        .with_transcribe(true)
        .with_api_key(KEY)
        .with_organise(false);
    world.start();
    world.run_for(ms(10 * 60_000));
    assert_eq!(
        uploads(&world),
        (0..12).map(|part| (1, part)).collect::<Vec<_>>(),
        "twelve requests in order"
    );
    let seen = world.service.requests();
    assert_eq!(seen.len(), 12);
    assert!(seen.iter().all(|s| s.parts == 12));
    assert!(
        seen.iter()
            .all(|s| s.bytes <= 2 * 120 * 32_000 + 2 * 15 * 32_000),
        "no part over 4 min 30 s of the recording (4.3 MB of µ-law)"
    );
    assert_eq!(
        seen.iter().map(|s| s.bytes).sum::<u64>(),
        recording_bytes(secs),
        "the parts cover the audio exactly once"
    );
    let joined: Vec<String> = (1..=12)
        .map(|part| format!("Transcript of memo 1. [{part}/12]"))
        .collect();
    assert_eq!(
        transcript_of(&world, 1).as_deref(),
        Some(joined.join("\n\n").as_str()),
        "one transcript, the parts joined by a blank line"
    );
    assert_eq!(state_of(&world, 1), MemoState::Done);
    assert_eq!(world.net.radio(), Radio::Off);
}

// --- the parts of a long memo get through -----------------------

fn long_memo_world(secs: u64) -> World {
    let mut card = card_with(&[(1, recording_bytes(secs))]);
    queue_on(&mut card, &[1]);
    let mut world = World::new(boot(true, false), Some(card));
    world.net.in_range = vec![home()];
    world
        .settings
        .clone()
        .with_transcribe(true)
        .with_api_key(KEY)
        .with_organise(false);
    world
}

/// A 503 in the third part of a long memo: the session does not wait for the retry, so the memo is
/// queued again and the next session sends all its parts (the two finished parts are paid for
/// twice, an open point).
#[test]
fn a_failed_part_of_a_long_memo_ends_the_session_and_the_next_one_sends_the_memo_again() {
    use nota_sim::Reply;
    let mut world = long_memo_world(45 * 60);
    world.service.script(
        id(1),
        [
            Reply::Text("Transcript of memo 1.".into()),
            Reply::Text("Transcript of memo 1.".into()),
            Reply::Transient {
                status: 503,
                retry_after: None,
            },
        ],
    );
    world.start();
    world.run_for(ms(20 * 60_000));
    assert_eq!(
        uploads(&world),
        [(1, 0), (1, 1), (1, 2)],
        "no retry waited for"
    );
    assert_eq!(state_of(&world, 1), MemoState::Queued);
    assert_eq!(world.net.radio(), Radio::Off);
    assert_eq!(starts(&world), 1, "one session");

    let mut next = world.wake(Persistence::Written);
    next.net.in_range = vec![home()];
    next.start();
    next.run_for(ms(20 * 60_000));
    assert_eq!(
        uploads(&next),
        (0..12).map(|part| (1, part)).collect::<Vec<_>>(),
        "the next session sends every part"
    );
    assert_eq!(state_of(&next, 1), MemoState::Done);
    let text = transcript_of(&next, 1).expect("a transcript");
    assert_eq!(text.matches("\n\n").count(), 11, "twelve parts joined");
}

/// What a 60-minute memo costs: 15 requests of 4 minutes, in radio time and in sessions, at the
/// link speeds of the field days (the best request, 150 KiB/s on the wire; a slower hour, 90 KiB/s; the sim's rate counts captured bytes, twice the µ-law wire's), against
/// `P_TX_AWAKE_MAX` (15 minutes) and `K_TX_MEMO_SESSION` (10 minutes of failed work).
#[test]
fn a_sixty_minute_memo_is_one_session_of_fifteen_requests_within_the_awake_limit() {
    use nota_core::params::P_TX_AWAKE_MAX;
    for (rate, service, longest_secs) in
        [(300 * 1024, 4_000, 10 * 60), (180 * 1024, 6_000, 14 * 60)]
    {
        let mut world = long_memo_world(60 * 60);
        world.service.upload_rate = rate;
        world.service.service_time = ms(service);
        world.start();
        let mut radio_secs = 0;
        while world.now() < P_TX_AWAKE_MAX && (radio_secs == 0 || world.net.radio() != Radio::Off) {
            world.run_for(ms(1_000));
            radio_secs += u64::from(world.net.radio() != Radio::Off);
        }
        assert_eq!(
            uploads(&world).len(),
            15,
            "{rate} B/s captured: fifteen requests"
        );
        assert_eq!(state_of(&world, 1), MemoState::Done, "{rate} B/s captured");
        assert_eq!(starts(&world), 1, "{rate} B/s captured: one session");
        assert!(
            radio_secs < longest_secs,
            "{rate} B/s captured: {radio_secs} s of radio"
        );
        println!("60 min at {rate} B/s: {radio_secs} s of radio, 15 requests, 1 session");
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used)] // helpers of a test file, outside `#[test]` functions

//! Recording end to end in virtual time: the real `App`, `Library`, `CaptureFile`, `CaptureSession`
//! and `CaptureWriter` on an in-memory card, the microphone a counter signal.

mod common;

use common::{
    assert_gapless_counter, chord_long, chord_short, last_frame, last_toast, long, open_new_memo,
    samples_of, short, toast_frames,
};
use nota_core::app::{AudioEvent, BootInfo, Effect, Event, Screen, SleepReason, StoreCmd};
use nota_core::params::{
    max_rec_samples, min_keep_samples, P_CHECKPOINT, P_FREE_START, P_FREE_STOP, P_MAX_REC,
    P_REC_TICK, P_TOAST,
};
use nota_core::recording::CaptureEnd;
use nota_core::tz::UTC;
use nota_core::view::{RecordingView, ToastKind, ViewModel};
use nota_core::{Button, ClockState, ToneKind, UnixSecs, VolumeLevel};
use nota_sim::{card_with, home_network, ms, World};
use nota_storage::{MemVfs, Persistence, Vfs};

const SECOND: u64 = 32_000;
const START_UTC: i64 = 1_760_000_000;

fn boot() -> BootInfo {
    BootInfo {
        clock: ClockState::Set,
        sync_allowed: false,
        networks: home_network(),
        wake: nota_core::app::Wake::PowerOn,
        tz: UTC,
        volume: VolumeLevel::DEFAULT,
        // the tutorial of the first boot has its own scenario (app_map)
        ui_settings: nota_core::settings::UiSettings {
            tutorial_seen: true,
            ..nota_core::settings::UiSettings::DEFAULT
        },
        wake_press: Vec::new(),
        supported: true,
    }
}

fn card() -> MemVfs {
    card_with(&[(1, 5 * SECOND), (2, 12 * SECOND)])
}

/// A device on Home with `card`, ready for a long A.
fn ready(card: MemVfs) -> World {
    let mut world = World::new(boot(), Some(card));
    world.start();
    world.run_for(ms(1_000));
    assert_eq!(world.app.screen(), Screen::Home);
    world
}

/// Home -> Menu (B long) -> Memos (B long).
fn to_memos(world: &mut World) {
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::Menu);
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::Memos);
}

/// Holds A until the recording screen is up and samples are being kept.
fn start_recording(world: &mut World) {
    world.press(Button::A, ms(700));
    world.run_for(ms(1_300));
    assert_eq!(world.app.screen(), Screen::Recording, "capture started");
}

/// A long A stops and keeps the capture.
fn stop_recording(world: &mut World) {
    world.press(Button::A, ms(700));
    world.run_for(ms(1_000));
}

fn recording_frames(world: &World) -> Vec<RecordingView> {
    world
        .frames
        .items()
        .into_iter()
        .filter_map(|f| match f {
            ViewModel::Recording(v) => Some(v),
            _ => None,
        })
        .collect()
}

fn assert_saved_tone_once(world: &World) {
    let tones: Vec<_> = world.tones.iter().map(|t| t.1).collect();
    assert_eq!(tones, [ToneKind::Saved], "one saved tone for the kept file");
}

/// The cursor row of the Memos screen on the last frame: its number and length in seconds.
fn selected_row(world: &World) -> Option<(u32, Option<u64>)> {
    match last_frame(world) {
        ViewModel::Memos(v) => v.cursor.map(|r| {
            (
                v.rows[r].id.number(),
                v.rows[r].meta.map(|m| m.length_secs()),
            )
        }),
        _ => None,
    }
}

#[test]
fn twenty_seconds_become_a_selected_recording_of_about_0_20_and_a_correct_wav() {
    let mut world = ready(card());
    start_recording(&mut world);
    world.run_for(ms(20_000));
    stop_recording(&mut world);

    // the user's stop returns to Home, where it was started, with the new memo selected (no
    // Processing screen); the memo list opens its detail
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(world.selected(), Some(3), "the new recording is selected");
    assert_eq!(last_toast(&world), None);
    assert_saved_tone_once(&world);
    open_new_memo(&mut world);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    match last_frame(&world) {
        ViewModel::MemoDetail(v) => {
            assert_eq!(v.subject.id.number(), 3);
            assert_eq!(v.length_secs, 20, "about 0:20");
            assert!(v.subject.recorded_at.is_some());
        }
        other => panic!("expected the memo detail, got {other:?}"),
    }
    chord_long(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);

    // the recording screen: shown at 0, then at each tick
    let elapsed: Vec<u64> = recording_frames(&world)
        .iter()
        .map(|v| v.elapsed_secs)
        .collect();
    let tick_secs = (P_REC_TICK.get() / 1000) as usize;
    let last = *elapsed.last().expect("recording frames");
    assert!((20..=21).contains(&last), "{elapsed:?}");
    assert_eq!(elapsed, (0..=last).step_by(tick_secs).collect::<Vec<u64>>());

    // the memo list shows it: selected, about 0:20
    to_memos(&mut world);
    assert_eq!(
        selected_row(&world),
        Some((3, Some(20))),
        "about 0:20 in the list"
    );

    // the file: a canonical WAV with all the audio and the start time as its date
    let samples = samples_of(world.card(), 3);
    let secs = samples.len() as f64 / 16_000.0;
    assert!((20.0..21.0).contains(&secs), "{secs} s");
    let mut vfs = world.card().clone();
    let modified = vfs
        .stat(nota_core::card_path!("R0000003.WAV"))
        .unwrap()
        .modified
        .unwrap();
    let list_date = match last_frame(&world) {
        ViewModel::Memos(v) => v.rows[v.cursor.unwrap()].meta.unwrap().recorded_at(),
        _ => None,
    };
    assert_eq!(list_date, Some(modified));
    assert!((START_UTC..START_UTC + 5).contains(&modified.get()));

    // the older recordings are untouched, the saved tone played once
    assert_eq!(samples_of(world.card(), 1).len(), 5 * 16_000);
    assert_eq!(world.tones.len(), 1);
    assert_eq!(world.tones[0].1, ToneKind::Saved);
    assert_eq!(world.last_capture.map(|r| r.end), Some(CaptureEnd::User));
}

#[test]
fn the_recording_is_a_gapless_counter_without_the_tone_even_through_a_card_stall() {
    let mut world = ready(card());
    world.stall_card(ms(6_000), ms(8_000));
    start_recording(&mut world);
    world.run_for(ms(20_000));
    stop_recording(&mut world);
    let report = world.last_capture.expect("a capture ended");
    assert_eq!(report.overruns, 0, "a 2 s stall fits the pool");
    assert!(
        report.low_water <= 2,
        "the stall was really absorbed: {}",
        report.low_water
    );
    assert!(report.checkpoints >= 4);
    assert_eq!(
        report.warm_samples, 6_400,
        "the start tone and the settling are discarded"
    );
    let samples = samples_of(world.card(), 3);
    assert!(samples.len() > 20 * 16_000);
    assert_gapless_counter(&samples, report.warm_samples);
}

#[test]
fn a_stall_longer_than_the_pool_ends_the_capture_and_the_recording_is_kept() {
    let mut world = ready(card());
    world.stall_card(ms(6_000), ms(60_000));
    start_recording(&mut world);
    world.run_for(ms(20_000));
    let report = world.last_capture.expect("the capture ended by itself");
    assert_eq!(report.end, CaptureEnd::Overrun);
    assert!(report.overruns >= 1);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(world.selected(), Some(3));
    assert_saved_tone_once(&world);
    let samples = samples_of(world.card(), 3);
    assert!(
        samples.len() > 3 * 16_000,
        "the audio before the overrun is kept"
    );
    assert_gapless_counter(&samples, report.warm_samples);
}

#[test]
fn a_card_that_dies_during_a_capture_keeps_what_there_is_and_plays_the_saved_tone() {
    let mut world = ready(card());
    start_recording(&mut world);
    world.run_for(ms(8_000));
    world.card().cut_power();
    world.run_for(ms(10_000));
    let report = world.last_capture.expect("the capture ended by itself");
    assert_eq!(report.end, CaptureEnd::IoError);
    assert_saved_tone_once(&world);
}

#[test]
fn a_capture_under_one_second_leaves_no_file_and_says_too_short() {
    let mut world = ready(card());
    world.press(Button::A, ms(700));
    world.run_for(ms(700));
    // stop as soon as the samples are being kept
    for _ in 0..200 {
        if world.app.screen() == Screen::Recording {
            break;
        }
        world.run_for(ms(20));
    }
    assert_eq!(world.app.screen(), Screen::Recording);
    stop_recording(&mut world);
    assert_eq!(toast_frames(&world), [ToastKind::TooShort]);
    assert_eq!(last_toast(&world), Some(ToastKind::TooShort));
    assert!(
        world
            .card()
            .contents(nota_core::card_path!("R0000003.WAV"))
            .is_none(),
        "no file is left"
    );
    assert!(world.tones.is_empty(), "no saved tone for nothing");
    world.run_for(ms(P_TOAST.get()));
    assert_eq!(last_toast(&world), None);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(world.selected(), Some(2), "the list is as it was");
}

/// The samples of the one capture that ended: what the card was told it kept.
fn finished_capture(world: &World) -> (u64, bool) {
    let finished: Vec<_> = world
        .events
        .items()
        .into_iter()
        .filter_map(|e| match e {
            Event::Audio(AudioEvent::CaptureFinished { samples, kept, .. }) => {
                Some((samples, kept))
            }
            _ => None,
        })
        .collect();
    assert_eq!(finished.len(), 1, "one capture ended: {finished:?}");
    finished[0]
}

/// A capture of 1.7 s is discarded with "too short"; at 1 s (an earlier `P_MIN_KEEP`) it was kept.
#[test]
fn a_capture_of_one_point_seven_seconds_is_discarded_as_too_short() {
    let mut world = ready(card());
    world.press(Button::A, ms(700));
    world.run_for(ms(700));
    for _ in 0..200 {
        if world.app.screen() == Screen::Recording {
            break;
        }
        world.run_for(ms(20));
    }
    assert_eq!(world.app.screen(), Screen::Recording);
    world.run_for(ms(1_200));
    stop_recording(&mut world);
    let (samples, kept) = finished_capture(&world);
    assert!(
        (24_000..32_000).contains(&samples),
        "the capture is 1.5 to 2 s long: {samples} samples"
    );
    assert!(!kept, "{samples} samples are under P_MIN_KEEP");
    assert_eq!(last_toast(&world), Some(ToastKind::TooShort));
    assert!(world
        .card()
        .contents(nota_core::card_path!("R0000003.WAV"))
        .is_none());
    assert!(world.tones.is_empty(), "no saved tone for nothing");
}

/// The board kept a capture of 2.06 s in a run; under 3 s it is discarded.
#[test]
fn a_capture_of_two_seconds_is_discarded_as_too_short() {
    let mut world = ready(card());
    start_recording(&mut world);
    world.run_for(ms(1_900));
    stop_recording(&mut world);
    let (samples, kept) = finished_capture(&world);
    assert!(
        (32_000..48_000).contains(&samples),
        "the capture is 2 to 3 s long: {samples} samples"
    );
    assert!(!kept, "{samples} samples are under P_MIN_KEEP");
    assert_eq!(last_toast(&world), Some(ToastKind::TooShort));
    assert!(world
        .card()
        .contents(nota_core::card_path!("R0000003.WAV"))
        .is_none());
}

/// The other side of the rule: a capture of 3 s or more is kept.
#[test]
fn a_capture_of_three_seconds_or_more_is_kept() {
    let mut world = ready(card());
    start_recording(&mut world);
    world.run_for(ms(3_000));
    stop_recording(&mut world);
    let (samples, kept) = finished_capture(&world);
    assert!(samples >= min_keep_samples(), "{samples} samples");
    assert!(kept);
    assert!(world
        .card()
        .contents(nota_core::card_path!("R0000003.WAV"))
        .is_some());
}

#[test]
fn a_toast_after_a_capture_goes_with_a_short_a_or_a_b_and_does_nothing_else() {
    for button in [Button::A, Button::B] {
        let mut world = ready(card());
        world.press(Button::A, ms(700));
        world.run_for(ms(700));
        for _ in 0..200 {
            if world.app.screen() == Screen::Recording {
                break;
            }
            world.run_for(ms(20));
        }
        stop_recording(&mut world);
        assert_eq!(last_toast(&world), Some(ToastKind::TooShort));

        short(&mut world, button);
        assert_eq!(last_toast(&world), None, "{button:?}");
        assert_eq!(world.app.screen(), Screen::Home, "{button:?}");
    }
}

#[test]
fn just_enough_free_space_records_until_the_stop_threshold_and_less_refuses() {
    // exactly P_FREE_START: the capture starts and stops itself 1 MiB before the card is full
    let card = card();
    card.set_free(P_FREE_START.get());
    let mut world = ready(card);
    start_recording(&mut world);
    world.run_for(ms(110_000));
    let report = world.last_capture.expect("it stopped by itself");
    assert_eq!(report.end, CaptureEnd::LowSpace);
    let samples = samples_of(world.card(), 3);
    let written = samples.len() as u64 * 2;
    let limit = P_FREE_START.get() - P_FREE_STOP.get();
    assert!(
        (limit..limit + 7 * 16_384).contains(&written),
        "{written} B written, the stop threshold is at {limit} B"
    );
    assert_gapless_counter(&samples, report.warm_samples);
    assert_eq!(toast_frames(&world), [ToastKind::CardFull { kept: true }]);
    assert_saved_tone_once(&world);
    world.run_for(ms(P_TOAST.get() + 100));
    assert_eq!(last_toast(&world), None);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(world.selected(), Some(3));

    // one byte less: no capture, the matching toast, nothing created
    let empty = MemVfs::new();
    empty.set_free(P_FREE_START.get() - 1);
    let mut world = ready(empty);
    world.press(Button::A, ms(700));
    world.run_for(ms(1_000));
    assert_eq!(toast_frames(&world), [ToastKind::CardFull { kept: false }]);
    assert_eq!(world.app.screen(), Screen::Home);
    assert!(world.last_capture.is_none());
    assert!(
        world.card().clone().stat(nota_core::card_root!()).is_err(),
        "not even the folder was made"
    );
}

#[test]
fn a_capture_stops_itself_at_the_limit_and_keeps_exactly_p_max_rec_of_audio() {
    // 59:59 of recorded audio, the file kept, the saved tone, the toast, then idle
    let mut world = ready(card());
    start_recording(&mut world);
    world.run_for(ms(P_MAX_REC.get() - 1_000));
    assert_eq!(world.app.screen(), Screen::Recording, "still recording");
    assert!(world.last_capture.is_none());
    world.run_for(ms(3_000));
    let report = world.last_capture.expect("it stopped by itself");
    assert_eq!(report.end, CaptureEnd::MaxLength);
    assert_eq!(toast_frames(&world), [ToastKind::RecordingLimit]);
    let longest = recording_frames(&world)
        .iter()
        .map(|v| v.elapsed_secs)
        .max();
    assert_eq!(longest, Some(P_MAX_REC.get() / 1000), "59:59 at most");
    let samples = samples_of(world.card(), 3);
    assert_eq!(samples.len() as u64, max_rec_samples());
    assert_gapless_counter(&samples, report.warm_samples);
    assert_saved_tone_once(&world);
    assert_eq!(world.app.screen(), Screen::Home, "no new capture began");

    world.run_for(ms(P_TOAST.get() + 100));
    assert_eq!(last_toast(&world), None);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(world.selected(), Some(3));
    world.run_for(ms(10_000));
    assert!(
        recording_frames(&world).iter().all(|v| v.id.number() == 3),
        "no second recording"
    );
}

#[test]
fn a_nearly_empty_battery_refuses_to_start_a_capture() {
    let mut world = World::new(boot(), Some(card()));
    world.battery.set_pin_mv(1_700); // a 3.40 V cell
    world.start();
    world.run_for(ms(1_000));
    world.press(Button::A, ms(700));
    world.run_for(ms(1_000));
    assert_eq!(toast_frames(&world), [ToastKind::BatteryLow]);
    assert!(!world
        .asked()
        .iter()
        .any(|e| matches!(e, Effect::Store(StoreCmd::BeginCapture))));
    assert!(world
        .card()
        .contents(nota_core::card_path!("R0000003.WAV"))
        .is_none());
    world.run_for(ms(P_TOAST.get()));
    assert_eq!(last_toast(&world), None);
    assert_eq!(world.app.screen(), Screen::Home);
    assert!(world.sleeps.is_empty(), "a refused start does not sleep");
}

#[test]
fn a_battery_that_runs_down_during_a_capture_finalizes_it_and_the_device_sleeps_after_the_toast() {
    let mut world = World::new(boot(), Some(card()));
    world.battery.set_pin_mv(1_775); // 3.55 V
    world.start();
    world.run_for(ms(1_000));
    start_recording(&mut world);
    world.run_for(ms(3_000));
    world.battery.set_pin_mv(1_700); // 3.40 V from now on
    world.run_for(ms(70_000));
    let report = world.last_capture.expect("the capture ended by itself");
    assert_eq!(report.end, CaptureEnd::LowBattery);
    assert_eq!(toast_frames(&world), [ToastKind::BatteryLow]);
    assert_eq!(world.sleeps.len(), 1, "it went to sleep after the toast");
    assert_eq!(world.sleeps[0].1, SleepReason::BatteryLow);
    assert_saved_tone_once(&world);
    assert!(
        world.tones[0].0 < world.sleeps[0].0,
        "the tone comes before the sleep"
    );
    let samples = samples_of(world.card(), 3);
    // The battery is measured at every redraw, one per `P_REC_TICK`, so the smoothed voltage
    // crosses the cut-off a few seconds after the sag (1 s ticks, formerly 10 s).
    assert!(
        samples.len() > 3 * 16_000,
        "the audio up to the cut-off was kept"
    );
    assert_gapless_counter(&samples, report.warm_samples);
    assert_eq!(world.selected(), Some(3));
    assert_eq!(world.app.screen(), Screen::Standby);
}

#[test]
fn the_low_battery_toast_sleeps_when_it_times_out_and_at_once_when_it_is_dismissed() {
    for dismiss in [false, true] {
        let mut world = World::new(boot(), Some(card()));
        world.battery.set_pin_mv(1_775);
        world.start();
        world.run_for(ms(1_000));
        start_recording(&mut world);
        world.battery.set_pin_mv(1_700);
        for _ in 0..1_000 {
            if last_toast(&world) == Some(ToastKind::BatteryLow) {
                break;
            }
            world.run_for(ms(50));
        }
        assert_eq!(last_toast(&world), Some(ToastKind::BatteryLow));
        let shown = world.now();
        assert!(world.sleeps.is_empty(), "not before the toast is gone");
        if dismiss {
            short(&mut world, Button::B);
            assert_eq!(world.sleeps.len(), 1);
            assert!(world.sleeps[0].0 < shown.saturating_add(ms(P_TOAST.get())));
        } else {
            world.run_for(ms(P_TOAST.get() + 500));
            assert_eq!(world.sleeps.len(), 1);
            assert!(world.sleeps[0].0 >= shown.saturating_add(ms(P_TOAST.get() - 500)));
        }
        assert_eq!(world.sleeps[0].1, SleepReason::BatteryLow);
    }
}

#[test]
fn a_power_cut_30_seconds_into_a_capture_leaves_a_repaired_playable_recording() {
    let loss_limit = P_CHECKPOINT.get() * 32;
    for keep in [Persistence::Synced, Persistence::Written] {
        let mut world = ready(card());
        start_recording(&mut world);
        world.run_for(ms(30_000));
        let written = world.capture_written().expect("recording");
        assert!(written > 20 * SECOND);
        let older = world
            .card()
            .contents(nota_core::card_path!("R0000002.WAV"))
            .unwrap();

        let mut after = world.reboot(keep);
        after.start();
        after.run_for(ms(1_000));
        assert_eq!(after.app.screen(), Screen::Home, "{keep:?}");
        assert_eq!(
            after.selected(),
            Some(3),
            "the recording is in the list ({keep:?})"
        );
        to_memos(&mut after);
        let (_, length) = selected_row(&after).unwrap();
        assert!(
            length.unwrap() >= (written - loss_limit) / SECOND,
            "{keep:?}: {length:?}"
        );

        let samples = samples_of(after.card(), 3);
        assert!(
            samples.len() as u64 * 2 + loss_limit >= written,
            "{keep:?}: {} B recovered of {written} B",
            samples.len() * 2
        );
        assert_gapless_counter(&samples, 6_400);
        assert_eq!(
            after
                .card()
                .contents(nota_core::card_path!("R0000002.WAV"))
                .unwrap(),
            older
        );
    }
}

#[test]
fn recording_twice_numbers_the_files_upwards_and_never_reuses_a_number() {
    let mut world = ready(card());
    for expected in [3u32, 4] {
        start_recording(&mut world);
        world.run_for(ms(3_000));
        stop_recording(&mut world);
        world.run_for(ms(1_000));
        assert_eq!(world.selected(), Some(expected));
        assert_eq!(world.app.screen(), Screen::Home);
    }
    assert_eq!(UnixSecs::new(0).get(), 0);
    assert!(world
        .card()
        .contents(nota_core::card_path!("R0000004.WAV"))
        .is_some());
}

#[test]
fn a_long_a_on_the_memo_list_and_the_menu_goes_back_and_starts_no_capture() {
    let mut world = ready(card());
    to_memos(&mut world);
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Menu);
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Home);
    assert!(!world
        .asked()
        .iter()
        .any(|e| matches!(e, Effect::Store(StoreCmd::BeginCapture))));
}

#[test]
fn only_a_long_a_starts_a_capture_on_home() {
    let mut world = ready(card());
    for button in [Button::A, Button::B] {
        // a shortcut (Tasks, Calendar with the placeholders), and back
        short(&mut world, button);
        if world.app.screen() != Screen::Home {
            long(&mut world, Button::A);
        }
        assert_eq!(world.app.screen(), Screen::Home);
    }
    assert!(!world
        .asked()
        .iter()
        .any(|e| matches!(e, Effect::Store(StoreCmd::BeginCapture))));
}

#[test]
fn b_and_the_chords_are_ignored_while_recording_and_a_short_a_does_not_stop() {
    let mut world = ready(card());
    start_recording(&mut world);
    world.run_for(ms(2_000));
    short(&mut world, Button::B);
    long(&mut world, Button::B);
    chord_short(&mut world);
    short(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Recording);
    assert!(world.last_capture.is_none(), "the capture goes on");
    stop_recording(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(world.selected(), Some(3));
}

#[test]
fn a_long_a_without_a_card_says_no_card_and_starts_nothing() {
    let mut world = ready(card());
    world.remove_card();
    world.run_for(ms(12_000));
    world.press(Button::A, ms(700));
    world.run_for(ms(1_000));
    assert_eq!(last_toast(&world), Some(ToastKind::NoCard));
    assert_eq!(world.app.screen(), Screen::Home);
    assert!(!world
        .asked()
        .iter()
        .any(|e| matches!(e, Effect::Store(StoreCmd::BeginCapture))));
}

#[test]
fn a_tick_is_one_render_and_one_partial_and_the_band_shows_in_it() {
    let mut world = ready(card());
    start_recording(&mut world);
    let frames = world.frames.len();
    let changes = world.changes.len();
    world.run_for(ms(2_000));
    short(&mut world, Button::A);
    world.run_for(ms(5_000));
    let ticks = world.frames.len() - frames;
    assert_eq!(world.changes.len() - changes, ticks, "one change per frame");
    let seconds = 2_000 + 700 + 120 + 5_000;
    assert!(
        ((seconds / P_REC_TICK.get() - 1)..=(seconds / P_REC_TICK.get() + 1))
            .contains(&(ticks as u64)),
        "{ticks} frames in {seconds} ms: one per tick and nothing else"
    );
    assert!(
        world
            .changes
            .items()
            .iter()
            .skip(changes)
            .all(|c| *c == nota_core::refresh::Change::NONE),
        "no frame of the recording asks for a full refresh"
    );
    let frames = recording_frames(&world);
    let last = frames.last().expect("frames");
    assert_eq!(last.band.bars().len(), (frames.len() - 1).min(17));
    assert_eq!(world.app.screen(), Screen::Recording);
}

/// A short during a recording marks and labels nothing; the frames are the ones of a recording
/// nobody touched.
#[test]
fn a_short_a_during_a_recording_marks_nothing_and_is_not_labelled() {
    let mut pressed = ready(card());
    let mut control = ready(card());
    for world in [&mut pressed, &mut control] {
        start_recording(world);
        world.run_for(ms(2_000));
    }
    short(&mut pressed, Button::A);
    short(&mut pressed, Button::A);
    let waited = pressed.now().get() - control.now().get();
    control.run_for(ms(waited));
    for world in [&mut pressed, &mut control] {
        world.run_for(ms(3_000));
    }
    assert_eq!(pressed.app.screen(), Screen::Recording);
    assert!(pressed.last_capture.is_none(), "the capture goes on");
    assert_eq!(recording_frames(&pressed), recording_frames(&control));
    assert_eq!(
        pressed.frames.len(),
        control.frames.len(),
        "no frame of its own"
    );
    assert!(pressed.tones.is_empty(), "no tone either");
    let labels = nota_core::nav::labels(&Screen::Recording, &Default::default());
    assert_eq!(labels.a, [None, Some(nota_core::nav::Label::Stop)]);
}

#[test]
fn the_level_of_the_microphone_reaches_the_band_through_the_meter() {
    let mut world = ready(card());
    start_recording(&mut world);
    world.run_for(ms(3_000));
    let bars = recording_frames(&world).last().expect("a frame").band;
    assert!(!bars.bars().is_empty());
    // the counter signal climbs through 16 bits, so its chunks are loud; a silent pause is not
    assert!(bars
        .bars()
        .iter()
        .all(|&h| (1..=nota_core::view::BAR_MAX).contains(&h)));
}

#[test]
fn waking_with_a_held_a_records_at_once_and_the_press_that_woke_the_device_does_nothing() {
    let world = ready(card());
    let mut woken = world.wake_to_record(Persistence::Synced);
    woken.start();
    woken.run_for(ms(1_500));
    assert_eq!(woken.app.screen(), Screen::Recording);
    assert!(
        !woken
            .frames
            .items()
            .iter()
            .any(|f| !matches!(f, ViewModel::Recording(_))),
        "the recording screen is the first and only frame so far"
    );
    assert!(!woken
        .asked()
        .iter()
        .any(|e| matches!(e, Effect::Store(StoreCmd::LoadList { .. }))));
    // the wake press is released: nothing happens
    woken.play(
        &nota_sim::Script::new()
            .down(Button::A)
            .wait(ms(10))
            .up(Button::A),
    );
    woken.run_for(ms(2_000));
    assert_eq!(woken.app.screen(), Screen::Recording);

    // a long A stops it; Home shows and the list is loaded then
    stop_recording(&mut woken);
    assert_eq!(woken.app.screen(), Screen::Home);
    assert_eq!(woken.selected(), Some(3));
}

#[test]
fn a_record_wake_that_is_too_short_loads_the_list_behind_the_toast() {
    let world = ready(card());
    let mut woken = world.wake_to_record(Persistence::Synced);
    woken.start();
    for _ in 0..200 {
        if woken.app.screen() == Screen::Recording {
            break;
        }
        woken.run_for(ms(20));
    }
    woken.play(
        &nota_sim::Script::new()
            .down(Button::A)
            .wait(ms(10))
            .up(Button::A),
    );
    woken.run_for(ms(100));
    stop_recording(&mut woken);
    assert_eq!(last_toast(&woken), Some(ToastKind::TooShort));
    assert_eq!(woken.app.screen(), Screen::Home);
    assert_eq!(woken.selected(), Some(2), "the list is loaded");
}

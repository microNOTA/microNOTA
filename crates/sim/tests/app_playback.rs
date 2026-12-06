// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used)] // helpers of a test file, outside `#[test]` functions

//! Playback and delete end to end in virtual time: the real `App`, `Library`, the playback reader
//! and the playback session on an in-memory card, the speaker a sink that keeps what was written.

mod common;

use common::{chord_long, chord_short, last_frame, last_toast, long, short, toast_frames};
use nota_core::app::{AudioCmd, BootInfo, Effect, Screen, StoreCmd};
use nota_core::params::{P_DELETE_TIMEOUT, P_TOAST};
use nota_core::tz::UTC;
use nota_core::view::{MemoDetailView, MemosKind, PlayState, ToastKind, ViewModel};
use nota_core::wav::encode_header;
use nota_core::{Button, ClockState, RecordingId, VolumeLevel};
use nota_sim::{home_network, ms, World};
use nota_storage::MemVfs;

/// The samples of one second of audio.
const SECOND: usize = 16_000;
/// The fade at the start of a playback (plan `K_FADE`).
const FADE: usize = 256;
/// The silence after the last audio (`P_TAIL_SILENCE`).
const TAIL: usize = 2_560;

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

/// A card whose recordings hold a counter, so a playback can be checked sample by sample.
fn card_with_counter(recordings: &[(u32, usize)]) -> MemVfs {
    let card = MemVfs::new();
    for &(number, samples) in recordings {
        let id = RecordingId::new(number).expect("a valid number");
        let mut bytes = encode_header((samples * 2) as u32).to_vec();
        bytes.extend((0..samples * 2).map(|i| (i % 251) as u8));
        card.put(
            &format!("{}/{}", nota_core::card_root!(), id.file_name()),
            &bytes,
        );
    }
    card
}

/// The card of the scenarios: two recordings of 5 s and 12 s.
fn card() -> MemVfs {
    card_with_counter(&[(1, 5 * SECOND), (2, 12 * SECOND)])
}

/// A device on Memos with `card`: booted to Home, then the Menu (B long) and Memos (B long).
fn ready(card: MemVfs) -> World {
    let mut world = World::new(boot(), Some(card));
    world.start();
    world.run_for(ms(1_000));
    assert_eq!(world.app.screen(), Screen::Home);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Menu);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Memos);
    world
}

/// The audio of recording `n` as samples.
fn samples_of(card: &MemVfs, n: u32) -> Vec<i16> {
    let bytes = card
        .contents(&format!("{}/R{n:07}.WAV", nota_core::card_root!()))
        .expect("the recording is on the card");
    bytes[44..]
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect()
}

/// The playback screens the device drew, with a toast over them or not.
fn detail_frames(world: &World) -> Vec<MemoDetailView> {
    world
        .frames
        .items()
        .into_iter()
        .filter_map(|f| match f {
            ViewModel::MemoDetail(v) => Some(v),
            ViewModel::Toast { under, .. } => match *under {
                ViewModel::MemoDetail(v) => Some(v),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// The state of the playback on the last detail frame.
fn play_state(world: &World) -> PlayState {
    detail_frames(world).last().expect("a detail frame").play
}

/// The delete dialog: from Memos the selected memo's detail is opened first; on the detail A short
/// moves the cursor up to `DELETE` and B long opens the question.
fn double_a(world: &mut World) {
    if world.app.screen() == Screen::Memos {
        long(world, Button::B);
    }
    if world.app.labels().b[1] != Some(nota_core::nav::Label::Del) {
        short(world, Button::A);
    }
    long(world, Button::B);
}

/// Opens the selected recording on Memos: the detail shows it stopped.
fn open_detail(world: &mut World) {
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail, "the detail is up");
    assert_eq!(play_state(world), PlayState::Stopped, "nothing plays yet");
}

/// Opens the selected recording and plays it, then waits until the audio runs.
fn start_playback(world: &mut World) {
    open_detail(world);
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert_eq!(play_state(world), PlayState::Playing, "the playback runs");
}

/// The audio commands asked so far.
fn audio_commands(world: &World) -> Vec<AudioCmd> {
    world
        .asked()
        .into_iter()
        .filter_map(|e| match e {
            Effect::Audio(cmd) => Some(cmd),
            _ => None,
        })
        .collect()
}

#[test]
fn play_to_the_end_and_the_detail_stays_stopped() {
    let mut world = ready(card());
    start_playback(&mut world);

    // the screen shows the recording and the length
    world.run_for(ms(1_000));
    let frames = detail_frames(&world);
    let last = frames.last().expect("a playback frame");
    assert_eq!(last.subject.id.number(), 2);
    assert_eq!(last.length_secs, 12);
    assert_eq!(world.app.volume(), VolumeLevel::DEFAULT);

    // the bar and the time are redrawn when a segment of the bar changes (12 s: at 11 s the ninth)
    world.run_for(ms(10_000));
    let frames = detail_frames(&world);
    let last = frames.last().expect("a playback frame");
    assert_eq!(last.elapsed_secs, 11, "the elapsed time runs");

    // the file is played to the end; the detail stays, stopped, the bar full
    world.run_for(ms(3_000));
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    let frames = detail_frames(&world);
    let last = frames.last().expect("a playback frame");
    assert_eq!(last.play, PlayState::Stopped);
    assert_eq!(
        last.elapsed_secs, last.length_secs,
        "the time and the bar stay at the end"
    );
    assert!(!world.speaker_state().open, "the output is closed");

    // the speaker got the whole file and the tail silence
    let played = world.played_samples();
    let file = samples_of(world.card(), 2);
    assert_eq!(played.len(), file.len() + TAIL);
    assert!(
        played[file.len()..].iter().all(|&s| s == 0),
        "the tail is silence"
    );
    assert_eq!(
        &played[FADE..file.len()],
        &file[FADE..],
        "the file is played as it is, from the fade-in on"
    );

    // the same recording can be played again from the start, and BACK (A long) returns to it
    long(&mut world, Button::B);
    assert_eq!(play_state(&world), PlayState::Playing);
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Memos);
    assert_eq!(world.selected(), Some(2), "the same recording is selected");
}

#[test]
fn pause_and_resume_keep_the_position_and_the_volume() {
    let mut world = ready(card());
    start_playback(&mut world);
    world.run_for(ms(1_000));

    // B long pauses: the output is closed and the position is kept
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert_eq!(play_state(&world), PlayState::Paused);
    let state = world.speaker_state();
    assert_eq!(state.stops, 1, "the output was closed");
    assert!(!state.open);
    let paused_at = detail_frames(&world).last().expect("a frame").elapsed_secs;

    // the elapsed time stands still while paused, and the volume is not touched
    world.run_for(ms(15_000));
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert_eq!(
        detail_frames(&world).last().expect("a frame").elapsed_secs,
        paused_at
    );
    assert_eq!(world.app.volume(), VolumeLevel::DEFAULT);

    // B long resumes: the output opens again at the same level
    long(&mut world, Button::B);
    assert_eq!(play_state(&world), PlayState::Playing);
    assert_eq!(world.speaker_state().starts, 2, "the output opened again");
    assert_eq!(world.speaker_state().volume, Some(VolumeLevel::DEFAULT));
    assert!(
        detail_frames(&world).last().expect("a frame").elapsed_secs >= paused_at,
        "the position was not lost"
    );
    assert!(
        !world
            .asked()
            .iter()
            .any(|e| matches!(e, Effect::PersistSettings(_))),
        "the volume is not stored by the playback"
    );
}

#[test]
fn back_stops_and_returns_to_memos_with_the_same_recording() {
    let mut world = ready(card());
    start_playback(&mut world);
    world.run_for(ms(1_000));

    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Memos);
    assert_eq!(world.selected(), Some(2), "the same recording is selected");
    assert!(!world.speaker_state().open, "the output is closed");
    assert!(audio_commands(&world).contains(&AudioCmd::Stop));
}

#[test]
fn back_on_a_stopped_detail_goes_back_without_touching_the_audio() {
    let mut world = ready(card());
    open_detail(&mut world);
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Memos);
    assert_eq!(world.selected(), Some(2));
    assert!(!audio_commands(&world).contains(&AudioCmd::Stop));
}

#[test]
fn navigation_with_wrap_and_the_detail_follows_the_selection() {
    let mut world = ready(card());
    // the selection is on the newest recording; B short walks to the older one and wraps back
    assert_eq!(world.selected(), Some(2));
    short(&mut world, Button::B);
    assert_eq!(world.selected(), Some(1));
    open_detail(&mut world);
    let last = detail_frames(&world).pop().expect("a frame");
    assert_eq!(last.subject.id.number(), 1);
    assert_eq!(last.length_secs, 5);
    long(&mut world, Button::A);
    assert_eq!(world.selected(), Some(1));
    short(&mut world, Button::A);
    assert_eq!(world.selected(), Some(2), "A short goes up and wraps");
    short(&mut world, Button::B);
    assert_eq!(world.selected(), Some(1));
    short(&mut world, Button::B);
    assert_eq!(world.selected(), Some(2), "it wraps");

    // the playback plays the selected recording
    start_playback(&mut world);
    let last = detail_frames(&world).pop().expect("a frame");
    assert_eq!(last.subject.id.number(), 2);
}

#[test]
fn delete_with_no_and_with_yes_from_a_playing_detail() {
    let mut world = ready(card());
    start_playback(&mut world);
    world.run_for(ms(500));

    // DELETE opens the question and pauses the playback
    double_a(&mut world);
    assert!(matches!(world.app.screen(), Screen::Dialog { .. }));
    assert!(!world.speaker_state().open, "the playback is paused");

    // B short is NO: nothing is deleted, the detail is back, still paused
    short(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert_eq!(play_state(&world), PlayState::Paused);
    assert!(
        world
            .card()
            .contents(nota_core::card_path!("R0000002.WAV"))
            .is_some(),
        "nothing was deleted"
    );

    // DELETE opens it again, a short A is YES
    double_a(&mut world);
    assert!(matches!(world.app.screen(), Screen::Dialog { .. }));
    short(&mut world, Button::A);
    world.run_for(ms(1_000));
    assert_eq!(world.app.screen(), Screen::Memos);
    assert!(
        world
            .card()
            .contents(nota_core::card_path!("R0000002.WAV"))
            .is_none(),
        "the file is gone"
    );
    assert_eq!(world.selected(), Some(1), "the neighbor is selected");
    // the output was closed once, by the pause: the stop of a paused playback closes nothing
    assert_eq!(world.speaker_state().stops, 1);
    // the other recording is untouched
    assert!(world
        .card()
        .contents(nota_core::card_path!("R0000001.WAV"))
        .is_some());
}

#[test]
fn delete_on_a_stopped_detail_without_any_audio_stop() {
    let mut world = ready(card());
    open_detail(&mut world);
    double_a(&mut world);
    assert!(matches!(world.app.screen(), Screen::Dialog { .. }));
    short(&mut world, Button::A);
    world.run_for(ms(1_000));
    assert_eq!(world.app.screen(), Screen::Memos);
    assert!(world
        .card()
        .contents(nota_core::card_path!("R0000002.WAV"))
        .is_none());
    assert_eq!(world.selected(), Some(1));
    assert!(!audio_commands(&world).contains(&AudioCmd::Stop));
    assert_eq!(toast_frames(&world), []);
}

#[test]
fn delete_from_the_detail_of_the_selected_recording() {
    let mut world = ready(card());
    // B short selects recording 1, its detail asks about it
    short(&mut world, Button::B);
    double_a(&mut world);
    assert!(matches!(world.app.screen(), Screen::Dialog { .. }));
    short(&mut world, Button::A);
    world.run_for(ms(1_000));
    assert_eq!(world.app.screen(), Screen::Memos);
    assert!(world
        .card()
        .contents(nota_core::card_path!("R0000001.WAV"))
        .is_none());
    assert!(world
        .card()
        .contents(nota_core::card_path!("R0000002.WAV"))
        .is_some());
    assert_eq!(world.selected(), Some(2));
}

#[test]
fn the_delete_question_times_out_as_no_and_ignores_other_gestures() {
    let mut world = ready(card());
    double_a(&mut world);
    assert!(matches!(world.app.screen(), Screen::Dialog { .. }));

    // B long and the chords have no label on the dialog
    long(&mut world, Button::B);
    chord_short(&mut world);
    chord_long(&mut world);
    assert!(matches!(world.app.screen(), Screen::Dialog { .. }));

    // no answer: after P_DELETE_TIMEOUT the memo detail is back and nothing is deleted
    world.run_for(ms(P_DELETE_TIMEOUT.get()));
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert!(world
        .card()
        .contents(nota_core::card_path!("R0000002.WAV"))
        .is_some());
    assert_eq!(world.selected(), Some(2));
}

#[test]
fn the_card_removed_during_the_playback_stops_it_with_the_toast() {
    let mut world = ready(card());
    start_playback(&mut world);
    world.run_for(ms(500));

    // the card is taken out while the audio plays
    world.remove_card();
    world.run_for(ms(2_000));
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert_eq!(play_state(&world), PlayState::Stopped);
    assert_eq!(
        last_toast(&world),
        Some(ToastKind::CannotPlay),
        "the playback cannot go on"
    );

    // the toast goes by itself; the card comes back and the list is there again
    world.insert_card(card());
    world.run_for(ms(P_TOAST.get()));
    assert_eq!(last_toast(&world), None);
    long(&mut world, Button::A);
    world.run_for(ms(12_000));
    assert_eq!(world.app.screen(), Screen::Memos);
    let Some(ViewModel::Memos(view)) = world.frames.items().pop() else {
        panic!("the last frame is not Memos");
    };
    assert_eq!(view.kind, MemosKind::Normal);
    assert_eq!(world.selected(), Some(2), "the recordings are back");
}

#[test]
fn the_delete_of_a_file_that_cannot_be_removed_shows_the_toast() {
    let mut world = ready(card());
    start_playback(&mut world);
    world.run_for(ms(500));
    double_a(&mut world);
    assert!(matches!(world.app.screen(), Screen::Dialog { .. }));
    // the card is taken out while the question is open; the playback is paused, so nothing is
    // read any more
    world.remove_card();
    short(&mut world, Button::A);
    world.run_for(ms(2_000));
    assert!(
        toast_frames(&world).contains(&ToastKind::DeleteFailed),
        "the delete failed: {:?}",
        toast_frames(&world)
    );
    assert_eq!(world.app.screen(), Screen::Memos);
    assert!(
        world
            .card()
            .contents(nota_core::card_path!("R0000002.WAV"))
            .is_some(),
        "the recording is still there"
    );
}

#[test]
fn a_file_that_cannot_be_played_shows_the_toast_and_a_press_takes_it_away() {
    // a recording whose header says another format
    let card = card();
    let mut bytes = card
        .contents(nota_core::card_path!("R0000002.WAV"))
        .expect("the recording is on the card");
    bytes[24..28].copy_from_slice(&8_000u32.to_le_bytes());
    card.put(nota_core::card_path!("R0000002.WAV"), &bytes);
    let mut world = ready(card);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Memos);
    assert_eq!(last_toast(&world), Some(ToastKind::CannotPlay));

    // a B press only takes the toast away: the selection stays
    short(&mut world, Button::B);
    assert_eq!(last_toast(&world), None);
    assert_eq!(world.selected(), Some(2));
    assert!(matches!(last_frame(&world), ViewModel::Memos(_)));

    // otherwise it goes after P_TOAST
    long(&mut world, Button::B);
    assert_eq!(last_toast(&world), Some(ToastKind::CannotPlay));
    world.run_for(ms(P_TOAST.get()));
    assert_eq!(last_toast(&world), None);
}

#[test]
fn the_store_asks_for_the_file_before_the_audio_starts() {
    let mut world = ready(card());
    long(&mut world, Button::B);
    let asked: Vec<StoreCmd> = world
        .asked()
        .into_iter()
        .filter_map(|e| match e {
            Effect::Store(cmd) => Some(cmd),
            _ => None,
        })
        .collect();
    let id = RecordingId::new(2).expect("an id");
    assert!(
        asked.contains(&StoreCmd::OpenPlayback(id)),
        "the store was asked for the recording: {asked:?}"
    );
    assert!(
        audio_commands(&world).is_empty(),
        "opening the detail starts no audio: {:?}",
        audio_commands(&world)
    );

    long(&mut world, Button::B);
    assert_eq!(
        audio_commands(&world),
        [AudioCmd::StartPlayback {
            id,
            volume: VolumeLevel::DEFAULT
        }]
    );
}

#[test]
fn a_long_a_on_the_detail_goes_back_and_does_not_record() {
    let mut world = ready(card());
    start_playback(&mut world);
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Memos);
    assert!(!world
        .asked()
        .iter()
        .any(|e| matches!(e, Effect::Store(StoreCmd::BeginCapture))));
}

#[test]
fn back_stops_the_playback_it_leaves() {
    let mut world = ready(card());
    start_playback(&mut world);
    world.run_for(ms(500));
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Memos);
    assert!(!world.speaker_state().open, "the output is closed");
    assert!(audio_commands(&world).contains(&AudioCmd::Stop));
}

#[test]
fn play_again_after_the_end_plays_the_memo_from_the_start_every_time() {
    // The stream takes the opened reader once, so every play after an end needs a new
    // `OpenPlayback`
    let mut world = ready(card());
    open_detail(&mut world);
    let file = samples_of(world.card(), 2);

    for round in 1..=3 {
        long(&mut world, Button::B);
        assert_eq!(play_state(&world), PlayState::Playing, "play {round} runs");
        assert_ne!(
            last_toast(&world),
            Some(ToastKind::CannotPlay),
            "play {round} is not refused"
        );
        world.run_for(ms(13_000));
        assert_eq!(play_state(&world), PlayState::Stopped, "play {round} ended");
        let played = world.played_samples();
        assert_eq!(
            played.len(),
            file.len() + TAIL,
            "play {round} gave the whole file"
        );
        assert_eq!(&played[FADE..file.len()], &file[FADE..], "play {round}");
    }
    let opened = world
        .asked()
        .iter()
        .filter(|e| matches!(e, Effect::Store(StoreCmd::OpenPlayback(_))))
        .count();
    assert_eq!(opened, 3, "one open for the detail, one for each replay");
}

/// A memo of 30 s has a segment per 3 s, the step is `P_PLAY_STEP_MIN` (1 s) and the screen is
/// drawn only when a segment changes: 10 draws while it plays (the tenth at the 30th second, a
/// moment before the end), then the stopped detail; the pause icon shows while it plays, the second
/// play starts from the start.
#[test]
fn a_memo_of_30_s_draws_its_bar_ten_times_and_plays_again_from_the_start() {
    let mut world = ready(card_with_counter(&[(1, 30 * SECOND)]));
    start_playback(&mut world);
    let first = detail_frames(&world).len();
    assert_eq!(detail_frames(&world)[first - 1].play, PlayState::Playing);
    world.run_for(ms(33_000));
    let frames = &detail_frames(&world)[first..];
    let (playing, stopped): (Vec<_>, Vec<_>) =
        frames.iter().partition(|v| v.play == PlayState::Playing);
    let segments: Vec<u8> = playing
        .iter()
        .map(|v| nota_core::view::play_segments(v.elapsed_secs, v.length_secs))
        .collect();
    assert_eq!(
        segments,
        (1..=10).collect::<Vec<u8>>(),
        "one draw per segment"
    );
    assert_eq!(stopped.len(), 1, "then the stopped detail: {stopped:?}");
    assert_eq!(
        stopped[0].elapsed_secs, stopped[0].length_secs,
        "the bar stays full at the end"
    );

    long(&mut world, Button::B);
    assert_eq!(play_state(&world), PlayState::Playing);
    assert_eq!(
        detail_frames(&world).last().expect("a frame").elapsed_secs,
        0
    );
    world.run_for(ms(4_000));
    assert!(detail_frames(&world).last().expect("a frame").elapsed_secs >= 3);
}

/// The three states of the player's bar, as the view the drawer gets: stopped at the start (empty),
/// playing (the played segments, the one being played hatched by the drawer), stopped at the end (full).
/// The drawer's paints are `nota_ui::components::position_bar`'s test.
#[test]
fn the_bar_goes_from_empty_through_the_played_segments_to_full() {
    let mut world = ready(card_with_counter(&[(1, 30 * SECOND)]));
    start_playback(&mut world);
    world.run_for(ms(33_000));
    let steps: Vec<_> = detail_frames(&world)
        .iter()
        .map(|v| {
            (
                v.play,
                nota_core::view::play_segments(v.elapsed_secs, v.length_secs),
            )
        })
        .collect();
    assert_eq!(
        steps.first(),
        Some(&(PlayState::Stopped, 0)),
        "opened, stopped at the start: empty"
    );
    let playing: Vec<u8> = steps
        .iter()
        .filter(|(play, _)| *play == PlayState::Playing)
        .map(|(_, done)| *done)
        .collect();
    assert_eq!(
        playing.first(),
        Some(&0),
        "playing from the start: the first segment is the one hatched"
    );
    assert!(
        playing.windows(2).all(|w| w[0] <= w[1]),
        "never goes back: {playing:?}"
    );
    assert_eq!(playing.last(), Some(&10));
    assert_eq!(
        steps.last(),
        Some(&(PlayState::Stopped, 10)),
        "stopped at the end: full"
    );
    long(&mut world, Button::B);
    assert_eq!(
        detail_frames(&world)
            .last()
            .map(|v| (v.play, v.elapsed_secs)),
        Some((PlayState::Playing, 0)),
        "played again: from empty"
    );
}

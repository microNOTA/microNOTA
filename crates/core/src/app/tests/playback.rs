// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo detail and its playback: B long opens a memo from Memos, B long on the playback
//! strip plays, pauses and resumes, A long goes back.

use super::*;
use crate::params::{P_SLEEP_LIST, P_SLEEP_PAUSED};
use crate::view::{MemoDetailView, PlayState, ToastKind};
use crate::web::{Ticket, WebEvent, WebReply};

/// When the audio reports the playback started in [`playing`].
pub(super) const PLAY_AT: u64 = 3_600;

/// Memos with `n` recordings, the newest selected, opened through the Menu (about 1 500 ms).
pub(super) fn on_memos_with(boot: BootInfo, n: u32) -> Rig {
    let mut rig = Rig::new(boot);
    rig.start(0);
    rig.load(0, n);
    rig.long(Button::B, 100);
    rig.long(Button::B, 1_000);
    assert_eq!(rig.app.screen(), Screen::Memos);
    rig
}

/// B long on Memos at `t` opens the selected memo (at `t + P_HOLD`); the store answers at
/// `t + 600`.
pub(super) fn open(rig: &mut Rig, t: u64, memo: u32) {
    rig.hold(Button::B, t);
    rig.store(
        t + 600,
        StoreEvent::PlaybackReady {
            id: id(memo),
            duration_secs: 20,
        },
    );
}

/// B long on the stopped detail at `t` (the cursor on the playback strip) starts the playback;
/// the audio answers at `t + 600`.
pub(super) fn play(rig: &mut Rig, t: u64) {
    rig.hold(Button::B, t);
    rig.audio(t + 600, AudioEvent::PlaybackStarted);
}

/// Three recordings, the newest opened from Memos: the detail shows it stopped (entered at 2 600).
pub(super) fn detail() -> Rig {
    let mut rig = Rig::on_memos(3, 0);
    open(&mut rig, 2_000, 3);
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    rig
}

/// As [`detail`], playing since [`PLAY_AT`]: the elapsed time is counted from there.
pub(super) fn playing() -> Rig {
    let mut rig = detail();
    play(&mut rig, 3_000);
    rig
}

/// The memo detail the app shows now (under a toast, if one is up).
pub(super) fn detail_view(rig: &Rig) -> MemoDetailView {
    let view = match rig.app.view() {
        ViewModel::Toast { under, .. } => *under,
        other => other,
    };
    match view {
        ViewModel::MemoDetail(view) => view,
        other => panic!("the memo detail is expected, got {other:?}"),
    }
}

fn sleeps(rig: &Rig) -> usize {
    rig.effects
        .iter()
        .filter(|e| matches!(e, Effect::EnterDeepSleep(_)))
        .count()
}

fn position(fx: &[Effect], wanted: impl Fn(&Effect) -> bool) -> Option<usize> {
    fx.iter().position(wanted)
}

// --- opening a memo ---------------------------------------------------------------------------

#[test]
fn b_long_on_memos_asks_the_store_at_the_hold_time() {
    let mut rig = Rig::on_memos(3, 0);
    rig.send(2_000, Event::Level(Button::B, Level::Pressed));
    rig.advance_to(2_000 + crate::params::P_HOLD.get() - 1);
    assert_eq!(rig.app.screen(), Screen::Memos, "P_HOLD has not passed");
    let before = rig.effects.len();
    rig.advance_to(2_000 + crate::params::P_HOLD.get());
    assert_eq!(
        rig.effects[before..],
        [Effect::Store(StoreCmd::OpenPlayback(id(3)))]
    );
    assert_eq!(rig.app.screen(), Screen::PlayStarting);
    assert_eq!(
        rig.app.path().depth(),
        3,
        "a transition leaves the path alone"
    );
}

#[test]
fn b_long_on_memos_opens_the_selected_memo() {
    let mut rig = Rig::on_memos(3, 0);
    rig.short(Button::B, 2_000);
    assert_eq!(rig.selected(), Some(2));
    let fx = rig.hold(Button::B, 3_000);
    assert_eq!(fx, [Effect::Store(StoreCmd::OpenPlayback(id(2)))]);
}

#[test]
fn an_empty_list_does_not_open_a_memo() {
    let mut rig = Rig::on_memos(0, 0);
    let fx = rig.long(Button::B, 2_000);
    assert!(!fx
        .iter()
        .any(|e| matches!(e, Effect::Store(StoreCmd::OpenPlayback(_)))));
    assert_eq!(rig.app.screen(), Screen::Memos);
}

#[test]
fn the_store_answering_ready_shows_the_detail_stopped_and_plays_nothing() {
    let mut rig = Rig::on_memos(3, 0);
    rig.hold(Button::B, 2_000);
    let fx = rig.store(
        2_600,
        StoreEvent::PlaybackReady {
            id: id(3),
            duration_secs: 20,
        },
    );
    assert_eq!(fx, [Effect::Render]);
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    assert_eq!(rig.app.path().depth(), 4);
    assert_eq!(rig.app.path().current().screen, Screen::MemoDetail);
    let view = detail_view(&rig);
    assert_eq!(view.subject.id, id(3));
    assert_eq!(view.play, PlayState::Stopped);
    assert_eq!(view.elapsed_secs, 0);
    assert_eq!(view.length_secs, 20);
    assert_eq!(view.title, "Memo 003");
}

#[test]
fn a_file_that_cannot_be_opened_shows_the_toast_and_stays_on_memos() {
    let mut rig = Rig::on_memos(3, 0);
    rig.hold(Button::B, 2_000);
    let fx = rig.store(2_600, StoreEvent::PlaybackFailed);
    assert_eq!(rig.app.screen(), Screen::Memos);
    assert_eq!(rig.app.path().depth(), 3);
    assert_eq!(rig.app.toast(), Some(&ToastKind::CannotPlay));
    assert_eq!(Rig::renders(&fx), 1);
    assert_eq!(rig.selected(), Some(3));
}

// --- playing, pausing, resuming -----------------------------------------------------------------

#[test]
fn b_long_on_the_stopped_detail_starts_the_playback_at_the_volume_of_the_app() {
    let louder = VolumeLevel::DEFAULT.next();
    let mut rig = on_memos_with(
        BootInfo {
            volume: louder,
            ..boot()
        },
        3,
    );
    open(&mut rig, 2_000, 3);
    let fx = rig.hold(Button::B, 3_000);
    assert_eq!(
        fx,
        [Effect::Audio(AudioCmd::StartPlayback {
            id: id(3),
            volume: louder
        })]
    );
    assert_eq!(
        detail_view(&rig).play,
        PlayState::Stopped,
        "it plays when the audio says so"
    );
    let fx = rig.audio(PLAY_AT, AudioEvent::PlaybackStarted);
    assert_eq!(fx, [Effect::Render]);
    assert_eq!(detail_view(&rig).play, PlayState::Playing);
}

#[test]
fn the_detail_shows_the_recording_the_state_and_the_length_while_it_plays() {
    let rig = playing();
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    let view = detail_view(&rig);
    assert_eq!(view.subject.id, id(3));
    assert_eq!(view.play, PlayState::Playing);
    assert_eq!(view.elapsed_secs, 0);
    assert_eq!(view.length_secs, 20);
    assert_eq!(view.title, "Memo 003");
}

#[test]
fn the_press_that_started_the_playback_does_not_pause_it() {
    let rig = playing();
    assert_eq!(detail_view(&rig).play, PlayState::Playing);
    assert!(
        !rig.effects.contains(&Effect::Audio(AudioCmd::Pause)),
        "the press that started the playback did not pause it"
    );
}

#[test]
fn a_press_during_the_start_is_replayed_once_the_playback_started() {
    let mut rig = detail();
    rig.hold(Button::B, 3_000);
    rig.hold(Button::B, 3_600);
    assert_eq!(
        detail_view(&rig).play,
        PlayState::Stopped,
        "the second press waits for the audio"
    );
    assert!(!rig.effects.contains(&Effect::Audio(AudioCmd::Pause)));
    let fx = rig.audio(4_100, AudioEvent::PlaybackStarted);
    let pauses = fx
        .iter()
        .filter(|e| **e == Effect::Audio(AudioCmd::Pause))
        .count();
    assert_eq!(pauses, 1, "{fx:?}");
    assert_eq!(Rig::renders(&fx), 1);
    assert_eq!(detail_view(&rig).play, PlayState::Paused);
    rig.advance_to(10_000);
    assert_eq!(
        rig.effects
            .iter()
            .filter(|e| **e == Effect::Audio(AudioCmd::Pause))
            .count(),
        1,
        "and only once"
    );
}

#[test]
fn a_press_that_waited_longer_than_k_defer_max_age_for_the_start_is_dropped() {
    let mut rig = detail();
    rig.hold(Button::B, 3_000);
    rig.hold(Button::B, 3_600);
    rig.audio(5_100, AudioEvent::PlaybackStarted);
    assert_eq!(detail_view(&rig).play, PlayState::Playing);
    assert!(!rig.effects.contains(&Effect::Audio(AudioCmd::Pause)));
}

#[test]
fn b_long_pauses_and_resumes_at_the_same_place() {
    let mut rig = playing();
    let fx = rig.long(Button::B, 4_000);
    assert!(has(&fx, &Effect::Audio(AudioCmd::Pause)));
    assert_eq!(Rig::renders(&fx), 1);
    assert_eq!(detail_view(&rig).play, PlayState::Paused);
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    let fx = rig.long(Button::B, 5_000);
    assert!(has(&fx, &Effect::Audio(AudioCmd::Resume)));
    assert_eq!(Rig::renders(&fx), 1);
    assert_eq!(detail_view(&rig).play, PlayState::Playing);
}

#[test]
fn the_elapsed_time_stands_still_while_the_playback_is_paused() {
    let mut rig = playing();
    // paused 5 600 ms after the start (the press at 8 700 ms acts at `P_HOLD`)
    rig.hold(Button::B, 8_700);
    assert_eq!(detail_view(&rig).elapsed_secs, 5);
    rig.advance_to(30_000);
    assert_eq!(detail_view(&rig).elapsed_secs, 5, "the clock stands still");
    rig.hold(Button::B, 30_000);
    rig.advance_to(35_000);
    assert_eq!(
        detail_view(&rig).elapsed_secs,
        9,
        "it goes on after the resume, counted at each step"
    );
    rig.advance_to(40_500);
    assert_eq!(detail_view(&rig).elapsed_secs, 15);
}

#[test]
fn the_progress_step_draws_only_when_a_segment_changes() {
    // a 20 s memo has a segment per 2 s; the step is
    // `P_PLAY_STEP_MIN` (1 s), so every second step draws and the others only count the time
    let mut rig = playing();
    let mut drawn = Vec::new();
    for second in 1..=20u64 {
        let before = rig.effects.len();
        rig.advance_to(PLAY_AT + second * 1_000);
        let renders = Rig::renders(&rig.effects[before..]);
        assert_eq!(
            detail_view(&rig).elapsed_secs,
            second,
            "the time is counted at every step"
        );
        if renders > 0 {
            drawn.push((second, renders));
        }
    }
    // the rail's collapse (`P_RAIL_COLLAPSE` after the press) is the one draw that is not a step's
    let collapse = drawn.iter().position(|&(second, _)| second == 3);
    assert!(collapse.is_some(), "the rail collapsed at 3 s: {drawn:?}");
    drawn.retain(|&(second, _)| second != 3);
    let evens: Vec<_> = (1..=10).map(|n| (2 * n, 1)).collect();
    assert_eq!(drawn, evens, "10 draws for 10 segments");
}

#[test]
fn the_progress_step_runs_only_while_playing_and_is_no_activity() {
    let mut rig = playing();
    assert_eq!(
        rig.app.timers.get(Timer::Idle),
        None,
        "no sleep while playing"
    );
    rig.advance_to(PLAY_AT + 9_000);
    assert_eq!(
        rig.app.timers.get(Timer::Idle),
        None,
        "a step is not activity"
    );
    assert!(rig.app.timers.get(Timer::PlayTick).is_some());
    rig.hold(Button::B, PLAY_AT + 9_100);
    assert_eq!(
        rig.app.timers.get(Timer::PlayTick),
        None,
        "none while paused"
    );
    assert!(
        rig.app.timers.get(Timer::Idle).is_some(),
        "paused: the sleep runs"
    );
}

// --- the end, a failure, the way back ------------------------------------------------------------

#[test]
fn the_end_of_the_file_leaves_the_detail_stopped_and_it_can_play_again() {
    let mut rig = playing();
    let fx = rig.audio(30_000, AudioEvent::PlaybackEnded);
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    assert_eq!(Rig::renders(&fx), 1);
    assert!(!fx
        .iter()
        .any(|e| matches!(e, Effect::Store(StoreCmd::LoadList { .. }))));
    let view = detail_view(&rig);
    assert_eq!(view.play, PlayState::Stopped);
    assert_eq!(
        view.elapsed_secs, view.length_secs,
        "the strip stays full at the end"
    );
    // the stream took the reader: PLAY asks the store again and starts on its answer
    let fx = rig.hold(Button::B, 31_000);
    assert_eq!(fx, [Effect::Store(StoreCmd::OpenPlayback(id(3)))]);
    let fx = rig.hold(Button::B, 31_200);
    assert!(fx.is_empty(), "a press while the store opens waits: {fx:?}");
    let fx = rig.store(
        31_600,
        StoreEvent::PlaybackReady {
            id: id(3),
            duration_secs: 20,
        },
    );
    assert_eq!(
        fx.iter()
            .filter(|e| matches!(e, Effect::Audio(AudioCmd::StartPlayback { .. })))
            .count(),
        1
    );
    rig.audio(32_000, AudioEvent::PlaybackStarted);
    assert_eq!(detail_view(&rig).play, PlayState::Playing);
}

#[test]
fn a_replay_the_store_cannot_open_shows_the_toast_and_stays_stopped() {
    let mut rig = playing();
    rig.audio(30_000, AudioEvent::PlaybackEnded);
    rig.hold(Button::B, 31_000);
    rig.store(31_600, StoreEvent::PlaybackFailed);
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    assert_eq!(rig.app.toast(), Some(&ToastKind::CannotPlay));
    assert_eq!(detail_view(&rig).play, PlayState::Stopped);
    // a later press tries again
    let fx = rig.hold(Button::B, 40_000);
    assert!(has(&fx, &Effect::Store(StoreCmd::OpenPlayback(id(3)))));
}

#[test]
fn a_failure_during_the_playback_stops_it_and_shows_the_toast() {
    let mut rig = playing();
    rig.audio(5_000, AudioEvent::PlaybackFailed);
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    assert_eq!(rig.app.toast(), Some(&ToastKind::CannotPlay));
    assert_eq!(detail_view(&rig).play, PlayState::Stopped);
}

#[test]
fn a_failure_while_the_playback_starts_stops_it_and_shows_the_toast() {
    let mut rig = detail();
    rig.hold(Button::B, 3_000);
    rig.audio(3_550, AudioEvent::PlaybackFailed);
    assert_eq!(rig.app.toast(), Some(&ToastKind::CannotPlay));
    assert_eq!(detail_view(&rig).play, PlayState::Stopped);
    let fx = rig.short(Button::A, 4_000);
    assert_eq!(fx, [Effect::Render], "A short only dismisses the toast");
    assert_eq!(rig.app.toast(), None);
    let fx = rig.long(Button::B, 6_000);
    assert!(
        has(&fx, &Effect::Store(StoreCmd::OpenPlayback(id(3)))),
        "and the next one opens the file again, the stream took the reader: {fx:?}"
    );
}

#[test]
fn a_long_a_stops_the_playback_and_returns_to_memos_with_the_same_memo_selected() {
    let mut rig = Rig::on_memos(3, 0);
    rig.short(Button::B, 2_000);
    open(&mut rig, 3_000, 2);
    play(&mut rig, 4_000);
    assert_eq!(detail_view(&rig).subject.id, id(2));
    let fx = rig.long(Button::A, 6_000);
    assert!(has(&fx, &Effect::Audio(AudioCmd::Stop)));
    assert_eq!(rig.app.screen(), Screen::Memos);
    assert_eq!(rig.app.path().depth(), 3);
    assert_eq!(rig.selected(), Some(2), "the same memo is selected");
    let fx = rig.audio(6_900, AudioEvent::Stopped);
    assert!(
        fx.is_empty(),
        "the answer of the audio changes nothing: {fx:?}"
    );
    assert_eq!(rig.app.screen(), Screen::Memos);
}

#[test]
fn a_long_a_on_a_stopped_detail_returns_without_touching_the_audio() {
    let mut rig = detail();
    let fx = rig.long(Button::A, 4_000);
    assert!(!fx.iter().any(|e| matches!(e, Effect::Audio(_))), "{fx:?}");
    assert_eq!(rig.app.screen(), Screen::Memos);
    assert_eq!(rig.selected(), Some(3));
}

#[test]
fn a_long_a_on_a_paused_detail_stops_the_audio_and_returns() {
    let mut rig = playing();
    rig.long(Button::B, 4_000);
    let fx = rig.long(Button::A, 5_000);
    assert!(has(&fx, &Effect::Audio(AudioCmd::Stop)));
    assert_eq!(rig.app.screen(), Screen::Memos);
}

#[test]
fn the_detail_has_no_record_and_no_volume_step() {
    let mut rig = playing();
    let fx = rig.long(Button::A, 4_000);
    assert!(
        !has(&fx, &Effect::Store(StoreCmd::BeginCapture)),
        "A long is BACK: {fx:?}"
    );
    assert_eq!(rig.app.screen(), Screen::Memos);

    // a whole visit: open, play, move, pause, resume, leave
    let mut rig = Rig::on_memos(3, 0);
    rig.short(Button::B, 1_800);
    open(&mut rig, 2_500, 2);
    play(&mut rig, 3_500);
    rig.short(Button::B, 4_500);
    rig.short(Button::A, 4_800);
    rig.hold(Button::B, 5_000);
    rig.hold(Button::B, 6_000);
    rig.long(Button::A, 7_000);
    assert!(
        rig.effects.iter().all(|e| !matches!(
            e,
            Effect::PersistSettings(_)
                | Effect::Audio(AudioCmd::SetVolume(_))
                | Effect::Store(StoreCmd::BeginCapture)
        )),
        "no volume step and no record from the detail"
    );
    assert_eq!(rig.app.volume(), VolumeLevel::DEFAULT);
}

// --- the item cursor (PLAY, the summary items, DELETE) -------------------------------

#[test]
fn the_cursor_starts_on_play_and_walks_the_items_both_ways_with_one_draw_each() {
    let mut rig = playing();
    let items = crate::nav::DetailItem::count(0);
    assert_eq!(detail_view(&rig).cursor, 0);
    assert_eq!(rig.app.labels().b[1], Some(crate::nav::Label::Pause));
    rig.advance_to(10_000);
    for step in 1..=items {
        let fx = rig.short(Button::B, 10_000 + step as u64 * 600);
        assert_eq!(Rig::renders(&fx), 1, "step {step}");
        assert_eq!(detail_view(&rig).cursor, step % items, "step {step}");
    }
    rig.short(Button::A, 20_000);
    assert_eq!(
        detail_view(&rig).cursor,
        items - 1,
        "A short wraps up to DELETE"
    );
    assert_eq!(rig.app.labels().b[1], Some(crate::nav::Label::Del));
    assert_eq!(
        detail_view(&rig).play,
        PlayState::Playing,
        "moving the cursor does not touch the playback"
    );
}

#[test]
fn the_detail_of_a_memo_without_a_result_has_play_and_delete_only() {
    let mut rig = detail();
    rig.short(Button::B, 3_000);
    assert_eq!(rig.app.detail_item(), crate::nav::DetailItem::Delete);
    rig.short(Button::B, 4_000);
    assert_eq!(detail_view(&rig).cursor, 0);
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
}

// --- the chords leave the detail --------------------------------------------------------------------

#[test]
fn a_long_a_stops_the_playback_it_leaves() {
    let mut rig = playing();
    let fx = rig.long(Button::A, 4_000);
    assert!(has(&fx, &Effect::Audio(AudioCmd::Stop)));
    assert_eq!(rig.app.screen(), Screen::Memos);
    assert_eq!(rig.app.path().depth(), 3);
}

#[test]
fn the_long_chord_stops_the_playback_and_goes_home() {
    let mut rig = playing();
    let fx = rig.chord_long(4_000);
    assert!(has(&fx, &Effect::Audio(AudioCmd::Stop)));
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.app.path().depth(), 1);
}

// --- the sleep ----------------------------------------------------------------------------------------

#[test]
fn a_playing_recording_never_sleeps() {
    let mut rig = playing();
    rig.advance_to(200_000);
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    assert_eq!(sleeps(&rig), 0, "the device never sleeps while it plays");
}

#[test]
fn a_stopped_detail_sleeps_after_the_sleep_time_with_no_audio_to_close() {
    let mut rig = detail();
    assert_eq!(
        rig.app.timers.get(Timer::Idle),
        Some(at(2_600).saturating_add(P_SLEEP_LIST))
    );
    let before = rig.effects.len();
    rig.advance_to(2_600 + P_SLEEP_LIST.get());
    let fx = &rig.effects[before..];
    assert!(has(fx, &Effect::EnterDeepSleep(SleepReason::Idle)));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Audio(_))), "{fx:?}");
    assert_eq!(rig.app.screen(), Screen::Standby);
}

#[test]
fn a_paused_detail_sleeps_after_p_sleep_paused() {
    let mut rig = playing();
    rig.hold(Button::B, 4_000);
    assert_eq!(detail_view(&rig).play, PlayState::Paused);
    assert_eq!(
        rig.app.timers.get(Timer::Idle),
        Some(at(4_500).saturating_add(P_SLEEP_PAUSED)),
        "a paused playback sleeps after P_SLEEP_PAUSED"
    );
    let before = rig.effects.len();
    rig.advance_to(4_500 + P_SLEEP_PAUSED.get());
    let fx = &rig.effects[before..];
    assert!(has(fx, &Effect::EnterDeepSleep(SleepReason::Idle)));
}

#[test]
fn a_paused_detail_closes_the_audio_before_the_device_sleeps() {
    let mut rig = playing();
    rig.long(Button::B, 4_000);
    let deadline = rig.app.timers.get(Timer::Idle).expect("the idle deadline");
    let before = rig.effects.len();
    rig.advance_to(deadline.get());
    let fx = &rig.effects[before..];
    let stop = position(fx, |e| *e == Effect::Audio(AudioCmd::Stop)).expect("the audio stops");
    let sleep =
        position(fx, |e| matches!(e, Effect::EnterDeepSleep(_))).expect("the device sleeps");
    assert!(stop < sleep, "the audio is closed first");
}

// --- the page ------------------------------------------------------------------------------------------

fn page_delete(rig: &mut Rig, t: u64, ticket: u32, memo: u32) -> Vec<Effect> {
    rig.send(
        t,
        Event::Web(WebEvent::DeleteRequested {
            ticket: Ticket::new(ticket),
            id: id(memo),
        }),
    )
}

#[test]
fn the_page_cannot_delete_the_memo_whose_detail_is_open() {
    let mut rig = detail();
    let fx = page_delete(&mut rig, 5_000, 7, 3);
    assert_eq!(fx, [Effect::WebReply(Ticket::new(7), WebReply::InUse)]);
    let fx = page_delete(&mut rig, 5_100, 8, 1);
    assert_eq!(fx, [Effect::Store(StoreCmd::Delete(id(1)))], "another memo");
    rig.long(Button::A, 6_000);
    assert_eq!(rig.app.screen(), Screen::Memos);
    let fx = page_delete(&mut rig, 7_000, 9, 3);
    assert_eq!(
        fx,
        [Effect::Store(StoreCmd::Delete(id(3)))],
        "the detail is closed: the memo is free again"
    );
}

#[test]
fn the_page_cannot_delete_the_memo_that_is_being_opened() {
    let mut rig = Rig::on_memos(3, 0);
    rig.hold(Button::B, 2_000);
    assert_eq!(rig.app.screen(), Screen::PlayStarting);
    let fx = page_delete(&mut rig, 2_600, 7, 3);
    assert_eq!(fx, [Effect::WebReply(Ticket::new(7), WebReply::InUse)]);
}

#[test]
fn the_page_cannot_delete_the_memo_that_plays() {
    let mut rig = playing();
    let fx = page_delete(&mut rig, 5_000, 7, 3);
    assert_eq!(fx, [Effect::WebReply(Ticket::new(7), WebReply::InUse)]);
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The delete dialog and the delete: B long on the memo detail's `DELETE` item opens it, A short
//! is YES, B short and A long are NO. The
//! helper keeps its old name `double_a`: it is the way to the dialog.

use super::playback::{detail, detail_view, playing};
use super::*;
use crate::nav::DialogKind;
use crate::params::P_DELETE_TIMEOUT;
use crate::view::{DialogView, MemosKind, PlayState, ToastKind};
use crate::web::{Ticket, WebEvent, WebReply};

/// Opens the delete dialog from `t`: from Memos the selected memo's detail is
/// opened first (B long, the store answers 600 ms later); on the detail A short wraps the cursor
/// to `DELETE` and B long opens the dialog. The dialog is open when this returns, its B long
/// released 50 ms after it appeared.
fn double_a(rig: &mut Rig, t: u64) -> Vec<Effect> {
    let before = rig.effects.len();
    let mut t = t;
    if rig.app.screen() == Screen::Memos {
        let memo = rig.selected().expect("a memo");
        rig.hold(Button::B, t);
        rig.store(
            t + 600,
            StoreEvent::PlaybackReady {
                id: id(memo),
                duration_secs: 20,
            },
        );
        t += 700;
    }
    rig.send(t, Event::Level(Button::A, Level::Pressed));
    rig.send(t + 60, Event::Level(Button::A, Level::Released));
    rig.hold(Button::B, t + 100);
    rig.effects[before..].to_vec()
}

fn dialog_view(rig: &Rig) -> DialogView {
    match rig.app.view() {
        ViewModel::Dialog(view) => view,
        other => panic!("the delete dialog is expected, got {other:?}"),
    }
}

fn is_dialog(rig: &Rig) -> bool {
    matches!(
        rig.app.screen(),
        Screen::Dialog {
            kind: DialogKind::Delete,
            ..
        }
    )
}

fn sleeps(rig: &Rig) -> usize {
    rig.effects
        .iter()
        .filter(|e| matches!(e, Effect::EnterDeepSleep(_)))
        .count()
}

fn deletes(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| matches!(e, Effect::Store(StoreCmd::Delete(_))))
        .count()
}

/// The list as the store answers it after a delete.
fn reload(rig: &mut Rig, t: u64, ids: &[u32]) {
    rig.store(
        t,
        StoreEvent::ListLoaded {
            ids: ids.iter().copied().map(id).collect(),
        },
    );
}

/// A playing detail with the dialog open (the way to it from 4 000 ms, open at 4 600 ms).
fn playing_with_dialog() -> Rig {
    let mut rig = playing();
    double_a(&mut rig, 4_000);
    assert!(is_dialog(&rig));
    rig
}

/// When the dialog appeared.
fn opened_at(rig: &Rig) -> u64 {
    rig.app.entered.get()
}

/// A short A clear of the guard: YES. Returns its effects.
fn yes(rig: &mut Rig) -> Vec<Effect> {
    let down = opened_at(rig).max(rig.now.get()) + crate::params::P_DIALOG_GUARD.get() + 100;
    rig.short(Button::A, down)
}

/// A moment clear of everything the rig has done so far.
fn later(rig: &Rig) -> u64 {
    rig.now.get() + 200
}

// --- the guard ----------------------------------------------------------------

#[test]
fn an_a_press_inside_the_guard_is_not_yes_and_changes_nothing() {
    let mut rig = Rig::on_memos(3, 1_000);
    double_a(&mut rig, 4_000);
    assert!(is_dialog(&rig));
    let opened = opened_at(&rig);
    for gap in [133, 400] {
        let down = opened + gap;
        let fx = rig.press(Button::A, down, down + 60);
        assert!(fx.is_empty(), "a tap {gap} ms after the dialog: {fx:?}");
        assert!(is_dialog(&rig), "a tap {gap} ms after the dialog");
        assert_eq!(deletes(&rig.effects), 0);
        rig.advance_to(rig.now.get() + 150);
    }
}

#[test]
fn an_a_press_that_began_a_guard_after_the_dialog_is_yes_and_one_a_ms_earlier_is_not() {
    let guard = crate::params::P_DIALOG_GUARD.get();
    for (gap, yes) in [(guard - 1, false), (guard, true), (guard + 100, true)] {
        let mut rig = Rig::on_memos(3, 1_000);
        double_a(&mut rig, 4_000);
        let down = opened_at(&rig) + gap;
        let fx = rig.press(Button::A, down, down + 60);
        assert_eq!(deletes(&fx) == 1, yes, "a press {gap} ms after the dialog");
        assert_eq!(!is_dialog(&rig), yes, "a press {gap} ms after the dialog");
    }
}

#[test]
fn b_answers_no_at_once_inside_the_guard() {
    let mut rig = Rig::on_memos(3, 1_000);
    double_a(&mut rig, 4_000);
    // past the debounce of the B long that opened it
    let down = rig.now.get() + 100;
    assert!(down - opened_at(&rig) < crate::params::P_DIALOG_GUARD.get());
    rig.press(Button::B, down, down + 30);
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    assert_eq!(deletes(&rig.effects), 0);
}

#[test]
fn quick_taps_on_the_detail_delete_nothing() {
    // the user's case: taps that run on past the question never answer it
    let mut rig = Rig::on_memos(3, 1_000);
    double_a(&mut rig, 4_000);
    let t = rig.now.get();
    for k in 0..4 {
        let down = t + k * 120;
        rig.send(down, Event::Level(Button::A, Level::Pressed));
        rig.send(down + 50, Event::Level(Button::A, Level::Released));
    }
    rig.advance_to(t + 2_000);
    assert_eq!(deletes(&rig.effects), 0, "{:?}", rig.effects);
}

// --- opening ----------------------------------------------------------------------------------

#[test]
fn b_long_on_delete_of_the_playing_detail_pauses_it_and_opens_the_dialog() {
    let mut rig = playing();
    let fx = double_a(&mut rig, 4_000);
    let pauses = fx
        .iter()
        .filter(|e| **e == Effect::Audio(AudioCmd::Pause))
        .count();
    assert_eq!(pauses, 1, "{fx:?}");
    assert!(is_dialog(&rig));
    assert_eq!(
        rig.app.path().depth(),
        4,
        "a dialog is not pushed on the path"
    );
    let view = dialog_view(&rig);
    assert_eq!(view.subject.id, id(3));
    assert_eq!(view.length_secs, 20);
    assert!(
        matches!(*view.under, ViewModel::MemoDetail(ref d) if d.play == PlayState::Paused),
        "the detail under it is paused"
    );
    assert!(rig.app.timers.get(Timer::Dialog).is_some());
}

#[test]
fn b_long_on_delete_of_the_stopped_detail_opens_the_dialog_without_touching_the_audio() {
    let mut rig = detail();
    let fx = double_a(&mut rig, 4_000);
    assert!(!fx.iter().any(|e| matches!(e, Effect::Audio(_))), "{fx:?}");
    assert!(is_dialog(&rig));
    assert_eq!(dialog_view(&rig).subject.id, id(3));
}

#[test]
fn the_dialog_asks_about_the_memo_of_the_detail() {
    let mut rig = Rig::on_memos(3, 0);
    rig.short(Button::B, 2_000);
    assert_eq!(rig.selected(), Some(2));
    double_a(&mut rig, 3_000);
    assert!(is_dialog(&rig));
    let view = dialog_view(&rig);
    assert_eq!(view.subject.id, id(2));
    assert!(matches!(*view.under, ViewModel::MemoDetail(_)));
    assert_eq!(rig.app.path().depth(), 4);
}

#[test]
fn the_memo_list_has_no_delete() {
    let mut rig = Rig::on_memos(3, 0);
    let mut fx = rig.short(Button::A, 2_000);
    fx.extend(rig.press(Button::A, 2_400, 2_460));
    rig.advance_to(4_000);
    assert!(!is_dialog(&rig));
    assert_eq!(deletes(&fx), 0);
}

// --- NO and the timeout -----------------------------------------------------------------------

#[test]
fn a_short_b_says_no_and_the_paused_detail_comes_back() {
    let mut rig = playing_with_dialog();
    let fx = rig.short(Button::B, 5_000);
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    assert_eq!(detail_view(&rig).play, PlayState::Paused);
    assert_eq!(Rig::renders(&fx), 1);
    assert_eq!(deletes(&fx), 0, "nothing was deleted");
    assert!(!has(&fx, &Effect::Audio(AudioCmd::Stop)));
    assert_eq!(rig.app.timers.get(Timer::Dialog), None);
}

#[test]
fn a_long_a_says_no_too_it_does_not_go_back_past_the_detail() {
    let mut rig = playing_with_dialog();
    let fx = rig.long(Button::A, 5_000);
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    assert_eq!(detail_view(&rig).play, PlayState::Paused);
    assert_eq!(rig.app.path().depth(), 4);
    assert_eq!(deletes(&fx), 0);
}

#[test]
fn the_dialog_times_out_after_p_delete_timeout_to_the_same_screen() {
    let mut rig = playing_with_dialog();
    let deadline = rig
        .app
        .timers
        .get(Timer::Dialog)
        .expect("the timeout is armed");
    assert_eq!(deadline.get(), opened_at(&rig) + P_DELETE_TIMEOUT.get());
    rig.advance_to(deadline.get() - 1);
    assert!(is_dialog(&rig));
    let before = rig.effects.len();
    rig.advance_to(deadline.get());
    let fx = &rig.effects[before..];
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    assert_eq!(detail_view(&rig).play, PlayState::Paused);
    assert_eq!(deletes(fx), 0, "nothing was deleted");
    assert_eq!(Rig::renders(fx), 1);
}

#[test]
fn b_long_and_the_chords_do_nothing_in_the_dialog() {
    let mut rig = playing_with_dialog();
    let deadline = rig.app.timers.get(Timer::Dialog);
    let mut fx = rig.long(Button::B, 4_800);
    fx.extend(rig.chord_short(5_700));
    fx.extend(rig.chord_long(6_100));
    assert!(fx.is_empty(), "{fx:?}");
    assert!(is_dialog(&rig), "still asking: {:?}", rig.app.screen());
    assert_eq!(rig.app.timers.get(Timer::Dialog), deadline);
}

#[test]
fn the_dialog_does_not_sleep() {
    let mut rig = Rig::on_memos(3, 0);
    double_a(&mut rig, 2_000);
    let deadline = rig
        .app
        .timers
        .get(Timer::Dialog)
        .expect("the timeout is armed");
    rig.advance_to(deadline.get() - 1);
    assert_eq!(
        sleeps(&rig),
        0,
        "the dialog is open: no sleep before it times out"
    );
    assert!(is_dialog(&rig));
}

// --- YES ----------------------------------------------------------------------------------------

#[test]
fn yes_on_a_playing_detail_stops_the_audio_and_deletes_when_it_is_closed() {
    let mut rig = playing_with_dialog();
    let fx = yes(&mut rig);
    assert_eq!(fx, [Effect::Audio(AudioCmd::Stop)]);
    assert_eq!(rig.app.screen(), Screen::Deleting);
    let t = later(&rig);
    let fx = rig.audio(t, AudioEvent::Stopped);
    assert_eq!(fx, [Effect::Store(StoreCmd::Delete(id(3)))]);
    let fx = rig.store(t + 100, StoreEvent::Deleted(id(3)));
    assert!(has(
        &fx,
        &Effect::Store(StoreCmd::LoadList {
            select: Select::Neighbor(id(3))
        })
    ));
    assert_eq!(rig.app.screen(), Screen::Memos, "the detail below is gone");
    assert_eq!(rig.app.path().depth(), 3);
    reload(&mut rig, t + 200, &[2, 1]);
    assert_eq!(rig.selected(), Some(2), "the next older one");
}

#[test]
fn yes_on_a_stopped_detail_deletes_at_once_and_returns_to_the_list() {
    let mut rig = Rig::on_memos(3, 0);
    rig.short(Button::B, 2_000);
    double_a(&mut rig, 3_000);
    let fx = yes(&mut rig);
    assert_eq!(fx, [Effect::Store(StoreCmd::Delete(id(2)))]);
    assert_eq!(rig.app.screen(), Screen::Deleting);
    let t = later(&rig);
    let fx = rig.store(t, StoreEvent::Deleted(id(2)));
    assert!(has(
        &fx,
        &Effect::Store(StoreCmd::LoadList {
            select: Select::Neighbor(id(2))
        })
    ));
    assert_eq!(rig.app.screen(), Screen::Memos);
    assert_eq!(rig.app.path().depth(), 3);
    reload(&mut rig, t + 100, &[3, 1]);
    assert_eq!(rig.selected(), Some(1), "the next older one");
}

#[test]
fn a_press_during_deleting_waits_and_is_not_lost() {
    let mut rig = Rig::on_memos(3, 0);
    double_a(&mut rig, 2_000);
    yes(&mut rig);
    assert_eq!(rig.app.screen(), Screen::Deleting);
    let t = later(&rig);
    rig.press(Button::B, t, t + 50);
    rig.store(t + 300, StoreEvent::Deleted(id(3)));
    reload(&mut rig, t + 350, &[2, 1]);
    rig.deliver_meta(t + 360);
    assert_eq!(rig.app.screen(), Screen::Memos);
    assert_eq!(
        rig.selected(),
        Some(1),
        "the queued B moved down from the neighbor"
    );
}

#[test]
fn deleting_the_oldest_selects_the_next_newer_one() {
    let mut rig = Rig::on_memos(3, 0);
    rig.short(Button::A, 2_000);
    assert_eq!(rig.selected(), Some(1));
    double_a(&mut rig, 4_000);
    let fx = yes(&mut rig);
    assert_eq!(fx, [Effect::Store(StoreCmd::Delete(id(1)))]);
    let t = later(&rig);
    rig.store(t, StoreEvent::Deleted(id(1)));
    reload(&mut rig, t + 100, &[3, 2]);
    assert_eq!(rig.selected(), Some(2), "the next newer one");
}

#[test]
fn deleting_the_only_recording_leaves_an_empty_list() {
    let mut rig = Rig::on_memos(1, 0);
    double_a(&mut rig, 2_000);
    yes(&mut rig);
    let t = later(&rig);
    rig.store(t, StoreEvent::Deleted(id(1)));
    rig.load(t + 100, 0);
    assert_eq!(rig.selected(), None);
    assert_eq!(rig.app.screen(), Screen::Memos);
    match rig.app.view() {
        ViewModel::Memos(view) => assert_eq!(view.kind, MemosKind::Empty),
        other => panic!("expected the list, got {other:?}"),
    }
}

#[test]
fn a_delete_that_fails_shows_the_toast_and_keeps_the_list_consistent() {
    let mut rig = playing_with_dialog();
    yes(&mut rig);
    let t = later(&rig);
    rig.audio(t, AudioEvent::Stopped);
    let fx = rig.store(t + 100, StoreEvent::DeleteFailed);
    assert!(has(
        &fx,
        &Effect::Store(StoreCmd::LoadList {
            select: Select::Keep
        })
    ));
    assert_eq!(rig.app.screen(), Screen::Memos);
    assert_eq!(rig.app.toast(), Some(&ToastKind::DeleteFailed));
}

// --- the playback ends under the dialog ---------------------------------------------------------

#[test]
fn a_playback_that_ended_under_the_dialog_leaves_the_detail_stopped_on_no() {
    let mut rig = playing_with_dialog();
    rig.audio(4_800, AudioEvent::PlaybackEnded);
    assert!(is_dialog(&rig), "the dialog stays");
    let fx = rig.short(Button::B, 5_000);
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    assert_eq!(detail_view(&rig).play, PlayState::Stopped);
    assert!(!fx
        .iter()
        .any(|e| matches!(e, Effect::Store(StoreCmd::LoadList { .. }))));
}

#[test]
fn a_playback_that_ended_under_the_dialog_can_still_be_deleted() {
    let mut rig = playing_with_dialog();
    rig.audio(4_800, AudioEvent::PlaybackEnded);
    let fx = yes(&mut rig);
    assert_eq!(
        fx,
        [Effect::Store(StoreCmd::Delete(id(3)))],
        "nothing is open any more"
    );
    assert_eq!(rig.app.screen(), Screen::Deleting);
}

// --- the page ------------------------------------------------------------------------------------

#[test]
fn the_page_cannot_delete_the_memo_the_dialog_asks_about() {
    let mut rig = Rig::on_memos(3, 0);
    double_a(&mut rig, 2_000);
    let t = later(&rig);
    let fx = rig.send(
        t,
        Event::Web(WebEvent::DeleteRequested {
            ticket: Ticket::new(1),
            id: id(3),
        }),
    );
    assert_eq!(fx, [Effect::WebReply(Ticket::new(1), WebReply::InUse)]);
    let fx = rig.send(
        t + 100,
        Event::Web(WebEvent::DeleteRequested {
            ticket: Ticket::new(2),
            id: id(2),
        }),
    );
    assert_eq!(fx, [Effect::Store(StoreCmd::Delete(id(2)))], "another memo");
}

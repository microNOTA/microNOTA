// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The toast over a screen: it times out after `P_TOAST` (the clock toast never),
//! a short A or any B dismisses it and does nothing else (B long would open a memo), any other gesture acts, entering a
//! screen removes it, a newer one replaces an older one.

use super::navigation::collect;
use super::timesync::unset;
use super::*;
use crate::params::{P_SLEEP_LIST, P_TOAST};

/// The Memos screen of three memos with the `CannotPlay` toast shown at 4 000 ms (the store
/// could not open the memo B long asked for).
fn memos_with_toast() -> Rig {
    let mut rig = Rig::on_memos(3, 1_000);
    let fx = rig.hold(Button::B, 3_000);
    assert!(has(&fx, &Effect::Store(StoreCmd::OpenPlayback(id(3)))));
    rig.store(4_000, StoreEvent::PlaybackFailed);
    assert_eq!(rig.app.screen(), Screen::Memos);
    assert_eq!(rig.app.toast(), Some(&ToastKind::CannotPlay));
    rig
}

fn opens_a_memo(fx: &[Effect]) -> bool {
    fx.iter()
        .any(|e| matches!(e, Effect::Store(StoreCmd::OpenPlayback(_))))
}

#[test]
fn a_toast_shows_over_the_screen_with_a_full_countdown() {
    let rig = memos_with_toast();
    let ViewModel::Toast { under, toast } = rig.view() else {
        panic!("no toast: {:?}", rig.view());
    };
    assert!(matches!(*under, ViewModel::Memos(_)), "over the Memos");
    assert_eq!(toast.kind, ToastKind::CannotPlay);
    assert_eq!(toast.countdown, Some(5));
    assert_eq!(
        rig.app.timers.get(Timer::Toast),
        Some(at(4_000).saturating_add(P_TOAST))
    );
}

#[test]
fn the_countdown_loses_a_segment_every_fifth_of_p_toast_with_one_draw_each() {
    let mut rig = memos_with_toast();
    let countdown = |rig: &Rig| match rig.view() {
        ViewModel::Toast { toast, .. } => toast.countdown,
        other => panic!("no toast: {other:?}"),
    };
    for (k, left) in [(1, 4), (2, 3), (3, 2), (4, 1)] {
        let fx = collect(&mut rig, 4_000 + k * 1_000 - 1);
        assert_eq!(Rig::renders(&fx), 0, "nothing is drawn between the steps");
        let fx = collect(&mut rig, 4_000 + k * 1_000);
        assert_eq!(Rig::renders(&fx), 1, "one draw per step");
        assert_eq!(countdown(&rig), Some(left));
    }
    assert_eq!(
        rig.app.timers.get(Timer::ToastStep),
        None,
        "the last step is the end"
    );
    let fx = collect(&mut rig, 4_000 + P_TOAST.get());
    assert_eq!(Rig::renders(&fx), 1);
    assert_eq!(rig.app.toast(), None);
}

#[test]
fn a_dismissed_toast_leaves_no_step_behind_and_a_toast_without_timeout_has_none() {
    let mut rig = memos_with_toast();
    rig.short(Button::B, 4_500);
    assert_eq!(rig.app.timers.get(Timer::ToastStep), None);
    collect(&mut rig, 9_000);
    assert_eq!(rig.app.toast(), None);
    assert_eq!(rig.app.timers.get(Timer::ToastStep), None);

    let mut rig = Rig::new(unset(true));
    rig.start(0);
    assert_eq!(rig.app.timers.get(Timer::ToastStep), None);
}

#[test]
fn a_toast_goes_after_p_toast_with_one_draw() {
    let mut rig = memos_with_toast();
    let end = 4_000 + P_TOAST.get();
    collect(&mut rig, end - 1);
    assert_eq!(rig.app.toast(), Some(&ToastKind::CannotPlay));
    let fx = collect(&mut rig, end);
    assert_eq!(rig.app.toast(), None);
    assert_eq!(Rig::renders(&fx), 1, "the last segment goes with the toast");
    assert_eq!(rig.app.screen(), Screen::Memos);
    assert!(matches!(rig.view(), ViewModel::Memos(_)));
}

#[test]
fn the_setting_clock_toast_has_no_timeout() {
    let mut rig = Rig::new(unset(true));
    rig.start(0);
    assert_eq!(rig.app.timers.get(Timer::Toast), None);
    rig.advance_to(15_000);
    assert_eq!(rig.app.toast(), Some(&ToastKind::SettingClock));
}

#[test]
fn a_short_a_dismisses_the_toast_and_does_nothing_else() {
    let mut rig = memos_with_toast();
    let fx = rig.short(Button::A, 4_500);
    assert_eq!(rig.app.toast(), None);
    assert!(!opens_a_memo(&fx), "A short would open the memo: {fx:?}");
    assert_eq!(Rig::renders(&fx), 1);
    assert_eq!(rig.app.screen(), Screen::Memos);
    assert_eq!(rig.app.timers.get(Timer::Toast), None);
}

#[test]
fn a_b_short_dismisses_the_toast_without_moving_the_selection() {
    let mut rig = memos_with_toast();
    let fx = rig.short(Button::B, 4_500);
    assert_eq!(rig.app.toast(), None);
    assert_eq!(
        rig.selected(),
        Some(3),
        "B short would step to the next row"
    );
    assert_eq!(Rig::renders(&fx), 1);
}

#[test]
fn a_b_long_dismisses_the_toast_and_does_not_go_back() {
    let mut rig = memos_with_toast();
    rig.long(Button::B, 5_000);
    assert_eq!(rig.app.toast(), None);
    assert_eq!(rig.app.screen(), Screen::Memos, "BACK did not happen");
    assert_eq!(rig.app.path().depth(), 3);
}

#[test]
fn a_long_a_still_acts_and_the_new_screen_has_no_toast() {
    let mut rig = Rig::with_list(3, 1_000);
    let mut fx = Vec::new();
    rig.app.show_toast(rig.now, ToastKind::CannotPlay, &mut fx);
    let fx = rig.long(Button::A, 5_000);
    assert!(has(&fx, &Effect::Store(StoreCmd::BeginCapture)));
    assert_eq!(rig.app.screen(), Screen::RecStarting);
    assert_eq!(rig.app.toast(), None);
}

#[test]
fn a_long_a_still_acts_and_the_screen_it_goes_back_to_has_no_toast() {
    let mut rig = memos_with_toast();
    rig.long(Button::A, 5_000);
    assert_eq!(rig.app.screen(), Screen::Menu);
    assert_eq!(rig.app.toast(), None);
}

#[test]
fn a_chord_acts_and_entering_the_screen_before_removes_the_toast() {
    let mut rig = memos_with_toast();
    rig.chord_short(5_000);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.app.toast(), None);
    assert!(matches!(rig.view(), ViewModel::Home(_)));
}

#[test]
fn a_newer_toast_replaces_the_older_one_and_its_timeout() {
    let mut rig = memos_with_toast();
    rig.advance_to(6_500);
    let mut fx = Vec::new();
    rig.app.show_toast(rig.now, ToastKind::NoCard, &mut fx);
    assert_eq!(rig.app.toast(), Some(&ToastKind::NoCard));
    let shown = 6_500;
    assert_eq!(
        rig.app.timers.get(Timer::Toast),
        Some(at(shown).saturating_add(P_TOAST))
    );
    collect(&mut rig, 4_000 + P_TOAST.get() + 100);
    assert_eq!(
        rig.app.toast(),
        Some(&ToastKind::NoCard),
        "the first toast's timeout is gone"
    );
    collect(&mut rig, shown + P_TOAST.get());
    assert_eq!(rig.app.toast(), None);
}

#[test]
fn a_toast_does_not_move_the_sleep() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.store(2_000, StoreEvent::CardLost);
    rig.long(Button::A, 3_000);
    assert_eq!(rig.app.toast(), Some(&ToastKind::NoCard));
    let shown = 3_000 + crate::params::P_HOLD.get();
    let idle = at(shown).saturating_add(P_SLEEP_LIST);
    assert_eq!(rig.app.timers.get(Timer::Idle), Some(idle));
    collect(&mut rig, shown + P_TOAST.get());
    assert_eq!(rig.app.toast(), None);
    assert_eq!(rig.app.timers.get(Timer::Idle), Some(idle), "unchanged");
    let fx = collect(&mut rig, idle.get());
    assert!(has(&fx, &Effect::EnterDeepSleep(SleepReason::Idle)));
    assert_eq!(rig.app.screen(), Screen::Standby);
}

// --- the connectors' toast ---------------------------------------------------------------------------

mod synced {
    use super::*;
    use crate::connect::{ConnSettings, Epoch, Kind, Kinds, Slot};

    /// A device on the Memos screen with a Calendar and a Tasks connection of the given providers.
    fn connected(cal: Kind, tasks: Kind) -> Rig {
        connected_on(Rig::on_memos(3, 1_000), cal, tasks)
    }

    fn connected_on(mut rig: Rig, cal: Kind, tasks: Kind) -> Rig {
        let epoch = Epoch::new(7).unwrap();
        rig.app.set_connections([
            Some(ConnSettings::new(cal, epoch)),
            Some(ConnSettings::new(tasks, epoch)),
        ]);
        rig
    }

    fn raise(rig: &mut Rig, changes: [u32; 2]) -> Vec<Effect> {
        let mut fx = Vec::new();
        rig.app.synced_toast(changes, &mut fx);
        fx
    }

    #[test]
    fn the_screen_on_shows_one_toast_with_the_count_and_the_provider() {
        let mut rig = connected(Kind::CalDav, Kind::Google);
        let fx = raise(&mut rig, [0, 3]);
        assert_eq!(
            rig.app.toast(),
            Some(&ToastKind::Synced(3, Kinds::one(Kind::Google)))
        );
        assert_eq!(Rig::renders(&fx), 1);
        assert!(rig.app.timers.get(Timer::Toast).is_some(), "it times out");
    }

    #[test]
    fn one_sessions_reads_of_two_providers_make_one_toast() {
        let mut rig = connected(Kind::Google, Kind::Microsoft);
        raise(&mut rig, [2, 3]);
        assert_eq!(
            rig.app.toast(),
            Some(&ToastKind::Synced(
                5,
                Kinds::two(Kind::Google, Kind::Microsoft)
            ))
        );
        let mut rig = connected(Kind::CalDav, Kind::CalDav);
        raise(&mut rig, [1, 1]);
        assert_eq!(
            rig.app.toast(),
            Some(&ToastKind::Synced(2, Kinds::one(Kind::CalDav))),
            "a provider is named once"
        );
    }

    #[test]
    fn a_row_that_changed_nothing_is_not_named_and_no_change_is_no_toast() {
        let mut rig = connected(Kind::Google, Kind::Microsoft);
        raise(&mut rig, [4, 0]);
        assert_eq!(
            rig.app.toast(),
            Some(&ToastKind::Synced(4, Kinds::one(Kind::Google)))
        );
        let mut rig = connected(Kind::Google, Kind::Microsoft);
        let fx = raise(&mut rig, [0, 0]);
        assert_eq!(rig.app.toast(), None);
        assert_eq!(Rig::renders(&fx), 0);
    }

    #[test]
    fn asleep_nothing_is_shown_or_armed_and_no_wake_is_made() {
        let mut rig = connected_on(Rig::with_list(3, 1_000), Kind::CalDav, Kind::CalDav);
        rig.advance_to(1_100 + P_SLEEP_LIST.get());
        assert_eq!(rig.app.screen(), Screen::Standby);
        let before = rig.app.next_deadline();
        let fx = raise(&mut rig, [5, 5]);
        assert_eq!(rig.app.toast(), None, "nothing is shown while asleep");
        assert_eq!(Rig::renders(&fx), 0, "no frame for it");
        assert_eq!(rig.app.timers.get(Timer::Toast), None);
        assert_eq!(rig.app.next_deadline(), before, "no timer, no wake");
        assert!(!fx.iter().any(|e| matches!(e, Effect::SetAlarm(_))));
    }

    #[test]
    fn a_row_without_a_connection_is_never_named() {
        let mut rig = Rig::on_memos(3, 1_000);
        rig.app.set_connections([
            None,
            Some(ConnSettings::new(Kind::Google, Epoch::new(7).unwrap())),
        ]);
        raise(&mut rig, [9, 0]);
        assert_eq!(rig.app.toast(), None);
        raise(&mut rig, [9, 2]);
        assert_eq!(
            rig.app.toast(),
            Some(&ToastKind::Synced(11, Kinds::one(Kind::Google)))
        );
        let _ = Slot::Cal;
    }
}

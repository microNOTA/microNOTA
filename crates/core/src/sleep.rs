// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sleep policy of the device.
//!
//! Everything the application and the executor need to know about sleeping is here:
//!
//! - **When** the device may sleep: after the stored `SLEEP` time on every navigation screen and
//!   after `P_SLEEP_PAUSED` on a paused memo detail (the audio is stopped first). Never during a
//!   capture, while audio plays, with a dialog or a sync open, never in the middle of a
//!   transition, and never while web mode runs.
//! - **What** the sleep looks like: the Standby frame is drawn before the device goes to sleep, so
//!   the image that stays on the powerless display says the device is asleep; a
//!   press during the sequence cancels it, because the device was awake after all.
//! - **How** the sequence runs: [`SEQUENCE`] names the steps in order.
//! - **Who** wakes the device: button A, and only that one. A sleep that is
//!   refused because the button is held is tried again after [`retry_period`].
//!
//! The policy reads the screen on show (`nav::Screen`) in [`idle_period`].

use crate::gesture::Button;
use crate::nav::Screen;
use crate::params::{K_SLEEP_RETRY, P_SLEEP_LIST, P_SLEEP_PAUSED};
use crate::time::Millis;
use crate::view::PlayState;

/// Why the device goes to sleep (the executor logs it and picks the path).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepReason {
    /// The idle time ran out.
    Idle,
    /// A recording ended because the battery is low.
    BatteryLow,
    /// The board lacks the memory this firmware needs.
    Unsupported,
    /// The hello screen is on the panel: nothing more is drawn, and the wake
    /// gate is told to sleep again on a lone press.
    Hello,
    /// The clock's alarm woke the device before any reminder was due (a reminder beyond
    /// `K_ALARM_REACH`): the alarm is set again and no frame is drawn.
    Rearm,
    /// The wait of the device lock is on the panel: nothing more is drawn and no timer is set; a button wake shows it again.
    Locked,
}

/// The only button that wakes the device from deep sleep.
pub const WAKE_BUTTON: Button = Button::A;

/// The idle time after which the device sleeps on this screen: `list` (the stored `SLEEP` time)
/// on a navigation screen and on a stopped memo detail, `P_SLEEP_PAUSED` on a paused one. `None`
/// on a screen that never sleeps: a capture, a playback, a dialog, a sync, a transition, a web
/// screen, Standby itself, and on every screen while web mode runs (`web_on`).
pub fn idle_period(screen: &Screen, play: PlayState, list: Millis, web_on: bool) -> Option<Millis> {
    if web_on {
        return None;
    }
    match screen {
        // an unanswered reminder stays `P_SLEEP_LIST`, whatever `SLEEP` says
        Screen::Reminder { .. } => Some(P_SLEEP_LIST),
        Screen::MemoDetail | Screen::Question(_) => match play {
            PlayState::Stopped => Some(list),
            PlayState::Paused => Some(P_SLEEP_PAUSED),
            PlayState::Playing => None,
        },
        Screen::Home
        | Screen::Menu
        | Screen::Memos
        | Screen::Tasks
        | Screen::Calendar
        | Screen::Projects
        | Screen::Questions
        | Screen::Event(_)
        | Screen::ProjectTasks(_)
        | Screen::Settings(_)
        | Screen::Tutorial
        | Screen::Sending
        | Screen::CardNotReadable
        | Screen::Lock
        | Screen::Locked
        | Screen::Costs => Some(list),
        _ => None,
    }
}

/// Whether the device may fall asleep on this screen at all.
pub fn may_sleep(screen: &Screen, play: PlayState, list: Millis, web_on: bool) -> bool {
    idle_period(screen, play, list, web_on).is_some()
}

/// The delay before the next attempt when the sleep was refused because the wake button was
/// held.
pub fn retry_period() -> Millis {
    K_SLEEP_RETRY
}

/// One step of the sleep sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The wake button is read: while it is held the device stays awake and tries again later.
    CheckWakeButton,
    /// The Standby scene is drawn with a full refresh (the application asked for the frame).
    StandbyFrame,
    /// The card is unmounted (flushed, host deinitialized).
    UnmountCard,
    /// The audio output is closed and the amplifier is off.
    VerifyAudioClosed,
    /// The pins are parked and the rails are held as the board needs.
    ParkPins,
    /// The wake source is armed (button A, GPIO18).
    EnableWake,
    /// The wake button is read once more: a press that came late aborts the sleep.
    FinalGuard,
    /// The chip goes to deep sleep.
    DeepSleep,
}

/// The steps of the sleep sequence, in the order the executor runs them.
pub const SEQUENCE: [Step; 8] = [
    Step::CheckWakeButton,
    Step::StandbyFrame,
    Step::UnmountCard,
    Step::VerifyAudioClosed,
    Step::ParkPins,
    Step::EnableWake,
    Step::FinalGuard,
    Step::DeepSleep,
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agenda::model::{EventId, ProjectId, QuestionId};
    use crate::nav::{DialogKind, Place};
    use crate::view::SetupPage;
    use crate::web::HotspotReason;

    fn question() -> Screen {
        Screen::Question(QuestionId::new(1).expect("an id"))
    }

    const NAVIGATION: [Screen; 9] = [
        Screen::Home,
        Screen::Menu,
        Screen::Memos,
        Screen::Tasks,
        Screen::Calendar,
        Screen::Projects,
        Screen::Questions,
        Screen::SETTINGS,
        Screen::Tutorial,
    ];

    /// Every screen of the application.
    fn all_screens() -> Vec<Screen> {
        let mut all = NAVIGATION.to_vec();
        all.extend([
            Screen::Event(EventId::new(1).expect("an id")),
            Screen::ProjectTasks(ProjectId::INBOX),
            Screen::Boot,
            Screen::TimeSync,
            Screen::MemoDetail,
            question(),
            Screen::RecStarting,
            Screen::Recording,
            Screen::Stopping,
            Screen::PlayStarting,
            Screen::Deleting,
            Screen::Dialog {
                kind: DialogKind::Delete,
                under: Box::new(Place::new(Screen::Memos)),
            },
            Screen::Setup {
                kind: HotspotReason::Setup,
                page: SetupPage::Join,
            },
            Screen::Joining,
            Screen::WebReady,
            Screen::Standby,
            Screen::Hello,
            Screen::Unsupported,
        ]);
        all
    }

    fn idle(screen: &Screen, play: PlayState) -> Option<Millis> {
        idle_period(screen, play, P_SLEEP_LIST, false)
    }

    #[test]
    fn every_navigation_screen_sleeps_after_the_stored_time() {
        for screen in &NAVIGATION {
            assert_eq!(idle(screen, PlayState::Stopped), Some(P_SLEEP_LIST));
            let ten = Millis::from_secs(10);
            assert_eq!(
                idle_period(screen, PlayState::Stopped, ten, false),
                Some(ten),
                "{screen:?} follows the SLEEP setting"
            );
        }
    }

    #[test]
    fn a_memo_detail_sleeps_by_its_playback_state() {
        assert_eq!(
            idle(&Screen::MemoDetail, PlayState::Stopped),
            Some(P_SLEEP_LIST)
        );
        assert_eq!(
            idle(&Screen::MemoDetail, PlayState::Paused),
            Some(P_SLEEP_PAUSED)
        );
        assert_eq!(idle(&Screen::MemoDetail, PlayState::Playing), None);
    }

    #[test]
    fn a_question_sleeps_by_the_state_of_its_answer_s_playback_and_a_detail_screen_by_the_list_time(
    ) {
        assert_eq!(idle(&question(), PlayState::Stopped), Some(P_SLEEP_LIST));
        assert_eq!(idle(&question(), PlayState::Paused), Some(P_SLEEP_PAUSED));
        assert_eq!(idle(&question(), PlayState::Playing), None);
        for screen in [
            Screen::Event(EventId::new(1).expect("an id")),
            Screen::ProjectTasks(ProjectId::INBOX),
        ] {
            assert_eq!(idle(&screen, PlayState::Stopped), Some(P_SLEEP_LIST));
        }
    }

    #[test]
    fn nothing_else_sleeps() {
        for screen in all_screens() {
            let sleeps = NAVIGATION.contains(&screen)
                || matches!(
                    screen,
                    Screen::MemoDetail
                        | Screen::Question(_)
                        | Screen::Event(_)
                        | Screen::ProjectTasks(_)
                );
            if sleeps {
                continue;
            }
            for play in [PlayState::Stopped, PlayState::Paused, PlayState::Playing] {
                assert_eq!(idle(&screen, play), None, "{screen:?} never sleeps");
                assert!(!may_sleep(&screen, play, P_SLEEP_LIST, false), "{screen:?}");
            }
        }
    }

    #[test]
    fn an_unanswered_reminder_sleeps_after_the_list_time_whatever_sleep_says() {
        for event in [false, true] {
            let screen = Screen::Reminder { event };
            for stored in [Millis::from_secs(10), Millis::from_secs(120)] {
                assert_eq!(
                    idle_period(&screen, PlayState::Stopped, stored, false),
                    Some(P_SLEEP_LIST)
                );
            }
            assert_eq!(
                idle_period(&screen, PlayState::Stopped, P_SLEEP_LIST, true),
                None
            );
        }
    }

    #[test]
    fn nothing_sleeps_while_web_mode_runs() {
        for screen in all_screens() {
            for play in [PlayState::Stopped, PlayState::Paused, PlayState::Playing] {
                assert_eq!(
                    idle_period(&screen, play, P_SLEEP_LIST, true),
                    None,
                    "{screen:?}"
                );
            }
        }
    }

    #[test]
    fn a_refused_sleep_is_tried_again_after_the_retry_period() {
        assert_eq!(retry_period(), K_SLEEP_RETRY);
    }

    #[test]
    fn only_button_a_wakes_the_device() {
        assert_eq!(WAKE_BUTTON, Button::A);
    }

    #[test]
    fn the_sleep_sequence_checks_the_button_first_and_the_guard_comes_last() {
        assert_eq!(SEQUENCE.first(), Some(&Step::CheckWakeButton));
        assert_eq!(SEQUENCE.last(), Some(&Step::DeepSleep));
        let guard = SEQUENCE
            .iter()
            .position(|s| *s == Step::FinalGuard)
            .expect("the guard is part of the sequence");
        let sleep = SEQUENCE
            .iter()
            .position(|s| *s == Step::DeepSleep)
            .expect("the sleep is the last step");
        assert!(guard < sleep, "the guard runs before the chip sleeps");
        let frame = SEQUENCE
            .iter()
            .position(|s| *s == Step::StandbyFrame)
            .expect("the standby frame is part of the sequence");
        assert!(frame < sleep, "the frame is drawn before the chip sleeps");
    }
}

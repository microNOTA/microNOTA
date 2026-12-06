// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! When the USB drive ends: the rule that turns the bus's signals into one end, an eject or a pulled cable.
//!
//! The board has no VBUS sense, so a pulled cable shows only as the bus going quiet (a suspend, or a detach after a reset):
//! a quiet bus held for [`GONE_AFTER`] ends the drive, a resume or a new enumeration within it cancels. An eject ends it after
//! [`EJECT_GRACE`], so the computer has seen "medium not present" first. A drive the computer never enumerates ends after
//! [`ENUMERATE_WITHIN`]. The rule owns no timer: it says what to arm and what ended, the platform keeps one one-shot timer.

use core::time::Duration;

/// A quiet bus this long is a pulled cable (measured: a suspend held 1 s ended the spike's drive on a pull).
pub const GONE_AFTER: Duration = Duration::from_millis(1000);
/// From the eject command to the end: the computer has been told the medium is gone.
pub const EJECT_GRACE: Duration = Duration::from_millis(500);
/// From the start to the first enumeration, or the drive was never seen (the cable was pulled as it started).
pub const ENUMERATE_WITHIN: Duration = Duration::from_secs(5);

/// What the bus and the SCSI layer told the drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// The host configured the device.
    Attached,
    /// The bus was reset or the device unconfigured.
    Detached,
    Suspended,
    Resumed,
    /// START STOP UNIT with the eject bit.
    Ejected,
}

/// Why the drive ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Ejected,
    Unplugged,
}

/// What the platform does with its one timer after a signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timer {
    Keep,
    /// (Re)start it, once, for this long.
    Arm(Duration),
    Disarm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    NotEnumerated,
    Quiet,
    Eject,
}

/// The end rule of one run of the drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndRule {
    pending: Option<Pending>,
    ended: bool,
}

impl Default for EndRule {
    fn default() -> Self {
        EndRule::new()
    }
}

impl EndRule {
    pub const fn new() -> EndRule {
        EndRule {
            pending: None,
            ended: false,
        }
    }

    /// The drive started: waits for the host's enumeration.
    pub fn start(&mut self) -> Timer {
        *self = EndRule::new();
        self.pending = Some(Pending::NotEnumerated);
        Timer::Arm(ENUMERATE_WITHIN)
    }

    pub fn signal(&mut self, signal: Signal) -> Timer {
        if self.ended {
            return Timer::Keep;
        }
        match (signal, self.pending) {
            (Signal::Ejected, _) => {
                self.pending = Some(Pending::Eject);
                Timer::Arm(EJECT_GRACE)
            }
            (_, Some(Pending::Eject)) => Timer::Keep,
            (Signal::Attached, Some(_)) | (Signal::Resumed, Some(Pending::Quiet)) => {
                self.pending = None;
                Timer::Disarm
            }
            (Signal::Suspended | Signal::Detached, Some(Pending::Quiet)) => Timer::Keep,
            (Signal::Suspended | Signal::Detached, _) => {
                self.pending = Some(Pending::Quiet);
                Timer::Arm(GONE_AFTER)
            }
            _ => Timer::Keep,
        }
    }

    /// The timer fired: the end, if the state it was armed for still holds (a resume that raced it leaves nothing pending).
    pub fn expired(&mut self) -> Option<End> {
        if self.ended {
            return None;
        }
        let end = match self.pending.take()? {
            Pending::Eject => End::Ejected,
            Pending::NotEnumerated | Pending::Quiet => End::Unplugged,
        };
        self.ended = true;
        Some(end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running() -> EndRule {
        let mut rule = EndRule::new();
        assert_eq!(rule.start(), Timer::Arm(ENUMERATE_WITHIN));
        assert_eq!(rule.signal(Signal::Attached), Timer::Disarm);
        rule
    }

    #[test]
    fn a_drive_never_enumerated_ends_as_unplugged() {
        let mut rule = EndRule::new();
        rule.start();
        assert_eq!(rule.expired(), Some(End::Unplugged));
    }

    #[test]
    fn a_quiet_bus_held_ends_it_as_unplugged() {
        let mut rule = running();
        assert_eq!(rule.signal(Signal::Suspended), Timer::Arm(GONE_AFTER));
        assert_eq!(rule.expired(), Some(End::Unplugged));
    }

    #[test]
    fn a_resume_cancels_a_suspend_and_a_late_timer_ends_nothing() {
        let mut rule = running();
        rule.signal(Signal::Suspended);
        assert_eq!(rule.signal(Signal::Resumed), Timer::Disarm);
        assert_eq!(rule.expired(), None);
        assert_eq!(rule.signal(Signal::Suspended), Timer::Arm(GONE_AFTER));
    }

    #[test]
    fn a_bus_reset_followed_by_enumeration_keeps_the_drive() {
        let mut rule = running();
        assert_eq!(rule.signal(Signal::Detached), Timer::Arm(GONE_AFTER));
        assert_eq!(rule.signal(Signal::Attached), Timer::Disarm);
        assert_eq!(rule.expired(), None);
    }

    #[test]
    fn a_second_quiet_signal_does_not_restart_the_timer() {
        let mut rule = running();
        rule.signal(Signal::Suspended);
        assert_eq!(rule.signal(Signal::Detached), Timer::Keep);
    }

    #[test]
    fn an_eject_ends_as_ejected_even_when_the_bus_then_goes_quiet() {
        let mut rule = running();
        assert_eq!(rule.signal(Signal::Ejected), Timer::Arm(EJECT_GRACE));
        assert_eq!(rule.signal(Signal::Suspended), Timer::Keep);
        assert_eq!(rule.signal(Signal::Resumed), Timer::Keep);
        assert_eq!(rule.expired(), Some(End::Ejected));
    }

    #[test]
    fn an_eject_during_a_quiet_spell_takes_over_the_timer() {
        let mut rule = running();
        rule.signal(Signal::Suspended);
        assert_eq!(rule.signal(Signal::Ejected), Timer::Arm(EJECT_GRACE));
        assert_eq!(rule.expired(), Some(End::Ejected));
    }

    #[test]
    fn it_ends_once() {
        let mut rule = running();
        rule.signal(Signal::Ejected);
        assert_eq!(rule.expired(), Some(End::Ejected));
        assert_eq!(rule.expired(), None);
        assert_eq!(rule.signal(Signal::Suspended), Timer::Keep);
        assert_eq!(rule.expired(), None);
    }

    #[test]
    fn start_forgets_an_earlier_run() {
        let mut rule = running();
        rule.signal(Signal::Ejected);
        rule.expired();
        assert_eq!(rule.start(), Timer::Arm(ENUMERATE_WITHIN));
        assert_eq!(rule.expired(), Some(End::Unplugged));
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Why the processor started: the decision from what the platform read
//! out of the reset and sleep hardware.

use crate::ports::WakeReason;

/// The chip's own reset reason, as the platform reads it (ESP-IDF `esp_reset_reason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetKind {
    PowerOn,
    /// The reset pin, for example the board's reset key.
    External,
    /// A reset requested over the USB serial/JTAG port, as the flashing tool does.
    Usb,
    DeepSleep,
    /// `esp_restart`, called by the firmware itself.
    Software,
    Panic,
    Watchdog,
    Brownout,
    Unknown,
}

/// What ended a deep sleep, if anything did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepWakeSource {
    /// No deep-sleep wake (or no wake source recorded).
    None,
    /// Button A, the only source armed in release builds.
    ButtonA,
    /// The debug standby timer.
    Timer,
    /// The clock's alarm line (INT) alone, armed for a reminder. A wake with
    /// button A down as well counts as `ButtonA`: the alarm flag stays set for the app to find.
    Alarm,
    /// Any source we never arm.
    Other,
}

/// The wake reason of this boot.
///
/// A power-up, an external or USB reset count as a cold start: somebody started the device and
/// nothing failed. A deep-sleep wake is what its source says; a source we never armed, a software
/// restart, a panic, a watchdog, a brown-out and an unknown reason all count as `Reset`.
pub const fn classify_wake(reset: ResetKind, source: SleepWakeSource) -> WakeReason {
    match (reset, source) {
        (ResetKind::PowerOn | ResetKind::External | ResetKind::Usb, _) => WakeReason::PowerOn,
        (ResetKind::DeepSleep, SleepWakeSource::ButtonA) => WakeReason::ButtonA,
        (ResetKind::DeepSleep, SleepWakeSource::Timer) => WakeReason::Timer,
        (ResetKind::DeepSleep, SleepWakeSource::Alarm) => WakeReason::Alarm,
        _ => WakeReason::Reset,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ResetKind::*;
    use SleepWakeSource as Src;

    const ALL_RESETS: [ResetKind; 9] = [
        PowerOn, External, Usb, DeepSleep, Software, Panic, Watchdog, Brownout, Unknown,
    ];
    const ALL_SOURCES: [SleepWakeSource; 5] =
        [Src::None, Src::ButtonA, Src::Timer, Src::Alarm, Src::Other];

    #[test]
    fn a_deep_sleep_wake_is_what_its_source_says() {
        assert_eq!(classify_wake(DeepSleep, Src::ButtonA), WakeReason::ButtonA);
        assert_eq!(classify_wake(DeepSleep, Src::Timer), WakeReason::Timer);
        assert_eq!(classify_wake(DeepSleep, Src::Alarm), WakeReason::Alarm);
    }

    #[test]
    fn a_deep_sleep_wake_from_an_unarmed_source_is_unexpected() {
        assert_eq!(classify_wake(DeepSleep, Src::Other), WakeReason::Reset);
        assert_eq!(classify_wake(DeepSleep, Src::None), WakeReason::Reset);
    }

    #[test]
    fn user_started_boots_are_cold_starts_whatever_the_sleep_register_says() {
        for reset in [PowerOn, External, Usb] {
            for source in ALL_SOURCES {
                assert_eq!(
                    classify_wake(reset, source),
                    WakeReason::PowerOn,
                    "{reset:?} {source:?}"
                );
            }
        }
    }

    #[test]
    fn crashes_and_restarts_are_resets_whatever_the_sleep_register_says() {
        for reset in [Software, Panic, Watchdog, Brownout, Unknown] {
            for source in ALL_SOURCES {
                assert_eq!(
                    classify_wake(reset, source),
                    WakeReason::Reset,
                    "{reset:?} {source:?}"
                );
            }
        }
    }

    #[test]
    fn only_a_deep_sleep_reset_can_be_a_button_timer_or_alarm_wake() {
        for reset in ALL_RESETS {
            for source in ALL_SOURCES {
                let reason = classify_wake(reset, source);
                if matches!(
                    reason,
                    WakeReason::ButtonA | WakeReason::Timer | WakeReason::Alarm
                ) {
                    assert_eq!(reset, DeepSleep);
                }
            }
        }
    }

    #[test]
    fn a_timer_wake_is_never_a_button_wake() {
        // The field-test build's standby timer is not a press (the stale rule
        // reads `ButtonA` only), whatever the reset says
        for reset in ALL_RESETS {
            for source in ALL_SOURCES {
                let reason = classify_wake(reset, source);
                if source == Src::Timer {
                    assert_ne!(reason, WakeReason::ButtonA, "{reset:?}");
                }
                if reason == WakeReason::ButtonA {
                    assert_eq!((reset, source), (DeepSleep, Src::ButtonA));
                }
            }
        }
        assert_eq!(classify_wake(DeepSleep, Src::Timer), WakeReason::Timer);
    }
}

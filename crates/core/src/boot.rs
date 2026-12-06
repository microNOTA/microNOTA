// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The clock branch of the boot sequence.
//!
//! One function decides what a boot does about the time: read the clock chip, and only if it is
//! not usable look at the saved network and the cool-down gate and, if both allow, run the time
//! sync (`resolve_clock`; the product defers the run to the application with `check_clock`). The
//! product `main` and the device checks call the same code; the returned
//! [`ClockReport`] says what was decided and why, so the device run can be judged from a log.
//! Nothing here touches a bus or the radio: they arrive through the ports.
//!
//! It also holds the pure part of the reset (`ResetScope`, [`reset_plan`]) and the wake gate's decision ([`wake_gate`]): the pure part of what
//! the firmware does with the two buttons right after a deep-sleep wake, before any thread exists.

use std::fmt;

use crate::app::Wake;
use crate::gesture::Level;
use crate::params::P_TIMESYNC_TIMEOUT;
use crate::ports::{
    Clock, Rtc, RtcError, RtcReading, Settings, SettingsError, TimeSync, TimeSyncError,
};
use crate::time::{ClockState, Millis, UnixSecs};
use crate::timesync::{cooldown_secs, may_attempt};

/// What the wake gate does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// B is down: a short chord, boot normally and show Home.
    Chord,
    /// A has been held to `P_HOLD` alone: boot straight into a capture.
    Record,
    /// A lone short press: go back to deep sleep, no card, no panel, no thread.
    SleepAgain,
    /// A is still down and `P_HOLD` has not passed: read again after `K_WAKE_POLL`.
    Wait,
}

/// The wake gate's decision for the levels read `uptime` after A's edge. `b` is the level read
/// once at the gate's start (a button pressed later than that is no part of the wake gesture);
/// `a` is read again at every poll.
///
/// The chip wakes on A, so A's press is given: the wake is a chord when B is down too, even if A
/// was already let go (the user's short chord ended within the boot time). With B up, A held to
/// `hold` is the recording gesture; an A that came up before is a pocket press.
///
/// `hello`: the hello screen is on the panel (the RTC flag `HELLO`). Only
/// the chord boots; the recording gesture is a pocket press too and no capture starts. The
/// panel keeps the screen through sleep, so nothing is drawn.
pub fn wake_gate(a: Level, b: Level, uptime: Millis, hold: Millis, hello: bool) -> Decision {
    match (a, b) {
        (_, Level::Pressed) => Decision::Chord,
        (Level::Released, Level::Released) => Decision::SleepAgain,
        (Level::Pressed, Level::Released) if uptime >= hold && hello => Decision::SleepAgain,
        (Level::Pressed, Level::Released) if uptime >= hold => Decision::Record,
        (Level::Pressed, Level::Released) => Decision::Wait,
    }
}

/// How a chord wake starts: as the hello screen's start when the screen was on the panel,
/// else as a chord (Home).
pub const fn chord_wake(hello: bool) -> Wake {
    if hello {
        Wake::Hello
    } else {
        Wake::Chord
    }
}

/// How far a reset goes: what the user chose in the second question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetScope {
    /// The settings, the networks, the key, the clock and the crash dump; the card is kept.
    Device,
    /// The same, and everything on the card.
    DeviceAndCard,
    /// The page password and the API tokens only: done at once, with no
    /// request in the settings storage and no restart, so no boot ever reads this scope.
    Password,
    /// Not an erase: the restart into the ROM's download mode. It shares
    /// the question's screen with the resets, writes no request and no boot reads this scope.
    Download,
}

impl ResetScope {
    /// The value of the `rst` entry of the settings storage.
    pub const fn code(self) -> u8 {
        match self {
            ResetScope::Device => 1,
            ResetScope::DeviceAndCard => 2,
            ResetScope::Password => 3,
            ResetScope::Download => 4,
        }
    }

    /// Whether the scope ends in a restart that erases at the next boot (the request is stored).
    pub const fn restarts(self) -> bool {
        matches!(self, ResetScope::Device | ResetScope::DeviceAndCard)
    }
}

/// One step of the reset a boot runs before any thread starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetStep {
    /// The `RESETTING` screen, one full refresh.
    ShowScreen,
    /// The card's key is destroyed in the settings (only with the card), **before** the card is touched: a cut after it
    /// leaves a card nobody can read, never a key without its card's wipe. No key is not an error.
    DestroyCardKey,
    /// Everything on the card (only when the user chose it; no card = skipped): a plain card's files are deleted, a card with the device's
    /// header is erased with its own command and formatted plain, a card the device cannot read is left alone (`cardcrypt::wipe_of`).
    WipeCard,
    /// The crash dump partition (it can hold memory with the key).
    EraseCoreDump,
    /// The clock chip's time and alarm and the RTC memory values.
    ClearClock,
    /// The settings storage, `rst` with it: always **last**, so a cut anywhere before it leaves
    /// the request in place and the next boot repeats the plan.
    EraseSettings,
}

/// How a software restart began: the restart that ends the
/// reset boot is the start of a new device, so it counts as a power-on (the tutorial first, setup
/// mode with no network), which the chip's reset reason cannot say. Any other software restart is
/// a `Reset`. `after_reset` is the marker the reset boot left.
pub fn wake_of_restart(after_reset: bool) -> Wake {
    if after_reset {
        Wake::PowerOn
    } else {
        Wake::Reset
    }
}

/// The steps a boot runs for the stored `rst` value, in their order; empty when there is no
/// request. A value that is not a known code is read as the device-only reset, so a reset that
/// was started is finished.
pub fn reset_plan(rst: Option<u8>) -> Vec<ResetStep> {
    let Some(code) = rst else {
        return Vec::new();
    };
    let mut steps = vec![ResetStep::ShowScreen];
    if code == ResetScope::DeviceAndCard.code() {
        steps.extend([ResetStep::DestroyCardKey, ResetStep::WipeCard]);
    }
    steps.extend([
        ResetStep::EraseCoreDump,
        ResetStep::ClearClock,
        ResetStep::EraseSettings,
    ]);
    steps
}

/// How long a first clock read that fails on the bus is retried before the clock counts as
/// unreadable (a chip that holds SDA frees itself after seconds).
pub const FIRST_READ_BUDGET: Millis = Millis::new(3_000);

/// Pause between two of those retries.
pub const FIRST_READ_PAUSE: Millis = Millis::new(100);

/// The time the boot code lives on: the monotonic clock, the uptime that the cool-down is
/// measured in, and a pause.
pub trait BootTime: Clock {
    /// Seconds the system has been up, counting through deep sleep.
    fn uptime_secs(&self) -> u64;

    fn pause(&self, duration: Millis);
}

/// What the boot decided about the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockDecision {
    /// The chip held a plausible time; the caller sets the system time from it. No radio code ran.
    Set(UnixSecs),
    /// The clock is not set and a sync is allowed, but this boot did not run it: the application
    /// runs it after it has shown the "setting the clock" screen ([`check_clock`]).
    SyncDue,
    /// The clock is not set and no home network is saved.
    SkippedNoNetwork,
    /// The clock is not set and the last attempt failed less than `P_TIMESYNC_COOLDOWN` ago.
    SkippedCooldown { last_failure_s: u64, now_s: u64 },
    /// The time came from the network and is in the chip (the system time was set by the sync).
    Synced(UnixSecs),
    /// The attempt failed; the clock stays not set. The failure time was stored, except when only
    /// the chip write failed (`TimeSyncError::Rtc`): then the next boot tries again.
    SyncFailed(TimeSyncError),
}

impl ClockDecision {
    pub const fn state(&self) -> ClockState {
        match self {
            ClockDecision::Set(_) | ClockDecision::Synced(_) => ClockState::Set,
            _ => ClockState::NotSet,
        }
    }

    /// Whether the radio code was started.
    pub const fn ran_sync(&self) -> bool {
        matches!(
            self,
            ClockDecision::Synced(_) | ClockDecision::SyncFailed(_)
        )
    }

    /// The time the clock now holds, if it is set.
    pub const fn utc(&self) -> Option<UnixSecs> {
        match self {
            ClockDecision::Set(t) | ClockDecision::Synced(t) => Some(*t),
            _ => None,
        }
    }
}

impl fmt::Display for ClockDecision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClockDecision::Set(_) => f.write_str("clock set"),
            ClockDecision::SyncDue => f.write_str("clock not set, time sync due"),
            ClockDecision::SkippedNoNetwork => {
                f.write_str("clock not set, time sync skipped: no network saved")
            }
            ClockDecision::SkippedCooldown {
                last_failure_s,
                now_s,
            } => write!(
                f,
                "clock not set, time sync skipped: cool-down (last failure at {last_failure_s} s, now {now_s} s, cool-down {} s)",
                cooldown_secs()
            ),
            ClockDecision::Synced(_) => f.write_str("clock set, time synced"),
            ClockDecision::SyncFailed(e) => {
                write!(f, "clock not set, time sync failed: {e}")
            }
        }
    }
}

/// Everything the clock branch saw and did, for the boot log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockReport {
    /// What the last read of the clock chip returned.
    pub read: Result<RtcReading, RtcError>,
    pub read_attempts: u32,
    /// Time spent pausing between failed first reads.
    pub read_wait: Millis,
    /// The stored failure time the gate looked at (`None`: nothing stored or unreadable).
    pub stored_failure: Option<u64>,
    pub settings_error: Option<SettingsError>,
    /// Uptime in seconds when the gate was consulted (zero when it was not).
    pub gate_uptime_s: u64,
    /// How long `TimeSync::run` and the chip write took, if the sync ran.
    pub sync_time: Option<Millis>,
    /// The failure time written after a failed attempt (or why it could not be).
    pub failure_stored: Option<Result<u64, SettingsError>>,
    pub decision: ClockDecision,
}

/// The caller sets the system time and the time zone from the result:
/// [`ClockDecision::Set`] carries the chip's time; after [`ClockDecision::Synced`] the sync has
/// already set the system time.
pub fn resolve_clock<R, S, T, B>(
    rtc: &mut R,
    settings: &mut S,
    sync: &mut T,
    time: &B,
    has_network: bool,
) -> ClockReport
where
    R: Rtc,
    S: Settings,
    T: TimeSync,
    B: BootTime,
{
    let mut report = check_clock(rtc, settings, time, has_network);
    if report.decision == ClockDecision::SyncDue {
        run_sync(&mut report, rtc, settings, sync, time);
    }
    report
}

/// The same decision without running the sync: a sync that is allowed gives
/// [`ClockDecision::SyncDue`]. The firmware uses this one, so that the application can show the
/// "setting the clock" screen before the radio starts; the application then answers
/// the outcome itself (`Event::Net(NetEvent::Sync)`, `Effect::RecordSyncFailure`).
pub fn check_clock<R, S, B>(
    rtc: &mut R,
    settings: &mut S,
    time: &B,
    has_network: bool,
) -> ClockReport
where
    R: Rtc,
    S: Settings,
    B: BootTime,
{
    let (read, read_attempts, read_wait) = read_first(rtc, time);
    let mut report = ClockReport {
        read,
        read_attempts,
        read_wait,
        stored_failure: None,
        settings_error: None,
        gate_uptime_s: 0,
        sync_time: None,
        failure_stored: None,
        decision: ClockDecision::SkippedNoNetwork,
    };
    if let Ok(RtcReading::Valid(utc)) = report.read {
        report.decision = ClockDecision::Set(utc);
        return report;
    }
    if !has_network {
        return report;
    }
    report.gate_uptime_s = time.uptime_secs();
    match settings.last_sync_failure() {
        Ok(stored) => report.stored_failure = stored,
        Err(e) => report.settings_error = Some(e),
    }
    if !may_attempt(report.gate_uptime_s, report.stored_failure, cooldown_secs()) {
        report.decision = ClockDecision::SkippedCooldown {
            last_failure_s: report.stored_failure.unwrap_or(0),
            now_s: report.gate_uptime_s,
        };
        return report;
    }
    report.decision = ClockDecision::SyncDue;
    report
}

/// The first read, retried while the bus fails (never for `Stopped`/`Implausible`: those are
/// answers, not failures).
fn read_first<R: Rtc, B: BootTime>(
    rtc: &mut R,
    time: &B,
) -> (Result<RtcReading, RtcError>, u32, Millis) {
    let started = time.now();
    let mut attempts = 0;
    loop {
        attempts += 1;
        let read = rtc.read();
        let waited = time.now().saturating_since(started);
        if matches!(read, Err(RtcError::Bus)) && waited < FIRST_READ_BUDGET {
            time.pause(FIRST_READ_PAUSE);
            continue;
        }
        return (read, attempts, waited);
    }
}

fn run_sync<R, S, T, B>(
    report: &mut ClockReport,
    rtc: &mut R,
    settings: &mut S,
    sync: &mut T,
    time: &B,
) where
    R: Rtc,
    S: Settings,
    T: TimeSync,
    B: BootTime,
{
    let started = time.now();
    let outcome = sync
        .run(started.saturating_add(P_TIMESYNC_TIMEOUT))
        .and_then(|utc| {
            rtc.write_utc(utc)
                .map(|()| utc)
                .map_err(|_| TimeSyncError::Rtc)
        });
    report.sync_time = Some(time.now().saturating_since(started));
    report.decision = match outcome {
        Ok(utc) => ClockDecision::Synced(utc),
        // The network worked; only the chip could not take the time. That says nothing about
        // Wi-Fi, so it starts no cool-down and the next boot tries again (user's decision).
        Err(TimeSyncError::Rtc) => ClockDecision::SyncFailed(TimeSyncError::Rtc),
        Err(e) => {
            let now_s = time.uptime_secs();
            report.failure_stored = Some(settings.set_last_sync_failure(now_s).map(|()| now_s));
            ClockDecision::SyncFailed(e)
        }
    };
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    #[test]
    fn the_restart_that_ends_a_reset_is_a_power_on_and_any_other_is_a_reset() {
        assert_eq!(wake_of_restart(true), Wake::PowerOn);
        assert_eq!(wake_of_restart(false), Wake::Reset);
    }

    #[test]
    fn the_reset_plan_follows_the_stored_request_and_ends_with_the_settings() {
        use super::ResetStep::*;
        assert_eq!(reset_plan(None), []);
        assert_eq!(
            reset_plan(Some(ResetScope::Device.code())),
            [ShowScreen, EraseCoreDump, ClearClock, EraseSettings]
        );
        assert_eq!(
            reset_plan(Some(ResetScope::DeviceAndCard.code())),
            [
                ShowScreen,
                DestroyCardKey,
                WipeCard,
                EraseCoreDump,
                ClearClock,
                EraseSettings
            ]
        );
        // a value nobody writes still finishes a started reset, and never wipes the card
        for odd in [0, 3, 255] {
            assert_eq!(reset_plan(Some(odd)), reset_plan(Some(1)), "{odd}");
        }
        for rst in [1, 2, 9] {
            assert_eq!(reset_plan(Some(rst)).last(), Some(&EraseSettings));
        }
    }

    use super::*;
    use crate::settings::{Networks, ZoneName};

    const UTC: UnixSecs = UnixSecs::new(1_800_000_000);

    struct FakeTime {
        now: Cell<u64>,
        uptime: Cell<u64>,
    }

    impl FakeTime {
        fn new(uptime: u64) -> FakeTime {
            FakeTime {
                now: Cell::new(0),
                uptime: Cell::new(uptime),
            }
        }
    }

    impl Clock for FakeTime {
        fn now(&self) -> Millis {
            Millis::new(self.now.get())
        }
    }

    impl BootTime for FakeTime {
        fn uptime_secs(&self) -> u64 {
            self.uptime.get()
        }

        fn pause(&self, duration: Millis) {
            self.now.set(self.now.get() + duration.get());
        }
    }

    struct FakeRtc {
        reads: Vec<Result<RtcReading, RtcError>>,
        next: usize,
        write: Result<(), RtcError>,
        written: Option<UnixSecs>,
    }

    impl FakeRtc {
        fn answering(reads: Vec<Result<RtcReading, RtcError>>) -> FakeRtc {
            FakeRtc {
                reads,
                next: 0,
                write: Ok(()),
                written: None,
            }
        }
    }

    impl Rtc for FakeRtc {
        fn read(&mut self) -> Result<RtcReading, RtcError> {
            let i = self.next.min(self.reads.len() - 1);
            self.next += 1;
            self.reads[i]
        }

        fn write_utc(&mut self, t: UnixSecs) -> Result<(), RtcError> {
            self.written = Some(t);
            self.write
        }
    }

    #[derive(Default)]
    struct FakeSettings {
        failure: Option<u64>,
        read_error: bool,
        write_error: bool,
    }

    impl Settings for FakeSettings {
        fn volume(&mut self) -> Result<Option<u8>, SettingsError> {
            Ok(None)
        }

        fn set_volume(&mut self, _: u8) -> Result<(), SettingsError> {
            Ok(())
        }

        fn last_sync_failure(&mut self) -> Result<Option<u64>, SettingsError> {
            if self.read_error {
                Err(SettingsError::Storage)
            } else {
                Ok(self.failure)
            }
        }

        fn set_last_sync_failure(&mut self, uptime_s: u64) -> Result<(), SettingsError> {
            if self.write_error {
                return Err(SettingsError::Storage);
            }
            self.failure = Some(uptime_s);
            Ok(())
        }

        fn networks(&mut self) -> Result<Networks, SettingsError> {
            Ok(Networks::new())
        }

        fn set_networks(&mut self, _: &Networks) -> Result<(), SettingsError> {
            Ok(())
        }

        fn zone(&mut self) -> Result<Option<ZoneName>, SettingsError> {
            Ok(None)
        }

        fn set_zone(&mut self, _: ZoneName) -> Result<(), SettingsError> {
            Ok(())
        }

        fn ui_settings(&mut self) -> Result<crate::settings::UiSettings, SettingsError> {
            Ok(crate::settings::UiSettings::DEFAULT)
        }

        fn set_ui_settings(
            &mut self,
            _: &crate::settings::SettingsChange,
        ) -> Result<(), SettingsError> {
            Ok(())
        }
    }

    struct FakeSync {
        answer: Result<UnixSecs, TimeSyncError>,
        runs: u32,
        deadline: Option<Millis>,
    }

    impl FakeSync {
        fn answering(answer: Result<UnixSecs, TimeSyncError>) -> FakeSync {
            FakeSync {
                answer,
                runs: 0,
                deadline: None,
            }
        }
    }

    impl TimeSync for FakeSync {
        fn run(&mut self, deadline: Millis) -> Result<UnixSecs, TimeSyncError> {
            self.runs += 1;
            self.deadline = Some(deadline);
            self.answer
        }
    }

    fn resolve(
        rtc: &mut FakeRtc,
        settings: &mut FakeSettings,
        sync: &mut FakeSync,
        uptime: u64,
        network: bool,
    ) -> ClockReport {
        resolve_clock(rtc, settings, sync, &FakeTime::new(uptime), network)
    }

    fn stopped() -> FakeRtc {
        FakeRtc::answering(vec![Ok(RtcReading::Stopped)])
    }

    #[test]
    fn a_valid_clock_runs_no_radio_code_and_does_not_touch_the_gate() {
        let mut rtc = FakeRtc::answering(vec![Ok(RtcReading::Valid(UTC))]);
        let mut settings = FakeSettings {
            read_error: true,
            ..FakeSettings::default()
        };
        let mut sync = FakeSync::answering(Ok(UTC));
        let report = resolve(&mut rtc, &mut settings, &mut sync, 10, true);
        assert_eq!(report.decision, ClockDecision::Set(UTC));
        assert_eq!(report.decision.state(), ClockState::Set);
        assert!(!report.decision.ran_sync());
        assert_eq!(sync.runs, 0);
        assert_eq!(rtc.written, None);
        assert_eq!(report.settings_error, None);
        assert_eq!(report.gate_uptime_s, 0);
    }

    #[test]
    fn check_clock_leaves_an_allowed_sync_to_the_application() {
        let mut rtc = stopped();
        let report = check_clock(
            &mut rtc,
            &mut FakeSettings::default(),
            &FakeTime::new(5),
            true,
        );
        assert_eq!(report.decision, ClockDecision::SyncDue);
        assert_eq!(report.decision.state(), ClockState::NotSet);
        assert!(!report.decision.ran_sync());
        assert_eq!(rtc.written, None);
        assert_eq!(report.sync_time, None);
        assert_eq!(report.gate_uptime_s, 5);
    }

    #[test]
    fn check_clock_decides_like_resolve_clock_when_no_sync_is_allowed() {
        let mut settings = FakeSettings {
            failure: Some(1_000),
            ..FakeSettings::default()
        };
        let cooling = check_clock(&mut stopped(), &mut settings, &FakeTime::new(1_030), true);
        assert!(matches!(
            cooling.decision,
            ClockDecision::SkippedCooldown { .. }
        ));
        let none = check_clock(
            &mut stopped(),
            &mut FakeSettings::default(),
            &FakeTime::new(5),
            false,
        );
        assert_eq!(none.decision, ClockDecision::SkippedNoNetwork);
        let mut valid = FakeRtc::answering(vec![Ok(RtcReading::Valid(UTC))]);
        let set = check_clock(
            &mut valid,
            &mut FakeSettings::default(),
            &FakeTime::new(5),
            true,
        );
        assert_eq!(set.decision, ClockDecision::Set(UTC));
    }

    #[test]
    fn no_saved_network_skips_the_sync() {
        let mut rtc = stopped();
        let mut sync = FakeSync::answering(Ok(UTC));
        let report = resolve(&mut rtc, &mut FakeSettings::default(), &mut sync, 10, false);
        assert_eq!(report.decision, ClockDecision::SkippedNoNetwork);
        assert_eq!(report.decision.state(), ClockState::NotSet);
        assert_eq!(sync.runs, 0);
        assert!(report.decision.to_string().contains("no network saved"));
    }

    #[test]
    fn an_implausible_or_stopped_chip_and_an_open_gate_start_the_sync() {
        for reading in [RtcReading::Stopped, RtcReading::Implausible] {
            let mut rtc = FakeRtc::answering(vec![Ok(reading)]);
            let mut sync = FakeSync::answering(Ok(UTC));
            let report = resolve(&mut rtc, &mut FakeSettings::default(), &mut sync, 5, true);
            assert_eq!(report.decision, ClockDecision::Synced(UTC), "{reading:?}");
            assert_eq!(report.decision.utc(), Some(UTC));
            assert_eq!(sync.runs, 1);
            assert_eq!(rtc.written, Some(UTC));
            assert!(report.sync_time.is_some());
        }
    }

    #[test]
    fn the_sync_gets_the_shared_deadline() {
        let mut sync = FakeSync::answering(Ok(UTC));
        resolve(
            &mut stopped(),
            &mut FakeSettings::default(),
            &mut sync,
            5,
            true,
        );
        assert_eq!(sync.deadline, Some(P_TIMESYNC_TIMEOUT));
    }

    #[test]
    fn a_recent_failure_skips_the_sync_with_the_cool_down_reason() {
        let mut settings = FakeSettings {
            failure: Some(1_000),
            ..FakeSettings::default()
        };
        let mut sync = FakeSync::answering(Ok(UTC));
        let report = resolve(&mut stopped(), &mut settings, &mut sync, 1_030, true);
        assert_eq!(
            report.decision,
            ClockDecision::SkippedCooldown {
                last_failure_s: 1_000,
                now_s: 1_030
            }
        );
        assert_eq!(sync.runs, 0);
        assert!(report.decision.to_string().contains("cool-down"));
    }

    #[test]
    fn the_cool_down_ends_and_power_loss_opens_the_gate() {
        for (failure, now) in [(1_000, 1_000 + cooldown_secs()), (5_000, 40)] {
            let mut settings = FakeSettings {
                failure: Some(failure),
                ..FakeSettings::default()
            };
            let mut sync = FakeSync::answering(Ok(UTC));
            let report = resolve(&mut stopped(), &mut settings, &mut sync, now, true);
            assert_eq!(report.decision, ClockDecision::Synced(UTC));
        }
    }

    #[test]
    fn a_failed_sync_stores_the_uptime_and_leaves_the_clock_not_set() {
        for error in [
            TimeSyncError::Wifi,
            TimeSyncError::Ntp,
            TimeSyncError::Timeout,
        ] {
            let mut rtc = stopped();
            let mut settings = FakeSettings::default();
            let mut sync = FakeSync::answering(Err(error));
            let report = resolve(&mut rtc, &mut settings, &mut sync, 77, true);
            assert_eq!(report.decision, ClockDecision::SyncFailed(error));
            assert_eq!(report.decision.state(), ClockState::NotSet);
            assert_eq!(report.failure_stored, Some(Ok(77)));
            assert_eq!(settings.failure, Some(77));
            assert_eq!(rtc.written, None);
        }
    }

    #[test]
    fn a_failed_attempt_blocks_the_next_boot() {
        let mut settings = FakeSettings::default();
        let mut failing = FakeSync::answering(Err(TimeSyncError::Timeout));
        resolve(&mut stopped(), &mut settings, &mut failing, 100, true);
        let mut sync = FakeSync::answering(Ok(UTC));
        let report = resolve(&mut stopped(), &mut settings, &mut sync, 130, true);
        assert!(matches!(
            report.decision,
            ClockDecision::SkippedCooldown { .. }
        ));
        assert_eq!(sync.runs, 0);
    }

    #[test]
    fn a_time_that_cannot_be_written_to_the_chip_fails_without_a_cool_down() {
        let mut rtc = stopped();
        rtc.write = Err(RtcError::Verify);
        let mut settings = FakeSettings::default();
        let mut sync = FakeSync::answering(Ok(UTC));
        let report = resolve(&mut rtc, &mut settings, &mut sync, 9, true);
        assert_eq!(
            report.decision,
            ClockDecision::SyncFailed(TimeSyncError::Rtc)
        );
        assert_eq!(report.decision.state(), ClockState::NotSet);
        assert_eq!(report.failure_stored, None);
        assert_eq!(settings.failure, None);
        let again = resolve(&mut rtc, &mut settings, &mut sync, 10, true);
        assert_eq!(sync.runs, 2, "{again:?}");
    }

    #[test]
    fn a_settings_error_counts_as_no_stored_failure_and_is_reported() {
        let mut settings = FakeSettings {
            read_error: true,
            write_error: true,
            ..FakeSettings::default()
        };
        let mut sync = FakeSync::answering(Err(TimeSyncError::Wifi));
        let report = resolve(&mut stopped(), &mut settings, &mut sync, 9, true);
        assert_eq!(report.settings_error, Some(SettingsError::Storage));
        assert_eq!(sync.runs, 1);
        assert_eq!(report.failure_stored, Some(Err(SettingsError::Storage)));
    }

    #[test]
    fn a_bus_error_on_the_first_read_is_retried_until_it_works() {
        let mut rtc = FakeRtc::answering(vec![
            Err(RtcError::Bus),
            Err(RtcError::Bus),
            Ok(RtcReading::Valid(UTC)),
        ]);
        let mut sync = FakeSync::answering(Ok(UTC));
        let report = resolve(&mut rtc, &mut FakeSettings::default(), &mut sync, 1, true);
        assert_eq!(report.decision, ClockDecision::Set(UTC));
        assert_eq!(report.read_attempts, 3);
        assert_eq!(report.read_wait, Millis::new(200));
        assert_eq!(sync.runs, 0);
    }

    #[test]
    fn a_dead_bus_gives_up_after_the_budget_and_counts_as_not_set() {
        let mut rtc = FakeRtc::answering(vec![Err(RtcError::Bus)]);
        let mut sync = FakeSync::answering(Ok(UTC));
        let report = resolve(&mut rtc, &mut FakeSettings::default(), &mut sync, 1, true);
        assert_eq!(report.read, Err(RtcError::Bus));
        assert_eq!(report.read_wait, FIRST_READ_BUDGET);
        assert_eq!(
            report.read_attempts as u64,
            FIRST_READ_BUDGET.get() / FIRST_READ_PAUSE.get() + 1
        );
        assert_eq!(report.decision, ClockDecision::Synced(UTC));
    }

    #[test]
    fn an_answer_that_is_not_a_bus_failure_is_not_retried() {
        let mut rtc = FakeRtc::answering(vec![Ok(RtcReading::Implausible)]);
        let report = resolve(
            &mut rtc,
            &mut FakeSettings::default(),
            &mut FakeSync::answering(Ok(UTC)),
            1,
            false,
        );
        assert_eq!(report.read_attempts, 1);
        assert_eq!(report.read_wait, Millis::ZERO);
    }

    #[test]
    fn every_decision_has_a_log_text() {
        let decisions = [
            ClockDecision::Set(UTC),
            ClockDecision::SkippedNoNetwork,
            ClockDecision::SkippedCooldown {
                last_failure_s: 1,
                now_s: 2,
            },
            ClockDecision::Synced(UTC),
            ClockDecision::SyncFailed(TimeSyncError::Timeout),
        ];
        for decision in decisions {
            assert!(!decision.to_string().is_empty());
        }
    }

    mod wake_gate {
        use super::*;
        use crate::params::{K_WAKE_POLL, P_HOLD, P_HOLD_STEPS};

        const DOWN: Level = Level::Pressed;
        const UP: Level = Level::Released;

        fn gate(a: Level, b: Level, uptime_ms: u64, hold: Millis) -> Decision {
            wake_gate(a, b, Millis::new(uptime_ms), hold, false)
        }

        fn hello_gate(a: Level, b: Level, uptime_ms: u64, hold: Millis) -> Decision {
            wake_gate(a, b, Millis::new(uptime_ms), hold, true)
        }

        #[test]
        fn both_down_is_a_chord_at_any_time() {
            for uptime in [0, 95, 499, 500, 10_000] {
                assert_eq!(gate(DOWN, DOWN, uptime, P_HOLD), Decision::Chord);
            }
        }

        #[test]
        fn b_down_with_a_already_up_is_still_a_chord() {
            assert_eq!(gate(UP, DOWN, 95, P_HOLD), Decision::Chord);
        }

        #[test]
        fn both_up_is_a_pocket_press_and_sleeps_again() {
            for uptime in [0, 95, 499, 500, 10_000] {
                assert_eq!(gate(UP, UP, uptime, P_HOLD), Decision::SleepAgain);
            }
        }

        #[test]
        fn a_alone_waits_until_hold_and_then_records() {
            for &hold in P_HOLD_STEPS {
                let h = hold.get();
                assert_eq!(gate(DOWN, UP, 0, hold), Decision::Wait);
                assert_eq!(gate(DOWN, UP, h - 1, hold), Decision::Wait);
                assert_eq!(gate(DOWN, UP, h, hold), Decision::Record);
                assert_eq!(gate(DOWN, UP, h + 1, hold), Decision::Record);
                assert_eq!(gate(DOWN, UP, h * 20, hold), Decision::Record);
            }
        }

        #[test]
        fn a_let_go_before_hold_sleeps_again_whatever_the_time_so_far() {
            let h = P_HOLD.get();
            assert_eq!(gate(UP, UP, h - 1, P_HOLD), Decision::SleepAgain);
            assert_eq!(gate(UP, UP, h, P_HOLD), Decision::SleepAgain);
        }

        #[test]
        fn only_a_held_alone_can_wait_or_record() {
            for a in [UP, DOWN] {
                for b in [UP, DOWN] {
                    for uptime in [0, 95, 499, 500, 5_000] {
                        let d = gate(a, b, uptime, P_HOLD);
                        if d == Decision::Wait || d == Decision::Record {
                            assert_eq!((a, b), (DOWN, UP));
                        }
                    }
                }
            }
        }

        /// With the hello screen on the panel only the chord boots.
        #[test]
        fn with_the_hello_screen_a_held_a_never_records() {
            for &hold in P_HOLD_STEPS {
                let h = hold.get();
                assert_eq!(hello_gate(DOWN, UP, 0, hold), Decision::Wait);
                assert_eq!(hello_gate(DOWN, UP, h - 1, hold), Decision::Wait);
                for uptime in [h, h + 1, h * 20] {
                    assert_eq!(hello_gate(DOWN, UP, uptime, hold), Decision::SleepAgain);
                    // the control: the same press without the screen records
                    assert_eq!(gate(DOWN, UP, uptime, hold), Decision::Record);
                }
            }
        }

        #[test]
        fn with_the_hello_screen_a_pocket_press_sleeps_again_and_the_chord_boots() {
            for uptime in [0, 95, 499, 500, 10_000] {
                assert_eq!(hello_gate(UP, UP, uptime, P_HOLD), Decision::SleepAgain);
                assert_eq!(hello_gate(DOWN, DOWN, uptime, P_HOLD), Decision::Chord);
                assert_eq!(hello_gate(UP, DOWN, uptime, P_HOLD), Decision::Chord);
            }
        }

        #[test]
        fn with_the_hello_screen_only_a_waiting_a_is_not_decided() {
            for a in [UP, DOWN] {
                for b in [UP, DOWN] {
                    for uptime in [0, 95, 499, 500, 5_000] {
                        let d = hello_gate(a, b, uptime, P_HOLD);
                        assert_ne!(d, Decision::Record);
                        if d == Decision::Wait {
                            assert_eq!((a, b), (DOWN, UP));
                        }
                    }
                }
            }
        }

        #[test]
        fn a_chord_wake_is_the_hello_start_only_with_the_screen_on_the_panel() {
            assert_eq!(chord_wake(true), Wake::Hello);
            assert_eq!(chord_wake(false), Wake::Chord);
        }

        #[test]
        fn the_poll_period_is_a_whole_tick_or_more_and_inside_every_hold() {
            assert!(K_WAKE_POLL.get() >= 10);
            for &hold in P_HOLD_STEPS {
                assert!(K_WAKE_POLL < hold);
            }
        }
    }
}

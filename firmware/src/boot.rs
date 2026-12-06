// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The boot sequence before the threads start: the reset check, the card's first look and the clock branch.
//!
//! At a wake with A alone down, [`wake_gate`] also starts the codec's thread at its first reading
//! (`audio::EarlyHandle`): a tap drops it, a hold keeps it in the [`Gate`] and the [`Boot`] for
//! `runtime`, and [`run`] goes on with the bus that thread already uses.
//!
//! The product `main` calls [`run`]. It reads the clock chip, decides about the time sync
//! (`nota_core::boot::check_clock`: an allowed sync is not run here but by the application, after
//! the "setting the clock" screen), sets the system time and the time zone, and returns a
//! [`BootReport`] with every decision and number the boot log needs. The report never
//! contains the network name or the password.
//!
//! [`wake_gate`] runs before it, first thing in `main`: after a deep-sleep wake by a button it
//! decides, from the two pins alone, whether this wake becomes a boot at all.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use esp_idf_svc::sys::EspError;
use nota_core::app::Wake;
use nota_core::boot::{
    check_clock, chord_wake, wake_gate as decide, wake_of_restart, ClockDecision, ClockReport,
    Decision,
};
use nota_core::params::{K_WAKE_POLL, P_HOLD};
use nota_core::settings::ZoneName;
use nota_core::tz::{self, civil_from_unix, TzRule};
use nota_core::{
    Level, LocalTime, Millis, Power, RtcError, SensorError, Settings, UnixSecs, VolumeLevel,
    WakeReason,
};
use nota_platform::battery::PlatformBattery;
use nota_platform::clock::{self, BootTimer};
use nota_platform::i2c::{Bus, DeviceStats, Recovery};
use nota_platform::power::{self, PlatformPower};
use nota_platform::radio;
use nota_platform::rtc::{ChipConfig, PlatformRtc};
use nota_platform::rtc_mem;
use nota_platform::sdcard::set_timezone;
use nota_platform::settings::PlatformSettings;
use nota_platform::sysinfo;

use crate::audio::EarlyHandle;

/// How long the hello screen's gate waits for a held A to come up before it sleeps (an A held
/// longer than any gesture is a pocket; the sleep is refused while it is down, and the passes
/// below give up and boot normally).
const HELLO_RELEASE_MAX: Duration = Duration::from_secs(10);

/// Passes through the gate before a refused sleep gives up and boots normally: a refusal means A
/// went down again between the gate's last read and the chip's last check, which is a new press.
const GATE_PASSES: u32 = 3;

/// The wake gate's verdict and the power object it used to read the pins.
pub struct Gate {
    pub power: Result<PlatformPower, EspError>,
    pub wake: Wake,
    /// The codec thread of a record wake, started at the gate's first reading of A alone down;
    /// `None` for every other wake.
    pub early: Option<EarlyHandle>,
}

/// The early codec of one pass through the gate: started once, at the first reading of A alone
/// down, and dropped or kept when the pass decides.
#[derive(Default)]
struct EarlyStart {
    tried: bool,
    handle: Option<EarlyHandle>,
}

impl EarlyStart {
    fn at_reading(&mut self, a: Level, b: Level, hello: bool) {
        if self.tried || !a.is_pressed() || b.is_pressed() || hello {
            return;
        }
        self.tried = true;
        self.handle = EarlyHandle::start();
    }

    /// A tap or a chord: nothing is kept; the codec is closed before the sleep that follows.
    fn drop_for_sleep(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.discard();
        }
    }

    /// The hold: the ring is wanted, and the start tone plays at `volume`.
    fn keep(&mut self, volume: VolumeLevel) -> Option<EarlyHandle> {
        let handle = self.handle.take()?;
        handle.keep(volume);
        Some(handle)
    }
}

/// How this start began. Call it once, right after the pins are
/// claimed and before any thread or bus: a pocket press then costs the pins, a short poll and the
/// sleep sequence, and nothing else.
///
/// A power-on, a reset, a panic or the debug timer pass through unchanged. After a button wake
/// the gate reads B once (the chip woke on A, about 95 ms after the edge) and A again every
/// `K_WAKE_POLL`: B down is a chord, A held alone to the stored `P_HOLD` is the recording wake,
/// anything else sleeps again with the wake pin re-armed. `settings` is only read in the last
/// case of a held A, for its `P_HOLD`. While the hello screen is on the panel (RTC flag `HELLO`) the chord is the only boot: A held is a pocket press too, and the chord
/// clears the flag.
pub fn wake_gate(settings: &mut PlatformSettings) -> Gate {
    let mut power = match PlatformPower::new() {
        Ok(power) => power,
        Err(e) => {
            return Gate {
                power: Err(e),
                wake: Wake::Reset,
                early: None,
            }
        }
    };
    // A press that sleeps again here keeps the clock's alarm as a wake source.
    power.set_alarm_armed(rtc_mem::alarm_armed());
    let mut early = None;
    let wake = match power.wake_reason() {
        WakeReason::PowerOn => Wake::PowerOn,
        WakeReason::ButtonA => button_wake(&mut power, settings, &mut early),
        WakeReason::Alarm => Wake::Alarm,
        WakeReason::Reset => wake_of_restart(rtc_mem::take_after_reset()),
        WakeReason::Timer => Wake::Reset,
    };
    Gate {
        power: Ok(power),
        wake,
        early,
    }
}

fn button_wake(
    power: &mut PlatformPower,
    settings: &mut PlatformSettings,
    kept: &mut Option<EarlyHandle>,
) -> Wake {
    // The first press is as old as the chip's uptime; after a refused sleep a new one starts now.
    let mut origin_ms = 0;
    let hello = rtc_mem::hello();
    for _ in 0..GATE_PASSES {
        let mut early = EarlyStart::default();
        let (decision, took) = pass(origin_ms, settings, hello, &mut early);
        match decision {
            Decision::Chord => {
                log::info!("boot: wake gate chord ({} ms), hello {hello}", took.get());
                early.drop_for_sleep();
                rtc_mem::set_hello(false);
                return chord_wake(hello);
            }
            Decision::Record => {
                log::info!("boot: wake gate record ({} ms)", took.get());
                *kept = early.keep(VolumeLevel::from_stored(settings.volume().ok().flatten()));
                return Wake::Record;
            }
            // `Wait` never leaves `pass`.
            Decision::SleepAgain | Decision::Wait => {
                log::info!("boot: wake gate sleep-again ({} ms)", took.get());
                #[cfg(feature = "telemetry")]
                nota_platform::telemetry::count_wake_short();
                early.drop_for_sleep();
                if hello {
                    wait_for_release();
                }
                let outcome = power.enter_deep_sleep();
                log::warn!("boot: wake gate: sleep refused ({outcome:?}), a new press");
                origin_ms = power::log_timestamp_ms();
            }
        }
    }
    log::warn!("boot: wake gate gave up after {GATE_PASSES} passes, booting");
    Wake::Reset
}

/// One reading of B and as many of A as the decision needs; the time spent counted from
/// `origin_ms` on the log clock (which starts at chip reset). `early` starts the codec at the
/// first reading of A alone down.
fn pass(
    origin_ms: u32,
    settings: &mut PlatformSettings,
    hello: bool,
    early: &mut EarlyStart,
) -> (Decision, Millis) {
    let b = level(power::button_b_held());
    let mut stored = None;
    loop {
        let a = level(power::button_a_held());
        early.at_reading(a, b, hello);
        let took = Millis::new(u64::from(
            power::log_timestamp_ms().saturating_sub(origin_ms),
        ));
        let hold = if a.is_pressed() && !b.is_pressed() {
            *stored.get_or_insert_with(|| stored_hold(settings))
        } else {
            P_HOLD
        };
        match decide(a, b, took, hold, hello) {
            Decision::Wait => thread::sleep(Duration::from_millis(K_WAKE_POLL.get())),
            done => return (done, took),
        }
    }
}

/// The hello screen turns a held A into a pocket press, and the sleep is refused while A is
/// down: wait (at the gate's own poll period) until it comes up, for `HELLO_RELEASE_MAX` at most.
fn wait_for_release() {
    let started = Instant::now();
    while power::button_a_held() && started.elapsed() < HELLO_RELEASE_MAX {
        thread::sleep(Duration::from_millis(K_WAKE_POLL.get()));
    }
}

fn level(held: bool) -> Level {
    if held {
        Level::Pressed
    } else {
        Level::Released
    }
}

/// The stored `P_HOLD`; a board without a setting (or without the key) uses the default.
fn stored_hold(settings: &mut PlatformSettings) -> Millis {
    settings.ui_settings().unwrap_or_default().hold
}

/// What the boot leaves running for the threads that follow.
pub struct Boot {
    /// How this start began, as the wake gate decided it.
    pub wake: Wake,
    /// The saved time zone's rule, UTC when none is saved or the name is unknown.
    pub tz: TzRule,
    /// The shared I2C bus (the sync thread writes the clock chip, the codec joins it later).
    pub bus: Arc<Bus>,
    pub battery: Option<PlatformBattery>,
    pub power: Option<PlatformPower>,
    pub report: BootReport,
    /// The codec thread of a record wake, which `runtime` hands the `audio` thread's work.
    pub early: Option<EarlyHandle>,
}

/// Local time of the clock's value, once from the `nota-core` zone rules and once from the C library
/// (the way FAT timestamps are made); the two must agree.
pub struct LocalChecks {
    pub utc: UnixSecs,
    pub core: Option<LocalTime>,
    pub libc: Option<LocalTime>,
}

pub struct BootReport {
    pub power: Result<String, String>,
    pub zone: Result<(), String>,
    pub recovery: Recovery,
    pub chip: Result<ChipConfig, RtcError>,
    pub clock: ClockReport,
    pub rtc_stats: DeviceStats,
    pub system_time: Option<Result<(), String>>,
    pub local: Option<LocalChecks>,
    pub battery_calibrated: Result<bool, SensorError>,
    pub radio_up: bool,
    pub netifs: usize,
    pub took_ms: u64,
    /// Smallest free stack the calling task has had so far, in bytes.
    pub stack_min_free: u32,
}

/// Runs steps 2 to 4 of the boot. The radio is not started here: when the clock is not set, a
/// network is saved and the cool-down allows an attempt, the decision is
/// [`ClockDecision::SyncDue`] and the application runs the sync.
pub fn run(settings: &mut PlatformSettings, gate: Gate) -> Result<Boot, EspError> {
    let started = Instant::now();
    let wake = gate.wake;
    let (power, power_text) = match gate.power {
        Ok(power) => {
            let text = power.boot_summary();
            (Some(power), Ok(text))
        }
        Err(e) => (None, Err(e.to_string())),
    };
    let zone_name = settings.zone().ok().flatten();
    let rule_text = zone_name.map_or("UTC0", ZoneName::rule_text);
    let zone = set_timezone(rule_text).map_err(|e| e.to_string());

    // A record wake has the bus up since the gate, the codec thread reads through it already.
    let bus = match &gate.early {
        Some(early) => early.bus(),
        None => Arc::new(Bus::new(true)?),
    };
    let recovery = bus.recovery();
    let mut rtc = PlatformRtc::new(&bus)?;
    let chip = rtc.configure();
    // The sync needs a saved network.
    let has_network = settings
        .networks()
        .is_ok_and(|networks| !networks.is_empty());
    let clock_report = check_clock(&mut rtc, settings, &BootTimer, has_network);
    let rtc_stats = rtc.stats();
    drop(rtc);

    let decision = clock_report.decision;
    let system_time = match decision {
        ClockDecision::Set(utc) => Some(clock::set_system_time(utc).map_err(|e| e.to_string())),
        _ => None,
    };
    let local = decision.utc().map(|utc| local_checks(utc, rule_text));

    let (battery, battery_calibrated) = match PlatformBattery::new() {
        Ok(battery) => {
            let calibrated = battery.is_calibrated();
            (Some(battery), Ok(calibrated))
        }
        Err(e) => (None, Err(e)),
    };
    let report = BootReport {
        power: power_text,
        zone,
        recovery,
        chip,
        clock: clock_report,
        rtc_stats,
        system_time,
        local,
        battery_calibrated,
        radio_up: radio::wifi_initialized(),
        netifs: radio::netif_count(),
        took_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        stack_min_free: sysinfo::current_task().stack_min_free,
    };
    Ok(Boot {
        wake,
        tz: zone_name.map_or(tz::UTC, ZoneName::rule),
        bus,
        battery,
        power,
        report,
        early: gate.early,
    })
}

fn local_checks(utc: UnixSecs, rule: &str) -> LocalChecks {
    LocalChecks {
        utc,
        core: tz::parse(rule).ok().and_then(|r| r.local_from_utc(utc)),
        libc: clock::local_time(utc),
    }
}

pub fn utc_text(t: UnixSecs) -> String {
    match civil_from_unix(t) {
        Some(c) => format!("{} UTC", civil_text(&c)),
        None => format!("{} s (out of range)", t.get()),
    }
}

pub fn civil_text(c: &LocalTime) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        c.year(),
        c.month(),
        c.day(),
        c.hour(),
        c.minute(),
        c.second()
    )
}

fn optional_civil(c: Option<LocalTime>) -> String {
    c.map_or_else(|| "none".to_string(), |c| civil_text(&c))
}

impl BootReport {
    /// One line per fact, for the serial log and a device run log.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        match &self.power {
            Ok(text) => lines.push(format!("boot: {text}")),
            Err(e) => lines.push(format!(
                "boot: wake reason unknown, buttons not configured: {e}"
            )),
        }
        match &self.zone {
            Ok(()) => lines.push("boot: time zone rule applied".to_string()),
            Err(e) => lines.push(format!("boot: time zone rule NOT applied: {e}")),
        }
        lines.push(format!(
            "i2c: lines at the start sda_was_low={} pulses={} released={}",
            self.recovery.sda_was_low, self.recovery.pulses, self.recovery.released
        ));
        lines.push(match &self.chip {
            Ok(c) => format!(
                "rtc: Control_1=0x{:02X} cap_sel_restored={}",
                c.control_1, c.cap_sel_restored
            ),
            Err(e) => format!("rtc: Control_1 unreadable: {e}"),
        });
        lines.extend(self.clock_lines());
        lines.push(format!(
            "rtc: bus transactions {} retries {} failures {}",
            self.rtc_stats.transactions, self.rtc_stats.retries, self.rtc_stats.failures
        ));
        if let Some(local) = &self.local {
            lines.push(format!(
                "clock: utc {}, local {} (zone rules) / {} (libc)",
                utc_text(local.utc),
                optional_civil(local.core),
                optional_civil(local.libc)
            ));
        }
        if let Some(result) = &self.system_time {
            lines.push(match result {
                Ok(()) => "clock: system time set from the chip".to_string(),
                Err(e) => format!("clock: system time NOT set: {e}"),
            });
        }
        lines.push(match self.battery_calibrated {
            Ok(calibrated) => format!("battery: ADC calibrated={calibrated}"),
            Err(e) => format!("battery: ADC unavailable: {e}"),
        });
        lines.push(format!(
            "radio: driver initialized={} netifs={}",
            self.radio_up, self.netifs
        ));
        lines.push(format!(
            "boot: steps 2 to 4 took {} ms, task stack never below {} B free",
            self.took_ms, self.stack_min_free
        ));
        lines
    }

    fn clock_lines(&self) -> Vec<String> {
        let clock = &self.clock;
        let mut lines = vec![format!(
            "rtc: first read {:?} after {} attempt(s), {} ms of retries",
            clock.read,
            clock.read_attempts,
            clock.read_wait.get()
        )];
        if clock.gate_uptime_s > 0
            || clock.stored_failure.is_some()
            || clock.settings_error.is_some()
        {
            lines.push(format!(
                "gate: uptime {} s, stored failure {:?}, settings error {:?}",
                clock.gate_uptime_s, clock.stored_failure, clock.settings_error
            ));
        }
        if let Some(took) = clock.sync_time {
            lines.push(format!(
                "sync: ran for {} ms including the chip write",
                took.get()
            ));
        }
        if let Some(stored) = &clock.failure_stored {
            lines.push(format!("sync: failure time stored: {stored:?}"));
        }
        lines.push(format!("clock: {}", clock.decision));
        lines
    }
}

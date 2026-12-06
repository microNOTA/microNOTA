// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Battery latch, rails, wake reason and deep sleep.
//!
//! GPIO17 high keeps the board powered when it runs from the battery. `main` calls
//! [`claim_pins_after_boot`] as its first statement; [`Rail`] switches the panel and audio supplies;
//! [`PlatformPower`] implements `nota_core::Power`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use esp_idf_svc::hal::gpio::{Gpio17, Output, PinDriver};
use esp_idf_svc::sys::{self, EspError};
use nota_core::sleep::Step;
use nota_core::{classify_wake, Power, ResetKind, SleepOutcome, SleepWakeSource, WakeReason};

use crate::{board, sysinfo};

/// While this value lives, GPIO17 is driven to the latch-on level. Dropping it releases the pin.
pub struct BatteryLatch<'d>(#[allow(dead_code)] PinDriver<'d, Output>);

/// Drives GPIO17 high. Call before anything else in `main`: a cold start from the PWR key
/// needs the latch asserted within the key-press time.
pub fn latch_on<'d>(pin: Gpio17<'d>) -> Result<BatteryLatch<'d>, EspError> {
    let mut driver = PinDriver::output(pin)?;
    driver.set_high()?;
    Ok(BatteryLatch(driver))
}

/// Software reset of the chip (`esp_restart`).
pub fn restart() -> ! {
    // SAFETY: `esp_restart` has no preconditions; it never returns.
    unsafe { esp_idf_svc::sys::esp_restart() }
}

/// Restart into the ROM's download mode: the force-download-boot bit
/// of `RTC_CNTL_OPTION1_REG` is set, as ESP-IDF's own USB console does for its reboot to the
/// bootloader, and the chip restarts; the ROM then enumerates as the USB-Serial/JTAG device. Whether
/// the bit survives the software reset and what clears it is the board run's to say.
pub fn restart_into_download() -> ! {
    // SAFETY: one aligned 32-bit write to a register of this chip's RTC control block, which
    // holds only this bit and is read by the ROM at the next reset; `esp_restart` never returns.
    unsafe {
        core::ptr::write_volatile(
            sys::RTC_CNTL_OPTION1_REG as *mut u32,
            sys::RTC_CNTL_FORCE_DOWNLOAD_BOOT_V << sys::RTC_CNTL_FORCE_DOWNLOAD_BOOT_S,
        );
        sys::esp_restart()
    }
}

/// Why the chip started this program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeCause {
    /// Not a deep-sleep wake (power-on, reset, software restart…).
    NotDeepSleep,
    /// EXT1 wake; `mask` has one bit per GPIO that was low.
    Ext1 {
        mask: u64,
    },
    Timer,
    Gpio,
    Other(u32),
}

pub fn wake_cause() -> WakeCause {
    // SAFETY: both getters only read what the sleep driver stored at wake-up.
    unsafe {
        match sys::esp_sleep_get_wakeup_cause() {
            sys::esp_sleep_source_t_ESP_SLEEP_WAKEUP_UNDEFINED => WakeCause::NotDeepSleep,
            sys::esp_sleep_source_t_ESP_SLEEP_WAKEUP_EXT1 => WakeCause::Ext1 {
                mask: sys::esp_sleep_get_ext1_wakeup_status(),
            },
            sys::esp_sleep_source_t_ESP_SLEEP_WAKEUP_TIMER => WakeCause::Timer,
            sys::esp_sleep_source_t_ESP_SLEEP_WAKEUP_GPIO => WakeCause::Gpio,
            other => WakeCause::Other(other),
        }
    }
}

/// Milliseconds on the log timestamp clock, which starts at chip reset (ROM and bootloader time
/// included), unlike the application timer.
pub fn log_timestamp_ms() -> u32 {
    // SAFETY: only reads a counter.
    unsafe { sys::esp_log_timestamp() }
}

pub(crate) fn set_output(pin: i32, level: u32) -> Result<(), EspError> {
    // SAFETY: plain GPIO register writes on a pin number of this board; the level is written
    // before the direction takes effect on a pad that may still be held. The input buffer stays
    // on so that the pad level can be read back (`pad_level`).
    unsafe {
        sys::esp!(sys::gpio_set_level(pin, level))?;
        sys::esp!(sys::gpio_set_direction(
            pin,
            sys::gpio_mode_t_GPIO_MODE_INPUT_OUTPUT
        ))
    }
}

fn set_input(pin: i32) -> Result<(), EspError> {
    // SAFETY: plain GPIO configuration of a pin number of this board.
    unsafe {
        sys::esp!(sys::gpio_set_direction(
            pin,
            sys::gpio_mode_t_GPIO_MODE_INPUT
        ))?;
        sys::esp!(sys::gpio_set_pull_mode(
            pin,
            sys::gpio_pull_mode_t_GPIO_FLOATING
        ))
    }
}

/// Every output that is held in deep sleep, with its level.
fn parked_outputs() -> Vec<(i32, u32)> {
    let mut pins = vec![
        (board::PIN_LATCH, board::LATCH_ON_LEVEL),
        (board::PIN_PANEL_RAIL, board::PANEL_RAIL_OFF_LEVEL),
        (board::PIN_AUDIO_RAIL, board::AUDIO_RAIL_OFF_LEVEL),
        (board::PIN_AMP_CTRL, 0),
    ];
    pins.extend(board::PINS_PANEL_OUT.iter().map(|&p| (p, 0)));
    pins.extend(board::PINS_I2S_OUT.iter().map(|&p| (p, 0)));
    pins
}

/// First thing in `main` after any start: drives the latch (and the other parked outputs) to the
/// level they were held at, then releases the deep-sleep holds. Setting the level before
/// releasing the hold keeps the latch from glitching (ESP-IDF `gpio_hold_dis` documentation).
pub fn claim_pins_after_boot() -> Result<(), EspError> {
    let pins = parked_outputs();
    for &(pin, level) in &pins {
        set_output(pin, level)?;
    }
    // SAFETY: releasing holds is always allowed; each pin was configured above first.
    unsafe {
        sys::gpio_deep_sleep_hold_dis();
        for &(pin, _) in &pins {
            sys::esp!(sys::gpio_hold_dis(pin))?;
        }
    }
    Ok(())
}

/// Makes the two buttons readable inputs (the board has external pull-ups).
pub fn init_buttons() -> Result<(), EspError> {
    set_input(board::BUTTON_B)?;
    set_input(board::BUTTON_A)
}

fn level(pin: i32) -> bool {
    // SAFETY: only reads the pad level of a pin configured as input.
    unsafe { sys::gpio_get_level(pin) != 0 }
}

/// `true` while button A (PWR) is pressed (active low).
pub fn button_a_held() -> bool {
    !level(board::BUTTON_A)
}

/// `true` while button B (REC) is pressed (active low).
pub fn button_b_held() -> bool {
    !level(board::BUTTON_B)
}

/// The pad level of any pin (an output driven by us reads back what it drives).
pub fn pad_level(pin: i32) -> u32 {
    // SAFETY: only reads the pad level of a pin of this board.
    u32::from(unsafe { sys::gpio_get_level(pin) } != 0)
}

/// Every parked output with its expected level and the level read back now: after
/// [`claim_pins_after_boot`] all three agree, which shows that the deep-sleep holds are released.
pub fn parked_levels() -> Vec<(i32, u32, u32)> {
    parked_outputs()
        .into_iter()
        .map(|(pin, level)| (pin, level, pad_level(pin)))
        .collect()
}

fn floating(pin: i32) -> Result<(), EspError> {
    // SAFETY: plain GPIO configuration of a pin number of this board.
    sys::esp!(unsafe { sys::gpio_set_pull_mode(pin, sys::gpio_pull_mode_t_GPIO_FLOATING) })
}

/// Drives each parked output to its level without a pull resistor (a pull-up on a pin driven low
/// would waste about 70 µA) and holds it through deep sleep.
fn park_outputs_held() -> Result<(), EspError> {
    for (pin, level) in parked_outputs() {
        set_output(pin, level)?;
        floating(pin)?;
        // SAFETY: the pin is an output configured just above.
        sys::esp!(unsafe { sys::gpio_hold_en(pin) })?;
    }
    Ok(())
}

/// The pins that are inputs in deep sleep.
fn parked_inputs() -> Vec<i32> {
    let mut pins = vec![board::PIN_PANEL_BUSY, board::PIN_I2S_DIN];
    pins.extend(board::PINS_I2C);
    pins.extend(board::PINS_SD);
    pins.push(board::BUTTON_B);
    pins.push(board::BUTTON_A);
    pins
}

fn park_inputs() -> Result<(), EspError> {
    parked_inputs().into_iter().try_for_each(set_input)
}

/// What a pin is supposed to be while the device sleeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinRole {
    /// Driven (and held) at this level.
    Output(u32),
    /// Not driven, no pull resistor.
    Input,
}

/// One pin as the pad registers report it, next to what it should be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinState {
    pub pin: i32,
    pub role: PinRole,
    /// The level on the pad.
    pub level: u32,
    pub output: bool,
    pub pull_up: bool,
    pub pull_down: bool,
}

impl PinState {
    /// An output drives its level; used for the awake state too, where only outputs are set.
    pub fn driven_right(&self) -> bool {
        match self.role {
            PinRole::Output(level) => self.output && self.level == level,
            PinRole::Input => true,
        }
    }

    /// The parked state: outputs at their level, inputs not driven, no pull anywhere.
    pub fn is_parked(&self) -> bool {
        self.driven_right()
            && !self.pull_up
            && !self.pull_down
            && (matches!(self.role, PinRole::Output(_)) || !self.output)
    }
}

impl core::fmt::Display for PinState {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let role = match self.role {
            PinRole::Output(level) => format!("out{level}"),
            PinRole::Input => "in".to_string(),
        };
        write!(
            f,
            "GPIO{} want={role} level={} oe={} pu={} pd={}",
            self.pin,
            self.level,
            u8::from(self.output),
            u8::from(self.pull_up),
            u8::from(self.pull_down)
        )
    }
}

fn pin_state(pin: i32, role: PinRole) -> Result<PinState, EspError> {
    let mut config = sys::gpio_io_config_t::default();
    // SAFETY: fills the structure behind the pointer for a valid pin number of this board.
    sys::esp!(unsafe { sys::gpio_get_io_config(pin, &mut config) })?;
    Ok(PinState {
        pin,
        role,
        level: pad_level(pin),
        output: config.oe,
        pull_up: config.pu,
        pull_down: config.pd,
    })
}

/// Every pin of the parking table with the pad registers read back now.
pub fn inspect_pins() -> Result<Vec<PinState>, EspError> {
    let mut states = Vec::new();
    for (pin, level) in parked_outputs() {
        states.push(pin_state(pin, PinRole::Output(level))?);
    }
    for pin in parked_inputs() {
        states.push(pin_state(pin, PinRole::Input)?);
    }
    Ok(states)
}

/// Step `ParkPins` of the sleep sequence (`nota_core::sleep::Step`.6 step 5): outputs
/// driven and held, inputs floating. The caller has closed the buses (card, I2C) and switched the
/// rails off. Returns what the pads report afterwards.
pub fn park_pins() -> Result<Vec<PinState>, EspError> {
    park_outputs_held()?;
    park_inputs()?;
    inspect_pins()
}

/// Step `EnableWake`: button A, GPIO18 low, is the wake source; with `alarm` the
/// clock's INT line (GPIO5) joins it in the same EXT1 `ANY_LOW` mask.
pub fn arm_wake(alarm: bool) -> Result<(), EspError> {
    let mut pins = 1u64 << board::BUTTON_A;
    if alarm {
        set_input(board::PIN_RTC_INT)?;
        pins |= 1u64 << board::PIN_RTC_INT;
    }
    // SAFETY: arms the EXT1 source for RTC-capable pins of this board.
    sys::esp!(unsafe {
        sys::esp_sleep_enable_ext1_wakeup_io(
            pins,
            sys::esp_sleep_ext1_wakeup_mode_t_ESP_EXT1_WAKEUP_ANY_LOW,
        )
    })?;
    if alarm && board::RTC_INT_PULL_UP {
        rtc_int_pull_up()?;
    }
    Ok(())
}

/// The pull-up on INT for the guard and for deep sleep: the board has none of its own
/// (`board::RTC_INT_PULL_UP`). The RTC pull only holds if the RTC peripherals stay powered.
fn rtc_int_pull_up() -> Result<(), EspError> {
    let pin = board::PIN_RTC_INT;
    // SAFETY: RTC IO configuration of one RTC-capable input pin of this board, which no driver
    // owns, and a power-domain option; the RTC options only take effect for the coming deep
    // sleep, the digital pull-up now (the RTC pull acts only once EXT1 routes the pad
    // to RTC inside the sleep start, so without it the final guard reads a floating pad).
    unsafe {
        sys::esp!(sys::gpio_pulldown_dis(pin))?;
        sys::esp!(sys::gpio_pullup_en(pin))?;
        sys::esp!(sys::rtc_gpio_pulldown_dis(pin))?;
        sys::esp!(sys::rtc_gpio_pullup_en(pin))?;
        sys::esp!(sys::esp_sleep_pd_config(
            sys::esp_sleep_pd_domain_t_ESP_PD_DOMAIN_RTC_PERIPH,
            sys::esp_sleep_pd_option_t_ESP_PD_OPTION_ON
        ))
    }
}

/// The standby timer's default period: the field-test build's `P_FLD_POLL_ASLEEP`,
/// 6 hours in the older standby test.
#[cfg(feature = "telemetry-timer-wake")]
const DEFAULT_WAKE_SECS: u64 = if cfg!(feature = "fieldlog") {
    nota_core::params::P_FLD_POLL_ASLEEP.get() / 1000
} else {
    6 * 3600
};

/// Debug builds only: the standby test wakes the device by a timer, only
/// to measure the battery. The period is [`DEFAULT_WAKE_SECS`]; the build variable
/// `NOTA_TELEMETRY_WAKE_S` replaces it, so that a device check does not have to wait that long
/// (an override outside `P_FLD_POLL_ASLEEP`'s 15 to 30 min is for such a check only).
#[cfg(feature = "telemetry-timer-wake")]
fn extra_wake_sources() -> Result<String, EspError> {
    let secs = option_env!("NOTA_TELEMETRY_WAKE_S")
        .and_then(|text| text.parse::<u64>().ok())
        .filter(|&secs| secs > 0)
        .unwrap_or(DEFAULT_WAKE_SECS);
    // SAFETY: arms the RTC timer source; the argument is a plain number of microseconds.
    sys::esp!(unsafe { sys::esp_sleep_enable_timer_wakeup(secs.saturating_mul(1_000_000)) })?;
    Ok(format!(", TIMER in {secs} s (debug standby wake)"))
}

/// Release builds arm no other source than button A.
#[cfg(not(feature = "telemetry-timer-wake"))]
fn extra_wake_sources() -> Result<&'static str, EspError> {
    Ok("")
}

/// Step `FinalGuard`: `true` while the wake button is up. A level-triggered wake would start the
/// chip again at once if it were down.
pub fn final_guard() -> bool {
    !button_a_held()
}

/// `true` while the clock's INT line is low: its alarm flag is set and uncleared, so a sleep with
/// the alarm armed would end at once. Reads the pad: [`arm_wake`] with `alarm` has
/// made GPIO5 an input.
pub fn alarm_line_low() -> bool {
    !level(board::PIN_RTC_INT)
}

/// Step `DeepSleep`: keeps the output holds, silences the ROM boot log of the next wake and
/// starts deep sleep, which never returns. [`Power::enter_deep_sleep`] runs all the steps; the
/// pieces are public so that a device check can run them one by one.
pub fn start_deep_sleep() -> ! {
    // SAFETY: only configures the sleep driver and starts deep sleep.
    unsafe {
        sys::gpio_deep_sleep_hold_en();
        sys::esp_deep_sleep_disable_rom_logging();
        sys::esp_deep_sleep_start()
    }
}

/// Why a sleep sequence stopped before the chip slept.
enum SleepStop {
    /// Button A was down at the final check.
    Held,
    /// The alarm is armed and the clock's INT line is low at the final check.
    AlarmPending,
    Failed(EspError),
}

impl From<EspError> for SleepStop {
    fn from(e: EspError) -> Self {
        SleepStop::Failed(e)
    }
}

/// The steps `ParkPins` to `DeepSleep`, each logged by its `Step` name. With `alarm`
/// the clock's INT line is a wake source too; with `guard` the last step before sleeping re-reads
/// button A and, with the alarm armed, INT. Returns only when stopped.
fn sleep_sequence(guard: bool, alarm: bool) -> Result<core::convert::Infallible, SleepStop> {
    let pins = park_pins()?;
    let off_target = pins.iter().filter(|p| !p.is_parked()).count();
    log::info!(
        "sleep {:?}: {} pins, {off_target} off target",
        Step::ParkPins,
        pins.len()
    );
    for pin in pins.iter().filter(|p| !p.is_parked()) {
        log::warn!("sleep pin off target: {pin}");
    }
    arm_wake(alarm)?;
    let extra = extra_wake_sources()?;
    let alarm_pin = if alarm { " and GPIO5" } else { "" };
    log::info!(
        "sleep {:?}: EXT1 on GPIO{}{alarm_pin}, any low{extra}",
        Step::EnableWake,
        board::BUTTON_A
    );
    if guard && !final_guard() {
        log::info!(
            "sleep {:?}: the wake button is down, stopped",
            Step::FinalGuard
        );
        return Err(SleepStop::Held);
    }
    if guard && alarm && alarm_line_low() {
        log::info!(
            "sleep {:?}: the alarm line is low, stopped",
            Step::FinalGuard
        );
        return Err(SleepStop::AlarmPending);
    }
    log::info!("sleep {:?}: now", Step::DeepSleep);
    start_deep_sleep()
}

/// Device-check helper: sleeps without any guard. Returns only when the setup failed.
pub fn deep_sleep_until_button_a() -> Result<core::convert::Infallible, EspError> {
    match sleep_sequence(false, false) {
        Err(SleepStop::Failed(e)) => Err(e),
        Err(SleepStop::Held | SleepStop::AlarmPending) => {
            Err(EspError::from_infallible::<{ sys::ESP_ERR_INVALID_STATE }>())
        }
        Ok(never) => match never {},
    }
}

/// The chip's reset reason in the terms of `nota-core`.
pub fn reset_kind() -> ResetKind {
    match sysinfo::reset_reason_code() {
        sys::esp_reset_reason_t_ESP_RST_POWERON => ResetKind::PowerOn,
        sys::esp_reset_reason_t_ESP_RST_EXT => ResetKind::External,
        sys::esp_reset_reason_t_ESP_RST_USB => ResetKind::Usb,
        sys::esp_reset_reason_t_ESP_RST_DEEPSLEEP => ResetKind::DeepSleep,
        sys::esp_reset_reason_t_ESP_RST_SW => ResetKind::Software,
        sys::esp_reset_reason_t_ESP_RST_PANIC => ResetKind::Panic,
        sys::esp_reset_reason_t_ESP_RST_INT_WDT
        | sys::esp_reset_reason_t_ESP_RST_TASK_WDT
        | sys::esp_reset_reason_t_ESP_RST_WDT => ResetKind::Watchdog,
        sys::esp_reset_reason_t_ESP_RST_BROWNOUT => ResetKind::Brownout,
        _ => ResetKind::Unknown,
    }
}

/// What ended the last deep sleep, in the terms of `nota-core`.
pub fn sleep_wake_source() -> SleepWakeSource {
    match wake_cause() {
        WakeCause::NotDeepSleep => SleepWakeSource::None,
        WakeCause::Ext1 { mask } if mask & (1u64 << board::BUTTON_A) != 0 => {
            SleepWakeSource::ButtonA
        }
        WakeCause::Ext1 { mask } if mask & (1u64 << board::PIN_RTC_INT) != 0 => {
            SleepWakeSource::Alarm
        }
        WakeCause::Timer => SleepWakeSource::Timer,
        WakeCause::Ext1 { .. } | WakeCause::Gpio | WakeCause::Other(_) => SleepWakeSource::Other,
    }
}

/// `nota_core::Power` on the board: the wake reason of this boot, the wake button and deep sleep.
pub struct PlatformPower {
    wake: WakeReason,
    alarm: bool,
}

impl PlatformPower {
    /// Makes the buttons readable and classifies this boot. Call after [`claim_pins_after_boot`].
    pub fn new() -> Result<PlatformPower, EspError> {
        init_buttons()?;
        Ok(PlatformPower {
            wake: classify_wake(reset_kind(), sleep_wake_source()),
            alarm: false,
        })
    }

    /// Whether the clock holds an alarm: the next deep sleep then also wakes on its INT line and
    /// refuses to start while that line is low. The caller sets the alarm in the
    /// clock first and tells this afterwards; a new boot starts without one.
    pub fn set_alarm_armed(&mut self, armed: bool) {
        self.alarm = armed;
    }

    /// One line for the log: the reset reason, the wake source and the wake reason.
    pub fn boot_summary(&self) -> String {
        format!(
            "reset={} wake_source={:?} wake_reason={:?}",
            sysinfo::reset_reason(),
            sleep_wake_source(),
            self.wake
        )
    }
}

impl Power for PlatformPower {
    fn wake_reason(&self) -> WakeReason {
        self.wake
    }

    fn button_a_held(&self) -> bool {
        button_a_held()
    }

    /// Never returns when the chip sleeps. `Refused` leaves the device awake with the parked pins
    /// released again: when the button was down, when the armed alarm's line was low (its flag is
    /// set and the caller must clear it), and also when the wake source could not be armed
    /// (sleeping without a wake source would strand the device). After a refusal at the final
    /// check the I2C and SD pins are inputs: the caller has closed those buses before sleeping.
    fn enter_deep_sleep(&mut self) -> SleepOutcome {
        if button_a_held() {
            log::info!(
                "sleep {:?}: the wake button is down, refused",
                Step::CheckWakeButton
            );
            return SleepOutcome::Refused;
        }
        match sleep_sequence(true, self.alarm) {
            Err(SleepStop::Held | SleepStop::AlarmPending) => {}
            Err(SleepStop::Failed(e)) => log::error!("deep sleep not entered: {e}"),
            Ok(never) => match never {},
        }
        if let Err(e) = claim_pins_after_boot() {
            log::error!("pins not reclaimed after a refused sleep: {e}");
        }
        SleepOutcome::Refused
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RailKind {
    Panel,
    Audio,
}

impl RailKind {
    const fn pin(self) -> i32 {
        match self {
            RailKind::Panel => board::PIN_PANEL_RAIL,
            RailKind::Audio => board::PIN_AUDIO_RAIL,
        }
    }

    const fn levels(self) -> (u32, u32) {
        match self {
            RailKind::Panel => (board::PANEL_RAIL_ON_LEVEL, board::PANEL_RAIL_OFF_LEVEL),
            RailKind::Audio => (board::AUDIO_RAIL_ON_LEVEL, board::AUDIO_RAIL_OFF_LEVEL),
        }
    }

    const fn settle(self) -> Duration {
        Duration::from_millis(match self {
            RailKind::Panel => board::PANEL_RAIL_SETTLE_MS,
            RailKind::Audio => board::AUDIO_RAIL_SETTLE_MS,
        })
    }

    fn taken(self) -> &'static AtomicBool {
        static PANEL: AtomicBool = AtomicBool::new(false);
        static AUDIO: AtomicBool = AtomicBool::new(false);
        match self {
            RailKind::Panel => &PANEL,
            RailKind::Audio => &AUDIO,
        }
    }
}

/// Why a rail could not be taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RailError {
    /// Another `Rail` of this kind exists.
    Taken,
    Gpio(EspError),
}

impl core::fmt::Display for RailError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            RailError::Taken => f.write_str("rail is already in use"),
            RailError::Gpio(e) => write!(f, "rail pin error: {e}"),
        }
    }
}

impl std::error::Error for RailError {}

/// A switched supply (panel or audio amplifier). At most one object per kind exists; it is off
/// when created and **switched off when dropped**, so an error path cannot leave a rail on.
pub struct Rail {
    kind: RailKind,
    on: bool,
}

impl Rail {
    pub fn panel() -> Result<Rail, RailError> {
        Rail::take(RailKind::Panel)
    }

    pub fn audio() -> Result<Rail, RailError> {
        Rail::take(RailKind::Audio)
    }

    fn take(kind: RailKind) -> Result<Rail, RailError> {
        if kind.taken().swap(true, Ordering::SeqCst) {
            return Err(RailError::Taken);
        }
        let rail = Rail { kind, on: false };
        // On error `rail` is dropped here, which releases the claim again.
        set_output(kind.pin(), kind.levels().1).map_err(RailError::Gpio)?;
        Ok(rail)
    }

    pub fn kind(&self) -> RailKind {
        self.kind
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Switches the rail on and waits for it to settle (`PANEL_RAIL_SETTLE_MS`,
    /// `AUDIO_RAIL_SETTLE_MS`). Does nothing if it is on already.
    pub fn on(&mut self) -> Result<(), EspError> {
        if !self.on {
            set_output(self.kind.pin(), self.kind.levels().0)?;
            self.on = true;
            std::thread::sleep(self.kind.settle());
        }
        Ok(())
    }

    pub fn off(&mut self) -> Result<(), EspError> {
        set_output(self.kind.pin(), self.kind.levels().1)?;
        self.on = false;
        Ok(())
    }

    /// The level of the rail pin as read back from the pad, to check what was driven.
    pub fn pad_level(&self) -> u32 {
        pad_level(self.kind.pin())
    }
}

impl Drop for Rail {
    fn drop(&mut self) {
        if let Err(e) = self.off() {
            log::error!("rail {:?} could not be switched off: {e}", self.kind);
        }
        self.kind.taken().store(false, Ordering::SeqCst);
    }
}

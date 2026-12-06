// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The production driver of the SSD1681 e-paper panel. It implements `nota_core::Panel`.
//!
//! Every [`present`](Panel::present) is a whole session: rail on, SPI driver up, reset, init, both
//! planes, update with the controller's own waveform (`0xF7` full, `0xFF` partial), BUSY by
//! interrupt, deep-sleep command, SPI driver down, every signal parked low, rail off. Nothing
//! stays powered or driven between two calls, and the rail is off again on every error path.
//! The one exception is [`prepare`](PlatformPanel::prepare): on a wake the first four steps run
//! while the card is being read, so that the first `present` starts with the planes; [`release`](PlatformPanel::release) undoes it if no frame follows.
//!
//! The SPI driver is created and dropped per session on purpose: its chip select idles high and a
//! freed bus pin is left as an input with a pull-up (`gpio_reset_pin`), either of which would
//! back-power the unpowered controller; parking them low afterwards is the driver's job.
//! The `previous` plane that a partial update needs is the last frame that was shown, kept here.
//!
//! The board carries the panel upside down: every frame is turned by a half turn
//! into a heap scratch frame before the upload (`Frame::rotate_half_turn_into`
//! variant A) and the `previous` plane is kept turned too, so nothing above this driver knows the
//! orientation. Both planes are always written whole: the rail is off between frames, so the
//! controller's RAM outside an upload window is undefined and a windowed partial showed it as
//! static. The window argument of `present` is accepted and ignored.
//!
//! The fast draw modes are a second flow of the same driver:
//! [`present`](Panel::present) with [`RefreshMode::Fast`] opens a **held** session (rail on, SPI
//! at 20 MHz, the one-frame waveform written once, the analog supply switched on) and drives the
//! changed pixels for `scans` scans of two masks each (`nota_core::ink`), then a closing scan.
//! The session stays open after it, so the next update starts 28 ms after the call; the `ui`
//! thread ends it with [`settle`](Panel::settle) after `P_DRAW_HOLD`, and a `Full` or `Partial`
//! update, an error and the sleep sequence end it first (the analog off, the controller's deep
//! sleep, the signals parked, the rail off). The held session is the one place where the rail is
//! on while the thread waits.

use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use esp_idf_svc::hal::delay::TickType;
use esp_idf_svc::hal::gpio::{
    AnyIOPin, Gpio11, Gpio12, Gpio13, Gpio8, Input, InterruptType, PinDriver, Pull,
};
use esp_idf_svc::hal::spi::config::{Config as SpiConfig, DriverConfig};
use esp_idf_svc::hal::spi::{Dma, SpiDeviceDriver, SpiDriver, SPI2};
use esp_idf_svc::hal::task::notification::Notification;
use esp_idf_svc::hal::units::FromValueType;
use esp_idf_svc::sys::{self, EspError};
use nota_core::frame::{RowRange, FRAME_BYTES, ROW_BYTES};
use nota_core::ink::Fast;
use nota_core::ports::{Panel, PanelError, RefreshMode};
use nota_core::Frame;

use crate::board;
use crate::power::{self, Rail, RailError};

const WIDTH: usize = nota_core::frame::WIDTH;
const HEIGHT: usize = nota_core::frame::HEIGHT;

const SPI_HZ: u32 = 10_000_000;
/// The datasheet's write maximum; the fast flow's scans move 10 000 B each.
const SPI_FAST_HZ: u32 = 20_000_000;
/// Longest wait for BUSY to fall: a full refresh takes about 1.4 s.
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(8);
const RESET_LOW: Duration = Duration::from_millis(10);
const RESET_HIGH: Duration = Duration::from_millis(10);

const CMD_DRIVER_OUTPUT: u8 = 0x01;
const CMD_GATE_VOLTAGE: u8 = 0x03;
const CMD_SOURCE_VOLTAGE: u8 = 0x04;
const CMD_DEEP_SLEEP: u8 = 0x10;
const CMD_DATA_ENTRY: u8 = 0x11;
const CMD_SOFT_RESET: u8 = 0x12;
const CMD_TEMP_SENSOR: u8 = 0x18;
const CMD_ACTIVATE: u8 = 0x20;
const CMD_UPDATE_CONTROL_2: u8 = 0x22;
const CMD_WRITE_NEW: u8 = 0x24;
const CMD_WRITE_PREVIOUS: u8 = 0x26;
const CMD_WRITE_VCOM: u8 = 0x2C;
const CMD_WRITE_LUT: u8 = 0x32;
const CMD_END_OPTION: u8 = 0x3F;
const CMD_BORDER: u8 = 0x3C;
const CMD_PARTIAL_OPTIONS: u8 = 0x37;
const CMD_RAM_X_RANGE: u8 = 0x44;
const CMD_RAM_Y_RANGE: u8 = 0x45;
const CMD_RAM_X_COUNTER: u8 = 0x4E;
const CMD_RAM_Y_COUNTER: u8 = 0x4F;
/// Clock, analog, temperature, OTP waveform (display mode 1), display, analog off, clock off.
const UPDATE_FULL_OTP: u8 = 0xF7;
/// The same with display mode 2: the differential waveform, which compares the `new` plane with
/// the `previous` one.
const UPDATE_PARTIAL_OTP: u8 = 0xFF;
/// Clock on and analog on, nothing displayed (the fast session's start; about 91 ms).
const UPDATE_ANALOG_ON: u8 = 0xC0;
/// Analog off and clock off (only while the analog is on: sent with the clock off it leaves BUSY
/// high for good, seen on the board).
const UPDATE_ANALOG_OFF: u8 = 0x03;
/// Display with mode 2 from the waveform already in the controller (no OTP load, the analog stays
/// on): one scan of the fast flow.
const UPDATE_SCAN: u8 = 0x0C;

/// The border follows the VCOM setting while a fast session runs; the OTP border is `0x05`.
const BORDER_FOLLOWS_VCOM: u8 = 0x80;
/// Waveshare's published partial values for the 1.54" V2 (MIT, `EPD_1in54_V2.c`).
const END_OPTION: u8 = 0x02;
const GATE_VOLTAGE: u8 = 0x17;
const SOURCE_VOLTAGE: [u8; 3] = [0x41, 0xB0, 0x32];
const VCOM: u8 = 0x28;
const LUT_BYTES: usize = 153;

/// The fast waveform: group 0 of the LUT1 row (RED 0, BW 1: towards white) is VSL for one frame,
/// of the LUT2 row (RED 1, BW 0: towards black) VSH1 for one frame; LUT0, LUT3 and VCOM are idle,
/// so a pixel in neither mask gets no drive. Frame rate code 2 is about 20 ms a scan
/// (InkBoy's idea, github.com/kuslota/InkBoy, MIT, written again here).
const FAST_LUT: [u8; LUT_BYTES] = {
    let mut t = [0u8; LUT_BYTES];
    t[12] = 0b10 << 6;
    t[24] = 0b01 << 6;
    t[60] = 1;
    let mut i = 144;
    while i < 150 {
        t[i] = (2 << 4) | 2;
        i += 1;
    }
    t
};

/// Why the driver could not be created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelInitError {
    Rail(RailError),
    Gpio(EspError),
}

impl core::fmt::Display for PanelInitError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            PanelInitError::Rail(e) => write!(f, "panel rail: {e}"),
            PanelInitError::Gpio(e) => write!(f, "panel pins: {e}"),
        }
    }
}

impl std::error::Error for PanelInitError {}

impl From<EspError> for PanelInitError {
    fn from(e: EspError) -> Self {
        PanelInitError::Gpio(e)
    }
}

/// Where the time of one successful `present` went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresentReport {
    pub requested: RefreshMode,
    /// What was done: a `Partial` without a known previous image becomes `Full`.
    pub used: RefreshMode,
    /// Rail on and settled.
    pub rail: Duration,
    /// Creating the SPI driver.
    pub spi_setup: Duration,
    /// Reset, soft reset and setup.
    pub init: Duration,
    /// The half turn of the frame into the upload buffer.
    pub rotate: Duration,
    /// Both planes; with a window the new plane is only `uploaded_rows` rows.
    pub upload: Duration,
    /// Rows of the new plane that were uploaded (200 without a window or for a `Full`).
    pub uploaded_rows: usize,
    /// From the update command until BUSY fell.
    pub update: Duration,
    /// Parking the signals and switching the rail off.
    pub teardown: Duration,
    pub total: Duration,
    /// BUSY was high right after the update command (the interrupt wait was needed).
    pub busy_high_after_update: bool,
    /// Wake-ups of the waiting task by the BUSY interrupt.
    pub busy_wakeups: u32,
    /// Scans of a `Fast` update (0 for the other kinds), the closing scan not counted.
    pub scans: u32,
    /// The drive planner's time in a `Fast` update (`nota_core::ink`).
    pub planner: Duration,
}

/// A fast session that is open: the SPI device (20 MHz), whether the analog supply is on, and
/// when the last scan ended (`P_DRAW_HOLD` counts from there).
struct Held<'d> {
    spi: SpiDeviceDriver<'d, SpiDriver<'d>>,
    analog_on: bool,
    last: Instant,
}

/// A session that is open up to the end of the controller's setup (rail on, SPI driver up, reset
/// and init done) and waits for the planes.
struct Ready<'d> {
    spi: SpiDeviceDriver<'d, SpiDriver<'d>>,
    rail: Duration,
    spi_setup: Duration,
    init: Duration,
}

/// The panel with its rail, SPI host and pins. Not `Send`: the BUSY wait notifies the task that
/// created it, which is the `ui` thread.
pub struct PlatformPanel<'d> {
    // First, so that it is dropped before the peripherals it was made from (see `open`).
    ready: Option<Ready<'d>>,
    held: Option<Held<'d>>,
    spi: SPI2<'d>,
    sclk: Gpio12<'d>,
    mosi: Gpio13<'d>,
    cs: Gpio11<'d>,
    busy: PinDriver<'d, Input>,
    wake: Notification,
    rail: Rail,
    /// The frame being uploaded, turned for the board.
    turned: Box<Frame>,
    /// The last frame shown, turned the same way.
    previous: Box<[u8; FRAME_BYTES]>,
    previous_valid: bool,
    /// The fast flow's drive state, made at the first fast update of a session and dropped with it.
    fast: Option<Box<Fast>>,
    busy_timeout: Duration,
    presents: u32,
    last_report: Option<PresentReport>,
    last_error: Option<EspError>,
}

fn set_level(pin: i32, level: u32) {
    // SAFETY: only writes the output level of a panel pin that was configured as an output; the
    // call fails only for an invalid pin number, which the board constants rule out.
    let _ = unsafe { sys::gpio_set_level(pin, level) };
}

/// Drives the pin low as a plain output without a pull resistor (a pull-up on a pin driven low
/// would waste about 70 µA).
fn park_low(pin: i32) -> Result<(), EspError> {
    power::set_output(pin, 0)?;
    // SAFETY: plain GPIO configuration of a pin number of this board.
    sys::esp!(unsafe { sys::gpio_set_pull_mode(pin, sys::gpio_pull_mode_t_GPIO_FLOATING) })
}

fn map_error(e: EspError) -> PanelError {
    if e.code() == sys::ESP_ERR_TIMEOUT {
        PanelError::Timeout
    } else {
        PanelError::Bus
    }
}

impl<'d> PlatformPanel<'d> {
    /// Takes the panel rail, the SPI host and the panel pins. The rail is off and every output
    /// signal is parked low when it returns.
    pub fn new(
        spi: SPI2<'d>,
        sclk: Gpio12<'d>,
        mosi: Gpio13<'d>,
        cs: Gpio11<'d>,
        busy: Gpio8<'d>,
    ) -> Result<Self, PanelInitError> {
        let rail = Rail::panel().map_err(PanelInitError::Rail)?;
        let mut busy = PinDriver::input(busy, Pull::Floating)?;
        busy.set_interrupt_type(InterruptType::NegEdge)?;
        let wake = Notification::new();
        let notifier = wake.notifier();
        // SAFETY: the callback runs in interrupt context and only notifies the task that created
        // `wake` (this thread, which owns the panel and waits in `Link::wait_idle`); it calls no
        // blocking or allocating API. The notifier does not outlive that task because the panel
        // is `!Send` (`Notification` is `!Send`).
        unsafe {
            busy.subscribe(move || {
                let _ = notifier.notify_and_yield(NonZeroU32::MIN);
            })?;
        }
        let panel = Self {
            ready: None,
            held: None,
            spi,
            sclk,
            mosi,
            cs,
            busy,
            wake,
            rail,
            turned: Box::new(Frame::white()),
            previous: Box::new([0xFF; FRAME_BYTES]),
            previous_valid: false,
            fast: None,
            busy_timeout: BUSY_TIMEOUT,
            presents: 0,
            last_report: None,
            last_error: None,
        };
        for pin in board::PINS_PANEL_OUT {
            park_low(pin)?;
        }
        Ok(panel)
    }

    /// Replaces the BUSY time limit (a test of the error path only; the default is
    /// [`BUSY_TIMEOUT`]).
    pub fn set_busy_timeout(&mut self, timeout: Duration) {
        self.busy_timeout = timeout;
    }

    /// Number of `present` calls so far, successful or not.
    pub fn presents(&self) -> u32 {
        self.presents
    }

    /// The report of the last successful `present`.
    pub fn last_report(&self) -> Option<&PresentReport> {
        self.last_report.as_ref()
    }

    /// The error of the last failed `present`, until the next success.
    pub fn last_error(&self) -> Option<EspError> {
        self.last_error
    }

    /// Whether the panel rail is on (it is not between two `present` calls).
    pub fn rail_is_on(&self) -> bool {
        self.rail.is_on()
    }

    /// The rail pin as read back from the pad.
    pub fn rail_pad_level(&self) -> u32 {
        self.rail.pad_level()
    }

    /// Rail on, SPI driver up, reset and init: the part of a session that does not need the frame.
    fn open(&mut self) -> Result<Ready<'d>, EspError> {
        self.open_at(SPI_HZ)
    }

    /// [`open`](Self::open) with the SPI clock `hz`.
    fn open_at(&mut self, hz: u32) -> Result<Ready<'d>, EspError> {
        let stage = Instant::now();
        self.rail.on()?;
        let rail = stage.elapsed();

        let stage = Instant::now();
        let bus = DriverConfig::new().dma(Dma::Auto(FRAME_BYTES + 8));
        let device = SpiConfig::new().baudrate(hz.Hz()).write_only(true);
        // SAFETY: the peripherals are small handles, not storage: the reborrows are copies of
        // them whose lifetime is stretched to `'d` so that the driver can wait in `self.ready`.
        // `ready` is declared before them (dropped first), is dropped by `present` or `release`
        // before the pins are parked, and nothing else uses the peripherals while it exists.
        let (spi, sclk, mosi, cs) = unsafe {
            (
                core::mem::transmute::<SPI2<'_>, SPI2<'d>>(self.spi.reborrow()),
                core::mem::transmute::<Gpio12<'_>, Gpio12<'d>>(self.sclk.reborrow()),
                core::mem::transmute::<Gpio13<'_>, Gpio13<'d>>(self.mosi.reborrow()),
                core::mem::transmute::<Gpio11<'_>, Gpio11<'d>>(self.cs.reborrow()),
            )
        };
        let spi_device = SpiDeviceDriver::new_single(
            spi,
            sclk,
            mosi,
            None::<AnyIOPin>,
            Some(cs),
            &bus,
            &device,
        )?;
        let spi_setup = stage.elapsed();
        let mut link = Link {
            spi: spi_device,
            busy: &mut self.busy,
            wake: &self.wake,
            timeout: self.busy_timeout,
            wakeups: 0,
        };

        let stage = Instant::now();
        link.init()?;
        let init = stage.elapsed();
        Ok(Ready {
            spi: link.spi,
            rail,
            spi_setup,
            init,
        })
    }

    /// Opens the session ahead of the first frame (rail on, reset, init; about 80 ms), so that
    /// this time passes while the card is read. The rail stays on until [`present`](Panel::present)
    /// or [`release`](Self::release). On an error the panel is powered down again.
    pub fn prepare(&mut self) -> Result<(), PanelError> {
        if self.ready.is_some() || self.held.is_some() {
            return Ok(());
        }
        match self.open() {
            Ok(ready) => {
                self.ready = Some(ready);
                Ok(())
            }
            Err(e) => {
                self.last_error = Some(e);
                if let Err(down) = self.power_down() {
                    log::error!("panel not fully powered down: {down}");
                }
                Err(map_error(e))
            }
        }
    }

    /// Ends a prepared session that no frame will use: the signals are parked low and the rail is
    /// switched off. Does nothing when no session is open.
    pub fn release(&mut self) {
        if self.ready.take().is_none() {
            return;
        }
        if let Err(e) = self.power_down() {
            log::error!("panel not fully powered down: {e}");
        }
    }

    fn transfer(
        &mut self,
        frame: &Frame,
        requested: RefreshMode,
        window: Option<RowRange>,
        started: Instant,
    ) -> Result<PresentReport, EspError> {
        let used = match requested {
            RefreshMode::Partial if self.previous_valid => RefreshMode::Partial,
            _ => RefreshMode::Full,
        };
        let stage = Instant::now();
        frame.rotate_half_turn_into(&mut self.turned);
        let rotate = stage.elapsed();
        // The window is not used. The rail is off between frames, so the rows of the
        // new plane outside it are undefined and a partial update showed them as static.
        let _ = window;
        let rows = RowRange::ALL;
        let Ready {
            spi,
            rail,
            spi_setup,
            init,
        } = match self.ready.take() {
            Some(ready) => ready,
            None => self.open()?,
        };
        let mut link = Link {
            spi,
            busy: &mut self.busy,
            wake: &self.wake,
            timeout: self.busy_timeout,
            wakeups: 0,
        };

        let stage = Instant::now();
        let new = self.turned.as_bytes();
        let previous = match used {
            RefreshMode::Partial => &*self.previous,
            RefreshMode::Full | RefreshMode::Fast { .. } => new,
        };
        link.upload(new, previous, rows)?;
        let upload = stage.elapsed();

        let stage = Instant::now();
        let busy_high_after_update = link.update(used)?;
        let update = stage.elapsed();
        link.command(CMD_DEEP_SLEEP, &[0x01])?;

        Ok(PresentReport {
            requested,
            used,
            rail,
            spi_setup,
            init,
            rotate,
            upload,
            uploaded_rows: rows.height(),
            update,
            teardown: Duration::ZERO,
            total: started.elapsed(),
            busy_high_after_update,
            busy_wakeups: link.wakeups,
            scans: 0,
            planner: Duration::ZERO,
        })
    }

    /// A `Fast` update (see the module text): opens the held session when none is open, drives
    /// `frame` into it and leaves it open. The caller handles an error with [`fail_held`].
    ///
    /// [`fail_held`]: Self::fail_held
    fn fast_transfer(
        &mut self,
        frame: &Frame,
        scans: u8,
        started: Instant,
    ) -> Result<PresentReport, EspError> {
        self.release();
        let stage = Instant::now();
        frame.rotate_half_turn_into(&mut self.turned);
        let rotate = stage.elapsed();
        let (mut rail, mut spi_setup, mut init) = (Duration::ZERO, Duration::ZERO, Duration::ZERO);
        let spi = match self.held.take() {
            Some(held) => held.spi,
            None => {
                let ready = self.open_at(SPI_FAST_HZ)?;
                (rail, spi_setup, init) = (ready.rail, ready.spi_setup, ready.init);
                let mut link = Link {
                    spi: ready.spi,
                    busy: &mut self.busy,
                    wake: &self.wake,
                    timeout: self.busy_timeout,
                    wakeups: 0,
                };
                let stage = Instant::now();
                link.enter_fast()?;
                init += stage.elapsed();
                let fast = self.fast.get_or_insert_with(|| Box::new(Fast::new()));
                fast.seed(&self.previous);
                link.spi
            }
        };
        let mut link = Link {
            spi,
            busy: &mut self.busy,
            wake: &self.wake,
            timeout: self.busy_timeout,
            wakeups: 0,
        };
        let fast = self.fast.get_or_insert_with(|| Box::new(Fast::new()));
        let stage = Instant::now();
        let mut update = Duration::ZERO;
        let drove = fast.show(self.turned.as_bytes(), scans, |black, white| {
            let scan = Instant::now();
            let result = link.scan(black, white);
            update += scan.elapsed();
            result
        })?;
        let wakeups = link.wakeups;
        self.held = Some(Held {
            spi: link.spi,
            analog_on: true,
            last: Instant::now(),
        });
        Ok(PresentReport {
            requested: RefreshMode::Fast { scans },
            used: RefreshMode::Fast { scans },
            rail,
            spi_setup,
            init,
            rotate,
            upload: Duration::ZERO,
            uploaded_rows: HEIGHT,
            update,
            teardown: Duration::ZERO,
            total: started.elapsed(),
            busy_high_after_update: true,
            busy_wakeups: wakeups,
            scans: drove.scans,
            planner: stage.elapsed().saturating_sub(update),
        })
    }

    /// Ends the held session of the fast flow: analog supply off (only while it is on), the
    /// controller's deep sleep, the SPI driver down, the signals parked and the rail off. The rail
    /// is off when it returns, also on error; does nothing when no session is held.
    fn end_held(&mut self) -> Result<(), EspError> {
        let Some(held) = self.held.take() else {
            return Ok(());
        };
        self.fast = None;
        let mut link = Link {
            spi: held.spi,
            busy: &mut self.busy,
            wake: &self.wake,
            timeout: self.busy_timeout,
            wakeups: 0,
        };
        let mut result = Ok(());
        if held.analog_on {
            result = link.run_fast(UPDATE_ANALOG_OFF);
        }
        result = result.and(link.command(CMD_DEEP_SLEEP, &[0x01]));
        drop(link);
        let down = self.power_down();
        result.and(down)
    }

    /// A fast update failed: the session is dropped without the polite steps and the rail goes
    /// off. The picture on the panel is unknown.
    fn fail_held(&mut self) {
        self.held = None;
        self.fast = None;
        if let Err(e) = self.power_down() {
            log::error!("panel not fully powered down: {e}");
        }
    }

    /// How long ago the last fast scan ended; `None` when no session is held. The `ui` thread
    /// ends the session `P_DRAW_HOLD` after it.
    pub fn held_for(&self) -> Option<Duration> {
        self.held.as_ref().map(|held| held.last.elapsed())
    }

    /// Parks the signals low around switching the rail off. RST goes last: low while the
    /// controller is still powered would only wake it from its deep sleep.
    fn power_down(&mut self) -> Result<(), EspError> {
        let mut result = Ok(());
        for pin in board::PINS_PANEL_OUT {
            if pin != board::PIN_PANEL_RST {
                result = result.and(park_low(pin));
            }
        }
        result = result.and(self.rail.off());
        result.and(park_low(board::PIN_PANEL_RST))
    }
}

impl Panel for PlatformPanel<'_> {
    fn settle(&mut self) -> Result<(), PanelError> {
        self.end_held().map_err(|e| {
            self.last_error = Some(e);
            self.previous_valid = false;
            map_error(e)
        })
    }

    fn is_held(&self) -> bool {
        self.held.is_some()
    }

    fn present(
        &mut self,
        frame: &Frame,
        mode: RefreshMode,
        window: Option<RowRange>,
    ) -> Result<(), PanelError> {
        let started = Instant::now();
        self.presents += 1;
        if let (RefreshMode::Fast { scans }, true) = (mode, self.previous_valid) {
            return match self.fast_transfer(frame, scans, started) {
                Ok(report) => {
                    self.previous.copy_from_slice(self.turned.as_bytes());
                    self.last_report = Some(report);
                    self.last_error = None;
                    Ok(())
                }
                Err(e) => {
                    self.fail_held();
                    self.previous_valid = false;
                    self.last_error = Some(e);
                    Err(map_error(e))
                }
            };
        }
        if let Err(e) = self.end_held() {
            log::error!("panel session not ended cleanly: {e}");
        }
        let outcome = self.transfer(frame, mode, window, started);
        let stage = Instant::now();
        let torn_down = self.power_down();
        let teardown = stage.elapsed();
        if let Err(e) = torn_down {
            log::error!("panel not fully powered down: {e}");
        }
        match (outcome, torn_down) {
            (Ok(mut report), Ok(())) => {
                report.teardown = teardown;
                report.total = started.elapsed();
                self.previous.copy_from_slice(self.turned.as_bytes());
                self.previous_valid = true;
                self.last_report = Some(report);
                self.last_error = None;
                Ok(())
            }
            (outcome, torn_down) => {
                self.previous_valid = false;
                let e = outcome
                    .err()
                    .or(torn_down.err())
                    .unwrap_or(EspError::from_infallible::<{ sys::ESP_FAIL }>());
                self.last_error = Some(e);
                Err(map_error(e))
            }
        }
    }
}

/// One session's view of the controller: the SPI device, BUSY and its notification.
struct Link<'s, 'a, 'd> {
    spi: SpiDeviceDriver<'s, SpiDriver<'s>>,
    busy: &'a mut PinDriver<'d, Input>,
    wake: &'a Notification,
    timeout: Duration,
    wakeups: u32,
}

impl Link<'_, '_, '_> {
    fn command(&mut self, command: u8, data: &[u8]) -> Result<(), EspError> {
        set_level(board::PIN_PANEL_DC, 0);
        self.spi.write(&[command])?;
        if !data.is_empty() {
            set_level(board::PIN_PANEL_DC, 1);
            self.spi.write(data)?;
        }
        Ok(())
    }

    fn reset_pulse(&self) {
        set_level(board::PIN_PANEL_RST, 1);
        std::thread::sleep(RESET_HIGH);
        set_level(board::PIN_PANEL_RST, 0);
        std::thread::sleep(RESET_LOW);
        set_level(board::PIN_PANEL_RST, 1);
        std::thread::sleep(RESET_HIGH);
    }

    /// Waits until BUSY is low. The task sleeps on a notification from the falling-edge
    /// interrupt; the level is checked again after arming the interrupt so no edge is lost.
    fn wait_idle(&mut self) -> Result<(), EspError> {
        let started = Instant::now();
        loop {
            if !self.busy.is_high() {
                self.busy.disable_interrupt()?;
                return Ok(());
            }
            self.busy.enable_interrupt()?;
            if !self.busy.is_high() {
                continue;
            }
            let left = self.timeout.saturating_sub(started.elapsed());
            if left.is_zero() {
                self.busy.disable_interrupt()?;
                return Err(EspError::from_infallible::<{ sys::ESP_ERR_TIMEOUT }>());
            }
            let ticks = TickType::new_millis(left.as_millis() as u64).ticks();
            if self.wake.wait(ticks).is_some() {
                self.wakeups += 1;
            }
        }
    }

    /// Reset, soft reset and the setup for a 200 × 200 panel with the cursor at the origin.
    fn init(&mut self) -> Result<(), EspError> {
        self.reset_pulse();
        self.wait_idle()?;
        self.command(CMD_SOFT_RESET, &[])?;
        self.wait_idle()?;
        self.command(CMD_DRIVER_OUTPUT, &[(HEIGHT - 1) as u8, 0x00, 0x00])?;
        self.command(CMD_DATA_ENTRY, &[0x03])?;
        self.command(CMD_RAM_X_RANGE, &[0x00, (WIDTH / 8 - 1) as u8])?;
        self.set_y_range(RowRange::ALL)?;
        self.command(CMD_BORDER, &[0x05])?;
        self.command(CMD_TEMP_SENSOR, &[0x80])?;
        self.set_cursor(0)
    }

    /// The rows a RAM write may touch; the Y address wraps inside them.
    fn set_y_range(&mut self, rows: RowRange) -> Result<(), EspError> {
        self.command(
            CMD_RAM_Y_RANGE,
            &[rows.first as u8, 0x00, rows.last as u8, 0x00],
        )
    }

    /// The address counters at the first byte of `row`.
    fn set_cursor(&mut self, row: usize) -> Result<(), EspError> {
        self.command(CMD_RAM_X_COUNTER, &[0x00])?;
        self.command(CMD_RAM_Y_COUNTER, &[row as u8, 0x00])
    }

    /// Writes `rows` of the new plane and the whole previous plane. Both planes are in the
    /// controller's orientation (already turned); `rows` names rows of that orientation.
    fn upload(
        &mut self,
        new: &[u8; FRAME_BYTES],
        previous: &[u8; FRAME_BYTES],
        rows: RowRange,
    ) -> Result<(), EspError> {
        let windowed = rows != RowRange::ALL;
        if windowed {
            self.set_y_range(rows)?;
        }
        self.set_cursor(rows.first)?;
        self.command(
            CMD_WRITE_NEW,
            &new[rows.first * ROW_BYTES..(rows.last + 1) * ROW_BYTES],
        )?;
        if windowed {
            self.set_y_range(RowRange::ALL)?;
        }
        self.set_cursor(0)?;
        self.command(CMD_WRITE_PREVIOUS, previous)
    }

    /// The fast session's start: the one-frame waveform, Waveshare's partial voltages, no
    /// automatic RAM exchange, then the analog supply on (about 91 ms).
    fn enter_fast(&mut self) -> Result<(), EspError> {
        self.command(CMD_BORDER, &[BORDER_FOLLOWS_VCOM])?;
        self.command(CMD_WRITE_LUT, &FAST_LUT)?;
        self.wait_idle()?;
        self.command(CMD_END_OPTION, &[END_OPTION])?;
        self.command(CMD_GATE_VOLTAGE, &[GATE_VOLTAGE])?;
        self.command(CMD_SOURCE_VOLTAGE, &SOURCE_VOLTAGE)?;
        self.command(CMD_WRITE_VCOM, &[VCOM])?;
        self.command(CMD_PARTIAL_OPTIONS, &[0u8; 10])?;
        self.run_fast(UPDATE_ANALOG_ON)
    }

    /// One scan: `black` in the RED plane, `white` in the BW plane (00 and 11 drive nothing),
    /// then the update from the waveform in the controller.
    fn scan(&mut self, black: &[u8], white: &[u8]) -> Result<(), EspError> {
        self.set_cursor(0)?;
        self.command(CMD_WRITE_PREVIOUS, black)?;
        self.set_cursor(0)?;
        self.command(CMD_WRITE_NEW, white)?;
        self.run_fast(UPDATE_SCAN)
    }

    /// An update command of the fast flow. A scan is over in about 20 ms, so BUSY is given 1 ms to
    /// rise before the wait for it to fall (the one place the driver spins).
    fn run_fast(&mut self, control: u8) -> Result<(), EspError> {
        self.command(CMD_UPDATE_CONTROL_2, &[control])?;
        self.command(CMD_ACTIVATE, &[])?;
        let deadline = Instant::now() + Duration::from_millis(1);
        while !self.busy.is_high() && Instant::now() < deadline {}
        self.wait_idle()
    }

    /// Runs the update and returns whether BUSY was high right after the command.
    fn update(&mut self, mode: RefreshMode) -> Result<bool, EspError> {
        let control = match mode {
            RefreshMode::Full | RefreshMode::Fast { .. } => UPDATE_FULL_OTP,
            RefreshMode::Partial => UPDATE_PARTIAL_OTP,
        };
        self.command(CMD_UPDATE_CONTROL_2, &[control])?;
        self.command(CMD_ACTIVATE, &[])?;
        let high = self.busy.is_high();
        self.wait_idle()?;
        Ok(high)
    }
}

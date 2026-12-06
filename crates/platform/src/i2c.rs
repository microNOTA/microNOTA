// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The shared I2C bus: one master bus on I2C port 0 for the ES8311, the
//! PCF85063 and the SHTC3, created through the ESP-IDF new-driver API (`i2c_new_master_bus`).

use core::cell::Cell;
use core::marker::PhantomData;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use esp_idf_svc::sys::{self, EspError};

use crate::board;

/// Standard-mode clock the plan started with. The clock chip does not work reliably at this
/// speed on this board (measured: 10 failures in 18 reads, against 0 in 100 at 300 kHz).
pub const STANDARD_HZ: u32 = 100_000;
/// Clock of the PCF85063 on the shared bus, as in the original firmware (measured with the battery
/// connected: 0 failures in 100 reads at 300 kHz, 100 kHz fails).
pub const RTC_HZ: u32 = 300_000;
/// Wait for one transaction, in milliseconds.
const TIMEOUT_MS: i32 = 100;
/// A failed transaction is repeated this many times (back-to-back transactions fail on this bus).
pub const MAX_RETRIES: u32 = 3;
/// Two transactions to one device start at least this far apart (a transaction right after
/// another one fails or returns wrong data on this bus; a 2 ms gap always worked).
pub const MIN_GAP: Duration = Duration::from_millis(2);
/// Pause before each repeat; a 2 ms gap always worked.
const RETRY_PAUSE: Duration = Duration::from_millis(2);
/// Pulses shorter than this many module clock cycles are filtered out (ESP-IDF's typical value).
const GLITCH_FILTER_CYCLES: u8 = 7;

/// The master bus on GPIO47 (SDA) / GPIO48 (SCL). Dropping it deletes the bus; every [`Device`]
/// borrows it, so devices are dropped first.
pub struct Bus {
    handle: sys::i2c_master_bus_handle_t,
    recovery: Recovery,
}

/// What [`Bus::new`] found on the lines before it created the bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recovery {
    /// SDA was held low: a slave was still in the middle of a transaction (a restart or a failed
    /// transfer interrupted it).
    pub sda_was_low: bool,
    /// SCL pulses sent to let the slave finish (at most 9).
    pub pulses: u8,
    /// SDA was released afterwards.
    pub released: bool,
}

const RECOVERY_PULSES: u8 = 9;
const HALF_PERIOD_US: u32 = 5;

/// Frees a slave that holds SDA low: up to nine clock pulses on SCL until SDA is released, then a
/// STOP condition. Works on the pins as plain open-drain GPIOs, so it runs before the bus exists.
fn recover_lines() -> Result<Recovery, EspError> {
    let (sda, scl) = (board::PINS_I2C[0], board::PINS_I2C[1]);
    // SAFETY: plain GPIO configuration and level reads/writes of two pins of this board, which no
    // driver owns at this point (the bus is created afterwards); the delay only busy-waits.
    unsafe {
        for pin in [sda, scl] {
            sys::esp!(sys::gpio_reset_pin(pin))?;
            sys::esp!(sys::gpio_set_pull_mode(
                pin,
                sys::gpio_pull_mode_t_GPIO_PULLUP_ONLY
            ))?;
            sys::esp!(sys::gpio_set_level(pin, 1))?;
            sys::esp!(sys::gpio_set_direction(
                pin,
                sys::gpio_mode_t_GPIO_MODE_INPUT_OUTPUT_OD
            ))?;
        }
        sys::esp_rom_delay_us(HALF_PERIOD_US);
        let sda_was_low = sys::gpio_get_level(sda) == 0;
        let mut pulses = 0;
        if sda_was_low {
            while pulses < RECOVERY_PULSES && sys::gpio_get_level(sda) == 0 {
                sys::esp!(sys::gpio_set_level(scl, 0))?;
                sys::esp_rom_delay_us(HALF_PERIOD_US);
                sys::esp!(sys::gpio_set_level(scl, 1))?;
                sys::esp_rom_delay_us(HALF_PERIOD_US);
                pulses += 1;
            }
            sys::esp!(sys::gpio_set_level(sda, 0))?;
            sys::esp_rom_delay_us(HALF_PERIOD_US);
            sys::esp!(sys::gpio_set_level(scl, 1))?;
            sys::esp_rom_delay_us(HALF_PERIOD_US);
            sys::esp!(sys::gpio_set_level(sda, 1))?;
            sys::esp_rom_delay_us(HALF_PERIOD_US);
        }
        let released = sys::gpio_get_level(sda) != 0;
        for pin in [sda, scl] {
            sys::esp!(sys::gpio_reset_pin(pin))?;
        }
        Ok(Recovery {
            sda_was_low,
            pulses,
            released,
        })
    }
}

// SAFETY: the handle is owned by this value alone, and the ESP-IDF master driver serializes the
// transactions of one bus with its own lock, so any thread may use the handle.
unsafe impl Send for Bus {}
// SAFETY: as for `Send`; the handle is only passed to driver calls, which take the bus lock, and
// the recovery record is never changed after creation.
unsafe impl Sync for Bus {}

impl Bus {
    /// Creates the bus; `internal_pullup` adds the ESP32-S3's weak pull-ups to the board's own.
    pub fn new(internal_pullup: bool) -> Result<Self, EspError> {
        let recovery = recover_lines()?;
        // SAFETY: the configuration struct holds only integers, one union of integers and
        // bitfields, so all-zero bytes are a valid value; every field the driver needs is set
        // below, and the zeroed ones mean "default" (interrupt priority, queue depth, no pull-up).
        let mut config: sys::i2c_master_bus_config_t = unsafe { core::mem::zeroed() };
        config.i2c_port = 0;
        config.sda_io_num = board::PINS_I2C[0];
        config.scl_io_num = board::PINS_I2C[1];
        config.__bindgen_anon_1.clk_source = sys::soc_periph_i2c_clk_src_t_I2C_CLK_SRC_DEFAULT;
        config.glitch_ignore_cnt = GLITCH_FILTER_CYCLES;
        config
            .flags
            .set_enable_internal_pullup(u32::from(internal_pullup));
        let mut handle: sys::i2c_master_bus_handle_t = core::ptr::null_mut();
        // SAFETY: `config` and `handle` are valid for the call; the driver copies the config.
        sys::esp!(unsafe { sys::i2c_new_master_bus(&config, &mut handle) })?;
        Ok(Self { handle, recovery })
    }

    /// What the line recovery at creation found (log it at every boot).
    pub fn recovery(&self) -> Recovery {
        self.recovery
    }

    /// The raw bus handle, for C drivers that create their own device on the shared bus (the
    /// codec's control interface).
    pub(crate) fn raw_handle(&self) -> sys::i2c_master_bus_handle_t {
        self.handle
    }

    /// `Ok(true)` if a device acknowledges its 7-bit address, `Ok(false)` if nobody does.
    pub fn probe(&self, address: u8) -> Result<bool, EspError> {
        // SAFETY: `self.handle` is a live bus handle.
        let code = unsafe { sys::i2c_master_probe(self.handle, u16::from(address), TIMEOUT_MS) };
        match code {
            sys::ESP_OK => Ok(true),
            sys::ESP_ERR_NOT_FOUND => Ok(false),
            other => sys::esp!(other).map(|()| true),
        }
    }

    /// Adds a device with its own clock; the driver switches the clock per transaction.
    pub fn device(&self, address: u8, scl_hz: u32) -> Result<Device<'_>, EspError> {
        self.device_with_wait(address, scl_hz, 0)
    }

    /// [`Bus::device`] with the hardware SCL time-out in microseconds (`0` = the driver's default).
    pub fn device_with_wait(
        &self,
        address: u8,
        scl_hz: u32,
        scl_wait_us: u32,
    ) -> Result<Device<'_>, EspError> {
        let config = sys::i2c_device_config_t {
            dev_addr_length: sys::i2c_addr_bit_len_t_I2C_ADDR_BIT_LEN_7,
            device_address: u16::from(address),
            scl_speed_hz: scl_hz,
            scl_wait_us,
            flags: Default::default(),
        };
        let mut handle: sys::i2c_master_dev_handle_t = core::ptr::null_mut();
        // SAFETY: `self.handle` is a live bus; `config` and `handle` are valid for the call.
        sys::esp!(unsafe { sys::i2c_master_bus_add_device(self.handle, &config, &mut handle) })?;
        Ok(Device {
            handle,
            counters: Counters::default(),
            min_gap: Cell::new(MIN_GAP),
            last_end: Cell::new(None),
            _bus: PhantomData,
        })
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        // SAFETY: the handle is live and no device borrows it any more. A failure leaves nothing
        // to recover, the bus is leaked.
        let _ = unsafe { sys::i2c_del_master_bus(self.handle) };
    }
}

/// One device on the bus, addressed by its 7-bit address.
pub struct Device<'b> {
    handle: sys::i2c_master_dev_handle_t,
    counters: Counters,
    min_gap: Cell<Duration>,
    last_end: Cell<Option<Instant>>,
    _bus: PhantomData<&'b Bus>,
}

#[derive(Default)]
struct Counters {
    transactions: AtomicU32,
    retries: AtomicU32,
    failures: AtomicU32,
}

/// What the retrying calls of one [`Device`] have done so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DeviceStats {
    /// Calls of `write_retrying` and `write_read_retrying`.
    pub transactions: u32,
    /// Extra attempts after a failed one (each preceded by a 2 ms pause).
    pub retries: u32,
    /// Calls that still failed after `MAX_RETRIES` extra attempts.
    pub failures: u32,
}

// SAFETY: see `Bus`; the handle belongs to this value alone.
unsafe impl Send for Device<'_> {}

impl Device<'_> {
    /// Writes `bytes` in one transaction.
    pub fn write(&self, bytes: &[u8]) -> Result<(), EspError> {
        // SAFETY: the handle is live; the pointer and length describe `bytes`.
        sys::esp!(unsafe {
            sys::i2c_master_transmit(self.handle, bytes.as_ptr(), bytes.len(), TIMEOUT_MS)
        })
    }

    /// Writes `bytes`, then reads `buffer.len()` bytes after a repeated start.
    pub fn write_read(&self, bytes: &[u8], buffer: &mut [u8]) -> Result<(), EspError> {
        // SAFETY: the handle is live; both pointers and lengths describe the given slices.
        sys::esp!(unsafe {
            sys::i2c_master_transmit_receive(
                self.handle,
                bytes.as_ptr(),
                bytes.len(),
                buffer.as_mut_ptr(),
                buffer.len(),
                TIMEOUT_MS,
            )
        })
    }
}

impl Device<'_> {
    /// [`Device::write`], repeated up to `MAX_RETRIES` times after a 2 ms pause when it fails.
    pub fn write_retrying(&self, bytes: &[u8]) -> Result<(), EspError> {
        self.retrying(|| self.write(bytes))
    }

    /// [`Device::write_read`], repeated up to `MAX_RETRIES` times after a 2 ms pause when it fails.
    pub fn write_read_retrying(&self, bytes: &[u8], buffer: &mut [u8]) -> Result<(), EspError> {
        self.retrying(|| self.write_read(bytes, buffer))
    }

    /// Changes the minimum gap between the transactions of the retrying calls (measurements only).
    pub fn set_min_gap(&self, gap: Duration) {
        self.min_gap.set(gap);
    }

    /// Waits (spinning: the gap is at most 2 ms) until `min_gap` has passed since the last
    /// transaction of the retrying calls ended.
    fn pace(&self) {
        if let Some(end) = self.last_end.get() {
            while end.elapsed() < self.min_gap.get() {
                core::hint::spin_loop();
            }
        }
    }

    pub fn stats(&self) -> DeviceStats {
        DeviceStats {
            transactions: self.counters.transactions.load(Ordering::Relaxed),
            retries: self.counters.retries.load(Ordering::Relaxed),
            failures: self.counters.failures.load(Ordering::Relaxed),
        }
    }

    fn retrying(&self, mut attempt: impl FnMut() -> Result<(), EspError>) -> Result<(), EspError> {
        self.counters.transactions.fetch_add(1, Ordering::Relaxed);
        self.pace();
        let mut result = attempt();
        self.last_end.set(Some(Instant::now()));
        for _ in 0..MAX_RETRIES {
            if result.is_ok() {
                return result;
            }
            self.counters.retries.fetch_add(1, Ordering::Relaxed);
            std::thread::sleep(RETRY_PAUSE);
            self.pace();
            result = attempt();
            self.last_end.set(Some(Instant::now()));
        }
        if result.is_err() {
            self.counters.failures.fetch_add(1, Ordering::Relaxed);
        }
        result
    }
}

impl Drop for Device<'_> {
    fn drop(&mut self) {
        // SAFETY: the handle is live; a failure leaves nothing to recover.
        let _ = unsafe { sys::i2c_master_bus_rm_device(self.handle) };
    }
}

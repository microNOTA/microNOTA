// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Clock chip PCF85063A at I2C `0x51`, raw register access.
//!
//! Register map (NXP PCF85063A data sheet, section 7.1, confirmed on the board): Control_1 `0x00`,
//! Control_2 `0x01`, Offset `0x02`, RAM_byte `0x03`, Seconds `0x04` (bit 7 = OS), Minutes `0x05`,
//! Hours `0x06`, Days `0x07`, Weekdays `0x08`, Months `0x09`, Years `0x0A`, then the alarm
//! (`0x0B..=0x0F`, bit 7 of each = field off; `AIE`/`AF` in Control_2) and the timer.
//! The BCD and calendar rules live in `nota-core` (see `nota_core`).
//!
//! [`Pcf85063`] is the raw register access (the device checks use it); [`PlatformRtc`] implements
//! `nota_core::Rtc` on top of it: bounded retries, the double read, the read-back. The
//! reminder alarm is on both; INT is wired to GPIO5.

use std::time::Duration;

use esp_idf_svc::sys::EspError;
use nota_core::rtc::{
    confirm, decode, encode, UtcFields, AGREE_SECS, ALARM_LEN, ALARM_OFF, ALARM_REG,
};
use nota_core::{Rtc, RtcError, RtcReading, UnixSecs};

use crate::i2c::{Bus, Device, DeviceStats, RTC_HZ};

pub const ADDRESS: u8 = 0x51;
pub const REG_CONTROL_1: u8 = 0x00;
pub const REG_CONTROL_2: u8 = 0x01;
/// Control_2 bit 7: alarm interrupt enable (INT is low while `AF` is set).
pub const AIE: u8 = 0x80;
/// Control_2 bit 6: alarm flag, set by a match and cleared by writing 0 (a 1 leaves it alone).
pub const AF: u8 = 0x40;
pub const REG_SECONDS: u8 = 0x04;
/// Control_1 bit 0: oscillator load capacitance, 1 = 12.5 pF (as found on this board).
pub const CAP_SEL: u8 = 0x01;
/// Writing this to Control_1 is the software reset (data sheet 7.2.1.3): it stops the oscillator
/// (OS flag set), clears the time registers and CAP_SEL.
pub const SOFTWARE_RESET: u8 = 0x58;
/// Control_1 through Years.
pub const READ_LEN: usize = 11;
/// Seconds through Years.
pub const TIME_LEN: usize = 7;

pub struct Pcf85063<'b> {
    device: Device<'b>,
}

impl<'b> Pcf85063<'b> {
    pub fn new(bus: &'b Bus) -> Result<Self, EspError> {
        Self::with_clock(bus, RTC_HZ)
    }

    pub fn with_clock(bus: &'b Bus, scl_hz: u32) -> Result<Self, EspError> {
        Ok(Self {
            device: bus.device(ADDRESS, scl_hz)?,
        })
    }

    /// [`Pcf85063::with_clock`] with a hardware SCL time-out in microseconds (`0` = default).
    pub fn with_config(bus: &'b Bus, scl_hz: u32, scl_wait_us: u32) -> Result<Self, EspError> {
        Ok(Self {
            device: bus.device_with_wait(ADDRESS, scl_hz, scl_wait_us)?,
        })
    }

    /// Registers `0x00..=0x0A` in one transaction.
    pub fn read_registers(&self) -> Result<[u8; READ_LEN], EspError> {
        let mut registers = [0u8; READ_LEN];
        self.device.write_read(&[REG_CONTROL_1], &mut registers)?;
        Ok(registers)
    }

    /// Writes Seconds through Years (`0x04..=0x0A`) in one transaction. Bit 7 of `time[0]` is the
    /// OS flag and is written as given.
    pub fn write_time_registers(&self, time: &[u8; TIME_LEN]) -> Result<(), EspError> {
        let mut frame = [0u8; TIME_LEN + 1];
        frame[0] = REG_SECONDS;
        frame[1..].copy_from_slice(time);
        self.device.write(&frame)
    }
}

impl Pcf85063<'_> {
    /// Seconds through Years (`0x04..=0x0A`) with the bus retries.
    pub fn read_time(&self) -> Result<[u8; TIME_LEN], EspError> {
        let mut time = [0u8; TIME_LEN];
        self.device.write_read_retrying(&[REG_SECONDS], &mut time)?;
        Ok(time)
    }

    /// [`Pcf85063::write_time_registers`] with the bus retries.
    pub fn write_time(&self, time: &[u8; TIME_LEN]) -> Result<(), EspError> {
        let mut frame = [0u8; TIME_LEN + 1];
        frame[0] = REG_SECONDS;
        frame[1..].copy_from_slice(time);
        self.device.write_retrying(&frame)
    }

    pub fn read_control_1(&self) -> Result<u8, EspError> {
        let mut value = [0u8; 1];
        self.device
            .write_read_retrying(&[REG_CONTROL_1], &mut value)?;
        Ok(value[0])
    }

    pub fn write_control_1(&self, value: u8) -> Result<(), EspError> {
        self.device.write_retrying(&[REG_CONTROL_1, value])
    }

    pub fn read_control_2(&self) -> Result<u8, EspError> {
        let mut value = [0u8; 1];
        self.device
            .write_read_retrying(&[REG_CONTROL_2], &mut value)?;
        Ok(value[0])
    }

    fn write_control_2(&self, value: u8) -> Result<(), EspError> {
        self.device.write_retrying(&[REG_CONTROL_2, value])
    }

    /// `Second_alarm` to `Weekday_alarm` (`0x0B..=0x0F`).
    pub fn read_alarm_registers(&self) -> Result<[u8; ALARM_LEN], EspError> {
        let mut registers = [0u8; ALARM_LEN];
        self.device
            .write_read_retrying(&[ALARM_REG], &mut registers)?;
        Ok(registers)
    }

    /// Sets the alarm to `alarm`, or switches it off with `None`. Three transactions: `AIE` off
    /// and `AF` cleared (so a half-written alarm or a stale match never reaches INT), the five
    /// alarm registers, then `AIE` on. Other Control_2 bits are kept. The old flag is cleared:
    /// the caller has dealt with a due alarm before it sets the next one.
    pub fn set_alarm(&self, alarm: Option<UtcFields>) -> Result<(), EspError> {
        let control = self.read_control_2()?;
        self.write_control_2(control & !(AIE | AF))?;
        let registers = alarm.map_or(ALARM_OFF, UtcFields::registers);
        let mut frame = [0u8; ALARM_LEN + 1];
        frame[0] = ALARM_REG;
        frame[1..].copy_from_slice(&registers);
        self.device.write_retrying(&frame)?;
        if alarm.is_some() {
            self.write_control_2((control & !AF) | AIE)?;
        }
        Ok(())
    }

    /// Clears the alarm flag, which lets INT go high again. Nothing else changes.
    pub fn clear_alarm_flag(&self) -> Result<(), EspError> {
        let control = self.read_control_2()?;
        self.write_control_2(control & !AF)
    }

    /// `true` while the alarm flag is set (a match happened and has not been cleared).
    pub fn alarm_pending(&self) -> Result<bool, EspError> {
        Ok(self.read_control_2()? & AF != 0)
    }

    pub fn stats(&self) -> DeviceStats {
        self.device.stats()
    }

    /// Changes the minimum gap between transactions (measurements only; the default is
    /// `i2c::MIN_GAP`).
    pub fn set_min_gap(&self, gap: Duration) {
        self.device.set_min_gap(gap);
    }
}

/// What [`PlatformRtc::configure`] found and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChipConfig {
    /// Control_1 as read (two reads agreed).
    pub control_1: u8,
    /// CAP_SEL was clear and has been set.
    pub cap_sel_restored: bool,
}

/// `nota_core::Rtc` on the PCF85063. The chip holds UTC in
/// 24-hour mode.
pub struct PlatformRtc<'b> {
    chip: Pcf85063<'b>,
}

impl<'b> PlatformRtc<'b> {
    pub fn new(bus: &'b Bus) -> Result<Self, EspError> {
        Ok(Self {
            chip: Pcf85063::new(bus)?,
        })
    }

    /// The raw chip, for bring-up tests that need registers the trait does not offer.
    pub fn chip(&self) -> &Pcf85063<'b> {
        &self.chip
    }

    /// Bus transactions, retries and failures so far (log them at every boot).
    pub fn stats(&self) -> DeviceStats {
        self.chip.stats()
    }

    /// Reads Control_1 twice (the value read once differed on this bus) and sets CAP_SEL
    /// if it is clear: the factory software left it at 1, and a chip that lost its power
    /// (reset state 0) would otherwise run on the wrong load capacitance. Nothing else in the
    /// register is changed. Call once per boot and log the result.
    pub fn configure(&mut self) -> Result<ChipConfig, RtcError> {
        let first = self.chip.read_control_1().map_err(|_| RtcError::Bus)?;
        let second = self.chip.read_control_1().map_err(|_| RtcError::Bus)?;
        let control_1 = if first == second {
            first
        } else {
            // A third read decides; the two disagreeing values are not trusted.
            self.chip.read_control_1().map_err(|_| RtcError::Bus)?
        };
        let cap_sel_restored = control_1 & CAP_SEL == 0;
        if cap_sel_restored {
            self.chip
                .write_control_1(control_1 | CAP_SEL)
                .map_err(|_| RtcError::Bus)?;
        }
        Ok(ChipConfig {
            control_1,
            cap_sel_restored,
        })
    }

    /// [`Pcf85063::set_alarm`], then a read-back: the five registers as written and `AIE` set
    /// exactly when there is an alarm, else `Verify`.
    pub fn set_alarm(&mut self, alarm: Option<UtcFields>) -> Result<(), RtcError> {
        self.chip.set_alarm(alarm).map_err(|_| RtcError::Bus)?;
        let registers = self
            .chip
            .read_alarm_registers()
            .map_err(|_| RtcError::Bus)?;
        let control = self.chip.read_control_2().map_err(|_| RtcError::Bus)?;
        let want = alarm.map_or(ALARM_OFF, UtcFields::registers);
        if registers == want && (control & AIE != 0) == alarm.is_some() {
            Ok(())
        } else {
            Err(RtcError::Verify)
        }
    }

    /// The clock part of the reset: the alarm off and its flag clear, then the
    /// chip's software reset (Control_1 `0x58`: oscillator stopped, OS flag set, time registers
    /// zero), then a read-back that must say the clock is not set, else `Verify`. The next boot
    /// finds the clock not set, as after a power-up without the cell.
    pub fn reset_clock(&mut self) -> Result<(), RtcError> {
        self.set_alarm(None)?;
        self.chip
            .write_control_1(SOFTWARE_RESET)
            .map_err(|_| RtcError::Bus)?;
        match self.read_once()? {
            RtcReading::Valid(_) => Err(RtcError::Verify),
            RtcReading::Stopped | RtcReading::Implausible => Ok(()),
        }
    }

    pub fn clear_alarm_flag(&mut self) -> Result<(), RtcError> {
        self.chip.clear_alarm_flag().map_err(|_| RtcError::Bus)
    }

    pub fn alarm_pending(&mut self) -> Result<bool, RtcError> {
        self.chip.alarm_pending().map_err(|_| RtcError::Bus)
    }

    fn read_once(&self) -> Result<RtcReading, RtcError> {
        let time = self.chip.read_time().map_err(|_| RtcError::Bus)?;
        Ok(decode(&time))
    }
}

impl Rtc for PlatformRtc<'_> {
    fn read(&mut self) -> Result<RtcReading, RtcError> {
        let first = self.read_once()?;
        let second = self.read_once()?;
        Ok(confirm(first, second))
    }

    /// A time outside `P_RTC_YEAR` cannot be stored (it would read back as implausible) and
    /// reports `Verify`, as does a read-back that differs from `t` by more than `AGREE_SECS`
    /// (the chip may have ticked once in between). A successful write clears the OS flag.
    fn write_utc(&mut self, t: UnixSecs) -> Result<(), RtcError> {
        let time = encode(t).ok_or(RtcError::Verify)?;
        self.chip.write_time(&time).map_err(|_| RtcError::Bus)?;
        match self.read_once()? {
            RtcReading::Valid(back) if (0..=AGREE_SECS).contains(&(back.get() - t.get())) => Ok(()),
            _ => Err(RtcError::Verify),
        }
    }
}

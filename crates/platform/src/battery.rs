// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The battery voltage sensor: ADC1 in one-shot mode on GPIO4, 12 dB
//! attenuation, with the curve-fitting calibration if the eFuse holds the data for it.
//!
//! Only the raw readings at the ADC pin leave this module: the estimator in `nota-core` takes the
//! median and doubles it for the divider. The ADC is read when a measurement is asked for, never
//! on a timer.

use core::ptr;
use std::time::Duration;

use esp_idf_svc::sys::{self, EspError};
use nota_core::ports::{BatterySensor, SensorError};

use crate::board;

/// Pause between two readings of one measurement. A busy wait: a FreeRTOS sleep of
/// 1 ms lasts a whole 10 ms tick and 21 readings would take over 200 ms.
pub const READING_GAP: Duration = Duration::from_millis(1);
/// Full-scale voltage at the pin for 12 dB without calibration (nominal, not exact). Only the
/// fallback when the eFuse has no calibration data.
const NOMINAL_FULL_SCALE_MV: u32 = 3100;
const RAW_MAX: u32 = 4095;

/// One reading: the converter's raw value and the voltage at the pin derived from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    pub raw: u16,
    pub pin_mv: u16,
}

/// ADC1 channel of GPIO4 with its calibration. Dropping it releases the ADC unit.
pub struct PlatformBattery {
    unit: sys::adc_oneshot_unit_handle_t,
    channel: sys::adc_channel_t,
    calibration: Option<sys::adc_cali_handle_t>,
}

// SAFETY: the oneshot driver is documented as thread-safe, the handles are owned by this value
// alone and are only used through `&mut self` or `Drop`.
unsafe impl Send for PlatformBattery {}

impl PlatformBattery {
    /// Claims ADC1 and configures GPIO4. A missing calibration is not an error: the readings then
    /// use the nominal conversion and [`PlatformBattery::is_calibrated`] says so.
    pub fn new() -> Result<PlatformBattery, SensorError> {
        let (unit, channel) = open_unit().map_err(|e| {
            log::error!("battery ADC init failed: {e}");
            SensorError::Unavailable
        })?;
        let mut battery = PlatformBattery {
            unit,
            channel,
            calibration: None,
        };
        battery.calibration = match create_calibration(channel) {
            Ok(handle) => Some(handle),
            Err(e) => {
                log::warn!("battery ADC has no calibration ({e}): nominal conversion");
                None
            }
        };
        Ok(battery)
    }

    /// Whether the curve-fitting calibration from the eFuse is in use.
    pub fn is_calibrated(&self) -> bool {
        self.calibration.is_some()
    }

    /// One conversion.
    pub fn read_once(&mut self) -> Result<Reading, SensorError> {
        let mut raw: core::ffi::c_int = 0;
        // SAFETY: `unit` and `channel` come from `open_unit`; `raw` is a valid output.
        sys::esp!(unsafe { sys::adc_oneshot_read(self.unit, self.channel, &mut raw) }).map_err(
            |e| {
                log::warn!("battery ADC read failed: {e}");
                SensorError::Failed
            },
        )?;
        let pin_mv = self.to_mv(raw)?;
        Ok(Reading {
            raw: u16::try_from(raw).map_err(|_| SensorError::Failed)?,
            pin_mv,
        })
    }

    /// `samples` conversions [`READING_GAP`] apart, raw values included (for diagnostics).
    pub fn read_samples(&mut self, samples: usize) -> Result<Vec<Reading>, SensorError> {
        let mut readings = Vec::with_capacity(samples);
        for i in 0..samples {
            if i > 0 {
                delay(READING_GAP);
            }
            readings.push(self.read_once()?);
        }
        Ok(readings)
    }

    fn to_mv(&self, raw: core::ffi::c_int) -> Result<u16, SensorError> {
        let mv = match self.calibration {
            Some(handle) => {
                let mut mv: core::ffi::c_int = 0;
                // SAFETY: `handle` is a live calibration scheme owned by `self`; `mv` is a valid
                // output.
                sys::esp!(unsafe { sys::adc_cali_raw_to_voltage(handle, raw, &mut mv) }).map_err(
                    |e| {
                        log::warn!("battery ADC calibration failed: {e}");
                        SensorError::Failed
                    },
                )?;
                mv
            }
            None => (raw.max(0) as u32 * NOMINAL_FULL_SCALE_MV / RAW_MAX) as core::ffi::c_int,
        };
        u16::try_from(mv).map_err(|_| SensorError::Failed)
    }
}

impl BatterySensor for PlatformBattery {
    fn sample_mv(&mut self, samples: usize) -> Result<Vec<u16>, SensorError> {
        Ok(self
            .read_samples(samples)?
            .into_iter()
            .map(|r| r.pin_mv)
            .collect())
    }
}

impl Drop for PlatformBattery {
    fn drop(&mut self) {
        if let Some(handle) = self.calibration.take() {
            // SAFETY: the handle was created by `create_calibration` and is used nowhere else.
            if let Err(e) = sys::esp!(unsafe { sys::adc_cali_delete_scheme_curve_fitting(handle) })
            {
                log::error!("battery ADC calibration release failed: {e}");
            }
        }
        // SAFETY: the unit was created by `open_unit` and is used nowhere else.
        if let Err(e) = sys::esp!(unsafe { sys::adc_oneshot_del_unit(self.unit) }) {
            log::error!("battery ADC release failed: {e}");
        }
    }
}

fn delay(gap: Duration) {
    // SAFETY: a busy wait of a few microseconds, no state involved.
    unsafe { sys::esp_rom_delay_us(gap.as_micros() as u32) };
}

fn open_unit() -> Result<(sys::adc_oneshot_unit_handle_t, sys::adc_channel_t), EspError> {
    let mut unit_id: sys::adc_unit_t = 0;
    let mut channel: sys::adc_channel_t = 0;
    // SAFETY: both outputs are valid.
    sys::esp!(unsafe {
        sys::adc_oneshot_io_to_channel(board::PIN_BATTERY_SENSE, &mut unit_id, &mut channel)
    })?;
    if unit_id != sys::adc_unit_t_ADC_UNIT_1 {
        return Err(EspError::from_infallible::<{ sys::ESP_ERR_INVALID_STATE }>());
    }
    let unit_config = sys::adc_oneshot_unit_init_cfg_t {
        unit_id,
        ulp_mode: sys::adc_ulp_mode_t_ADC_ULP_MODE_DISABLE,
        ..Default::default()
    };
    let mut unit: sys::adc_oneshot_unit_handle_t = ptr::null_mut();
    // SAFETY: the configuration and the output handle are valid.
    sys::esp!(unsafe { sys::adc_oneshot_new_unit(&unit_config, &mut unit) })?;
    let channel_config = sys::adc_oneshot_chan_cfg_t {
        atten: sys::adc_atten_t_ADC_ATTEN_DB_12,
        bitwidth: sys::adc_bitwidth_t_ADC_BITWIDTH_DEFAULT,
    };
    // SAFETY: `unit` was just created; the configuration is valid.
    let result = unsafe { sys::adc_oneshot_config_channel(unit, channel, &channel_config) };
    let configured = sys::esp!(result);
    if let Err(e) = configured {
        // SAFETY: `unit` was just created and is not used afterwards.
        let _ = unsafe { sys::adc_oneshot_del_unit(unit) };
        return Err(e);
    }
    Ok((unit, channel))
}

fn create_calibration(channel: sys::adc_channel_t) -> Result<sys::adc_cali_handle_t, EspError> {
    let config = sys::adc_cali_curve_fitting_config_t {
        unit_id: sys::adc_unit_t_ADC_UNIT_1,
        chan: channel,
        atten: sys::adc_atten_t_ADC_ATTEN_DB_12,
        bitwidth: sys::adc_bitwidth_t_ADC_BITWIDTH_DEFAULT,
    };
    let mut handle: sys::adc_cali_handle_t = ptr::null_mut();
    // SAFETY: the configuration and the output handle are valid.
    sys::esp!(unsafe { sys::adc_cali_create_scheme_curve_fitting(&config, &mut handle) })?;
    Ok(handle)
}

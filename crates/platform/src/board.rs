// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Board facts: GPIO numbers and rail polarities (`docs/hardware.md`).
//!
//! The rail polarities were taken from the original firmware and are confirmed on the board
//! (audio rail and panel rail).

/// Button B, the BOOT key (a strapping pin).
pub const BUTTON_B: i32 = 0;
/// Button A, the only EXT1 deep-sleep wake pin.
pub const BUTTON_A: i32 = 18;
/// The clock chip's interrupt line (PCF85063A INT, open drain, active low) on an RTC-capable pin:
/// the second EXT1 wake pin while a reminder alarm is set.
pub const PIN_RTC_INT: i32 = 5;
/// Whether the sleep sequence enables a pull-up on [`PIN_RTC_INT`] for an armed alarm: **true**.
/// A board test drove the pad low and released it: it stayed low at 5 ms and
/// 100 ms, so the board has no pull-up on INT; with one in the RTC domain and the digital one
/// (the final guard reads the pad before EXT1 routes it to RTC) 20 sleeps, the alarm wakes and
/// the re-arm wake all worked.
pub const RTC_INT_PULL_UP: bool = true;
pub const PIN_LATCH: i32 = 17;
pub const PIN_PANEL_RAIL: i32 = 6;
pub const PIN_AUDIO_RAIL: i32 = 42;
pub const PIN_AMP_CTRL: i32 = 46;
/// Battery voltage divider (ADC1 channel 3).
pub const PIN_BATTERY_SENSE: i32 = 4;

/// Panel reset and data/command (plain GPIO outputs of the ESP).
pub const PIN_PANEL_RST: i32 = 9;
pub const PIN_PANEL_DC: i32 = 10;
/// Panel reset, data/command, chip select, clock, data out.
pub const PINS_PANEL_OUT: [i32; 5] = [PIN_PANEL_RST, PIN_PANEL_DC, 11, 12, 13];
pub const PIN_PANEL_BUSY: i32 = 8;
/// I2S master clock, bit clock, word select, data out (ESP to codec): outputs of the ESP.
pub const PINS_I2S_OUT: [i32; 4] = [14, 15, 38, 45];
/// I2S data in (codec ADC to ESP): an input of the ESP. It must never be parked as an output: the
/// I2S driver only enables its input and leaves a parked output driving.
pub const PIN_I2S_DIN: i32 = 16;
pub const PINS_I2C: [i32; 2] = [47, 48];
/// SD card clock, command, data 0.
pub const PINS_SD: [i32; 3] = [39, 41, 40];

/// Level that keeps the board powered from the battery.
pub const LATCH_ON_LEVEL: u32 = 1;
/// Level that switches the panel rail off (confirmed on the board: low = on, high = off).
pub const PANEL_RAIL_OFF_LEVEL: u32 = 1;
/// Level that switches the audio amplifier rail off (confirmed on the board: low = on; the codec
/// itself stays powered).
pub const AUDIO_RAIL_OFF_LEVEL: u32 = 1;
/// Level that switches the panel rail on (low).
pub const PANEL_RAIL_ON_LEVEL: u32 = 1 - PANEL_RAIL_OFF_LEVEL;
/// Level that switches the audio amplifier rail on (low).
pub const AUDIO_RAIL_ON_LEVEL: u32 = 1 - AUDIO_RAIL_OFF_LEVEL;
/// Wait after the panel rail comes on before the controller is used (10 ms was enough on the board).
pub const PANEL_RAIL_SETTLE_MS: u64 = 10;
/// Wait after the audio rail comes on before the codec is used.
pub const AUDIO_RAIL_SETTLE_MS: u64 = 20;

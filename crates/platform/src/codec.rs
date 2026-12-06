// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The ES8311 audio codec through the `esp_codec_dev` component: I2S through the
//! ESP-IDF new-driver channels (full duplex, port 0, MCLK 256 × fs), the control interface on the
//! shared I2C bus, PA enable on GPIO46. The audio rail (GPIO42) is switched by the caller with
//! [`set_rail_level`].
//!
//! All `unsafe` of the codec lives in this module.

use core::ffi::c_void;
use core::marker::PhantomData;

use esp_idf_svc::sys::{self, EspError};

use crate::board;
use crate::i2c::Bus;

/// I2C address of the ES8311 in the 8-bit form `esp_codec_dev` expects (7-bit `0x18`).
const ES8311_ADDRESS: u8 = 0x30;
const PA_GAIN_DB: f32 = 6.0;
const I2S_DMA_DESCRIPTORS: u32 = 6;
const I2S_DMA_FRAMES: u32 = 240;
const FIRST_SAMPLE_RATE: u32 = 16_000;

/// What failed: an ESP-IDF call or a codec-driver call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecError {
    Esp(EspError),
    /// A codec-driver call returned this negative `ESP_CODEC_DEV_*` code.
    Driver {
        op: &'static str,
        code: i32,
    },
    /// A driver constructor returned a null pointer.
    Setup(&'static str),
}

impl core::fmt::Display for CodecError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            CodecError::Esp(e) => write!(f, "{e}"),
            CodecError::Driver { op, code } => write!(f, "{op} failed with codec code {code}"),
            CodecError::Setup(what) => write!(f, "{what} could not be created"),
        }
    }
}

impl std::error::Error for CodecError {}

impl From<EspError> for CodecError {
    fn from(e: EspError) -> Self {
        CodecError::Esp(e)
    }
}

fn check(op: &'static str, code: i32) -> Result<(), CodecError> {
    if code == sys::ESP_CODEC_DEV_OK as i32 {
        Ok(())
    } else {
        Err(CodecError::Driver { op, code })
    }
}

/// Drives the audio-rail pin (GPIO42) to a raw level.
pub fn set_rail_level(level: u32) -> Result<(), EspError> {
    // SAFETY: plain GPIO configuration of a pin number of this board; the level is set before the
    // direction so the pin never pulses to the wrong level.
    unsafe {
        sys::esp!(sys::gpio_set_level(board::PIN_AUDIO_RAIL, level))?;
        sys::esp!(sys::gpio_set_direction(
            board::PIN_AUDIO_RAIL,
            sys::gpio_mode_t_GPIO_MODE_OUTPUT
        ))
    }
}

/// How the codec is set up; the defaults are what worked on the board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CodecOptions {
    /// `false`: the PA is enabled with GPIO46 high.
    pub pa_reverted: bool,
    /// Use the digital (PDM) microphone input instead of the analog one.
    pub digital_mic: bool,
    /// One device per direction (as the board vendor's examples do) instead of a single
    /// input-output device.
    pub split_devices: bool,
}

/// How many of `samples` back-to-back reads of the I2S data-in pin (GPIO16) were high: a quick
/// check whether the codec drives anything onto the line.
pub fn data_in_high_count(samples: u32) -> u32 {
    let mut high = 0;
    for _ in 0..samples {
        // SAFETY: only reads the pad level of a pin the I2S driver configured as an input.
        if unsafe { sys::gpio_get_level(board::PIN_I2S_DIN) } != 0 {
            high += 1;
        }
    }
    high
}

pub struct Codec<'b> {
    tx: sys::i2s_chan_handle_t,
    rx: sys::i2s_chan_handle_t,
    ctrl_if: *const sys::audio_codec_ctrl_if_t,
    gpio_if: *const sys::audio_codec_gpio_if_t,
    data_if: *const sys::audio_codec_data_if_t,
    codec_if: *const sys::audio_codec_if_t,
    /// The input-output device, or the output device when the directions are split.
    device: sys::esp_codec_dev_handle_t,
    /// The input device when the directions are split, otherwise null.
    in_device: sys::esp_codec_dev_handle_t,
    open: bool,
    _bus: PhantomData<&'b Bus>,
}

// SAFETY: every handle is owned by this value alone and the C driver does not tie them to the
// thread that created them.
unsafe impl Send for Codec<'_> {}

fn i2s_std_config() -> sys::i2s_std_config_t {
    // SAFETY: the configuration structs hold only integers, booleans and bitfields, so all-zero
    // bytes are a valid value; the fields the driver needs are set below.
    let mut config: sys::i2s_std_config_t = unsafe { core::mem::zeroed() };
    config.clk_cfg.sample_rate_hz = FIRST_SAMPLE_RATE;
    config.clk_cfg.clk_src = sys::soc_periph_i2s_clk_src_t_I2S_CLK_SRC_DEFAULT;
    config.clk_cfg.mclk_multiple = sys::i2s_mclk_multiple_t_I2S_MCLK_MULTIPLE_256;
    config.clk_cfg.bclk_div = 8;
    config.slot_cfg.data_bit_width = sys::i2s_data_bit_width_t_I2S_DATA_BIT_WIDTH_16BIT;
    config.slot_cfg.slot_bit_width = sys::i2s_slot_bit_width_t_I2S_SLOT_BIT_WIDTH_AUTO;
    config.slot_cfg.slot_mode = sys::i2s_slot_mode_t_I2S_SLOT_MODE_STEREO;
    config.slot_cfg.slot_mask = sys::i2s_std_slot_mask_t_I2S_STD_SLOT_BOTH;
    config.slot_cfg.ws_width = 16;
    config.slot_cfg.bit_shift = true;
    config.slot_cfg.left_align = true;
    config.gpio_cfg.mclk = board::PINS_I2S_OUT[0];
    config.gpio_cfg.bclk = board::PINS_I2S_OUT[1];
    config.gpio_cfg.ws = board::PINS_I2S_OUT[2];
    config.gpio_cfg.din = board::PIN_I2S_DIN;
    config.gpio_cfg.dout = board::PINS_I2S_OUT[3];
    config
}

impl<'b> Codec<'b> {
    /// Creates the I2S channels (not enabled), the control interface on the shared bus and the
    /// codec device. Nothing is powered until [`Codec::open`]; the audio rail is the caller's.
    pub fn new(bus: &'b Bus, options: CodecOptions) -> Result<Self, CodecError> {
        let mut codec = Self {
            tx: core::ptr::null_mut(),
            rx: core::ptr::null_mut(),
            ctrl_if: core::ptr::null(),
            gpio_if: core::ptr::null(),
            data_if: core::ptr::null(),
            codec_if: core::ptr::null(),
            device: core::ptr::null_mut(),
            in_device: core::ptr::null_mut(),
            open: false,
            _bus: PhantomData,
        };
        codec.create(bus, options)?;
        Ok(codec)
    }

    fn create(&mut self, bus: &Bus, options: CodecOptions) -> Result<(), CodecError> {
        // SAFETY: as in `i2s_std_config`; the union holds one bool.
        let mut channel: sys::i2s_chan_config_t = unsafe { core::mem::zeroed() };
        channel.id = sys::I2S_NUM_0 as i32;
        channel.role = sys::i2s_role_t_I2S_ROLE_MASTER;
        channel.dma_desc_num = I2S_DMA_DESCRIPTORS;
        channel.dma_frame_num = I2S_DMA_FRAMES;
        channel.__bindgen_anon_1.auto_clear_after_cb = true;
        let std = i2s_std_config();
        // SAFETY: plain GPIO configuration of a pin number of this board. The I2S driver only
        // enables the input of the data-in pin and would leave an output driver on it.
        unsafe {
            sys::esp!(sys::gpio_set_direction(
                board::PIN_I2S_DIN,
                sys::gpio_mode_t_GPIO_MODE_INPUT
            ))?;
        }
        // SAFETY: the pointers are valid for the calls; the driver copies the configurations and
        // returns the channel handles (kept in `self`, deleted in `drop`).
        unsafe {
            sys::esp!(sys::i2s_new_channel(&channel, &mut self.tx, &mut self.rx))?;
            sys::esp!(sys::i2s_channel_init_std_mode(self.tx, &std))?;
            sys::esp!(sys::i2s_channel_init_std_mode(self.rx, &std))?;
        }

        let mut i2s_cfg = sys::audio_codec_i2s_cfg_t {
            port: sys::I2S_NUM_0 as u8,
            rx_handle: self.rx.cast::<c_void>(),
            tx_handle: self.tx.cast::<c_void>(),
            clk_src: 0,
        };
        // SAFETY: the configuration is valid for the call; the driver copies what it needs.
        self.data_if = unsafe { sys::audio_codec_new_i2s_data(&mut i2s_cfg) };
        if self.data_if.is_null() {
            return Err(CodecError::Setup("I2S data interface"));
        }

        let mut i2c_cfg = sys::audio_codec_i2c_cfg_t {
            port: 0,
            addr: ES8311_ADDRESS,
            bus_handle: bus.raw_handle().cast::<c_void>(),
            clock_speed_hz: 0,
        };
        // SAFETY: the bus handle is live (the codec borrows the bus); the configuration is valid
        // for the call.
        self.ctrl_if = unsafe { sys::audio_codec_new_i2c_ctrl(&mut i2c_cfg) };
        if self.ctrl_if.is_null() {
            return Err(CodecError::Setup("I2C control interface"));
        }
        // SAFETY: takes no arguments; returns an interface owned by this value.
        self.gpio_if = unsafe { sys::audio_codec_new_gpio() };
        if self.gpio_if.is_null() {
            return Err(CodecError::Setup("GPIO interface"));
        }

        // SAFETY: all-zero is a valid value of this plain C struct (pointers, bools, numbers).
        let mut es8311: sys::es8311_codec_cfg_t = unsafe { core::mem::zeroed() };
        es8311.ctrl_if = self.ctrl_if;
        es8311.gpio_if = self.gpio_if;
        es8311.codec_mode = sys::esp_codec_dec_work_mode_t_ESP_CODEC_DEV_WORK_MODE_BOTH;
        es8311.pa_pin = board::PIN_AMP_CTRL as i16;
        es8311.pa_reverted = options.pa_reverted;
        es8311.digital_mic = options.digital_mic;
        es8311.use_mclk = true;
        es8311.hw_gain.pa_gain = PA_GAIN_DB;
        // SAFETY: the configuration points at interfaces owned by `self`.
        self.codec_if = unsafe { sys::es8311_codec_new(&mut es8311) };
        if self.codec_if.is_null() {
            return Err(CodecError::Setup("ES8311 codec"));
        }

        let first_type = if options.split_devices {
            sys::esp_codec_dev_type_t_ESP_CODEC_DEV_TYPE_OUT
        } else {
            sys::esp_codec_dev_type_t_ESP_CODEC_DEV_TYPE_IN_OUT
        };
        let mut device = sys::esp_codec_dev_cfg_t {
            dev_type: first_type,
            codec_if: self.codec_if,
            data_if: self.data_if,
        };
        // SAFETY: the configuration points at interfaces owned by `self`.
        self.device = unsafe { sys::esp_codec_dev_new(&mut device) };
        if self.device.is_null() {
            return Err(CodecError::Setup("codec device"));
        }
        if options.split_devices {
            device.dev_type = sys::esp_codec_dev_type_t_ESP_CODEC_DEV_TYPE_IN;
            // SAFETY: as above.
            self.in_device = unsafe { sys::esp_codec_dev_new(&mut device) };
            if self.in_device.is_null() {
                return Err(CodecError::Setup("codec input device"));
            }
        }
        Ok(())
    }

    /// Starts both directions at `sample_rate` with 16-bit samples and `channels` slots (1 or 2).
    /// This powers the PA (GPIO46), starts MCLK and enables the I2S channels.
    pub fn open(&mut self, sample_rate: u32, channels: u8) -> Result<(), CodecError> {
        let mut info = sys::esp_codec_dev_sample_info_t {
            bits_per_sample: 16,
            channel: channels,
            channel_mask: 0,
            sample_rate,
            mclk_multiple: 0,
        };
        // SAFETY: the device handles are live and `info` is valid for the call.
        check("open", unsafe {
            sys::esp_codec_dev_open(self.device, &mut info)
        })?;
        self.open = true;
        if !self.in_device.is_null() {
            // SAFETY: as above.
            check("open input", unsafe {
                sys::esp_codec_dev_open(self.in_device, &mut info)
            })?;
        }
        Ok(())
    }

    /// Stops both directions and the PA; the codec is then in its power-down state.
    pub fn close(&mut self) -> Result<(), CodecError> {
        if !self.open {
            return Ok(());
        }
        self.open = false;
        let mut result = Ok(());
        if !self.in_device.is_null() {
            // SAFETY: the device handle is live and was opened.
            result = check("close input", unsafe {
                sys::esp_codec_dev_close(self.in_device)
            });
        }
        // SAFETY: the device handle is live and was opened.
        let output = check("close", unsafe { sys::esp_codec_dev_close(self.device) });
        result.and(output)
    }

    fn input(&self) -> sys::esp_codec_dev_handle_t {
        if self.in_device.is_null() {
            self.device
        } else {
            self.in_device
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Output volume 0–100 (the component's own curve).
    pub fn set_out_volume(&mut self, volume: i32) -> Result<(), CodecError> {
        // SAFETY: the device handle is live.
        check("set_out_vol", unsafe {
            sys::esp_codec_dev_set_out_vol(self.device, volume)
        })
    }

    /// Microphone gain in dB.
    pub fn set_in_gain(&mut self, db: f32) -> Result<(), CodecError> {
        // SAFETY: the device handle is live.
        check("set_in_gain", unsafe {
            sys::esp_codec_dev_set_in_gain(self.input(), db)
        })
    }

    pub fn set_in_mute(&mut self, mute: bool) -> Result<(), CodecError> {
        // SAFETY: the device handle is live.
        check("set_in_mute", unsafe {
            sys::esp_codec_dev_set_in_mute(self.input(), mute)
        })
    }

    /// Reads codec registers `first..=last` (the device must be open).
    pub fn read_registers(&mut self, first: i32, last: i32) -> Vec<(i32, Option<i32>)> {
        (first..=last)
            .map(|reg| {
                let mut value = 0;
                // SAFETY: the device handle is live; `value` is a valid out-pointer.
                let code = unsafe { sys::esp_codec_dev_read_reg(self.device, reg, &mut value) };
                (reg, (code == sys::ESP_CODEC_DEV_OK as i32).then_some(value))
            })
            .collect()
    }

    /// Writes one codec register (the device must be open).
    pub fn write_register(&mut self, reg: i32, value: i32) -> Result<(), CodecError> {
        // SAFETY: the device handle is live.
        check("write_reg", unsafe {
            sys::esp_codec_dev_write_reg(self.device, reg, value)
        })
    }

    pub fn set_out_mute(&mut self, mute: bool) -> Result<(), CodecError> {
        // SAFETY: the device handle is live.
        check("set_out_mute", unsafe {
            sys::esp_codec_dev_set_out_mute(self.device, mute)
        })
    }

    /// Plays `samples` (16-bit, interleaved if stereo); returns when the data is queued.
    pub fn write(&mut self, samples: &[i16]) -> Result<(), CodecError> {
        let bytes = core::mem::size_of_val(samples) as i32;
        // SAFETY: the device handle is live; the pointer and byte length describe `samples`, which
        // the driver only reads (the C signature takes a non-const pointer).
        check("write", unsafe {
            sys::esp_codec_dev_write(self.device, samples.as_ptr().cast_mut().cast(), bytes)
        })
    }

    /// Fills `samples` from the microphone (16-bit, interleaved if stereo); blocks until full.
    pub fn read(&mut self, samples: &mut [i16]) -> Result<(), CodecError> {
        let bytes = core::mem::size_of_val(samples) as i32;
        // SAFETY: the device handle is live; the pointer and byte length describe `samples`.
        check("read", unsafe {
            sys::esp_codec_dev_read(self.input(), samples.as_mut_ptr().cast(), bytes)
        })
    }
}

impl Drop for Codec<'_> {
    fn drop(&mut self) {
        let _ = self.close();
        // SAFETY: each handle was created by `create`, is deleted at most once and in the reverse
        // order of creation; null handles are skipped. Failures leave nothing to recover.
        unsafe {
            if !self.in_device.is_null() {
                sys::esp_codec_dev_delete(self.in_device);
            }
            if !self.device.is_null() {
                sys::esp_codec_dev_delete(self.device);
            }
            if !self.codec_if.is_null() {
                sys::audio_codec_delete_codec_if(self.codec_if);
            }
            if !self.gpio_if.is_null() {
                sys::audio_codec_delete_gpio_if(self.gpio_if);
            }
            if !self.ctrl_if.is_null() {
                sys::audio_codec_delete_ctrl_if(self.ctrl_if);
            }
            if !self.data_if.is_null() {
                sys::audio_codec_delete_data_if(self.data_if);
            }
            if !self.tx.is_null() {
                sys::i2s_del_channel(self.tx);
            }
            if !self.rx.is_null() {
                sys::i2s_del_channel(self.rx);
            }
        }
    }
}

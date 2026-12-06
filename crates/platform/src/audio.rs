// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The production audio path: [`PcmSource`] and [`PcmSink`] over the ES8311.
//!
//! One codec object (single input-output device, stereo slots at 16 kHz) serves both ports.
//! It is created once and only opened and closed per use; it is open while either port is
//! started. The audio rail is switched with [`Rail::audio`]. The microphone is the left slot,
//! the mono signal goes to both slots (`downmix_left`, `expand_mono`).
//!
//! When only the microphone runs (a recording after the start tone) the output side is idle: DAC
//! muted and the amplifier's enable pin (GPIO46) low. `stop` of the last started port mutes,
//! closes the codec, drives the PA pin low and switches the rail off.
//!
//! Real-time rules (AGENTS.md §5): `read`, `write` and `set_volume` do not log, format or
//! allocate; errors are kept as a [`CodecError`] for [`PlatformAudio::last_error`]. Discarding
//! the first samples after the open (the ADC's start-up transient and the start tone's ring-down)
//! is the capture session's rule, because it depends on the tone.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use nota_audio::{downmix_left, expand_mono, AudioError, PcmSink, PcmSource};
use nota_core::params::{K_CODEC_SETTLE, K_MIC_ADC_BOOST_DB, K_MIC_GAIN};
use nota_core::VolumeLevel;

use crate::board;
use crate::codec::{Codec, CodecError, CodecOptions};
use crate::i2c::Bus;
use crate::logging;
use crate::power::{self, Rail, RailError};

/// Sample rate of the whole product.
pub const SAMPLE_RATE: u32 = 16_000;
/// Frames converted per codec call: 64 ms, so the scratch buffer is 4 KiB.
pub const CHUNK_FRAMES: usize = 1024;
/// ES8311 ADC volume register: `0xBF` is 0 dB (the component writes it at every open), 0.5 dB
/// per step, `0xFF` is +32 dB.
const REG_ADC_VOLUME: i32 = 0x17;
const ADC_VOLUME_0_DB: i32 = 0xBF;
/// The component disables an I2S channel that is not enabled yet at every open and logs it as an
/// error; the tag is silenced while the open runs.
const I2S_TAG: &core::ffi::CStr = c"i2s_common";

/// Why [`PlatformAudio::new`] failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioInitError {
    Rail(RailError),
    Codec(CodecError),
}

impl core::fmt::Display for AudioInitError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            AudioInitError::Rail(e) => write!(f, "audio rail: {e}"),
            AudioInitError::Codec(e) => write!(f, "codec: {e}"),
        }
    }
}

impl std::error::Error for AudioInitError {}

/// Counters of the audio path since it was created.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AudioStats {
    /// Codec opens and closes (rail on/off included).
    pub opens: u32,
    pub closes: u32,
    /// Opens that failed on the existing codec object and succeeded after it was created again.
    pub recreated: u32,
    pub last_open_us: u32,
    pub last_close_us: u32,
    pub reads: u32,
    pub writes: u32,
    pub frames_read: u64,
    pub frames_written: u64,
    pub stream_errors: u32,
}

struct Inner<'b> {
    bus: &'b Bus,
    codec: Option<Codec<'b>>,
    rail: Rail,
    scratch: Vec<i16>,
    rx: bool,
    tx: bool,
    volume: i32,
    opened_at: Option<Instant>,
    output_idle: bool,
    stats: AudioStats,
    last_error: Option<CodecError>,
}

/// Silences the I2S driver's log tag until dropped.
struct QuietI2s(log::LevelFilter);

impl QuietI2s {
    fn new() -> Self {
        let before = logging::tag_level(I2S_TAG);
        logging::set_tag_level(I2S_TAG, log::LevelFilter::Off);
        Self(before)
    }
}

impl Drop for QuietI2s {
    fn drop(&mut self) {
        logging::set_tag_level(I2S_TAG, self.0);
    }
}

fn elapsed_us(since: Instant) -> u32 {
    u32::try_from(since.elapsed().as_micros()).unwrap_or(u32::MAX)
}

impl<'b> Inner<'b> {
    fn codec(&mut self) -> Result<&mut Codec<'b>, CodecError> {
        self.codec.as_mut().ok_or(CodecError::Setup("codec"))
    }

    fn is_open(&self) -> bool {
        self.codec.as_ref().is_some_and(Codec::is_open)
    }

    fn note<T>(
        &mut self,
        result: Result<T, CodecError>,
        as_error: AudioError,
    ) -> Result<T, AudioError> {
        result.map_err(|e| {
            self.last_error = Some(e);
            as_error
        })
    }

    /// Rail on, codec open, microphone gain set. Rolls everything back on a failure.
    fn open(&mut self) -> Result<(), CodecError> {
        let started = Instant::now();
        let opened = self.open_hardware();
        if opened.is_err() {
            let _ = self.close_hardware();
        } else {
            self.opened_at = Some(Instant::now());
            self.stats.opens += 1;
            self.stats.last_open_us = elapsed_us(started);
            #[cfg(feature = "fieldlog")]
            crate::fieldlog::codec_start(self.stats.last_open_us / 1000);
        }
        opened
    }

    fn open_hardware(&mut self) -> Result<(), CodecError> {
        self.rail.on().map_err(CodecError::from)?;
        let _quiet = QuietI2s::new();
        if self.codec()?.open(SAMPLE_RATE, 2).is_err() {
            // The object may be in a state a new open cannot leave: make a new one once.
            self.codec = None;
            self.codec = Some(Codec::new(self.bus, CodecOptions::default())?);
            self.stats.recreated += 1;
            self.codec()?.open(SAMPLE_RATE, 2)?;
        }
        self.codec()?.set_in_gain(f32::from(K_MIC_GAIN))?;
        let adc_volume = ADC_VOLUME_0_DB + 2 * i32::from(K_MIC_ADC_BOOST_DB);
        self.codec()?.write_register(REG_ADC_VOLUME, adc_volume)
    }

    /// Mute, close, PA pin low, rail off. Every step runs; the first error is returned.
    fn close_hardware(&mut self) -> Result<(), CodecError> {
        let started = Instant::now();
        let mut result = Ok(());
        if let Some(codec) = self.codec.as_mut() {
            if codec.is_open() {
                let _ = codec.set_out_mute(true);
            }
            result = codec.close();
        }
        let pa = power::set_output(board::PIN_AMP_CTRL, 0).map_err(CodecError::from);
        let rail = self.rail.off().map_err(CodecError::from);
        self.opened_at = None;
        self.output_idle = false;
        self.stats.closes += 1;
        self.stats.last_close_us = elapsed_us(started);
        result.and(pa).and(rail)
    }

    fn wait_settled(&self) {
        if let Some(opened) = self.opened_at {
            let settle = Duration::from_millis(K_CODEC_SETTLE.get());
            if let Some(left) = settle.checked_sub(opened.elapsed()) {
                thread::sleep(left);
            }
        }
    }

    fn mute_output(&mut self) -> Result<(), CodecError> {
        self.codec()?.set_out_mute(true)?;
        power::set_output(board::PIN_AMP_CTRL, 0)?;
        self.output_idle = true;
        Ok(())
    }

    fn unmute_output(&mut self) -> Result<(), CodecError> {
        power::set_output(board::PIN_AMP_CTRL, 1)?;
        self.codec()?.set_out_mute(false)?;
        self.output_idle = false;
        Ok(())
    }

    fn start_rx(&mut self) -> Result<(), CodecError> {
        if !self.is_open() {
            self.open()?;
            if !self.tx {
                self.mute_output()?;
            }
        }
        self.rx = true;
        Ok(())
    }

    fn start_tx(&mut self) -> Result<(), CodecError> {
        let volume = self.volume;
        if !self.is_open() {
            self.open()?;
        }
        self.wait_settled();
        self.codec()?.set_out_volume(volume)?;
        // The component restores the mute state of the last close at every open, so the output
        // is always unmuted explicitly (a reopened sink-only start was silent otherwise).
        self.unmute_output()?;
        self.tx = true;
        Ok(())
    }

    /// Called after a port stopped: closes everything when none is left, else idles the output.
    fn after_stop(&mut self) -> Result<(), CodecError> {
        if !self.is_open() {
            return Ok(());
        }
        if !self.rx && !self.tx {
            self.close_hardware()
        } else if !self.tx && !self.output_idle {
            self.mute_output()
        } else {
            Ok(())
        }
    }

    fn read(&mut self, out: &mut [i16]) -> Result<usize, CodecError> {
        let Inner { codec, scratch, .. } = self;
        let codec = codec.as_mut().ok_or(CodecError::Setup("codec"))?;
        let mut done = 0;
        while done < out.len() {
            let frames = (out.len() - done).min(CHUNK_FRAMES);
            codec.read(&mut scratch[..frames * 2])?;
            done += downmix_left(&scratch[..frames * 2], &mut out[done..done + frames]);
        }
        self.stats.reads += 1;
        self.stats.frames_read += done as u64;
        Ok(done)
    }

    fn write(&mut self, mono: &[i16]) -> Result<usize, CodecError> {
        let Inner { codec, scratch, .. } = self;
        let codec = codec.as_mut().ok_or(CodecError::Setup("codec"))?;
        let mut done = 0;
        while done < mono.len() {
            let frames = (mono.len() - done).min(CHUNK_FRAMES);
            expand_mono(&mono[done..done + frames], &mut scratch[..frames * 2]);
            codec.write(&scratch[..frames * 2])?;
            done += frames;
        }
        self.stats.writes += 1;
        self.stats.frames_written += done as u64;
        Ok(done)
    }
}

/// The shared codec path. Create it once (it takes the audio rail), then hand
/// [`PlatformAudio::source`] and [`PlatformAudio::sink`] to the audio thread.
pub struct PlatformAudio<'b> {
    shared: Arc<Mutex<Inner<'b>>>,
}

impl<'b> PlatformAudio<'b> {
    /// Takes the audio rail (off), creates the I2S channels and the codec device on the shared
    /// bus. Nothing is powered until a port starts.
    pub fn new(bus: &'b Bus) -> Result<Self, AudioInitError> {
        let rail = Rail::audio().map_err(AudioInitError::Rail)?;
        let codec = Codec::new(bus, CodecOptions::default()).map_err(AudioInitError::Codec)?;
        let inner = Inner {
            bus,
            codec: Some(codec),
            rail,
            scratch: vec![0; CHUNK_FRAMES * 2],
            rx: false,
            tx: false,
            volume: i32::from(VolumeLevel::DEFAULT.codec_volume()),
            opened_at: None,
            output_idle: false,
            stats: AudioStats::default(),
            last_error: None,
        };
        Ok(Self {
            shared: Arc::new(Mutex::new(inner)),
        })
    }

    pub fn source(&self) -> CodecSource<'b> {
        CodecSource {
            shared: Arc::clone(&self.shared),
        }
    }

    pub fn sink(&self) -> CodecSink<'b> {
        CodecSink {
            shared: Arc::clone(&self.shared),
        }
    }

    pub fn stats(&self) -> AudioStats {
        lock(&self.shared).stats
    }

    /// The last codec or ESP-IDF error behind an [`AudioError`].
    pub fn last_error(&self) -> Option<CodecError> {
        lock(&self.shared).last_error
    }

    pub fn is_open(&self) -> bool {
        lock(&self.shared).is_open()
    }

    /// The audio rail pin as read back from the pad (high = off).
    pub fn rail_pad_level(&self) -> u32 {
        lock(&self.shared).rail.pad_level()
    }

    /// Bring-up only: writes a codec register while the codec is open (the digital loopback of
    /// the counter test).
    pub fn write_register(&self, reg: i32, value: i32) -> Result<(), CodecError> {
        lock(&self.shared).codec()?.write_register(reg, value)
    }

    /// Bring-up only: sets the output volume as a raw codec value (0 to 100), for a test that
    /// must stay inaudible. Remembered for the next open, like a volume level.
    pub fn set_codec_volume(&self, volume: i32) -> Result<(), CodecError> {
        let mut inner = lock(&self.shared);
        inner.volume = volume;
        if inner.is_open() && inner.tx {
            inner.codec()?.set_out_volume(volume)?;
        }
        Ok(())
    }
}

fn lock<'a, 'b>(shared: &'a Mutex<Inner<'b>>) -> MutexGuard<'a, Inner<'b>> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The microphone port.
pub struct CodecSource<'b> {
    shared: Arc<Mutex<Inner<'b>>>,
}

impl PcmSource for CodecSource<'_> {
    fn start(&mut self) -> Result<(), AudioError> {
        let mut inner = lock(&self.shared);
        if inner.rx {
            return Ok(());
        }
        let started = inner.start_rx();
        if started.is_err() && !inner.tx {
            let _ = inner.close_hardware();
        }
        inner.note(started, AudioError::Open)
    }

    fn read(&mut self, out: &mut [i16]) -> Result<usize, AudioError> {
        let mut inner = lock(&self.shared);
        if !inner.rx {
            return Err(AudioError::NotStarted);
        }
        let read = inner.read(out);
        if read.is_err() {
            inner.stats.stream_errors += 1;
        }
        inner.note(read, AudioError::Stream)
    }

    fn stop(&mut self) {
        let mut inner = lock(&self.shared);
        if !inner.rx {
            return;
        }
        inner.rx = false;
        let stopped = inner.after_stop();
        let _ = inner.note(stopped, AudioError::Stream);
    }
}

/// The speaker port.
pub struct CodecSink<'b> {
    shared: Arc<Mutex<Inner<'b>>>,
}

impl PcmSink for CodecSink<'_> {
    fn start(&mut self, volume: VolumeLevel) -> Result<(), AudioError> {
        let mut inner = lock(&self.shared);
        inner.volume = i32::from(volume.codec_volume());
        if inner.tx {
            return Ok(());
        }
        let started = inner.start_tx();
        if started.is_err() && !inner.rx {
            let _ = inner.close_hardware();
        }
        inner.note(started, AudioError::Open)
    }

    fn write(&mut self, mono: &[i16]) -> Result<usize, AudioError> {
        let mut inner = lock(&self.shared);
        if !inner.tx {
            return Err(AudioError::NotStarted);
        }
        let written = inner.write(mono);
        if written.is_err() {
            inner.stats.stream_errors += 1;
        }
        inner.note(written, AudioError::Stream)
    }

    fn set_volume(&mut self, volume: VolumeLevel) -> Result<(), AudioError> {
        let mut inner = lock(&self.shared);
        if !inner.tx {
            return Err(AudioError::NotStarted);
        }
        inner.volume = i32::from(volume.codec_volume());
        let level = inner.volume;
        let set = inner.codec().and_then(|codec| codec.set_out_volume(level));
        inner.note(set, AudioError::Stream)
    }

    fn stop(&mut self) {
        let mut inner = lock(&self.shared);
        if !inner.tx {
            return;
        }
        inner.tx = false;
        let stopped = inner.after_stop();
        let _ = inner.note(stopped, AudioError::Stream);
    }
}

/// Whether the I2S data-in pin (GPIO16) has its output driver enabled, which it must never have.
/// Reads the GPIO output-enable register.
pub fn data_in_is_output() -> bool {
    use esp_idf_svc::sys;
    // SAFETY: a volatile read of a memory-mapped GPIO register of the chip; it has no side effects.
    let enabled = unsafe { core::ptr::read_volatile(sys::GPIO_ENABLE_REG as *const u32) };
    enabled & (1 << board::PIN_I2S_DIN) != 0
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![forbid(unsafe_code)]

//! Audio pipeline: block pool, capture and playback sessions, tones.

pub mod capture;
pub mod continuity;
pub mod fade;
pub mod pcm;
pub mod playback;
pub mod pool;
pub mod preroll;
pub mod probe;
pub mod tone;

pub use capture::{
    warm_samples, CaptureSession, CaptureSignal, CaptureWriter, LevelMeter, Phase, WriterState,
    CHUNK_SAMPLES, MIC_SETTLE,
};
pub use pcm::{downmix_left, expand_mono, AudioError, PcmSink, PcmSource};
pub use playback::{
    PlaybackError, PlaybackEvent, PlaybackPhase, PlaybackSession, PlaybackSignal, K_READ_WAIT,
    TAIL_SAMPLES,
};
pub use pool::{Block, BlockPool, Wait};
pub use preroll::{preroll_samples, PrerollRing, PrerollStats, PREROLL_FADE};
pub use tone::{sine_tone_chunk, sine_tone_len, tone};

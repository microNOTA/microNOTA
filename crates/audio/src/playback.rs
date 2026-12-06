// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The playback session: the audio thread's side of a playback.
//!
//! The card side fills the [`BlockPool`] with blocks of mono PCM bytes: the reader runs on the
//! stream thread (it reads the file; the firmware wires the threads). This session takes the blocks,
//! fades the audio in and out, writes it to the speaker and closes the output when the file is
//! over. It never touches the card and never waits for the reader: when the reader is late the
//! pool is empty, the session writes silence instead of audio and counts the underrun.
//!
//! The session owns no thread, no codec and no file: the tests drive it with a counter in the
//! pool and a sink that records what was written, and the firmware wraps it in its audio thread.

use std::fmt;
use std::ops::DerefMut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use nota_core::params::{P_SAMPLE_RATE, P_TAIL_SILENCE};
use nota_core::VolumeLevel;

use crate::fade::{fade_in, fade_out, rising, K_FADE};
use crate::pcm::{AudioError, PcmSink};
use crate::pool::{Block, BlockPool, Wait};

/// How long the session waits for a block before it writes silence instead: one read chunk.
/// The reader runs ahead of the speaker (the pool holds about 3 s), so the wait is short.
pub const K_READ_WAIT: Duration = Duration::from_millis(20);

/// The scratch is sized for the chunk the audio thread plays at a time.
const SCRATCH_SAMPLES: usize = crate::capture::CHUNK_SAMPLES;

/// The tail silence in samples: the silence that is appended so that the last
/// audio is not clipped.
pub const TAIL_SAMPLES: usize = (P_TAIL_SILENCE.get() * P_SAMPLE_RATE.get() as u64 / 1000) as usize;

/// Where the playback is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackPhase {
    /// Nothing is playing.
    Idle,
    /// The output is open and audio is being written.
    Playing,
    /// The output is closed and the position is kept.
    Paused,
    /// The file is over; the tail silence is being written.
    Tail,
    /// The playback is over; the output is closed.
    Done,
}

/// What the playback did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackEvent {
    /// Keep playing.
    Continue,
    /// The file ended: the tail silence was written and the output closed.
    Ended,
}

/// Why a playback could not go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackError {
    /// The file could not be read.
    Read,
    /// The speaker side failed.
    Audio(AudioError),
}

impl fmt::Display for PlaybackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlaybackError::Read => f.write_str("the recording could not be read"),
            PlaybackError::Audio(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for PlaybackError {}

/// The reader's outcome, shared with the session.
///
/// The reader fills the pool and closes it when the file is read; if it fails instead, it says
/// so here *before* it closes the pool. The session then stops the playback and closes the
/// output instead of playing the tail silence.
#[derive(Debug, Clone, Default)]
pub struct PlaybackSignal {
    failed: Arc<AtomicBool>,
}

impl PlaybackSignal {
    pub fn new() -> PlaybackSignal {
        PlaybackSignal::default()
    }

    /// The reader could not read the file (any more).
    pub fn fail(&self) {
        self.failed.store(true, Ordering::SeqCst);
    }

    /// Whether the reader failed.
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }
}

/// The fade in progress: the ramp of `K_FADE` samples at the start of a session and at every
/// resume, and the ramp down before the output is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fade {
    /// Full level.
    None,
    /// Fading in; the number of samples already faded.
    In(usize),
    /// Fading out; the number of samples already faded.
    Out(usize),
}

/// What the next piece of the file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chunk {
    /// Samples of the file (in the scratch).
    Audio(usize),
    /// The reader is late: the output gets silence.
    Silence,
    /// The file is over.
    End,
}

/// What a fetch of the pool found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fetch {
    /// A block is in the session.
    Block,
    /// The file is over.
    End,
    /// The reader is late.
    Late,
}

/// The audio thread's half of a playback.
#[derive(Debug)]
pub struct PlaybackSession<S, B> {
    pool: BlockPool<B>,
    sink: S,
    signal: PlaybackSignal,
    volume: VolumeLevel,
    phase: PlaybackPhase,
    /// The block being played.
    current: Option<Block<B>>,
    /// Bytes of `current` already played.
    offset: usize,
    /// Samples of the file played: the position.
    played: u64,
    /// Frames written to the speaker (with the fades and the tail silence).
    written: u64,
    /// The fade in progress.
    fade: Fade,
    /// The ramp of `K_FADE` gains.
    ramp: Vec<i32>,
    /// The samples to write (the file's samples or silence).
    scratch: Vec<i16>,
    /// Samples of tail silence still to write.
    tail_left: usize,
    /// How often the reader was too late.
    underruns: u32,
    /// The output is open.
    open: bool,
}

impl<S: PcmSink, B: DerefMut<Target = [u8]>> PlaybackSession<S, B> {
    /// A session that plays what the reader puts into `pool` to `sink` at `volume`.
    ///
    /// `signal` is the reader's outcome: the reader sets it when it fails and closes the pool
    /// when the file is read.
    pub fn new(
        pool: BlockPool<B>,
        sink: S,
        signal: PlaybackSignal,
        volume: VolumeLevel,
    ) -> PlaybackSession<S, B> {
        PlaybackSession {
            pool,
            sink,
            signal,
            volume,
            phase: PlaybackPhase::Idle,
            current: None,
            offset: 0,
            played: 0,
            written: 0,
            fade: Fade::None,
            ramp: rising(K_FADE),
            // one chunk of the audio thread (20 ms), so that its loop does not allocate
            scratch: Vec::with_capacity(SCRATCH_SAMPLES),
            tail_left: 0,
            underruns: 0,
            open: false,
        }
    }

    pub fn phase(&self) -> PlaybackPhase {
        self.phase
    }

    /// The position in the file: the samples of the recording that were played.
    pub fn position(&self) -> u64 {
        self.played
    }

    /// The elapsed time in whole seconds.
    pub fn elapsed_secs(&self) -> u64 {
        self.played / u64::from(P_SAMPLE_RATE.get())
    }

    /// The frames written to the speaker, with the fades and the tail silence.
    pub fn written(&self) -> u64 {
        self.written
    }

    /// How often the reader was too late and the output got silence instead of audio.
    pub fn underruns(&self) -> u32 {
        self.underruns
    }

    /// The volume of the output.
    pub fn volume(&self) -> VolumeLevel {
        self.volume
    }

    /// Whether the output is open (the codec draws current).
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens the output and fades in (`Idle` -> `Playing`).
    pub fn start(&mut self) -> Result<(), PlaybackError> {
        self.sink.start(self.volume).map_err(PlaybackError::Audio)?;
        self.open = true;
        self.phase = PlaybackPhase::Playing;
        self.fade = Fade::In(0);
        Ok(())
    }

    /// Plays the next `samples` frames of the file and returns what happened.
    ///
    /// The caller repeats this until it gets [`PlaybackEvent::Ended`]; every call writes at most
    /// `samples` frames, so the speaker is never fed more than one chunk at a time.
    pub fn play(&mut self, samples: usize) -> Result<PlaybackEvent, PlaybackError> {
        match self.phase {
            PlaybackPhase::Playing => self.play_file(samples),
            PlaybackPhase::Tail => self.play_tail(samples),
            _ => Ok(PlaybackEvent::Continue),
        }
    }

    /// Fades the output out and closes it; the position is kept.
    pub fn pause(&mut self) -> Result<(), PlaybackError> {
        if self.phase != PlaybackPhase::Playing {
            return Ok(());
        }
        let result = self.fade_out();
        self.phase = PlaybackPhase::Paused;
        result
    }

    /// Opens the output again and fades in at the stored position.
    pub fn resume(&mut self) -> Result<(), PlaybackError> {
        if self.phase != PlaybackPhase::Paused {
            return Ok(());
        }
        self.sink.start(self.volume).map_err(PlaybackError::Audio)?;
        self.open = true;
        self.phase = PlaybackPhase::Playing;
        self.fade = Fade::In(0);
        Ok(())
    }

    /// Fades the output out and closes it; the playback is over. A paused playback
    /// has closed the output already: nothing is written and nothing is closed again (the delete
    /// prompt stops a paused playback).
    pub fn stop(&mut self) -> Result<(), PlaybackError> {
        match self.phase {
            PlaybackPhase::Idle | PlaybackPhase::Done => return Ok(()),
            PlaybackPhase::Paused => {
                self.phase = PlaybackPhase::Done;
                return Ok(());
            }
            PlaybackPhase::Playing | PlaybackPhase::Tail => {}
        }
        let result = self.fade_out();
        self.phase = PlaybackPhase::Done;
        result
    }

    /// Gives the block in hand back to the pool. The caller does this when the playback is over:
    /// a block that was dropped instead would be missing from the pool for the rest of the boot
    /// (the device's blocks are allocated once).
    pub fn release(&mut self) {
        if let Some(block) = self.current.take() {
            self.pool.recycle(block);
        }
        self.offset = 0;
    }

    /// Sets the volume; it takes effect at once.
    pub fn set_volume(&mut self, volume: VolumeLevel) -> Result<(), PlaybackError> {
        self.volume = volume;
        if self.open {
            self.sink.set_volume(volume).map_err(PlaybackError::Audio)?;
        }
        Ok(())
    }

    /// Plays the file until it is over (the tail silence is written in the calls that follow).
    fn play_file(&mut self, samples: usize) -> Result<PlaybackEvent, PlaybackError> {
        if self.signal.failed() {
            return Err(self.fail(PlaybackError::Read));
        }
        let mut left = samples;
        while left > 0 {
            match self.next(left, true) {
                Chunk::Audio(n) => {
                    if let Err(e) = self.write_scratch(n) {
                        return Err(self.fail(e));
                    }
                    self.played += n as u64;
                    left -= n;
                }
                Chunk::Silence => {
                    // The reader is late: silence keeps the output alive (the position does
                    // not move, the file is played later).
                    self.underruns += 1;
                    self.fill_silence(left);
                    if let Err(e) = self.write_scratch(left) {
                        return Err(self.fail(e));
                    }
                    left = 0;
                }
                Chunk::End => {
                    if self.signal.failed() {
                        return Err(self.fail(PlaybackError::Read));
                    }
                    self.phase = PlaybackPhase::Tail;
                    self.tail_left = TAIL_SAMPLES;
                    return Ok(PlaybackEvent::Continue);
                }
            }
        }
        Ok(PlaybackEvent::Continue)
    }

    /// Writes the tail silence and closes the output when it is done.
    fn play_tail(&mut self, samples: usize) -> Result<PlaybackEvent, PlaybackError> {
        let n = self.tail_left.min(samples.max(1));
        self.fill_silence(n);
        if let Err(e) = self.write_scratch(n) {
            return Err(self.fail(e));
        }
        self.tail_left -= n;
        if self.tail_left == 0 {
            self.sink.stop();
            self.open = false;
            self.phase = PlaybackPhase::Done;
            return Ok(PlaybackEvent::Ended);
        }
        Ok(PlaybackEvent::Continue)
    }

    /// The playback failed: the output is faded out and closed.
    fn fail(&mut self, error: PlaybackError) -> PlaybackError {
        let _ = self.fade_out();
        self.phase = PlaybackPhase::Done;
        error
    }

    /// Fades the output out over `K_FADE` samples and closes it.
    ///
    /// The fade plays the audio that follows the command, attenuated; what is left of the
    /// current block stays in the session, so a resume continues exactly where the file was
    /// (no sample is skipped or repeated).
    fn fade_out(&mut self) -> Result<(), PlaybackError> {
        self.fade = Fade::Out(0);
        let mut left = K_FADE;
        let mut result = Ok(());
        while left > 0 {
            match self.next(left, false) {
                Chunk::Audio(n) => {
                    if let Err(e) = self.write_scratch(n) {
                        result = Err(e);
                        break;
                    }
                    self.played += n as u64;
                    left -= n;
                }
                Chunk::Silence | Chunk::End => {
                    // Nothing left to play: the fade runs over silence.
                    self.fill_silence(left);
                    if let Err(e) = self.write_scratch(left) {
                        result = Err(e);
                    }
                    left = 0;
                }
            }
        }
        self.sink.stop();
        self.open = false;
        result
    }

    /// The next piece of the file, in the scratch.
    ///
    /// `wait` says whether the session may wait for the reader: while the output is open it
    /// does (the pool holds seconds of audio), in a fade it does not.
    fn next(&mut self, max: usize, wait: bool) -> Chunk {
        loop {
            let has_samples = self
                .current
                .as_ref()
                .is_some_and(|block| block.len() - self.offset >= 2);
            if has_samples {
                break;
            }
            if let Some(block) = self.current.take() {
                self.pool.recycle(block);
            }
            self.offset = 0;
            match self.fetch(wait) {
                Fetch::Block => continue,
                Fetch::End => return Chunk::End,
                Fetch::Late => return Chunk::Silence,
            }
        }
        let n = self.take(max);
        Chunk::Audio(n)
    }

    /// Takes a block from the pool.
    fn fetch(&mut self, wait: bool) -> Fetch {
        let block = if wait {
            match self.pool.wait_full(K_READ_WAIT) {
                Wait::Block(block) => Some(block),
                Wait::Closed => return Fetch::End,
                Wait::Timeout => return Fetch::Late,
            }
        } else {
            match self.pool.try_take_full() {
                Some(block) => Some(block),
                None => {
                    return if self.pool.is_drained() {
                        Fetch::End
                    } else {
                        Fetch::Late
                    };
                }
            }
        };
        self.current = block;
        self.offset = 0;
        Fetch::Block
    }

    /// Copies the next samples of the current block into the scratch.
    fn take(&mut self, max: usize) -> usize {
        let Some(block) = self.current.as_ref() else {
            return 0;
        };
        let available = (block.len() - self.offset) / 2;
        let n = available.min(max);
        if n == 0 {
            return 0;
        }
        let bytes = &block.bytes()[self.offset..self.offset + n * 2];
        self.scratch.clear();
        self.scratch.extend(
            bytes
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]])),
        );
        self.offset += n * 2;
        n
    }

    /// Fills the scratch with silence.
    fn fill_silence(&mut self, n: usize) {
        self.scratch.clear();
        self.scratch.resize(n, 0);
    }

    /// Applies the fade to the scratch and writes it to the speaker.
    fn write_scratch(&mut self, n: usize) -> Result<(), PlaybackError> {
        match self.fade {
            Fade::None => {}
            Fade::In(pos) => {
                fade_in(&mut self.scratch[..n], &self.ramp, pos);
                let pos = pos + n;
                self.fade = if pos >= K_FADE {
                    Fade::None
                } else {
                    Fade::In(pos)
                };
            }
            Fade::Out(pos) => {
                fade_out(&mut self.scratch[..n], &self.ramp, pos);
                let pos = pos + n;
                self.fade = if pos >= K_FADE {
                    Fade::None
                } else {
                    Fade::Out(pos)
                };
            }
        }
        match self.sink.write(&self.scratch[..n]) {
            Ok(written) => {
                self.written += written as u64;
                Ok(())
            }
            Err(e) => Err(PlaybackError::Audio(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use std::sync::Mutex;

    type Pool = BlockPool<Box<[u8]>>;

    /// What the sink saw.
    #[derive(Default)]
    struct SinkState {
        written: Vec<i16>,
        starts: usize,
        stops: usize,
        volume: Option<VolumeLevel>,
        open: bool,
        fail_write: bool,
    }

    /// A sink that records everything and can be made to fail.
    #[derive(Clone, Default)]
    struct FakeSink {
        state: Arc<Mutex<SinkState>>,
    }

    impl FakeSink {
        fn written(&self) -> Vec<i16> {
            self.state.lock().unwrap().written.clone()
        }

        fn stops(&self) -> usize {
            self.state.lock().unwrap().stops
        }

        fn starts(&self) -> usize {
            self.state.lock().unwrap().starts
        }

        fn volume(&self) -> Option<VolumeLevel> {
            self.state.lock().unwrap().volume
        }

        fn fail_writes(&self) {
            self.state.lock().unwrap().fail_write = true;
        }
    }

    impl PcmSink for FakeSink {
        fn start(&mut self, volume: VolumeLevel) -> Result<(), AudioError> {
            let mut state = self.state.lock().unwrap();
            state.starts += 1;
            state.volume = Some(volume);
            state.open = true;
            Ok(())
        }

        fn write(&mut self, mono: &[i16]) -> Result<usize, AudioError> {
            let mut state = self.state.lock().unwrap();
            if !state.open {
                return Err(AudioError::NotStarted);
            }
            if state.fail_write {
                return Err(AudioError::Stream);
            }
            state.written.extend_from_slice(mono);
            Ok(mono.len())
        }

        fn set_volume(&mut self, volume: VolumeLevel) -> Result<(), AudioError> {
            self.state.lock().unwrap().volume = Some(volume);
            Ok(())
        }

        fn stop(&mut self) {
            let mut state = self.state.lock().unwrap();
            state.stops += 1;
            state.open = false;
        }
    }

    /// The counter signal: sample `n` is `n`.
    fn counter(n: usize) -> Vec<i16> {
        (0..n).map(|i| i as u16 as i16).collect()
    }

    /// Puts the samples into the pool as blocks of `block_samples`.
    fn fill(pool: &Pool, samples: &[i16], block_samples: usize) {
        for chunk in samples.chunks(block_samples) {
            let mut block = pool.take_free().unwrap();
            block.fill(chunk);
            pool.push_full(block);
        }
    }

    /// A session over a pool with the counter in it.
    fn session(
        samples: &[i16],
        block_samples: usize,
    ) -> (PlaybackSession<FakeSink, Box<[u8]>>, FakeSink) {
        let pool = Pool::heap(6, block_samples * 2);
        fill(&pool, samples, block_samples);
        pool.close();
        let sink = FakeSink::default();
        let session = PlaybackSession::new(
            pool,
            sink.clone(),
            PlaybackSignal::new(),
            VolumeLevel::DEFAULT,
        );
        (session, sink)
    }

    /// Plays until the file is over; returns the number of calls.
    fn play_to_the_end(session: &mut PlaybackSession<FakeSink, Box<[u8]>>) -> usize {
        let mut calls = 0;
        loop {
            calls += 1;
            match session.play(256).unwrap() {
                PlaybackEvent::Continue => {}
                PlaybackEvent::Ended => return calls,
            }
        }
    }

    #[test]
    fn the_tail_silence_is_the_parameter() {
        assert_eq!(TAIL_SAMPLES, 2560);
        assert_eq!(
            TAIL_SAMPLES as u64,
            P_TAIL_SILENCE.get() * u64::from(P_SAMPLE_RATE.get()) / 1000
        );
    }

    #[test]
    fn a_playback_fades_in_counts_the_position_and_ends_with_the_tail_silence() {
        let samples = counter(1000);
        let (mut session, sink) = session(&samples, 500);
        assert_eq!(session.phase(), PlaybackPhase::Idle);
        session.start().unwrap();
        assert_eq!(session.phase(), PlaybackPhase::Playing);
        assert_eq!(session.play(1000).unwrap(), PlaybackEvent::Continue);
        assert_eq!(session.position(), 1000);
        assert_eq!(session.elapsed_secs(), 0);

        // the file is over: the tail silence follows, then the output is closed
        assert_eq!(session.play(1000).unwrap(), PlaybackEvent::Continue);
        assert_eq!(session.phase(), PlaybackPhase::Tail);
        assert_eq!(session.play(1000).unwrap(), PlaybackEvent::Continue);
        assert_eq!(session.phase(), PlaybackPhase::Tail);
        assert_eq!(session.play(1000).unwrap(), PlaybackEvent::Continue);
        assert_eq!(session.phase(), PlaybackPhase::Tail);
        assert_eq!(session.play(1000).unwrap(), PlaybackEvent::Ended);
        assert_eq!(session.phase(), PlaybackPhase::Done);
        assert_eq!(sink.stops(), 1);
        assert!(!session.is_open());

        // the file's samples, then the tail silence
        let written = sink.written();
        assert_eq!(written.len(), 1000 + TAIL_SAMPLES);
        assert!(written[1000..].iter().all(|&s| s == 0));
    }

    #[test]
    fn the_first_samples_are_faded_in() {
        let samples = counter(1000);
        let (mut session, sink) = session(&samples, 500);
        session.start().unwrap();
        session.play(1000).unwrap();
        let written = sink.written();
        assert_eq!(written.len(), 1000);
        // the ramp starts at zero and reaches the level of the file
        assert_eq!(written[0], 0);
        assert_eq!(written[K_FADE - 1], samples[K_FADE - 1]);
        assert_eq!(written[K_FADE..], samples[K_FADE..]);
    }

    #[test]
    fn a_pause_and_a_resume_lose_no_sample() {
        let samples = counter(2000);
        let (mut session, sink) = session(&samples, 500);
        session.start().unwrap();
        session.play(1000).unwrap();
        assert_eq!(session.position(), 1000);

        // the pause fades out over `K_FADE` samples and closes the output
        session.pause().unwrap();
        assert_eq!(session.phase(), PlaybackPhase::Paused);
        assert_eq!(sink.stops(), 1);
        assert!(!session.is_open());
        assert_eq!(session.position(), (1000 + K_FADE) as u64);

        // the resume opens the output again at the same position
        session.resume().unwrap();
        assert_eq!(session.phase(), PlaybackPhase::Playing);
        assert_eq!(sink.starts(), 2);
        play_to_the_end(&mut session);

        // every sample of the file was written exactly once and in order
        assert_eq!(session.position(), 2000);
        let written = sink.written();
        assert_eq!(written.len(), 2000 + TAIL_SAMPLES);
        let ramp = rising(K_FADE);
        // the start fades in
        for i in 0..K_FADE {
            let want = crate::fade::scale(samples[i], ramp[i]);
            assert_eq!(written[i], want, "sample {i}");
        }
        // after the fade-in the file's samples are untouched
        assert_eq!(written[K_FADE..1000], samples[K_FADE..1000]);
        // the fade-out played the samples that follow, attenuated to silence
        for i in 0..K_FADE {
            let want = crate::fade::scale(samples[1000 + i], ramp[K_FADE - 1 - i]);
            assert_eq!(written[1000 + i], want, "sample {i}");
        }
        assert_eq!(written[1000 + K_FADE - 1], 0);
        // the resume fades in again
        for i in 0..K_FADE {
            let want = crate::fade::scale(samples[1000 + K_FADE + i], ramp[i]);
            assert_eq!(written[1000 + K_FADE + i], want, "sample {i}");
        }
        // after the fade-in the file continues where it stopped
        assert_eq!(
            written[1000 + 2 * K_FADE..2000],
            samples[1000 + 2 * K_FADE..2000]
        );
    }

    #[test]
    fn a_stop_fades_out_and_closes_the_output() {
        let samples = counter(2000);
        let (mut session, sink) = session(&samples, 500);
        session.start().unwrap();
        session.play(1000).unwrap();
        session.stop().unwrap();
        assert_eq!(session.phase(), PlaybackPhase::Done);
        assert_eq!(sink.stops(), 1);
        assert!(!session.is_open());
        assert_eq!(session.position(), (1000 + K_FADE) as u64);
        // the file is not played any further
        assert_eq!(session.play(256).unwrap(), PlaybackEvent::Continue);
        assert_eq!(sink.written().len(), 1000 + K_FADE);
    }

    #[test]
    fn releasing_gives_the_block_in_hand_back_so_the_pool_can_be_reused() {
        let pool = Pool::heap(3, 1000);
        fill(&pool, &counter(1500), 500);
        pool.close();
        let mut session = PlaybackSession::new(
            pool.clone(),
            FakeSink::default(),
            PlaybackSignal::new(),
            VolumeLevel::DEFAULT,
        );
        session.start().unwrap();
        session.play(100).unwrap();
        session.stop().unwrap();

        // a block is still in the session: the pool is not whole
        assert!(!pool.reopen());
        session.release();
        assert!(pool.reopen());
        assert_eq!((pool.free_len(), pool.full_len()), (3, 0));
    }

    #[test]
    fn a_stop_of_a_paused_playback_writes_nothing_and_closes_nothing_twice() {
        let samples = counter(2000);
        let (mut session, sink) = session(&samples, 500);
        session.start().unwrap();
        session.play(1000).unwrap();
        session.pause().unwrap();
        let written = sink.written().len();
        assert_eq!(sink.stops(), 1);
        // the output is closed: the stop must neither write to it nor close it again
        session.stop().unwrap();
        assert_eq!(session.phase(), PlaybackPhase::Done);
        assert_eq!(sink.written().len(), written);
        assert_eq!(sink.stops(), 1);
        assert!(!session.is_open());
    }

    #[test]
    fn a_reader_that_is_too_late_gives_silence_and_is_counted() {
        let pool = Pool::heap(2, 1024);
        let sink = FakeSink::default();
        let mut session = PlaybackSession::new(
            pool.clone(),
            sink.clone(),
            PlaybackSignal::new(),
            VolumeLevel::DEFAULT,
        );
        session.start().unwrap();
        // the pool is empty and open: the session waits and then writes silence
        assert_eq!(session.play(256).unwrap(), PlaybackEvent::Continue);
        assert_eq!(session.underruns(), 1);
        assert_eq!(session.position(), 0);
        assert_eq!(sink.written(), vec![0i16; 256]);
    }

    /// Plays a file of eight blocks with a reader that is half a step behind the speaker: it
    /// delivers one block every second call and starts `ahead` blocks in front.
    ///
    /// Returns the sink and the number of underruns.
    fn play_with_a_slow_reader(pool_blocks: usize, ahead: usize) -> (FakeSink, u32) {
        let samples = counter(4096);
        let pool = Pool::heap(pool_blocks, 1024);
        fill(&pool, &samples[..ahead * 512], 512);
        let sink = FakeSink::default();
        let mut session = PlaybackSession::new(
            pool.clone(),
            sink.clone(),
            PlaybackSignal::new(),
            VolumeLevel::DEFAULT,
        );
        session.start().unwrap();
        let mut delivered = ahead;
        let mut calls = 0;
        while session.position() < 4096 && calls < 200 {
            if calls % 2 == 0 && delivered < 8 {
                let from = delivered * 512;
                fill(&pool, &samples[from..from + 512], 512);
                delivered += 1;
            }
            calls += 1;
            session.play(512).unwrap();
        }
        (sink, session.underruns())
    }

    #[test]
    fn a_slow_reader_with_a_big_enough_pool_never_underruns() {
        // The pool holds the difference between the reader and the speaker, so the session
        // never has to write silence.
        let (sink, underruns) = play_with_a_slow_reader(12, 4);
        assert_eq!(underruns, 0, "the pool was big enough");
        // the audio is the counter, without a gap (the first K_FADE samples are faded in)
        let written = sink.written();
        assert_eq!(written.len(), 4096);
        for (i, &s) in written.iter().enumerate().skip(K_FADE) {
            assert_eq!(s, i as u16 as i16, "sample {i}");
        }
    }

    #[test]
    fn the_same_slow_reader_with_a_small_pool_starves() {
        let (_sink, underruns) = play_with_a_slow_reader(2, 1);
        assert!(underruns > 0, "the pool was too small");
    }

    #[test]
    fn a_reader_in_another_thread_fills_the_pool() {
        let pool = Pool::heap(6, 1024);
        let reader_pool = pool.clone();
        let reader = std::thread::spawn(move || {
            let mut next = 0usize;
            while let Some(mut block) = reader_pool.take_free() {
                let chunk: Vec<i16> = (next..next + 512).map(|i| i as u16 as i16).collect();
                next += 512;
                block.fill(&chunk);
                reader_pool.push_full(block);
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let sink = FakeSink::default();
        let mut session = PlaybackSession::new(
            pool.clone(),
            sink.clone(),
            PlaybackSignal::new(),
            VolumeLevel::DEFAULT,
        );
        session.start().unwrap();
        let mut played = 0u64;
        while played < 4096 {
            session.play(512).unwrap();
            played = session.position();
        }
        assert_eq!(session.underruns(), 0, "the reader was in time");
        // the audio is the counter, without a gap (the first K_FADE samples are faded in)
        let written = sink.written();
        assert_eq!(written.len() as u64, played);
        for (i, &s) in written.iter().enumerate().skip(K_FADE) {
            assert_eq!(s, i as u16 as i16, "sample {i}");
        }
        drop(reader);
    }

    #[test]
    fn a_failing_output_closes_the_output_and_ends_the_playback() {
        let samples = counter(2000);
        let (mut session, sink) = session(&samples, 500);
        session.start().unwrap();
        sink.fail_writes();
        let error = session.play(256).unwrap_err();
        assert_eq!(error, PlaybackError::Audio(AudioError::Stream));
        assert_eq!(session.phase(), PlaybackPhase::Done);
        assert_eq!(sink.stops(), 1);
        assert!(!session.is_open());
    }

    #[test]
    fn a_failing_reader_closes_the_output_and_ends_the_playback() {
        let samples = counter(2000);
        let pool = Pool::heap(6, 1000);
        fill(&pool, &samples, 500);
        pool.close();
        let sink = FakeSink::default();
        let signal = PlaybackSignal::new();
        let mut session =
            PlaybackSession::new(pool, sink.clone(), signal.clone(), VolumeLevel::DEFAULT);
        // the reader fails before the session plays anything
        signal.fail();
        session.start().unwrap();
        let error = session.play(256).unwrap_err();
        assert_eq!(error, PlaybackError::Read);
        assert_eq!(session.phase(), PlaybackPhase::Done);
        assert_eq!(sink.stops(), 1);
        assert!(!session.is_open());
    }

    #[test]
    fn the_volume_takes_effect_at_once_and_survives_a_pause() {
        let samples = counter(2000);
        let (mut session, sink) = session(&samples, 500);
        session.start().unwrap();
        let louder = VolumeLevel::DEFAULT.next();
        session.set_volume(louder).unwrap();
        assert_eq!(session.volume(), louder);
        assert_eq!(sink.volume(), Some(louder));
        // while the output is closed the level is kept and used at the next start
        session.pause().unwrap();
        session.set_volume(VolumeLevel::DEFAULT).unwrap();
        assert_eq!(sink.volume(), Some(louder));
        session.resume().unwrap();
        assert_eq!(sink.volume(), Some(VolumeLevel::DEFAULT));
    }

    #[test]
    fn a_playback_that_is_not_running_does_nothing() {
        let samples = counter(100);
        let (mut session, sink) = session(&samples, 500);
        assert_eq!(session.play(256).unwrap(), PlaybackEvent::Continue);
        assert_eq!(session.phase(), PlaybackPhase::Idle);
        session.pause().unwrap();
        assert_eq!(session.phase(), PlaybackPhase::Idle);
        session.resume().unwrap();
        assert_eq!(session.phase(), PlaybackPhase::Idle);
        session.stop().unwrap();
        assert_eq!(session.phase(), PlaybackPhase::Idle);
        assert_eq!(sink.written().len(), 0);
        assert_eq!(sink.stops(), 0);
    }
}

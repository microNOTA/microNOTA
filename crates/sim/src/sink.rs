// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The speaker of the simulation: it keeps the samples that were written, so a
//! scenario can check what the device really played and not only what the screen showed.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nota_audio::{AudioError, PcmSink};
use nota_core::VolumeLevel;

/// What the speaker did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpeakerState {
    /// How often the output was opened.
    pub starts: usize,
    /// How often the output was closed.
    pub stops: usize,
    /// The volume of the last open.
    pub volume: Option<VolumeLevel>,
    /// Whether the output is open now.
    pub open: bool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The speaker of the simulation.
///
/// The samples are written to a log the scenario can read, so a playback can be checked sample
/// by sample: the file's audio, the fades and the silence of an underrun are all
/// visible here.
#[derive(Debug, Clone, Default)]
pub struct SimSink {
    state: Arc<Mutex<SpeakerState>>,
    written: Arc<Mutex<Vec<i16>>>,
}

impl SimSink {
    pub fn new() -> SimSink {
        SimSink::default()
    }

    /// The samples that were written, in order.
    pub fn written(&self) -> Vec<i16> {
        lock(&self.written).clone()
    }

    /// What the speaker did.
    pub fn state(&self) -> SpeakerState {
        *lock(&self.state)
    }

    /// Forgets what was written and how often the output was opened (a new playback).
    pub fn reset(&self) {
        lock(&self.written).clear();
        *lock(&self.state) = SpeakerState::default();
    }
}

impl PcmSink for SimSink {
    fn start(&mut self, volume: VolumeLevel) -> Result<(), AudioError> {
        let mut state = lock(&self.state);
        state.starts += 1;
        state.volume = Some(volume);
        state.open = true;
        Ok(())
    }

    fn write(&mut self, mono: &[i16]) -> Result<usize, AudioError> {
        if !lock(&self.state).open {
            return Err(AudioError::NotStarted);
        }
        lock(&self.written).extend_from_slice(mono);
        Ok(mono.len())
    }

    fn set_volume(&mut self, volume: VolumeLevel) -> Result<(), AudioError> {
        let mut state = lock(&self.state);
        if !state.open {
            return Err(AudioError::NotStarted);
        }
        state.volume = Some(volume);
        Ok(())
    }

    fn stop(&mut self) {
        let mut state = lock(&self.state);
        state.stops += 1;
        state.open = false;
    }
}

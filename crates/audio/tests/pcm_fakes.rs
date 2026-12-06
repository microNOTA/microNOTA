// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The audio ports can be implemented without hardware and used as trait objects;
//! a recording-style loop and a playback-style loop run on fakes.

use nota_audio::{downmix_left, expand_mono, AudioError, PcmSink, PcmSource};
use nota_core::VolumeLevel;

/// Stereo counter: left = n, right = -n, delivered in frames of the requested size.
struct FakeSource {
    started: bool,
    next: i16,
    rail_on: bool,
}

impl PcmSource for FakeSource {
    fn start(&mut self) -> Result<(), AudioError> {
        self.started = true;
        self.rail_on = true;
        Ok(())
    }

    fn read(&mut self, out: &mut [i16]) -> Result<usize, AudioError> {
        if !self.started {
            return Err(AudioError::NotStarted);
        }
        let mut stereo = Vec::new();
        for _ in 0..out.len() {
            stereo.extend([self.next, -self.next]);
            self.next += 1;
        }
        Ok(downmix_left(&stereo, out))
    }

    fn stop(&mut self) {
        self.started = false;
        self.rail_on = false;
    }
}

#[derive(Default)]
struct FakeSink {
    started: bool,
    volume: Option<VolumeLevel>,
    heard: Vec<i16>,
}

impl PcmSink for FakeSink {
    fn start(&mut self, volume: VolumeLevel) -> Result<(), AudioError> {
        self.started = true;
        self.volume = Some(volume);
        Ok(())
    }

    fn write(&mut self, mono: &[i16]) -> Result<usize, AudioError> {
        if !self.started {
            return Err(AudioError::NotStarted);
        }
        let mut stereo = vec![0; mono.len() * 2];
        let frames = expand_mono(mono, &mut stereo);
        self.heard.extend(stereo[..frames * 2].iter().step_by(2));
        Ok(frames)
    }

    fn set_volume(&mut self, volume: VolumeLevel) -> Result<(), AudioError> {
        if !self.started {
            return Err(AudioError::NotStarted);
        }
        self.volume = Some(volume);
        Ok(())
    }

    fn stop(&mut self) {
        self.started = false;
    }
}

#[test]
fn a_source_delivers_mono_after_start_and_releases_the_rail_on_stop() {
    let mut source: Box<dyn PcmSource> = Box::new(FakeSource {
        started: false,
        next: 1,
        rail_on: false,
    });
    let mut buf = [0i16; 4];
    assert_eq!(source.read(&mut buf), Err(AudioError::NotStarted));
    assert_eq!(source.start(), Ok(()));
    assert_eq!(source.read(&mut buf), Ok(4));
    assert_eq!(buf, [1, 2, 3, 4]);
    source.stop();
    source.stop();
    assert_eq!(source.read(&mut buf), Err(AudioError::NotStarted));
}

#[test]
fn a_sink_plays_what_it_is_given_and_follows_the_volume() {
    let mut sink: Box<dyn PcmSink> = Box::new(FakeSink::default());
    assert_eq!(sink.write(&[1]), Err(AudioError::NotStarted));
    assert_eq!(
        sink.set_volume(VolumeLevel::DEFAULT),
        Err(AudioError::NotStarted)
    );
    assert_eq!(sink.start(VolumeLevel::DEFAULT), Ok(()));
    assert_eq!(sink.write(&[5, 6, 7]), Ok(3));
    assert_eq!(sink.set_volume(VolumeLevel::DEFAULT.next()), Ok(()));
    sink.stop();
    assert_eq!(sink.write(&[1]), Err(AudioError::NotStarted));
}

#[test]
fn a_loop_from_source_to_sink_loses_nothing() {
    let mut source = FakeSource {
        started: false,
        next: 100,
        rail_on: false,
    };
    let mut sink = FakeSink::default();
    source.start().expect("start");
    sink.start(VolumeLevel::DEFAULT).expect("start");
    let mut buf = [0i16; 240];
    for _ in 0..5 {
        let n = source.read(&mut buf).expect("read");
        assert_eq!(sink.write(&buf[..n]), Ok(n));
    }
    assert_eq!(sink.heard.len(), 1200);
    assert!(sink.heard.iter().copied().eq(100..1300));
    assert!(source.rail_on);
    source.stop();
    assert!(!source.rail_on);
}

#[test]
fn errors_have_readable_messages() {
    assert_eq!(
        AudioError::Open.to_string(),
        "audio device could not be started"
    );
    assert_eq!(AudioError::Stream.to_string(), "audio stream error");
    assert_eq!(
        AudioError::NotStarted.to_string(),
        "audio device is not started"
    );
}

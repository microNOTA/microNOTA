// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The pre-roll ring: the microphone's samples held in memory while the hold decision is still
//! open. The first `MIC_SETTLE` after the first read is never kept; the oldest kept samples are
//! faded in when the ring is handed to a [`CaptureSession`] (the file's first sample is the
//! ring's first), and a ring that is discarded leaves nothing anywhere. Neither call can be
//! made twice: both consume the ring and give the storage back. No allocation after `new`, no
//! logging: the audio thread pushes into it.

use std::ops::DerefMut;

use nota_core::params::{K_PREROLL, P_SAMPLE_RATE};

use crate::capture::{CaptureSession, MIC_SETTLE};
use crate::fade::{self, UNITY};

/// Samples of the fade-in at the start of what is handed over: 10 ms at 16 kHz. The codec's
/// first kept samples sit on an offset that decays over about 300 ms; the ramp keeps the
/// file's start from clicking.
pub const PREROLL_FADE: usize = 160;

/// Samples in the pre-roll length: the storage a product ring is made of.
pub const fn preroll_samples() -> usize {
    (K_PREROLL.get() * P_SAMPLE_RATE.get() as u64 / 1000) as usize
}

const fn settle_samples() -> u64 {
    MIC_SETTLE.get() * P_SAMPLE_RATE.get() as u64 / 1000
}

/// What the ring has seen, for the board run to read (`overwritten` must stay 0: the ring
/// covers the time until the hand-over).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrerollStats {
    /// Samples read from the microphone, the settling ones included.
    pub read: u64,
    /// Samples held now.
    pub held: usize,
    /// Kept samples pushed out by newer ones before the hand-over.
    pub overwritten: u64,
}

/// A ring of mono samples over any `DerefMut<Target = [i16]>` storage (a `Box<[i16]>` on the
/// host, the platform's internal-RAM buffer on the device).
#[derive(Debug)]
pub struct PrerollRing<S> {
    buf: S,
    /// Where the next kept sample goes.
    head: usize,
    held: usize,
    settle_left: u64,
    read: u64,
    overwritten: u64,
    ramp: [i32; PREROLL_FADE],
}

impl PrerollRing<Box<[i16]>> {
    /// A ring of `samples` samples on the heap (tests, the host).
    pub fn heap(samples: usize) -> PrerollRing<Box<[i16]>> {
        PrerollRing::new(vec![0; samples].into_boxed_slice())
    }
}

impl<S: DerefMut<Target = [i16]>> PrerollRing<S> {
    /// An empty ring over `buf`; its length is the ring's span.
    pub fn new(buf: S) -> PrerollRing<S> {
        let mut ramp = [UNITY; PREROLL_FADE];
        ramp.copy_from_slice(&fade::rising(PREROLL_FADE));
        PrerollRing {
            buf,
            head: 0,
            held: 0,
            settle_left: settle_samples(),
            read: 0,
            overwritten: 0,
            ramp,
        }
    }

    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    pub fn stats(&self) -> PrerollStats {
        PrerollStats {
            read: self.read,
            held: self.held,
            overwritten: self.overwritten,
        }
    }

    /// Takes one read of the microphone. The samples of the settling time are dropped; the
    /// rest go in behind the older ones, which fall out of the ring's far end when it is full.
    pub fn push(&mut self, chunk: &[i16]) {
        self.read += chunk.len() as u64;
        let skip = chunk.len().min(self.settle_left as usize);
        self.settle_left -= skip as u64;
        let mut rest = &chunk[skip..];
        let cap = self.buf.len();
        if cap == 0 {
            self.overwritten += rest.len() as u64;
            return;
        }
        if rest.len() > cap {
            let lost = rest.len() - cap;
            self.overwritten += (lost + self.held) as u64;
            self.held = 0;
            self.head = 0;
            rest = &rest[lost..];
        }
        let first = rest.len().min(cap - self.head);
        self.buf[self.head..self.head + first].copy_from_slice(&rest[..first]);
        self.buf[..rest.len() - first].copy_from_slice(&rest[first..]);
        self.head = (self.head + rest.len()) % cap;
        let total = self.held + rest.len();
        self.overwritten += total.saturating_sub(cap) as u64;
        self.held = total.min(cap);
    }

    /// The hold: hands the oldest sample first, the first `PREROLL_FADE` of them faded in, to
    /// `session` (made with no warm-up: the ring already skipped it) and gives the storage
    /// back. The session decides what happens to a full pool as for any other read.
    pub fn hand_over(mut self, session: &mut CaptureSession<impl DerefMut<Target = [u8]>>) -> S {
        let cap = self.buf.len();
        let start = (self.head + cap - self.held) % cap.max(1);
        let first_len = self.held.min(cap - start);
        let (left, right) = self.buf.split_at_mut(start);
        let (first, second) = (&mut right[..first_len], &mut left[..self.held - first_len]);
        fade::fade_in(first, &self.ramp, 0);
        fade::fade_in(second, &self.ramp, first_len);
        session.push(first);
        if !second.is_empty() {
            session.push(second);
        }
        self.buf
    }

    /// The tap: the samples are dropped unseen and the storage is given back.
    pub fn discard(self) -> S {
        self.buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::{CaptureSignal, CaptureWriter, WriterState};
    use crate::pool::BlockPool;
    use nota_core::recording::CaptureSink;
    use std::io;

    #[derive(Default)]
    struct MemSink {
        bytes: Vec<u8>,
    }

    impl CaptureSink for MemSink {
        fn append(&mut self, pcm: &[u8]) -> io::Result<()> {
            self.bytes.extend_from_slice(pcm);
            Ok(())
        }
        fn checkpoint(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn written(&self) -> u64 {
            self.bytes.len() as u64
        }
    }

    const SETTLE: usize = settle_samples() as usize;

    /// The microphone: sample `n` has the value `1000 + n`, so that its position can be read
    /// back from the file (wraps never reach 32 767 in these tests).
    fn feed(ring: &mut PrerollRing<Box<[i16]>>, from: usize, to: usize) {
        let samples: Vec<i16> = (from..to).map(|n| 1000 + n as i16).collect();
        for chunk in samples.chunks(320) {
            ring.push(chunk);
        }
    }

    fn file_of(ring: PrerollRing<Box<[i16]>>) -> Vec<i16> {
        let pool = BlockPool::heap(6, 2_048);
        let signal = CaptureSignal::new();
        let mut session = CaptureSession::new(pool.clone(), signal.clone(), 0);
        let mut writer = CaptureWriter::new(pool, signal, MemSink::default(), u64::MAX / 2);
        ring.hand_over(&mut session);
        session.finish();
        assert_eq!(writer.service(), WriterState::Done);
        writer
            .into_sink()
            .bytes
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect()
    }

    #[test]
    fn the_product_ring_holds_one_second() {
        assert_eq!(preroll_samples(), 16_000);
        assert_eq!(SETTLE, 3_840);
    }

    #[test]
    fn the_settling_time_is_never_kept() {
        let mut ring = PrerollRing::heap(8_000);
        feed(&mut ring, 0, SETTLE);
        assert_eq!(ring.stats().held, 0);
        feed(&mut ring, SETTLE, SETTLE + 1_000);
        assert_eq!(ring.stats().held, 1_000);
        assert_eq!(ring.stats().read, SETTLE as u64 + 1_000);
        let file = file_of(ring);
        assert_eq!(file.len(), 1_000);
        // the fade has not reached the 161st sample on
        assert_eq!(file[PREROLL_FADE], 1000 + (SETTLE + PREROLL_FADE) as i16);
        assert_eq!(file[999], 1000 + (SETTLE + 999) as i16);
    }

    #[test]
    fn the_settling_time_may_end_inside_a_chunk() {
        let mut ring = PrerollRing::heap(8_000);
        feed(&mut ring, 0, SETTLE - 100);
        let tail: Vec<i16> = (SETTLE - 100..SETTLE + 220)
            .map(|n| 1000 + n as i16)
            .collect();
        ring.push(&tail);
        assert_eq!(ring.stats().held, 220);
        let file = file_of(ring);
        assert_eq!(file.len(), 220);
        assert_eq!(file[200], 1000 + (SETTLE + 200) as i16);
    }

    #[test]
    fn the_first_ten_milliseconds_are_faded_in() {
        let mut ring = PrerollRing::heap(8_000);
        ring.push(&[0; SETTLE]);
        ring.push(&[10_000; 640]);
        let file = file_of(ring);
        assert_eq!(file.len(), 640);
        assert_eq!(file[0], 0);
        assert!(file[..PREROLL_FADE].windows(2).all(|w| w[0] <= w[1]));
        assert!(file[3] > 0 && file[3] < 100);
        assert!(file[PREROLL_FADE / 2] > 4_000 && file[PREROLL_FADE / 2] < 6_000);
        assert!(file[PREROLL_FADE..].iter().all(|&s| s == 10_000));
        assert_eq!(file[PREROLL_FADE - 1], 10_000);
    }

    #[test]
    fn a_ring_that_wraps_hands_over_the_newest_in_order() {
        let mut ring = PrerollRing::heap(1_000);
        feed(&mut ring, 0, SETTLE + 2_500);
        let stats = ring.stats();
        assert_eq!(stats.held, 1_000);
        assert_eq!(stats.overwritten, 1_500);
        let file = file_of(ring);
        assert_eq!(file.len(), 1_000);
        let oldest = SETTLE + 1_500;
        for (i, &s) in file.iter().enumerate().skip(PREROLL_FADE) {
            assert_eq!(s, 1000 + (oldest + i) as i16, "sample {i}");
        }
    }

    #[test]
    fn a_chunk_longer_than_the_ring_keeps_its_tail() {
        let mut ring = PrerollRing::heap(500);
        feed(&mut ring, 0, SETTLE);
        let big: Vec<i16> = (0..1_200).map(|n| 5_000 + n as i16).collect();
        ring.push(&big[..300]);
        ring.push(&big[300..]);
        let stats = ring.stats();
        assert_eq!((stats.held, stats.overwritten), (500, 700));
        let file = file_of(ring);
        assert_eq!(file.len(), 500);
        assert_eq!(file[499], 5_000 + 1_199);
        assert_eq!(file[PREROLL_FADE], 5_000 + 700 + PREROLL_FADE as i16);
    }

    #[test]
    fn the_hand_over_continues_into_the_running_capture() {
        let mut ring = PrerollRing::heap(2_000);
        feed(&mut ring, 0, SETTLE + 700);
        let pool = BlockPool::heap(6, 2_048);
        let signal = CaptureSignal::new();
        let mut session = CaptureSession::new(pool.clone(), signal.clone(), 0);
        let mut writer = CaptureWriter::new(pool, signal, MemSink::default(), u64::MAX / 2);
        ring.hand_over(&mut session);
        let more: Vec<i16> = (SETTLE + 700..SETTLE + 1_000)
            .map(|n| 1000 + n as i16)
            .collect();
        session.push(&more);
        session.finish();
        writer.service();
        let file: Vec<i16> = writer
            .into_sink()
            .bytes
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert_eq!(file.len(), 1_000);
        for (i, &s) in file.iter().enumerate().skip(PREROLL_FADE) {
            assert_eq!(s, 1000 + (SETTLE + i) as i16, "sample {i}");
        }
    }

    #[test]
    fn a_tap_leaves_nothing_in_the_pool_or_the_file() {
        let mut ring = PrerollRing::heap(2_000);
        feed(&mut ring, 0, SETTLE + 1_500);
        let pool: BlockPool<Box<[u8]>> = BlockPool::heap(6, 2_048);
        let signal = CaptureSignal::new();
        let mut writer = CaptureWriter::new(pool.clone(), signal, MemSink::default(), u64::MAX / 2);
        let storage = ring.discard();
        assert_eq!(storage.len(), 2_000);
        assert_eq!(writer.service(), WriterState::Running);
        assert_eq!(writer.blocks_written(), 0);
        assert!(writer.sink().bytes.is_empty());
        assert!(pool.try_take_full().is_none());
    }

    #[test]
    fn an_empty_ring_hands_over_nothing() {
        let ring = PrerollRing::heap(1_000);
        assert!(file_of(ring).is_empty());
        let none = PrerollRing::heap(0);
        assert!(file_of(none).is_empty());
    }

    #[test]
    fn a_ring_without_room_counts_what_it_could_not_keep() {
        let mut ring = PrerollRing::heap(0);
        feed(&mut ring, 0, SETTLE + 100);
        assert_eq!(ring.stats().overwritten, 100);
        assert_eq!(ring.stats().held, 0);
    }
}

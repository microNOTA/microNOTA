// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The pool of audio blocks between the audio thread and the card thread.
//!
//! The pool owns a fixed set of blocks, allocated once. A block is always in exactly one place:
//! free (waiting for the producer), held by the producer (being filled), full (waiting for the
//! consumer), or held by the consumer (being written). Moving the block itself between the two
//! queues is the safe form of "queues of indices": there is no way to touch a block that the
//! other side holds. Neither side waits for the other on the audio path: the producer's
//! [`BlockPool::take_free`] never blocks, and when it finds no free block it records an
//! *overrun* so the capture can end gracefully instead of dropping samples silently.
//!
//! The storage of one block is any `DerefMut<Target = [u8]> + Send`: a `Box<[u8]>` on the host,
//! the platform's DMA-capable internal-RAM buffer on the device.

use std::collections::VecDeque;
use std::ops::DerefMut;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use nota_core::params::{K_BLOCK, K_POOL_BLOCKS};

/// One block of 16-bit mono audio as little-endian bytes.
#[derive(Debug)]
pub struct Block<B> {
    buf: B,
    len: usize,
}

impl<B: DerefMut<Target = [u8]>> Block<B> {
    pub fn new(buf: B) -> Block<B> {
        Block { buf, len: 0 }
    }

    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    /// Bytes filled.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn is_full(&self) -> bool {
        self.len >= self.capacity()
    }

    /// The filled bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// The room that is left, for a reader that fills the block (playback).
    pub fn spare_mut(&mut self) -> &mut [u8] {
        &mut self.buf[self.len..]
    }

    /// Declares `len` bytes filled (at most the capacity).
    pub fn set_len(&mut self, len: usize) {
        self.len = len.min(self.capacity());
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Appends as many whole samples as fit and returns how many were taken.
    pub fn fill(&mut self, samples: &[i16]) -> usize {
        let room = (self.capacity() - self.len) / 2;
        let taken = room.min(samples.len());
        let dest = &mut self.buf[self.len..self.len + taken * 2];
        for (bytes, sample) in dest.chunks_exact_mut(2).zip(samples) {
            bytes.copy_from_slice(&sample.to_le_bytes());
        }
        self.len += taken * 2;
        taken
    }
}

#[derive(Debug)]
struct State<B> {
    free: VecDeque<Block<B>>,
    full: VecDeque<Block<B>>,
    total: usize,
    low_water: usize,
    overruns: u32,
    closed: bool,
}

#[derive(Debug)]
struct Shared<B> {
    state: Mutex<State<B>>,
    filled: Condvar,
    freed: Condvar,
}

/// What [`BlockPool::wait_full`] and [`BlockPool::wait_free`] found.
#[derive(Debug)]
pub enum Wait<B> {
    Block(Block<B>),
    Timeout,
    /// The producer closed the pool and every block has been taken.
    Closed,
}

/// The shared handle: clone it for the other thread.
#[derive(Debug)]
pub struct BlockPool<B> {
    shared: Arc<Shared<B>>,
}

impl<B> Clone for BlockPool<B> {
    fn clone(&self) -> Self {
        BlockPool {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl<B: DerefMut<Target = [u8]>> BlockPool<B> {
    /// A pool of these blocks, all free. Block sizes must be even (whole samples).
    pub fn new(buffers: impl IntoIterator<Item = B>) -> BlockPool<B> {
        let free: VecDeque<Block<B>> = buffers.into_iter().map(Block::new).collect();
        let total = free.len();
        BlockPool {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    free,
                    full: VecDeque::new(),
                    total,
                    low_water: total,
                    overruns: 0,
                    closed: false,
                }),
                filled: Condvar::new(),
                freed: Condvar::new(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State<B>> {
        self.shared.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A free block for the producer, empty. `None` means the card side is too far behind: the
    /// pool counts an overrun and the capture ends. Never blocks.
    pub fn take_free(&self) -> Option<Block<B>> {
        let mut state = self.lock();
        match state.free.pop_front() {
            Some(block) => {
                state.low_water = state.low_water.min(state.free.len());
                Some(block)
            }
            None => {
                state.overruns += 1;
                None
            }
        }
    }

    /// A free block for a producer that may wait: the reader of a playback runs ahead of the
    /// speaker and sleeps here until the session has used a block, so a paused playback wakes
    /// nothing. No overrun is counted. `Closed` wins over a free block: the other
    /// side is done with the session. A condition that already holds returns without reading the
    /// clock, which the simulator on wasm does not have (the same in `wait_full`).
    pub fn wait_free(&self, timeout: Duration) -> Wait<B> {
        let mut state = self.lock();
        if state.free.is_empty() && !state.closed {
            state = self
                .shared
                .freed
                .wait_timeout_while(state, timeout, |s| s.free.is_empty() && !s.closed)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        if state.closed {
            return Wait::Closed;
        }
        match state.free.pop_front() {
            Some(block) => {
                state.low_water = state.low_water.min(state.free.len());
                Wait::Block(block)
            }
            None => Wait::Timeout,
        }
    }

    /// Hands a filled block to the consumer.
    pub fn push_full(&self, block: Block<B>) {
        self.lock().full.push_back(block);
        self.shared.filled.notify_one();
    }

    /// The oldest filled block, if any.
    pub fn try_take_full(&self) -> Option<Block<B>> {
        self.lock().full.pop_front()
    }

    /// Waits for a filled block, up to `timeout`.
    pub fn wait_full(&self, timeout: Duration) -> Wait<B> {
        let mut state = self.lock();
        if state.full.is_empty() && !state.closed {
            state = self
                .shared
                .filled
                .wait_timeout_while(state, timeout, |s| s.full.is_empty() && !s.closed)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        match state.full.pop_front() {
            Some(block) => Wait::Block(block),
            None if state.closed => Wait::Closed,
            None => Wait::Timeout,
        }
    }

    /// Gives a written block back to the producer.
    pub fn recycle(&self, mut block: Block<B>) {
        block.clear();
        self.lock().free.push_back(block);
        self.shared.freed.notify_one();
    }

    /// The session is over: no more blocks will be pushed, and a side that waits for a free
    /// block (the reader of a playback) stops waiting.
    pub fn close(&self) {
        self.lock().closed = true;
        self.shared.filled.notify_all();
        self.shared.freed.notify_all();
    }

    pub fn is_closed(&self) -> bool {
        self.lock().closed
    }

    /// Readies the pool for the next session (the buffers are allocated once and kept): it is
    /// open again, blocks left in the full queue go back to the free one, and the
    /// counters start from zero. Returns `false` if a block is still held elsewhere, which means
    /// the previous session has not ended.
    pub fn reopen(&self) -> bool {
        let mut state = self.lock();
        while let Some(mut block) = state.full.pop_front() {
            block.clear();
            state.free.push_back(block);
        }
        state.closed = false;
        state.overruns = 0;
        state.low_water = state.free.len();
        state.free.len() == state.total
    }

    /// Closed and nothing left to write.
    pub fn is_drained(&self) -> bool {
        let state = self.lock();
        state.closed && state.full.is_empty()
    }

    pub fn total(&self) -> usize {
        self.lock().total
    }

    pub fn free_len(&self) -> usize {
        self.lock().free.len()
    }

    pub fn full_len(&self) -> usize {
        self.lock().full.len()
    }

    /// The fewest free blocks seen right after a `take_free` (how close the card side came to
    /// stalling the capture).
    pub fn low_water(&self) -> usize {
        self.lock().low_water
    }

    /// How often `take_free` found nothing.
    pub fn overruns(&self) -> u32 {
        self.lock().overruns
    }
}

impl BlockPool<Box<[u8]>> {
    /// `count` blocks of `size` bytes on the heap (host and tests).
    pub fn heap(count: usize, size: usize) -> BlockPool<Box<[u8]>> {
        BlockPool::new((0..count).map(|_| vec![0u8; size].into_boxed_slice()))
    }

    /// The product's pool: `K_POOL_BLOCKS` blocks of `K_BLOCK` bytes.
    pub fn standard() -> BlockPool<Box<[u8]>> {
        BlockPool::heap(K_POOL_BLOCKS, K_BLOCK.get() as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn counter_bytes(from: usize, n: usize) -> Vec<i16> {
        (from..from + n).map(|i| i as u16 as i16).collect()
    }

    fn samples_of(block: &Block<Box<[u8]>>) -> Vec<i16> {
        block
            .bytes()
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect()
    }

    #[test]
    fn the_standard_pool_has_five_blocks_of_sixteen_kib() {
        let pool = BlockPool::standard();
        assert_eq!((pool.total(), pool.free_len()), (5, 5));
        let block = pool.take_free().unwrap();
        assert_eq!(block.capacity(), 16_384);
        assert!(block.is_empty() && !block.is_full());
    }

    #[test]
    fn fill_takes_whole_samples_and_reports_how_many() {
        let pool = BlockPool::heap(1, 10);
        let mut block = pool.take_free().unwrap();
        assert_eq!(block.fill(&[1, 2, 3]), 3);
        assert_eq!(block.fill(&[4, 5, 6, 7]), 2);
        assert!(block.is_full());
        assert_eq!(block.fill(&[8]), 0);
        assert_eq!(block.bytes(), &[1, 0, 2, 0, 3, 0, 4, 0, 5, 0]);
    }

    #[test]
    fn an_overrun_is_reported_exactly_when_no_block_is_free() {
        let pool = BlockPool::heap(3, 4);
        let held: Vec<_> = (0..3).map(|_| pool.take_free().unwrap()).collect();
        assert_eq!((pool.free_len(), pool.overruns()), (0, 0));
        assert!(pool.take_free().is_none());
        assert!(pool.take_free().is_none());
        assert_eq!(pool.overruns(), 2);
        let mut held = held.into_iter();
        pool.recycle(held.next().unwrap());
        assert!(pool.take_free().is_some());
        assert_eq!(pool.overruns(), 2);
    }

    #[test]
    fn the_low_water_mark_tracks_the_fewest_free_blocks() {
        let pool = BlockPool::heap(4, 4);
        assert_eq!(pool.low_water(), 4);
        let a = pool.take_free().unwrap();
        let b = pool.take_free().unwrap();
        assert_eq!(pool.low_water(), 2);
        pool.recycle(a);
        pool.recycle(b);
        assert_eq!((pool.free_len(), pool.low_water()), (4, 2));
        let _c = pool.take_free().unwrap();
        assert_eq!(pool.low_water(), 2);
    }

    #[test]
    fn reopening_starts_a_new_session_with_the_same_blocks() {
        let pool = BlockPool::heap(3, 4);
        let mut block = pool.take_free().unwrap();
        block.fill(&[1, 2]);
        pool.push_full(block);
        let held: Vec<_> = (0..2).map(|_| pool.take_free().unwrap()).collect();
        assert!(pool.take_free().is_none());
        for block in held {
            pool.recycle(block);
        }
        pool.close();
        assert_eq!((pool.overruns(), pool.low_water()), (1, 0));

        assert!(pool.reopen());
        assert!(!pool.is_closed());
        assert_eq!((pool.free_len(), pool.full_len()), (3, 0));
        assert_eq!((pool.overruns(), pool.low_water()), (0, 3));
        assert!(pool.take_free().unwrap().is_empty());
    }

    #[test]
    fn reopening_says_so_when_a_block_is_still_out() {
        let pool = BlockPool::heap(2, 4);
        let _held = pool.take_free().unwrap();
        assert!(!pool.reopen());
    }

    #[test]
    fn full_blocks_come_out_in_the_order_they_went_in() {
        let pool = BlockPool::heap(3, 4);
        for n in 0..3i16 {
            let mut block = pool.take_free().unwrap();
            block.fill(&[n, n]);
            pool.push_full(block);
        }
        for n in 0..3i16 {
            let block = pool.try_take_full().unwrap();
            assert_eq!(samples_of(&block), [n, n]);
            pool.recycle(block);
        }
        assert!(pool.try_take_full().is_none());
        assert_eq!(pool.free_len(), 3);
    }

    #[test]
    fn recycled_blocks_come_back_empty() {
        let pool = BlockPool::heap(1, 4);
        let mut block = pool.take_free().unwrap();
        block.fill(&[1, 2]);
        pool.recycle(block);
        assert!(pool.take_free().unwrap().is_empty());
    }

    #[test]
    fn wait_free_takes_a_free_block_counts_no_overrun_and_times_out_when_none_is_free() {
        let pool = BlockPool::heap(2, 4);
        let a = match pool.wait_free(Duration::from_millis(5)) {
            Wait::Block(block) => block,
            _ => panic!("a free block was expected"),
        };
        let _b = pool.take_free().unwrap();
        assert_eq!(pool.low_water(), 0);
        assert!(matches!(
            pool.wait_free(Duration::from_millis(5)),
            Wait::Timeout
        ));
        assert_eq!(pool.overruns(), 0);
        pool.recycle(a);
        assert!(matches!(
            pool.wait_free(Duration::from_millis(5)),
            Wait::Block(_)
        ));
    }

    #[test]
    fn wait_free_wakes_up_when_a_block_comes_back_and_when_the_pool_is_closed() {
        let pool = BlockPool::heap(1, 4);
        let held = pool.take_free().unwrap();
        let giver = pool.clone();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            giver.recycle(held);
        });
        assert!(matches!(
            pool.wait_free(Duration::from_secs(5)),
            Wait::Block(_)
        ));
        handle.join().unwrap();

        let _held = pool.take_free();
        let closer = pool.clone();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            closer.close();
        });
        assert!(matches!(
            pool.wait_free(Duration::from_secs(5)),
            Wait::Closed
        ));
        handle.join().unwrap();
    }

    #[test]
    fn wait_free_reports_a_closed_pool_even_when_blocks_are_free() {
        let pool = BlockPool::heap(2, 4);
        pool.close();
        assert!(matches!(
            pool.wait_free(Duration::from_millis(5)),
            Wait::Closed
        ));
        assert!(pool.reopen());
        assert!(matches!(
            pool.wait_free(Duration::from_millis(5)),
            Wait::Block(_)
        ));
    }

    #[test]
    fn wait_full_times_out_wakes_up_and_sees_the_close() {
        let pool = BlockPool::heap(2, 4);
        assert!(matches!(
            pool.wait_full(Duration::from_millis(5)),
            Wait::Timeout
        ));
        let mut block = pool.take_free().unwrap();
        block.fill(&[9]);
        pool.push_full(block);
        assert!(matches!(
            pool.wait_full(Duration::from_millis(5)),
            Wait::Block(_)
        ));
        pool.close();
        assert!(pool.is_closed() && pool.is_drained());
        assert!(matches!(
            pool.wait_full(Duration::from_secs(5)),
            Wait::Closed
        ));
    }

    #[test]
    fn a_closed_pool_still_hands_out_what_is_full() {
        let pool = BlockPool::heap(2, 4);
        let mut block = pool.take_free().unwrap();
        block.fill(&[5]);
        pool.push_full(block);
        pool.close();
        assert!(!pool.is_drained());
        assert!(matches!(pool.wait_full(Duration::ZERO), Wait::Block(_)));
        assert!(pool.is_drained());
    }

    /// One step of a random interleaving of the two sides.
    #[derive(Debug, Clone)]
    enum Op {
        /// The producer delivers a chunk of this many samples.
        Produce(usize),
        /// The consumer takes one full block, if there is one, and recycles it.
        Consume,
    }

    fn ops() -> impl Strategy<Value = Vec<Op>> {
        proptest::collection::vec(
            prop_oneof![
                3 => (1usize..40).prop_map(Op::Produce),
                2 => Just(Op::Consume),
            ],
            1..300,
        )
    }

    proptest! {
        /// No sample lost or repeated: whatever the producer got accepted arrives, in order,
        /// exactly once, and an overrun happens exactly when no block was free.
        #[test]
        fn no_sample_is_lost_or_duplicated(blocks in 1usize..6, block_samples in 1usize..16, ops in ops()) {
            let pool = BlockPool::heap(blocks, block_samples * 2);
            let mut current: Option<Block<Box<[u8]>>> = None;
            let mut next = 0usize;
            let mut accepted = 0usize;
            let mut seen: Vec<i16> = Vec::new();
            let mut stopped = false;
            for op in ops {
                match op {
                    Op::Produce(n) if !stopped => {
                        let chunk = counter_bytes(next, n);
                        let mut rest = &chunk[..];
                        while !rest.is_empty() {
                            if current.is_none() {
                                let free_before = pool.free_len();
                                let overruns_before = pool.overruns();
                                current = pool.take_free();
                                prop_assert_eq!(current.is_none(), free_before == 0);
                                prop_assert_eq!(pool.overruns() > overruns_before, free_before == 0);
                                if current.is_none() {
                                    stopped = true;
                                    break;
                                }
                            }
                            let block = current.as_mut().unwrap();
                            let took = block.fill(rest);
                            rest = &rest[took..];
                            accepted += took;
                            next += took;
                            if block.is_full() {
                                pool.push_full(current.take().unwrap());
                            }
                        }
                    }
                    Op::Produce(_) => {}
                    Op::Consume => {
                        if let Some(block) = pool.try_take_full() {
                            seen.extend(samples_of(&block));
                            pool.recycle(block);
                        }
                    }
                }
            }
            if let Some(block) = current.take() {
                if !block.is_empty() {
                    pool.push_full(block);
                } else {
                    pool.recycle(block);
                }
            }
            pool.close();
            while let Some(block) = pool.try_take_full() {
                seen.extend(samples_of(&block));
                pool.recycle(block);
            }
            prop_assert_eq!(seen.len(), accepted);
            prop_assert_eq!(seen, counter_bytes(0, accepted));
            prop_assert_eq!(pool.free_len(), blocks);
        }
    }

    #[test]
    fn two_threads_move_a_counter_across_without_loss() {
        let pool = BlockPool::heap(6, 2048);
        let consumer = {
            let pool = pool.clone();
            std::thread::spawn(move || {
                let mut seen = Vec::new();
                loop {
                    match pool.wait_full(Duration::from_secs(5)) {
                        Wait::Block(block) => {
                            seen.extend(samples_of(&block));
                            pool.recycle(block);
                        }
                        Wait::Closed => return seen,
                        Wait::Timeout => panic!("the producer stopped without closing"),
                    }
                }
            })
        };
        let mut next = 0usize;
        let mut current = pool.take_free();
        'produce: for _ in 0..4000 {
            let chunk = counter_bytes(next, 320);
            let mut rest = &chunk[..];
            while !rest.is_empty() {
                let Some(block) = current.as_mut() else {
                    break 'produce;
                };
                let took = block.fill(rest);
                rest = &rest[took..];
                next += took;
                if block.is_full() {
                    if let Some(full) = current.take() {
                        pool.push_full(full);
                    }
                    current = pool.take_free();
                }
            }
        }
        if let Some(block) = current.take() {
            pool.push_full(block);
        }
        pool.close();
        let seen = consumer.join().unwrap();
        assert_eq!(seen, counter_bytes(0, next));
    }
}

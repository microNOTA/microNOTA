// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Transfer buffers on demand: a transfer allocates one `K_WEB_CHUNK`
//! buffer when it starts (the device's from internal RAM, because the SD host cannot read into
//! PSRAM) and frees it when it ends, however it ends. At most `limit` are alive at once; a failed
//! allocation or a full count gives no buffer (the page answers 503). Web mode with no transfer
//! running holds none, so the radio's request sessions have that memory.
//!
//! `ChunkPool` holds the count and the allocation.

use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex, PoisonError};

use crate::service::{Chunk, Chunks};

/// ChunkCounts the buffers alive and allocates new ones.
pub struct ChunkPool<B> {
    limit: usize,
    alloc: Box<dyn Fn() -> Option<B> + Send + Sync>,
    state: Mutex<ChunkCounts>,
}

/// What the pool has seen, for the log when web mode ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChunkCounts {
    /// Buffers in a transfer now.
    pub in_use: usize,
    /// The most at once.
    pub peak: usize,
    /// Allocations that failed for lack of memory.
    pub failed: u32,
}

impl<B: DerefMut<Target = [u8]> + Send + 'static> ChunkPool<B> {
    pub fn new(
        limit: usize,
        alloc: impl Fn() -> Option<B> + Send + Sync + 'static,
    ) -> Arc<ChunkPool<B>> {
        Arc::new(ChunkPool {
            limit,
            alloc: Box::new(alloc),
            state: Mutex::new(ChunkCounts::default()),
        })
    }

    /// A new buffer, or `None` while `limit` are in a transfer or the allocation fails.
    pub fn take(self: &Arc<Self>) -> Option<Pooled<B>> {
        {
            let mut counts = self.lock();
            if counts.in_use >= self.limit {
                return None;
            }
            counts.in_use += 1;
            counts.peak = counts.peak.max(counts.in_use);
        }
        let Some(buffer) = (self.alloc)() else {
            let mut counts = self.lock();
            counts.in_use -= 1;
            counts.failed += 1;
            return None;
        };
        Some(Pooled {
            buffer: Some(buffer),
            pool: Arc::clone(self),
        })
    }

    pub fn counts(&self) -> ChunkCounts {
        *self.lock()
    }

    /// The hook for [`crate::Service::with_chunks`].
    pub fn chunks(self: &Arc<Self>) -> Chunks {
        let pool = Arc::clone(self);
        Arc::new(move || pool.take().map(|buffer| Box::new(buffer) as Box<dyn Chunk>))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ChunkCounts> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A buffer in a transfer; dropping it frees the memory.
pub struct Pooled<B: DerefMut<Target = [u8]> + Send + 'static> {
    buffer: Option<B>,
    pool: Arc<ChunkPool<B>>,
}

impl<B: DerefMut<Target = [u8]> + Send + 'static> Deref for Pooled<B> {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.buffer.as_deref().unwrap_or_default()
    }
}

impl<B: DerefMut<Target = [u8]> + Send + 'static> DerefMut for Pooled<B> {
    fn deref_mut(&mut self) -> &mut [u8] {
        self.buffer.as_deref_mut().unwrap_or_default()
    }
}

impl<B: DerefMut<Target = [u8]> + Send + 'static> Drop for Pooled<B> {
    fn drop(&mut self) {
        drop(self.buffer.take());
        let mut counts = self.pool.lock();
        counts.in_use = counts.in_use.saturating_sub(1);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::*;

    /// A pool of 16-byte buffers that counts the live ones and can be told to fail.
    struct Heap {
        live: Arc<AtomicUsize>,
        fail: Arc<AtomicBool>,
    }

    struct Buf(Vec<u8>, Arc<AtomicUsize>);

    impl Deref for Buf {
        type Target = [u8];
        fn deref(&self) -> &[u8] {
            &self.0
        }
    }

    impl DerefMut for Buf {
        fn deref_mut(&mut self) -> &mut [u8] {
            &mut self.0
        }
    }

    impl Drop for Buf {
        fn drop(&mut self) {
            self.1.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn pool(limit: usize) -> (Arc<ChunkPool<Buf>>, Heap) {
        let heap = Heap {
            live: Arc::new(AtomicUsize::new(0)),
            fail: Arc::new(AtomicBool::new(false)),
        };
        let (live, fail) = (Arc::clone(&heap.live), Arc::clone(&heap.fail));
        let pool = ChunkPool::new(limit, move || {
            if fail.load(Ordering::SeqCst) {
                return None;
            }
            live.fetch_add(1, Ordering::SeqCst);
            Some(Buf(vec![0u8; 16], Arc::clone(&live)))
        });
        (pool, heap)
    }

    #[test]
    fn nothing_is_allocated_until_a_transfer_asks() {
        let (pool, heap) = pool(2);
        assert_eq!(heap.live.load(Ordering::SeqCst), 0);
        assert_eq!(pool.counts(), ChunkCounts::default());
    }

    #[test]
    fn a_buffer_is_freed_when_its_transfer_ends() {
        let (pool, heap) = pool(2);
        let loan = pool.take().expect("a buffer");
        assert_eq!(heap.live.load(Ordering::SeqCst), 1);
        assert_eq!(pool.counts().in_use, 1);
        drop(loan);
        assert_eq!(heap.live.load(Ordering::SeqCst), 0);
        assert_eq!(
            pool.counts(),
            ChunkCounts {
                in_use: 0,
                peak: 1,
                failed: 0
            }
        );
    }

    #[test]
    fn no_more_than_the_limit_are_alive_at_once() {
        let (pool, heap) = pool(2);
        let a = pool.take();
        let b = pool.take();
        assert!(a.is_some() && b.is_some());
        assert!(pool.take().is_none());
        assert_eq!(heap.live.load(Ordering::SeqCst), 2);
        assert_eq!(pool.counts().failed, 0, "the limit is not a failure");
        drop(a);
        assert!(pool.take().is_some());
    }

    #[test]
    fn a_failed_allocation_gives_none_and_is_counted() {
        let (pool, heap) = pool(2);
        heap.fail.store(true, Ordering::SeqCst);
        assert!(pool.take().is_none());
        assert_eq!(
            pool.counts(),
            ChunkCounts {
                in_use: 0,
                peak: 1,
                failed: 1
            }
        );
        heap.fail.store(false, Ordering::SeqCst);
        let a = pool.take();
        let b = pool.take();
        assert!(a.is_some() && b.is_some(), "a failure does not hold a slot");
    }

    #[test]
    fn a_loan_is_a_slice_of_the_buffer() {
        let (pool, _heap) = pool(1);
        let mut loan = pool.take().expect("one buffer");
        assert_eq!(loan.len(), 16);
        loan[3] = 9;
        assert_eq!(loan[3], 9);
    }

    #[test]
    fn the_hook_returns_a_chunk_per_call_until_the_limit() {
        let (pool, heap) = pool(3);
        let hook = pool.chunks();
        let held: Vec<_> = (0..3).map(|_| hook()).collect();
        assert!(held.iter().all(Option::is_some));
        assert!(hook().is_none());
        drop(held);
        assert_eq!(heap.live.load(Ordering::SeqCst), 0);
        assert_eq!(hook().map(|c| c.len()), Some(16));
    }

    #[test]
    fn a_buffer_is_freed_from_another_thread() {
        let (pool, heap) = pool(1);
        let loan = pool.take().expect("one buffer");
        std::thread::spawn(move || drop(loan))
            .join()
            .expect("thread");
        assert_eq!(heap.live.load(Ordering::SeqCst), 0);
        assert_eq!(pool.counts().in_use, 0);
    }
}

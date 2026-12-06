// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The release image's download and the owner's side of A's update, as fakes: [`FakeFetch`] serves one image
//! over `Fetch` (a `Range` it honours or ignores, a body cut or short or too long, a slow link on the virtual clock, a refusal) and counts
//! what it was asked; [`FakeWatch`] is the `Watch` port (the phases it saw, the progress, and the recording gesture raised at a number of
//! bytes or by the test). Clones share their state, so a test keeps a handle while the other moves into the flow.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nota_core::update::flow::ports::{Fetch, FetchError, Phase, Reply, Watch};

use crate::clock::{ms, SimClock};

#[derive(Debug)]
struct Net {
    image: Vec<u8>,
    ignore_range: bool,
    /// The body breaks off with an error when it reaches this offset.
    cut_at: Option<usize>,
    /// The body ends cleanly at this offset (a server that closes early).
    ends_at: Option<usize>,
    /// Bytes after the image's end.
    extra: usize,
    refuse: Option<FetchError>,
    piece: usize,
    slow: Option<(SimClock, u64)>,
    pos: usize,
    opened: Vec<u64>,
    reads: u32,
    closed: u32,
    /// Where the image "comes from": a release's asset address may carry a token, which the flow must never see (rule 3).
    url: String,
}

/// One image behind `Fetch`.
#[derive(Debug, Clone)]
pub struct FakeFetch {
    inner: Arc<Mutex<Net>>,
}

impl FakeFetch {
    pub fn serving(image: &[u8]) -> FakeFetch {
        FakeFetch {
            inner: Arc::new(Mutex::new(Net {
                image: image.to_vec(),
                ignore_range: false,
                cut_at: None,
                ends_at: None,
                extra: 0,
                refuse: None,
                piece: 1 << 20,
                slow: None,
                pos: 0,
                opened: Vec::new(),
                reads: 0,
                closed: 0,
                url: String::new(),
            })),
        }
    }

    fn net(&self) -> MutexGuard<'_, Net> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The server answers a resumed request with the whole body.
    pub fn ignore_range(&self) {
        self.net().ignore_range = true;
    }

    /// The connection breaks when the body reaches `offset`.
    pub fn cut_at(&self, offset: usize) {
        self.net().cut_at = Some(offset);
    }

    /// The body ends cleanly at `offset`, short of the image.
    pub fn ends_at(&self, offset: usize) {
        self.net().ends_at = Some(offset);
    }

    /// `bytes` of junk follow the image.
    pub fn too_long(&self, bytes: usize) {
        self.net().extra = bytes;
    }

    /// The request is refused or unanswered.
    pub fn refuse(&self, error: FetchError) {
        self.net().refuse = Some(error);
    }

    /// The address the image is served from, known to this fake alone: a test searches the card and the NVS for it.
    pub fn from_url(&self, url: &str) {
        self.net().url = url.to_owned();
    }

    /// The server works again and every fault is gone.
    pub fn heal(&self) {
        let mut net = self.net();
        net.ignore_range = false;
        net.cut_at = None;
        net.ends_at = None;
        net.extra = 0;
        net.refuse = None;
    }

    /// A read gives at most `bytes`.
    pub fn piece(&self, bytes: usize) {
        self.net().piece = bytes;
    }

    /// Every read takes `per_read_ms` of virtual time.
    pub fn slow(&self, clock: &SimClock, per_read_ms: u64) {
        self.net().slow = Some((clock.clone(), per_read_ms));
    }

    /// The offsets of the requests so far (0 is a fresh one).
    pub fn requests(&self) -> Vec<u64> {
        self.net().opened.clone()
    }

    pub fn closed(&self) -> u32 {
        self.net().closed
    }

    pub fn reads(&self) -> u32 {
        self.net().reads
    }

    /// How far the body has been read in the current request (absolute offset).
    pub fn position(&self) -> usize {
        self.net().pos
    }
}

impl Fetch for FakeFetch {
    fn open(&mut self, from: u64) -> Result<Reply, FetchError> {
        let mut net = self.net();
        net.opened.push(from);
        if let Some(error) = net.refuse {
            return Err(error);
        }
        let from = usize::try_from(from).unwrap_or(usize::MAX);
        if from > 0 && net.ignore_range {
            net.pos = 0;
            return Ok(Reply::Whole);
        }
        net.pos = from.min(net.image.len() + net.extra);
        Ok(Reply::Resumed)
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, FetchError> {
        let mut net = self.net();
        net.reads += 1;
        if let Some((clock, per_read)) = &net.slow {
            clock.advance_by(ms(*per_read));
        }
        let end = net.ends_at.unwrap_or(net.image.len() + net.extra);
        if net.cut_at.is_some_and(|at| net.pos >= at) {
            return Err(FetchError::Cut);
        }
        let stop = net.cut_at.map_or(end, |at| at.min(end));
        let want = buf.len().min(net.piece).min(stop.saturating_sub(net.pos));
        for (i, byte) in buf.iter_mut().take(want).enumerate() {
            let at = net.pos + i;
            *byte = net.image.get(at).copied().unwrap_or(0xA5);
        }
        net.pos += want;
        Ok(want)
    }

    fn close(&mut self) {
        self.net().closed += 1;
    }
}

#[derive(Debug, Default)]
struct Seen {
    phases: Vec<Phase>,
    progress: Vec<(u64, u64)>,
    gesture: bool,
    gesture_at: Option<u64>,
    polls: u32,
}

/// The owner's side: what the flow told the screens and the recording gesture the flow asks about.
#[derive(Debug, Clone, Default)]
pub struct FakeWatch {
    inner: Arc<Mutex<Seen>>,
}

impl FakeWatch {
    pub fn new() -> FakeWatch {
        FakeWatch::default()
    }

    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The owner makes the recording gesture now.
    pub fn record_now(&self) {
        self.seen().gesture = true;
    }

    /// The gesture comes once `bytes` of the download are on the card.
    pub fn record_at(&self, bytes: u64) {
        self.seen().gesture_at = Some(bytes);
    }

    /// The gesture is over (the recording ended).
    pub fn recording_over(&self) {
        let mut seen = self.seen();
        seen.gesture = false;
        seen.gesture_at = None;
    }

    pub fn phases(&self) -> Vec<Phase> {
        self.seen().phases.clone()
    }

    /// The last phase told, `Idle` before any.
    pub fn phase(&self) -> Phase {
        self.seen().phases.last().copied().unwrap_or(Phase::Idle)
    }

    pub fn progress(&self) -> Vec<(u64, u64)> {
        self.seen().progress.clone()
    }

    /// How often the flow asked whether to give way.
    pub fn polls(&self) -> u32 {
        self.seen().polls
    }
}

impl Watch for FakeWatch {
    fn recording_first(&mut self) -> bool {
        let mut seen = self.seen();
        seen.polls += 1;
        seen.gesture
    }

    fn take_buttons(&mut self) -> bool {
        let mut seen = self.seen();
        seen.polls += 1;
        !seen.gesture
    }

    fn phase(&mut self, phase: Phase) {
        self.seen().phases.push(phase);
    }

    fn progress(&mut self, done: u64, total: u64) {
        let mut seen = self.seen();
        seen.progress.push((done, total));
        if seen.gesture_at.is_some_and(|at| done >= at) {
            seen.gesture = true;
        }
    }
}

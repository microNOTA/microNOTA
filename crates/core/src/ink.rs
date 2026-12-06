// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The drive budget of the fast draw modes: a
//! pixel whose target changed is driven for a few single-frame scans toward its new colour and
//! then left alone; an unchanged pixel is never driven. Each scan is two masks, black and white,
//! for the controller's two RAM planes. The idea is InkBoy's (github.com/kuslota/InkBoy, MIT);
//! this code is our own.
//!
//! Frames are in the controller's orientation, 1 = white, `ROW_BYTES` per row. The counters are
//! four bit planes of 32-bit words (a budget up to [`BUDGET_MAX`]), so one word updates 32 pixels
//! at once. [`Fast`] runs a whole screen change: scan after scan until nothing is owed, then one
//! closing scan with empty masks. It holds no port: the platform's scan is a closure, the sim's
//! panel passes one that applies the masks to a model.
//!
//! The fast draw modes' drive budget is `Drive` and `Fast::show`; `RefreshMode::Fast` and
//! `refresh::plan_drawn` go with it.

use crate::frame::FRAME_BYTES;

const WORDS: usize = FRAME_BYTES / 4;
/// Largest budget in scans.
pub const BUDGET_MAX: u8 = 15;

fn word(bytes: &[u8], i: usize) -> u32 {
    let at = i * 4;
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn put(bytes: &mut [u8], i: usize, value: u32) {
    bytes[i * 4..i * 4 + 4].copy_from_slice(&value.to_le_bytes());
}

/// The target frame and the scans each pixel still owes. The storage is on the heap (25 KB):
/// the type itself is a few words, so it never lands on a thread's stack.
pub struct Drive {
    target: Box<[u32]>,
    /// Four counter planes of `WORDS` words, plane `p` at `p * WORDS`.
    planes: Box<[u32]>,
    pending: u32,
}

impl Default for Drive {
    fn default() -> Self {
        Drive::new()
    }
}

impl Drive {
    pub fn new() -> Self {
        Self {
            target: vec![u32::MAX; WORDS].into_boxed_slice(),
            planes: vec![0; WORDS * 4].into_boxed_slice(),
            pending: 0,
        }
    }

    /// Takes `shown` as what the panel shows: no pixel owes a scan.
    pub fn seed(&mut self, shown: &[u8; FRAME_BYTES]) {
        for (i, t) in self.target.iter_mut().enumerate() {
            *t = word(shown, i);
        }
        self.planes.fill(0);
        self.pending = 0;
    }

    /// Pixels that still owe a scan after the last `prepare` or `complete`.
    pub fn pending(&self) -> u32 {
        self.pending
    }

    /// Sets the new target and the masks of the next scan. A changed pixel starts a new budget
    /// (`black_budget` scans towards black, `white_budget` towards white), an unchanged one keeps
    /// its count. Returns the number of pixels the scan drives. `black` and `white` are
    /// `FRAME_BYTES` long.
    pub fn prepare(
        &mut self,
        next: &[u8; FRAME_BYTES],
        black_budget: u8,
        white_budget: u8,
        black: &mut [u8],
        white: &mut [u8],
    ) -> u32 {
        debug_assert!(black.len() == FRAME_BYTES && white.len() == FRAME_BYTES);
        let (black_budget, white_budget) =
            (black_budget.min(BUDGET_MAX), white_budget.min(BUDGET_MAX));
        let mut driven = 0;
        for i in 0..WORDS {
            let to = word(next, i);
            let changed = to ^ self.target[i];
            let mut active = 0;
            for p in 0..4 {
                let plane = &mut self.planes[p * WORDS + i];
                if changed != 0 {
                    let budget = if (black_budget >> p) & 1 == 1 { !to } else { 0 }
                        | if (white_budget >> p) & 1 == 1 { to } else { 0 };
                    *plane = (*plane & !changed) | (budget & changed);
                }
                active |= *plane;
            }
            self.target[i] = to;
            put(black, i, active & !to);
            put(white, i, active & to);
            driven += active.count_ones();
        }
        self.pending = driven;
        driven
    }

    /// Counts one delivered scan against every pixel it drove. Returns the pixels still owing.
    pub fn complete(&mut self, black: &[u8], white: &[u8]) -> u32 {
        let mut pending = 0;
        for i in 0..WORDS {
            let mut borrow = word(black, i) | word(white, i);
            let mut active = 0;
            for p in 0..4 {
                let plane = &mut self.planes[p * WORDS + i];
                let old = *plane;
                *plane = old ^ borrow;
                borrow &= !old;
                active |= *plane;
            }
            pending += active.count_ones();
        }
        self.pending = pending;
        pending
    }
}

/// What one screen change cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Drove {
    /// Scans with at least one pixel driven.
    pub scans: u32,
    /// Pixel drives over all scans (a pixel driven in 5 scans counts 5).
    pub pixels: u64,
    /// Whether the closing scan (empty masks) followed.
    pub closed: bool,
}

/// A fast session's drive: the counters and the two masks, built once per session.
pub struct Fast {
    drive: Drive,
    /// Black mask then white mask, `FRAME_BYTES` each.
    masks: Box<[u8]>,
}

impl core::fmt::Debug for Fast {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Fast")
            .field("pending", &self.drive.pending)
            .finish()
    }
}

impl Default for Fast {
    fn default() -> Self {
        Fast::new()
    }
}

impl Fast {
    pub fn new() -> Self {
        Self {
            drive: Drive::new(),
            masks: vec![0; FRAME_BYTES * 2].into_boxed_slice(),
        }
    }

    /// Takes `shown` as what the panel shows (the start of a session, or after an error).
    pub fn seed(&mut self, shown: &[u8; FRAME_BYTES]) {
        self.drive.seed(shown);
    }

    /// Shows `target`: every changed pixel is driven `scans` times (1 to [`BUDGET_MAX`]), one
    /// `scan(black, white)` call per scan, then one closing scan with empty masks when anything
    /// was driven. A frame equal to the shown one makes no call. An error from `scan` ends the
    /// change at once: the caller seeds again before the next one.
    pub fn show<E>(
        &mut self,
        target: &[u8; FRAME_BYTES],
        scans: u8,
        mut scan: impl FnMut(&[u8], &[u8]) -> Result<(), E>,
    ) -> Result<Drove, E> {
        let scans = scans.clamp(1, BUDGET_MAX);
        let (black, white) = self.masks.split_at_mut(FRAME_BYTES);
        let mut drove = Drove::default();
        let mut driven = self.drive.prepare(target, scans, scans, black, white);
        while driven > 0 {
            scan(black, white)?;
            drove.scans += 1;
            drove.pixels += u64::from(driven);
            self.drive.complete(black, white);
            driven = self.drive.prepare(target, scans, scans, black, white);
        }
        if drove.scans > 0 {
            black.fill(0);
            white.fill(0);
            scan(black, white)?;
            drove.closed = true;
        }
        Ok(drove)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn white() -> [u8; FRAME_BYTES] {
        [0xFF; FRAME_BYTES]
    }

    fn masks() -> (Vec<u8>, Vec<u8>) {
        (vec![0; FRAME_BYTES], vec![0; FRAME_BYTES])
    }

    fn bit(bytes: &[u8], index: usize) -> bool {
        (bytes[index / 8] >> (index % 8)) & 1 == 1
    }

    fn clear(bytes: &mut [u8; FRAME_BYTES], index: usize) {
        bytes[index / 8] &= !(1 << (index % 8));
    }

    /// Scans until nothing is pending; returns how many scans each of the masks saw pixel `index`.
    fn run(drive: &mut Drive, next: &[u8; FRAME_BYTES], b: u8, w: u8, index: usize) -> (u32, u32) {
        let (mut black, mut white) = masks();
        let mut seen = (0, 0);
        let mut driven = drive.prepare(next, b, w, &mut black, &mut white);
        while driven > 0 {
            seen.0 += u32::from(bit(&black, index));
            seen.1 += u32::from(bit(&white, index));
            driven = drive.complete(&black, &white);
            drive.prepare(next, b, w, &mut black, &mut white);
        }
        seen
    }

    #[test]
    fn a_changed_pixel_is_driven_for_exactly_its_budget() {
        let mut drive = Drive::new();
        drive.seed(&white());
        let mut next = white();
        clear(&mut next, 77);
        assert_eq!(run(&mut drive, &next, 6, 4, 77), (6, 0));
        assert_eq!(run(&mut drive, &white(), 6, 4, 77), (0, 4));
    }

    #[test]
    fn unchanged_pixels_are_never_driven() {
        let mut drive = Drive::new();
        drive.seed(&white());
        let mut next = white();
        clear(&mut next, 5);
        let (mut black, mut white_mask) = masks();
        assert_eq!(drive.prepare(&next, 8, 8, &mut black, &mut white_mask), 1);
        assert_eq!(black.iter().map(|b| b.count_ones()).sum::<u32>(), 1);
        assert!(white_mask.iter().all(|&b| b == 0));
        assert_eq!(drive.complete(&black, &white_mask), 1);
    }

    #[test]
    fn a_new_target_restarts_the_budget() {
        let mut drive = Drive::new();
        drive.seed(&white());
        let mut to_black = white();
        clear(&mut to_black, 9);
        let (mut black, mut white_mask) = masks();
        drive.prepare(&to_black, 5, 5, &mut black, &mut white_mask);
        for _ in 0..3 {
            drive.complete(&black, &white_mask);
            drive.prepare(&to_black, 5, 5, &mut black, &mut white_mask);
        }
        assert_eq!(drive.pending(), 1);
        assert_eq!(run(&mut drive, &white(), 5, 5, 9), (0, 5));
    }

    #[test]
    fn the_masks_are_disjoint_and_a_budget_of_fifteen_works() {
        let mut drive = Drive::new();
        drive.seed(&white());
        let mut next = white();
        for (i, b) in next.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(37);
        }
        let (mut black, mut white_mask) = masks();
        let first = drive.prepare(&next, 15, 15, &mut black, &mut white_mask);
        assert!(first > 0);
        assert!(black.iter().zip(&white_mask).all(|(b, w)| b & w == 0));
        let mut scans = 1;
        while drive.complete(&black, &white_mask) > 0 {
            drive.prepare(&next, 15, 15, &mut black, &mut white_mask);
            scans += 1;
        }
        assert_eq!(scans, 15);
    }

    #[test]
    fn a_driven_frame_ends_with_no_pending_pixel_and_no_wrap() {
        let mut drive = Drive::new();
        drive.seed(&white());
        let mut next = white();
        next[100] = 0;
        run(&mut drive, &next, 3, 3, 800);
        let (mut black, mut white_mask) = masks();
        assert_eq!(drive.prepare(&next, 3, 3, &mut black, &mut white_mask), 0);
    }

    /// The panel as a person sees it and what the controller was asked to do to each pixel.
    struct Model {
        shown: [u8; FRAME_BYTES],
        drives: Vec<u32>,
        scans: u32,
        empty_scans: u32,
        overlaps: u32,
    }

    impl Model {
        fn new(shown: [u8; FRAME_BYTES]) -> Model {
            Model {
                shown,
                drives: vec![0; FRAME_BYTES * 8],
                scans: 0,
                empty_scans: 0,
                overlaps: 0,
            }
        }

        fn scan(&mut self, black: &[u8], white: &[u8]) -> Result<(), ()> {
            self.scans += 1;
            let mut any = false;
            for i in 0..FRAME_BYTES * 8 {
                let (b, w) = (bit(black, i), bit(white, i));
                any |= b || w;
                self.overlaps += u32::from(b && w);
                if b || w {
                    self.drives[i] += 1;
                }
                if b {
                    self.shown[i / 8] &= !(1 << (i % 8));
                } else if w {
                    self.shown[i / 8] |= 1 << (i % 8);
                }
            }
            self.empty_scans += u32::from(!any);
            Ok(())
        }
    }

    fn frame_from(seed: &[u8]) -> [u8; FRAME_BYTES] {
        let mut frame = [0u8; FRAME_BYTES];
        for (i, b) in frame.iter_mut().enumerate() {
            *b = seed[i % seed.len()] ^ (i as u8).wrapping_mul(131);
        }
        frame
    }

    /// The per-pixel model: a pixel whose colour changes is driven `scans` times, no other pixel
    /// is driven, the masks never overlap, the panel ends on the target, and the closing scan
    /// is the one empty scan.
    fn check_change(
        fast: &mut Fast,
        shown: [u8; FRAME_BYTES],
        target: &[u8; FRAME_BYTES],
        scans: u8,
    ) {
        let mut model = Model::new(shown);
        let drove = fast
            .show(target, scans, |b, w| model.scan(b, w))
            .expect("a model never fails");
        assert_eq!(model.shown, *target, "the picture is the target");
        assert_eq!(model.overlaps, 0, "black and white never meet");
        let mut changed = 0;
        for i in 0..FRAME_BYTES * 8 {
            let differs = bit(&shown, i) != bit(target, i);
            changed += u64::from(differs);
            let expected = if differs { u32::from(scans) } else { 0 };
            assert_eq!(model.drives[i], expected, "pixel {i}");
        }
        assert_eq!(drove.pixels, changed * u64::from(scans));
        if changed == 0 {
            assert_eq!((drove.scans, model.scans, drove.closed), (0, 0, false));
        } else {
            assert_eq!(drove.scans, u32::from(scans));
            assert_eq!(model.scans, u32::from(scans) + 1);
            assert_eq!(model.empty_scans, 1, "only the closing scan is empty");
            assert!(drove.closed);
        }
    }

    #[test]
    fn five_and_eight_scans_per_changed_pixel_and_a_closing_scan() {
        for scans in [5u8, 8] {
            let mut fast = Fast::new();
            let first = frame_from(&[0x5A, 0xC3, 0x0F]);
            fast.seed(&white());
            check_change(&mut fast, white(), &first, scans);
            let second = frame_from(&[0x21, 0xF0]);
            check_change(&mut fast, first, &second, scans);
            check_change(&mut fast, second, &second, scans);
            check_change(&mut fast, second, &white(), scans);
        }
    }

    #[test]
    fn a_count_outside_one_to_fifteen_is_pulled_in() {
        let target = frame_from(&[0x13, 0x77]);
        let mut fast = Fast::new();
        fast.seed(&white());
        let mut model = Model::new(white());
        let drove = fast
            .show(&target, 0, |b, w| model.scan(b, w))
            .expect("model");
        assert_eq!((drove.scans, model.shown == target), (1, true), "0 is 1");
        let mut fast = Fast::new();
        fast.seed(&white());
        let drove = fast
            .show(&target, 99, |_, _| Ok::<(), ()>(()))
            .expect("scan");
        assert_eq!(drove.scans, u32::from(BUDGET_MAX), "99 is 15");
    }

    #[test]
    fn a_failed_scan_ends_the_change_and_a_new_seed_starts_clean() {
        let mut fast = Fast::new();
        fast.seed(&white());
        let target = frame_from(&[0x13, 0x77]);
        let mut calls = 0;
        let failed = fast.show(&target, 5, |_, _| {
            calls += 1;
            if calls == 3 {
                Err("bus")
            } else {
                Ok(())
            }
        });
        assert_eq!(failed, Err("bus"));
        assert_eq!(calls, 3);
        fast.seed(&white());
        check_change(&mut fast, white(), &target, 5);
    }

    #[test]
    fn a_retarget_during_the_scans_drives_toward_the_last_target_only() {
        let mut drive = Drive::new();
        drive.seed(&white());
        let first = frame_from(&[0xAA, 0x55, 0x0F]);
        let second = frame_from(&[0x0F, 0xF0, 0x33]);
        let (mut black, mut white_mask) = masks();
        let mut panel = Model::new(white());
        drive.prepare(&first, 5, 5, &mut black, &mut white_mask);
        for _ in 0..2 {
            panel.scan(&black, &white_mask).expect("model");
            drive.complete(&black, &white_mask);
            drive.prepare(&first, 5, 5, &mut black, &mut white_mask);
        }
        // the next frame arrives with scans pending: every pixel is judged against it
        let mut driven = drive.prepare(&second, 5, 5, &mut black, &mut white_mask);
        while driven > 0 {
            panel.scan(&black, &white_mask).expect("model");
            drive.complete(&black, &white_mask);
            driven = drive.prepare(&second, 5, 5, &mut black, &mut white_mask);
        }
        assert_eq!(panel.shown, second, "every pixel ends on the last target");
        assert_eq!(drive.pending(), 0);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]

        #[test]
        fn any_run_of_frames_matches_the_per_pixel_model(
            seeds in proptest::collection::vec(
                proptest::collection::vec(any::<u8>(), 1..8), 1..5),
            scans in prop_oneof![Just(5u8), Just(8u8), 1u8..=15],
        ) {
            let mut fast = Fast::new();
            let mut shown = white();
            fast.seed(&shown);
            for seed in &seeds {
                let target = frame_from(seed);
                check_change(&mut fast, shown, &target, scans);
                shown = target;
            }
        }
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The most summary bullets, tasks, events and changes one memo gets, by the length of its
//! transcript.
//!
//! `Limits::of(transcript_bytes)` is the one function the request and the device's check share: a
//! transcript of up to `K_LIMIT_BASE_BYTES` keeps `P_SUMMARY_MAX` and `P_ITEMS_MAX`; each further
//! started `K_BULLET_STEP_BYTES` adds a bullet up to `P_SUMMARY_LONG`, each further started
//! `K_ITEM_STEP_BYTES` an item up to `P_ITEMS_LONG`. [`Limits::line`] is the `Limits:` line of the
//! user message, which the schema's descriptions point to.

use crate::params::{
    K_BULLET_STEP_BYTES, K_ITEM_STEP_BYTES, K_LIMIT_BASE_BYTES, P_ITEMS_LONG, P_ITEMS_MAX,
    P_SUMMARY_LONG, P_SUMMARY_MAX,
};

/// What one memo may get: bullets in the summary, and tasks, events and changes each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub summary: usize,
    pub items: usize,
}

impl Limits {
    /// A short memo's limits.
    pub const SHORT: Limits = Limits {
        summary: P_SUMMARY_MAX,
        items: P_ITEMS_MAX,
    };

    /// The limits of a transcript of `bytes` bytes.
    pub fn of(bytes: usize) -> Limits {
        let beyond = bytes.saturating_sub(K_LIMIT_BASE_BYTES);
        Limits {
            summary: (P_SUMMARY_MAX + beyond.div_ceil(K_BULLET_STEP_BYTES)).min(P_SUMMARY_LONG),
            items: (P_ITEMS_MAX + beyond.div_ceil(K_ITEM_STEP_BYTES)).min(P_ITEMS_LONG),
        }
    }

    /// `Limits: summary 8, tasks 25, events 25, changes 25`: the line of round 1's user message.
    pub fn line(self) -> String {
        format!(
            "Limits: summary {}, tasks {}, events {}, changes {}",
            self.summary, self.items, self.items, self.items
        )
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Usage counted and syncs stamped inside the application.
//!
//! Every answer of the `tx` and `org` threads carries what its request cost ([`Usage`]); this is
//! where it becomes a `StoreCmd::Stats(Add)`, with the local month of the answer worked out from the
//! zone in force (`Months::add_to`'s month). The clock sync and the first answer of
//! a session from the service become `StoreCmd::Stats(Stamp)` with the time they happened at. The `store` thread keeps `STATS.JSN`; nothing is persisted here.
//!
//! `App::usage_counted` makes `Effect::Usage(Counted{month, usage})` from every `TxEvent::Answer` and
//! `OrgEvent::Answer` `usage`; its parts are `usage::{Audio, MemoUsage, body_chars}`,
//! `journal::UsageRow` (`MemoRow.usage`), `.TXS` v2 (`Stored::{with_audio, audio}`),
//! `transcribe::answer::{reported_seconds, request_usage, unanswered_usage}`, `organise::answer::{reported,
//! request_usage, unanswered_usage}`, `Organiser::counted`, `Commit.usage`, `BuildEnv.audio`,
//! `StoreEvent::MemoRead.audio` and `BASE.IMG` schema 2. Stamps:
//! `StoreCmd::Stats(StatsStore::{Add(Counted), Stamp(SyncKind, UnixSecs)})` replaced `Effect::Usage`;
//! `App::set_utc_at` is told the time a sync set before its result; `sync_stamped`, `tx_answered`.

use super::{App, Counted, Effect, StatsStore, StoreCmd};
use crate::format::is_plausible_time;
use crate::stats::SyncKind;
use crate::time::Millis;
use crate::usage::{Month, Usage};

impl App {
    /// Counts `usage` in the month of now. An unset clock counts in `Month::FIRST`, so nothing is
    /// lost. Zero usage is not a command.
    pub(super) fn usage_counted(&self, now: Millis, usage: Usage, fx: &mut Vec<Effect>) {
        if usage.is_zero() {
            return;
        }
        let month = self
            .tx_clock(now)
            .utc
            .map_or(Month::FIRST, |at| Month::of(at, &self.tz));
        fx.push(Effect::Store(StoreCmd::Stats(StatsStore::Add(Counted {
            month,
            usage,
        }))));
    }

    /// Stamps a sync with the time of now (the executor gave the application the time of a clock
    /// sync before it reached it, `set_utc`). Nothing is stamped while the time is not a date at
    /// all: a stamp of 1970 would read as a sync that happened.
    pub(super) fn sync_stamped(&self, now: Millis, kind: SyncKind, fx: &mut Vec<Effect>) {
        if let Some(at) = self.tx_clock(now).utc.filter(|&at| is_plausible_time(at)) {
            fx.push(Effect::Store(StoreCmd::Stats(StatsStore::Stamp(kind, at))));
        }
    }

    /// The first answer of the running session from the transcription service is the session's
    /// stamp.
    pub(super) fn tx_answered(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if !std::mem::replace(&mut self.tx_answered, true) {
            self.sync_stamped(now, SyncKind::Tx, fx);
        }
    }
}

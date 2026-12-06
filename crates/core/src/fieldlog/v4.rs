// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Field log v4 (feature `fieldlog` only, `fl=4`): the timeline
//! of screens and gestures (`Timeline`, `k=tl` lines of 32 entries and one `end` line, written in
//! place after the event lines), the reminder line `k=rem`, the hotspot line `k=hot` (`HotspotWhy`,
//! `Join`: networks by index, never by name), the power-management line `k=pm` (`Pm`, from
//! `Probes.pm`), the marker line `k=mark`, the
//! `app` thread's stack-low line `k=stk` and the hardware line `k=hw` (`Hw`: codec start, panel
//! refresh per mode, TLS client heap). Numbers and enumerated names only.

use core::fmt::Write;

use super::names::Tag;
use super::probe::Probes;
use super::FieldLog;
use crate::gesture::{Gesture, GestureKind, Target};
use crate::params::{K_STK_LOW_BELOW, K_STK_LOW_LINES, P_FLD_TIMELINE};
use crate::ports::WakeReason;
use crate::time::Millis;

/// Entries of one `k=tl` line.
pub const TIMELINE_PER_LINE: usize = 32;
/// The most screen names a timeline interns; more are `other`.
const NAMES_MAX: usize = 64;
/// Gesture codes come first (target × kind), the screens after them.
const GESTURE_CODES: u8 = 6;

/// Why web mode fell back to the hotspot: the words of the field log. The same words
/// name why one network's join failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotspotWhy {
    /// No home network is saved.
    NoSaved,
    /// None of the saved networks was found.
    NoneFound,
    WrongPassword,
    /// The network refused the join.
    Refused,
    /// The join timed out.
    Timeout,
    /// Joined, but no address came.
    NoAddress,
}

impl HotspotWhy {
    pub const fn word(self) -> &'static str {
        match self {
            HotspotWhy::NoSaved => "no_saved",
            HotspotWhy::NoneFound => "none_found",
            HotspotWhy::WrongPassword => "wrong_password",
            HotspotWhy::Refused => "refused",
            HotspotWhy::Timeout => "timeout",
            HotspotWhy::NoAddress => "no_address",
        }
    }
}

/// One network the join tried: its index among the saved ones (never its name), how long the
/// join took and how it failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Join {
    pub index: u8,
    pub ms: u32,
    pub fail: HotspotWhy,
}

/// The power-management locks held, by type (`esp_pm_dump_locks`); the counts of `ESP_PM_*`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PmLocks {
    pub cpu: u32,
    pub apb: u32,
    pub no_light_sleep: u32,
}

impl PmLocks {
    /// The locks held in the text of ESP-IDF's `esp_pm_dump_locks` (the platform hands it over):
    /// the locks whose `Active` count is above zero, by type. `None` when the text is not that
    /// dump or a lock line cannot be read, which the line prints as `cpu=?`.
    pub fn parse(dump: &str) -> Option<PmLocks> {
        let mut lines = dump.lines().map(str::trim).filter(|l| !l.is_empty());
        if lines.next()? != "Lock stats:" {
            return None;
        }
        if !lines.next()?.starts_with("Name ") {
            return None;
        }
        let mut locks = PmLocks::default();
        for line in lines {
            let words: Vec<&str> = line.split_whitespace().collect();
            let at = words
                .iter()
                .position(|w| matches!(*w, "CPU_FREQ_MAX" | "APB_FREQ_MAX" | "NO_LIGHT_SLEEP"))?;
            let (_arg, active) = (words.get(at + 1)?.parse::<i64>().ok()?, words.get(at + 2)?);
            if active.parse::<u64>().ok()? == 0 {
                continue;
            }
            let held = match words[at] {
                "CPU_FREQ_MAX" => &mut locks.cpu,
                "APB_FREQ_MAX" => &mut locks.apb,
                _ => &mut locks.no_light_sleep,
            };
            *held += 1;
        }
        Some(locks)
    }
}

/// The CPU clock and the power-management configuration at a session's first frame.
/// `locks` is `None` when the dump could not be read (`cpu=?`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pm {
    pub up_ms: u32,
    pub mhz: u32,
    pub max_mhz: u32,
    pub min_mhz: u32,
    pub light_sleep: bool,
    pub locks: Option<PmLocks>,
}

/// The most of a measure and how many times it was taken in a session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Peak {
    pub n: u32,
    pub max: u32,
}

impl Peak {
    pub fn note(&mut self, value: u32) {
        self.n = self.n.saturating_add(1);
        self.max = self.max.max(value);
    }
}

/// What the platform measured of the hardware in a session: the codec's
/// open, the whole present of a panel refresh per mode, and the internal heap one new TLS client
/// took up to its first request, which measured as follows. Times in ms, the heap in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hw {
    pub codec: Peak,
    pub full: Peak,
    pub partial: Peak,
    pub fast: Peak,
    pub tls: Peak,
}

impl Hw {
    /// The fields of the `k=hw` line: a measure that was never taken is left out, so a missing key
    /// is no data and never a zero.
    pub fn fields(&self) -> String {
        let measures = [
            ("codec", "ms", self.codec),
            ("rf_full", "ms", self.full),
            ("rf_part", "ms", self.partial),
            ("rf_fast", "ms", self.fast),
            ("tls", "b", self.tls),
        ];
        measures
            .iter()
            .filter(|(_, _, p)| p.n > 0)
            .map(|(name, unit, p)| format!("{name}_n={},{name}_{unit}={}", p.n, p.max))
            .collect::<Vec<_>>()
            .join(",")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    up_ms: u32,
    code: u8,
}

/// The screens shown and the gestures classified in a session, in order, at most
/// `P_FLD_TIMELINE` of them; the rest is counted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Timeline {
    entries: Vec<Entry>,
    names: Vec<String>,
    dropped: u32,
}

impl Timeline {
    pub const fn new() -> Timeline {
        Timeline {
            entries: Vec::new(),
            names: Vec::new(),
            dropped: 0,
        }
    }

    fn push(&mut self, up_ms: u64, code: u8) {
        if self.entries.len() >= P_FLD_TIMELINE {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        if self.entries.capacity() == 0 {
            self.entries.reserve_exact(P_FLD_TIMELINE);
        }
        let up_ms = u32::try_from(up_ms).unwrap_or(u32::MAX);
        self.entries.push(Entry { up_ms, code });
    }

    /// A screen came on show.
    pub fn screen(&mut self, up_ms: u64, name: &str) {
        let known = self.names.iter().any(|n| n == name) || self.names.len() < NAMES_MAX;
        let word = if known { name } else { "other" };
        let at = self
            .names
            .iter()
            .position(|n| n == word)
            .unwrap_or_else(|| {
                self.names.push(word.to_string());
                self.names.len() - 1
            });
        let at = u8::try_from(at).unwrap_or(u8::MAX - GESTURE_CODES);
        self.push(up_ms, GESTURE_CODES + at);
    }

    /// A gesture the classifier reported.
    pub fn gesture(&mut self, up_ms: u64, target: Target, kind: GestureKind) {
        let t = match target {
            Target::A => 0,
            Target::B => 1,
            Target::Chord => 2,
        };
        self.push(up_ms, t * 2 + u8::from(kind == GestureKind::Long));
    }

    /// Entries kept.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.dropped == 0
    }

    /// Entries that did not fit.
    pub const fn dropped(&self) -> u32 {
        self.dropped
    }

    fn code_word(&self, out: &mut impl Write, code: u8) -> core::fmt::Result {
        if code < GESTURE_CODES {
            let button = ["A", "B", "C"][usize::from(code / 2)];
            let kind = if code % 2 == 1 { "L" } else { "S" };
            write!(out, "g.{button}{kind}")
        } else {
            let name = self
                .names
                .get(usize::from(code - GESTURE_CODES))
                .map_or("other", String::as_str);
            write!(out, "v.{name}")
        }
    }

    /// The `E,` lines: `k=tl,i=<index of the first entry>,s=<dt>:<code>;…` with `up` the log
    /// time of the line's first entry and `dt` the milliseconds since the entry before it in the
    /// line (0 for the first), then `k=tl,end=1,n=<kept>,drop=<dropped>`; nothing when empty.
    pub fn write_to(&self, boot: u32, out: &mut impl Write) -> core::fmt::Result {
        if self.is_empty() {
            return Ok(());
        }
        for (line, chunk) in self.entries.chunks(TIMELINE_PER_LINE).enumerate() {
            let first = chunk[0].up_ms;
            write!(
                out,
                "E,boot={boot},up={first},k=tl,i={},s=",
                line * TIMELINE_PER_LINE
            )?;
            let mut before = first;
            for (i, entry) in chunk.iter().enumerate() {
                if i > 0 {
                    out.write_char(';')?;
                }
                write!(out, "{}:", entry.up_ms.saturating_sub(before))?;
                self.code_word(out, entry.code)?;
                before = entry.up_ms;
            }
            out.write_char('\n')?;
        }
        let last = self.entries.last().map_or(0, |e| e.up_ms);
        writeln!(
            out,
            "E,boot={boot},up={last},k=tl,end=1,n={},drop={}",
            self.entries.len(),
            self.dropped
        )
    }

    /// The bytes [`write_to`](Self::write_to) writes, counted without allocating.
    pub fn text_len(&self, boot: u32) -> usize {
        struct Count(usize);
        impl Write for Count {
            fn write_str(&mut self, s: &str) -> core::fmt::Result {
                self.0 += s.len();
                Ok(())
            }
        }
        let mut count = Count(0);
        let _ = self.write_to(boot, &mut count);
        count.0
    }

    /// The lines as one string (tests).
    pub fn text(&self, boot: u32) -> String {
        let mut text = String::with_capacity(self.text_len(boot));
        let _ = self.write_to(boot, &mut text);
        text
    }
}

/// A reminder alert that no answer closed yet: the answer's record may come in the
/// step after the view left, so it waits for its record, the next alert or the end of the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Alert {
    plan: Option<i64>,
    shown_up: u64,
    off_ms: Option<i64>,
    alarm: bool,
}

/// What the collector keeps for the v4 lines.
#[derive(Debug, Clone, Default)]
pub(super) struct State {
    pub timeline: Timeline,
    pub poll_lines: usize,
    pub stack_lines: usize,
    pub stack_lowest: Option<u32>,
    /// The number of the last marker written.
    pub marks: u8,
    pub alert: Option<Alert>,
    pub last_tag: &'static str,
}

impl FieldLog {
    /// The log clock at the executor's `now`.
    pub fn up_of(&self, now: Millis) -> u64 {
        self.up(now)
    }

    /// The kind of the event the executor is about to handle (for the stack-low line).
    pub(super) fn v4_event(&mut self, event: &super::Event) {
        self.v4.last_tag = super::event_tag(event).map_or("other", Tag::name);
    }

    /// The gestures the application classified in its last step (`App::last_gestures`).
    pub fn gestures(&mut self, now: Millis, gestures: &[Gesture]) {
        let up = self.up(now);
        for g in gestures {
            self.v4.timeline.gesture(up, g.target, g.kind);
        }
    }

    pub(super) fn v4_screen(&mut self, now: Millis, name: &str) {
        let up = self.up(now);
        self.v4.timeline.screen(up, name);
    }

    /// A marker's toast came on show: its number is the marker's. The application
    /// never goes past `P_FLD_MARKS`, so a repeated number writes nothing.
    pub(super) fn v4_mark(&mut self, now: Millis, n: u8) {
        if n > self.v4.marks {
            self.v4.marks = n;
            let up = self.up(now);
            self.line(up, "mark", &format!("n={n}"));
        }
    }

    /// A reminder alert came on show.
    pub(super) fn v4_alert_shown(&mut self, now: Millis) {
        let alarm = self.wake == WakeReason::Alarm && self.alerts == 1;
        let plan = self.start.alarm_plan.filter(|_| alarm).map(|p| p.get());
        let off_ms = match (self.start.utc, plan) {
            (Some(utc), Some(plan)) => {
                Some((utc.get() - plan) * 1000 + i64::try_from(now.get()).unwrap_or(i64::MAX))
            }
            _ => None,
        };
        self.v4.alert = Some(Alert {
            plan,
            shown_up: self.up(now),
            off_ms,
            alarm,
        });
    }

    /// The alert ended: with the user's answer, or (`None`) without one.
    pub(super) fn v4_alert_ended(&mut self, up: u64, outcome: Option<&str>) {
        let Some(alert) = self.v4.alert.take() else {
            return;
        };
        let na = |v: Option<i64>| v.map_or("na".to_string(), |v| v.to_string());
        let fields = format!(
            "plan={},shown_up={},off_ms={},woke={},outcome={}",
            na(alert.plan),
            alert.shown_up,
            na(alert.off_ms),
            if alert.alarm { "alarm" } else { "awake" },
            outcome.unwrap_or("none")
        );
        self.line(up, "rem", &fields);
    }

    /// The `app` thread's free stack after the event it handled: a line only for a
    /// new low under `K_STK_LOW_BELOW` free bytes, at most `K_STK_LOW_LINES` lines a session.
    pub fn app_stack_free(&mut self, now: Millis, free: u32) {
        let low = free < K_STK_LOW_BELOW && self.v4.stack_lowest.is_none_or(|l| free < l);
        if !low || self.v4.stack_lines >= K_STK_LOW_LINES {
            return;
        }
        self.v4.stack_lowest = Some(free);
        self.v4.stack_lines += 1;
        let up = self.up(now);
        let line = format!(
            "thr=app,free={free},ev={},v={}",
            self.v4.last_tag, self.screen
        );
        self.line(up, "stk", &line);
    }

    /// The lines of what the platform recorded for v4, and the alert nobody answered.
    pub(super) fn v4_close(&mut self, probes: &Probes, awake_ms: u64) {
        self.v4_alert_ended(awake_ms, None);
        if let Some(pm) = probes.pm {
            let locks = pm.locks.map_or_else(
                || "cpu=?,apb=?,nols=?".to_string(),
                |l| format!("cpu={},apb={},nols={}", l.cpu, l.apb, l.no_light_sleep),
            );
            let line = format!(
                "mhz={},max={},min={},ls={},{locks}",
                pm.mhz,
                pm.max_mhz,
                pm.min_mhz,
                u8::from(pm.light_sleep)
            );
            self.line(u64::from(pm.up_ms), "pm", &line);
        }
        self.v4_hw(&probes.hw, awake_ms);
    }

    /// The hardware line: nothing when nothing was measured.
    fn v4_hw(&mut self, hw: &Hw, awake_ms: u64) {
        let fields = hw.fields();
        if !fields.is_empty() {
            self.line(awake_ms, "hw", &fields);
        }
    }

    /// The hotspot line of a fallback: `why`, the number of saved networks and the
    /// join of each one tried, `j=<index>:<ms>:<word>;…` (`-` when none was tried).
    pub(super) fn v4_hotspot(&mut self, up: u64, why: HotspotWhy, nets: u8, joins: &[Join]) {
        let list = if joins.is_empty() {
            "-".to_string()
        } else {
            joins
                .iter()
                .map(|j| format!("{}:{}:{}", j.index, j.ms, j.fail.word()))
                .collect::<Vec<_>>()
                .join(";")
        };
        self.line(
            up,
            "hot",
            &format!("why={},nets={nets},j={list}", why.word()),
        );
    }
}

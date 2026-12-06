// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The end of a field-log session: the fields appended to the session line, the
//! lines of the threshold crossings and of the things the threads recorded, and the block the
//! `store` thread appends to `NOTA/LOG/FLD_nnnn.LOG`.

use core::fmt::Display;

use crate::params::{P_RENDER, P_RENDER_FIRST};
use crate::time::{Millis, UnixSecs};

use super::probe::{Probes, Record, Thread};
use super::steps::wake_line;
use super::{alarm_offset, awake_over_cap, FieldLog, HEAP_FLOOR, STACK_FLOOR, TEXT_MAX, VERSION};

/// The warnings and errors one session keeps as lines (the rest is counted).
const WARN_LINES: usize = 8;
/// The characters of a warning's message.
pub const WARN_CHARS: usize = 120;
/// The longest `S,` header and `k=wake` line, for the block's size.
const SESSION_HEADER_MAX: usize = 96;
const WAKE_LINE_MAX: usize = 320;

/// What the executor knows when the session ends.
pub struct Closing<'a> {
    pub now: Millis,
    pub utc: Option<UnixSecs>,
    pub awake_ms: u64,
    /// A capture, a playback or web mode took part in the session: a long awake time is no finding.
    pub busy: bool,
    pub probes: &'a Probes,
}

/// The ordered `key=value` pairs appended to the session line, `fl=2` last.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tail(pub Vec<(String, String)>);

impl Tail {
    fn put(&mut self, key: &str, value: impl Display) {
        self.0.push((key.to_string(), value.to_string()));
    }

    fn opt<T: Display>(&mut self, key: &str, value: Option<T>) {
        match value {
            Some(v) => self.put(key, v),
            None => self.put(key, "na"),
        }
    }

    /// The value of a key.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

impl core::fmt::Display for Tail {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for (i, (key, value)) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(",")?;
            }
            write!(f, "{key}={value}")?;
        }
        Ok(())
    }
}

/// A message cut to [`WARN_CHARS`] with the separators of the log replaced.
pub fn clean_message(msg: &str) -> String {
    msg.chars()
        .take(WARN_CHARS)
        .map(|c| if c.is_control() || c == ',' { ';' } else { c })
        .collect()
}

/// The content switch's `err` field of a wire line; empty without the switch.
fn err_tail(record: &Record) -> String {
    #[cfg(feature = "fieldlog-content")]
    if let Record::Tx { err: Some(err), .. } | Record::Org { err: Some(err), .. } = record {
        return super::content::err_field(err);
    }
    let _ = record;
    String::new()
}

impl FieldLog {
    /// Closes the session: pushes the lines of what the threads recorded, then builds the tail.
    pub fn finish(&mut self, closing: &Closing<'_>) -> (Tail, String) {
        #[cfg(feature = "fieldlog")]
        self.v4_close(closing.probes, closing.awake_ms);
        // The lines of the session so far go first; the buffer is empty again for these last ones.
        let early = self.events.take_text();
        self.threshold_lines(closing);
        self.record_lines(closing.probes);
        let tail = self.tail(closing);
        (tail, self.block(closing, &early))
    }

    fn up_at(&self, closing: &Closing<'_>) -> u64 {
        closing.awake_ms
    }

    fn threshold_lines(&mut self, closing: &Closing<'_>) {
        let probes = closing.probes;
        let up = self.up_at(closing);
        let limit_us = P_RENDER.get() * 1000;
        for (k, frame) in probes.frames.iter().enumerate() {
            // Home drawn first in the session is the first frame of a start.
            let first_limit_us = if k == 0 && frame.name == "Home" {
                P_RENDER_FIRST.get() * 1000
            } else {
                limit_us
            };
            for (v, limit) in [
                (frame.first_render_us, first_limit_us),
                (frame.later_max_us, limit_us),
            ] {
                if u64::from(v) > limit {
                    let line = format!("what=render,name={},v={v},limit={limit}", frame.name);
                    self.line(up, "thr", &line);
                }
            }
        }
        if let Some(low) = probes.memory.heap_min.filter(|v| *v < HEAP_FLOOR) {
            self.line(
                up,
                "thr",
                &format!("what=heap,name=internal,v={low},limit={HEAP_FLOOR}"),
            );
        }
        for (thread, free) in &probes.stacks {
            if *free < STACK_FLOOR {
                let line = format!(
                    "what=stack,name={},v={free},limit={STACK_FLOOR}",
                    thread.name()
                );
                self.line(up, "thr", &line);
            }
        }
        if awake_over_cap(closing.awake_ms, closing.busy) {
            let limit = crate::params::P_TX_AWAKE_MAX.get();
            self.line(
                up,
                "thr",
                &format!(
                    "what=awake,name=session,v={},limit={limit}",
                    closing.awake_ms
                ),
            );
        }
    }

    fn record_lines(&mut self, probes: &Probes) {
        for record in &probes.records {
            match record {
                Record::Radio {
                    reason,
                    join_ms,
                    rssi,
                    tries,
                    on_s,
                    fail,
                    up_ms,
                } => {
                    let line = format!(
                        "reason={reason},join_ms={},rssi={},tries={tries},on_s={on_s},fail={fail}",
                        or_na(*join_ms),
                        or_na(*rssi)
                    );
                    self.line(u64::from(*up_ms), "radio", &line);
                }
                Record::ClockSync { offset_ms, up_ms } => {
                    self.line(
                        u64::from(*up_ms),
                        "sync",
                        &format!("off_ms={}", or_na(*offset_ms)),
                    );
                }
                Record::Tx {
                    bytes,
                    ms,
                    class,
                    up_ms,
                    ..
                } => {
                    let tail = err_tail(record);
                    let line = format!("bytes={bytes},ms={ms},class={class}{tail}");
                    self.line(u64::from(*up_ms), "tx", &line);
                }
                Record::Upload {
                    bytes,
                    of,
                    ms,
                    gap_ms,
                    reads,
                    wait_ms,
                    ps,
                    rssi,
                    class,
                    up_ms,
                } => {
                    let line = format!(
                        "bytes={bytes},of={of},ms={ms},gap_ms={gap_ms},reads={reads},\
                         wait_ms={wait_ms},ps={ps},rssi={},class={class}",
                        or_na(rssi.map(i64::from))
                    );
                    self.line(u64::from(*up_ms), "upload", &line);
                }
                #[cfg(feature = "fieldlog")]
                Record::Hotspot {
                    why,
                    nets,
                    joins,
                    up_ms,
                } => self.v4_hotspot(u64::from(*up_ms), *why, *nets, joins),
                Record::UploadWait { at, ms, up_ms } => {
                    self.line(
                        u64::from(*up_ms),
                        "upload_wait",
                        &format!("at={at},ms={ms}"),
                    );
                }
                Record::Org {
                    round,
                    ms,
                    class,
                    tokens_in,
                    tokens_out,
                    up_ms,
                    ..
                } => {
                    let tail = err_tail(record);
                    let line = format!(
                        "round={round},ms={ms},class={class},ti={tokens_in},to={tokens_out}{tail}"
                    );
                    self.line(u64::from(*up_ms), "org", &line);
                }
            }
        }
        for warn in probes.warns.iter().take(WARN_LINES) {
            let line = format!(
                "lvl={},t={},m={}",
                if warn.error { "e" } else { "w" },
                warn.target,
                clean_message(&warn.msg)
            );
            self.line(u64::from(warn.up_ms), "warn", &line);
        }
    }

    fn tail(&self, closing: &Closing<'_>) -> Tail {
        let probes = closing.probes;
        let mut t = Tail::default();
        let (off, unexpected) = alarm_offset(&self.start, self.wake);
        t.put("rst", self.start.rst);
        t.put("end", self.sleep.map_or("none", |(_, r)| reason_word(r)));
        t.opt(
            "sw_ms",
            self.sleep
                .map(|(at, _)| closing.now.saturating_since(at).get()),
        );
        t.put("refused", self.refused);
        t.put("restarts", self.start.restarts);
        t.opt("alarm_plan", self.start.alarm_plan.map(UnixSecs::get));
        match self.alarm_next {
            Some(Some(at)) => t.put("alarm_next", at.get()),
            Some(None) => t.put("alarm_next", "none"),
            None => t.put("alarm_next", "na"),
        }
        t.opt("alarm_off_s", off);
        t.put("unexp", u8::from(unexpected));
        t.opt("vmin", self.vmin);
        t.opt("pct", self.pct);
        t.opt("heap0", self.start.heap_free);
        t.opt("heap1", probes.memory.heap_free);
        t.opt("heapmin", probes.memory.heap_min);
        t.opt("psram1", probes.memory.psram_free);
        for thread in ALL_THREADS {
            if let Some(free) = probes.stack(thread) {
                t.put(&format!("stk_{}", thread.name()), free);
            }
        }
        for f in &probes.frames {
            t.put(
                &format!("v_{}", f.name),
                format!(
                    "{}/{}/{}/{}/{}/{}/{}",
                    f.n,
                    f.render_max_us,
                    f.render_sum_us,
                    f.present_max_ms,
                    f.present_sum_ms,
                    f.full,
                    f.partial
                ),
            );
            t.put(&format!("vf_{}", f.name), f.first_render_us);
        }
        t.put("g_rel_a", self.gestures[0].text());
        t.put("g_rel_b", self.gestures[1].text());
        t.put("g_hold", self.gestures[2].text());
        t.put("rec_lat", self.rec_latency.text());
        t.opt("ag_ms", self.agenda_ms.or(probes.agenda.load_ms));
        t.opt("ag_snap_b", probes.agenda.snapshot_b);
        t.opt("ag_jrnl_b", probes.agenda.journal_b);
        match probes.slow {
            Some((name, ms)) => t.put("slow", format!("{name}:{ms}")),
            None => t.put("slow", "na"),
        }
        self.audio_and_card(&mut t, probes);
        self.use_counts(&mut t, probes);
        self.cost(&mut t, probes);
        t.put("fl", VERSION);
        t
    }

    fn audio_and_card(&self, t: &mut Tail, probes: &Probes) {
        let a = &probes.audio;
        t.put("cap_n", a.captures);
        t.put("cap_over", a.overruns);
        t.opt("pool_low", a.pool_low);
        t.put("wr_max_ms", a.write_max_ms);
        t.put("stall", a.stall.map(|n| n.to_string()).join("/"));
        t.put("under", a.underruns);
        let c = &probes.card;
        t.put("mount_n", c.mounts);
        t.put("mount_ms", c.mount_ms_max);
        t.put("mount_fail", c.mount_fail);
        t.put("card_out", self.card_out);
        t.put("card_in", self.card_in);
        t.opt("free_mib", c.free_mib);
        t.put("wr_b", c.wrote_b);
        t.put("rd_err", c.read_err);
        t.put("wr_err", c.write_err);
        t.put("io_err", c.other_err);
    }

    fn use_counts(&self, t: &mut Tail, probes: &Probes) {
        let radio: Vec<_> = probes
            .records
            .iter()
            .filter_map(|r| match r {
                Record::Radio { on_s, fail, .. } => Some((*on_s, *fail)),
                _ => None,
            })
            .collect();
        t.put("radio_n", radio.len());
        t.put(
            "radio_s",
            radio.iter().map(|(s, _)| u64::from(*s)).sum::<u64>(),
        );
        t.put(
            "radio_fail",
            radio.iter().filter(|(_, f)| *f != "ok").count(),
        );
        let tx: Vec<_> = probes
            .records
            .iter()
            .filter_map(|r| match r {
                Record::Tx { class, .. } => Some(*class),
                _ => None,
            })
            .collect();
        t.put("tx_n", tx.len());
        t.put(
            "tx_fail",
            tx.iter()
                .filter(|c| !matches!(**c, "ok" | "text" | "no-speech"))
                .count(),
        );
        let org: Vec<_> = probes
            .records
            .iter()
            .filter_map(|r| match r {
                Record::Org {
                    class,
                    tokens_in,
                    tokens_out,
                    ..
                } => Some((*class, *tokens_in, *tokens_out)),
                _ => None,
            })
            .collect();
        t.put("org_n", org.len());
        t.put(
            "org_fail",
            org.iter()
                .filter(|(c, ..)| !matches!(*c, "ok" | "answer"))
                .count(),
        );
        t.put(
            "tok_in",
            org.iter().map(|(_, i, _)| u64::from(*i)).sum::<u64>(),
        );
        t.put(
            "tok_out",
            org.iter().map(|(_, _, o)| u64::from(*o)).sum::<u64>(),
        );
        t.put("rec_n", self.rec_n);
        t.put("play_n", self.play_n);
        t.put("del_n", self.del_n);
        t.put("web_n", self.web_n);
        t.put("alerts", self.alerts);
        let [later, done, dismissed] = self.outcomes;
        t.put("alert_later", later);
        t.put("alert_done", done);
        t.put("alert_dismissed", dismissed);
        t.put(
            "alert_none",
            self.alerts.saturating_sub(later + done + dismissed),
        );
        for (name, n) in &self.screens {
            t.put(&format!("scr_{name}"), n);
        }
        for (name, n) in &self.toasts {
            t.put(&format!("toast_{name}"), n);
        }
        for (name, n) in &self.dialogs {
            t.put(&format!("dlg_{name}"), n);
        }
        t.put("warn_n", probes.warns.len());
        t.put("warn_drop", probes.warns_dropped);
        #[cfg(feature = "fieldlog")]
        self.v4_keys(t);
    }

    /// The keys of `fl=4`: the timeline's entries and drops, the markers, the poll
    /// lines and the stack-low lines written.
    #[cfg(feature = "fieldlog")]
    fn v4_keys(&self, t: &mut Tail) {
        t.put("tl_n", self.v4.timeline.len());
        t.put("tl_drop", self.v4.timeline.dropped());
        t.put("mark_n", self.v4.marks);
        t.put("poll_n", self.v4.poll_lines);
        t.put("stk_n", self.v4.stack_lines);
    }

    fn cost(&self, t: &mut Tail, probes: &Probes) {
        t.put("fl_ev", self.events.lines());
        t.put("fl_drop", self.events.dropped());
        t.put("fl_ram", self.ram() + probes.heap.capacity_bytes());
        t.put("hp_n", probes.heap.len());
        t.put("hp_drop", probes.heap.dropped());
        match probes.prev_write {
            Some((bytes, ms)) => {
                t.put("fl_b", bytes);
                t.put("fl_ms", ms);
            }
            None => {
                t.put("fl_b", "na");
                t.put("fl_ms", "na");
            }
        }
        t.put("fl_lost", probes.lost);
        #[cfg(feature = "fieldlog")]
        self.v5_cost_keys(t, probes);
    }

    /// `drop=` (what the session's tables and buffer had no room for, by kind; absent when
    /// nothing) and `flush=` (the blocks handed on before the end).
    #[cfg(feature = "fieldlog")]
    fn v5_cost_keys(&self, t: &mut Tail, probes: &Probes) {
        let mut drops = self.events.drops().clone();
        drops.merge(&probes.records_dropped);
        if !drops.is_empty() {
            t.put("drop", drops.text());
        }
        t.put("flush", self.flushes);
    }

    /// The bytes the logger holds: the collector and its event buffer.
    pub fn ram(&self) -> usize {
        core::mem::size_of::<FieldLog>() + self.events.capacity().max(TEXT_MAX)
    }

    fn block(&mut self, closing: &Closing<'_>, early: &str) -> String {
        // Sized once: a doubling String would ask the allocator for twice the block at the end of
        // a session, where the heap may be at its lowest.
        let crash: usize = self.start.crash.iter().map(|l| l.len() + 1).sum();
        #[cfg(feature = "fieldlog")]
        let timeline = self.v4.timeline.text_len(self.boot);
        #[cfg(not(feature = "fieldlog"))]
        let timeline = 0;
        let mut block = String::with_capacity(
            crash
                + SESSION_HEADER_MAX
                + early.len()
                + self.events.text().len()
                + timeline
                + WAKE_LINE_MAX
                + closing.probes.heap.text_len(self.boot),
        );
        for line in core::mem::take(&mut self.start.crash) {
            block.push_str(&line);
            block.push('\n');
        }
        block.push_str(&format!(
            "S,boot={},utc={},wake={},awake_ms={}\n",
            self.boot,
            or_na(closing.utc.map(UnixSecs::get)),
            crate::telemetry::wake_name(self.wake),
            closing.awake_ms
        ));
        block.push_str(early);
        block.push_str(self.events.text());
        #[cfg(feature = "fieldlog")]
        let _ = self.v4.timeline.write_to(self.boot, &mut block);
        let probes = closing.probes;
        if !probes.stages.is_empty() || probes.first_frame.is_some() {
            block.push_str(&wake_line(
                self.boot,
                closing.awake_ms,
                &probes.stages,
                probes.first_frame,
            ));
        }
        let _ = probes.heap.write_to(self.boot, &mut block);
        block
    }
}

fn or_na<T: Display>(value: Option<T>) -> String {
    value.map_or("na".to_string(), |v| v.to_string())
}

const ALL_THREADS: [Thread; 12] = [
    Thread::Main,
    Thread::Ui,
    Thread::App,
    Thread::Store,
    Thread::Input,
    Thread::Audio,
    Thread::Stream,
    Thread::Net,
    Thread::Tx,
    Thread::Org,
    Thread::Web,
    Thread::Dns,
];

const fn reason_word(reason: crate::sleep::SleepReason) -> &'static str {
    use crate::sleep::SleepReason;
    match reason {
        SleepReason::Idle => "idle",
        SleepReason::BatteryLow => "battery_low",
        SleepReason::Unsupported => "unsupported",
        SleepReason::Hello => "hello",
        SleepReason::Rearm => "rearm",
        SleepReason::Locked => "locked",
    }
}

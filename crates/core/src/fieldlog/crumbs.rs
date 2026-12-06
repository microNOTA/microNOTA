// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The breadcrumb ring and the crash record: the last events and
//! effects of a start in 32 slots that the platform keeps in RTC memory across a panic or a
//! watchdog reset, and the lines that report them at the next start.
//!
//! The ring is a plain array of words so that the platform can store it as atomics: word 0 is a
//! magic, word 1 the number of crumbs pushed since the ring was reset, word 2 the CRC-32 of words
//! 1 and 3 on, then the slots (tag, uptime in ms). A panic that hits while a crumb is written
//! leaves a CRC that does not match: the crumbs are then reported as `torn`, not dropped.

use crate::agenda::journal::Crc32;

use super::names::Tag;

pub const RING: usize = 32;
pub const WORDS: usize = 3 + 2 * RING;
const MAGIC: u32 = 0x4352_4D42;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingState {
    /// No magic: the memory holds whatever a power-up left in it.
    Absent,
    /// A crumb was being written, or the memory was damaged.
    Torn,
    Valid,
}

impl RingState {
    pub const fn name(self) -> &'static str {
        match self {
            RingState::Absent => "absent",
            RingState::Torn => "torn",
            RingState::Valid => "valid",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Crumb {
    pub tag: Option<Tag>,
    pub up_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ring {
    words: [u32; WORDS],
}

impl Ring {
    /// An all-zero ring, as unwritten memory (state `Absent`).
    pub const fn zeroed() -> Ring {
        Ring { words: [0; WORDS] }
    }

    pub const fn from_words(words: [u32; WORDS]) -> Ring {
        Ring { words }
    }

    pub const fn words(&self) -> &[u32; WORDS] {
        &self.words
    }

    /// A valid ring without crumbs: what the start of a session leaves behind.
    pub fn reset(&mut self) {
        self.words = [0; WORDS];
        self.words[0] = MAGIC;
        self.seal();
    }

    pub fn push(&mut self, tag: Tag, up_ms: u32) {
        if self.state() == RingState::Absent {
            self.reset();
        }
        let count = self.words[1];
        let slot = 3 + 2 * (count as usize % RING);
        self.words[slot] = u32::from(tag as u8);
        self.words[slot + 1] = up_ms;
        self.words[1] = count.wrapping_add(1);
        self.seal();
    }

    fn crc(&self) -> u32 {
        let mut crc = Crc32::new();
        for word in core::iter::once(&self.words[1]).chain(&self.words[3..]) {
            crc.update(&word.to_le_bytes());
        }
        crc.finish()
    }

    fn seal(&mut self) {
        self.words[2] = self.crc();
    }

    pub fn state(&self) -> RingState {
        if self.words[0] != MAGIC {
            RingState::Absent
        } else if self.words[2] != self.crc() {
            RingState::Torn
        } else {
            RingState::Valid
        }
    }

    /// Crumbs pushed since the reset (the ring holds the last [`RING`]).
    pub const fn total(&self) -> u32 {
        if self.words[0] == MAGIC {
            self.words[1]
        } else {
            0
        }
    }

    /// The crumbs the ring holds, the oldest first. An `Absent` ring holds none.
    pub fn crumbs(&self) -> Vec<Crumb> {
        if self.state() == RingState::Absent {
            return Vec::new();
        }
        let total = self.total() as usize;
        let held = total.min(RING);
        (total - held..total)
            .map(|n| {
                let slot = 3 + 2 * (n % RING);
                Crumb {
                    tag: u8::try_from(self.words[slot]).ok().and_then(Tag::from_u8),
                    up_ms: self.words[slot + 1],
                }
            })
            .collect()
    }
}

/// What the core dump says about the crash (`esp_core_dump_get_summary`): numbers and the task's
/// name, never memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpSummary {
    pub task: String,
    pub exc_cause: u32,
    pub pc: u32,
    pub backtrace: Vec<u32>,
    pub corrupted: bool,
}

fn word(text: &str) -> String {
    text.chars()
        .take(16)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// The `CRASH|` and `CRUMBS|` lines of a start that follows a bad reset (`rst` is the reset
/// reason's name). The crumbs are those of the start that ended, with the time since its boot.
pub fn crash_lines(boot: u32, rst: &str, ring: &Ring, dump: Option<&DumpSummary>) -> Vec<String> {
    let mut head = format!(
        "CRASH|boot={boot},rst={rst},ring={},total={}",
        ring.state().name(),
        ring.total()
    );
    if let Some(dump) = dump {
        let trace: Vec<String> = dump
            .backtrace
            .iter()
            .map(|pc| format!("{pc:08x}"))
            .collect();
        head.push_str(&format!(
            ",task={},cause={},pc={:08x},bt={},dump={}",
            word(&dump.task),
            dump.exc_cause,
            dump.pc,
            if trace.is_empty() {
                "na".to_string()
            } else {
                trace.join(":")
            },
            if dump.corrupted { "corrupted" } else { "ok" }
        ));
    } else {
        head.push_str(",dump=none");
    }
    let mut lines = vec![head];
    let crumbs = ring.crumbs();
    if !crumbs.is_empty() {
        let list: Vec<String> = crumbs
            .iter()
            .map(|c| format!("{}:{}", c.up_ms, c.tag.map_or("?", Tag::name)))
            .collect();
        lines.push(format!("CRUMBS|{}", list.join(" ")));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwritten_memory_is_absent_and_a_reset_makes_it_valid() {
        let mut ring = Ring::zeroed();
        assert_eq!(ring.state(), RingState::Absent);
        assert!(ring.crumbs().is_empty());
        ring.reset();
        assert_eq!(ring.state(), RingState::Valid);
        assert_eq!(ring.total(), 0);
    }

    #[test]
    fn crumbs_come_back_oldest_first_and_only_the_last_thirty_two() {
        let mut ring = Ring::zeroed();
        ring.reset();
        for i in 0..40u32 {
            let tag = if i % 2 == 0 {
                Tag::BtnAUp
            } else {
                Tag::FxRender
            };
            ring.push(tag, i * 10);
        }
        let crumbs = ring.crumbs();
        assert_eq!(crumbs.len(), RING);
        assert_eq!(crumbs[0].up_ms, 80);
        assert_eq!(crumbs[RING - 1].up_ms, 390);
        assert_eq!(crumbs[RING - 1].tag, Some(Tag::FxRender));
        assert_eq!(ring.total(), 40);
        assert_eq!(ring.state(), RingState::Valid);
    }

    #[test]
    fn a_flipped_word_makes_the_ring_torn_but_it_still_reports() {
        let mut ring = Ring::zeroed();
        ring.push(Tag::Battery, 5);
        let mut words = *ring.words();
        words[4] ^= 1;
        let torn = Ring::from_words(words);
        assert_eq!(torn.state(), RingState::Torn);
        assert_eq!(torn.crumbs().len(), 1);
    }

    #[test]
    fn a_pushed_crumb_on_garbage_starts_a_new_ring() {
        let mut ring = Ring::from_words([0xDEAD_BEEF; WORDS]);
        assert_eq!(ring.state(), RingState::Absent);
        ring.push(Tag::DisplayDone, 9);
        assert_eq!(ring.total(), 1);
        assert_eq!(ring.crumbs()[0].up_ms, 9);
    }

    #[test]
    fn the_crash_lines_name_the_reset_the_dump_and_the_crumbs() {
        let mut ring = Ring::zeroed();
        ring.push(Tag::BtnADown, 100);
        ring.push(Tag::FxRender, 130);
        let dump = DumpSummary {
            task: "ap p!".to_string(),
            exc_cause: 28,
            pc: 0x4200_1234,
            backtrace: vec![0x4200_1234, 0x4200_5678],
            corrupted: false,
        };
        let lines = crash_lines(7, "task_wdt", &ring, Some(&dump));
        assert_eq!(
            lines[0],
            "CRASH|boot=7,rst=task_wdt,ring=valid,total=2,task=ap_p_,cause=28,pc=42001234,bt=42001234:42005678,dump=ok"
        );
        assert_eq!(lines[1], "CRUMBS|100:a_down 130:fx_render");
        let none = crash_lines(1, "panic", &Ring::zeroed(), None);
        assert_eq!(
            none,
            ["CRASH|boot=1,rst=panic,ring=absent,total=0,dump=none"]
        );
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The crash slot the platform keeps in RTC memory across a restart, as plain words: the panic hook
//! writes the Rust location, the panic handler's wrap seals the reason and the return addresses, the next start reads
//! it back into a [`Record`].
//!
//! A [`Slot`] is [`WORDS`] words with a magic and a CRC-32: after a power-up the memory holds anything, and a slot the
//! wrap never sealed (a location without a crash) reads as nothing. Nothing here allocates until [`Slot::read`], and
//! no function takes a message: the hook hands over a file and a line only. The reason the wrap sees is coarse (the
//! panic handler's `exception` was 4 for a fault, a Rust panic and the task watchdog alike), so [`settle`] prefers
//! what `esp_reset_reason` says at the next start and falls back to the wrap's own when another image ran between
//! (the updater B after a rolled-back trial).

use super::{Location, Reason, Record, FILE_MAX, PCS_MAX, VERSION_MAX};
use crate::agenda::journal::Crc32;
use crate::time::UnixSecs;

const MAGIC: u32 = 0x4352_5348;
const FILE_WORDS: usize = FILE_MAX / 4;
const VERSION_WORDS: usize = VERSION_MAX / 4;
const AT_REASON: usize = 1;
const AT_LINE: usize = 2;
const AT_FILE_LEN: usize = 3;
const AT_FILE: usize = 4;
const AT_VER_LEN: usize = AT_FILE + FILE_WORDS;
const AT_VER: usize = AT_VER_LEN + 1;
const AT_PC_COUNT: usize = AT_VER + VERSION_WORDS;
const AT_PCS: usize = AT_PC_COUNT + 1;
const AT_CRC: usize = AT_PCS + PCS_MAX;
/// Words of a slot.
pub const WORDS: usize = AT_CRC + 1;

/// `panic_info_t.exception` of the panic handler: the interrupt and the task watchdog.
const EXCEPTION_IWDT: u32 = 1;
const EXCEPTION_TWDT: u32 = 2;
/// `esp_reset_reason_t` values the hint can hold when the panic handler starts.
const RST_INT_WDT: u32 = 5;
const RST_TASK_WDT: u32 = 6;
const RST_WDT: u32 = 7;
const RST_BROWNOUT: u32 = 9;

/// The data RAM a task stack can be in (ESP32-S3: internal DRAM, external RAM, RTC fast RAM).
const STACK: [(u32, u32); 3] = [
    (0x3FC8_8000, 0x3FD0_0000),
    (0x3C00_0000, 0x3E00_0000),
    (0x600F_E000, 0x6010_0000),
];

/// The slot's words; `Slot::from_words` takes what the RTC memory holds, `words` gives what to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    words: [u32; WORDS],
}

impl Slot {
    pub const fn empty() -> Slot {
        Slot { words: [0; WORDS] }
    }

    pub const fn from_words(words: [u32; WORDS]) -> Slot {
        Slot { words }
    }

    pub const fn words(&self) -> &[u32; WORDS] {
        &self.words
    }

    /// The Rust panic's place, from the hook: the last [`FILE_MAX`] bytes of the file and the line. The slot is no
    /// longer sealed (until the wrap seals it, it is no crash), and nothing else of it changes.
    pub fn set_location(&mut self, file: &str, line: u32) {
        let bytes = file.as_bytes();
        let tail = &bytes[bytes.len().saturating_sub(FILE_MAX)..];
        self.words[0] = 0;
        self.words[AT_LINE] = line;
        self.words[AT_FILE_LEN] = tail.len() as u32;
        for (i, word) in self.words[AT_FILE..AT_VER_LEN].iter_mut().enumerate() {
            let mut le = [0u8; 4];
            for (k, byte) in le.iter_mut().enumerate() {
                *byte = tail.get(i * 4 + k).copied().unwrap_or(0);
            }
            *word = u32::from_le_bytes(le);
        }
    }

    /// The wrap's part: the reason, the version of the image that crashed (the first [`VERSION_MAX`] bytes), the first
    /// [`PCS_MAX`] of the raw return addresses, then the magic and the CRC. The Rust location stays only for a [`Reason::Panic`] (the hook ran for that crash); for any other reason it is
    /// from an earlier panic and is cleared.
    pub fn seal(&mut self, reason: Reason, version: &str, raw_pcs: &[u32]) {
        let (tag, cause) = reason.tag();
        self.words[AT_REASON] = u32::from(tag) | u32::from(cause) << 8;
        if reason != Reason::Panic {
            self.words[AT_LINE] = 0;
            self.words[AT_FILE_LEN] = 0;
            self.words[AT_FILE..AT_VER_LEN].fill(0);
        }
        let version = &version.as_bytes()[..version.len().min(VERSION_MAX)];
        self.words[AT_VER_LEN] = version.len() as u32;
        for (i, word) in self.words[AT_VER..AT_PC_COUNT].iter_mut().enumerate() {
            let mut le = [0u8; 4];
            for (k, byte) in le.iter_mut().enumerate() {
                *byte = version.get(i * 4 + k).copied().unwrap_or(0);
            }
            *word = u32::from_le_bytes(le);
        }
        let kept = &raw_pcs[..raw_pcs.len().min(PCS_MAX)];
        self.words[AT_PC_COUNT] = kept.len() as u32;
        self.words[AT_PCS..AT_CRC].fill(0);
        self.words[AT_PCS..AT_PCS + kept.len()].copy_from_slice(kept);
        self.words[0] = MAGIC;
        self.words[AT_CRC] = crc(&self.words);
    }

    /// What a sealed slot holds; `None` for anything else (never sealed, garbage, a bit flipped).
    pub fn read(&self) -> Option<Saved> {
        let w = &self.words;
        if w[0] != MAGIC || w[AT_CRC] != crc(w) {
            return None;
        }
        let reason = Reason::from_tag(
            (w[AT_REASON] & 0xFF) as u8,
            (w[AT_REASON] >> 8 & 0xFF) as u8,
        )?;
        if w[AT_REASON] >> 16 != 0 {
            return None;
        }
        let file_len = usize::try_from(w[AT_FILE_LEN])
            .ok()
            .filter(|&n| n <= FILE_MAX)?;
        let ver_len = usize::try_from(w[AT_VER_LEN])
            .ok()
            .filter(|&n| n <= VERSION_MAX)?;
        let count = usize::try_from(w[AT_PC_COUNT])
            .ok()
            .filter(|&n| n <= PCS_MAX)?;
        let bytes = |from: usize, to: usize, len: usize| {
            let mut out: Vec<u8> = w[from..to]
                .iter()
                .flat_map(|word| word.to_le_bytes())
                .collect();
            out.truncate(len);
            out
        };
        let file = bytes(AT_FILE, AT_VER_LEN, file_len);
        let version = String::from_utf8_lossy(&bytes(AT_VER, AT_PC_COUNT, ver_len)).into_owned();
        let location =
            (file_len > 0).then(|| Location::new(&String::from_utf8_lossy(&file), w[AT_LINE]));
        Some(Saved {
            reason,
            version,
            location,
            pcs: w[AT_PCS..AT_PCS + count].to_vec(),
        })
    }
}

fn crc(words: &[u32; WORDS]) -> u32 {
    let mut crc = Crc32::new();
    for word in &words[..AT_CRC] {
        crc.update(&word.to_le_bytes());
    }
    crc.finish()
}

/// A crash the previous run left: the wrap's reason, the place of a Rust panic and the raw return addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    reason: Reason,
    version: String,
    location: Option<Location>,
    pcs: Vec<u32>,
}

impl Saved {
    pub const fn reason(&self) -> Reason {
        self.reason
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    /// The record to keep: the time of this start, the version of the image that crashed (not the one now running: the
    /// updater may have put another back), the reason [`settle`]d against this start's reset word (`fieldlog::reset_word`),
    /// and the addresses through `code_pc`.
    pub fn into_record(self, utc: Option<UnixSecs>, reset_word: &str) -> Record {
        let reason = settle(self.reason, reset_word);
        Record::new(utc, &self.version, reason, self.location, &self.pcs)
    }
}

/// The reason the wrap records from what the panic handler knows at its call: `exception` is its coarse code
/// (watchdogs only when the handler was entered for one), `hint` the reset reason hint IDF set before (the task
/// watchdog and the brownout set it before they abort), `aborted` whether the panic is an `abort()` (a Rust panic,
/// an assertion), `pseudo` whether `cause` is no real `EXCCAUSE`, and `cause` the frame's `EXCCAUSE`.
pub fn classify(exception: u32, hint: u32, aborted: bool, pseudo: bool, cause: u32) -> Reason {
    match (exception, hint) {
        (EXCEPTION_IWDT, _) | (_, RST_INT_WDT) => Reason::IntWdt,
        (EXCEPTION_TWDT, _) | (_, RST_TASK_WDT) => Reason::TaskWdt,
        (_, RST_WDT) => Reason::Wdt,
        (_, RST_BROWNOUT) => Reason::Brownout,
        _ if aborted || pseudo => Reason::Panic,
        _ => u8::try_from(cause).map_or(Reason::Panic, Reason::Exception),
    }
}

/// The reason to keep at the next start: this start's reset reason when it says why the chip restarted (a watchdog,
/// a brownout, a panic, which then takes the wrap's `EXCCAUSE` when the wrap saw a fault), otherwise (a software
/// restart after the updater ran in between, a deep sleep) the wrap's own.
pub fn settle(stored: Reason, reset_word: &str) -> Reason {
    match reset_word {
        "int_wdt" => Reason::IntWdt,
        "task_wdt" => Reason::TaskWdt,
        "wdt" => Reason::Wdt,
        "brownout" => Reason::Brownout,
        "panic" => match stored {
            Reason::Exception(cause) => Reason::Exception(cause),
            _ => Reason::Panic,
        },
        _ => stored,
    }
}

/// Whether a stack pointer can start a backtrace: word-aligned, in a data RAM and with the 16 bytes below it (the
/// window save area the walk reads) in it too.
pub fn stack_sane(sp: u32) -> bool {
    sp % 4 == 0
        && STACK
            .iter()
            .any(|&(from, to)| sp >= from.saturating_add(16) && sp < to)
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Crash records: what a device keeps of a crash, and the NVS blob `crash.rec`
//! that holds the last [`KEEP`] of them.
//!
//! A [`Record`] is the time (when the clock was set), the image's version, the [`Reason`], the Rust panic's
//! file and line (never its message) and up to [`PCS_MAX`] return addresses. **It has no field that could hold
//! memory or a message:** the file is a sanitised source path ending in `.rs`, the version a short version text,
//! and a PC is kept only inside the chip's code ranges ([`code_pc`]), so a corrupt stack walk cannot put data in
//! a record. The platform builds the record; this module is the type, its bounds, the blob and the line
//! the field log (`k=crash`) and the page's download share ([`Record::fields`]).
//!
//! The blob (little-endian, `CR`, format 1, count, the records oldest first, CRC-32 of all before it) is
//! outside bytes when read back: [`Records::decode`] checks every bound and returns an [`Error`], never a
//! panic, and accepts only what [`Records::encode`] can write, so a record reads back equal.

use core::fmt;

use crate::agenda::journal::Crc32;
use crate::params::P_CRASH_KEEP;
use crate::time::UnixSecs;

mod slot;
#[cfg(test)]
mod tests;

pub use slot::{classify, settle, stack_sane, Saved, Slot, WORDS as SLOT_WORDS};

/// The records a device keeps (`P_CRASH_KEEP`).
pub const KEEP: usize = P_CRASH_KEEP;
/// Return addresses in a record.
pub const PCS_MAX: usize = 16;
/// Characters of the source path kept (its tail).
pub const FILE_MAX: usize = 48;
/// Characters of the version kept.
pub const VERSION_MAX: usize = 32;

const MAGIC: &[u8; 2] = b"CR";
const FORMAT: u8 = 1;
const HEAD: usize = 4;
const CRC: usize = 4;
/// Flags byte + time + version (length byte + text) + reason (tag + cause) + file (length byte + text) + line +
/// PC count and PCs.
const RECORD_MAX: usize = 1 + 8 + 1 + VERSION_MAX + 2 + 1 + FILE_MAX + 4 + 1 + 4 * PCS_MAX;
/// The largest blob [`Records::encode`] writes.
pub const BLOB_MAX: usize = HEAD + KEEP * RECORD_MAX + CRC;

const HAS_UTC: u8 = 1;
const HAS_LOCATION: u8 = 2;

/// The chip's code: the mask ROM, internal instruction RAM and the flash window (ESP32-S3 TRM memory map).
const CODE: [(u32, u32); 3] = [
    (0x4000_0000, 0x4006_0000),
    (0x4037_0000, 0x403E_0000),
    (0x4200_0000, 0x4400_0000),
];

/// Why the device restarted (`esp_reset_reason` and, for `Exception`, the Xtensa `EXCCAUSE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Panic,
    Exception(u8),
    IntWdt,
    TaskWdt,
    Wdt,
    Brownout,
}

impl Reason {
    /// The reason of a reset word (`fieldlog::reset_word`) or of [`Reason`]'s own text (`exception:28`).
    pub fn parse(text: &str) -> Option<Reason> {
        Some(match text {
            "panic" => Reason::Panic,
            "int_wdt" => Reason::IntWdt,
            "task_wdt" => Reason::TaskWdt,
            "wdt" => Reason::Wdt,
            "brownout" => Reason::Brownout,
            _ => Reason::Exception(text.strip_prefix("exception:")?.parse().ok()?),
        })
    }

    const fn tag(self) -> (u8, u8) {
        match self {
            Reason::Panic => (1, 0),
            Reason::Exception(cause) => (2, cause),
            Reason::IntWdt => (3, 0),
            Reason::TaskWdt => (4, 0),
            Reason::Wdt => (5, 0),
            Reason::Brownout => (6, 0),
        }
    }

    const fn from_tag(tag: u8, cause: u8) -> Option<Reason> {
        Some(match (tag, cause) {
            (2, cause) => Reason::Exception(cause),
            (1, 0) => Reason::Panic,
            (3, 0) => Reason::IntWdt,
            (4, 0) => Reason::TaskWdt,
            (5, 0) => Reason::Wdt,
            (6, 0) => Reason::Brownout,
            _ => return None,
        })
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reason::Panic => f.write_str("panic"),
            Reason::Exception(cause) => write!(f, "exception:{cause}"),
            Reason::IntWdt => f.write_str("int_wdt"),
            Reason::TaskWdt => f.write_str("task_wdt"),
            Reason::Wdt => f.write_str("wdt"),
            Reason::Brownout => f.write_str("brownout"),
        }
    }
}

/// A return address as the record keeps it: the Xtensa window bits of a raw address (bit 31 set) are replaced by
/// the code region's, and an address outside the chip's code is `None`.
pub fn code_pc(raw: u32) -> Option<u32> {
    let pc = if raw & 0x8000_0000 != 0 {
        (raw & 0x3FFF_FFFF) | 0x4000_0000
    } else {
        raw
    };
    CODE.iter()
        .any(|&(from, to)| (from..to).contains(&pc))
        .then_some(pc)
}

/// The source file of a Rust panic as a record keeps it: ASCII path characters only, the last [`FILE_MAX`] of
/// them, and `?` unless it ends in `.rs` (so a text that is no path, such as a message, is never kept).
fn clean_file(file: &str) -> String {
    let all: Vec<char> = file
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let tail: String = all[all.len().saturating_sub(FILE_MAX)..].iter().collect();
    if tail.ends_with(".rs") {
        tail
    } else {
        "?".to_string()
    }
}

/// The image's version as a record keeps it: `[0-9A-Za-z.+-]`, the first [`VERSION_MAX`] characters, `unknown`
/// when empty.
fn clean_version(version: &str) -> String {
    let text: String = version
        .chars()
        .take(VERSION_MAX)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if text.is_empty() {
        "unknown".to_string()
    } else {
        text
    }
}

/// Where a Rust panic happened. The panic's message is not a parameter of anything here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    file: String,
    line: u32,
}

impl Location {
    pub fn new(file: &str, line: u32) -> Location {
        Location {
            file: clean_file(file),
            line,
        }
    }

    pub fn file(&self) -> &str {
        &self.file
    }

    pub const fn line(&self) -> u32 {
        self.line
    }
}

/// One crash: what the next start saves of the RTC memory slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    utc: Option<UnixSecs>,
    version: String,
    reason: Reason,
    location: Option<Location>,
    pcs: Vec<u32>,
}

impl Record {
    /// A record. `pcs` are raw return addresses, the innermost first: each goes through [`code_pc`] (the others
    /// are dropped) and only the first [`PCS_MAX`] are kept.
    pub fn new(
        utc: Option<UnixSecs>,
        version: &str,
        reason: Reason,
        location: Option<Location>,
        pcs: &[u32],
    ) -> Record {
        Record {
            utc,
            version: clean_version(version),
            reason,
            location,
            pcs: pcs
                .iter()
                .filter_map(|&pc| code_pc(pc))
                .take(PCS_MAX)
                .collect(),
        }
    }

    pub const fn utc(&self) -> Option<UnixSecs> {
        self.utc
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub const fn reason(&self) -> Reason {
        self.reason
    }

    pub const fn location(&self) -> Option<&Location> {
        self.location.as_ref()
    }

    pub fn pcs(&self) -> &[u32] {
        &self.pcs
    }

    /// The record as `key=value` pairs, joined by commas with no space (a field-log line's fields and a line of
    /// the page's download): `utc` (`na` before the clock was set), `ver`, `reason`, `at` (`file:line`, `na`
    /// without a Rust location) and `pcs` (hexadecimal, joined by `:`, `na` without any).
    pub fn fields(&self) -> String {
        let utc = self
            .utc
            .map_or_else(|| "na".to_string(), |u| u.get().to_string());
        let at = self
            .location
            .as_ref()
            .map_or_else(|| "na".to_string(), |l| format!("{}:{}", l.file, l.line));
        let pcs = if self.pcs.is_empty() {
            "na".to_string()
        } else {
            let list: Vec<String> = self.pcs.iter().map(|pc| format!("{pc:08x}")).collect();
            list.join(":")
        };
        format!(
            "utc={utc},ver={},reason={},at={at},pcs={pcs}",
            self.version, self.reason
        )
    }

    fn write(&self, out: &mut Vec<u8>) {
        let (tag, cause) = self.reason.tag();
        let flags = u8::from(self.utc.is_some()) * HAS_UTC
            + u8::from(self.location.is_some()) * HAS_LOCATION;
        out.push(flags);
        out.extend_from_slice(&self.utc.map_or(0, UnixSecs::get).to_le_bytes());
        push_text(out, &self.version);
        out.extend_from_slice(&[tag, cause]);
        if let Some(location) = &self.location {
            push_text(out, &location.file);
            out.extend_from_slice(&location.line.to_le_bytes());
        }
        out.push(len_byte(self.pcs.len()));
        for pc in &self.pcs {
            out.extend_from_slice(&pc.to_le_bytes());
        }
    }

    fn read(r: &mut Reader<'_>) -> Result<Record, Error> {
        let flags = r.byte()?;
        if flags & !(HAS_UTC | HAS_LOCATION) != 0 {
            return Err(Error::Field);
        }
        let secs = i64::from_le_bytes(r.array()?);
        let utc = match (flags & HAS_UTC != 0, secs) {
            (true, secs) => Some(UnixSecs::new(secs)),
            (false, 0) => None,
            (false, _) => return Err(Error::Field),
        };
        let version = r.text(VERSION_MAX)?;
        if clean_version(&version) != version {
            return Err(Error::Field);
        }
        let reason = Reason::from_tag(r.byte()?, r.byte()?).ok_or(Error::Reason)?;
        let location = if flags & HAS_LOCATION != 0 {
            let file = r.text(FILE_MAX)?;
            if clean_file(&file) != file {
                return Err(Error::Field);
            }
            Some(Location {
                file,
                line: u32::from_le_bytes(r.array()?),
            })
        } else {
            None
        };
        let n = usize::from(r.byte()?);
        if n > PCS_MAX {
            return Err(Error::Count);
        }
        let mut pcs = Vec::with_capacity(n);
        for _ in 0..n {
            let pc = u32::from_le_bytes(r.array()?);
            if code_pc(pc) != Some(pc) {
                return Err(Error::Field);
            }
            pcs.push(pc);
        }
        Ok(Record {
            utc,
            version,
            reason,
            location,
            pcs,
        })
    }
}

/// A count or length that the bounds keep under 256.
fn len_byte(n: usize) -> u8 {
    u8::try_from(n).unwrap_or(u8::MAX)
}

fn push_text(out: &mut Vec<u8>, text: &str) {
    out.push(len_byte(text.len()));
    out.extend_from_slice(text.as_bytes());
}

/// Why a blob is no list of records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Shorter than a header and a CRC, or a record runs past the end.
    Short,
    /// Longer than [`BLOB_MAX`].
    Size,
    /// The magic is not ours.
    Magic,
    /// A format other than 1 (a newer version wrote it).
    Format,
    /// The CRC-32 does not match.
    Crc,
    /// More than [`KEEP`] records, or more than [`PCS_MAX`] return addresses.
    Count,
    /// A reason this version cannot write.
    Reason,
    /// A field this version would not have written (a length, flags, a character, a time without its flag, an
    /// address outside the code).
    Field,
    /// Bytes after the last record.
    Trailing,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::Short => "crash records: too short",
            Error::Size => "crash records: too long",
            Error::Magic => "crash records: not ours",
            Error::Format => "crash records: another format",
            Error::Crc => "crash records: CRC mismatch",
            Error::Count => "crash records: too many",
            Error::Reason => "crash records: unknown reason",
            Error::Field => "crash records: a field is out of bounds",
            Error::Trailing => "crash records: bytes after the last",
        })
    }
}

impl std::error::Error for Error {}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let end = self.at.checked_add(n).ok_or(Error::Short)?;
        let part = self.bytes.get(self.at..end).ok_or(Error::Short)?;
        self.at = end;
        Ok(part)
    }

    fn byte(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        self.take(N)?.try_into().map_err(|_| Error::Short)
    }

    /// A length byte (at most `max`) and that many bytes of UTF-8.
    fn text(&mut self, max: usize) -> Result<String, Error> {
        let n = usize::from(self.byte()?);
        if n > max {
            return Err(Error::Field);
        }
        let bytes = self.take(n)?;
        core::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| Error::Field)
    }
}

/// The last [`KEEP`] records, the oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Records(Vec<Record>);

impl Records {
    pub const fn new() -> Records {
        Records(Vec::new())
    }

    /// Adds the newest record; the oldest go beyond [`KEEP`].
    pub fn push(&mut self, record: Record) {
        self.0.push(record);
        let extra = self.0.len().saturating_sub(KEEP);
        self.0.drain(..extra);
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The records, the oldest first.
    pub fn iter(&self) -> core::slice::Iter<'_, Record> {
        self.0.iter()
    }

    /// The records, the newest first (the page's order).
    pub fn newest_first(&self) -> impl Iterator<Item = &Record> {
        self.0.iter().rev()
    }

    /// The blob for NVS key `crash.rec` (at most [`BLOB_MAX`] bytes).
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEAD + self.0.len() * RECORD_MAX + CRC);
        out.extend_from_slice(MAGIC);
        out.push(FORMAT);
        out.push(len_byte(self.0.len()));
        for record in &self.0 {
            record.write(&mut out);
        }
        let crc = Crc32::of(&out);
        out.extend_from_slice(&crc.to_le_bytes());
        out
    }

    /// Reads a blob back. Any bytes are allowed: the result is the records or an [`Error`].
    pub fn decode(bytes: &[u8]) -> Result<Records, Error> {
        if bytes.len() > BLOB_MAX {
            return Err(Error::Size);
        }
        if bytes.len() < HEAD + CRC {
            return Err(Error::Short);
        }
        if &bytes[..2] != MAGIC {
            return Err(Error::Magic);
        }
        if bytes[2] != FORMAT {
            return Err(Error::Format);
        }
        let (body, tail) = bytes.split_at(bytes.len() - CRC);
        if tail != Crc32::of(body).to_le_bytes() {
            return Err(Error::Crc);
        }
        let count = usize::from(body[3]);
        if count > KEEP {
            return Err(Error::Count);
        }
        let mut reader = Reader {
            bytes: body,
            at: HEAD,
        };
        let mut records = Vec::with_capacity(count);
        for _ in 0..count {
            records.push(Record::read(&mut reader)?);
        }
        if reader.at != body.len() {
            return Err(Error::Trailing);
        }
        Ok(Records(records))
    }

    /// The new blob after a crash: the records of `stored` (the key's bytes, `None` when absent) with `record`
    /// added. A blob that does not read back is dropped, so the new record is never lost to an old one's damage.
    pub fn append_blob(stored: Option<&[u8]>, record: Record) -> Vec<u8> {
        let mut records = stored
            .and_then(|bytes| Records::decode(bytes).ok())
            .unwrap_or_default();
        records.push(record);
        records.encode()
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Recording identity (file name ↔ sequence number) and the metadata a list row needs.

use std::io;

use crate::params::{P_FREE_START, P_FREE_STOP, P_SAMPLE_RATE};
use crate::time::UnixSecs;

/// Size of the canonical WAV header.
pub const WAV_HEADER_LEN: u64 = 44;
/// `P_SAMPLE_RATE` × 2 bytes per sample, mono.
pub const PCM_BYTES_PER_SEC: u64 = P_SAMPLE_RATE.get() as u64 * 2;

/// Sequence number of a recording, stored as `R` + 7 digits + `.WAV` (8.3 name).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RecordingId(u32);

impl RecordingId {
    pub const MAX: u32 = 9_999_999;
    pub const FIRST: RecordingId = RecordingId(1);

    /// `None` above [`RecordingId::MAX`].
    pub const fn new(number: u32) -> Option<RecordingId> {
        if number <= Self::MAX {
            Some(RecordingId(number))
        } else {
            None
        }
    }

    pub const fn number(self) -> u32 {
        self.0
    }

    /// The next sequence number, or `None` at the maximum (the card counts as full).
    pub const fn next(self) -> Option<RecordingId> {
        RecordingId::new(self.0 + 1)
    }

    /// `R0000042.WAV` for 42.
    pub fn file_name(self) -> String {
        format!("R{:07}.WAV", self.0)
    }

    /// `R0000042` for 42: the name the transcript and state files share with the recording.
    pub fn base_name(self) -> String {
        format!("R{:07}", self.0)
    }

    /// Parses a candidate recording name; matching is case-insensitive (FAT upper-cases names).
    pub fn parse_file_name(name: &str) -> Option<RecordingId> {
        RecordingId::parse_with_extension(name, "WAV")
    }

    /// Parses `R` + 7 digits + `.` + a three-letter `extension`, case-insensitively: the
    /// recording's own name for `WAV`, its transcript for `TXT`.
    pub fn parse_with_extension(name: &str, extension: &str) -> Option<RecordingId> {
        let bytes = name.as_bytes();
        if bytes.len() != 8 + 1 + extension.len() || !bytes[0].eq_ignore_ascii_case(&b'R') {
            return None;
        }
        if bytes[8] != b'.' || !bytes[9..].eq_ignore_ascii_case(extension.as_bytes()) {
            return None;
        }
        let digits = &bytes[1..8];
        if !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let number = digits
            .iter()
            .fold(0u32, |acc, d| acc * 10 + u32::from(d - b'0'));
        RecordingId::new(number)
    }
}

/// What the list knows about one recording, derived from the file itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meta {
    id: RecordingId,
    size_bytes: u64,
    recorded_at: Option<UnixSecs>,
}

impl Meta {
    /// `None` unless the file is bigger than the WAV header (empty files are ignored).
    /// `recorded_at` is `None` when the date is unknown.
    pub const fn new(
        id: RecordingId,
        size_bytes: u64,
        recorded_at: Option<UnixSecs>,
    ) -> Option<Meta> {
        if size_bytes <= WAV_HEADER_LEN {
            return None;
        }
        Some(Meta {
            id,
            size_bytes,
            recorded_at,
        })
    }

    pub const fn id(&self) -> RecordingId {
        self.id
    }

    pub const fn size_bytes(&self) -> u64 {
        self.size_bytes
    }

    pub const fn recorded_at(&self) -> Option<UnixSecs> {
        self.recorded_at
    }

    /// Audio bytes after the header, rounded down to whole 16-bit samples.
    pub const fn pcm_bytes(&self) -> u64 {
        (self.size_bytes - WAV_HEADER_LEN) & !1
    }

    /// Whole seconds of audio, from the file size.
    pub const fn length_secs(&self) -> u64 {
        self.pcm_bytes() / PCM_BYTES_PER_SEC
    }
}

/// Why a capture ended (`AudioEvent::CaptureFinished`). The first reason that is raised
/// wins; whatever the reason, the audio that reached the card is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CaptureEnd {
    /// The user pressed button B.
    User,
    /// Free space fell below `P_FREE_STOP`, or the file reached its limit.
    LowSpace,
    /// The capture recorded `P_MAX_REC` of audio.
    MaxLength,
    /// The cell voltage fell to `P_BAT_CUTOFF`.
    LowBattery,
    /// Reading the microphone or writing the card failed.
    IoError,
    /// The card side fell more than the pool behind: no free block.
    Overrun,
}

/// Where a capture's audio goes: the open recording file, seen from the audio side (
/// §5.8). `nota-storage` implements it for its `CaptureFile`, tests implement it for a stalling
/// or failing stand-in; the capture logic in `nota-audio` knows nothing else about the card.
pub trait CaptureSink {
    /// Appends whole 16-bit samples (little-endian bytes, an even count). On an error the bytes
    /// that did reach the file are counted in [`CaptureSink::written`].
    fn append(&mut self, pcm: &[u8]) -> io::Result<()>;

    /// Makes the header valid for everything written so far and syncs.
    fn checkpoint(&mut self) -> io::Result<()>;

    /// Audio bytes written to the file so far.
    fn written(&self) -> u64;
}

/// The error a capture file gives when it reached the size FAT32 can hold: the
/// capture treats it like a full card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileLimitReached;

impl std::fmt::Display for FileLimitReached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("recording reached the largest size the card's file system allows")
    }
}

impl std::error::Error for FileLimitReached {}

/// `ENOSPC` on newlib and Linux alike.
const ENOSPC: i32 = 28;

/// Whether a write error means "no more room": the card is full or the file reached its limit.
/// (`ErrorKind::StorageFull` is newer than the workspace's minimum Rust version.)
pub fn is_storage_full(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ENOSPC)
        || error
            .get_ref()
            .is_some_and(|inner| inner.is::<FileLimitReached>())
}

/// Whether a capture may start with this much free space (`P_FREE_START`).
pub const fn may_start_capture(free_bytes: u64) -> bool {
    free_bytes >= P_FREE_START.get()
}

/// Whether a running capture must stop now: the free space measured at its start, less what it
/// has written since, is below `P_FREE_STOP`. Arithmetic only, so no card query is
/// needed between checkpoints.
pub const fn must_stop_for_space(free_at_start: u64, written_bytes: u64) -> bool {
    free_at_start.saturating_sub(written_bytes) < P_FREE_STOP.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u32) -> RecordingId {
        RecordingId::new(n).unwrap()
    }

    #[test]
    fn formats_the_file_name() {
        assert_eq!(id(42).file_name(), "R0000042.WAV");
        assert_eq!(id(0).file_name(), "R0000000.WAV");
        assert_eq!(id(RecordingId::MAX).file_name(), "R9999999.WAV");
    }

    #[test]
    fn parses_back_what_it_formats() {
        for n in [0, 1, 42, 1_234_567, RecordingId::MAX] {
            assert_eq!(
                RecordingId::parse_file_name(&id(n).file_name()),
                Some(id(n))
            );
        }
    }

    #[test]
    fn parsing_is_case_insensitive() {
        assert_eq!(RecordingId::parse_file_name("r0000042.wav"), Some(id(42)));
        assert_eq!(RecordingId::parse_file_name("R0000042.Wav"), Some(id(42)));
    }

    #[test]
    fn parsing_rejects_other_names() {
        for name in [
            "",
            "R0000042.WA",
            "R0000042.WAVE",
            "R000042.WAV",
            "R00000042.WAV",
            "X0000042.WAV",
            "R00000A2.WAV",
            "R0000042_WAV",
            "R0000042.MP3",
            "R000004+.WAV",
            "R0000042.WAV ",
            "RÄ00042.WAV",
            "R0000042.WÄV",
        ] {
            assert_eq!(RecordingId::parse_file_name(name), None, "{name:?}");
        }
    }

    #[test]
    fn the_companion_files_share_the_base_name() {
        assert_eq!(id(42).base_name(), "R0000042");
        for ext in ["TXT", "TXS", "TMP"] {
            let name = format!("{}.{ext}", id(42).base_name());
            assert_eq!(RecordingId::parse_with_extension(&name, ext), Some(id(42)));
            assert_eq!(
                RecordingId::parse_with_extension(&name.to_lowercase(), ext),
                Some(id(42))
            );
            assert_eq!(RecordingId::parse_file_name(&name), None);
        }
        assert_eq!(
            RecordingId::parse_with_extension("R0000042.TXT", "TMP"),
            None
        );
        assert_eq!(
            RecordingId::parse_with_extension("R0000042.TX", "TXT"),
            None
        );
    }

    #[test]
    fn numbers_above_the_maximum_are_rejected() {
        assert_eq!(RecordingId::new(RecordingId::MAX + 1), None);
        assert_eq!(RecordingId::new(u32::MAX), None);
    }

    #[test]
    fn next_counts_up_and_stops_at_the_maximum() {
        assert_eq!(RecordingId::FIRST.number(), 1);
        assert_eq!(id(41).next(), Some(id(42)));
        assert_eq!(id(RecordingId::MAX - 1).next(), Some(id(RecordingId::MAX)));
        assert_eq!(id(RecordingId::MAX).next(), None);
    }

    #[test]
    fn ids_order_by_number() {
        assert!(id(9) < id(10));
    }

    #[test]
    fn meta_requires_more_than_the_header() {
        assert_eq!(Meta::new(id(1), 0, None), None);
        assert_eq!(Meta::new(id(1), WAV_HEADER_LEN, None), None);
        assert!(Meta::new(id(1), WAV_HEADER_LEN + 1, None).is_some());
    }

    #[test]
    fn meta_length_comes_from_the_size() {
        let size = WAV_HEADER_LEN + 20 * PCM_BYTES_PER_SEC + 31_999;
        let meta = Meta::new(id(7), size, Some(UnixSecs::new(1_700_000_000))).unwrap();
        assert_eq!(meta.id(), id(7));
        assert_eq!(meta.size_bytes(), size);
        assert_eq!(meta.recorded_at(), Some(UnixSecs::new(1_700_000_000)));
        assert_eq!(meta.length_secs(), 20);
    }

    #[test]
    fn meta_pcm_bytes_drop_an_odd_trailing_byte() {
        let meta = Meta::new(id(1), WAV_HEADER_LEN + 3, None).unwrap();
        assert_eq!(meta.pcm_bytes(), 2);
        assert_eq!(meta.length_secs(), 0);
    }

    #[test]
    fn meta_length_at_exact_seconds() {
        let meta = Meta::new(id(1), WAV_HEADER_LEN + PCM_BYTES_PER_SEC, None).unwrap();
        assert_eq!(meta.length_secs(), 1);
    }

    #[test]
    fn a_capture_starts_at_exactly_the_free_start_threshold() {
        assert!(!may_start_capture(P_FREE_START.get() - 1));
        assert!(may_start_capture(P_FREE_START.get()));
    }

    #[test]
    fn a_capture_stops_when_less_than_the_free_stop_threshold_remains() {
        let free = P_FREE_START.get();
        let room = free - P_FREE_STOP.get();
        assert!(!must_stop_for_space(free, 0));
        assert!(!must_stop_for_space(free, room));
        assert!(must_stop_for_space(free, room + 1));
        assert!(must_stop_for_space(free, u64::MAX));
    }

    #[test]
    fn storage_full_is_the_os_error_or_the_file_limit() {
        assert!(is_storage_full(&io::Error::from_raw_os_error(ENOSPC)));
        assert!(is_storage_full(&io::Error::other(FileLimitReached)));
        assert!(!is_storage_full(&io::Error::other("write failed")));
        assert!(!is_storage_full(&io::Error::from_raw_os_error(5)));
    }
}

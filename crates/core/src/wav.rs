// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The canonical 44-byte WAV header and the repair *decision*.
//!
//! Pure functions on bytes and numbers: reading and patching the file is `nota-storage`'s job.
//! A recording of ours is mono 16-bit PCM at `P_SAMPLE_RATE` with exactly this header layout and
//! no other chunk before the data.

use crate::params::P_SAMPLE_RATE;
use crate::recording::{PCM_BYTES_PER_SEC, WAV_HEADER_LEN};

/// Offset of the RIFF size field (`36 + data_len`).
pub const RIFF_SIZE_OFFSET: u64 = 4;
/// Offset of the data size field.
pub const DATA_SIZE_OFFSET: u64 = 40;
/// Bytes after the RIFF size field that are not audio: the rest of the header.
const RIFF_OVERHEAD: u32 = 36;
/// The largest data length a header can hold: the RIFF size (`36 + data_len`) must fit 32 bits,
/// and whole samples are 2 bytes. A file is far below it on a FAT card (`0xFFF0_0000` ends a
/// capture earlier).
pub const MAX_DATA_LEN: u32 = (u32::MAX - RIFF_OVERHEAD) & !1;

const PCM: u16 = 1;
const CHANNELS: u16 = 1;
const BITS: u16 = 16;
const BLOCK_ALIGN: u16 = 2;
const FMT_SIZE: u32 = 16;

/// The 44 header bytes for `data_len` bytes of audio. A length above [`MAX_DATA_LEN`] or with an
/// odd byte is brought down to the largest whole-sample length that fits, so the result is
/// always a header a player accepts.
pub fn encode_header(data_len: u32) -> [u8; 44] {
    let data_len = data_len.min(MAX_DATA_LEN) & !1;
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(RIFF_OVERHEAD + data_len).to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&FMT_SIZE.to_le_bytes());
    h[20..22].copy_from_slice(&PCM.to_le_bytes());
    h[22..24].copy_from_slice(&CHANNELS.to_le_bytes());
    h[24..28].copy_from_slice(&P_SAMPLE_RATE.get().to_le_bytes());
    h[28..32].copy_from_slice(&(PCM_BYTES_PER_SEC as u32).to_le_bytes());
    h[32..34].copy_from_slice(&BLOCK_ALIGN.to_le_bytes());
    h[34..36].copy_from_slice(&BITS.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_len.to_le_bytes());
    h
}

/// The two length fields as `(offset, bytes)` for a patch in place: the only bytes a repair writes.
pub fn length_fields(data_len: u32) -> [(u64, [u8; 4]); 2] {
    let h = encode_header(data_len);
    [
        (RIFF_SIZE_OFFSET, [h[4], h[5], h[6], h[7]]),
        (DATA_SIZE_OFFSET, [h[40], h[41], h[42], h[43]]),
    ]
}

/// What a header with the canonical layout says (fields as stored, nothing judged).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavInfo {
    pub format_tag: u16,
    pub channels: u16,
    pub sample_rate: u32,
    pub byte_rate: u32,
    pub block_align: u16,
    pub bits_per_sample: u16,
    pub riff_size: u32,
    pub data_len: u32,
}

impl WavInfo {
    /// The format of our recordings: PCM, mono, `P_SAMPLE_RATE`, 16-bit, consistent derived fields.
    pub fn is_supported_format(&self) -> bool {
        self.format_tag == PCM
            && self.channels == CHANNELS
            && self.sample_rate == P_SAMPLE_RATE.get()
            && self.bits_per_sample == BITS
            && self.block_align == BLOCK_ALIGN
            && u64::from(self.byte_rate) == PCM_BYTES_PER_SEC
    }

    /// Whether the RIFF size agrees with the data size.
    pub fn is_self_consistent(&self) -> bool {
        self.riff_size.checked_sub(RIFF_OVERHEAD) == Some(self.data_len)
    }
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Reads a header from the first bytes of a file. `None` if there are fewer than 44 bytes or the
/// layout is not the canonical one (`RIFF`, `WAVE`, `fmt ` with size 16, `data` right after):
/// such a file is not one of ours. A canonical layout with another format is returned as it is;
/// [`WavInfo::is_supported_format`] tells.
pub fn parse_header(bytes: &[u8]) -> Option<WavInfo> {
    if bytes.len() < WAV_HEADER_LEN as usize {
        return None;
    }
    let layout_ok = &bytes[0..4] == b"RIFF"
        && &bytes[8..12] == b"WAVE"
        && &bytes[12..16] == b"fmt "
        && u32_at(bytes, 16) == FMT_SIZE
        && &bytes[36..40] == b"data";
    layout_ok.then(|| WavInfo {
        format_tag: u16_at(bytes, 20),
        channels: u16_at(bytes, 22),
        sample_rate: u32_at(bytes, 24),
        byte_rate: u32_at(bytes, 28),
        block_align: u16_at(bytes, 32),
        bits_per_sample: u16_at(bytes, 34),
        riff_size: u32_at(bytes, 4),
        data_len: u32_at(bytes, 40),
    })
}

/// What to do with a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// Not ours or nothing to play: never touched.
    Ignore,
    /// The header already describes the file.
    Ok,
    /// Rewrite both length fields for `data_len` bytes of audio (see [`length_fields`]).
    Patch { data_len: u32 },
    /// A WAV of another format: left alone; playback says it cannot be played.
    Unsupported,
}

/// The audio bytes a file of `file_len` bytes holds: after the header, whole samples only,
/// at most what a header can state.
pub fn actual_data_len(file_len: u64) -> u32 {
    let audio = file_len.saturating_sub(WAV_HEADER_LEN) & !1;
    u32::try_from(audio.min(u64::from(MAX_DATA_LEN))).unwrap_or(MAX_DATA_LEN)
}

/// The repair decision for a file of `file_len` bytes whose first bytes parsed to `header`.
/// Recovery never deletes or shortens audio beyond an odd trailing byte, and only the two length
/// fields are ever rewritten.
pub fn repair_plan(header: Option<WavInfo>, file_len: u64) -> Plan {
    let Some(info) = header else {
        return Plan::Ignore;
    };
    if file_len < WAV_HEADER_LEN {
        return Plan::Ignore;
    }
    let actual = actual_data_len(file_len);
    if actual == 0 {
        return Plan::Ignore;
    }
    if !info.is_supported_format() {
        return Plan::Unsupported;
    }
    if info.data_len == actual && info.is_self_consistent() {
        Plan::Ok
    } else {
        Plan::Patch { data_len: actual }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// The header of a 1 s recording written out by hand, independent of the encoder.
    const ONE_SECOND: [u8; 44] = [
        b'R', b'I', b'F', b'F', 0x24, 0x7D, 0x00, 0x00, // 36 + 32000
        b'W', b'A', b'V', b'E', b'f', b'm', b't', b' ', //
        16, 0, 0, 0, // fmt size
        1, 0, // PCM
        1, 0, // mono
        0x80, 0x3E, 0, 0, // 16 000 Hz
        0x00, 0x7D, 0, 0, // 32 000 bytes/s
        2, 0, // block align
        16, 0, // bits
        b'd', b'a', b't', b'a', 0x00, 0x7D, 0x00, 0x00, // 32000
    ];

    fn info(data_len: u32) -> WavInfo {
        parse_header(&encode_header(data_len)).unwrap()
    }

    #[test]
    fn the_header_is_byte_exact() {
        assert_eq!(encode_header(32_000), ONE_SECOND);
    }

    #[test]
    fn an_empty_recording_has_a_valid_header_with_length_zero() {
        let h = encode_header(0);
        assert_eq!(&h[4..8], &36u32.to_le_bytes());
        assert_eq!(&h[40..44], &0u32.to_le_bytes());
        assert_eq!(parse_header(&h), Some(info(0)));
    }

    #[test]
    fn encode_brings_an_unfit_length_to_a_valid_header() {
        assert_eq!(encode_header(1_001), encode_header(1_000));
        let max = encode_header(u32::MAX);
        assert_eq!(max, encode_header(MAX_DATA_LEN));
        assert_eq!(&max[4..8], &(u32::MAX - 1).to_le_bytes());
        assert_eq!(MAX_DATA_LEN % 2, 0);
    }

    #[test]
    fn parse_reads_every_field() {
        let got = parse_header(&ONE_SECOND).unwrap();
        assert_eq!(
            got,
            WavInfo {
                format_tag: 1,
                channels: 1,
                sample_rate: 16_000,
                byte_rate: 32_000,
                block_align: 2,
                bits_per_sample: 16,
                riff_size: 32_036,
                data_len: 32_000,
            }
        );
        assert!(got.is_supported_format() && got.is_self_consistent());
    }

    #[test]
    fn parse_ignores_bytes_after_the_header() {
        let mut file = ONE_SECOND.to_vec();
        file.extend_from_slice(&[0xAA; 100]);
        assert_eq!(parse_header(&file), parse_header(&ONE_SECOND));
    }

    #[test]
    fn parse_rejects_every_layout_that_is_not_ours() {
        for cut in 0..44 {
            assert_eq!(parse_header(&ONE_SECOND[..cut]), None, "{cut} bytes");
        }
        for (name, at, bytes) in [
            ("RIFF", 0usize, &b"RIFX"[..]),
            ("WAVE", 8, b"WAVX"),
            ("fmt ", 12, b"fmt\0"),
            ("fmt size 18", 16, &[18, 0, 0, 0]),
            ("fmt size 0", 16, &[0, 0, 0, 0]),
            ("data", 36, b"LIST"),
        ] {
            let mut h = ONE_SECOND;
            h[at..at + bytes.len()].copy_from_slice(bytes);
            assert_eq!(parse_header(&h), None, "{name}");
        }
        assert_eq!(parse_header(&[0; 44]), None);
    }

    #[test]
    fn every_other_format_parses_but_is_not_supported() {
        for (name, at, bytes) in [
            ("float", 20usize, &[3u8, 0][..]),
            ("stereo", 22, &[2, 0]),
            ("8 kHz", 24, &8_000u32.to_le_bytes()),
            ("44.1 kHz", 24, &44_100u32.to_le_bytes()),
            ("byte rate", 28, &[0, 0, 0, 0]),
            ("block align", 32, &[4, 0]),
            ("8-bit", 34, &[8, 0]),
            ("24-bit", 34, &[24, 0]),
        ] {
            let mut h = ONE_SECOND;
            h[at..at + bytes.len()].copy_from_slice(bytes);
            let got = parse_header(&h).unwrap_or_else(|| panic!("{name} parses"));
            assert!(!got.is_supported_format(), "{name}");
        }
    }

    #[test]
    fn the_riff_size_must_agree_with_the_data_size() {
        let mut h = ONE_SECOND;
        h[4..8].copy_from_slice(&0u32.to_le_bytes());
        assert!(!parse_header(&h).unwrap().is_self_consistent());
        h[4..8].copy_from_slice(&35u32.to_le_bytes());
        assert!(!parse_header(&h).unwrap().is_self_consistent());
    }

    #[test]
    fn length_fields_are_the_two_fields_of_the_header() {
        let h = encode_header(32_000);
        for (offset, bytes) in length_fields(32_000) {
            let at = usize::try_from(offset).unwrap();
            assert_eq!(h[at..at + 4], bytes);
        }
        let [(a, riff), (b, data)] = length_fields(6);
        assert_eq!((a, u32::from_le_bytes(riff)), (4, 42));
        assert_eq!((b, u32::from_le_bytes(data)), (40, 6));
    }

    #[test]
    fn plan_ignores_files_that_are_not_ours() {
        assert_eq!(repair_plan(None, 1_000_000), Plan::Ignore);
        assert_eq!(repair_plan(None, 0), Plan::Ignore);
        assert_eq!(repair_plan(Some(info(100)), 43), Plan::Ignore);
        assert_eq!(repair_plan(Some(info(100)), 0), Plan::Ignore);
    }

    #[test]
    fn plan_ignores_a_file_with_nothing_to_play() {
        assert_eq!(repair_plan(Some(info(0)), 44), Plan::Ignore);
        assert_eq!(repair_plan(Some(info(500)), 44), Plan::Ignore);
        assert_eq!(repair_plan(Some(info(0)), 45), Plan::Ignore, "one odd byte");
    }

    #[test]
    fn plan_accepts_a_header_that_matches() {
        assert_eq!(repair_plan(Some(info(32_000)), 32_044), Plan::Ok);
        assert_eq!(repair_plan(Some(info(2)), 46), Plan::Ok);
    }

    #[test]
    fn plan_accepts_a_header_whose_file_has_an_odd_trailing_byte() {
        assert_eq!(repair_plan(Some(info(32_000)), 32_045), Plan::Ok);
    }

    #[test]
    fn plan_patches_a_header_that_is_ahead_of_the_file() {
        assert_eq!(
            repair_plan(Some(info(0)), 44 + 10_000),
            Plan::Patch { data_len: 10_000 },
            "header written at creation, never checkpointed"
        );
        assert_eq!(
            repair_plan(Some(info(64_000)), 44 + 31_999),
            Plan::Patch { data_len: 31_998 },
            "the cut left an odd byte, which is dropped"
        );
    }

    #[test]
    fn plan_patches_a_header_that_is_behind_the_file() {
        assert_eq!(
            repair_plan(Some(info(32_000)), 44 + 96_000),
            Plan::Patch { data_len: 96_000 }
        );
    }

    #[test]
    fn plan_patches_when_only_the_riff_size_is_wrong() {
        let mut header = info(32_000);
        header.riff_size = 0;
        assert_eq!(
            repair_plan(Some(header), 32_044),
            Plan::Patch { data_len: 32_000 }
        );
    }

    #[test]
    fn plan_never_patches_another_format() {
        let mut stereo = info(32_000);
        stereo.channels = 2;
        assert_eq!(repair_plan(Some(stereo), 32_044), Plan::Unsupported);
        assert_eq!(repair_plan(Some(stereo), 99_999), Plan::Unsupported);
        assert_eq!(repair_plan(Some(stereo), 44), Plan::Ignore);
    }

    #[test]
    fn plan_clamps_to_what_a_header_can_hold() {
        let huge = 6_000_000_000u64;
        assert_eq!(
            repair_plan(Some(info(0)), huge),
            Plan::Patch {
                data_len: MAX_DATA_LEN
            }
        );
        assert_eq!(actual_data_len(WAV_HEADER_LEN + 7), 6);
        assert_eq!(actual_data_len(10), 0);
    }

    #[test]
    fn a_patched_header_is_the_encoded_header() {
        let Plan::Patch { data_len } = repair_plan(Some(info(0)), 44 + 12_346) else {
            panic!("expected a patch");
        };
        assert_eq!(data_len, 12_346);
        assert_eq!(
            repair_plan(parse_header(&encode_header(data_len)), 44 + 12_346),
            Plan::Ok
        );
    }

    /// A recording whose last checkpoint wrote `checkpoint` bytes into the header and
    /// whose file was cut at every possible length keeps every whole sample that reached the card.
    #[test]
    fn every_cut_point_of_a_recording_keeps_all_whole_samples() {
        let total = 400u32;
        for checkpoint in [0u32, 100, 400] {
            let mut file = encode_header(checkpoint).to_vec();
            file.extend((0..total).map(|i| i as u8));
            for cut in 0..=file.len() {
                let bytes = &file[..cut];
                match repair_plan(parse_header(bytes), cut as u64) {
                    Plan::Ignore => assert!(cut < 46, "cut {cut} lost audio"),
                    Plan::Ok => assert_eq!(u64::from(checkpoint), (cut as u64 - 44) & !1),
                    Plan::Patch { data_len } => {
                        assert_eq!(u64::from(data_len), (cut as u64 - 44) & !1, "cut {cut}")
                    }
                    Plan::Unsupported => panic!("our format reported as unsupported"),
                }
            }
        }
    }

    fn arbitrary_info() -> impl Strategy<Value = WavInfo> {
        (
            prop_oneof![Just(1u16), any::<u16>()],
            prop_oneof![Just(1u16), any::<u16>()],
            prop_oneof![Just(16_000u32), any::<u32>()],
            prop_oneof![Just(32_000u32), any::<u32>()],
            prop_oneof![Just(2u16), any::<u16>()],
            prop_oneof![Just(16u16), any::<u16>()],
            any::<u32>(),
            any::<u32>(),
        )
            .prop_map(|(f, c, r, br, ba, b, riff, data)| WavInfo {
                format_tag: f,
                channels: c,
                sample_rate: r,
                byte_rate: br,
                block_align: ba,
                bits_per_sample: b,
                riff_size: riff,
                data_len: data,
            })
    }

    proptest! {
        #[test]
        fn a_plan_never_reaches_beyond_the_file_or_loses_a_whole_sample(
            header in proptest::option::of(arbitrary_info()),
            file_len in prop_oneof![0u64..200, 0u64..100_000, 0u64..(1u64 << 33)],
        ) {
            let audio = file_len.saturating_sub(WAV_HEADER_LEN);
            match repair_plan(header, file_len) {
                Plan::Patch { data_len } => {
                    prop_assert!(u64::from(data_len) <= audio);
                    prop_assert_eq!(data_len % 2, 0);
                    prop_assert!(u64::from(data_len) + 2 > audio.min(u64::from(MAX_DATA_LEN)));
                    prop_assert!(data_len > 0);
                }
                Plan::Ok => {
                    let h = header.unwrap();
                    prop_assert!(u64::from(h.data_len) <= audio);
                    prop_assert_eq!(h.data_len % 2, 0);
                    prop_assert!(u64::from(h.data_len) + 2 > audio.min(u64::from(MAX_DATA_LEN)));
                    prop_assert!(h.is_self_consistent() && h.is_supported_format());
                }
                Plan::Ignore | Plan::Unsupported => {}
            }
        }

        #[test]
        fn a_patch_is_applied_once(
            header in arbitrary_info(),
            file_len in 0u64..(1u64 << 33),
        ) {
            if let Plan::Patch { data_len } = repair_plan(Some(header), file_len) {
                let patched = parse_header(&encode_header(data_len));
                prop_assert_eq!(repair_plan(patched, file_len), Plan::Ok);
            }
        }

        #[test]
        fn encode_then_parse_gives_the_length_back(data_len in any::<u32>()) {
            let got = parse_header(&encode_header(data_len)).unwrap();
            prop_assert_eq!(got.data_len, data_len.min(MAX_DATA_LEN) & !1);
            prop_assert!(got.is_supported_format() && got.is_self_consistent());
        }

        #[test]
        fn parse_never_panics_on_any_bytes(bytes in proptest::collection::vec(any::<u8>(), 0..120)) {
            let _ = parse_header(&bytes);
        }
    }
}

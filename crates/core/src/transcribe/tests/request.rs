// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The request: the multipart body byte for byte, the parts of a long memo, the quiet-frame
//! search and the sample encoders.

use proptest::prelude::*;

use crate::params::{TxFormat, P_TX_UPLOAD_MAX};
use crate::transcribe::request::{
    authorization, bytes_per_sample, encode, memo_percent, part_header, progress_due, sent_len,
    BodyStream, Boundary, KeyCheck, PartRange, PartSource, QuietFinder, Request, SourceFailed,
};

/// Bytes per second of the capture format, written out here so the tests do not share code with
/// the module under test.
const BYTES_PER_SEC: u32 = 32_000;
const FRAME: u32 = 3_200;
const WINDOW: u32 = 15 * BYTES_PER_SEC;
/// `K_TX_PART` of 16-bit audio, written out like the rest (2 minutes since).
const PART: u32 = 120 * BYTES_PER_SEC;

const ALL: [TxFormat; 3] = [TxFormat::Pcm16, TxFormat::Pcm8, TxFormat::MuLaw];

fn boundary() -> Boundary {
    Boundary::from_random(0x0123_4567_89ab_cdef)
}

fn range(start: u32, len: u32) -> PartRange {
    PartRange::new(start, len).expect("valid range")
}

fn request(format: TxFormat, part: PartRange) -> Request {
    Request::new("gpt-transcribe", "R0000123.WAV", format, part, boundary())
}

// --- The body, byte for byte ---------------------------------------------------------------

/// The 44 bytes of one second of 16-bit audio, written out by hand.
const HEADER_PCM16: [u8; 44] = [
    b'R', b'I', b'F', b'F', 0x24, 0x7D, 0, 0, b'W', b'A', b'V', b'E', b'f', b'm', b't', b' ', 16,
    0, 0, 0, 1, 0, 1, 0, 0x80, 0x3E, 0, 0, 0x00, 0x7D, 0, 0, 2, 0, 16, 0, b'd', b'a', b't', b'a',
    0x00, 0x7D, 0, 0,
];
/// One second of 8-bit audio: 16 000 data bytes, 16 000 bytes per second, block align 1.
const HEADER_PCM8: [u8; 44] = [
    b'R', b'I', b'F', b'F', 0xA4, 0x3E, 0, 0, b'W', b'A', b'V', b'E', b'f', b'm', b't', b' ', 16,
    0, 0, 0, 1, 0, 1, 0, 0x80, 0x3E, 0, 0, 0x80, 0x3E, 0, 0, 1, 0, 8, 0, b'd', b'a', b't', b'a',
    0x80, 0x3E, 0, 0,
];
/// The same with the µ-law format tag.
const HEADER_MULAW: [u8; 44] = [
    b'R', b'I', b'F', b'F', 0xA4, 0x3E, 0, 0, b'W', b'A', b'V', b'E', b'f', b'm', b't', b' ', 16,
    0, 0, 0, 7, 0, 1, 0, 0x80, 0x3E, 0, 0, 0x80, 0x3E, 0, 0, 1, 0, 8, 0, b'd', b'a', b't', b'a',
    0x80, 0x3E, 0, 0,
];

const MODEL_FIELD: &str = "--microNOTA-0123456789abcdef\r\n\
Content-Disposition: form-data; name=\"model\"\r\n\r\ngpt-transcribe\r\n";
const FORMAT_FIELD: &str = "--microNOTA-0123456789abcdef\r\n\
Content-Disposition: form-data; name=\"response_format\"\r\n\r\ntext\r\n";
const FILE_FIELD: &str = "--microNOTA-0123456789abcdef\r\n\
Content-Disposition: form-data; name=\"file\"; filename=\"R0000123.WAV\"\r\n\
Content-Type: audio/wav\r\n\r\n";
const TAIL: &str = "\r\n--microNOTA-0123456789abcdef--\r\n";

fn golden(fields: &[&str], header: &[u8; 44]) -> Vec<u8> {
    let mut head = fields.concat().into_bytes();
    head.extend_from_slice(header);
    head
}

#[test]
fn the_body_without_response_format_is_byte_exact() {
    let multipart = request(TxFormat::Pcm16, range(0, BYTES_PER_SEC)).multipart();
    assert_eq!(
        multipart.head(),
        golden(&[MODEL_FIELD, FILE_FIELD], &HEADER_PCM16)
    );
    assert_eq!(multipart.tail(), TAIL.as_bytes());
    assert_eq!(multipart.audio_len(), BYTES_PER_SEC);
}

#[test]
fn the_body_with_response_format_is_byte_exact() {
    let multipart = request(TxFormat::Pcm16, range(64_000, BYTES_PER_SEC))
        .with_response_format("text")
        .multipart();
    assert_eq!(
        multipart.head(),
        golden(&[MODEL_FIELD, FORMAT_FIELD, FILE_FIELD], &HEADER_PCM16)
    );
    assert_eq!(multipart.tail(), TAIL.as_bytes());
}

const KEYWORD_HAUS: &str = "--microNOTA-0123456789abcdef\r\n\
Content-Disposition: form-data; name=\"keywords[]\"\r\n\r\nHaus\r\n";
const KEYWORD_KUECHE: &str = "--microNOTA-0123456789abcdef\r\n\
Content-Disposition: form-data; name=\"keywords[]\"\r\n\r\nK\u{fc}cheUmbau\r\n";

#[test]
fn each_hint_is_a_keywords_field_before_the_file_and_none_changes_nothing() {
    let multipart = request(TxFormat::Pcm16, range(0, BYTES_PER_SEC))
        .with_response_format("text")
        .with_keywords(&["Haus", "<K\u{fc}che\r\nUmbau>"])
        .multipart();
    assert_eq!(
        multipart.head(),
        golden(
            &[
                MODEL_FIELD,
                FORMAT_FIELD,
                KEYWORD_HAUS,
                KEYWORD_KUECHE,
                FILE_FIELD
            ],
            &HEADER_PCM16
        )
    );
    let none: [&str; 0] = [];
    let unchanged = request(TxFormat::Pcm16, range(0, BYTES_PER_SEC)).with_keywords(&none);
    assert_eq!(
        unchanged.multipart().head(),
        golden(&[MODEL_FIELD, FILE_FIELD], &HEADER_PCM16)
    );
}

#[test]
fn the_upload_carries_the_product_the_vocabulary_and_the_projects_in_that_order() {
    // the bytes of the request, not the list
    let names = crate::organise::request::hints(&["Vikunja", "E-Ink"], &["microNOTA"]);
    let multipart = request(TxFormat::Pcm16, range(0, BYTES_PER_SEC))
        .with_keywords(&names)
        .multipart();
    let head = String::from_utf8_lossy(multipart.head()).into_owned();
    let sent: Vec<&str> = head
        .split("name=\"keywords[]\"\r\n\r\n")
        .skip(1)
        .filter_map(|part| part.split("\r\n").next())
        .collect();
    assert_eq!(sent, ["microNOTA", "Nota", "Vikunja", "E-Ink"]);
}

#[test]
fn hints_cannot_start_a_boundary_line_or_empty_a_field() {
    let multipart = request(TxFormat::Pcm16, range(0, BYTES_PER_SEC))
        .with_keywords(&["a\r\n--microNOTA-0123456789abcdef", "<>", "Haus"])
        .multipart();
    let head = String::from_utf8_lossy(multipart.head()).into_owned();
    assert_eq!(head.matches("name=\"keywords[]\"").count(), 2);
    assert_eq!(head.matches("\r\n--microNOTA-0123456789abcdef").count(), 3);
    assert_eq!(
        multipart.content_length(),
        multipart.head().len() as u64
            + u64::from(multipart.audio_len())
            + multipart.tail().len() as u64
    );
}

#[test]
fn the_eight_bit_parts_have_their_own_header_and_half_the_bytes() {
    for (format, header) in [
        (TxFormat::Pcm8, HEADER_PCM8),
        (TxFormat::MuLaw, HEADER_MULAW),
    ] {
        let multipart = request(format, range(0, BYTES_PER_SEC)).multipart();
        assert_eq!(
            multipart.head(),
            golden(&[MODEL_FIELD, FILE_FIELD], &header)
        );
        assert_eq!(multipart.audio_len(), BYTES_PER_SEC / 2, "{format:?}");
    }
}

#[test]
fn the_content_type_names_the_boundary() {
    assert_eq!(
        request(TxFormat::Pcm16, range(0, 2)).content_type(),
        "multipart/form-data; boundary=microNOTA-0123456789abcdef"
    );
}

#[test]
fn the_service_detects_the_language_so_none_is_sent() {
    for response_format in [None, Some("text")] {
        let mut req = request(TxFormat::Pcm16, range(0, 3_200));
        if let Some(value) = response_format {
            req = req.with_response_format(value);
        }
        let head = String::from_utf8_lossy(req.multipart().head()).into_owned();
        for name in ["language", "prompt", "keywords", "languages", "temperature"] {
            assert!(
                !head.contains(&format!("name=\"{name}\"")),
                "{name} in {response_format:?}"
            );
        }
        assert_eq!(
            head.matches("Content-Disposition").count(),
            2 + response_format.iter().count()
        );
    }
}

#[test]
fn a_name_that_could_break_the_framing_is_made_harmless() {
    let req = Request::new(
        "gpt\r\n--x",
        "a\"b\r\nc.WAV",
        TxFormat::Pcm16,
        range(0, 2),
        boundary(),
    );
    let head = String::from_utf8_lossy(req.multipart().head()).into_owned();
    assert!(head.contains("\r\n\r\ngpt__--x\r\n"), "{head}");
    assert!(head.contains("filename=\"a_b__c.WAV\""), "{head}");
    assert_eq!(head.matches("\r\n--microNOTA").count(), 1);
}

#[test]
fn the_boundary_is_sixteen_hex_digits_after_the_name() {
    assert_eq!(boundary().as_str(), "microNOTA-0123456789abcdef");
    assert_eq!(
        Boundary::from_random(0xAB).as_str(),
        "microNOTA-00000000000000ab"
    );
}

#[test]
fn the_key_check_is_a_get_of_the_models_path_with_a_bearer_key() {
    assert_eq!(KeyCheck.path(), "/v1/models");
    assert_eq!(
        request(TxFormat::Pcm16, range(0, 2)).path(),
        "/v1/audio/transcriptions"
    );
    assert_eq!(authorization("sk-test"), "Bearer sk-test");
}

#[test]
fn a_range_is_whole_samples_and_never_empty() {
    assert!(PartRange::new(0, 0).is_none());
    assert!(PartRange::new(1, 2).is_none());
    assert!(PartRange::new(0, 3).is_none());
    assert!(PartRange::new(u32::MAX - 1, 4).is_none());
    let r = range(100, 200);
    assert_eq!((r.start(), r.bytes(), r.end()), (100, 200, 300));
    assert_eq!(r.file_offset(), 144);
}

proptest! {
    /// Head, the encoded samples and tail add up to `Content-Length`, for any range and format.
    #[test]
    fn the_content_length_is_the_length_of_the_whole_body(
        samples in proptest::collection::vec(any::<i16>(), 1..2_000),
        skip in 0usize..500,
        format in proptest::sample::select(ALL.to_vec()),
        with_format in any::<bool>(),
    ) {
        let audio: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let start = (skip.min(samples.len() - 1) * 2) as u32;
        let part = PartRange::new(start, audio.len() as u32 - start).expect("range");
        let mut req = request(format, part);
        if with_format {
            req = req.with_response_format("text");
        }
        let multipart = req.multipart();
        let mut body = multipart.head().to_vec();
        encode(format, &audio[start as usize..], &mut body);
        body.extend_from_slice(multipart.tail());
        prop_assert_eq!(body.len() as u64, multipart.content_length());
        prop_assert_eq!(multipart.audio_len(), sent_len(format, part.bytes()));
    }
}

// --- The headers and the encoders ----------------------------------------------------------

#[test]
fn part_headers_state_the_length_of_the_encoded_audio() {
    for format in ALL {
        let h = part_header(format, 1_000);
        assert_eq!(&h[4..8], &1_036u32.to_le_bytes(), "{format:?}");
        assert_eq!(&h[40..44], &1_000u32.to_le_bytes(), "{format:?}");
    }
    assert_eq!(part_header(TxFormat::Pcm16, 32_000), HEADER_PCM16);
    assert_eq!(part_header(TxFormat::Pcm8, 16_000), HEADER_PCM8);
    assert_eq!(part_header(TxFormat::MuLaw, 16_000), HEADER_MULAW);
}

fn encoded(format: TxFormat, samples: &[i16]) -> Vec<u8> {
    let source: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut out = Vec::new();
    encode(format, &source, &mut out);
    out
}

#[test]
fn sixteen_bit_samples_are_copied() {
    assert_eq!(
        encoded(TxFormat::Pcm16, &[0, 1, -2, i16::MAX, i16::MIN]),
        [0, 0, 1, 0, 0xFE, 0xFF, 0xFF, 0x7F, 0x00, 0x80]
    );
}

#[test]
fn eight_bit_samples_keep_the_upper_byte_unsigned_with_offset_128() {
    let got = encoded(
        TxFormat::Pcm8,
        &[0, 255, 256, -1, -256, -257, i16::MAX, i16::MIN],
    );
    assert_eq!(got, [128, 128, 129, 127, 127, 126, 255, 0]);
}

#[test]
fn mu_law_matches_the_g711_vectors() {
    let got = encoded(
        TxFormat::MuLaw,
        &[
            0,
            -1,
            1,
            8,
            100,
            1_000,
            8_000,
            32_635,
            32_767,
            i16::MIN,
            -1_000,
        ],
    );
    assert_eq!(
        got,
        [0xFF, 0x7F, 0xFF, 0xFE, 0xF2, 0xCE, 0xA0, 0x80, 0x80, 0x00, 0x4E]
    );
}

#[test]
fn a_trailing_odd_byte_is_not_a_sample() {
    for format in ALL {
        let mut out = Vec::new();
        encode(format, &[1, 0, 9], &mut out);
        assert_eq!(out.len() as u32, bytes_per_sample(format), "{format:?}");
    }
}

/// G.711 µ-law decoder as in the standard, independent of the encoder.
fn mulaw_decode(code: u8) -> i32 {
    let code = !code;
    let magnitude = ((i32::from(code & 0x0F) << 3) + 0x84) << ((code >> 4) & 7);
    if code & 0x80 != 0 {
        0x84 - magnitude
    } else {
        magnitude - 0x84
    }
}

#[test]
fn mu_law_round_trips_within_its_step_and_is_stable() {
    let mut previous = i32::MIN;
    for sample in i16::MIN..=i16::MAX {
        let code = encoded(TxFormat::MuLaw, &[sample])[0];
        let decoded = mulaw_decode(code);
        let exponent = i32::from((!code >> 4) & 7);
        let step = 1 << (exponent + 3);
        if i32::from(sample).abs() <= 32_635 {
            assert!(
                (decoded - i32::from(sample)).abs() <= step,
                "{sample} -> {decoded}"
            );
        }
        assert!(decoded >= previous, "not monotonic at {sample}");
        previous = decoded;
        let again = encoded(TxFormat::MuLaw, &[decoded.clamp(-32_768, 32_767) as i16])[0];
        // 0 and -0 are the two codes of silence
        assert!(
            again == code || (decoded == 0 && (code | 0x80) == 0xFF),
            "{sample}"
        );
    }
}

// --- Splitting a long memo -----------------------------------------------------------------

/// A sent part with the framing must stay under the service's limit.
fn upload_fits(format: TxFormat, source: u32) -> bool {
    let framing = 600;
    u64::from(sent_len(format, source)) + 44 + framing < P_TX_UPLOAD_MAX.get()
}

#[test]
fn a_memo_up_to_a_part_and_a_window_is_one_part() {
    for format in [TxFormat::Pcm16] {
        for total in [2, 32_000, PART, PART + WINDOW, PART + WINDOW + 2] {
            assert!(PartRange::cut_windows(total, format).is_empty(), "{total}");
            assert_eq!(PartRange::split(total, format, &[]), [range(0, total)]);
        }
    }
    assert!(PartRange::split(0, TxFormat::Pcm16, &[]).is_empty());
    assert!(PartRange::split(1, TxFormat::Pcm16, &[]).is_empty());
}

#[test]
fn the_part_length_follows_the_format() {
    assert_eq!(PartRange::max_source_len(TxFormat::Pcm16), PART);
    assert_eq!(PartRange::max_source_len(TxFormat::Pcm8), 2 * PART);
    assert_eq!(PartRange::max_source_len(TxFormat::MuLaw), 2 * PART);
}

#[test]
fn a_sixty_minute_memo_is_fifteen_parts_of_four_minutes_with_fourteen_windows_around_the_marks() {
    // µ-law, the format of every part (K_TX_FORMAT): a part holds 4 minutes of the recording, 3.84 MB
    let total = 3_600 * BYTES_PER_SEC;
    let windows = PartRange::cut_windows(total, TxFormat::MuLaw);
    assert_eq!(windows.len(), 14);
    for (i, window) in windows.iter().enumerate() {
        let mark = 2 * PART * (i as u32 + 1);
        assert_eq!(
            (window.start(), window.end()),
            (mark - WINDOW, mark + WINDOW)
        );
    }
    let cuts: Vec<u32> = windows.iter().map(|w| w.start() + 6_400).collect();
    let parts = PartRange::split(total, TxFormat::MuLaw, &cuts);
    assert_eq!(parts.len(), 15);
    assert_eq!(parts[0], range(0, cuts[0]));
    assert_eq!(parts[14], range(cuts[13], total - cuts[13]));
    let longest = parts.iter().map(|p| p.bytes()).max().expect("parts");
    assert!(
        longest <= 2 * PART + 2 * WINDOW,
        "a part is at most 4 min 30 s of the recording ({longest} B of µ-law)"
    );
    assert!(
        u64::from(longest / 2) < 5_000_000,
        "under 5 MB on the wire (one byte a sample): {longest} B captured"
    );
}

#[test]
fn a_46_minute_memo_is_twelve_parts() {
    // a field memo of 2 777 s that never got through was five parts of 20 minutes of µ-law
    let total = 2_777 * BYTES_PER_SEC;
    let parts = PartRange::split(total, TxFormat::MuLaw, &[]);
    assert_eq!(parts.len(), 12);
}

#[test]
fn a_cut_that_is_missing_or_outside_its_window_goes_to_the_mark() {
    let part = 2 * PART;
    let total = 9 * 60 * BYTES_PER_SEC;
    let windows = PartRange::cut_windows(total, TxFormat::MuLaw);
    assert_eq!(windows.len(), 2);
    let marks = [part, 2 * part];
    for bad in [
        vec![],
        vec![0, 0],
        vec![windows[0].start() + 1, 7],
        vec![windows[0].end() - FRAME + 2, windows[1].end()],
        vec![u32::MAX, u32::MAX],
    ] {
        let parts = PartRange::split(total, TxFormat::MuLaw, &bad);
        let ends: Vec<u32> = parts.iter().map(|p| p.end()).collect();
        assert_eq!(ends, [marks[0], marks[1], total], "{bad:?}");
    }
    let one = [windows[0].start() + 3_200, 0];
    let ends: Vec<u32> = PartRange::split(total, TxFormat::MuLaw, &one)
        .iter()
        .map(|p| p.end())
        .collect();
    assert_eq!(ends, [windows[0].start() + 3_200, marks[1], total]);
}

#[test]
fn the_last_part_is_at_least_one_frame() {
    let first_split = PART + WINDOW + FRAME;
    let windows = PartRange::cut_windows(first_split, TxFormat::Pcm16);
    assert_eq!(windows.len(), 1);
    let parts = PartRange::split(first_split, TxFormat::Pcm16, &[windows[0].end() - FRAME]);
    assert_eq!(parts[1].bytes(), 2 * FRAME);
}

#[test]
fn compressed_formats_halve_the_number_of_parts() {
    let total = 60 * 60 * BYTES_PER_SEC;
    assert_eq!(PartRange::split(total, TxFormat::Pcm16, &[]).len(), 30);
    assert_eq!(PartRange::split(total, TxFormat::Pcm8, &[]).len(), 15);
    assert_eq!(PartRange::split(total, TxFormat::MuLaw, &[]).len(), 15);
}

#[test]
fn a_cut_near_the_top_of_u32_is_unusable_and_the_middle_of_its_window_is_used() {
    let total = 154_083_200;
    let windows = PartRange::cut_windows(total, TxFormat::Pcm16);
    let parts = PartRange::split(total, TxFormat::Pcm16, &[4_294_964_708]);
    assert_eq!(parts.len(), windows.len() + 1);
    assert_eq!(parts.last().map(|p| p.end()), Some(total));
}

proptest! {
    #[test]
    fn the_parts_cover_the_audio_exactly_once_and_cut_inside_their_windows(
        total in prop_oneof![0u32..2_000_000, 0u32..100_000_000, any::<u32>()],
        format in proptest::sample::select(ALL.to_vec()),
        cuts in proptest::collection::vec(any::<u32>(), 0..8),
        aim_inside in any::<bool>(),
    ) {
        let windows = PartRange::cut_windows(total, format);
        let cuts: Vec<u32> = if aim_inside {
            windows.iter().zip(cuts.iter().cycle()).map(|(w, c)| w.start() + (c % (2 * WINDOW - FRAME)) / 2 * 2).collect()
        } else {
            cuts
        };
        let parts = PartRange::split(total, format, &cuts);
        let whole = total & !1;
        if whole == 0 {
            prop_assert!(parts.is_empty());
            return Ok(());
        }
        prop_assert_eq!(parts.len(), windows.len() + 1);
        let mut next = 0;
        for part in &parts {
            prop_assert_eq!(part.start(), next);
            prop_assert!(part.start() % 2 == 0 && part.bytes() % 2 == 0 && part.bytes() > 0);
            prop_assert!(
                u64::from(part.bytes())
                    <= u64::from(PartRange::max_source_len(format)) + 2 * u64::from(WINDOW),
                "part of {} bytes", part.bytes()
            );
            prop_assert!(upload_fits(format, part.bytes()));
            next = part.end();
        }
        prop_assert_eq!(next, whole);
        for (part, window) in parts.iter().zip(&windows) {
            prop_assert!(part.end() >= window.start() && part.end() + FRAME <= window.end());
        }
        if parts.len() > 1 {
            prop_assert!(parts[parts.len() - 1].bytes() >= FRAME);
        }
    }
}

// --- The quietest frame --------------------------------------------------------------------

fn bytes_of(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

/// The search in one piece, written the plain way.
fn quietest_reference(window: PartRange, audio: &[u8]) -> u32 {
    let middle = window.start() + window.bytes() / 2;
    let mut best: Option<(u64, u32, u32)> = None;
    let data = &audio[..audio.len().min(window.bytes() as usize)];
    for (i, frame) in data.chunks_exact(FRAME as usize).enumerate() {
        let sum: u64 = frame
            .chunks_exact(2)
            .map(|p| u64::from(i16::from_le_bytes([p[0], p[1]]).unsigned_abs()))
            .sum();
        let start = window.start() + i as u32 * FRAME;
        let key = (sum, start.abs_diff(middle), start);
        if best.is_none_or(|b| (key.0, key.1) < (b.0, b.1)) {
            best = Some(key);
        }
    }
    best.map_or(middle, |b| b.2)
}

fn find(window: PartRange, audio: &[u8], piece: usize) -> u32 {
    let mut finder = QuietFinder::new(window);
    for chunk in audio.chunks(piece) {
        finder.push(chunk);
    }
    finder.finish()
}

#[test]
fn the_quietest_frame_is_the_one_with_the_smallest_sum_of_absolute_samples() {
    let window = range(6_400, 5 * FRAME);
    let loud = vec![1_000i16; FRAME as usize / 2];
    let mut quiet = vec![-3i16; FRAME as usize / 2];
    quiet[7] = 40;
    let mut samples = Vec::new();
    for frame in [&loud, &loud, &quiet, &loud, &loud] {
        samples.extend_from_slice(frame);
    }
    let audio = bytes_of(&samples);
    assert_eq!(find(window, &audio, 8_192), 6_400 + 2 * FRAME);
    assert_eq!(find(window, &audio, 1), 6_400 + 2 * FRAME);
}

#[test]
fn silence_everywhere_cuts_nearest_to_the_middle() {
    let window = range(0, 9 * FRAME);
    let audio = vec![0u8; 9 * FRAME as usize];
    assert_eq!(find(window, &audio, 4_096), 4 * FRAME);
}

#[test]
fn without_a_whole_frame_the_cut_is_the_middle_of_the_window() {
    let window = range(1_000_000, 960_000);
    assert_eq!(QuietFinder::new(window).finish(), 1_480_000);
    assert_eq!(find(window, &vec![5u8; 3_000], 1_000), 1_480_000);
}

#[test]
fn bytes_past_the_window_are_ignored() {
    let window = range(0, 2 * FRAME);
    let mut samples = vec![500i16; FRAME as usize];
    samples.extend(vec![0i16; FRAME as usize * 4]);
    assert_eq!(find(window, &bytes_of(&samples), 4_000), FRAME);
}

proptest! {
    #[test]
    fn the_search_does_not_depend_on_how_the_card_delivers_the_bytes(
        samples in proptest::collection::vec(prop_oneof![Just(0i16), -3i16..3, any::<i16>()], 0..9_000),
        start_frames in 0u32..50,
        len_extra in 0u32..3_000,
        piece in 1usize..9_000,
    ) {
        let window = PartRange::new(start_frames * FRAME, 4 * FRAME + len_extra / 2 * 2).expect("window");
        let audio = bytes_of(&samples);
        prop_assert_eq!(find(window, &audio, piece), quietest_reference(window, &audio));
    }
}

// --- Streaming the body --------------------------------------------------------------------

/// Hands out `data` in pieces whose sizes cycle through `sizes`.
struct Cards {
    data: Vec<u8>,
    sizes: Vec<usize>,
    at: usize,
    calls: usize,
    rewinds: usize,
    fail_at_call: Option<usize>,
}

impl Cards {
    fn new(data: Vec<u8>, sizes: &[usize]) -> Cards {
        Cards {
            data,
            sizes: sizes.to_vec(),
            at: 0,
            calls: 0,
            rewinds: 0,
            fail_at_call: None,
        }
    }
}

impl PartSource for Cards {
    fn next_piece(&mut self) -> Result<Option<&[u8]>, SourceFailed> {
        self.calls += 1;
        if self.fail_at_call == Some(self.calls) {
            return Err(SourceFailed);
        }
        let size = self.sizes[(self.calls - 1) % self.sizes.len()];
        let end = (self.at + size).min(self.data.len());
        let piece = &self.data[self.at..end];
        self.at = end;
        Ok((!piece.is_empty()).then_some(piece))
    }

    fn rewind(&mut self) -> Result<(), SourceFailed> {
        self.rewinds += 1;
        self.at = 0;
        self.calls = 0;
        Ok(())
    }
}

/// A recording of `len` bytes of distinct-looking samples.
fn audio(len: usize) -> Vec<u8> {
    (0..len / 2)
        .flat_map(|i| ((i as i16).wrapping_mul(37).wrapping_sub(5000)).to_le_bytes())
        .collect()
}

/// Everything the stream hands out, with the size of the biggest piece.
fn drain(stream: &mut BodyStream, source: &mut Cards) -> Result<(Vec<u8>, usize), SourceFailed> {
    let (mut all, mut biggest) = (Vec::new(), 0);
    while let Some(piece) = stream.next(source)? {
        biggest = biggest.max(piece.len());
        all.extend_from_slice(piece);
    }
    Ok((all, biggest))
}

fn expected_body(request: &Request, source: &[u8]) -> Vec<u8> {
    let multipart = request.multipart();
    let mut body = multipart.head().to_vec();
    encode(request.format(), source, &mut body);
    body.extend_from_slice(multipart.tail());
    body
}

#[test]
fn the_stream_is_head_encoded_audio_and_tail_for_every_format() {
    for format in ALL {
        let data = audio(40_000);
        let request = request(format, range(0, 40_000));
        for sizes in [vec![8_192], vec![2], vec![1_000, 6, 8_192, 30]] {
            let mut stream = BodyStream::new(&request);
            let mut cards = Cards::new(data.clone(), &sizes);
            let (body, biggest) = drain(&mut stream, &mut cards).expect("streams");
            assert_eq!(body, expected_body(&request, &data), "{format:?} {sizes:?}");
            assert_eq!(body.len() as u64, stream.content_length());
            assert!(biggest <= 8_192);
        }
    }
}

#[test]
fn the_audio_is_not_touched_while_the_head_goes_out() {
    let request = request(TxFormat::Pcm16, range(0, 2_000));
    let mut stream = BodyStream::new(&request);
    let mut cards = Cards::new(audio(2_000), &[2_000]);
    let first = stream
        .next(&mut cards)
        .expect("head")
        .expect("a piece")
        .to_vec();
    assert_eq!(first, request.multipart().head());
    assert!(!stream.touched());
    assert_eq!(cards.calls, 0);
    assert_eq!(stream.head_len(), first.len() as u64);
}

#[test]
fn a_source_that_does_not_fit_the_request_fails_the_stream() {
    // (what, the request's range, the samples on the card, the piece sizes)
    let cases: [(&str, u32, usize, usize); 4] = [
        ("short", 4_000, 3_000, 1_000),
        ("long", 4_000, 5_000, 1_000),
        ("odd piece", 4_000, 4_000, 999),
        ("oversized piece", 16_388, 16_388, 8_194),
    ];
    for (what, range_len, card_len, piece) in cases {
        let request = request(TxFormat::Pcm16, range(0, range_len));
        let mut cards = Cards::new(audio(card_len), &[piece]);
        let result = drain(&mut BodyStream::new(&request), &mut cards);
        assert_eq!(result.map(|_| ()), Err(SourceFailed), "{what}");
    }
}

#[test]
fn a_failing_source_fails_the_stream() {
    let request = request(TxFormat::Pcm16, range(0, 4_000));
    let mut cards = Cards::new(audio(4_000), &[1_000]);
    cards.fail_at_call = Some(2);
    let result = drain(&mut BodyStream::new(&request), &mut cards);
    assert_eq!(result.map(|_| ()), Err(SourceFailed));
}

#[test]
fn a_restart_gives_the_same_body_again_and_rewinds_a_source_that_was_read() {
    for format in ALL {
        let data = audio(30_000);
        let request = request(format, range(0, 30_000));
        let mut stream = BodyStream::new(&request);
        let mut cards = Cards::new(data.clone(), &[4_096]);
        for _ in 0..3 {
            stream.next(&mut cards).expect("piece");
        }
        assert!(stream.touched());
        stream.restart(&mut cards).expect("restarts");
        assert_eq!(cards.rewinds, 1);
        let (body, _) = drain(&mut stream, &mut cards).expect("streams");
        assert_eq!(body, expected_body(&request, &data), "{format:?}");
    }
}

#[test]
fn a_restart_before_the_audio_does_not_rewind() {
    let request = request(TxFormat::Pcm16, range(0, 2_000));
    let mut stream = BodyStream::new(&request);
    let mut cards = Cards::new(audio(2_000), &[2_000]);
    stream.next(&mut cards).expect("head");
    stream.restart(&mut cards).expect("restarts");
    assert_eq!(cards.rewinds, 0);
    let (body, _) = drain(&mut stream, &mut cards).expect("streams");
    assert_eq!(body, expected_body(&request, &audio(2_000)));
}

proptest! {
    #[test]
    fn any_even_piece_sizes_give_the_same_body(
        samples in 1usize..6_000,
        sizes in proptest::collection::vec(1usize..4_096, 1..6),
        which in 0usize..3,
    ) {
        let format = ALL[which];
        let len = samples * 2;
        let data = audio(len);
        let request = request(format, range(0, len as u32));
        let sizes: Vec<usize> = sizes.iter().map(|n| n * 2).collect();
        let mut stream = BodyStream::new(&request);
        let mut cards = Cards::new(data.clone(), &sizes);
        let (body, biggest) = drain(&mut stream, &mut cards).expect("streams");
        prop_assert_eq!(body, expected_body(&request, &data));
        prop_assert!(biggest <= 8_192);
    }
}

#[test]
fn the_percent_counts_the_bytes_of_the_whole_memo_and_ends_at_100_only_when_all_is_out() {
    // a memo of three parts of 100, 100 and 50 captured bytes
    assert_eq!(memo_percent(0, 100, 0, 1_000, 250), 0);
    assert_eq!(memo_percent(0, 100, 500, 1_000, 250), 20);
    assert_eq!(memo_percent(100, 100, 1_000, 1_000, 250), 80);
    assert_eq!(memo_percent(200, 50, 999, 1_000, 250), 99, "rounded down");
    assert_eq!(memo_percent(200, 50, 1_000, 1_000, 250), 100);
    assert_eq!(
        memo_percent(0, 0, 0, 0, 0),
        0,
        "nothing to send, nothing to say"
    );
    assert_eq!(
        memo_percent(0, 100, 5_000, 1_000, 100),
        100,
        "never above 100"
    );
}

#[test]
fn a_report_is_due_at_the_first_percent_every_step_and_the_end() {
    let mut last = 0;
    let mut reported = Vec::new();
    for percent in 0..=100 {
        if progress_due(last, percent) {
            last = percent;
            reported.push(percent);
        }
    }
    assert_eq!(reported, [1, 11, 21, 31, 41, 51, 61, 71, 81, 91, 100]);
    assert!(!progress_due(100, 100));
    assert!(!progress_due(50, 40), "never backwards");
}

#[test]
fn a_part_is_as_many_seconds_as_its_bytes_hold_rounded_up() {
    let part = |bytes: u32| PartRange::new(0, bytes).expect("a part").seconds();
    let per_second = BYTES_PER_SEC;
    assert_eq!(part(2), 1);
    assert_eq!(part(per_second), 1);
    assert_eq!(part(per_second + 2), 2);
    assert_eq!(part(95 * per_second), 95);
    assert_eq!(part(95 * per_second - 2), 95);
}

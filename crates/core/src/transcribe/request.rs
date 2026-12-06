// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The request to the service: the multipart body around a part of the recording, the parts of a
//! long memo and the smaller sample formats.
//!
//! Everything here is bytes and numbers. The `tx` thread streams [`Multipart::head`], the part's
//! samples read from the card in `K_TX_CHUNK` pieces and run through [`encode`], and
//! [`Multipart::tail`]; it never holds more than one piece of audio. The only fields sent are
//! `model`, the file and, if asked for, `response_format`: the service detects the language
//! itself.
//!
//! `QuietFinder` and `PartRange` split a long memo into parts at quiet moments.

use crate::params::{
    TxFormat, K_TX_CHECK_PATH, K_TX_CHUNK, K_TX_PART, K_TX_PATH, K_TX_PROGRESS_STEP,
    K_TX_SPLIT_WINDOW, P_SAMPLE_RATE,
};
use crate::recording::{PCM_BYTES_PER_SEC, WAV_HEADER_LEN};
use crate::wav::{self, MAX_DATA_LEN};

/// The quiet-frame search looks at frames of this many milliseconds.
const FRAME_MS: u64 = 100;
/// Bytes of one search frame of the capture format.
const FRAME_BYTES: u32 = (PCM_BYTES_PER_SEC * FRAME_MS / 1000) as u32;
/// Bytes of the capture format in `K_TX_SPLIT_WINDOW`.
const WINDOW_BYTES: u32 = (K_TX_SPLIT_WINDOW.get() / 1000 * PCM_BYTES_PER_SEC) as u32;

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_MULAW: u16 = 7;

// --- Sample formats ------------------------------------------------------------------------

/// Bytes one sample takes in a sent part.
pub const fn bytes_per_sample(format: TxFormat) -> u32 {
    match format {
        TxFormat::Pcm16 => 2,
        TxFormat::Pcm8 | TxFormat::MuLaw => 1,
    }
}

/// Bytes of audio a part of `source_len` captured bytes has once encoded.
pub const fn sent_len(format: TxFormat, source_len: u32) -> u32 {
    source_len / 2 * bytes_per_sample(format)
}

/// The 44 header bytes of a part: `data_len` bytes of audio in `format`, mono, `P_SAMPLE_RATE`.
/// 16-bit PCM is the capture header; the 8-bit formats have the same 44-byte layout with the
/// format tag 1 (unsigned samples, offset 128) or 7 (µ-law).
pub fn part_header(format: TxFormat, data_len: u32) -> [u8; 44] {
    let (tag, bits) = match format {
        TxFormat::Pcm16 => return wav::encode_header(data_len),
        TxFormat::Pcm8 => (WAVE_FORMAT_PCM, 8u16),
        TxFormat::MuLaw => (WAVE_FORMAT_MULAW, 8u16),
    };
    let data_len = data_len.min(MAX_DATA_LEN);
    let rate = P_SAMPLE_RATE.get();
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + data_len).to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&tag.to_le_bytes());
    h[22..24].copy_from_slice(&1u16.to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&rate.to_le_bytes());
    h[32..34].copy_from_slice(&1u16.to_le_bytes());
    h[34..36].copy_from_slice(&bits.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_len.to_le_bytes());
    h
}

/// Appends the samples of `source` (little-endian 16-bit, whole samples; a trailing odd byte is
/// ignored) in `format` to `out`. 16-bit is a copy, 8-bit keeps the upper byte and adds 128,
/// µ-law is G.711 (bias 0x84, clip 32 635).
pub fn encode(format: TxFormat, source: &[u8], out: &mut Vec<u8>) {
    let samples = source
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]));
    match format {
        TxFormat::Pcm16 => out.extend_from_slice(&source[..source.len() & !1]),
        TxFormat::Pcm8 => out.extend(samples.map(pcm8)),
        TxFormat::MuLaw => out.extend(samples.map(mulaw)),
    }
}

fn pcm8(sample: i16) -> u8 {
    ((i32::from(sample) >> 8) + 128) as u8
}

fn mulaw(sample: i16) -> u8 {
    const BIAS: i32 = 0x84;
    const CLIP: i32 = 32_635;
    let value = i32::from(sample);
    let (sign, magnitude) = if value < 0 {
        (0x80u8, -value)
    } else {
        (0, value)
    };
    let biased = magnitude.min(CLIP) + BIAS;
    let exponent = (biased >> 7).ilog2() as u8;
    let mantissa = ((biased >> (exponent + 3)) & 0x0F) as u8;
    !(sign | (exponent << 4) | mantissa)
}

// --- Parts of a recording ------------------------------------------------------------------

/// A range of the recording's audio (the data chunk, after the 44-byte header), in captured
/// bytes: whole samples only, never empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartRange {
    start: u32,
    len: u32,
}

impl PartRange {
    /// `None` for an empty range, an odd start or length, or one that reaches past 32 bits.
    pub fn new(start: u32, len: u32) -> Option<PartRange> {
        let fits = start.checked_add(len).is_some();
        (len > 0 && start % 2 == 0 && len % 2 == 0 && fits).then_some(PartRange { start, len })
    }

    pub fn start(&self) -> u32 {
        self.start
    }

    pub fn bytes(&self) -> u32 {
        self.len
    }

    pub fn end(&self) -> u32 {
        self.start + self.len
    }

    /// The part's length in whole seconds of audio, rounded up: what the device assumes the
    /// service was asked to transcribe where it reports no usage.
    pub fn seconds(&self) -> u32 {
        self.len.div_ceil(PCM_BYTES_PER_SEC as u32)
    }

    /// Where the range begins in the `.WAV` file.
    pub fn file_offset(&self) -> u64 {
        WAV_HEADER_LEN + u64::from(self.start)
    }

    /// The most captured bytes one request carries before the cuts are searched:
    /// `K_TX_PART` of 16-bit audio, twice as many bytes for a format with half the bytes per
    /// sample, so the audio sent stays the same size ("`K_TX_PART` doubles").
    pub fn max_source_len(format: TxFormat) -> u32 {
        let base = K_TX_PART.get() / 1000 * PCM_BYTES_PER_SEC;
        u32::try_from(base * 2 / u64::from(bytes_per_sample(format))).unwrap_or(MAX_DATA_LEN)
    }

    /// The windows in which the `tx` thread searches the quietest frame, one per cut, in order
    /// : `K_TX_SPLIT_WINDOW` on each side of every multiple of the part length that
    /// has audio of at least one frame behind its window. No window when `total` fits one part,
    /// so a part is at most two windows over [`PartRange::max_source_len`] (a cut near the early end
    /// of one window, the next near the late end of the next).
    pub fn cut_windows(total: u32, format: TxFormat) -> Vec<PartRange> {
        let part = u64::from(Self::max_source_len(format));
        let total = u64::from(total & !1);
        let reach = u64::from(WINDOW_BYTES) + u64::from(FRAME_BYTES);
        (1u64..)
            .map(|k| k * part)
            .take_while(|mark| mark + reach <= total)
            .filter_map(|mark| {
                let start = u32::try_from(mark - u64::from(WINDOW_BYTES)).ok()?;
                PartRange::new(start, 2 * WINDOW_BYTES)
            })
            .collect()
    }

    /// The parts of a recording of `total` captured bytes. `quiet_cuts[i]` is the cut the
    /// search found in `cut_windows(total, format)[i]` (the start of a quiet frame); a missing
    /// or unusable one is replaced by the middle of its window. The parts follow each other and
    /// cover the audio, a trailing odd byte excepted, exactly once.
    pub fn split(total: u32, format: TxFormat, quiet_cuts: &[u32]) -> Vec<PartRange> {
        let total = total & !1;
        let mut ranges = Vec::new();
        let mut start = 0;
        let windows = Self::cut_windows(total, format);
        let cuts = windows.iter().enumerate().map(|(i, window)| {
            let mark = window.start + WINDOW_BYTES;
            let usable = |cut: &u32| {
                cut % 2 == 0
                    && *cut >= window.start
                    && cut
                        .checked_add(FRAME_BYTES)
                        .is_some_and(|end| end <= window.end())
            };
            quiet_cuts.get(i).copied().filter(usable).unwrap_or(mark)
        });
        for end in cuts.chain([total]) {
            if let Some(range) = PartRange::new(start, end - start) {
                ranges.push(range);
            }
            start = end;
        }
        ranges
    }
}

/// Finds the quietest 100 ms frame of a [`PartRange`] window from the samples as the card gives
/// them, in pieces of any size. A frame is quiet by the sum of its absolute sample
/// values; of equally quiet frames the one nearest to the middle of the window wins.
#[derive(Debug, Clone)]
pub struct QuietFinder {
    window: PartRange,
    seen: u32,
    carry: Option<u8>,
    frame_sum: u64,
    frame_bytes: u32,
    best: Option<(u64, u32, u32)>,
}

impl QuietFinder {
    pub fn new(window: PartRange) -> QuietFinder {
        QuietFinder {
            window,
            seen: 0,
            carry: None,
            frame_sum: 0,
            frame_bytes: 0,
            best: None,
        }
    }

    /// The next bytes of the window, in order. Bytes past the end of the window are ignored.
    pub fn push(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if self.seen >= self.window.len {
                return;
            }
            self.seen += 1;
            let Some(low) = self.carry.take() else {
                self.carry = Some(byte);
                continue;
            };
            let sample = i16::from_le_bytes([low, byte]);
            self.frame_sum += u64::from(sample.unsigned_abs());
            self.frame_bytes += 2;
            if self.frame_bytes == FRAME_BYTES {
                self.close_frame();
            }
        }
    }

    fn close_frame(&mut self) {
        let start = self.window.start + self.seen - FRAME_BYTES;
        let middle = self.window.start + self.window.len / 2;
        let distance = start.abs_diff(middle);
        let candidate = (self.frame_sum, distance, start);
        if self
            .best
            .is_none_or(|best| (candidate.0, candidate.1) < (best.0, best.1))
        {
            self.best = Some(candidate);
        }
        self.frame_sum = 0;
        self.frame_bytes = 0;
    }

    /// The start (in recording bytes) of the quietest whole frame seen; the middle of the window
    /// if not one frame arrived.
    pub fn finish(self) -> u32 {
        self.best
            .map_or(self.window.start + self.window.len / 2, |(_, _, start)| {
                start
            })
    }
}

// --- The request ---------------------------------------------------------------------------

/// The multipart boundary: `microNOTA-` and 16 hex digits of a random number from the
/// firmware.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Boundary(String);

impl Boundary {
    pub fn from_random(random: u64) -> Boundary {
        Boundary(format!("microNOTA-{random:016x}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One transcription request for one part of one recording.
#[derive(Debug, Clone)]
pub struct Request {
    model: String,
    file_name: String,
    format: TxFormat,
    part: PartRange,
    response_format: Option<String>,
    keywords: Vec<String>,
    boundary: Boundary,
}

impl Request {
    /// `model` and `file_name` are cut to letters, digits, `.`, `_` and `-` so they cannot break
    /// the framing. No `response_format` is sent unless [`Request::with_response_format`] asks.
    pub fn new(
        model: &str,
        file_name: &str,
        format: TxFormat,
        part: PartRange,
        boundary: Boundary,
    ) -> Request {
        Request {
            model: token(model),
            file_name: token(file_name),
            format,
            part,
            response_format: None,
            keywords: Vec::new(),
            boundary,
        }
    }

    /// One `keywords[]` field per name, spelling hints for the service. The names
    /// go through [`crate::organise::request::keywords`] here, so no caller can break the framing.
    pub fn with_keywords<S: AsRef<str>>(mut self, names: &[S]) -> Request {
        self.keywords = crate::organise::request::keywords(names);
        self
    }

    pub fn with_response_format(mut self, response_format: &str) -> Request {
        self.response_format = Some(token(response_format));
        self
    }

    pub fn path(&self) -> &'static str {
        K_TX_PATH
    }

    pub fn part(&self) -> PartRange {
        self.part
    }

    pub fn format(&self) -> TxFormat {
        self.format
    }

    /// The `Content-Type` header value.
    pub fn content_type(&self) -> String {
        format!("multipart/form-data; boundary={}", self.boundary.0)
    }

    /// The bytes around the audio.
    pub fn multipart(&self) -> Multipart {
        let b = &self.boundary.0;
        let mut head = format!(
            "--{b}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{}\r\n",
            self.model
        );
        if let Some(response_format) = &self.response_format {
            head.push_str(&format!(
                "--{b}\r\nContent-Disposition: form-data; name=\"response_format\"\r\n\r\n{response_format}\r\n"
            ));
        }
        for keyword in &self.keywords {
            head.push_str(&format!(
                "--{b}\r\nContent-Disposition: form-data; name=\"keywords[]\"\r\n\r\n{keyword}\r\n"
            ));
        }
        head.push_str(&format!(
            "--{b}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{}\"\r\n\
             Content-Type: audio/wav\r\n\r\n",
            self.file_name
        ));
        let audio_len = sent_len(self.format, self.part.len);
        let mut head = head.into_bytes();
        head.extend_from_slice(&part_header(self.format, audio_len));
        Multipart {
            head,
            tail: format!("\r\n--{b}--\r\n").into_bytes(),
            audio_len,
        }
    }
}

fn token(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// A request body in three pieces: `head` (the fields and the part's WAV header), the encoded
/// audio (`audio_len` bytes, streamed from the card) and `tail`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Multipart {
    head: Vec<u8>,
    tail: Vec<u8>,
    audio_len: u32,
}

impl Multipart {
    pub fn head(&self) -> &[u8] {
        &self.head
    }

    pub fn tail(&self) -> &[u8] {
        &self.tail
    }

    /// Bytes of encoded audio between head and tail.
    pub fn audio_len(&self) -> u32 {
        self.audio_len
    }

    /// The `Content-Length` header value.
    pub fn content_length(&self) -> u64 {
        self.head.len() as u64 + u64::from(self.audio_len) + self.tail.len() as u64
    }
}

// --- Streaming the body --------------------------------------------------------------------

/// A reader or a card failed, or delivered something that does not fit the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceFailed;

/// The captured samples of one [`PartRange`], in pieces of at most `K_TX_CHUNK` bytes.
pub trait PartSource {
    /// The next piece (little-endian 16-bit samples: a whole number of them, never empty), `None`
    /// at the end of the range. The slice stays valid until the next call.
    fn next_piece(&mut self) -> Result<Option<&[u8]>, SourceFailed>;

    /// Starts over at the beginning of the range.
    fn rewind(&mut self) -> Result<(), SourceFailed>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Head,
    Audio,
    Tail,
    Done,
}

/// The request body as the client sends it: [`Multipart::head`], the part's samples encoded in
/// the request's format, [`Multipart::tail`], in pieces of at most `K_TX_CHUNK` bytes. It holds no
/// audio of its own besides the encoded piece in flight.
#[derive(Debug)]
pub struct BodyStream {
    multipart: Multipart,
    phase: Phase,
    at: usize,
    touched: bool,
    audio: AudioPieces,
}

/// The checks and the encoding of the audio pieces.
#[derive(Debug)]
struct AudioPieces {
    format: TxFormat,
    len: u32,
    sent: u32,
    encoded: Vec<u8>,
}

impl AudioPieces {
    /// Checks one piece of samples against the request and returns what is sent for it.
    fn take<'a>(&'a mut self, piece: &'a [u8]) -> Result<&'a [u8], SourceFailed> {
        let size = u32::try_from(piece.len()).map_err(|_| SourceFailed)?;
        let sent = sent_len(self.format, size);
        if size == 0
            || size % 2 != 0
            || u64::from(size) > K_TX_CHUNK.get()
            || sent > self.len - self.sent
        {
            return Err(SourceFailed);
        }
        self.sent += sent;
        if self.format == TxFormat::Pcm16 {
            return Ok(piece);
        }
        self.encoded.clear();
        encode(self.format, piece, &mut self.encoded);
        Ok(&self.encoded)
    }
}

impl BodyStream {
    pub fn new(request: &Request) -> BodyStream {
        let multipart = request.multipart();
        let audio = AudioPieces {
            format: request.format,
            len: multipart.audio_len,
            sent: 0,
            encoded: Vec::new(),
        };
        BodyStream {
            multipart,
            phase: Phase::Head,
            at: 0,
            touched: false,
            audio,
        }
    }

    /// The `Content-Length` header value.
    pub fn content_length(&self) -> u64 {
        self.multipart.content_length()
    }

    /// Bytes before the audio: nothing of the recording has been sent while no more than this has.
    pub fn head_len(&self) -> u64 {
        self.multipart.head.len() as u64
    }

    /// The next piece of the body, `None` after the tail. Fails when `source` fails, hands over
    /// an empty, odd or oversized piece, or does not deliver exactly the range of the request.
    pub fn next<'a>(
        &'a mut self,
        source: &'a mut dyn PartSource,
    ) -> Result<Option<&'a [u8]>, SourceFailed> {
        if self.phase == Phase::Head {
            if let Some(piece) = piece_of(&self.multipart.head, &mut self.at) {
                return Ok(Some(piece));
            }
            self.phase = Phase::Audio;
            self.at = 0;
        }
        if self.phase == Phase::Audio {
            self.touched = true;
            match source.next_piece()? {
                Some(piece) => return self.audio.take(piece).map(Some),
                None if self.audio.sent != self.audio.len => return Err(SourceFailed),
                None => {
                    self.phase = Phase::Tail;
                    self.at = 0;
                }
            }
        }
        if self.phase == Phase::Tail {
            if let Some(piece) = piece_of(&self.multipart.tail, &mut self.at) {
                return Ok(Some(piece));
            }
            self.phase = Phase::Done;
        }
        Ok(None)
    }

    /// Whether `source` has been read from since the start (or the last [`BodyStream::restart`]).
    pub fn touched(&self) -> bool {
        self.touched
    }

    /// Back to the first byte of the body, for a repeat of the request; the source is rewound
    /// when it has been read.
    pub fn restart(&mut self, source: &mut dyn PartSource) -> Result<(), SourceFailed> {
        if self.touched {
            source.rewind()?;
        }
        self.phase = Phase::Head;
        self.at = 0;
        self.audio.sent = 0;
        self.touched = false;
        Ok(())
    }
}

/// The next piece of `bytes` from `at`, at most `K_TX_CHUNK` long.
pub(crate) fn piece_of<'b>(bytes: &'b [u8], at: &mut usize) -> Option<&'b [u8]> {
    let chunk = usize::try_from(K_TX_CHUNK.get()).unwrap_or(usize::MAX);
    let rest = bytes.get(*at..).filter(|rest| !rest.is_empty())?;
    let piece = &rest[..rest.len().min(chunk)];
    *at += piece.len();
    Some(piece)
}

// --- Progress ------------------------------------------------------------------------------

/// The percent of the memo's captured bytes that are out while `sent` of the `body` bytes of a
/// part are: `before` captured bytes lie in the parts ahead of it, `part` in this one and `total`
/// in the whole memo. Rounded down; 100 only when everything is out.
pub fn memo_percent(before: u64, part: u64, sent: u64, body: u64, total: u64) -> u8 {
    if total == 0 || body == 0 {
        return 0;
    }
    let done = before + part * sent.min(body) / body;
    u8::try_from((done * 100 / total).min(100)).unwrap_or(100)
}

/// Whether a report is due for `percent` after `last` was reported (0: none yet): the first
/// percent, then every `K_TX_PROGRESS_STEP`, and the end. One report per step keeps the
/// events of a memo to about a dozen.
pub fn progress_due(last: u8, percent: u8) -> bool {
    percent > last
        && (last == 0 || percent == 100 || percent >= last.saturating_add(K_TX_PROGRESS_STEP))
}

/// The free key check, `GET` with the bearer key and no body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCheck;

impl KeyCheck {
    pub fn path(&self) -> &'static str {
        K_TX_CHECK_PATH
    }
}

/// The `Authorization` header value. It holds the key: never log it.
pub fn authorization(key: &str) -> String {
    format!("Bearer {key}")
}

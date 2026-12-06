// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Host check of the counter files a device check writes to the card.
//!
//! The parser and the checker are tested on synthetic files in the normal run. The card check is
//! `#[ignore]`d because it needs the card:
//!
//! ```text
//! COUNTER_WAV=/media/$USER/<card>/NOTA/COUNTER cargo test -p nota-audio --test card_file -- --ignored --nocapture
//! ```
//!
//! `COUNTER_WAV` is one `.WAV` file or the folder; in a folder every `L*.WAV` and `S*.WAV` (counter
//! captures) is checked.

use std::path::{Path, PathBuf};
use std::{env, fs};

use nota_audio::continuity::{CounterChecker, CounterReport, CounterSignal};

const SAMPLE_RATE: u32 = 16_000;
const HEADER_BYTES: usize = 44;

#[derive(Debug, PartialEq, Eq)]
struct Wav {
    sample_rate: u32,
    channels: u16,
    bits: u16,
    /// Length the header claims for the data chunk.
    claimed_bytes: u32,
    data: Vec<u8>,
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn half(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at + 2)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

/// Minimal RIFF/WAVE reader: `fmt ` and `data` chunks; the data is what is actually in the file.
fn parse(bytes: &[u8]) -> Result<Wav, String> {
    if bytes.get(0..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err("not a RIFF/WAVE file".into());
    }
    let (mut at, mut format) = (12, None);
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = word(bytes, at + 4).ok_or("short chunk header")?;
        let body = at + 8;
        if id == b"fmt " {
            let channels = half(bytes, body + 2).ok_or("short fmt chunk")?;
            let rate = word(bytes, body + 4).ok_or("short fmt chunk")?;
            let bits = half(bytes, body + 14).ok_or("short fmt chunk")?;
            format = Some((rate, channels, bits));
        } else if id == b"data" {
            let (sample_rate, channels, bits) = format.ok_or("data before fmt")?;
            let end = bytes.len().min(body + size as usize);
            return Ok(Wav {
                sample_rate,
                channels,
                bits,
                claimed_bytes: size,
                data: bytes[body.min(end)..end].to_vec(),
            });
        }
        at = body + size as usize + (size as usize & 1);
    }
    Err("no data chunk".into())
}

fn samples(wav: &Wav) -> Vec<i16> {
    wav.data
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect()
}

fn check(wav: &Wav) -> CounterReport {
    let mut checker = CounterChecker::new(CounterSignal::SAWTOOTH);
    checker.feed(&samples(wav));
    checker.finish()
}

fn wav_bytes(samples: &[i16], claimed: Option<u32>) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(HEADER_BYTES + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&claimed.unwrap_or(data_len).to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

fn counter(from: u64, count: u64) -> Vec<i16> {
    (from..from + count)
        .map(|n| CounterSignal::SAWTOOTH.sample(n))
        .collect()
}

#[test]
fn a_clean_counter_file_passes() {
    let wav = parse(&wav_bytes(&counter(1234, 50_000), None)).unwrap();
    assert_eq!(wav.sample_rate, SAMPLE_RATE);
    assert_eq!((wav.channels, wav.bits), (1, 16));
    assert_eq!(wav.claimed_bytes as usize, wav.data.len());
    assert!(check(&wav).is_clean());
}

#[test]
fn a_file_with_a_missing_sample_fails() {
    let mut s = counter(0, 20_000);
    s.remove(7_777);
    let report = check(&parse(&wav_bytes(&s, None)).unwrap());
    assert_eq!(report.dropped_samples, 1);
    assert_eq!(report.first[0].index, 7_777);
}

#[test]
fn a_cut_file_is_read_up_to_its_real_end() {
    let full = wav_bytes(&counter(0, 10_000), None);
    let wav = parse(&full[..full.len() - 1_001]).unwrap();
    assert!(wav.claimed_bytes as usize > wav.data.len());
    assert!(check(&wav).is_clean());
}

#[test]
fn a_foreign_file_is_refused() {
    assert!(parse(b"not a wav file at all").is_err());
}

fn counter_files(target: &Path) -> Vec<PathBuf> {
    if target.is_file() {
        return vec![target.to_path_buf()];
    }
    let mut files: Vec<PathBuf> = fs::read_dir(target)
        .map(|entries| entries.filter_map(Result::ok).map(|e| e.path()).collect())
        .unwrap_or_default();
    files.retain(|p| {
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_uppercase();
        name.ends_with(".WAV") && (name.starts_with('L') || name.starts_with('S'))
    });
    files.sort();
    files
}

#[test]
#[ignore = "needs the counter card: set COUNTER_WAV to a file or the NOTA/COUNTER folder"]
fn the_card_files_have_no_dropped_or_repeated_sample() {
    let target =
        env::var("COUNTER_WAV").expect("set COUNTER_WAV to a .WAV file or the NOTA/COUNTER folder");
    let files = counter_files(Path::new(&target));
    assert!(
        !files.is_empty(),
        "no L*.WAV or S*.WAV counter files in {target}"
    );
    let mut failed = false;
    for path in files {
        let bytes = fs::read(&path).unwrap();
        let wav = parse(&bytes).unwrap();
        let report = check(&wav);
        let seconds = report.samples as f64 / f64::from(SAMPLE_RATE);
        let header_ok = wav.claimed_bytes as usize == wav.data.len();
        println!(
            "{}: {} Hz, {} ch, {} bit, {} samples = {seconds:.3} s, header length {} the file, \
             repeated {}, dropped {} events / {} samples, corrupt {}",
            path.display(),
            wav.sample_rate,
            wav.channels,
            wav.bits,
            report.samples,
            if header_ok { "matches" } else { "DIFFERS from" },
            report.repeated,
            report.dropped_events,
            report.dropped_samples,
            report.corrupt
        );
        for a in &report.first {
            println!(
                "    sample {}: {} -> {} ({:?})",
                a.index, a.previous, a.actual, a.kind
            );
        }
        failed |= !report.is_clean()
            || !header_ok
            || (wav.sample_rate, wav.channels, wav.bits) != (SAMPLE_RATE, 1, 16);
    }
    assert!(
        !failed,
        "at least one file has an anomaly or a wrong header"
    );
}

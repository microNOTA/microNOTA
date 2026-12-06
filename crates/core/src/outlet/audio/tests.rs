// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::params::K_TX_CHUNK;

/// A file served in pieces of `piece` bytes.
struct File {
    bytes: Vec<u8>,
    piece: usize,
    at: usize,
    rewinds: u32,
}

impl File {
    fn new(len: usize, piece: usize) -> File {
        File {
            bytes: (0..len).map(|i| (i % 251) as u8).collect(),
            piece,
            at: 0,
            rewinds: 0,
        }
    }
}

impl PartSource for File {
    fn next_piece(&mut self) -> Result<Option<&[u8]>, SourceFailed> {
        if self.at >= self.bytes.len() {
            return Ok(None);
        }
        let end = self.bytes.len().min(self.at + self.piece);
        let piece = &self.bytes[self.at..end];
        self.at = end;
        Ok(Some(piece))
    }

    fn rewind(&mut self) -> Result<(), SourceFailed> {
        self.at = 0;
        self.rewinds += 1;
        Ok(())
    }
}

const META: &[u8] = br#"{"format":1,"type":"audio"}"#;

fn body(len: u64) -> AudioBody {
    AudioBody::new(&Boundary::from_random(0xab), META, "R0000007.WAV", len)
}

fn drain(stream: &mut AudioStream, file: &mut File) -> Result<Vec<u8>, SourceFailed> {
    let mut all = Vec::new();
    while let Some(piece) = stream.next(file)? {
        assert!(
            piece.len() as u64 <= K_TX_CHUNK.get(),
            "a piece fits a chunk"
        );
        all.extend_from_slice(piece);
    }
    Ok(all)
}

#[test]
fn the_body_is_the_meta_part_the_file_and_the_closing_boundary() {
    let mut file = File::new(10_000, 4_096);
    let mut stream = AudioStream::new(body(10_000));
    let all = drain(&mut stream, &mut file).unwrap();
    let b = "microNOTA-00000000000000ab";
    let head = format!(
        "--{b}\r\nContent-Disposition: form-data; name=\"meta\"\r\nContent-Type: application/json\r\n\r\n"
    );
    let middle = format!(
        "\r\n--{b}\r\nContent-Disposition: form-data; name=\"audio\"; filename=\"R0000007.WAV\"\r\nContent-Type: audio/wav\r\n\r\n"
    );
    let mut expected = head.into_bytes();
    expected.extend_from_slice(META);
    expected.extend_from_slice(middle.as_bytes());
    expected.extend_from_slice(&file.bytes);
    expected.extend_from_slice(format!("\r\n--{b}--\r\n").as_bytes());
    assert_eq!(all, expected);
    assert_eq!(all.len() as u64, stream.body().content_length());
    assert_eq!(
        stream.body().content_type(),
        format!("multipart/form-data; boundary={b}")
    );
}

#[test]
fn the_file_name_cannot_break_the_framing() {
    let b = AudioBody::new(&Boundary::from_random(1), META, "a\"b\r\nc.WAV", 1);
    let head = String::from_utf8(b.head().to_vec()).unwrap();
    assert!(head.contains("filename=\"a_b__c.WAV\""));
}

#[test]
fn a_short_or_long_file_fails_the_body() {
    let mut short = File::new(99, 50);
    let mut stream = AudioStream::new(body(100));
    assert_eq!(drain(&mut stream, &mut short), Err(SourceFailed));

    let mut long = File::new(101, 50);
    let mut stream = AudioStream::new(body(100));
    assert_eq!(drain(&mut stream, &mut long), Err(SourceFailed));

    let mut empty_piece = File::new(10, 0);
    let mut stream = AudioStream::new(body(10));
    assert_eq!(drain(&mut stream, &mut empty_piece), Err(SourceFailed));
}

#[test]
fn a_piece_over_a_chunk_is_refused() {
    let big = usize::try_from(K_TX_CHUNK.get()).unwrap() + 1;
    let mut file = File::new(big, big);
    let mut stream = AudioStream::new(body(big as u64));
    assert_eq!(drain(&mut stream, &mut file), Err(SourceFailed));
}

#[test]
fn a_restart_sends_the_whole_body_again() {
    let mut file = File::new(3_000, 1_000);
    let mut stream = AudioStream::new(body(3_000));
    let first = drain(&mut stream, &mut file).unwrap();
    stream.restart(&mut file).unwrap();
    assert_eq!(file.rewinds, 1);
    assert_eq!(drain(&mut stream, &mut file).unwrap(), first);
}

#[test]
fn a_restart_before_the_file_was_read_does_not_rewind_it() {
    let mut file = File::new(3_000, 1_000);
    let mut stream = AudioStream::new(body(3_000));
    assert!(stream.next(&mut file).unwrap().is_some());
    assert!(!stream.touched());
    stream.restart(&mut file).unwrap();
    assert_eq!(file.rewinds, 0);
}

#[test]
fn the_deadline_is_the_timeout_and_the_time_at_the_assumed_rate() {
    assert_eq!(deadline_after(0), P_OUT_TIMEOUT);
    let rate = K_OUT_AUDIO_RATE.get();
    assert_eq!(
        deadline_after(rate * 60),
        P_OUT_TIMEOUT.saturating_add(Millis::from_secs(60))
    );
    assert_eq!(
        deadline_after(rate * 60 + 1),
        P_OUT_TIMEOUT.saturating_add(Millis::from_secs(61)),
        "a started second counts"
    );
    // a 30-minute recording (about 57.6 MB) gets about 19 minutes
    let thirty_minutes = 30 * 60 * 32_000;
    let secs = deadline_after(thirty_minutes).get() / 1000;
    assert!((1_100..=1_200).contains(&secs), "{secs} s");
}

/// The request the device would send for the WAV and `meta` files named by the environment, written
/// to a directory: `body.bin` (the whole body, as `AudioStream` pieces it) and `content-type.txt`.
/// `tools/fakeservice/selftest.sh` posts it to the LAN fake (`--outlet-wav`), which compares the
/// audio part with the same WAV byte for byte. Does nothing without the variables.
///
/// `NOTA_AUDIO_WAV=<file> NOTA_AUDIO_META=<file> NOTA_AUDIO_OUT=<dir> cargo test -p nota-core
/// --lib outlet::audio::tests::host_built_request -- --ignored`
#[test]
#[ignore = "writes the files the LAN fake's self-test posts"]
fn host_built_request() {
    let var = |name| std::env::var_os(name).map(std::path::PathBuf::from);
    let (Some(wav), Some(meta), Some(out)) = (
        var("NOTA_AUDIO_WAV"),
        var("NOTA_AUDIO_META"),
        var("NOTA_AUDIO_OUT"),
    ) else {
        return;
    };
    let (wav, meta) = (std::fs::read(wav).unwrap(), std::fs::read(meta).unwrap());
    let body = AudioBody::new(
        &Boundary::from_random(0x5e1f_0001_0abc_0def),
        &meta,
        "R0000123.WAV",
        wav.len() as u64,
    );
    let mut file = File {
        bytes: wav,
        piece: usize::try_from(K_TX_CHUNK.get()).unwrap(),
        at: 0,
        rewinds: 0,
    };
    let content_type = body.content_type().to_owned();
    let mut stream = AudioStream::new(body);
    let all = drain(&mut stream, &mut file).unwrap();
    assert_eq!(all.len() as u64, stream.body().content_length());
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("body.bin"), all).unwrap();
    std::fs::write(out.join("content-type.txt"), content_type).unwrap();
}

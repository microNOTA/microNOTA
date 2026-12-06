// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Export everything: the archive unpacked by Python's `tarfile` and every file compared, the
//! `Content-Length` against the bytes sent, the page naming the size first, and what happens when
//! the card changes between the size pass and the stream.
//!
//! `Scripted` and `Twice` are the sources the tests use.

use std::collections::VecDeque;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use nota_core::data::tar::{padding, BLOCK};
use nota_core::outlet::wire::json::{from_slice, Value};
use nota_core::outlet::wire::{MemoFacts, MemoRecord, MemoStates, OrganiseState, TranscribeState};
use nota_core::recording::Meta;
use nota_core::time::UnixSecs;
use nota_core::usage::Months;

use super::super::tests::{busy, rec, said, HOSTILE};
use super::*;
use crate::backend::ExportMemo;
use crate::device::tests::NOW;
use crate::fake::FakeBackend;
use crate::http::Response;
use crate::routes::test_http::{dechunk, get, written};

const UNTAR: &str = r#"import json, sys, tarfile
archive, out = sys.argv[1], sys.argv[2]
with tarfile.open(archive, mode="r:") as tf:
    members = [
        {"name": m.name, "size": m.size, "mtime": int(m.mtime), "mode": m.mode, "regular": m.isreg()}
        for m in tf.getmembers()
    ]
    tf.extractall(out, filter="data")
print(json.dumps(members))
"#;

/// A new, empty directory for one test (the script lives beside it, never inside).
fn fresh(name: &str) -> PathBuf {
    let base = PathBuf::from("/tmp/opencode").join(format!("t050-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("script")).expect("script directory");
    fs::create_dir(base.join("out")).expect("an empty directory to unpack into");
    base
}

/// The archive unpacked by Python's `tarfile`: its members and the directory they went to.
fn unpack(name: &str, archive: &[u8]) -> (Vec<Value>, PathBuf) {
    let base = fresh(name);
    let script = base.join("script").join("untar.py");
    fs::write(&script, UNTAR).unwrap();
    fs::write(base.join("archive.tar"), archive).unwrap();
    let out = base.join("out");
    let run = Command::new("python3")
        .arg("-I")
        .arg(&script)
        .arg(base.join("archive.tar"))
        .arg(&out)
        .output()
        .expect("python3");
    assert!(
        run.status.success(),
        "tarfile refused the archive: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let members = from_slice::<Value>(&run.stdout).expect("the member list");
    (members.as_array().unwrap().clone(), out)
}

fn bytes_of(path: &Path) -> Vec<u8> {
    fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn tarfile_unpacks_every_file_and_each_one_is_what_the_device_holds() {
    let fake = busy();
    fake.set_transcript(rec(1), said("Order the tiles."));
    fake.set_transcript(rec(2), said(HOSTILE));
    let a = get(&fake, "/data/export.tar");
    assert_eq!(a.code, 200, "{}", a.text());
    assert_eq!(a.header("content-type"), Some("application/x-tar"));
    assert_eq!(
        a.header("content-disposition"),
        Some("attachment; filename=\"NOTA 2026-10-21.tar\"")
    );
    assert_eq!(a.header("cache-control"), Some("no-store"));
    assert_eq!(a.header("x-content-type-options"), Some("nosniff"));
    assert!(
        a.header("transfer-encoding").is_none(),
        "the length is known"
    );
    let length: usize = a.header("content-length").unwrap().parse().unwrap();
    assert_eq!(length, a.body.len(), "Content-Length is what was sent");
    assert_eq!(a.body.len() % BLOCK, 0);

    let (members, out) = unpack("all", &a.body);
    let names: Vec<&str> = members
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "DATA.JSON",
            nota_core::card_path!("R0000001.WAV"),
            nota_core::card_path!("R0000002.WAV"),
            nota_core::card_path!("R0000003.WAV")
        ]
    );
    assert!(members.iter().all(|m| m["regular"] == true));
    // DATA.JSON is the data file the JSON download sends
    let data = bytes_of(&out.join("DATA.JSON"));
    assert!(data == dechunk(&get(&fake, "/data/export").body));
    assert_eq!(members[0]["size"].as_u64(), Some(data.len() as u64));
    assert_eq!(
        members[0]["mtime"].as_i64(),
        fake.status().clock.map(UnixSecs::get)
    );
    let v: Value = from_slice(&data).expect("DATA.JSON is JSON");
    assert_eq!(v["memos"][1]["text"], HOSTILE);
    // every recording, byte for byte, under the card's own name
    for (n, member) in (1..=3).zip(&members[1..]) {
        let id = rec(n);
        let file = fake.file(id).expect("the recording");
        assert_eq!(
            bytes_of(
                &out.join(nota_core::params::K_CARD_ROOT)
                    .join(id.file_name())
            ),
            file,
            "{n}"
        );
        assert_eq!(member["size"].as_u64(), Some(file.len() as u64));
        let at = fake.recorded_at(id).map(|t| t.get());
        assert_eq!(member["mtime"].as_i64(), at.or(Some(0)), "{n}");
    }
    assert_eq!(
        a.body.len() as u64,
        nota_core::data::tar::archive_len(members.iter().map(|m| m["size"].as_u64().unwrap())),
        "the archive is its entries and the closing blocks, nothing else"
    );
}

#[test]
fn the_length_is_exact_for_transcripts_that_need_escapes_and_for_none() {
    for text in [
        None,
        Some(String::new()),
        Some(HOSTILE.repeat(300)),
        Some("é".repeat(5000)),
    ] {
        let fake = busy();
        for n in 1..=3 {
            if let Some(text) = &text {
                fake.set_transcript(rec(n), said(text));
            }
        }
        let a = get(&fake, "/data/export.tar");
        let length: usize = a.header("content-length").unwrap().parse().unwrap();
        assert_eq!(length, a.body.len(), "{:?}", text.as_ref().map(String::len));
    }
}

#[test]
fn a_device_without_recordings_sends_the_data_file_and_the_closing_blocks() {
    let fake = FakeBackend::new(0);
    fake.set_api_agenda(Some(crate::device::tests::world().agenda), None);
    fake.set_clock_state(None);
    let a = get(&fake, "/data/export.tar");
    assert_eq!(a.code, 200);
    assert_eq!(
        a.header("content-disposition"),
        Some("attachment; filename=\"NOTA.tar\""),
        "no clock"
    );
    let (members, out) = unpack("empty", &a.body);
    assert_eq!(members.len(), 1);
    assert!(from_slice::<Value>(&bytes_of(&out.join("DATA.JSON"))).is_ok());
    assert!(!out.join(nota_core::params::K_CARD_ROOT).exists());
}

#[test]
fn without_the_agenda_or_the_card_there_is_no_archive() {
    let a = get(&FakeBackend::new(3), "/data/export.tar");
    assert_eq!(a.code, 503);
    assert!(a.header("content-disposition").is_none());
    let fake = busy();
    fake.set_card(false);
    assert_eq!(get(&fake, "/data/export.tar").code, 503);
}

#[test]
fn only_get_and_head_ask_for_the_archive() {
    let a = crate::routes::test_http::post(
        &busy(),
        "/data/export.tar",
        "Sec-Fetch-Site: same-origin\r\n",
        "x=1",
    );
    assert_eq!(a.code, 405);
    assert_eq!(a.header("allow"), Some("GET, HEAD"));
}

// --- The page ----------------------------------------------------------------------------------

#[test]
fn the_page_names_the_size_before_the_button_and_explains_the_restore() {
    let fake = busy();
    let page = get(&fake, "/data").text();
    let size = crate::backend::archive_size(&fake).expect("the list");
    assert_eq!(size.memos, 3);
    let sentence = crate::pages::strings::data_all_size(Some(&size));
    assert!(
        sentence.starts_with("The download is about ")
            || sentence.starts_with("The download is less")
    );
    let at_size = page
        .find(&sentence)
        .unwrap_or_else(|| panic!("{sentence} not in {page}"));
    let at_button = page.find("href=\"/data/export.tar\"").expect("the button");
    assert!(at_size < at_button, "the size comes first");
    assert!(page.contains("the data file and 3 recordings"));
    // Copying the card folder with a card reader
    assert!(page.contains("card reader"), "{page}");
    assert!(page.contains("NOTA folder on the card"), "{page}");
    assert!(page.contains("not imported over this page"), "{page}");
    let files: u64 = fake
        .ids()
        .iter()
        .map(|&id| fake.file(id).unwrap().len() as u64)
        .sum();
    assert!(size.bytes > files, "the recordings and the data file");
}

#[test]
fn the_size_is_said_as_a_person_says_it() {
    use crate::backend::ArchiveSize;
    use crate::pages::strings::data_all_size;
    let say = |bytes| data_all_size(Some(&ArchiveSize { memos: 14, bytes }));
    assert_eq!(
        say(312_400_000),
        "The download is about 312 MB: the data file and 14 recordings."
    );
    assert_eq!(
        say(1_234_000_000),
        "The download is about 1.2 GB: the data file and 14 recordings."
    );
    assert_eq!(
        say(999_000_000),
        "The download is about 1.0 GB: the data file and 14 recordings."
    );
    assert_eq!(
        say(500_000),
        "The download is about 1 MB: the data file and 14 recordings."
    );
    assert_eq!(
        say(400_000),
        "The download is less than 1 MB: the data file and 14 recordings."
    );
    assert!(data_all_size(Some(&ArchiveSize {
        memos: 1,
        bytes: 5_000_000
    }))
    .ends_with("and 1 recording."));
    assert!(data_all_size(Some(&ArchiveSize {
        memos: 0,
        bytes: 5_000_000
    }))
    .contains("data file alone"));
    assert!(data_all_size(None).contains("cannot be told"));
}

// --- When the card changes between the two passes -------------------------------------------

/// A source that holds one list for the size pass and another for the stream.
struct Twice {
    passes: VecDeque<Vec<(u32, Option<String>)>>,
    now: VecDeque<(u32, Option<String>)>,
}

fn memo(n: u32, text: Option<String>) -> ExportMemo {
    ExportMemo {
        record: MemoRecord::bare(
            n,
            MemoFacts {
                started: Some(UnixSecs::new(NOW)),
                length_s: Some(5),
                states: MemoStates {
                    transcribe: TranscribeState::Done,
                    organise: OrganiseState::NotOrganised,
                },
            },
        ),
        transcript: text,
    }
}

impl ExportSource for Twice {
    fn memos(&mut self, max: usize) -> Option<Vec<ExportMemo>> {
        let mut batch = Vec::new();
        while batch.len() < max {
            let Some((n, text)) = self.now.pop_front() else {
                break;
            };
            batch.push(memo(n, text));
        }
        Some(batch)
    }

    fn usage(&mut self) -> Option<Months> {
        Some(Months::new())
    }

    fn restart(&mut self) {
        self.now = self.passes.pop_front().unwrap_or_default().into();
    }

    fn recordings(&self) -> &[Meta] {
        &[]
    }

    fn recording(
        &mut self,
        _: nota_core::recording::RecordingId,
    ) -> Result<RecordingBody, crate::backend::OpenError> {
        Err(crate::backend::OpenError::NotFound)
    }
}

fn two_passes(first: &str, second: &str) -> (io::Result<Vec<u8>>, u64) {
    let list = |text: &str| vec![(1, Some(text.to_owned())), (2, Some(text.to_owned()))];
    let mut source = Twice {
        passes: VecDeque::from([list(second)]),
        now: list(first).into(),
    };
    let front = b"{\"memos\":[".to_vec();
    let json = json_len(front.len(), &mut source).unwrap();
    source.restart();
    let archive = Archive::new(File::new(front, Box::new(source)), json, 0, Vec::new()).unwrap();
    let len = nota_core::data::tar::archive_len([json]);
    let body = Body::Sized {
        len,
        source: Box::new(archive),
    };
    let (bytes, outcome) = written(Response::new(crate::http::StatusCode::OK).body(body));
    (outcome.map(|()| bytes), json)
}

#[test]
fn a_memo_that_is_the_same_in_both_passes_fills_the_entry_exactly() {
    let (out, json) = two_passes("hello", "hello");
    let out = out.expect("written");
    let body = &out[out.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4..];
    assert_eq!(
        body.len(),
        BLOCK + json as usize + padding(json) + 2 * BLOCK
    );
}

#[test]
fn a_transcript_that_got_shorter_is_padded_with_spaces_to_the_promised_size() {
    let (out, json) = two_passes("a long transcript", "short");
    let out = out.expect("written");
    let body = &out[out.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4..];
    let data = &body[BLOCK..BLOCK + json as usize];
    assert!(data.ends_with(b" "), "padded");
    let v: Value = from_slice(data).expect("still JSON: trailing white space is allowed");
    assert_eq!(v["memos"][1]["text"], "short");
}

#[test]
fn a_transcript_that_grew_ends_the_stream_with_an_error() {
    let (out, _) = two_passes("short", "a much longer transcript than it was");
    assert!(
        out.is_err(),
        "the head promised a length the file no longer fits"
    );
}

#[test]
fn a_recording_deleted_after_the_size_pass_ends_the_stream_with_an_error() {
    let fake = busy();
    let body = open(&fake, fake.status().clock).expect("the archive");
    let promised = body.len();
    fake.device_delete(rec(2));
    let (bytes, outcome) = written(Response::new(crate::http::StatusCode::OK).body(body));
    assert!(outcome.is_err());
    assert!(
        (bytes.len() as u64) < promised,
        "cut short of the Content-Length"
    );
}

#[test]
fn a_buffer_of_any_size_gives_the_same_archive() {
    let fake = busy();
    fake.set_transcript(rec(1), said(HOSTILE));
    let whole = get(&fake, "/data/export.tar").body;
    for size in [1usize, 5, 511, 512, 513, 1000, 8192] {
        let body = open(&fake, fake.status().clock).expect("the archive");
        let mut producer = match body {
            Body::Sized { source, .. } => source,
            other => panic!("{other:?}"),
        };
        let mut all = Vec::new();
        let mut buf = vec![0; size];
        loop {
            let n = producer.fill(&mut buf).expect("filled");
            if n == 0 {
                break;
            }
            all.extend_from_slice(&buf[..n]);
        }
        let same = all == whole;
        let first = all.iter().zip(&whole).position(|(a, b)| a != b);
        assert!(
            same,
            "a buffer of {size} B: {} against {} B, first difference at {first:?}",
            all.len(),
            whole.len()
        );
    }
}

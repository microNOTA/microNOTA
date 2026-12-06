// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The data file through the routes: the page and its download, the memos in order with
//! their whole transcripts, the sweep for every secret the fake holds, escaping, the schema, the
//! API's twin, a source that fails and a buffer of any size.

use std::collections::VecDeque;
use std::io;

use nota_core::outlet::settings::{OutletForm, OutletUrl};
use nota_core::outlet::wire::json::{from_slice, json, Value};
use nota_core::recording::{Meta, RecordingId};
use nota_core::settings::{Secret, SettingsChange};
use nota_core::time::UnixSecs;
use nota_core::transcribe::state::MemoState;
use nota_core::usage::{Month, Months, Usage};

use super::super::api::tests::schema;
use super::super::test_http::{dechunk, get, post, request, Answer};
use super::file::File;
use crate::backend::{ExportMemo, ExportSource, OpenError, RecordingBody, Transcript, WebBackend};
use crate::device::tests::{ts, world, NOW};
use crate::fake::{FakeBackend, FAKE_PASS};
use crate::http::Producer;

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";

pub(super) fn rec(n: u32) -> RecordingId {
    RecordingId::new(n).expect("an id")
}

pub(super) fn busy() -> FakeBackend {
    let fake = FakeBackend::new(3);
    fake.set_api_agenda(Some(world().agenda), Some(ts(NOW)));
    fake
}

pub(super) fn said(text: &str) -> Transcript {
    Transcript {
        text: text.to_owned(),
        at: Some(ts(NOW)),
        model: "whisper-test".to_owned(),
    }
}

/// Every byte a string can hold that needs care, as a user's own words.
pub(super) const HOSTILE: &str = "a \"quoted\" \\ back\\slash\nline\r\ttab \u{8}\u{c}\u{1}\u{1f} </script><!-- \u{2028}\u{2029} é € 😀 {\"x\":1}";

fn download(fake: &FakeBackend) -> Answer {
    let a = get(fake, "/data/export");
    assert_eq!(a.code, 200, "{}", a.text());
    a
}

fn file_of(a: &Answer) -> Value {
    assert_eq!(a.header("transfer-encoding"), Some("chunked"));
    let bytes = dechunk(&a.body);
    assert!(
        bytes.iter().all(|&b| b >= 0x20),
        "a raw control character in the file"
    );
    from_slice(&bytes).expect("the file is JSON")
}

// --- The page --------------------------------------------------------------------------------

#[test]
fn the_page_offers_the_export_and_says_what_is_left_out() {
    let a = get(&busy(), "/data");
    assert_eq!(a.code, 200);
    let page = a.text();
    assert!(page.contains("href=\"/data/export\""), "{page}");
    assert!(page.contains("Wi-Fi passwords"), "{page}");
    assert!(
        page.contains("the outlet&#39;s address and token"),
        "{page}"
    );
    assert_eq!(a.header("cache-control"), Some("no-store"));
}

#[test]
fn the_page_offers_the_import_for_the_script_and_says_what_it_needs_without_one() {
    let page = get(&busy(), "/data").text();
    assert!(page.contains("id=\"import\""), "{page}");
    // the form is hidden until the script shows it; the file is the only field
    assert!(page.contains("<form data-import hidden>"), "{page}");
    assert!(page.contains("type=\"file\""), "{page}");
    assert!(!page.contains("action="), "no form that posts by itself");
    assert!(page.contains("data-import-result"), "{page}");
    assert!(page.contains("<noscript>"), "{page}");
    assert!(
        page.contains("never include a password, key or token"),
        "{page}"
    );
    // the script that sends it is linked
    assert!(page.contains("/a/more.js?v="), "{page}");
}

#[test]
fn the_settings_and_the_status_page_link_to_it() {
    let fake = busy();
    for target in ["/settings/data", "/status"] {
        assert!(
            get(&fake, target).text().contains("href=\"/data\""),
            "{target}"
        );
    }
}

#[test]
fn only_get_reads_the_page_and_the_download() {
    let fake = busy();
    for target in ["/data", "/data/export"] {
        let a = post(&fake, target, SAME, "x=1");
        assert_eq!(a.code, 405, "{target}");
        assert_eq!(a.header("allow"), Some("GET, HEAD"), "{target}");
    }
}

// --- The download ----------------------------------------------------------------------------

#[test]
fn the_download_is_a_json_attachment_named_by_the_day() {
    let fake = busy();
    let a = download(&fake);
    assert_eq!(a.header("content-type"), Some("application/json"));
    assert_eq!(a.header("cache-control"), Some("no-store"));
    assert_eq!(a.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(
        a.header("content-disposition"),
        Some("attachment; filename=\"NOTA 2026-10-21.json\"")
    );
    fake.set_clock_state(None);
    assert_eq!(
        get(&fake, "/data/export").header("content-disposition"),
        Some("attachment; filename=\"NOTA.json\"")
    );
}

#[test]
fn the_file_holds_the_settings_the_agenda_every_memo_and_the_usage() {
    let fake = busy();
    let mut months = Months::new();
    months.add_to(Month::new(2026, 10).unwrap(), &Usage::transcribed(600));
    fake.set_usage(months);
    let v = file_of(&download(&fake));
    assert_eq!(v["format"], 1);
    assert_eq!(v["kind"], "nota-data");
    assert_eq!(v["device"], "nota");
    assert_eq!(v["exported"], "2026-10-27T12:00:00Z");
    assert_eq!(v["settings"]["zone"], "Europe/Berlin");
    let w = world();
    assert_eq!(
        v["agenda"]["tasks"].as_array().map(Vec::len),
        Some(w.agenda.tasks().len())
    );
    assert_eq!(
        v["agenda"]["events"].as_array().map(Vec::len),
        Some(w.agenda.events().len())
    );
    assert_eq!(v["usage"]["months"][0]["m"], "2026-10");
    assert_eq!(v["usage"]["months"][0]["tx_s"], 600);
    assert_eq!(v["settings"]["transcribe"], false);
}

#[test]
fn every_memo_is_there_in_order_with_its_whole_transcript_and_its_result() {
    let fake = busy();
    let long = "word é ".repeat(50_000);
    fake.set_transcript(rec(1), said("Order the tiles."));
    fake.set_transcript(rec(2), said(&long));
    fake.set_tx_state(rec(3), MemoState::Queued);
    let v = file_of(&download(&fake));
    let memos = v["memos"].as_array().unwrap();
    let ids: Vec<u64> = memos.iter().map(|m| m["id"].as_u64().unwrap()).collect();
    assert_eq!(ids, [1, 2, 3], "oldest first");
    // memo 1 is organised in the agenda: its result is in the record
    assert_eq!(memos[0]["title"], "Kitchen plans");
    assert_eq!(memos[0]["states"]["organise"], "organised");
    assert_eq!(memos[0]["text"], "Order the tiles.");
    assert_eq!(memos[0]["text_len"], 16);
    // memo 2 is not: the recording alone, and the whole of a transcript over the outlet's cut
    assert_eq!(memos[1]["title"], Value::Null);
    assert_eq!(memos[1]["states"]["organise"], "not_organised");
    assert_eq!(memos[1]["text"].as_str(), Some(long.as_str()));
    assert_eq!(memos[1]["text_len"], json!(long.len()));
    assert!(memos[1].get("text_cut").is_none());
    // memo 3 is queued: no text
    assert_eq!(memos[2]["states"]["transcribe"], "queued");
    assert!(memos[2].get("text").is_none());
    assert_eq!(memos[2]["file"], "R0000003");
}

#[test]
fn hostile_words_in_the_agenda_and_the_transcripts_come_back_whole() {
    let fake = busy();
    fake.set_transcript(rec(2), said(HOSTILE));
    let v = file_of(&download(&fake));
    assert_eq!(v["memos"][1]["text"], HOSTILE);
    let w = world();
    let titles: Vec<&str> = v["agenda"]["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["title"].as_str().unwrap())
        .collect();
    assert!(titles.contains(&"Order tiles"));
    assert_eq!(titles.len(), w.agenda.tasks().len());
}

#[test]
fn the_file_fits_its_published_schema() {
    let fake = busy();
    fake.set_transcript(rec(1), said(HOSTILE));
    fake.set_transcript(rec(2), said("Plain."));
    fake.set_transcribe_on(true);
    let v = file_of(&download(&fake));
    schema::assert_valid("data", &schema::load("data.json"), &v);
}

/// Whatever the fake holds in secret, none of it is in the file — not the Wi-Fi password, the
/// transcription key, the outlet's address and token, the page password, an API token.
#[test]
fn no_secret_the_device_holds_is_in_the_file() {
    let fake = busy();
    let url = "https://n8n.example.com/webhook/SECRETPATH-4711";
    let form = OutletForm {
        on: true,
        url: Some(OutletUrl::parse(url).unwrap()),
        ..OutletForm::DEFAULT
    };
    assert_eq!(
        fake.change(SettingsChange::Outlet(form)),
        nota_core::web::WebReply::Saved
    );
    let token = Secret::new("outlet-token-ABCDEF123456".to_owned());
    fake.change(SettingsChange::SetOutletToken(token));
    fake.set_key(Some("sk-TRANSCRIPTION-KEY-987"));
    fake.set_password("hunter2 hunter2 hunter2")
        .expect("password");
    let api_token = fake.add_token("n8n").expect("a token");
    fake.set_transcript(rec(1), said("A memo."));
    let secrets = [
        FAKE_PASS.to_owned(),
        url.to_owned(),
        "SECRETPATH-4711".to_owned(),
        "n8n.example.com".to_owned(),
        fake.outlet_token_text().expect("the token is held"),
        fake.key().expect("the key is held"),
        "hunter2".to_owned(),
        api_token,
    ];
    let a = download(&fake);
    let text = String::from_utf8(dechunk(&a.body)).unwrap();
    assert!(text.contains("\"kind\":\"nota-data\""));
    for secret in &secrets {
        assert!(!text.contains(secret.as_str()), "{secret} is in the file");
        assert!(!a.head.contains(secret.as_str()), "{secret} is in the head");
    }
    // the outlet's choices are there, its address and its switch are not
    assert!(text.contains("\"outlet\":{"));
    assert!(!text.contains("\"url\"") && !text.contains("\"token\""));
}

#[test]
fn without_the_agenda_or_the_card_the_download_is_a_503() {
    let fake = FakeBackend::new(3);
    let a = get(&fake, "/data/export");
    assert_eq!(a.code, 503);
    assert!(a.header("content-disposition").is_none());
    let fake = busy();
    fake.set_card(false);
    assert_eq!(get(&fake, "/data/export").code, 503);
}

// --- The API's twin --------------------------------------------------------------------------

#[test]
fn the_api_serves_the_same_file_without_a_download_name() {
    let fake = busy();
    fake.set_transcript(rec(1), said("Order the tiles."));
    let page = download(&fake);
    let api = get(&fake, "/api/v1/export");
    assert_eq!(api.code, 200);
    assert_eq!(api.header("content-type"), Some("application/json"));
    assert_eq!(api.header("cache-control"), Some("no-store"));
    assert!(api.header("content-disposition").is_none());
    assert_eq!(dechunk(&api.body), dechunk(&page.body));
    assert_eq!(
        file_of(&api)["format"],
        nota_core::params::K_OUT_FORMAT,
        "the version of the events and the API"
    );
}

#[test]
fn the_api_export_is_unavailable_in_json_and_read_only() {
    let a = get(&FakeBackend::new(2), "/api/v1/export");
    assert_eq!(a.code, 503);
    assert_eq!(a.text(), r#"{"error":"unavailable"}"#);
    let a = request(
        &busy(),
        "POST /api/v1/export HTTP/1.1\r\nHost: nota.local\r\n\r\n",
    );
    assert_eq!(a.code, 405);
    assert_eq!(a.text(), r#"{"error":"method_not_allowed"}"#);
}

// --- The producer ----------------------------------------------------------------------------

/// A source with a few memos and an end that can be made to fail.
struct Scripted {
    memos: VecDeque<ExportMemo>,
    fail_after: Option<usize>,
    given: usize,
    usage_fails: bool,
}

impl ExportSource for Scripted {
    fn memos(&mut self, max: usize) -> Option<Vec<ExportMemo>> {
        if self.fail_after == Some(self.given) {
            return None;
        }
        let mut batch = Vec::new();
        while batch.len() < max.min(2) {
            let Some(memo) = self.memos.pop_front() else {
                break;
            };
            self.given += 1;
            batch.push(memo);
        }
        Some(batch)
    }

    fn usage(&mut self) -> Option<Months> {
        (!self.usage_fails).then(Months::new)
    }

    fn restart(&mut self) {}

    fn recordings(&self) -> &[Meta] {
        &[]
    }

    fn recording(&mut self, _: RecordingId) -> Result<RecordingBody, OpenError> {
        Err(OpenError::NotFound)
    }
}

fn memo(n: u32, text: Option<&str>) -> ExportMemo {
    use nota_core::outlet::wire::{
        MemoFacts, MemoRecord, MemoStates, OrganiseState, TranscribeState,
    };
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
        transcript: text.map(str::to_owned),
    }
}

fn scripted(fail_after: Option<usize>, usage_fails: bool) -> File {
    File::new(
        b"{\"front\":1,\"memos\":[".to_vec(),
        Box::new(Scripted {
            memos: (1..=5).map(|n| memo(n, Some(HOSTILE))).collect(),
            fail_after,
            given: 0,
            usage_fails,
        }),
    )
}

fn drain(mut file: File, size: usize) -> io::Result<Vec<u8>> {
    let mut all = Vec::new();
    let mut buf = vec![0; size];
    loop {
        let n = file.fill(&mut buf)?;
        if n == 0 {
            return Ok(all);
        }
        all.extend_from_slice(&buf[..n]);
    }
}

#[test]
fn a_buffer_of_any_size_gives_the_same_bytes() {
    let whole = drain(scripted(None, false), 1 << 16).unwrap();
    let v: Value = from_slice(&whole).expect("JSON");
    assert_eq!(v["memos"].as_array().map(Vec::len), Some(5));
    assert_eq!(v["usage"]["months"], json!([]));
    for size in [1, 2, 3, 7, 64, 1000] {
        assert_eq!(
            drain(scripted(None, false), size).unwrap(),
            whole,
            "{size} B"
        );
    }
}

#[test]
fn a_source_that_fails_ends_the_stream_with_an_error_not_a_short_file() {
    for fail_after in [0, 2, 4] {
        let error = drain(scripted(Some(fail_after), false), 4096);
        assert!(error.is_err(), "failing after {fail_after} memos");
    }
    assert!(drain(scripted(None, true), 4096).is_err(), "no usage");
}

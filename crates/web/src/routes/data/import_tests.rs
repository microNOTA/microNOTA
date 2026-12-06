// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `POST /data/import` over real sockets: the file the export writes is read and counted, every
//! refusal has its status and message, the media type and the length are judged before the body, a
//! file of 8 MiB goes through, a cut body is answered, and only this route reads a body above the
//! form limit.
//!
//! Also `an_upload_is_read_before_the_gate_answers_and_a_larger_one_is_413`, the pieces test, the
//! link's pace (1 KiB every 20 ms) and a stall of a third of `K_WEB_IO_TIMEOUT`.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::{Duration, Instant};

use nota_core::outlet::wire::json::{from_slice, Value};
use nota_core::params::{K_IMP_MAX, K_WEB_IO_TIMEOUT};
use nota_core::time::Millis;

use super::super::test_http::{dechunk, get as page};
use crate::backend::WebBackend;
use crate::device::tests::{ts, world, NOW};
use crate::fake::FakeBackend;
use crate::server::Options;
use crate::service::tests::{
    answer, connect, header, run as run_gated, run_open as run, run_open_with as run_with, Running,
};

const MAX: usize = K_IMP_MAX.get() as usize;
const JSON: &str = "application/json";

fn busy() -> FakeBackend {
    let fake = FakeBackend::new(3);
    fake.set_api_agenda(Some(world().agenda), Some(ts(NOW)));
    fake
}

/// The file the device itself writes.
fn export(fake: &FakeBackend) -> Vec<u8> {
    let a = page(fake, "/data/export");
    assert_eq!(a.code, 200);
    dechunk(&a.body)
}

struct Reply {
    code: u16,
    head: String,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        from_slice(&self.body).unwrap_or_else(|e| panic!("JSON: {e}: {:?}", self.text()))
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    fn message(&self) -> String {
        self.json()["message"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }
}

fn head(running: &Running, extra: &str, length: Option<usize>, content_type: &str) -> String {
    let length = length.map_or(String::new(), |n| format!("Content-Length: {n}\r\n"));
    format!(
        "POST /data/import HTTP/1.1\r\nHost: {}\r\nOrigin: http://{}\r\nContent-Type: {content_type}\r\n{length}{extra}\r\n",
        running.host(),
        running.host(),
    )
}

fn reply(stream: TcpStream) -> Reply {
    let (code, head, body) = answer(stream);
    Reply { code, head, body }
}

/// The request as a browser sends it: the head, then the whole body.
fn upload_with(running: &Running, extra: &str, content_type: &str, body: &[u8]) -> Reply {
    let mut stream = connect(
        running.addr(),
        head(running, extra, Some(body.len()), content_type).as_bytes(),
    );
    stream.write_all(body).expect("the body is sent");
    reply(stream)
}

fn upload(running: &Running, body: &[u8]) -> Reply {
    upload_with(running, "", JSON, body)
}

/// Only the head: for the requests the server turns down before it reads a byte of the body.
fn head_only(running: &Running, content_type: &str, length: Option<usize>) -> Reply {
    let text = head(running, "", length, content_type);
    reply(connect(running.addr(), text.as_bytes()))
}

#[test]
fn the_file_the_device_writes_is_read_and_counted() {
    let running = run(busy(), |s| s);
    let file = export(&running.fake);
    let a = upload(&running, &file);
    assert_eq!(a.code, 200, "{}", a.text());
    assert_eq!(header(&a.head, "content-type"), Some(JSON));
    assert_eq!(header(&a.head, "cache-control"), Some("no-store"));
    let v = a.json();
    assert_eq!(v["ok"], true);
    let world = world();
    assert_eq!(v["tasks"].as_u64(), Some(world.agenda.tasks().len() as u64));
    assert_eq!(
        v["events"].as_u64(),
        Some(world.agenda.events().len() as u64)
    );
    let said = a.message();
    assert!(
        said.contains("good data file") && said.ends_with("Nothing has been changed."),
        "{said}"
    );
    // a charset after the media type and any case are fine
    let b = upload_with(&running, "", "Application/JSON; charset=utf-8", &file);
    assert_eq!(b.code, 200, "{}", b.text());
}

#[test]
fn what_cannot_be_read_is_400_and_what_is_not_allowed_is_422() {
    let running = run(busy(), |s| s);
    let file = export(&running.fake);
    let text = String::from_utf8(file.clone()).unwrap();
    let said = |code: u16, body: &[u8], needle: &str| {
        let a = upload(&running, body);
        assert_eq!(a.code, code, "{}", a.text());
        assert_eq!(a.json()["ok"], false);
        assert!(a.message().contains(needle), "{}", a.message());
        a.message()
    };
    said(400, b"not json at all", "not a microNOTA data file");
    said(400, &file[..file.len() / 2], "ends too early");
    said(
        422,
        br#"{"format":2,"kind":"nota-data","agenda":"later"}"#,
        "newer microNOTA",
    );
    said(
        422,
        br#"{"format":1,"kind":"something-else"}"#,
        "not a microNOTA data file",
    );
    said(422, br#"{"format":1,"kind":"nota-data"}"#, "no agenda");
    // an item that breaks a rule is named by its number, never by a word of the file
    let first = text.find("\"priority\":").expect("a priority");
    let end = first + text[first..].find([',', '}']).unwrap();
    let broken = format!("{}\"priority\":9{}", &text[..first], &text[end..]);
    let message = said(422, broken.as_bytes(), ": the priority is not 0 to 5");
    assert!(message.starts_with("Not imported: "), "{message}");
}

#[test]
fn a_refusal_carries_no_word_of_the_file() {
    let running = run(busy(), |s| s);
    let file = String::from_utf8(export(&running.fake)).unwrap();
    let first = file.find("\"priority\":").expect("a priority");
    let end = first + file[first..].find([',', '}']).unwrap();
    let marked = format!("{}\"priority\":9{}", &file[..first], &file[end..])
        .replace("\"title\":\"", "\"title\":\"Secret-word-4711 ");
    assert!(marked.contains("Secret-word-4711"));
    let a = upload(&running, marked.as_bytes());
    assert_eq!(a.code, 422, "{}", a.text());
    assert!(!a.text().contains("Secret-word-4711"), "{}", a.text());
    assert!(!a.head.contains("Secret-word-4711"));
}

#[test]
fn the_media_type_and_the_length_are_judged_before_the_body() {
    let running = run(busy(), |s| s);
    for ctype in [
        "text/plain",
        "application/x-www-form-urlencoded",
        "application/jsonx",
    ] {
        let a = head_only(&running, ctype, Some(100));
        assert_eq!(a.code, 415, "{ctype}");
    }
    assert_eq!(
        head_only(&running, JSON, Some(0)).code,
        400,
        "an empty body"
    );
    assert_eq!(head_only(&running, JSON, None).code, 400, "no length");
    assert_eq!(head_only(&running, JSON, Some(MAX + 1)).code, 413);
    let chunked = format!(
        "POST /data/import HTTP/1.1\r\nHost: {}\r\nContent-Type: {JSON}\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
        running.host()
    );
    assert_eq!(reply(connect(running.addr(), chunked.as_bytes())).code, 400);
    // none of them was an upload that was read: the page still answers afterwards
    assert_eq!(page(&running.fake, "/data").code, 200);
}

#[test]
fn a_file_of_the_largest_size_goes_through_in_pieces() {
    let running = run(busy(), |s| s);
    let front = br#"{"format":1,"kind":"nota-data","device":"nota-1","agenda":{"tasks":[],"events":[],"projects":[],"tags":[],"questions":[]},"memos":[""#;
    let back = br#""],"usage":{}}"#;
    let mut body = front.to_vec();
    body.resize(MAX - back.len(), b'x');
    body.extend_from_slice(back);
    assert_eq!(body.len(), MAX);
    let started = Instant::now();
    let a = upload(&running, &body);
    eprintln!(
        "{MAX} B uploaded over loopback, read, checked and answered in {:?} (host)",
        started.elapsed()
    );
    assert_eq!(a.code, 200, "{}", a.text());
    assert_eq!(a.json()["tasks"], 0);
    // one byte more is refused by its length alone
    assert_eq!(head_only(&running, JSON, Some(MAX + 1)).code, 413);
}

#[test]
fn only_this_route_reads_a_body_above_the_form_limit() {
    let running = run(busy(), |s| s);
    let junk = vec![b' '; 9 * 1024];
    // the import reads it (all spaces: an empty document)
    assert_eq!(upload(&running, &junk).code, 400);
    // a form does not: 413 before the body
    let form = format!(
        "POST /settings/zone HTTP/1.1\r\nHost: {}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n",
        running.host(),
        junk.len()
    );
    assert_eq!(reply(connect(running.addr(), form.as_bytes())).code, 413);
}

#[test]
fn a_get_is_405_and_names_post() {
    let running = run(busy(), |s| s);
    let a = page(&running.fake, "/data/import");
    assert_eq!((a.code, a.header("allow")), (405, Some("POST")));
    let head = format!(
        "GET /data/import HTTP/1.1\r\nHost: {}\r\n\r\n",
        running.host()
    );
    assert_eq!(reply(connect(running.addr(), head.as_bytes())).code, 405);
}

#[test]
fn a_cross_site_upload_is_refused_and_its_body_is_still_taken() {
    let running = run(busy(), |s| s);
    let file = export(&running.fake);
    let text = head(&running, "", Some(file.len()), JSON).replace(
        &format!("Origin: http://{}", running.host()),
        "Origin: http://evil.example",
    );
    let mut stream = connect(running.addr(), text.as_bytes());
    stream.write_all(&file).expect("the whole body goes");
    let a = reply(stream);
    assert_eq!(a.code, 403, "{}", a.text());
    let cross = "Sec-Fetch-Site: cross-site\r\n";
    assert_eq!(upload_with(&running, cross, JSON, &file).code, 403);
    let same = "Sec-Fetch-Site: same-origin\r\n";
    assert_eq!(upload_with(&running, same, JSON, &file).code, 200);
}

#[test]
fn a_cut_body_is_answered_and_the_server_goes_on() {
    let running = run(busy(), |s| s);
    let file = export(&running.fake);
    // half of it, then the sending side closes (a browser that lost its tab)
    let mut stream = connect(
        running.addr(),
        head(&running, "", Some(file.len()), JSON).as_bytes(),
    );
    stream.write_all(&file[..file.len() / 2]).expect("half");
    stream.shutdown(Shutdown::Write).expect("closed");
    let a = reply(stream);
    assert_eq!(a.code, 400);
    assert!(a.message().contains("ends too early"), "{}", a.message());
    assert_eq!(page(&running.fake, "/data").code, 200);
    assert_eq!(upload(&running, &file).code, 200);
}

/// Sends `file` in pieces of `piece` bytes with `pause` between them, as a slow link delivers it
/// (the board's first run read 527 KB at the Wi-Fi's pace and ended "too early").
fn paced(running: &Running, file: &[u8], piece: usize, pause: Duration) -> Reply {
    let mut stream = connect(
        running.addr(),
        head(running, "", Some(file.len()), JSON).as_bytes(),
    );
    stream.set_nodelay(true).expect("no delay");
    for part in file.chunks(piece) {
        stream.write_all(part).expect("a piece");
        std::thread::sleep(pause);
    }
    reply(stream)
}

#[test]
fn the_pieces_a_link_delivers_change_nothing() {
    let running = run(busy(), |s| s);
    let file = export(&running.fake);
    let whole = upload(&running, &file).json();
    assert_eq!(whole["ok"], true);
    for piece in [1, 7, 512, 2_048] {
        // one byte at a time is slow: only a prefix of the file goes that way, then the rest
        let (first, rest) = file.split_at(file.len().min(300));
        let mut stream = connect(
            running.addr(),
            head(&running, "", Some(file.len()), JSON).as_bytes(),
        );
        stream.set_nodelay(true).expect("no delay");
        for part in first.chunks(piece.min(first.len())) {
            stream.write_all(part).expect("a piece");
        }
        stream.write_all(rest).expect("the rest");
        let a = reply(stream);
        assert_eq!(a.code, 200, "pieces of {piece}: {}", a.text());
        assert_eq!(a.json(), whole, "pieces of {piece}");
    }
}

#[test]
fn an_upload_at_the_pace_of_the_link_is_read_whole() {
    let running = run(busy(), |s| s);
    let mut file = export(&running.fake);
    // a file of about 64 KiB, so that the link's pace is what the upload is made of
    file.resize(64 * 1024, b' ');
    let started = Instant::now();
    let a = paced(&running, &file, 1_024, Duration::from_millis(20));
    eprintln!(
        "{} B in pieces of 1 KiB every 20 ms: answered in {:?}",
        file.len(),
        started.elapsed()
    );
    assert_eq!(a.code, 200, "{}", a.text());
    assert_eq!(a.json()["ok"], true);
}

#[test]
fn a_stall_shorter_than_the_io_timeout_ends_nothing() {
    let running = run(busy(), |s| s);
    let file = export(&running.fake);
    let (first, rest) = file.split_at(file.len() / 2);
    let mut stream = connect(
        running.addr(),
        head(&running, "", Some(file.len()), JSON).as_bytes(),
    );
    stream.write_all(first).expect("half");
    // the server's read timeout is `K_WEB_IO_TIMEOUT` per read: a wait of a third of it is no cut
    std::thread::sleep(Duration::from_millis(K_WEB_IO_TIMEOUT.get() / 3));
    stream.write_all(rest).expect("the rest");
    let a = reply(stream);
    assert_eq!(a.code, 200, "{}", a.text());
    assert_eq!(a.json()["ok"], true);
}

/// A server whose wait for the first byte of a body is 300 ms, so that the tests of the total
/// deadline take seconds.
fn quick() -> Running {
    let options = Options {
        io_timeout: Duration::from_millis(300),
    };
    run_with(busy(), options, |s| s)
}

/// The data file padded to 16 KiB: its deadline is 300 ms + 2 s at `K_IMP_RATE`.
fn padded(running: &Running) -> Vec<u8> {
    let mut file = export(&running.fake);
    file.resize(16 * 1024, b' ');
    file
}

#[test]
fn a_wait_longer_than_the_io_timeout_inside_the_deadline_ends_nothing() {
    let running = quick();
    let file = padded(&running);
    let (first, rest) = file.split_at(file.len() / 2);
    let mut stream = connect(
        running.addr(),
        head(&running, "", Some(file.len()), JSON).as_bytes(),
    );
    stream.write_all(first).expect("half");
    // twice the I/O timeout, as the board's one stall was the whole of it
    std::thread::sleep(Duration::from_millis(700));
    stream.write_all(rest).expect("the rest");
    let a = reply(stream);
    assert_eq!(a.code, 200, "{}", a.text());
    assert_eq!(a.json()["ok"], true);
}

#[test]
fn a_body_that_stops_for_good_is_told_the_upload_stopped() {
    let running = quick();
    let file = padded(&running);
    let mut stream = connect(
        running.addr(),
        head(&running, "", Some(file.len()), JSON).as_bytes(),
    );
    stream.write_all(&file[..file.len() / 2]).expect("half");
    let started = Instant::now();
    let a = reply(stream);
    let waited = started.elapsed();
    assert_eq!(a.code, 400, "{}", a.text());
    assert_eq!(a.message(), "The upload stopped.");
    // the deadline is 300 ms + 16 KiB at 8 KiB/s: not the 300 ms of one read, not much more
    assert!(waited > Duration::from_millis(1_500), "{waited:?}");
    assert!(waited < Duration::from_secs(5), "{waited:?}");
    assert_eq!(page(&running.fake, "/data").code, 200);
}

#[test]
fn a_browser_that_sends_nothing_gets_the_io_timeout() {
    let running = quick();
    let file = padded(&running);
    let stream = connect(
        running.addr(),
        head(&running, "", Some(file.len()), JSON).as_bytes(),
    );
    let started = Instant::now();
    let a = reply(stream);
    let waited = started.elapsed();
    assert_eq!(a.code, 400, "{}", a.text());
    assert_eq!(a.message(), "The upload stopped.");
    assert!(waited < Duration::from_millis(1_500), "{waited:?}");
}

fn sink(running: &Running, query: &str, body: &[u8]) -> Reply {
    let mut stream = connect(
        running.addr(),
        format!(
            "POST /data/import?{query} HTTP/1.1\r\nHost: {}\r\nContent-Type: {JSON}\r\n\
             Content-Length: {}\r\n\r\n",
            running.host(),
            body.len()
        )
        .as_bytes(),
    );
    stream.write_all(body).expect("the body");
    reply(stream)
}

/// The probe reads and drops a body and reports the reads; it changes the power-save
/// mode for the request only, and plans nothing.
#[test]
fn the_probe_sinks_a_body_and_reports_how_it_arrived() {
    let running = run(busy(), |s| s);
    let body = vec![b'x'; 100 * 1024];
    let a = sink(&running, "probe=sink", &body);
    assert_eq!(a.code, 200, "{}", a.text());
    let said = a.json();
    assert_eq!(said["ok"], true);
    assert_eq!(said["bytes"], 100 * 1024);
    assert!(said["reads"].as_u64().unwrap_or(0) >= 25, "{said}");
    assert!(said["wait_ms"].as_u64().is_some() && said["gap_ms"].as_u64().is_some());
    assert!(running.fake.import_kept().is_none(), "nothing is planned");
    assert_eq!(running.fake.probe_modes(), ["keep", "min"]);
    let a = sink(&running, "probe=sink&ps=none", &body[..1_000]);
    assert_eq!(a.json()["ps_set"], "none");
    assert_eq!(
        running.fake.probe_modes()[2..],
        ["none", "min"],
        "the mode is set, then put back"
    );
}

#[test]
fn a_connection_dropped_in_the_body_ends_only_itself() {
    let running = run(busy(), |s| s);
    let file = export(&running.fake);
    {
        let mut stream = connect(
            running.addr(),
            head(&running, "", Some(file.len()), JSON).as_bytes(),
        );
        stream.write_all(&file[..100]).expect("a little");
    }
    assert_eq!(upload(&running, &file).code, 200);
}

#[test]
fn the_password_comes_first_and_a_session_may_upload() {
    let fake = busy();
    fake.set_password("correct horse battery")
        .expect("password set");
    let running = run_gated(fake, |s| s);
    let file = export(&running.fake);
    let a = upload(&running, &file);
    assert_eq!(a.code, 303, "{}", a.text());
    assert_eq!(header(&a.head, "location"), Some("/login"));
    let cookie = running
        .fake
        .open_session(Millis::new(0))
        .expect("a session");
    let b = upload_with(
        &running,
        &format!("Cookie: nota_s={cookie}\r\n"),
        JSON,
        &file,
    );
    assert_eq!(b.code, 200, "{}", b.text());
}

#[test]
fn a_continue_is_answered_before_the_body() {
    let running = run(busy(), |s| s);
    let file = export(&running.fake);
    let mut stream = connect(
        running.addr(),
        head(&running, "Expect: 100-continue\r\n", Some(file.len()), JSON).as_bytes(),
    );
    let mut first = [0u8; 25];
    stream.read_exact(&mut first).expect("the interim answer");
    assert_eq!(&first, b"HTTP/1.1 100 Continue\r\n\r\n");
    stream.write_all(&file).expect("the body");
    assert_eq!(reply(stream).code, 200);
}

#[test]
fn the_answer_is_json_with_ok_and_message_for_the_script() {
    let running = run(busy(), |s| s);
    let v = upload(&running, b"{").json();
    assert_eq!(v["ok"], false);
    assert!(v["message"].is_string());
    assert_eq!(v.as_object().map(|o| o.len()), Some(2));
}

// --- the preview and the apply ---------------------------------------------

use nota_core::agenda::model::Agenda;
use nota_core::data::import::Mode;
use nota_core::params::K_IMP_HOLD;
use nota_core::web::WebReply;

use super::super::test_http::post;
use crate::backend::PreviewError;

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const MARK: &str = "<i>Mark-4711 ";

/// A device with nothing on its list.
fn empty() -> FakeBackend {
    let fake = FakeBackend::new(3);
    fake.set_api_agenda(Some(Agenda::new()), Some(ts(NOW)));
    fake
}

/// The device's own file with a marked word in front of every title.
fn marked(fake: &FakeBackend) -> Vec<u8> {
    String::from_utf8(export(fake))
        .unwrap()
        .replace("\"title\":\"", &format!("\"title\":\"{MARK}"))
        .into_bytes()
}

fn preview_of(fake: &FakeBackend, file: &[u8]) -> crate::backend::Kept {
    let checked = nota_core::data::import::read(file).expect("the file reads");
    fake.import_preview(checked).expect("a plan")
}

fn apply(fake: &FakeBackend, headers: &str, body: &str) -> super::super::test_http::Answer {
    post(fake, "/data/import/apply", headers, body)
}

#[test]
fn an_accepted_file_names_its_preview_and_the_plan_is_kept() {
    let running = run(busy(), |s| s);
    let file = export(&running.fake);
    let a = upload(&running, &file);
    assert_eq!(a.code, 200, "{}", a.text());
    assert_eq!(a.json()["next"], "/data/import/preview");
    let kept = running.fake.import_kept().expect("a plan is kept");
    assert_eq!(kept.number, 1);
    let shown = page(&running.fake, "/data/import/preview");
    assert_eq!(shown.code, 200);
    let html = shown.text();
    assert!(html.contains("Import preview"), "{html}");
    assert!(html.contains("Download the current data first"), "{html}");
    assert!(html.contains("href=\"/data/export\""), "{html}");
    assert!(html.contains("action=\"/data/import/apply\""), "{html}");
    // a second file replaces the first
    upload(&running, &file);
    assert_eq!(running.fake.import_kept().map(|k| k.number), Some(2));
}

#[test]
fn a_file_the_device_cannot_plan_yet_is_503_and_nothing_is_kept() {
    let fake = FakeBackend::new(3);
    let running = run(fake, |s| s);
    let file = export(&busy());
    let a = upload(&running, &file);
    assert_eq!(a.code, 503, "{}", a.text());
    assert_eq!(a.json()["ok"], false);
    assert!(a.message().contains("still reading"), "{}", a.message());
    assert!(running.fake.import_kept().is_none());
    let checked = nota_core::data::import::read(&file[..]).unwrap();
    assert_eq!(
        running.fake.import_preview(checked).unwrap_err(),
        PreviewError::Busy
    );
}

#[test]
fn a_merge_lists_what_it_leaves_out_escaped_and_leaves_the_settings_box_unticked() {
    let fake = busy();
    let file = marked(&fake);
    let kept = preview_of(&fake, &file);
    assert_eq!(kept.plan.mode(), Mode::Merge);
    assert!(
        kept.plan.skipped_len() > 0,
        "the file's items are on the list"
    );
    let html = page(&fake, "/data/import/preview").text();
    assert!(html.contains("&lt;i&gt;Mark-4711"), "{html}");
    assert!(!html.contains(MARK), "a title is escaped");
    assert!(html.contains("Left out"), "{html}");
    assert!(html.contains("Added"), "{html}");
    assert!(html.contains("Updated"), "{html}");
    assert!(html.contains("merged into it"), "{html}");
    assert!(html.contains("name=\"settings\" value=\"1\""), "{html}");
    assert!(
        !html.contains("name=\"settings\" value=\"1\" checked"),
        "a merge leaves the settings box unticked: {html}"
    );
}

#[test]
fn a_restore_ticks_the_settings_box() {
    let source = busy();
    let file = export(&source);
    let fake = empty();
    let kept = preview_of(&fake, &file);
    assert_eq!(kept.plan.mode(), Mode::Restore);
    let html = page(&fake, "/data/import/preview").text();
    assert!(html.contains("restored as it is"), "{html}");
    assert!(
        html.contains("name=\"settings\" value=\"1\" checked"),
        "a restore ticks the settings box: {html}"
    );
}

#[test]
fn the_apply_hands_the_plan_over_once_and_asks_for_the_secrets() {
    let source = busy();
    let file = export(&source);
    let fake = empty();
    let kept = preview_of(&fake, &file);
    let body = format!("plan={}&settings=1", kept.number);
    let a = apply(&fake, SAME, &body);
    assert_eq!(a.code, 200, "{}", a.text());
    let html = a.text();
    for needle in [
        "Imported",
        "The settings of the file are applied.",
        "/settings/transcription#transcription",
        "/settings/connections#outlet",
        "/settings/wifi#network",
        "The transcription key",
        "The outlet&#39;s token",
        "The Wi-Fi passwords",
    ] {
        assert!(html.contains(needle), "{needle}: {html}");
    }
    let applied = fake.imports_applied();
    assert_eq!(applied.len(), 1);
    assert!(applied[0].1, "the box was ticked");
    // the plan is used up: the same form again is stale, and nothing is applied twice
    let again = apply(&fake, SAME, &body);
    assert_eq!(again.code, 409, "{}", again.text());
    assert!(again.text().contains("The list changed. Preview again."));
    assert_eq!(fake.imports_applied().len(), 1);
}

#[test]
fn the_box_left_unticked_applies_no_settings() {
    let fake = busy();
    let kept = preview_of(&fake, &export(&fake));
    let a = apply(&fake, SAME, &format!("plan={}", kept.number));
    assert_eq!(a.code, 200, "{}", a.text());
    assert!(!a.text().contains("The settings of the file are applied."));
    assert!(!fake.imports_applied()[0].1);
}

#[test]
fn a_stale_plan_is_refused_and_nothing_is_applied() {
    let fake = busy();
    let kept = preview_of(&fake, &export(&fake));
    fake.bump_import_seq();
    let a = apply(&fake, SAME, &format!("plan={}", kept.number));
    assert_eq!(a.code, 409, "{}", a.text());
    assert!(a.text().contains("The list changed. Preview again."));
    assert!(a.text().contains("Choose the file again"));
    assert!(fake.imports_applied().is_empty());
    assert!(fake.import_kept().is_none(), "a stale plan is dropped");
}

#[test]
fn a_plan_is_kept_for_the_hold_and_not_longer() {
    let fake = busy();
    let kept = preview_of(&fake, &export(&fake));
    fake.advance_import_clock(K_IMP_HOLD);
    assert!(
        fake.import_kept().is_some(),
        "exactly the hold is still fine"
    );
    fake.advance_import_clock(Millis::new(1));
    assert!(fake.import_kept().is_none());
    let shown = page(&fake, "/data/import/preview").text();
    assert!(
        shown.contains("The list changed. Preview again."),
        "{shown}"
    );
    let a = apply(&fake, SAME, &format!("plan={}", kept.number));
    assert_eq!(a.code, 409, "{}", a.text());
    assert!(fake.imports_applied().is_empty());
}

#[test]
fn a_preview_replaced_since_cannot_be_applied_from_the_old_form() {
    let fake = busy();
    let file = export(&fake);
    let first = preview_of(&fake, &file);
    let second = preview_of(&fake, &file);
    assert_ne!(first.number, second.number);
    let old = apply(&fake, SAME, &format!("plan={}", first.number));
    assert_eq!(old.code, 409);
    assert!(fake.imports_applied().is_empty());
    assert_eq!(
        apply(&fake, SAME, &format!("plan={}", second.number)).code,
        200
    );
    assert_eq!(apply(&fake, SAME, "").code, 409, "no plan named");
    assert_eq!(apply(&fake, SAME, "plan=abc").code, 409);
}

#[test]
fn a_cross_site_apply_is_refused_and_keeps_the_plan() {
    let fake = busy();
    let kept = preview_of(&fake, &export(&fake));
    let body = format!("plan={}", kept.number);
    let a = apply(&fake, "Sec-Fetch-Site: cross-site\r\n", &body);
    assert_eq!(a.code, 403, "{}", a.text());
    assert!(fake.imports_applied().is_empty());
    assert!(fake.import_kept().is_some());
}

#[test]
fn a_card_that_refuses_the_record_says_so_and_keeps_the_plan() {
    let fake = busy();
    let kept = preview_of(&fake, &export(&fake));
    fake.set_import_reply(Some(WebReply::Failed));
    let a = apply(&fake, SAME, &format!("plan={}", kept.number));
    assert_eq!(a.code, 503, "{}", a.text());
    assert!(a.text().contains("Nothing was changed."));
    assert!(fake.import_kept().is_some(), "it can be tried again");
}

#[test]
fn the_apply_is_post_only_and_the_preview_get_only() {
    let fake = busy();
    let a = page(&fake, "/data/import/apply");
    assert_eq!((a.code, a.header("allow")), (405, Some("POST")));
    let b = post(&fake, "/data/import/preview", SAME, "");
    assert_eq!(b.code, 405);
}

#[test]
fn no_plan_means_the_preview_says_to_start_again() {
    let fake = busy();
    let a = page(&fake, "/data/import/preview");
    assert_eq!(a.code, 200);
    assert!(a.text().contains("The list changed. Preview again."));
}

#[test]
fn a_file_with_nothing_new_offers_no_import() {
    let fake = busy();
    let file = export(&fake);
    // the same file with the settings taken out: nothing to add, update or apply
    let text = String::from_utf8(file).unwrap();
    let start = text.find("\"settings\":").expect("settings");
    let open = start + text[start..].find('{').unwrap();
    let mut depth = 0;
    let mut end = open;
    for (i, c) in text[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = open + i;
                    break;
                }
            }
            _ => {}
        }
    }
    let bare = format!("{}{{}}{}", &text[..open], &text[end + 1..]);
    let kept = preview_of(&fake, bare.as_bytes());
    assert!(!kept.plan.changes_agenda());
    let html = page(&fake, "/data/import/preview").text();
    assert!(html.contains("the list stays as it is"), "{html}");
    assert!(!html.contains("action=\"/data/import/apply\""), "{html}");
}

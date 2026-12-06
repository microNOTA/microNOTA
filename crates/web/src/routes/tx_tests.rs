// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The transcript on the page: the detail's block, the `.txt` download, the list's marks.

use nota_core::format::fmt_recorded;
use nota_core::time::UnixSecs;
use nota_core::transcribe::answer::{Class, NetKind};
use nota_core::transcribe::state::{MemoState, Reason};

use super::test_http::*;
use super::*;
use crate::backend::Transcript;
use crate::fake::FakeBackend;
use crate::http;

const SAME_ORIGIN: &str = "Sec-Fetch-Site: same-origin\r\n";

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("id")
}

fn transcript(text: &str) -> Transcript {
    Transcript {
        text: text.to_string(),
        at: Some(UnixSecs::new(1_792_000_000)),
        model: "gpt-transcribe".to_string(),
    }
}

/// The row of memo `n` on the first page of the list.
fn row_of(html: &str, n: u32) -> String {
    let start = html
        .find(&format!("<li><a class=\"row\" href=\"/r/{n}\""))
        .expect("row");
    let end = start + html[start..].find("</li>").expect("end of row");
    html[start..end].to_string()
}

#[test]
fn the_detail_shows_the_transcript_in_paragraphs_with_when_and_model() {
    let fake = FakeBackend::new(10);
    let at = UnixSecs::new(1_792_000_000);
    fake.set_transcript(
        id(7),
        transcript("Buy milk.\nAnd eggs.\r\n\r\n\r\n  Call Anna at five.  \n\n"),
    );
    let answer = get(&fake, "/r/7");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    let when = fmt_recorded(Some(at), &fake.settings().tz()).expect("date");
    assert!(
        html.contains(&format!(
            "<p class=\"meta\">Transcribed {when} · gpt-transcribe</p><div class=\"tx\"><p>Buy milk.\nAnd eggs.</p><p>Call Anna at five.</p></div>"
        )),
        "{html}"
    );
    assert!(html.contains(
        "<p class=\"actions\"><a class=\"button\" href=\"/r/7.txt\" download>Download transcript</a></p>"
    ));
    assert!(!html.contains("Not transcribed"));
    assert!(!html.contains("The transcript comes with a later feature"));
    // The audio's own download stays.
    assert!(html.contains("<a class=\"button\" href=\"/r/7.wav?dl=1\" download>Download</a>"));
}

#[test]
fn the_line_of_when_and_model_leaves_out_what_is_unknown() {
    let fake = FakeBackend::new(10);
    let mut no_clock = transcript("Hello.");
    no_clock.at = None;
    fake.set_transcript(id(7), no_clock.clone());
    assert!(get(&fake, "/r/7")
        .text()
        .contains("<p class=\"meta\">Transcribed · gpt-transcribe</p>"));
    no_clock.model.clear();
    fake.set_transcript(id(7), no_clock);
    assert!(get(&fake, "/r/7")
        .text()
        .contains("<p class=\"meta\">Transcribed</p>"));
}

/// The transcript is user content; markup in it, in the model id or in a failure
/// reason never becomes markup of the page, on the detail and in the list.
#[test]
fn a_hostile_transcript_is_escaped_everywhere() {
    let fake = FakeBackend::new(10);
    let plain_detail = get(&fake, "/r/7").text();
    let plain_list = get(&fake, "/").text();
    let hostile = "<script>alert(1)</script> <img src=x onerror=alert(2)> & \"quoted\" 'single' </p><a href=\"javascript:x\">";
    let mut body = transcript(hostile);
    body.model = "<b>m</b>".to_string();
    fake.set_transcript(id(7), body.clone());
    fake.set_transcript(id(10), body);

    let detail = get(&fake, "/r/7").text();
    assert_eq!(
        detail.matches("<script").count(),
        plain_detail.matches("<script").count(),
        "{detail}"
    );
    for markup in ["<img", "<a href=\"javascript", "<b>", "</p><a"] {
        assert_eq!(
            detail.matches(markup).count(),
            plain_detail.matches(markup).count(),
            "{markup}"
        );
    }
    assert!(detail.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(detail.contains("&lt;b&gt;m&lt;/b&gt;"));
    assert!(detail.contains("&amp; "));

    let list = get(&fake, "/").text();
    assert_eq!(
        list.matches("<script").count(),
        plain_list.matches("<script").count()
    );
    assert_eq!(
        list.matches("<img").count(),
        plain_list.matches("<img").count()
    );
    assert!(row_of(&list, 10).contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
}

/// The download is the file as stored, named like the recording's download, and a
/// browser never shows it as a page.
#[test]
fn the_txt_download_is_the_stored_text_named_by_date() {
    let fake = FakeBackend::new(5);
    let text = "<script>alert(1)</script>\nZwei Äpfel, fünf Birnen.\n\nEnde.\n";
    fake.set_transcript(id(5), transcript(text));
    fake.set_transcript(id(1), transcript("Undated."));
    let answer = get(&fake, "/r/5.txt");
    assert_eq!(answer.code, 200);
    assert_eq!(
        answer.header("content-type"),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(
        answer.header("content-disposition"),
        Some(
            format!(
                "attachment; filename=\"{} 2026-10-21 1403.txt\"",
                nota_core::params::K_DOWNLOAD_PREFIX
            )
            .as_str()
        )
    );
    assert_eq!(answer.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    assert_eq!(answer.body, text.as_bytes());
    assert_eq!(
        answer.header("content-length"),
        Some(text.len().to_string().as_str())
    );
    assert_eq!(
        get(&fake, "/r/1.txt").header("content-disposition"),
        Some(
            format!(
                "attachment; filename=\"{} R0000001.txt\"",
                nota_core::params::K_DOWNLOAD_PREFIX
            )
            .as_str()
        )
    );
    assert_eq!(post(&fake, "/r/5.txt", SAME_ORIGIN, "").code, 405);
}

#[test]
fn no_transcript_no_download() {
    let fake = FakeBackend::new(5);
    let none = get(&fake, "/r/4.txt");
    assert_eq!(none.code, 404);
    assert!(none.text().contains(strings::TRANSCRIPT_NOT_FOUND));
    for state in [
        MemoState::Queued,
        MemoState::Working,
        MemoState::NoSpeech,
        MemoState::Failed(Reason::RejectedAudio),
    ] {
        fake.set_tx_state(id(4), state);
        assert_eq!(get(&fake, "/r/4.txt").code, 404, "{state:?}");
    }
    assert_eq!(get(&fake, "/r/6.txt").code, 404, "no such memo");
    assert!(get(&fake, "/r/6.txt")
        .text()
        .contains(strings::RECORDING_NOT_FOUND));
    fake.set_capturing(Some(id(6)));
    assert_eq!(get(&fake, "/r/6.txt").code, 404, "being captured");
}

/// Without a transcript the block says where the memo stands.
#[test]
fn the_block_says_the_state_when_there_is_no_transcript() {
    let fake = FakeBackend::new(5);
    let button = |label: &str| {
        format!(
            "<form method=\"post\" action=\"/r/4/again\"><button type=\"submit\">{label}</button></form>"
        )
    };
    for (state, words, action) in [
        (
            MemoState::NotQueued,
            "Not transcribed",
            button("Process again"),
        ),
        (MemoState::Queued, "Waiting for Wi-Fi", String::new()),
        (MemoState::Working, "Uploading…", String::new()),
        (MemoState::NoSpeech, "No speech", button("Process again")),
        (
            MemoState::Failed(Reason::RejectedAudio),
            "Failed: Rejected audio",
            button("Process again"),
        ),
        (
            MemoState::Failed(Reason::service("rate_limit_exceeded")),
            "Failed: rate_limit_exceeded",
            button("Process again"),
        ),
    ] {
        fake.set_tx_state(id(4), state);
        let html = get(&fake, "/r/4").text();
        assert!(
            html.contains(&format!(
                "<span>TRANSCRIPT</span></div><p class=\"dim\">{words}</p>{action}</section>"
            )),
            "{state:?}: {html}"
        );
        assert!(!html.contains("class=\"tx\""));
        assert!(!html.contains("Download transcript"));
        assert!(
            html.contains("href=\"/r/4/delete\""),
            "delete stays: {state:?}"
        );
    }
}

/// A queued memo whose try failed says that it will be tried again and why;
/// a memo not tried yet still waits for Wi-Fi.
#[test]
fn a_queued_memo_after_a_failed_try_says_it_will_retry_and_why() {
    let fake = FakeBackend::new(5);
    fake.set_tx_state(id(4), MemoState::Queued);
    let html = get(&fake, "/r/4").text();
    assert!(
        html.contains("<p class=\"dim\">Waiting for Wi-Fi</p>"),
        "{html}"
    );
    fake.set_tx_retry(id(4), Class::http(503));
    let html = get(&fake, "/r/4").text();
    assert!(
        html.contains(
            "<p class=\"dim\">Will retry: the service answered with an error (http-503).</p>"
        ),
        "{html}"
    );
    assert!(!html.contains("Waiting for Wi-Fi"));
}

/// A memo being uploaded can be deleted from the
/// page, and the transcript files go with a memo.
#[test]
fn a_working_memo_can_be_deleted_and_takes_its_state_with_it() {
    let fake = FakeBackend::new(5);
    fake.set_tx_state(id(4), MemoState::Working);
    let html = get(&fake, "/r/4/delete?page=1");
    assert_eq!(html.code, 200);
    let deleted = post(&fake, "/r/4/delete", SAME_ORIGIN, "page=1");
    assert_eq!(deleted.code, 303);
    assert_eq!(deleted.header("location"), Some("/?page=1&msg=deleted"));
    assert_eq!(get(&fake, "/r/4").code, 404);

    fake.set_transcript(id(3), transcript("Done text."));
    assert_eq!(post(&fake, "/r/3/delete", SAME_ORIGIN, "page=1").code, 303);
    assert_eq!(get(&fake, "/r/3.txt").code, 404);
}

/// One of a row's state icons as the page writes it.
fn icon(shape: &str, step: &str, words: &str) -> String {
    format!(
        "<span class=\"st {shape}\" data-step=\"{step}\" title=\"{words}\"><span class=\"vh\">{words}</span></span>"
    )
}

/// A row's first icon is the transcription, in the shape and the words of
/// its state; a set-aside memo has an icon of its own, not the failed one.
#[test]
fn rows_carry_the_transcription_icon_of_their_state() {
    let fake = FakeBackend::new(10);
    fake.set_tx_state(id(10), MemoState::Queued);
    fake.set_tx_state(id(9), MemoState::Working);
    fake.set_tx_state(id(8), MemoState::NoSpeech);
    fake.set_tx_state(id(7), MemoState::Failed(Reason::RejectedAudio));
    fake.set_tx_state(
        id(6),
        MemoState::SetAside(Reason::Transient(Class::Net(NetKind::Timeout))),
    );
    fake.set_transcript(
        id(5),
        transcript("Remember to call\nthe   plumber   about the drip."),
    );
    let html = get(&fake, "/").text();
    for (n, shape, words) in [
        (10, "wait", "Transcription: waiting"),
        (9, "work", "Transcription: working"),
        (8, "nosp", "Transcription: no speech"),
        (7, "fail", "Transcription: failed (Rejected audio)"),
        (6, "aside", "Transcription: set aside"),
        (5, "done", "Transcription: done"),
        (4, "none", "Transcription: not queued"),
    ] {
        let row = row_of(&html, n);
        assert!(
            row.contains(&format!("<span class=\"r\">{}", icon(shape, "tx", words))),
            "{n}: {row}"
        );
        assert_eq!(row.matches("data-step=\"tx\"").count(), 1, "{n}: {row}");
    }
    // The set-aside row says nothing of the failure, and no state is a badge in words any more.
    let aside = row_of(&html, 6);
    assert!(
        !aside.contains("net-timeout") && !aside.contains("failed"),
        "{aside}"
    );
    assert!(!html.contains("<span class=\"s dim\">queued"), "{html}");
    // A done memo shows its first words under the date; every other row only the date.
    assert!(row_of(&html, 5)
        .contains("<span class=\"s\">Remember to call the plumber about the drip.</span>"));
    let plain = row_of(&html, 4);
    assert!(
        plain.contains("<span class=\"s dim\">Wed 21 Oct"),
        "{plain}"
    );
    assert_eq!(plain.matches("<span class=\"s ").count(), 1, "{plain}");
    assert!(!plain.contains("<span class=\"s\">"), "{plain}");
    // The row still opens the detail and the date stays.
    assert!(row_of(&html, 10).contains("Wed 21 Oct 14:03"));
}

/// The key under the list names each shape in words, and says which icon is which.
#[test]
fn the_list_has_a_key_of_the_icons() {
    let html = get(&FakeBackend::new(3), "/").text();
    let key = &html[html.find("<ul class=\"stkey\">").expect("the key")..];
    for (shape, words) in [
        ("none", "Not queued, not organised"),
        ("wait", "Waiting"),
        ("work", "Working"),
        ("done", "Done"),
        ("fail", "Failed"),
        ("aside", "Set aside"),
        ("nosp", "No speech"),
    ] {
        assert!(
            key.contains(&format!(
                "<li><span class=\"st {shape}\" aria-hidden=\"true\"></span>{words}</li>"
            )),
            "{shape}"
        );
    }
    assert!(
        html.contains("The first icon of a memo is its transcription, the second its organising.")
    );
    let none = get(&FakeBackend::new(0), "/").text();
    assert!(!none.contains("stkey"), "no key over an empty list");
}

#[test]
fn a_long_transcript_shows_a_short_first_line() {
    let fake = FakeBackend::new(3);
    let words = "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar";
    fake.set_transcript(id(3), transcript(words));
    let row = row_of(&get(&fake, "/").text(), 3);
    let start = row.find("<span class=\"s\">").expect("first words") + 16;
    let shown = &row[start..start + row[start..].find("</span>").expect("end")];
    assert!(shown.ends_with('…'), "{shown}");
    assert!(shown.chars().count() <= 81, "{shown}");
    let kept = shown.trim_end_matches('…');
    assert!(words.starts_with(kept), "{shown}");
    assert!(
        words[kept.len()..].starts_with(' '),
        "cut at a word: {shown}"
    );
}

/// The required methods of [`WebBackend`] over a fake, for a backend that overrides none of the
/// transcription ones.
macro_rules! delegate_required {
    () => {
        fn list(
            &self,
            offset: usize,
            count: usize,
        ) -> Result<crate::backend::ListPage, BackendError> {
            self.inner.list(offset, count)
        }
        fn open(&self, id: RecordingId) -> Result<RecordingBody, OpenError> {
            self.inner.open(id)
        }
        fn delete(&self, id: RecordingId) -> WebReply {
            self.inner.delete(id)
        }
        fn status(&self) -> crate::backend::Status {
            self.inner.status()
        }
        fn settings(&self) -> crate::backend::SettingsView {
            self.inner.settings()
        }
        fn change(&self, change: nota_core::settings::SettingsChange) -> WebReply {
            self.inner.change(change)
        }
        fn set_clock(&self, utc: UnixSecs) -> WebReply {
            self.inner.set_clock(utc)
        }
        fn join_progress(&self) -> crate::backend::JoinProgress {
            self.inner.join_progress()
        }
    };
}

struct Bare {
    inner: FakeBackend,
}

impl WebBackend for Bare {
    delegate_required!();
}

struct Counting {
    inner: FakeBackend,
    calls: std::sync::atomic::AtomicUsize,
}

impl WebBackend for Counting {
    delegate_required!();

    fn row_marks(&self, ids: &[RecordingId]) -> Vec<crate::backend::RowMark> {
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.inner.row_marks(ids)
    }
}

fn get_from(backend: &dyn WebBackend, target: &str) -> Answer {
    let text = format!("GET {target} HTTP/1.1\r\nHost: nota.local\r\n\r\n");
    let request = http::parse(text.as_bytes()).expect("request");
    let (bytes, outcome) = written(respond(&request, backend));
    outcome.expect("written");
    split(&bytes)
}

#[test]
fn a_page_of_marks_costs_one_backend_call() {
    let backend = Counting {
        inner: FakeBackend::new(120),
        calls: std::sync::atomic::AtomicUsize::new(0),
    };
    assert_eq!(get_from(&backend, "/").code, 200);
    assert_eq!(backend.calls.load(std::sync::atomic::Ordering::Relaxed), 1);
}

/// A device that knows nothing of transcription (the trait's defaults) shows every memo as
/// the page did before transcription existed, and has no transcript to download.
#[test]
fn the_defaults_know_every_memo_as_not_queued() {
    let bare = Bare {
        inner: FakeBackend::new(3),
    };
    let tx = bare.transcript(id(2)).expect("memo");
    assert_eq!(tx.state, MemoState::NotQueued);
    assert!(tx.transcript.is_none());
    assert_eq!(bare.transcript(id(9)), Err(OpenError::NotFound));
    assert_eq!(
        get_from(&bare, "/").text(),
        get(&bare.inner, "/").text(),
        "the list is the plain one"
    );
    let detail = get_from(&bare, "/r/2");
    assert_eq!(detail.code, 200);
    assert!(detail.text().contains("Not transcribed"));
    assert_eq!(get_from(&bare, "/r/2.txt").code, 404);
}

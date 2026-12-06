// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use nota_core::settings::ZoneName;

use super::test_http::*;
use super::*;
use crate::fake::{FakeBackend, UNDATED};
use crate::http;

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("id")
}

/// The numbers of the rows, in page order.
fn rows(page: &str) -> Vec<u32> {
    page.split("<li><a class=\"row\" href=\"/r/")
        .skip(1)
        .map(|row| {
            let digits: String = row.chars().take_while(char::is_ascii_digit).collect();
            digits.parse().expect("number")
        })
        .collect()
}

#[test]
fn a_thousand_recordings_in_pages_of_fifty() {
    let fake = FakeBackend::new(1000);
    let first = get(&fake, "/");
    assert_eq!(first.code, 200);
    assert_eq!(
        first.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(first.header("cache-control"), Some("no-store"));
    let html = first.text();
    assert!(
        html.contains(
            "<h1>memos<small>1000</small></h1><span class=\"lbl dim\">NEWEST FIRST</span>"
        ),
        "{html}"
    );
    assert_eq!(rows(&html), (951..=1000).rev().collect::<Vec<_>>());
    assert!(html.contains("Page 1 of 20"));
    assert!(!html.contains("rel=\"prev\""));
    assert!(html.contains("<a rel=\"next\" href=\"/?page=2\">Older</a>"));

    let middle = get(&fake, "/?page=7").text();
    assert_eq!(rows(&middle), (651..=700).rev().collect::<Vec<_>>());
    assert!(middle.contains("<a rel=\"prev\" href=\"/?page=6\">Newer</a>"));
    assert!(middle.contains("<a rel=\"next\" href=\"/?page=8\">Older</a>"));

    let last = get(&fake, "/?page=20").text();
    assert_eq!(rows(&last), (1..=50).rev().collect::<Vec<_>>());
    assert!(!last.contains("rel=\"next\""));
    assert_eq!(
        get(&fake, "/?page=99").text(),
        last,
        "past the end: the last page"
    );

    let mut seen: Vec<u32> = (1..=20)
        .flat_map(|p| rows(&get(&fake, &format!("/?page={p}")).text()))
        .collect();
    seen.sort_unstable();
    assert_eq!(seen, (1..=1000).collect::<Vec<_>>(), "every recording once");
}

#[test]
fn bad_page_numbers_are_refused() {
    let fake = FakeBackend::new(3);
    for target in [
        "/?page=0",
        "/?page=-1",
        "/?page=x",
        "/?page=01",
        "/?page=12345678",
    ] {
        assert_eq!(get(&fake, target).code, 400, "{target}");
    }
}

#[test]
fn small_lists_and_no_card() {
    let one = FakeBackend::new(1);
    let html = get(&one, "/").text();
    assert!(html.contains("<h1>memos<small>1</small></h1>"));
    assert!(!html.contains("class=\"pager\""));
    let none = get(&FakeBackend::new(0), "/").text();
    assert!(none.contains("<h1>memos<small>0</small></h1>"));
    assert!(none.contains(strings::EMPTY));
    one.set_card(false);
    let no_card = get(&one, "/");
    assert_eq!(no_card.code, 200);
    assert!(no_card.text().contains(strings::NO_CARD));
    assert!(no_card.text().contains("<h1>memos</h1>"));
}

/// Number, the title `Memo 048`, the date in the device's zone in the
/// device's form, the length; the row links to the detail.
#[test]
fn rows_show_number_title_local_date_and_length() {
    let fake = FakeBackend::new(10);
    let html = get(&fake, "/").text();
    // The newest is 2026-10-21 12:03 UTC: 14:03 in Berlin (summer time).
    let meta =
        Meta::new(id(10), fake.file(id(10)).expect("file").len() as u64, None).expect("meta");
    let length = nota_core::format::fmt_duration(meta.length_secs());
    assert!(
        html.contains(&format!(
            "<li><a class=\"row\" href=\"/r/10\" aria-label=\"Open Memo 010\"><span class=\"num\">010</span><span class=\"t\">Memo 010<span class=\"s dim\">Wed 21 Oct 14:03</span></span><span class=\"r\"><span class=\"st none\" data-step=\"tx\" title=\"Transcription: not queued\"><span class=\"vh\">Transcription: not queued</span></span><span class=\"st none\" data-step=\"org\" title=\"Organising: not organised\"><span class=\"vh\">Organising: not organised</span></span><span class=\"len\">{length}</span></span></a></li>"
        )),
        "{html}"
    );
    assert!(!html.contains("box busy"), "no sample state any more");
    assert!(html.contains(&format!(
        "<span class=\"num\">{UNDATED:03}</span><span class=\"t\">Memo {UNDATED:03}<span class=\"s dim\">no date</span>"
    )));
    assert!(!html.contains("<audio"), "the player is on the detail");
    assert!(!html.contains("/delete"), "the delete is on the detail");
    fake.set_zone(None);
    assert!(get(&fake, "/").text().contains("Wed 21 Oct 12:03"));
    fake.set_zone(ZoneName::parse("America/New_York").ok());
    assert!(get(&fake, "/").text().contains("Wed 21 Oct 08:03"));
}

/// The detail keeps the player, download and delete.
#[test]
fn the_memo_detail_has_the_player_the_actions_and_the_blocks() {
    let fake = FakeBackend::new(10);
    let answer = get(&fake, "/r/7");
    assert_eq!(answer.code, 200);
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    let html = answer.text();
    let length = nota_core::format::fmt_duration(
        Meta::new(id(7), fake.file(id(7)).expect("file").len() as u64, None)
            .expect("meta")
            .length_secs(),
    );
    assert!(html.contains(&format!(
        "<title>Memo 007 · {}</title>",
        crate::pages::strings::SITE
    )));
    assert!(html.contains(&format!(
        "<div class=\"eyebrow lbl\"><span>MEMO 007</span><span>Wed 21 Oct 09:26</span><span>{length}</span></div><h2 class=\"big\">Memo 007</h2>"
    )), "{html}");
    assert!(html.contains(
        "<audio controls preload=\"none\" src=\"/r/7.wav\" aria-label=\"Play Memo 007\"></audio>"
    ));
    assert!(html.contains("<a class=\"button\" href=\"/r/7.wav?dl=1\" download>Download</a>"));
    assert!(html.contains("<a class=\"button danger\" href=\"/r/7/delete\" data-confirm=\"Delete Memo 007? This cannot be undone.\">Delete</a>"));
    assert!(html.contains("aria-current=\"page\"><span class=\"n\" data-n=\"1\">01</span>memos"));
    // Not organised: no sample blocks, the state and the button instead.
    assert!(!html.contains("pill todo"));
    assert!(!html.contains("class=\"pills\""));
    assert!(!html.contains("<span>SUMMARY</span>"));
    assert!(html.contains("<span>ORGANISING</span>"));
    assert!(html.contains("<span>TRANSCRIPT</span>"));
    let undated = get(&fake, "/r/1").text();
    assert!(undated.contains("<span>MEMO 001</span><span>no date</span>"));
    assert_eq!(get(&fake, "/r/11").code, 404);
    assert!(get(&fake, "/r/11")
        .text()
        .contains(strings::RECORDING_NOT_FOUND));
    let banner = get(&fake, "/r/7?msg=clock-set").text();
    assert!(banner.contains(strings::NOTICE_CLOCK_SET));
    assert_eq!(post(&fake, "/r/7", "", "").code, 405);
    assert_eq!(fake.ids().len(), 10);
}

/// The no-script walk. From the memos list every section and every
/// action is reached through the anchors and forms alone: the crawler follows every local link
/// and records every form's action.
#[test]
fn every_section_and_action_is_reachable_without_the_script() {
    let fake = FakeBackend::new(5);
    fake.set_clock_state(None);
    // the statistics page counts the agenda's tasks
    fake.set_api_agenda(Some(nota_core::agenda::model::Agenda::new()), None);
    let mut seen: Vec<String> = Vec::new();
    let mut forms: Vec<String> = Vec::new();
    let mut queue = vec!["/".to_string()];
    while let Some(target) = queue.pop() {
        if seen.contains(&target) {
            continue;
        }
        seen.push(target.clone());
        let answer = get(&fake, &target);
        assert!(
            [200, 303].contains(&answer.code),
            "{target}: {}",
            answer.code
        );
        if answer.code == 303 {
            queue.push(answer.header("location").expect("location").to_string());
            continue;
        }
        let html = answer.text();
        for href in html
            .split("href=\"")
            .skip(1)
            .map(|rest| rest.split('"').next().unwrap_or_default())
            .map(|href| href.split('#').next().unwrap_or_default())
        {
            if href.starts_with('/')
                && !href.starts_with("/a/")
                && !href.starts_with("/assets/")
                && !href.ends_with(".svg")
                && !href.contains(".wav")
                && !href.starts_with("/data/export")
            {
                queue.push(href.to_string());
            }
        }
        for action in html
            .split("action=\"")
            .skip(1)
            .map(|rest| rest.split('"').next().unwrap_or_default())
        {
            if !forms.contains(&action.to_string()) {
                forms.push(action.to_string());
            }
        }
    }
    for page in [
        "/",
        "/r/5",
        "/r/5/delete",
        "/settings",
        "/settings/device",
        "/settings/wifi",
        "/settings/transcription",
        "/settings/connections",
        "/settings/access",
        "/settings/data",
        "/settings/advanced",
        "/settings/network/remove?ssid=HomeNet",
        "/settings/reset",
        "/status",
    ] {
        assert!(
            seen.contains(&page.to_string()),
            "{page} not reached: {seen:?}"
        );
    }
    // Every section is on the rail, and `/notes` is not.
    for section in ["/projects", "/tasks", "/calendar", "/tags", "/questions"] {
        assert!(seen.contains(&section.to_string()), "{section}");
    }
    assert!(!seen.contains(&"/notes".to_string()));
    assert!(!forms.contains(&"/notes/edit".to_string()));
    for action in [
        "/r/5/delete",
        "/settings/device",
        "/settings/network",
        "/settings/network/remove",
        "/settings/zone",
        "/settings/transcribe",
        "/settings/outlet",
        "/settings/prices",
        "/clock",
    ] {
        assert!(
            forms.contains(&action.to_string()),
            "{action} has no form: {forms:?}"
        );
    }
    assert!(seen.len() >= 12, "{seen:?}");
}

#[test]
fn the_whole_file_with_accept_ranges() {
    let fake = FakeBackend::new(5);
    let answer = get(&fake, "/r/3.wav");
    let file = fake.file(id(3)).expect("file");
    assert_eq!(answer.code, 200);
    assert_eq!(answer.header("content-type"), Some("audio/wav"));
    assert_eq!(answer.header("accept-ranges"), Some("bytes"));
    let length = file.len().to_string();
    assert_eq!(answer.header("content-length"), Some(length.as_str()));
    assert_eq!(answer.header("content-disposition"), None);
    assert_eq!(answer.body, file);
}

#[test]
fn ranges_byte_by_byte() {
    let fake = FakeBackend::new(50);
    let file = fake.file(id(50)).expect("file");
    let size = file.len() as u64;
    assert!(size > 20_000_000, "a 12-minute recording: {size}");
    let cases = [
        ("bytes=0-1", 0, 1),
        ("bytes=0-0", 0, 0),
        ("bytes=44-8235", 44, 8235),
        ("bytes=10000000-", 10_000_000, size - 1),
        ("bytes=-1000", size - 1000, size - 1),
        ("bytes=5000-99999999999", 5000, size - 1),
    ];
    for (header, start, end) in cases {
        let answer = get_with(&fake, "/r/50.wav", &format!("Range: {header}"));
        assert_eq!(answer.code, 206, "{header}");
        let content_range = format!("bytes {start}-{end}/{size}");
        assert_eq!(answer.header("content-range"), Some(content_range.as_str()));
        assert_eq!(answer.header("accept-ranges"), Some("bytes"));
        assert_eq!(answer.body, file[start as usize..=end as usize], "{header}");
    }
}

#[test]
fn unsatisfiable_and_several_ranges() {
    let fake = FakeBackend::new(5);
    let size = fake.file(id(5)).expect("file").len();
    let answer = get_with(&fake, "/r/5.wav", &format!("Range: bytes={size}-"));
    assert_eq!(answer.code, 416);
    let star = format!("bytes */{size}");
    assert_eq!(answer.header("content-range"), Some(star.as_str()));
    assert!(answer.body.is_empty());
    assert_eq!(fake.open_readers(), 0, "the reader of a 416 is closed");
    let several = get_with(&fake, "/r/5.wav", "Range: bytes=0-1,4-5");
    assert_eq!(several.code, 200);
    assert_eq!(several.body.len(), size);
}

#[test]
fn downloads_are_named_by_date_or_number() {
    let fake = FakeBackend::new(5);
    let dated = get(&fake, "/r/5.wav?dl=1");
    assert_eq!(
        dated.header("content-disposition"),
        Some(
            format!(
                "attachment; filename=\"{} 2026-10-21 1403.wav\"",
                nota_core::params::K_DOWNLOAD_PREFIX
            )
            .as_str()
        )
    );
    assert_eq!(Some(dated.body), fake.file(id(5)));
    let undated = get(&fake, "/r/1.wav?dl=1");
    assert_eq!(
        undated.header("content-disposition"),
        Some(
            format!(
                "attachment; filename=\"{} R0000001.wav\"",
                nota_core::params::K_DOWNLOAD_PREFIX
            )
            .as_str()
        )
    );
    assert_eq!(
        get(&fake, "/r/5.wav?dl=0").header("content-disposition"),
        None
    );
    let ranged = get_with(&fake, "/r/5.wav?dl=1", "Range: bytes=0-9");
    assert_eq!(ranged.code, 206);
    assert!(ranged.header("content-disposition").is_some());
}

#[test]
fn missing_and_captured_recordings_are_not_sent() {
    let fake = FakeBackend::new(1000);
    fake.set_capturing(Some(id(1001)));
    let html = get(&fake, "/").text();
    assert!(html.contains("memos<small>1000</small>"));
    assert!(!html.contains("/r/1001"), "the capture is not listed");
    assert_eq!(rows(&html)[0], 1000);
    assert_eq!(get(&fake, "/r/1001.wav").code, 404);
    assert_eq!(get(&fake, "/r/1002.wav").code, 404);
    fake.set_capturing(None);
    assert_eq!(
        rows(&get(&fake, "/").text())[0],
        1001,
        "listed at the next load"
    );
    assert_eq!(get(&fake, "/r/1001.wav").code, 200);
}

#[test]
fn a_revoked_transfer_ends_its_body() {
    let fake = FakeBackend::new(50);
    let request_text = "GET /r/50.wav HTTP/1.1\r\nHost: nota.local\r\n\r\n";
    let request = http::parse(request_text.as_bytes()).expect("request");
    let response = respond(&request, &fake);
    assert_eq!(fake.open_readers(), 1);
    fake.device_delete(id(50));
    let (bytes, outcome) = written(response);
    assert!(outcome.is_err(), "the transfer fails");
    let answer = split(&bytes);
    assert_eq!(answer.code, 200);
    let promised: usize = answer
        .header("content-length")
        .and_then(|l| l.parse().ok())
        .expect("length");
    assert!(answer.body.len() < promised);
    assert_eq!(fake.open_readers(), 0);
}

#[test]
fn the_delete_link_asks_first() {
    let fake = FakeBackend::new(5);
    let answer = get(&fake, "/r/4/delete?page=3");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains(strings::DELETE_QUESTION));
    assert!(html.contains("<p class=\"when\">Memo 004</p>"));
    assert!(html.contains("<form method=\"post\" action=\"/r/4/delete\">"));
    assert!(html.contains("<input type=\"hidden\" name=\"page\" value=\"3\">"));
    assert!(html.contains("href=\"/r/4\">Cancel</a>"));
    assert_eq!(fake.ids().len(), 5, "nothing deleted by a GET");
    assert_eq!(fake.open_readers(), 0);
    let gone = get(&fake, "/r/9/delete?page=2");
    assert_eq!(gone.code, 303);
    assert_eq!(gone.header("location"), Some("/?page=2&msg=gone"));
}

#[test]
fn each_delete_outcome() {
    let fake = FakeBackend::new(5);
    let same_origin = "Sec-Fetch-Site: same-origin\r\n";
    let deleted = post(&fake, "/r/3/delete", same_origin, "page=1");
    assert_eq!(deleted.code, 303);
    assert_eq!(deleted.header("location"), Some("/?page=1&msg=deleted"));
    assert!(!fake.ids().contains(&id(3)));
    let banner = get(&fake, "/?page=1&msg=deleted").text();
    assert!(banner.contains(strings::NOTICE_DELETED));
    assert!(!rows(&banner).contains(&3));

    let gone = post(&fake, "/r/3/delete", same_origin, "page=1");
    assert_eq!(gone.header("location"), Some("/?page=1&msg=gone"));
    assert!(get(&fake, "/?msg=gone")
        .text()
        .contains(strings::NOTICE_GONE));

    fake.set_playing(Some(id(4)));
    let in_use = post(&fake, "/r/4/delete", same_origin, "page=2");
    assert_eq!(in_use.header("location"), Some("/?page=2&msg=in-use"));
    assert!(fake.ids().contains(&id(4)));
    let refused = get(&fake, "/?msg=in-use").text();
    assert!(refused.contains(strings::NOTICE_IN_USE));
    assert!(refused.contains("role=\"alert\""));

    fake.set_delete_fails(true);
    let failed = post(&fake, "/r/5/delete", same_origin, "page=1");
    assert_eq!(failed.header("location"), Some("/?page=1&msg=failed"));
    assert!(get(&fake, "/?msg=failed")
        .text()
        .contains(strings::NOTICE_FAILED));
    assert!(fake.ids().contains(&id(5)));

    assert!(!get(&fake, "/?msg=%3Cscript%3E")
        .text()
        .contains("class=\"notice"));
}

#[test]
fn a_delete_from_another_site_is_refused() {
    let fake = FakeBackend::new(5);
    for headers in [
        "Sec-Fetch-Site: cross-site\r\n",
        "Origin: http://evil.example\r\n",
        "Referer: http://evil.example/\r\n",
    ] {
        let answer = post(&fake, "/r/2/delete", headers, "page=1");
        assert_eq!(answer.code, 403, "{headers}");
        assert!(answer.text().contains(strings::FORBIDDEN));
    }
    assert_eq!(fake.ids().len(), 5);
    let tool = post(&fake, "/r/2/delete", "", "");
    assert_eq!(tool.header("location"), Some("/?page=1&msg=deleted"));
}

#[test]
fn delete_forms_are_validated() {
    let fake = FakeBackend::new(5);
    let bad_page = post(&fake, "/r/2/delete", "", "page=abc");
    assert_eq!(bad_page.code, 400);
    let json = request(
        &fake,
        "POST /r/2/delete HTTP/1.1\r\nHost: nota.local\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}",
    );
    assert_eq!(json.code, 415);
    assert_eq!(fake.ids().len(), 5);
}

#[test]
fn unknown_paths_and_methods() {
    let fake = FakeBackend::new(5);
    for target in [
        "/r/0.wav",
        "/r/../R0000001.WAV",
        "/r/%2e%2e.wav",
        "/nothing",
        "/r/",
    ] {
        assert_eq!(get(&fake, target).code, 404, "{target}");
    }
    let post_root = post(&fake, "/", "", "");
    assert_eq!(post_root.code, 405);
    assert_eq!(post_root.header("allow"), Some("GET, HEAD"));
    let post_wav = post(&fake, "/r/2.wav", "", "");
    assert_eq!(post_wav.code, 405);
    let put = request(
        &fake,
        "PUT /r/2/delete HTTP/1.1\r\nHost: nota.local\r\n\r\n",
    );
    assert_eq!(put.code, 405);
    assert_eq!(put.header("allow"), Some("GET, HEAD, POST"));
    assert_eq!(fake.ids().len(), 5);
}

/// There is no `Notes` section (`GET /notes` is a 404, with a query or a post too);
/// the other sections are real pages in both builds and all of them are on the rail.
#[test]
fn there_is_no_notes_section_and_the_others_are_on_the_rail() {
    let fake = FakeBackend::new(3);
    for path in ["/notes", "/notes?show=9001", "/notes/edit"] {
        assert_eq!(get(&fake, path).code, 404, "{path}");
        assert_eq!(post(&fake, path, "", "").code, 404, "{path}");
    }
    for real in ["/calendar", "/projects", "/tags", "/tasks", "/questions"] {
        assert_eq!(get(&fake, real).code, 200, "{real}");
    }
    let rail = get(&fake, "/").text();
    for real in ["/tasks", "/questions", "/projects", "/calendar", "/tags"] {
        assert!(rail.contains(&format!("href=\"{real}\"")), "{real}");
    }
    assert!(!rail.contains("href=\"/notes\""));
}

#[test]
fn a_body_over_8_kib_is_refused_with_the_413_page_and_8_kib_is_taken() {
    let post = |len: usize| {
        let body = "a".repeat(len);
        format!("POST /tasks/new HTTP/1.1\r\nContent-Length: {len}\r\n\r\n{body}")
    };
    let refused = http::parse(post(8 * 1024 + 1).as_bytes()).expect_err("one byte too many");
    let (bytes, outcome) = written(rejected(refused));
    outcome.expect("written");
    assert_eq!(split(&bytes).code, 413);
    let exact = post(8 * 1024);
    let taken = http::parse(exact.as_bytes()).expect("exactly 8 KiB");
    assert_eq!(taken.body().len(), 8 * 1024);
}

#[test]
fn rejected_requests_have_a_page() {
    for reject in [
        Reject::BadRequest,
        Reject::BodyTooLarge,
        Reject::HeadTooLarge,
    ] {
        let (bytes, outcome) = written(rejected(reject));
        outcome.expect("written");
        assert_eq!(split(&bytes).code, reject.status().code());
    }
}

/// A card with no memo and no folder is a working card for the page: every section answers, the
/// list is empty, and a download of a memo that is not there is a 404, never a failure.
#[test]
fn a_device_with_no_memo_answers_every_section_and_every_download_with_an_empty_state() {
    let fake = FakeBackend::new(0);
    for path in [
        "/",
        "/settings",
        "/status",
        "/projects",
        "/tasks",
        "/calendar",
        "/tags",
        "/questions",
        "/settings/reset",
    ] {
        let answer = get(&fake, path);
        assert_eq!(answer.code, 200, "{path}");
    }
    for path in ["/r/1", "/r/1.wav", "/r/1.wav?dl=1"] {
        assert_eq!(get(&fake, path).code, 404, "{path}");
    }
    assert_eq!(
        get(&fake, "/r/1/delete").code,
        303,
        "a memo that is gone goes back to the list"
    );
    assert!(
        get(&fake, "/").text().contains("No memos"),
        "the empty list says so"
    );
}

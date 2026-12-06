// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `GET /crashes` and `GET /crashes.txt` (the page half): the records listed and offered as a file,
//! the empty and the damaged blob as an empty list, the core dump's note on an open device only,
//! the hint, and the secrecy of both answers: what a careless hook handed the record is not on the
//! page or in the file, and neither holds the password, a key or a token the device has.

use nota_core::crash::{Location, Reason, Record, Records};
use nota_core::format::fmt_date_time;
use nota_core::time::UnixSecs;

use super::super::test_http::{get, post};
use crate::backend::WebBackend;
use crate::fake::FakeBackend;

const NOW: i64 = 1_792_000_000;
const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";

fn first() -> Record {
    Record::new(
        Some(UnixSecs::new(NOW)),
        "0.1.0",
        Reason::Panic,
        Some(Location::new("crates/core/src/app/mod.rs", 311)),
        &[0x4200_1234, 0x4037_0040],
    )
}

fn second() -> Record {
    Record::new(None, "0.1.1", Reason::TaskWdt, None, &[])
}

fn third() -> Record {
    Record::new(
        Some(UnixSecs::new(NOW + 3_600)),
        "0.1.1",
        Reason::Exception(28),
        None,
        &[0x4000_0400],
    )
}

fn crashed() -> FakeBackend {
    let fake = FakeBackend::new(2);
    let mut all = Records::new();
    for record in [first(), second(), third()] {
        all.push(record);
    }
    fake.set_crash_blob(Some(all.encode()));
    fake
}

fn lines(text: &str) -> Vec<&str> {
    text.lines().collect()
}

#[test]
fn the_page_lists_every_record_the_newest_first_in_words() {
    let fake = crashed();
    let page = get(&fake, "/crashes");
    assert_eq!(page.code, 200);
    let page = page.text();
    let at = |needle: &str| {
        page.find(needle)
            .unwrap_or_else(|| panic!("{needle} in {page}"))
    };
    // newest (the exception) before the watchdog before the panic
    assert!(at("Processor exception (cause 28)") < at("Task watchdog"));
    assert!(at("Task watchdog") < at("<dd>Panic</dd>"));
    // the record with all of it: place and addresses, the time in the device's zone
    assert!(
        page.contains("<dd>crates/core/src/app/mod.rs:311</dd>"),
        "{page}"
    );
    assert!(page.contains("<dd>42001234 · 40370040</dd>"), "{page}");
    assert!(
        page.contains("<dd>0.1.0</dd>") && page.contains("<dd>0.1.1</dd>"),
        "{page}"
    );
    let tz = fake.settings().tz();
    let local = tz.local_from_utc(UnixSecs::new(NOW)).expect("a local time");
    assert!(
        page.contains(&format!("<dd>{}</dd>", fmt_date_time(&local))),
        "{page}"
    );
    assert!(page.contains("The clock was not set"), "{page}");
    assert!(page.contains("None recorded"), "{page}");
    assert!(page.contains("href=\"/crashes.txt\""), "{page}");
}

#[test]
fn an_empty_device_and_a_damaged_blob_say_no_crash_has_been_recorded() {
    let fake = FakeBackend::new(0);
    let page = get(&fake, "/crashes");
    assert_eq!(page.code, 200);
    assert!(page.text().contains("No crash has been recorded."));
    assert!(!page.text().contains("/crashes.txt"), "nothing to download");

    let mut blob = crashed().crash_blob().expect("a blob");
    blob[6] ^= 0x10;
    fake.set_crash_blob(Some(blob));
    let page = get(&fake, "/crashes");
    assert_eq!(page.code, 200, "an unreadable blob is never a page error");
    assert!(page.text().contains("No crash has been recorded."));
    let file = get(&fake, "/crashes.txt");
    assert_eq!(file.code, 200);
    assert!(file.text().contains("# No crash has been recorded."));
}

#[test]
fn the_download_is_a_text_attachment_with_a_header_and_one_line_a_record() {
    let fake = crashed();
    let file = get(&fake, "/crashes.txt");
    assert_eq!(file.code, 200);
    assert_eq!(
        file.header("content-type"),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(
        file.header("content-disposition"),
        Some("attachment; filename=\"NOTA crash records.txt\"")
    );
    assert_eq!(file.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(file.header("cache-control"), Some("no-store"));
    let text = file.text();
    let all = lines(&text);
    let (head, body): (Vec<&str>, Vec<&str>) = all.iter().partition(|l| l.starts_with('#'));
    assert_eq!(head.len(), 4, "{head:?}");
    assert!(head[0].contains("crash records"), "{head:?}");
    assert!(head[1].starts_with("# Written by firmware "), "{head:?}");
    assert!(
        head[3].contains("tools/stack/") && head[3].contains("ELF"),
        "the decoding hint: {head:?}"
    );
    assert_eq!(
        body,
        [third().fields(), second().fields(), first().fields()],
        "the newest first, the words of the field log's line"
    );
    assert!(text.ends_with('\n'));
}

#[test]
fn the_core_dump_is_named_on_an_open_device_and_never_offered() {
    let fake = crashed();
    assert!(!get(&fake, "/crashes").text().contains("Core dump"));
    fake.set_core_dump(true);
    let page = get(&fake, "/crashes").text();
    assert!(page.contains("<h2>Core dump</h2>"), "{page}");
    assert!(page.contains("does not offer it"), "{page}");
    for link in page.split("href=\"").skip(1) {
        let target = link.split('"').next().expect("an address");
        assert!(
            !target.contains("dump") && !target.contains("core"),
            "{target}"
        );
    }
}

#[test]
fn both_paths_take_get_only() {
    let fake = crashed();
    for path in ["/crashes", "/crashes.txt"] {
        let refused = post(&fake, path, SAME, "");
        assert_eq!(refused.code, 405, "{path}");
        assert_eq!(refused.header("allow"), Some("GET, HEAD"), "{path}");
    }
}

#[test]
fn what_a_careless_hook_handed_in_is_on_neither_the_page_nor_the_file() {
    let message = "called `Option::unwrap()` on a None value: password hunter2, key sk-live-7Zq";
    let fake = FakeBackend::new(1);
    let mut all = Records::new();
    all.push(Record::new(
        None,
        "0.1.0",
        Reason::Panic,
        Some(Location::new(message, 9)),
        &[0x6572_6f67, 0x4200_0010],
    ));
    fake.set_crash_blob(Some(all.encode()));
    for path in ["/crashes", "/crashes.txt"] {
        let seen = get(&fake, path);
        assert_eq!(seen.code, 200, "{path}");
        let text = seen.text();
        for needle in ["hunter2", "sk-live", "unwrap", "None value", "6572"] {
            assert!(!text.contains(needle), "{needle} in {path}: {text}");
        }
        assert!(
            text.contains("42000010"),
            "control: the code address is there: {text}"
        );
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The statistics page and `GET /api/v1/usage`: an empty card, a month with estimates, the
//! local month, a deleted memo that leaves its month's counts and not its money, the prices, the
//! links and the refusals. The amounts are worked out here by hand from the reference prices
//! (transcription 0.0045 a minute, input 0.10 and output 0.50 a million tokens).

use nota_core::agenda::model::{Agenda, Source, Task, TaskBody};
use nota_core::outlet::wire::json::{from_slice, Value};
use nota_core::params::MicroUsd;
use nota_core::recording::RecordingId;
use nota_core::settings::SettingsChange;
use nota_core::time::{LocalTime, UnixSecs};
use nota_core::tz::unix_from_civil;
use nota_core::usage::{Month, Months, Prices, Usage};

use super::super::test_http::{get, post};
use crate::backend::WebBackend;
use crate::fake::FakeBackend;

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";

fn at(y: u16, m: u8, d: u8, h: u8, min: u8) -> UnixSecs {
    unix_from_civil(&LocalTime::new(y, m, d, h, min, 0).expect("a date"))
}

fn rec(n: u32) -> RecordingId {
    RecordingId::new(n).expect("an id")
}

fn month(y: u16, m: u8) -> Month {
    Month::new(y, m).expect("a month")
}

/// Three tasks: made 10 Sep and done 2 Oct; made 5 Oct, open; made 23:30 UTC on 30 Sep (1 Oct in
/// Berlin, the fake's zone) and done with no clock.
fn agenda() -> Agenda {
    let mut a = Agenda::new();
    let project = a
        .add_project("Kitchen", "", UnixSecs::new(10))
        .expect("a project");
    let mut task = |title: &str, created: UnixSecs, done: Option<Option<UnixSecs>>| {
        let text = a.add_text(title).expect("text");
        let id = a
            .add_task(|id| Task::new(id, TaskBody::new(text, project), Source::Page, created))
            .expect("a task");
        if let Some(done_at) = done {
            let t = a.task_mut(id).expect("the task");
            t.done = true;
            t.done_at = done_at;
        }
    };
    task(
        "Order tiles",
        at(2026, 9, 10, 9, 0),
        Some(Some(at(2026, 10, 2, 9, 0))),
    );
    task("Buy paint", at(2026, 10, 5, 9, 0), None);
    task("Call plumber", at(2026, 9, 30, 23, 30), Some(None));
    a
}

/// September: 10 minutes transcribed, 2M tokens in and 1M out, all reported. October: 5 minutes
/// and 10 000 + 2 000 tokens, all estimated.
fn usage() -> Months {
    let mut months = Months::new();
    months.add_to(month(2026, 9), &Usage::transcribed(600));
    months.add_to(month(2026, 9), &Usage::tokens(2_000_000, 1_000_000));
    months.add_to(month(2026, 10), &Usage::transcribed_est(300));
    months.add_to(month(2026, 10), &Usage::tokens_est(10_000, 2_000));
    months
}

/// Five memos: 1 and 2 have no date, 3 to 5 are of 21 October.
fn busy() -> FakeBackend {
    let fake = FakeBackend::new(5);
    fake.set_api_agenda(Some(agenda()), Some(at(2026, 10, 27, 12, 0)));
    fake.set_usage(usage());
    fake
}

fn secs_of(fake: &FakeBackend, ids: &[u32]) -> u64 {
    let rows = fake.list(0, 100).expect("a list").rows;
    ids.iter()
        .map(|&n| {
            rows.iter()
                .find(|meta| meta.id() == rec(n))
                .map_or(0, |meta| meta.length_secs())
        })
        .sum()
}

/// The `<tr>` of the row named `name`.
fn row_of(page: &str, name: &str) -> String {
    let head = format!("<tr><th scope=\"row\">{name}</th>");
    let from = page.find(&head).unwrap_or_else(|| panic!("no row {name}"));
    let rest = &page[from..];
    rest[..rest.find("</tr>").expect("a row end")].to_string()
}

fn json(target: &str, fake: &FakeBackend) -> Value {
    let a = get(fake, target);
    assert_eq!(a.code, 200, "{}", a.text());
    assert_eq!(a.header("content-type"), Some("application/json"));
    assert_eq!(a.header("cache-control"), Some("no-store"));
    from_slice(&a.body).expect("JSON")
}

#[test]
fn an_empty_card_says_nothing_has_been_counted() {
    let fake = FakeBackend::new(0);
    fake.set_api_agenda(Some(Agenda::new()), Some(at(2026, 10, 27, 12, 0)));
    let a = get(&fake, "/stats");
    assert_eq!(a.code, 200);
    let page = a.text();
    assert!(page.contains("Nothing has been counted yet."), "{page}");
    assert!(!page.contains("<table"), "{page}");

    let v = json("/api/v1/usage", &fake);
    assert_eq!(v["format"], 1);
    assert_eq!(v["months"], Value::Array(Vec::new()));
    assert_eq!(v["total"]["cost"]["total"], 0);
    assert_eq!(v["total"]["memos"], 0);
    assert_eq!(v["total"]["usage"]["tx_s"], 0);
}

#[test]
fn a_month_with_estimates_is_marked_and_a_sum_without_them_is_not() {
    let fake = busy();
    let page = get(&fake, "/stats").text();
    // September: 10 min × 0.0045 = 0.045 → 0.05; 2M × 0.10 + 1M × 0.50 = 0.70; all reported
    assert_eq!(
        row_of(&page, "2026-09"),
        "<tr><th scope=\"row\">2026-09</th><td>0.05</td><td>0.70</td><td>0.75</td><td>0</td><td>0</td><td>1</td><td>0"
            .to_string()
            + "</td>"
    );
    // October: 5 min × 0.0045 = 0.0225 → 0.02; 10 000 × 0.10 + 2 000 × 0.50 per million = 0.002 →
    // under half a cent but not nothing; every count estimated
    let est = "<span class=\"est\">includes estimates</span>";
    let october = row_of(&page, "2026-10");
    assert!(
        october.contains(&format!(
            "<td>0.02{est}</td><td>&lt;0.01{est}</td><td>0.02{est}</td>"
        )),
        "{october}"
    );
    // the total holds estimates, its transcription and organising parts too
    let total = row_of(&page, "Total");
    // 900 s = 15 min → 0.0675 → 0.07; 2 010 000 in → 0.201, 1 002 000 out → 0.501: 0.702 → 0.70
    assert!(
        total.contains(&format!(
            "<td>0.07{est}</td><td>0.70{est}</td><td>0.77{est}</td>"
        )),
        "{total}"
    );
    assert!(!row_of(&page, "2026-09").contains("includes estimates"));
    assert!(page.contains("Estimated cost (USD)"), "{page}");
    assert!(page.contains("estimate"), "{page}");
}

#[test]
fn memos_minutes_and_tasks_are_counted_from_what_is_on_the_device_in_the_local_month() {
    let fake = busy();
    let page = get(&fake, "/stats").text();
    let minutes = (secs_of(&fake, &[3, 4, 5]) + 30) / 60;
    // October: 3 memos; made: "Buy paint" and, by Berlin's clock, "Call plumber"; done: "Order tiles"
    let october = row_of(&page, "2026-10");
    assert!(
        october.ends_with(&format!("<td>3</td><td>{minutes}</td><td>2</td><td>1</td>")),
        "{october}"
    );
    // September: "Order tiles" only
    assert!(row_of(&page, "2026-09").ends_with("<td>0</td><td>0</td><td>1</td><td>0</td>"));
    // the two memos without a date and the task done with no clock: one row, and in the total
    let no_date = row_of(&page, "No date");
    let undated_minutes = (secs_of(&fake, &[1, 2]) + 30) / 60;
    assert!(
        no_date.ends_with(&format!(
            "<td>2</td><td>{undated_minutes}</td><td>0</td><td>1</td>"
        )),
        "{no_date}"
    );
    let all = (secs_of(&fake, &[1, 2, 3, 4, 5]) + 30) / 60;
    assert!(
        row_of(&page, "Total").ends_with(&format!("<td>5</td><td>{all}</td><td>3</td><td>2</td>")),
        "{page}"
    );
}

#[test]
fn a_deleted_memo_leaves_its_month_s_counts_but_not_its_money() {
    let fake = busy();
    let before = json("/api/v1/usage", &fake);
    assert_eq!(before["months"][0]["month"], "2026-10");
    assert_eq!(before["months"][0]["memos"], 3);
    fake.device_delete(rec(4));
    let after = json("/api/v1/usage", &fake);
    assert_eq!(after["months"][0]["memos"], 2);
    assert_eq!(
        after["months"][0]["recorded_s"].as_u64().expect("seconds"),
        secs_of(&fake, &[3, 5])
    );
    assert_eq!(after["total"]["memos"], 4);
    // the usage and the money are as before
    assert_eq!(after["months"][0]["usage"], before["months"][0]["usage"]);
    assert_eq!(after["months"][0]["cost"], before["months"][0]["cost"]);
    assert_eq!(after["total"]["cost"], before["total"]["cost"]);
}

#[test]
fn the_api_gives_the_page_s_numbers_in_micro_dollars() {
    let v = json("/api/v1/usage", &busy());
    assert_eq!(v["currency"], "USD");
    assert_eq!(v["unit"], "micro");
    assert_eq!(v["estimate"], true);
    assert_eq!(v["prices"]["transcription_per_minute"], 4_500);
    assert_eq!(v["prices"]["input_per_million_tokens"], 100_000);
    assert_eq!(v["prices"]["output_per_million_tokens"], 500_000);
    let months = v["months"].as_array().expect("months");
    assert_eq!(months.len(), 2);
    assert_eq!(months[1]["month"], "2026-09");
    let sep = &months[1];
    assert_eq!(sep["usage"]["tx_s"], 600);
    assert_eq!(sep["usage"]["in"], 2_000_000);
    assert_eq!(sep["usage"]["out"], 1_000_000);
    assert_eq!(sep["usage"]["tx_s_est"], 0);
    assert_eq!(sep["cost"]["transcription"], 45_000);
    assert_eq!(sep["cost"]["organising"], 700_000);
    assert_eq!(sep["cost"]["total"], 745_000);
    assert_eq!(sep["cost"]["estimated"], false);
    assert_eq!(
        (sep["tasks_created"].as_u64(), sep["tasks_done"].as_u64()),
        (Some(1), Some(0))
    );
    let oct = &months[0];
    assert_eq!(oct["usage"]["tx_s_est"], 300);
    assert_eq!(oct["usage"]["in_est"], 10_000);
    assert_eq!(oct["usage"]["out_est"], 2_000);
    assert_eq!(oct["cost"]["transcription"], 22_500);
    assert_eq!(oct["cost"]["organising"], 2_000);
    assert_eq!(oct["cost"]["estimated"], true);
    assert_eq!(v["total"]["cost"]["transcription"], 67_500);
    assert_eq!(v["total"]["cost"]["organising"], 702_000);
    assert_eq!(v["total"]["cost"]["total"], 769_500);
    assert_eq!(v["total"]["cost"]["estimated"], true);
    assert_eq!(v["undated"]["memos"], 2);
    assert_eq!(v["undated"]["tasks_done"], 1);
    assert_eq!(v["earlier"]["memos"], 0);
}

#[test]
fn a_changed_price_changes_every_month_shown() {
    let fake = busy();
    let double = Prices {
        tx: MicroUsd::new(9_000),
        input: Prices::REFERENCE.input,
        output: Prices::REFERENCE.output,
    };
    assert_eq!(
        fake.change(SettingsChange::Prices(double)),
        nota_core::web::WebReply::Saved
    );
    let page = get(&fake, "/stats").text();
    // 10 min × 0.009 = 0.09 in September
    assert!(row_of(&page, "2026-09").starts_with("<tr><th scope=\"row\">2026-09</th><td>0.09</td>"));
    let v = json("/api/v1/usage", &fake);
    assert_eq!(v["prices"]["transcription_per_minute"], 9_000);
    assert_eq!(v["months"][1]["cost"]["transcription"], 90_000);
}

#[test]
fn the_page_links_the_prices_and_is_linked_from_settings_and_the_status() {
    let fake = busy();
    assert!(get(&fake, "/stats")
        .text()
        .contains("href=\"/settings/data#prices\""));
    for target in ["/settings/data", "/status"] {
        assert!(
            get(&fake, target).text().contains("href=\"/stats\""),
            "{target}"
        );
    }
}

#[test]
fn the_page_loads_the_second_style_sheet_and_the_table_scrolls() {
    let page = get(&busy(), "/stats").text();
    assert!(page.contains("/a/more.css?v="), "{page}");
    assert!(
        page.contains("<div class=\"scroll\"><table class=\"stats\">"),
        "{page}"
    );
}

#[test]
fn a_device_that_cannot_count_says_503_and_not_zeros() {
    // no agenda in memory
    let fake = FakeBackend::new(3);
    fake.set_usage(usage());
    assert_eq!(get(&fake, "/stats").code, 503);
    let a = get(&fake, "/api/v1/usage");
    assert_eq!(a.code, 503);
    assert_eq!(a.text(), "{\"error\":\"unavailable\"}");
    // no card: no usage file, no list
    let fake = busy();
    fake.set_card(false);
    assert_eq!(get(&fake, "/stats").code, 503);
    assert_eq!(get(&fake, "/api/v1/usage").code, 503);
}

#[test]
fn only_get_reads_them() {
    let fake = busy();
    let a = post(&fake, "/stats", SAME, "x=1");
    assert_eq!(a.code, 405);
    assert_eq!(a.header("allow"), Some("GET, HEAD"));
    let a = post(&fake, "/api/v1/usage", SAME, "x=1");
    assert_eq!(a.code, 405);
    assert_eq!(a.header("allow"), Some("GET"));
}

#[test]
fn a_month_whose_parts_both_round_to_nothing_shows_less_than_a_cent_in_its_sum() {
    let fake = FakeBackend::new(1);
    fake.set_api_agenda(Some(Agenda::new()), Some(at(2026, 10, 27, 12, 0)));
    let mut months = Months::new();
    months.add_to(
        Month::new(2026, 10).expect("a month"),
        &Usage::tokens(1_000, 1_000),
    );
    fake.set_usage(months);
    let row = row_of(&get(&fake, "/stats").text(), "2026-10");
    assert!(
        row.contains("<td>0.00</td><td>&lt;0.01</td><td>&lt;0.01</td>"),
        "{row}"
    );
}

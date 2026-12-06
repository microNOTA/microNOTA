// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Statistics page: per month and in total the estimated cost (transcribing, organising), the
//! memos made, the minutes recorded and the tasks made and done, with "includes estimates" where a
//! sum holds an estimated count; and the card on the Settings page that leads here.
//! Server-rendered, no script; the table's few rules are in the second style sheet.

use nota_core::usage::Month;

use super::{layout_more, strings, Readouts, Section};
use crate::backend::{Stat, Statistics};
use crate::html::Html;

/// `GET /stats`.
pub fn page(readouts: &Readouts, stats: &Statistics) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::STATS_TITLE)
        .raw("</h1><p class=\"lede\">")
        .text(strings::STATS_LEDE)
        .raw("</p><p><a href=\"/settings/data#prices\">")
        .text(strings::STATS_PRICES_LINK)
        .raw("</a></p>");
    if stats.is_empty() {
        main.raw("<p class=\"card\">")
            .text(strings::STATS_EMPTY)
            .raw("</p>");
    } else {
        table(&mut main, stats);
        main.raw("<p class=\"hint\">")
            .text(strings::STATS_FOOT)
            .raw("</p>");
    }
    layout_more(
        Some(Section::Settings),
        strings::STATS_TITLE,
        None,
        readouts,
        &main,
    )
}

fn table(main: &mut Html, stats: &Statistics) {
    main.raw("<div class=\"scroll\"><table class=\"stats\"><thead><tr>");
    for head in [
        strings::STATS_MONTH,
        strings::STATS_TRANSCRIBING,
        strings::STATS_ORGANISING,
        strings::STATS_COST,
        strings::STATS_MEMOS,
        strings::STATS_MINUTES,
        strings::STATS_CREATED,
        strings::STATS_DONE,
    ] {
        main.raw("<th scope=\"col\">").text(head).raw("</th>");
    }
    main.raw("</tr></thead><tbody>");
    for (month, stat) in &stats.months {
        row(main, &month_name(*month), stat, stats);
    }
    if stats.has_earlier() {
        row(main, strings::STATS_EARLIER, &stats.earlier, stats);
    }
    if stats.has_undated() {
        row(main, strings::STATS_UNDATED, &stats.undated, stats);
    }
    main.raw("</tbody><tfoot>");
    row(main, strings::STATS_TOTAL, &stats.total, stats);
    main.raw("</tfoot></table></div>");
}

/// `YYYY-MM`, as the file and the API name a month.
fn month_name(month: Month) -> String {
    month.to_string()
}

fn row(main: &mut Html, name: &str, stat: &Stat, stats: &Statistics) {
    let cost = stat.cost(&stats.prices);
    let [tx, org, sum] = strings::money_parts(&cost);
    main.raw("<tr><th scope=\"row\">").text(name).raw("</th>");
    amount(main, &tx, cost.tx_estimated);
    amount(main, &org, cost.org_estimated);
    amount(main, &sum, cost.estimated());
    for count in [
        u64::from(stat.memos),
        strings::minutes(stat.recorded_s),
        u64::from(stat.created),
        u64::from(stat.done),
    ] {
        main.raw("<td>").display(count).raw("</td>");
    }
    main.raw("</tr>");
}

/// One money cell; a sum with an estimated count says so under the amount.
fn amount(main: &mut Html, text: &str, estimated: bool) {
    main.raw("<td>").text(text);
    if estimated {
        main.raw("<span class=\"est\">")
            .text(strings::STATS_ESTIMATED)
            .raw("</span>");
    }
    main.raw("</td>");
}

/// The card on the Settings page: a link to the page.
pub fn card(main: &mut Html) {
    main.raw("<section class=\"card\" id=\"stats\"><h2>")
        .text(strings::STATS_TITLE)
        .raw("</h2><p class=\"note\">")
        .text(strings::STATS_CARD_NOTE)
        .raw("</p><div class=\"actions\"><a class=\"button\" href=\"/stats\">")
        .text(strings::STATS_CARD_OPEN)
        .raw("</a></div></section>");
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The status page: battery, card space, memos, clock, the
//! last clock sync, network, the page's address and the firmware version. The same values feed
//! the shell's readouts (`layout::Readouts::of`). The transcription adds its
//! fields: `TRANSCRIBE`, the key state, the memos per state, the last transcription and failure,
//! and why the last trigger did nothing. The organising adds its: `ORGANISE`, the
//! memos per organise state, the last organising and failure, the waiting questions and the next
//! reminder (or why none can be set).

use nota_core::format::{fmt_date_time, fmt_key_state};
use nota_core::settings::ZoneName;
use nota_core::time::UnixSecs;
use nota_core::tz::TzRule;

use super::{clock_offer, layout, strings, Back, Notice, Readouts, Section};
use crate::backend::{NetworkMode, NextReminder, OrgStatus, Status, TxStatus};
use crate::html::Html;

/// The status page; `zone` is the saved zone (UTC without one).
pub fn page(
    status: &Status,
    tx: &TxStatus,
    org: &OrgStatus,
    zone: Option<ZoneName>,
    tz: &TzRule,
    notice: Option<Notice>,
    readouts: &Readouts,
) -> Html {
    let battery = match (status.battery.shown_percent(), status.battery.millivolts()) {
        (Some(percent), Some(mv)) => strings::battery(percent, mv),
        _ => strings::NO_READING.to_string(),
    };
    let card = status.card.map_or_else(
        || strings::NO_CARD_SHORT.to_string(),
        |card| strings::card_space(card.free, card.total),
    );
    let clock = match status.clock.and_then(|now| tz.local_from_utc(now)) {
        Some(local) => {
            let zone = zone.map_or(strings::UTC_NAME, ZoneName::as_str);
            strings::clock_set(&fmt_date_time(&local), zone)
        }
        None => strings::CLOCK_NOT_SET.to_string(),
    };
    let network = match &status.network {
        NetworkMode::Home { ssid } => strings::home_network(ssid),
        NetworkMode::Hotspot { ssid } => strings::hotspot(ssid),
    };
    let at = |when: Option<UnixSecs>| {
        when.and_then(|at| tz.local_from_utc(at))
            .map(|local| fmt_date_time(&local))
    };
    let never =
        |when: Option<UnixSecs>| at(when).unwrap_or_else(|| strings::NEVER_SYNCED.to_string());
    let last_sync = never(status.last.clock);
    let last_contact = never(status.last.tx);
    let last_delivery = never(status.last.delivery);
    let last_pull = never(status.last.pull);
    let last_done = at(tx.last_done).unwrap_or_else(|| strings::TX_NEVER.to_string());
    let last_failure = tx.last_failure.map_or_else(
        || strings::TX_NONE.to_string(),
        |failure| strings::failure_line(failure.class, at(failure.at).as_deref()),
    );
    let skipped = tx.skipped.map_or_else(
        || strings::TX_NONE.to_string(),
        |reason| strings::skip_word(reason).to_string(),
    );
    let last_organised = org.last_done.as_ref().map_or_else(
        || strings::ORG_NEVER.to_string(),
        |done| strings::org_last_done(at(done.at).as_deref(), &done.model),
    );
    let last_org_failure = org.last_failure.map_or_else(
        || strings::ORG_NONE.to_string(),
        |failure| strings::org_failure_line(failure.class, at(failure.at).as_deref()),
    );
    let reminder = match org.reminder {
        NextReminder::None => strings::REMINDER_NONE.to_string(),
        NextReminder::At(when) => {
            at(Some(when)).unwrap_or_else(|| strings::REMINDER_NONE.to_string())
        }
        NextReminder::NoClock => strings::REMINDER_NO_CLOCK.to_string(),
    };
    let mut facts = Vec::from([
        (strings::BATTERY, text(&battery)),
        (strings::CARD, text(&card)),
        (strings::MEMOS_TERM, text(&status.recordings.to_string())),
        (strings::CLOCK, text(&clock)),
        (strings::LAST_SYNC_TERM, text(&last_sync)),
        (strings::LAST_CONTACT_TERM, text(&last_contact)),
        (strings::LAST_DELIVERY_TERM, text(&last_delivery)),
        (strings::LAST_PULL_TERM, text(&last_pull)),
        (strings::NETWORK, text(&network)),
        (strings::ADDRESS, addresses(status)),
        (strings::FIRMWARE, text(&status.firmware)),
        (
            strings::TX_TRANSCRIBE_TERM,
            text(if tx.on {
                strings::VALUE_ON
            } else {
                strings::VALUE_OFF
            }),
        ),
        (strings::TX_KEY_TERM, text(fmt_key_state(tx.key))),
        (strings::TX_MEMOS_TERM, text(&strings::tx_counts(tx))),
        (strings::TX_LAST_DONE_TERM, text(&last_done)),
        (strings::TX_LAST_FAILURE_TERM, text(&last_failure)),
        (strings::TX_SKIPPED_TERM, text(&skipped)),
        (
            strings::ORG_ORGANISE_TERM,
            text(if org.on {
                strings::VALUE_ON
            } else {
                strings::VALUE_OFF
            }),
        ),
        (
            strings::ORG_MEMOS_TERM,
            text(&strings::org_counts(org.not_organised, &org.counts)),
        ),
        (strings::ORG_LAST_DONE_TERM, text(&last_organised)),
        (strings::ORG_LAST_FAILURE_TERM, text(&last_org_failure)),
        (
            strings::ORG_QUESTIONS_TERM,
            text(&org.questions.to_string()),
        ),
        (strings::ORG_REMINDER_TERM, text(&reminder)),
    ]);
    if let Some(on) = status.lock {
        let place = facts
            .iter()
            .position(|(term, _)| *term == strings::FIRMWARE)
            .map_or(facts.len(), |at| at + 1);
        let word = if on {
            strings::VALUE_ON
        } else {
            strings::VALUE_OFF
        };
        facts.insert(place, (strings::LOCK_TERM, text(word)));
    }

    let mut main = Html::new();
    main.raw("<h1>").text(strings::STATUS).raw("</h1>");
    if status.clock.is_none() {
        clock_offer(&mut main, Back::Status);
    }
    main.raw("<dl class=\"card facts\">");
    for (term, value) in &facts {
        main.raw("<dt>")
            .text(term)
            .raw("</dt><dd>")
            .push(value)
            .raw("</dd>");
    }
    main.raw("</dl><p><a href=\"/data\">")
        .text(strings::DATA_TITLE)
        .raw("</a>")
        .text(strings::SEP)
        .raw("<a href=\"/stats\">")
        .text(strings::STATS_TITLE)
        .raw("</a>")
        .text(strings::SEP)
        .raw("<a href=\"/crashes\">")
        .text(strings::CRASH_TITLE)
        .raw("</a></p>");
    layout(
        Some(Section::Status),
        strings::STATUS,
        notice,
        readouts,
        &main,
    )
}

fn text(value: &str) -> Html {
    let mut html = Html::new();
    html.text(value);
    html
}

/// `http://nota.local/` (when the device has a name there) and `http://<address>/`.
fn addresses(status: &Status) -> Html {
    let mut html = Html::new();
    if let Some(host) = &status.host {
        link(&mut html, &strings::host_url(host));
        html.text(strings::SEP);
    }
    link(&mut html, &strings::addr_url(status.addr));
    html
}

pub(super) fn link(html: &mut Html, url: &str) {
    html.raw("<a href=\"")
        .text(url)
        .raw("\">")
        .text(url)
        .raw("</a>");
}

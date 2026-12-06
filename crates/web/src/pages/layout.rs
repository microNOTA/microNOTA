// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The shell of every page: the
//! inverted header with the section's A-style labels and the status readouts, the rail with the
//! numbered sections, the key legend and the device block, then `main`. Dark by default through
//! `data-theme="dark"` on the root; the script turns it light when this browser asked for it, so without the script the page is dark.

use nota_core::format::{fmt_clock, fmt_day_time};
use nota_core::tz::TzRule;

use super::{strings, Notice};
use crate::assets::BuildId;
use crate::backend::{NetworkMode, Status};
use crate::html::Html;

/// The sections of the rail and the status page, which the device block
/// and the readouts lead to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Memos,
    Projects,
    Tasks,
    Calendar,
    Tags,
    Questions,
    Settings,
    Status,
}

/// The rail: number, section, link, link marked as the current section, label. All
/// seven are real pages in both builds.
const RAIL: [(u8, Section, &str, &str, &str); 7] = [
    (
        1,
        Section::Memos,
        "<a href=\"/\">",
        "<a href=\"/\" aria-current=\"page\">",
        strings::NAV_MEMOS,
    ),
    (
        2,
        Section::Projects,
        "<a href=\"/projects\">",
        "<a href=\"/projects\" aria-current=\"page\">",
        strings::NAV_PROJECTS,
    ),
    (
        3,
        Section::Tasks,
        "<a href=\"/tasks\">",
        "<a href=\"/tasks\" aria-current=\"page\">",
        strings::NAV_TASKS,
    ),
    (
        4,
        Section::Calendar,
        "<a href=\"/calendar\">",
        "<a href=\"/calendar\" aria-current=\"page\">",
        strings::NAV_CALENDAR,
    ),
    (
        5,
        Section::Tags,
        "<a href=\"/tags\">",
        "<a href=\"/tags\" aria-current=\"page\">",
        strings::NAV_TAGS,
    ),
    (
        6,
        Section::Questions,
        "<a href=\"/questions\">",
        "<a href=\"/questions\" aria-current=\"page\">",
        strings::NAV_QUESTIONS,
    ),
    (
        7,
        Section::Settings,
        "<a href=\"/settings\">",
        "<a href=\"/settings\" aria-current=\"page\">",
        strings::NAV_SETTINGS,
    ),
];

/// The segments of the storage readout (the device's progress bar).
const SEGMENTS: u64 = 10;

/// The key legend: key, the gesture glyph it stands for, what it does. The `assets`
/// test keeps it in step with `app.js`.
pub const LEGEND: [(&str, &str, &str); 7] = [
    (
        strings::KEY_NEXT,
        "<span class=\"g\" aria-hidden=\"true\"><i></i></span>",
        strings::LEGEND_NEXT,
    ),
    (
        strings::KEY_PREV,
        "<span class=\"g long\" aria-hidden=\"true\"><i></i></span>",
        strings::LEGEND_PREV,
    ),
    (
        strings::KEY_ACT,
        "<span class=\"g tri\" aria-hidden=\"true\"></span>",
        strings::LEGEND_ACT,
    ),
    (
        strings::KEY_BACK,
        "<span class=\"g\" aria-hidden=\"true\"><i></i><i></i></span>",
        strings::LEGEND_BACK,
    ),
    (
        strings::KEY_JUMP,
        "<span class=\"g\" aria-hidden=\"true\"><i></i><i></i></span>",
        strings::LEGEND_JUMP,
    ),
    (
        strings::KEY_PLAY,
        "<span class=\"g tri\" aria-hidden=\"true\"></span>",
        strings::LEGEND_PLAY,
    ),
    (
        strings::KEY_INVERT,
        "<span class=\"g\" aria-hidden=\"true\"><i></i></span>",
        strings::LEGEND_INVERT,
    ),
];

/// The header's A-style labels: what A and B do in this section. B is always `BACK`, a link to
/// the memos (the keyboard's `Esc`).
fn labels(section: Option<Section>) -> (&'static str, &'static str) {
    match section {
        Some(Section::Settings) => (strings::ACT_SET, strings::ACT_BACK),
        Some(Section::Status) => (strings::ACT_RELOAD, strings::ACT_BACK),
        Some(_) => (strings::ACT_OPEN, strings::ACT_BACK),
        None => (strings::ACT_HOME, strings::ACT_BACK),
    }
}

/// The network the readout names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Network {
    Home { ssid: String },
    Hotspot { ssid: String },
    Unknown,
}

/// What the header and the device block show, from the device's status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Readouts {
    /// The device's name on the network (or its address) and the device block's name.
    pub device: String,
    pub network: Network,
    /// Card space used, in segments of ten; `None` without a card.
    pub storage: Option<u8>,
    pub battery: Option<u8>,
    /// The device clock as `14:01` in the device's zone; `None` while it is not set.
    pub clock: Option<String>,
    pub firmware: String,
    /// The last clock sync as `21 Oct 14:03` in the device's zone; `None` when it never was.
    pub last_sync: Option<String>,
    /// The memo count next to the rail's first row; `None` without a card.
    pub memos: Option<usize>,
    /// The questions waiting, next to the rail's `07 clarify`; emphasised over 0.
    pub questions: u32,
}

impl Readouts {
    /// The readouts of a device status, times in the device's zone.
    pub fn of(status: &Status, tz: &TzRule) -> Readouts {
        let network = match &status.network {
            NetworkMode::Home { ssid } => Network::Home {
                ssid: ssid.as_str().to_string(),
            },
            NetworkMode::Hotspot { ssid } => Network::Hotspot { ssid: ssid.clone() },
        };
        let storage = status.card.map(|card| {
            let used = card.total.saturating_sub(card.free);
            segments(used, card.total)
        });
        Readouts {
            device: status
                .host
                .clone()
                .unwrap_or_else(|| status.addr.to_string()),
            network,
            storage,
            battery: status.battery.shown_percent(),
            clock: status
                .clock
                .and_then(|now| tz.local_from_utc(now))
                .map(|local| fmt_clock(&local)),
            firmware: status.firmware.clone(),
            last_sync: status
                .last
                .clock
                .and_then(|at| tz.local_from_utc(at))
                .map(|local| fmt_day_time(&local)),
            memos: status.card.map(|_| status.recordings),
            questions: status.questions,
        }
    }

    /// The readouts of a page answered before the device was asked (a refused request).
    pub fn unknown() -> Readouts {
        Readouts {
            device: String::new(),
            network: Network::Unknown,
            storage: None,
            battery: None,
            clock: None,
            firmware: String::new(),
            last_sync: None,
            memos: None,
            questions: 0,
        }
    }
}

/// `used` of `total` as full segments of [`SEGMENTS`], rounded to the nearest; a card that is
/// not empty shows at least one segment.
fn segments(used: u64, total: u64) -> u8 {
    if total == 0 {
        return 0;
    }
    let scaled = u128::from(used) * u128::from(SEGMENTS) * 2 + u128::from(total);
    let rounded = (scaled / (u128::from(total) * 2)) as u64;
    let shown = if used > 0 { rounded.max(1) } else { 0 };
    shown.min(SEGMENTS) as u8
}

/// The frame of every page: head, header, rail, the notice, then `main`.
pub fn layout(
    section: Option<Section>,
    title: &str,
    notice: Option<Notice>,
    readouts: &Readouts,
    main: &Html,
) -> Html {
    frame(section, title, notice, None, false, readouts, main)
}

/// [`layout`] for a page that also loads the second script and style sheet (`/a/more.js`,
/// `/a/more.css`: the Outlet group and the pages that came with it).
pub fn layout_more(
    section: Option<Section>,
    title: &str,
    notice: Option<Notice>,
    readouts: &Readouts,
    main: &Html,
) -> Html {
    frame(section, title, notice, None, true, readouts, main)
}

/// [`layout`] for a page the browser reloads every `secs` seconds (no script needed).
pub fn layout_refreshing(
    section: Option<Section>,
    title: &str,
    secs: u8,
    readouts: &Readouts,
    main: &Html,
) -> Html {
    frame(section, title, None, Some(secs), false, readouts, main)
}

/// [`layout_refreshing`] for a page whose second script polls sooner (`/a/more.js`).
pub fn layout_refreshing_more(
    section: Option<Section>,
    title: &str,
    secs: u8,
    readouts: &Readouts,
    main: &Html,
) -> Html {
    frame(section, title, None, Some(secs), true, readouts, main)
}

/// A page with no rail, no header and no readouts, for what a visitor sees before the login: only the style sheets, no script, no device data.
pub fn layout_bare(title: &str, main: &Html) -> Html {
    bare(title, false, main)
}

/// [`layout_bare`] with the page script, for the first run's zone step: it picks the
/// browser's zone and fills the browser's time.
pub fn layout_bare_script(title: &str, main: &Html) -> Html {
    bare(title, true, main)
}

fn bare(title: &str, script: bool, main: &Html) -> Html {
    let mut page = Html::new();
    page.raw("<!doctype html><html lang=\"en\" data-theme=\"dark\"><head><meta charset=\"utf-8\">")
        .raw("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">")
        .raw("<meta name=\"color-scheme\" content=\"dark light\"><title>")
        .text(title)
        .text(strings::TITLE_SEP)
        .text(strings::SITE)
        .raw("</title><link rel=\"icon\" href=\"/favicon.svg\" type=\"image/svg+xml\">")
        .raw("<link rel=\"stylesheet\" href=\"/a/style.css?v=")
        .display(BuildId)
        .raw("\"><link rel=\"stylesheet\" href=\"/a/more.css?v=")
        .display(BuildId);
    if script {
        page.raw("\"><script src=\"/a/app.js?v=")
            .display(BuildId)
            .raw("\" defer></script></head>");
    } else {
        page.raw("\"></head>");
    }
    page.raw("<body><main class=\"main bare\">")
        .push(main)
        .raw("</main></body></html>");
    page
}

fn frame(
    section: Option<Section>,
    title: &str,
    notice: Option<Notice>,
    refresh: Option<u8>,
    more: bool,
    readouts: &Readouts,
    main: &Html,
) -> Html {
    let mut page = Html::new();
    page.raw("<!doctype html><html lang=\"en\" data-theme=\"dark\"><head><meta charset=\"utf-8\">")
        .raw("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">")
        .raw("<meta name=\"color-scheme\" content=\"dark light\">");
    if let Some(secs) = refresh {
        page.raw("<meta http-equiv=\"refresh\" content=\"")
            .display(secs)
            .raw("\">");
    }
    page.raw("<title>")
        .text(title)
        .text(strings::TITLE_SEP)
        .text(strings::SITE)
        .raw("</title><link rel=\"icon\" href=\"/favicon.svg\" type=\"image/svg+xml\">")
        .raw("<link rel=\"stylesheet\" href=\"/a/style.css?v=")
        .display(BuildId)
        .raw("\"><script src=\"/a/app.js?v=")
        .display(BuildId)
        .raw("\" defer></script>");
    if more {
        page.raw("<link rel=\"stylesheet\" href=\"/a/more.css?v=")
            .display(BuildId)
            .raw("\"><script src=\"/a/more.js?v=")
            .display(BuildId)
            .raw("\" defer></script>");
    }
    page.raw("</head><body class=\"app\">");
    header(&mut page, section, readouts);
    rail(&mut page, section, readouts);
    page.raw("<main class=\"main\">");
    if let Some(notice) = notice {
        page.raw(if notice.is_problem() {
            "<p class=\"notice toast problem\" role=\"alert\">"
        } else {
            "<p class=\"notice toast\" role=\"status\">"
        })
        .text(notice.text())
        .raw("</p>");
    }
    page.push(main).raw("</main></body></html>");
    page
}

/// The inverted header: the A-style labels at the left, the readouts at the right.
fn header(page: &mut Html, section: Option<Section>, readouts: &Readouts) {
    let (a, b) = labels(section);
    page.raw("<header class=\"hdr\"><span class=\"lbl act\"><span class=\"g tri\" aria-hidden=\"true\"></span>")
        .text(a)
        .raw("</span><a class=\"lbl act hide-s\" href=\"/\" data-back title=\"")
        .text(strings::TITLE_BACK)
        .raw("\"><span class=\"g long\" aria-hidden=\"true\"><i></i></span>")
        .text(b)
        .raw("</a><span class=\"sp\"></span>");
    if !readouts.device.is_empty() {
        page.raw("<a class=\"lbl hide-s\" href=\"/status\" title=\"")
            .text(strings::TITLE_ADDRESS)
            .raw("\">")
            .text(&readouts.device)
            .raw("</a>");
    }
    let (wifi, ssid) = match &readouts.network {
        Network::Home { ssid } => (strings::WIFI_HOME, ssid.as_str()),
        Network::Hotspot { ssid } => (strings::WIFI_HOTSPOT, ssid.as_str()),
        Network::Unknown => (strings::WIFI_UNKNOWN, ""),
    };
    page.raw("<span class=\"lbl hide-s\" title=\"")
        .text(strings::TITLE_NETWORK)
        .text(if ssid.is_empty() {
            ""
        } else {
            strings::TITLE_SEP
        })
        .text(ssid)
        .raw("\">")
        .text(strings::READ_WIFI)
        .raw(" ")
        .text(wifi)
        .raw("</span><span class=\"lbl hide-s\" title=\"")
        .text(strings::TITLE_STORAGE)
        .raw("\"><span>")
        .text(strings::READ_STORAGE)
        .raw("</span>");
    segment_bar(page, readouts.storage);
    page.raw("</span><a class=\"lbl bat\" href=\"/status\" title=\"")
        .text(strings::TITLE_BATTERY)
        .raw("\">")
        .text(strings::READ_BATTERY)
        .raw(" ");
    match readouts.battery {
        Some(percent) => page.display(percent),
        None => page.text(strings::NO_VALUE),
    };
    page.raw("</a><time class=\"lbl\" title=\"")
        .text(strings::TITLE_CLOCK)
        .raw("\">")
        .text(readouts.clock.as_deref().unwrap_or(strings::NO_CLOCK))
        .raw("</time><button class=\"lbl\" type=\"button\" data-invert aria-pressed=\"false\" title=\"")
        .text(strings::TITLE_INVERT)
        .raw("\" hidden>")
        .text(strings::INVERT)
        .raw("</button></header>");
}

/// The header's ten cells, `on` of them filled; none filled when there is no value.
fn segment_bar(page: &mut Html, on: Option<u8>) {
    page.raw("<span class=\"seg\" aria-hidden=\"true\">");
    for cell in 0..SEGMENTS as u8 {
        page.raw(if on.is_some_and(|on| cell < on) {
            "<i class=\"on\"></i>"
        } else {
            "<i></i>"
        });
    }
    page.raw("</span>");
}

/// The rail: the numbered sections, the key legend and the device block.
fn rail(page: &mut Html, section: Option<Section>, readouts: &Readouts) {
    page.raw("<aside class=\"rail\"><a class=\"logo\" href=\"/\" aria-label=\"")
        .text(strings::SITE)
        .raw("\"></a><nav aria-label=\"")
        .text(strings::NAV_LABEL)
        .raw("\">");
    for (number, item, link, current, label) in RAIL {
        page.raw(if Some(item) == section { current } else { link });
        // The key `1`…`7` follows the link with that number.
        page.raw("<span class=\"n\" data-n=\"")
            .display(number)
            .raw("\">")
            .display(format_args!("{:02}", number))
            .raw("</span>")
            .text(label);
        if item == Section::Memos {
            if let Some(memos) = readouts.memos {
                page.raw("<span class=\"c\">").display(memos).raw("</span>");
            }
        }
        if item == Section::Questions && readouts.questions > 0 {
            page.raw("<span class=\"c q\">")
                .display(readouts.questions)
                .raw("</span>");
        }
        page.raw("</a>");
    }
    page.raw("</nav><div class=\"keys lbl\" aria-label=\"")
        .text(strings::KEYS_LABEL)
        .raw("\">");
    for (key, glyph, legend) in LEGEND {
        page.raw("<div><kbd>")
            .text(key)
            .raw("</kbd>")
            .raw(glyph)
            .text(legend)
            .raw("</div>");
    }
    page.raw("</div>");
    device_block(page, section, readouts);
    page.raw("</aside>");
}

/// The device block: name, firmware, last sync; it leads to the status page.
fn device_block(page: &mut Html, section: Option<Section>, readouts: &Readouts) {
    page.raw(if section == Some(Section::Status) {
        "<a class=\"dev lbl\" href=\"/status\" aria-current=\"page\" title=\""
    } else {
        "<a class=\"dev lbl\" href=\"/status\" title=\""
    })
    .text(strings::TITLE_DEVICE)
    .raw("\"><span>")
    .text(strings::DEVICE)
    .raw(" ")
    .text(&readouts.device)
    .raw("</span><span>")
    .text(strings::FW)
    .raw(" ")
    .text(&readouts.firmware)
    .raw("</span><span class=\"dim\">")
    .text(strings::LAST_SYNC)
    .raw("<b>")
    .text(readouts.last_sync.as_deref().unwrap_or(strings::NO_SYNC))
    .raw("</b></span></a>");
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use nota_core::battery::BatteryReading;
    use nota_core::time::UnixSecs;
    use nota_core::tz::UTC;

    use super::*;
    use crate::backend::CardSpace;

    fn status(card: Option<CardSpace>) -> Status {
        Status {
            battery: BatteryReading::none(),
            card,
            recordings: 47,
            questions: 3,
            clock: Some(UnixSecs::new(1_761_228_060)),
            network: NetworkMode::Hotspot {
                ssid: "NOTA-1234".to_string(),
            },
            addr: Ipv4Addr::new(192, 168, 4, 1),
            host: None,
            firmware: "0.4.1".to_string(),
            lock: None,
            last: nota_core::stats::LastTimes {
                clock: Some(UnixSecs::new(1_761_224_460)),
                ..Default::default()
            },
        }
    }

    #[test]
    fn segments_round_and_never_hide_a_used_card() {
        assert_eq!(segments(0, 100), 0);
        assert_eq!(segments(1, 1_000_000), 1);
        assert_eq!(segments(44, 100), 4);
        assert_eq!(segments(45, 100), 5);
        assert_eq!(segments(100, 100), 10);
        assert_eq!(segments(200, 100), 10);
        assert_eq!(segments(5, 0), 0);
    }

    #[test]
    fn readouts_come_from_the_status() {
        let readouts = Readouts::of(
            &status(Some(CardSpace {
                free: 3_000,
                total: 10_000,
            })),
            &UTC,
        );
        assert_eq!(readouts.device, "192.168.4.1");
        assert_eq!(
            readouts.network,
            Network::Hotspot {
                ssid: "NOTA-1234".to_string()
            }
        );
        assert_eq!(readouts.storage, Some(7));
        assert_eq!(readouts.battery, None);
        assert_eq!(readouts.clock.as_deref(), Some("14:01"));
        assert_eq!(readouts.last_sync.as_deref(), Some("23 Oct 13:01"));
        assert_eq!(readouts.memos, Some(47));
        let no_card = Readouts::of(&status(None), &UTC);
        assert_eq!(no_card.storage, None);
        assert_eq!(no_card.memos, None);
    }

    #[test]
    fn the_shell_marks_the_section_and_shows_the_readouts() {
        let readouts = Readouts::of(
            &status(Some(CardSpace {
                free: 3_000,
                total: 10_000,
            })),
            &UTC,
        );
        let html = layout(
            Some(Section::Settings),
            "A <b>",
            Some(Notice::InUse),
            &readouts,
            &Html::new(),
        )
        .into_string();
        assert!(html.starts_with("<!doctype html><html lang=\"en\" data-theme=\"dark\">"));
        assert!(html.contains("<title>A &lt;b&gt; · microNOTA</title>"));
        assert!(html.contains(
            "<a href=\"/settings\" aria-current=\"page\"><span class=\"n\" data-n=\"7\">07</span>settings</a>"
        ));
        assert!(html.contains(
            "<span class=\"n\" data-n=\"1\">01</span>memos<span class=\"c\">47</span></a>"
        ));
        assert!(html.contains("<a class=\"lbl act hide-s\" href=\"/\" data-back title=\"Back to the memos\"><span class=\"g long\" aria-hidden=\"true\"><i></i></span>BACK</a>"));
        assert!(html.contains("<span class=\"g tri\" aria-hidden=\"true\"></span>SET</span>"));
        assert_eq!(html.matches("aria-current").count(), 1);
        assert!(html.contains("WIFI HOTSPOT"));
        assert_eq!(html.matches("<i class=\"on\"></i>").count(), 7);
        assert!(html.contains("<a class=\"lbl bat\" href=\"/status\" title=\"Battery: the status\">BAT --</a><time class=\"lbl\" title=\"Device clock\">14:01</time>"));
        assert!(html.contains("<p class=\"notice toast problem\" role=\"alert\">"));
        assert!(html.contains("<kbd>↓ j</kbd>"));
        assert!(html.contains("<a class=\"dev lbl\" href=\"/status\" title="));
        assert!(html.contains("FW 0.4.1"));
        assert!(html.contains("LAST SYNC<b>23 Oct 13:01</b>"));
        assert!(html.ends_with("</main></body></html>"));
    }

    #[test]
    fn the_status_page_marks_the_device_block() {
        let html = layout(
            Some(Section::Status),
            "Status",
            None,
            &Readouts::unknown(),
            &Html::new(),
        )
        .into_string();
        assert!(html.contains("href=\"/status\" aria-current=\"page\""));
        assert_eq!(html.matches("aria-current").count(), 1);
        assert!(html.contains("BAT --"));
        assert!(html.contains("--:--"));
        assert!(!html.contains("<span class=\"c\">"));
    }

    #[test]
    fn the_rail_has_seven_numbered_rows_and_no_notes() {
        let html = layout(None, "x", None, &Readouts::unknown(), &Html::new()).into_string();
        assert_eq!(html.matches("<span class=\"n\" data-n=").count(), 7);
        assert!(!html.contains("href=\"/notes\""));
        assert!(!html.contains(">notes<"));
        // The keys follow the numbers on the rail (there is no `02 notes`).
        for (number, link, name) in [
            (1, "/", "memos"),
            (2, "/projects", "projects"),
            (3, "/tasks", "tasks"),
            (4, "/calendar", "calendar"),
            (5, "/tags", "tags"),
            (6, "/questions", "clarify"),
            (7, "/settings", "settings"),
        ] {
            let row = format!(
                "<a href=\"{link}\"><span class=\"n\" data-n=\"{number}\">{number:02}</span>{name}"
            );
            assert!(html.contains(&row), "{row}");
        }
    }

    #[test]
    fn the_waiting_count_follows_the_questions_row_emphasised_only_over_zero() {
        let page = |questions| {
            let mut readouts = Readouts::of(&status(None), &UTC);
            readouts.questions = questions;
            layout(None, "x", None, &readouts, &Html::new()).into_string()
        };
        assert!(page(3).contains(
            "<span class=\"n\" data-n=\"6\">06</span>clarify<span class=\"c q\">3</span></a>"
        ));
        assert_eq!(page(3).matches("c q").count(), 1);
        assert!(!page(0).contains("c q"));
        assert!(page(0).contains("<span class=\"n\" data-n=\"6\">06</span>clarify</a>"));
    }

    #[test]
    fn the_questions_section_is_marked_on_its_pages() {
        let html = layout(
            Some(Section::Questions),
            "x",
            None,
            &Readouts::unknown(),
            &Html::new(),
        )
        .into_string();
        assert!(html.contains(
            "<a href=\"/questions\" aria-current=\"page\"><span class=\"n\" data-n=\"6\">06</span>clarify</a>"
        ));
        assert_eq!(html.matches("aria-current").count(), 1);
    }
}

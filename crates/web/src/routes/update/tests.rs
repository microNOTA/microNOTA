// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Updates section: what it shows for each state of the device, Check now and the channel, the
//! question before an install and its words for every refusal and every missing condition, the
//! downgrade's confirmation (a downgrade or the previous version starts nothing without it), the
//! cross-site rule, a version that is gone, bytes that are no version, and that no asset address
//! (it may carry a token) reaches a page.

use core::net::Ipv4Addr;

use nota_core::format::{fmt_date_time, fmt_day};
use nota_core::params::UpdateChannel;
use nota_core::settings::Secret;
use nota_core::time::UnixSecs;
use nota_core::update::flow::card::CardOffer;
use nota_core::update::flow::start::Missing;
use nota_core::update::flow::store::{LookFailure, LookStatus};
use nota_core::update::flow::Offered;
use nota_core::update::manifest::releases::{Asset, Release};
use nota_core::update::manifest::{Refusal, Relation};
use nota_core::update::version::Version;
use nota_core::web::{ApInfo, WebReply};

use super::super::test_http::{get, post};
use crate::backend::{UpdateCannot, UpdateStart, UpdateView, WebBackend};
use crate::fake::FakeBackend;
use crate::pages::strings;

const NOW: i64 = 1_792_000_000;
const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const CROSS: &str = "Sec-Fetch-Site: cross-site\r\n";
const TOKEN_URL: &str =
    "https://objects.example.net/dl/rel-0.3.0/FIRMWARE.BIN?token=SECRET-ASSET-TOKEN-1234";
const NOTES_3: &str = "https://github.com/microNOTA/microNOTA/releases/tag/v0.3.0";

fn v(text: &str) -> Version {
    Version::parse(text).expect("a version")
}

fn release(text: &str, name: Option<&str>, prerelease: bool, days_ago: i64) -> Release {
    Release {
        tag: format!("v{text}"),
        version: v(text),
        name: name.map(str::to_string),
        prerelease,
        published: Some(UnixSecs::new(NOW - days_ago * 86_400)),
        notes_url: Some(format!(
            "https://github.com/microNOTA/microNOTA/releases/tag/v{text}"
        )),
        manifest: Asset {
            url: TOKEN_URL.replace("FIRMWARE.BIN", "manifest.json"),
            size: 600,
        },
        firmware: Asset {
            url: TOKEN_URL.to_string(),
            size: 1_000_000,
        },
    }
}

/// Running 0.2.0 with 0.3.0 on offer, 0.2.0 and 0.1.0 in the list, and 0.2.1 failed.
fn view() -> UpdateView {
    UpdateView {
        running: v("0.2.0"),
        updater: Some(3),
        channel: UpdateChannel::Stable,
        look: Some(UnixSecs::new(NOW)),
        result: Some(LookStatus::Answered),
        offered: Some(Offered {
            version: v("0.3.0"),
            published: Some(UnixSecs::new(NOW - 86_400)),
            notes_url: Some(NOTES_3.to_string()),
        }),
        card: None,
        failed: vec![v("0.2.1")],
        previous: Some(v("0.1.5")),
        releases: vec![
            release("0.3.0", Some("Spring"), false, 1),
            release("0.2.1", None, false, 5),
            release("0.2.0", None, false, 20),
            release("0.1.0", None, false, 90),
        ],
    }
}

fn device() -> FakeBackend {
    let fake = FakeBackend::new(2);
    fake.set_update_view(Some(view()));
    fake
}

fn section(fake: &FakeBackend) -> String {
    let answer = get(fake, "/settings/update");
    assert_eq!(answer.code, 200);
    answer.text()
}

fn card_of(page: &str, id: &str) -> String {
    let start = page
        .find(&format!("id=\"{id}\""))
        .unwrap_or_else(|| panic!("card {id} in {page}"));
    let end = start + page[start..].find("</section>").expect("end of card");
    page[start..end].to_string()
}

fn location(answer: &super::super::test_http::Answer) -> String {
    assert_eq!(answer.code, 303, "{}", answer.head);
    answer.header("location").expect("a location").to_string()
}

fn zone() -> nota_core::tz::TzRule {
    FakeBackend::new(2).settings().tz()
}

fn when(secs: i64) -> String {
    fmt_date_time(&zone().local_from_utc(UnixSecs::new(secs)).expect("a time"))
}

fn day(secs: i64) -> String {
    fmt_day(&zone().local_from_utc(UnixSecs::new(secs)).expect("a time"))
}

// --- what the section shows ---

#[test]
fn a_device_without_updates_says_so() {
    let fake = FakeBackend::new(2);
    let page = section(&fake);
    assert!(page.contains(strings::UPD_UNAVAILABLE));
    assert!(!page.contains("/settings/update/check"));
}

#[test]
fn the_section_shows_a_and_b_the_channel_and_the_last_look() {
    let page = section(&device());
    let versions = card_of(&page, "update-versions");
    assert!(versions.contains("0.2.0"));
    assert!(versions.contains(&strings::upd_updater(3)));
    assert!(versions.contains(strings::upd_channel(UpdateChannel::Stable)));
    let look = card_of(&page, "update-look");
    assert!(look.contains(&strings::upd_look_answered(Some(&when(NOW)))));
    assert!(look.contains("action=\"/settings/update/check\""));
    assert!(look.contains(strings::UPD_CHECK_NOW));
}

#[test]
fn a_failed_look_is_shown_with_its_time_and_reason() {
    for (failure, words) in [
        (LookFailure::NoAnswer, "no answer"),
        (LookFailure::BadAnswer, "could not be used"),
    ] {
        let fake = device();
        fake.set_update_view(Some(UpdateView {
            result: Some(LookStatus::Failed(failure)),
            ..view()
        }));
        let look = card_of(&section(&fake), "update-look");
        assert!(look.contains(&strings::upd_look_failed(Some(&when(NOW)), failure)));
        assert!(look.contains(words), "{look}");
    }
}

#[test]
fn a_device_that_never_looked_says_so() {
    let fake = device();
    fake.set_update_view(Some(UpdateView {
        look: None,
        result: None,
        offered: None,
        ..view()
    }));
    let page = section(&fake);
    assert!(card_of(&page, "update-look").contains(strings::UPD_LOOK_NEVER));
    assert!(card_of(&page, "update-offer").contains(strings::UPD_NOTHING_OFFERED));
}

#[test]
fn the_offered_version_has_its_date_its_notes_and_an_install_link() {
    let offer = card_of(&section(&device()), "update-offer");
    assert!(offer.contains(&strings::upd_offered(&v("0.3.0"))));
    assert!(offer.contains(&day(NOW - 86_400)));
    assert!(offer.contains(&format!("href=\"{NOTES_3}\"")));
    assert!(offer.contains("href=\"/settings/update/install?from=release&amp;version=0.3.0\""));
}

#[test]
fn a_notes_link_that_is_not_https_is_not_written() {
    let fake = device();
    let mut odd = view();
    odd.offered = Some(Offered {
        version: v("0.3.0"),
        published: None,
        notes_url: Some("javascript:alert(1)".to_string()),
    });
    odd.releases[0].notes_url = Some("http://example.com/x".to_string());
    fake.set_update_view(Some(odd));
    let page = section(&fake);
    assert!(!page.contains("javascript:"));
    assert!(!page.contains("http://example.com"));
}

#[test]
fn the_list_has_the_channel_s_newest_with_relations_installs_and_the_failed_mark() {
    let list = card_of(&section(&device()), "update-list");
    assert!(list.contains("0.3.0: Spring"));
    assert!(list.contains(strings::UPD_REL_NEWER));
    assert!(list.contains(strings::UPD_REL_RUNNING));
    assert!(list.contains(strings::UPD_REL_OLDER));
    assert!(list.contains(&day(NOW - 20 * 86_400)));
    // the running version has no install; every other row has one
    assert_eq!(list.matches("/settings/update/install?").count(), 3);
    assert!(!list.contains("version=0.2.0\""));
    // 0.2.1 failed: listed, marked, and named apart
    assert!(list.contains(strings::UPD_FAILED_MARK));
    assert!(list.contains(&strings::upd_failed_line(&[v("0.2.1")])));
}

#[test]
fn the_list_is_the_p_upd_list_newest_of_the_channel() {
    let fake = device();
    let mut many = view();
    many.releases = (0..14)
        .map(|n| release(&format!("0.{}.0", n + 3), None, false, 1))
        .collect();
    many.releases.push(release("0.20.0-rc.1", None, true, 1));
    fake.set_update_view(Some(many.clone()));
    let list = card_of(&section(&fake), "update-list");
    assert_eq!(
        list.matches("/settings/update/install?").count(),
        nota_core::params::P_UPD_LIST
    );
    assert!(list.contains("0.16.0") && !list.contains("0.20.0-rc.1"));
    many.channel = UpdateChannel::Preview;
    fake.set_update_view(Some(many));
    assert!(card_of(&section(&fake), "update-list").contains("0.20.0-rc.1"));
}

#[test]
fn an_empty_list_says_check_now_fetches_it() {
    let fake = device();
    fake.set_update_view(Some(UpdateView {
        releases: Vec::new(),
        ..view()
    }));
    assert!(card_of(&section(&fake), "update-list").contains(strings::UPD_LIST_NONE));
}

#[test]
fn the_previous_version_is_offered_when_kept_and_explained_when_not() {
    let previous = card_of(&section(&device()), "update-previous");
    assert!(previous.contains(&strings::upd_previous(&v("0.1.5"))));
    assert!(previous.contains("href=\"/settings/update/install?from=previous\""));
    let fake = device();
    fake.set_update_view(Some(UpdateView {
        previous: None,
        ..view()
    }));
    let previous = card_of(&section(&fake), "update-previous");
    assert!(previous.contains(strings::UPD_PREVIOUS_NONE));
    assert!(!previous.contains("/settings/update/install"));
}

#[test]
fn a_file_on_the_card_shows_how_it_stands_and_that_it_failed_before() {
    let fake = device();
    assert!(!section(&fake).contains("id=\"update-card\""));
    for (relation, failed) in [
        (Relation::Newer, false),
        (Relation::Older, false),
        (Relation::Older, true),
    ] {
        fake.set_update_view(Some(UpdateView {
            card: Some(CardOffer {
                version: v("0.1.9"),
                data_gen: 1,
                min_updater: 1,
                sha256: [7; 32],
                relation,
                failed,
            }),
            ..view()
        }));
        let card = card_of(&section(&fake), "update-card");
        assert!(card.contains(&strings::upd_card_line(&v("0.1.9"), relation, failed)));
        assert!(card.contains("href=\"/settings/update/install?from=card\""));
        assert_eq!(card.contains(strings::UPD_FAILED_BEFORE), failed);
    }
}

#[test]
fn a_device_without_the_second_slot_says_one_usb_install_is_needed() {
    let fake = device();
    fake.set_update_view(Some(UpdateView {
        updater: None,
        ..view()
    }));
    let versions = card_of(&section(&fake), "update-versions");
    assert!(versions.contains(strings::UPD_NO_UPDATER));
}

#[test]
fn on_its_own_network_the_device_offers_no_look() {
    let fake = device();
    fake.set_hotspot(
        ApInfo {
            ssid: "NOTA-3F2A".to_string(),
            pass: Secret::new("hotspot-pass".to_string()),
            addr: Ipv4Addr::new(192, 168, 4, 1),
        },
        false,
    );
    let look = card_of(&section(&fake), "update-look");
    assert!(look.contains(strings::UPD_HOTSPOT_NOTE));
    assert!(!look.contains("/settings/update/check"));
}

#[test]
fn the_channel_form_marks_the_current_channel() {
    let fake = device();
    let form = card_of(&section(&fake), "update-channel");
    assert!(form.contains("value=\"stable\" checked"));
    assert!(!form.contains("value=\"preview\" checked"));
    assert!(form.contains(strings::UPD_CHANNEL_NOTE));
}

#[test]
fn only_the_updates_section_reads_the_update_state() {
    let fake = device();
    for section in [
        "device",
        "wifi",
        "transcription",
        "connections",
        "access",
        "data",
        "advanced",
    ] {
        assert_eq!(get(&fake, &format!("/settings/{section}")).code, 200);
    }
    assert_eq!(get(&fake, "/status").code, 200);
    assert_eq!(
        fake.update_view_reads(),
        0,
        "no other page waits for the application's update state"
    );
    section(&fake);
    assert_eq!(fake.update_view_reads(), 1);
}

#[test]
fn the_menu_lists_the_section() {
    let page = get(&device(), "/settings/device").text();
    assert!(page.contains("<a href=\"/settings/update\">"), "{page}");
    assert!(page.contains(">Updates<"));
}

// --- Check now and the channel ---

#[test]
fn check_now_asks_the_device_once_and_says_it_is_looking() {
    let fake = device();
    let answer = post(&fake, "/settings/update/check", SAME, "");
    assert_eq!(location(&answer), "/settings/update?msg=upd-checking");
    assert_eq!(fake.update_checks(), 1);
    let page = get(&fake, "/settings/update?msg=upd-checking").text();
    assert!(page.contains(strings::NOTICE_UPD_CHECKING));
}

#[test]
fn a_check_the_device_cannot_run_is_said_and_a_stranger_s_check_is_refused() {
    let fake = device();
    fake.set_update_check_reply(WebReply::Failed);
    let answer = post(&fake, "/settings/update/check", SAME, "");
    assert_eq!(location(&answer), "/settings/update?msg=upd-not-now");
    let cross = post(&fake, "/settings/update/check", CROSS, "");
    assert_eq!(cross.code, 403);
    assert_eq!(fake.update_checks(), 1, "the cross-site post asked nothing");
    assert_eq!(get(&fake, "/settings/update/check").code, 405);
}

#[test]
fn the_channel_is_stored_and_applies_at_the_next_look() {
    let fake = device();
    let answer = post(&fake, "/settings/update/channel", SAME, "channel=preview");
    assert_eq!(location(&answer), "/settings/update?msg=upd-channel");
    assert_eq!(fake.update_channels(), [UpdateChannel::Preview]);
    let page = get(&fake, "/settings/update?msg=upd-channel").text();
    assert!(page.contains(strings::NOTICE_UPD_CHANNEL));
    assert!(card_of(&page, "update-channel").contains("value=\"preview\" checked"));
}

#[test]
fn a_channel_that_is_none_is_not_stored() {
    let fake = device();
    for body in [
        "",
        "channel=",
        "channel=nightly",
        "channel=Stable",
        "other=preview",
    ] {
        let answer = post(&fake, "/settings/update/channel", SAME, body);
        assert_eq!(
            location(&answer),
            "/settings/update?msg=not-saved",
            "{body}"
        );
    }
    assert!(fake.update_channels().is_empty());
    assert_eq!(
        post(&fake, "/settings/update/channel", CROSS, "channel=preview").code,
        403
    );
    assert!(fake.update_channels().is_empty());
}

// --- the question before an install ---

fn question(fake: &FakeBackend, target: &str) -> String {
    let answer = get(fake, target);
    assert_eq!(answer.code, 200, "{target}: {}", answer.head);
    answer.text()
}

#[test]
fn a_newer_release_is_asked_once_and_the_device_is_asked_to_pick() {
    let fake = device();
    let page = question(&fake, "/settings/update/install?from=release&version=0.3.0");
    assert!(page.contains(strings::UPD_CONFIRM_TITLE));
    assert!(page.contains(strings::UPD_CONFIRM_DOWNLOAD));
    assert!(page.contains(&strings::upd_confirm_target(&v("0.3.0"))));
    assert!(!page.contains(&strings::upd_downgrade(&v("0.2.0"))));
    assert!(page.contains("action=\"/settings/update/install\""));
    assert!(page.contains("name=\"confirm\" value=\"1\""));
    assert!(page.contains(strings::UPD_CONFIRM_YES));
    assert_eq!(fake.update_picks(), [UpdateStart::Release(v("0.3.0"))]);
    assert!(fake.update_starts().is_empty(), "asking starts nothing");
}

#[test]
fn an_older_release_says_data_of_the_newer_version_may_be_lost() {
    let fake = device();
    let page = question(&fake, "/settings/update/install?from=release&version=0.1.0");
    assert!(page.contains(&strings::upd_downgrade(&v("0.2.0"))));
    assert!(page.contains("may be lost"));
    assert!(page.contains(strings::UPD_CONFIRM_DOWNGRADE_YES));
    assert!(page.contains("name=\"confirm\" value=\"1\""));
}

#[test]
fn the_previous_version_is_a_downgrade_without_a_network() {
    let fake = device();
    let page = question(&fake, "/settings/update/install?from=previous");
    assert!(page.contains(&strings::upd_confirm_previous(Some(&v("0.1.5")))));
    assert!(page.contains(&strings::upd_downgrade(&v("0.2.0"))));
    assert!(page.contains(strings::UPD_CONFIRM_LOCAL));
    assert!(!page.contains(strings::UPD_CONFIRM_DOWNLOAD));
    assert!(page.contains("name=\"from\" value=\"previous\""));
}

#[test]
fn a_failed_version_may_be_picked_and_says_it_failed_before() {
    let fake = device();
    let page = question(&fake, "/settings/update/install?from=release&version=0.2.1");
    assert!(page.contains(strings::UPD_FAILED_BEFORE));
    assert!(page.contains(strings::UPD_CONFIRM_YES));
}

#[test]
fn every_refusal_and_every_missing_condition_is_said_in_its_own_words_and_offers_no_button() {
    let refusals = [
        Refusal::Inconsistent,
        Refusal::Board,
        Refusal::Chip,
        Refusal::UpdaterTooOld,
        Refusal::DataGeneration,
    ];
    let mut missing: Vec<Missing> = vec![
        Missing::Card,
        Missing::Room,
        Missing::Battery,
        Missing::Recording,
        Missing::Playing,
        Missing::Slot,
    ];
    missing.extend(refusals.map(Missing::Fit));
    let mut cannots: Vec<UpdateCannot> = missing.into_iter().map(UpdateCannot::Missing).collect();
    cannots.extend([
        UpdateCannot::NoNetwork,
        UpdateCannot::NoManifest,
        UpdateCannot::Busy,
        UpdateCannot::Unavailable,
    ]);
    let mut seen: Vec<String> = Vec::new();
    for cannot in cannots {
        let words = strings::upd_cannot(cannot);
        assert!(
            !words.is_empty() && words.ends_with('.'),
            "{cannot:?}: {words}"
        );
        let fake = device();
        fake.set_update_pick(Err(cannot));
        let page = question(&fake, "/settings/update/install?from=release&version=0.3.0");
        assert!(page.contains(strings::UPD_CANNOT_TITLE), "{cannot:?}");
        assert!(
            page.contains(&words.replace('\'', "&#39;")),
            "{cannot:?}: {words}"
        );
        assert!(page.contains(strings::UPD_CANNOT_NOTE));
        assert!(
            !page.contains("action=\"/settings/update/install\""),
            "{cannot:?}"
        );
        assert!(!seen.contains(&words), "{cannot:?} shares its words");
        seen.push(words);
    }
    assert_eq!(seen.len(), 15);
}

#[test]
fn a_version_that_is_not_listed_or_is_running_or_is_no_version_is_gone_and_asks_nothing() {
    let fake = device();
    for target in [
        "/settings/update/install?from=release&version=9.9.9",
        "/settings/update/install?from=release&version=0.2.0",
        "/settings/update/install?from=release&version=not-a-version",
        "/settings/update/install?from=release&version=",
        "/settings/update/install?from=release",
        "/settings/update/install?from=elsewhere",
        "/settings/update/install?from=card",
        "/settings/update/install",
    ] {
        let answer = get(&fake, target);
        assert_eq!(
            location(&answer),
            "/settings/update?msg=upd-gone",
            "{target}"
        );
    }
    fake.set_update_view(Some(UpdateView {
        previous: None,
        ..view()
    }));
    let answer = get(&fake, "/settings/update/install?from=previous");
    assert_eq!(location(&answer), "/settings/update?msg=upd-gone");
    assert!(fake.update_picks().is_empty());
    let page = get(&fake, "/settings/update?msg=upd-gone").text();
    assert!(page.contains(strings::NOTICE_UPD_GONE));
}

#[test]
fn a_device_without_updates_has_nothing_to_ask() {
    let fake = FakeBackend::new(2);
    let answer = get(&fake, "/settings/update/install?from=previous");
    assert_eq!(location(&answer), "/settings/update?msg=upd-not-now");
}

// --- the start ---

fn install(fake: &FakeBackend, body: &str) -> super::super::test_http::Answer {
    post(fake, "/settings/update/install", SAME, body)
}

#[test]
fn a_newer_release_starts_and_says_so() {
    let fake = device();
    let answer = install(&fake, "from=release&version=0.3.0&confirm=1");
    assert_eq!(location(&answer), "/settings/update?msg=upd-started");
    assert_eq!(fake.update_starts(), [UpdateStart::Release(v("0.3.0"))]);
    let page = get(&fake, "/settings/update?msg=upd-started").text();
    assert!(page.contains(strings::NOTICE_UPD_STARTED));
}

#[test]
fn a_downgrade_starts_nothing_without_its_confirmation_and_goes_to_the_question() {
    let fake = device();
    for (body, question) in [
        (
            "from=release&version=0.1.0",
            "/settings/update/install?from=release&version=0.1.0",
        ),
        (
            "from=release&version=0.1.0&confirm=0",
            "/settings/update/install?from=release&version=0.1.0",
        ),
        ("from=previous", "/settings/update/install?from=previous"),
        (
            "from=previous&confirm=yes",
            "/settings/update/install?from=previous",
        ),
    ] {
        let answer = install(&fake, body);
        assert_eq!(location(&answer), question, "{body}");
    }
    assert!(fake.update_starts().is_empty());
}

#[test]
fn a_confirmed_downgrade_and_the_previous_version_start() {
    let fake = device();
    assert_eq!(
        location(&install(&fake, "from=release&version=0.1.0&confirm=1")),
        "/settings/update?msg=upd-started"
    );
    assert_eq!(
        location(&install(&fake, "from=previous&confirm=1")),
        "/settings/update?msg=upd-started"
    );
    assert_eq!(
        fake.update_starts(),
        [UpdateStart::Release(v("0.1.0")), UpdateStart::Previous]
    );
}

#[test]
fn the_card_s_older_file_needs_the_confirmation_and_a_newer_one_does_not() {
    let fake = device();
    let with = |relation| UpdateView {
        card: Some(CardOffer {
            version: v("0.1.9"),
            data_gen: 1,
            min_updater: 1,
            sha256: [7; 32],
            relation,
            failed: false,
        }),
        ..view()
    };
    fake.set_update_view(Some(with(Relation::Older)));
    assert_eq!(
        location(&install(&fake, "from=card")),
        "/settings/update/install?from=card"
    );
    assert!(fake.update_starts().is_empty());
    assert_eq!(
        location(&install(&fake, "from=card&confirm=1")),
        "/settings/update?msg=upd-started"
    );
    fake.set_update_view(Some(with(Relation::Newer)));
    assert_eq!(
        location(&install(&fake, "from=card")),
        "/settings/update?msg=upd-started"
    );
    assert_eq!(fake.update_starts(), [UpdateStart::Card, UpdateStart::Card]);
}

#[test]
fn an_update_that_cannot_start_says_why_in_words_and_changes_nothing() {
    let fake = device();
    fake.set_update_start(Err(UpdateCannot::Missing(Missing::Battery)));
    let answer = install(&fake, "from=release&version=0.3.0&confirm=1");
    assert_eq!(answer.code, 409);
    let page = answer.text();
    assert!(page.contains(&strings::upd_cannot(UpdateCannot::Missing(
        Missing::Battery
    ))));
    assert!(!page.contains("action=\"/settings/update/install\""));
}

#[test]
fn a_cross_site_post_and_a_post_naming_nothing_start_nothing() {
    let fake = device();
    let cross = post(
        &fake,
        "/settings/update/install",
        CROSS,
        "from=release&version=0.3.0&confirm=1",
    );
    assert_eq!(cross.code, 403);
    for body in [
        "",
        "from=release",
        "from=release&version=0.3.0.0&confirm=1",
        "from=release&version=%FF&confirm=1",
        "from=nothing&confirm=1",
        "version=0.3.0&confirm=1",
    ] {
        let answer = install(&fake, body);
        assert!(
            answer.code == 303 || answer.code == 400,
            "{body}: {}",
            answer.code
        );
        if answer.code == 303 {
            assert_eq!(location(&answer), "/settings/update?msg=upd-gone", "{body}");
        }
    }
    assert!(fake.update_starts().is_empty());
}

#[test]
fn a_version_text_of_any_length_or_bytes_never_panics() {
    let fake = device();
    let long = "9".repeat(500);
    for text in [
        long.as_str(),
        "1.2.3-",
        "1.2.3+",
        "..",
        "1.2.3-é",
        "-1.0.0",
        "99999999999.0.0",
        "0.3.0%00",
    ] {
        let encoded = crate::http::percent_encode(text);
        let target = format!("/settings/update/install?from=release&version={encoded}");
        assert_eq!(get(&fake, &target).code, 303, "{text}");
        let answer = install(&fake, &format!("from=release&version={encoded}&confirm=1"));
        assert_eq!(answer.code, 303, "{text}");
    }
    assert!(fake.update_starts().is_empty());
}

#[test]
fn only_get_asks_the_question_and_only_post_starts() {
    let fake = device();
    assert_eq!(get(&fake, "/settings/update/channel").code, 405);
    assert_eq!(
        post(&fake, "/settings/update/install?from=previous", SAME, "").code,
        303
    );
    assert!(fake.update_starts().is_empty());
}

// --- secrecy (rule 3) ---

#[test]
fn no_asset_address_or_token_reaches_any_page_of_the_section() {
    let fake = device();
    fake.set_update_view(Some(UpdateView {
        card: Some(CardOffer {
            version: v("0.1.9"),
            data_gen: 1,
            min_updater: 1,
            sha256: [7; 32],
            relation: Relation::Older,
            failed: false,
        }),
        ..view()
    }));
    let pages = [
        get(&fake, "/settings/update").text(),
        get(&fake, "/settings/update?msg=upd-started").text(),
        get(&fake, "/settings/update/install?from=release&version=0.3.0").text(),
        get(&fake, "/settings/update/install?from=card").text(),
        {
            fake.set_update_start(Err(UpdateCannot::NoManifest));
            install(&fake, "from=release&version=0.3.0&confirm=1").text()
        },
    ];
    for page in pages {
        for secret in [
            "SECRET-ASSET-TOKEN",
            "objects.example.net",
            "FIRMWARE.BIN",
            "manifest.json",
            "sha256",
        ] {
            assert!(!page.contains(secret), "{secret} on a page");
        }
    }
    assert!(
        pages_control(&fake).contains("0.3.0"),
        "control: the page does show the release"
    );
}

fn pages_control(fake: &FakeBackend) -> String {
    get(fake, "/settings/update").text()
}

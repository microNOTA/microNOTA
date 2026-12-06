// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The settings' sections and their addresses.

use super::section_of;
use crate::fake::FakeBackend;
use crate::pages::settings::SettingsSection;
use crate::pages::strings;
use crate::routes::test_http::{get, post, request};

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";

/// A device with a key saved, so the key's own forms are on the page.
fn keyed() -> FakeBackend {
    let fake = FakeBackend::new(3);
    fake.set_key(Some("sk-test-key-0001"));
    fake
}

/// The section a page shows: the one link of the menu marked `aria-current`.
fn current(html: &str) -> Vec<&str> {
    html.split("<a href=\"/settings/")
        .skip(1)
        .filter_map(|rest| {
            let (key, tail) = rest.split_once('"')?;
            tail.starts_with(" aria-current=\"page\"").then_some(key)
        })
        .collect()
}

#[test]
fn every_section_has_its_address_and_a_name_and_the_keys_are_the_plans() {
    let keys: Vec<&str> = SettingsSection::ALL.iter().map(|s| s.key()).collect();
    assert_eq!(
        keys,
        [
            "device",
            "wifi",
            "transcription",
            "connections",
            "access",
            "data",
            "card",
            "update",
            "advanced"
        ]
    );
    for section in SettingsSection::ALL {
        assert_eq!(SettingsSection::from_key(section.key()), Some(section));
        assert_eq!(
            section_of(&format!("/settings/{}", section.key())),
            Some(section)
        );
    }
    assert_eq!(SettingsSection::from_key("Device"), None);
    assert_eq!(section_of("/settings"), None);
    assert_eq!(section_of("/settings/device/"), None);
    assert_eq!(section_of("/settings/network"), None);
}

#[test]
fn every_section_is_reached_by_its_address_and_by_a_link_without_scripts() {
    let fake = keyed();
    for section in SettingsSection::ALL {
        let path = format!("/settings/{}", section.key());
        let answer = get(&fake, &path);
        assert_eq!(answer.code, 200, "{path}");
        let html = answer.text();
        assert_eq!(
            current(&html),
            [section.key()],
            "{path}: one section is current"
        );
        for other in SettingsSection::ALL {
            let link = format!("<a href=\"/settings/{}\"", other.key());
            assert!(html.contains(&link), "{path}: no link to {}", other.key());
        }
        assert!(
            html.contains(&format!(">{}</span>", section.title())),
            "{path}"
        );
        assert_eq!(get(&fake, &format!("{path}?msg=not-saved")).code, 200);
    }
}

#[test]
fn settings_alone_is_the_device_section_and_setup_mode_opens_on_wi_fi() {
    let home = get(&FakeBackend::new(3), "/settings").text();
    assert_eq!(current(&home), ["device"]);
    assert!(home.contains("id=\"device\""));
    for other in ["id=\"network\"", "id=\"transcription\"", "id=\"reset\""] {
        assert!(!home.contains(other), "the first view is simple: {other}");
    }
    let fake = FakeBackend::new(3);
    fake.set_networks(nota_core::settings::Networks::new());
    fake.set_hotspot(
        nota_core::web::ApInfo {
            ssid: "NOTA-3F2A".to_string(),
            pass: nota_core::settings::Secret::new("k7m2p9x4qa".to_string()),
            addr: std::net::Ipv4Addr::new(192, 168, 4, 1),
        },
        true,
    );
    let setup = get(&fake, "/settings").text();
    assert_eq!(current(&setup), ["wifi"]);
    assert!(setup.contains("id=\"setup-zone\""));
}

#[test]
fn each_group_is_on_the_section_of_plan_5_6_and_on_no_other() {
    let fake = keyed();
    let groups = [
        ("device", "id=\"device\""),
        ("wifi", "id=\"network\""),
        ("wifi", "id=\"zone\""),
        ("transcription", "id=\"transcription\""),
        ("transcription", "id=\"sending\""),
        ("connections", "id=\"conn\""),
        ("connections", "id=\"outlet\""),
        ("access", "id=\"password\""),
        ("data", "href=\"/data\""),
        ("data", "href=\"/stats\""),
        ("data", "id=\"prices\""),
        ("advanced", "id=\"reset\""),
        ("advanced", "id=\"draw\""),
    ];
    for (home, marker) in groups {
        for section in SettingsSection::ALL {
            let html = get(&fake, &format!("/settings/{}", section.key())).text();
            assert_eq!(
                html.contains(marker),
                section.key() == home,
                "{marker} on {}",
                section.key()
            );
        }
    }
}

#[test]
fn a_section_takes_a_get_only_except_the_device_whose_rows_post_to_the_same_address() {
    let fake = FakeBackend::new(3);
    for section in SettingsSection::ALL {
        let path = format!("/settings/{}", section.key());
        let wrong = post(&fake, &path, SAME, "x=1");
        if section == SettingsSection::Device {
            assert_eq!(wrong.code, 303, "{path}: a device post is the row's");
            continue;
        }
        assert_eq!(wrong.code, 405, "{path}");
        assert_eq!(wrong.header("allow"), Some("GET, HEAD"));
        let put = request(
            &fake,
            &format!("PUT {path} HTTP/1.1\r\nHost: nota.local\r\n\r\n"),
        );
        assert_eq!(put.code, 405, "{path}");
    }
    assert_eq!(get(&fake, "/settings/nothing").code, 404);
    assert_eq!(get(&fake, "/settings/Wifi").code, 404);
    assert_eq!(get(&fake, "/settings/wifi/").code, 404);
}

/// Every form a section offers answers where it came from: a 303 to the section's own address, or
/// the section's page again with the refusal (400); the questions that stand between (a
/// confirmation, a progress page) are other pages.
#[test]
fn every_post_of_a_section_lands_on_its_section() {
    let fake = keyed();
    let mut posted = 0;
    for section in SettingsSection::ALL {
        let path = format!("/settings/{}", section.key());
        let html = get(&fake, &path).text();
        for form in html.split("<form").skip(1) {
            let head = form.split('>').next().unwrap_or_default();
            let Some(action) = head
                .split("action=\"")
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .filter(|action| action.starts_with("/settings/"))
            else {
                continue;
            };
            let answer = post(&fake, action, SAME, "");
            match answer.code {
                303 => {
                    let location = answer.header("location").unwrap_or_default();
                    let own = format!("{path}?msg=");
                    let progress = location == "/settings/key/check"
                        || location == "/settings/outlet/test"
                        || location == "/settings/outlet/existing";
                    assert!(
                        location.starts_with(&own) || location == path || progress,
                        "{action} from {path} went to {location}"
                    );
                }
                400 => assert_eq!(
                    current(&answer.text()),
                    [section.key()],
                    "{action} from {path}: the refusal shows the section"
                ),
                other => panic!("{action} from {path}: {other}"),
            }
            posted += 1;
        }
    }
    assert!(posted >= 10, "{posted} forms posted");
}

#[test]
fn a_refused_form_shows_its_own_section_again() {
    let fake = FakeBackend::new(3);
    let wifi = post(&fake, "/settings/network", SAME, "ssid=&pass=");
    assert_eq!(wifi.code, 400);
    assert_eq!(current(&wifi.text()), ["wifi"]);
    let zone = post(&fake, "/settings/zone", SAME, "zone=Mars%2FOlympus");
    assert_eq!(zone.code, 400);
    assert_eq!(current(&zone.text()), ["wifi"]);
    let key = post(&fake, "/settings/key", SAME, "key=");
    assert_eq!(key.code, 400);
    assert_eq!(current(&key.text()), ["transcription"]);
}

#[test]
fn the_notice_of_a_post_is_shown_on_the_section_it_returns_to() {
    let fake = FakeBackend::new(3);
    let answer = post(&fake, "/settings/device", SAME, "volume=20");
    let location = answer.header("location").expect("location").to_string();
    assert_eq!(location, "/settings/device?msg=setting-saved");
    let page = get(&fake, &location).text();
    assert!(page.contains(strings::NOTICE_SETTING_SAVED));
    assert_eq!(current(&page), ["device"]);
}

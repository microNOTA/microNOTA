// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use std::net::Ipv4Addr;

use nota_core::battery::BatteryReading;
use nota_core::settings::{Invalid, NetworkInput, Networks, Secret, Ssid, ZoneName};
use nota_core::time::UnixSecs;
use nota_core::tzdb::ZONES;
use nota_core::web::{ApInfo, JoinError};

use crate::backend::{JoinProgress, NetworkMode, WebBackend};
use crate::fake::{FakeBackend, FAKE_PASS, FAKE_SSID, JOIN_POLLS};
use crate::html::Html;
use crate::pages::strings;
use crate::routes::test_http::{get, get_with, post, request, Answer};

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const AP_PASS: &str = "k7m2p9x4qa";
/// 2026-10-21 12:00 UTC in milliseconds.
const NOW_MS: &str = "1792584000000";

fn ssid(name: &str) -> Ssid {
    Ssid::parse(name).expect("ssid")
}

fn ap() -> ApInfo {
    ApInfo {
        ssid: "NOTA-3F2A".to_string(),
        pass: Secret::new(AP_PASS.to_string()),
        addr: Ipv4Addr::new(192, 168, 4, 1),
    }
}

/// A device in setup mode: its hotspot, no network saved.
fn setup() -> FakeBackend {
    let fake = FakeBackend::new(3);
    fake.set_networks(Networks::new());
    fake.set_hotspot(ap(), true);
    fake
}

/// `name=value&…` with every byte percent-encoded.
fn form(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(name, value)| {
            let value: String = value.bytes().map(|b| format!("%{b:02X}")).collect();
            format!("{name}={value}")
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn escaped(text: &str) -> String {
    Html::new().text(text).as_str().to_string()
}

fn assert_redirect(answer: &Answer, location: &str) {
    assert_eq!(answer.code, 303, "{}", answer.head);
    assert_eq!(answer.header("location"), Some(location));
}

#[test]
fn the_settings_page_shows_the_name_never_the_password() {
    let fake = FakeBackend::new(3);
    let answer = get(&fake, "/settings/wifi");
    assert_eq!(answer.code, 200);
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    let html = answer.text();
    assert!(
        html.contains(strings::NO_LOGIN),
        "the page says no password is set"
    );
    assert!(html.contains(&escaped(&strings::networks_saved(1))));
    assert!(html.contains("<li><strong>HomeNet</strong>"));
    assert!(html.contains(&escaped(&strings::stays_on(&ssid(FAKE_SSID)))));
    assert!(html.contains("name=\"ssid\""));
    assert!(
        html.contains("name=\"ssid\" maxlength=\"32\" required autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\" value=\"\""),
        "the form adds a network: the name is not pre-filled"
    );
    let pass_field = html
        .split("<input id=\"pass\"")
        .nth(1)
        .and_then(|rest| rest.split('>').next())
        .expect("password field");
    assert!(pass_field.contains("type=\"password\""));
    assert!(
        !pass_field.contains("value"),
        "never pre-filled: {pass_field}"
    );
    assert!(!html.contains(FAKE_PASS));
    assert!(html.contains("href=\"/settings/network/remove?ssid=HomeNet\""));

    fake.set_networks(Networks::new());
    let none = get(&fake, "/settings/wifi").text();
    assert!(none.contains(strings::NETWORK_NONE));
    assert!(!none.contains("/settings/network/remove"));
    assert!(none.contains("value=\"\""));
}

#[test]
fn the_zone_list_is_grouped_with_the_saved_zone_selected() {
    let fake = FakeBackend::new(1);
    let html = get(&fake, "/settings/wifi").text();
    assert_eq!(html.matches("<option ").count(), ZONES.len());
    assert_eq!(html.matches(" selected>").count(), 1);
    assert!(html.contains("<option value=\"Europe/Berlin\" selected>Berlin</option>"));
    assert!(html.contains("<optgroup label=\"Europe\">"));
    assert!(html.contains(
        "<option value=\"America/Argentina/Buenos_Aires\">Argentina/Buenos Aires</option>"
    ));
    assert_eq!(
        html.matches("<optgroup ").count(),
        html.matches("</optgroup>").count()
    );
    assert!(html.contains(&strings::zone_now(
        ZoneName::parse("Europe/Berlin").expect("zone")
    )));
    assert!(!html.contains("data-browser"));

    // UTC until a zone is saved; the script then selects the browser's zone.
    fake.set_zone(None);
    let none = get(&fake, "/settings/wifi").text();
    assert!(none.contains(strings::ZONE_NONE));
    assert!(none.contains("<option value=\"Etc/UTC\" selected>UTC</option>"));
    assert!(none.contains("data-browser"));
}

#[test]
fn the_network_note_follows_the_mode() {
    let home = FakeBackend::new(1);
    assert!(get(&home, "/settings/wifi")
        .text()
        .contains(&escaped(&strings::stays_on(&ssid(FAKE_SSID)))));
    assert!(get(&setup(), "/settings/wifi")
        .text()
        .contains(&escaped(strings::NOTE_SETUP)));
    let fallback = FakeBackend::new(1);
    fallback.set_hotspot(ap(), false);
    assert!(get(&fallback, "/settings/wifi")
        .text()
        .contains(&escaped(strings::NOTE_HOTSPOT)));
}

#[test]
fn every_invalid_input_is_refused_with_the_form_and_nothing_is_applied() {
    let long_name = "x".repeat(33);
    let long_pass = "y".repeat(64);
    let networks: [(&str, &str, Invalid); 6] = [
        ("", "12345678", Invalid::SsidEmpty),
        (&long_name, "12345678", Invalid::SsidTooLong { bytes: 33 }),
        ("Home\n", "12345678", Invalid::SsidControlCharacter),
        ("Home", "1234567", Invalid::PassLength { chars: 7 }),
        ("Home", &long_pass, Invalid::PassLength { chars: 64 }),
        ("Home", "pässwört", Invalid::PassCharacters),
    ];
    let fake = FakeBackend::new(3);
    let before = (fake.networks(), fake.settings());
    for (name, pass, reason) in networks {
        let answer = post(
            &fake,
            "/settings/network",
            SAME,
            &form(&[("ssid", name), ("pass", pass)]),
        );
        assert_eq!(answer.code, 400, "{name:?}");
        let html = answer.text();
        assert!(
            html.contains(&escaped(&strings::not_saved(&reason))),
            "{reason:?}"
        );
        assert!(html.contains("role=\"alert\""));
        assert!(html.contains(&format!("value=\"{}\"", escaped(name))));
        assert!(!html.contains(pass), "the typed password is not sent back");
        assert_eq!((fake.networks(), fake.settings()), before, "{name:?}");
    }
    let no_fields = post(&fake, "/settings/network", SAME, "");
    assert_eq!(no_fields.code, 400);
    assert!(no_fields
        .text()
        .contains(&escaped(&strings::not_saved(&Invalid::SsidEmpty))));

    for zone in ["Mars/Olympus", "", "europe/berlin", "Europe/Berlin/"] {
        let answer = post(&fake, "/settings/zone", SAME, &form(&[("zone", zone)]));
        assert_eq!(answer.code, 400, "{zone:?}");
        assert!(answer
            .text()
            .contains(&escaped(&strings::not_saved(&Invalid::UnknownZone))));
    }
    assert_eq!((fake.networks(), fake.settings()), before);
}

#[test]
fn valid_changes_are_saved_and_redirect_with_a_message() {
    let fake = FakeBackend::new(3);
    let saved = post(
        &fake,
        "/settings/network",
        SAME,
        &form(&[("ssid", "Cafe Wi-Fi"), ("pass", "new password")]),
    );
    assert_redirect(&saved, "/settings/wifi?msg=network-saved");
    let saved = fake.networks();
    let network = saved.get(&ssid("Cafe Wi-Fi")).expect("saved");
    assert_eq!(network.pass.expose(), "new password");
    assert_eq!(saved.len(), 2, "added to the one that was saved");
    assert!(get(&fake, "/settings/wifi?msg=network-saved")
        .text()
        .contains(strings::NOTICE_NETWORK_SAVED));

    // An empty password field for the same name keeps the stored password.
    let kept = post(
        &fake,
        "/settings/network",
        SAME,
        &form(&[("ssid", "Cafe Wi-Fi"), ("pass", "")]),
    );
    assert_redirect(&kept, "/settings/wifi?msg=network-saved");
    let after = fake.networks();
    let network = after.get(&ssid("Cafe Wi-Fi")).expect("saved");
    assert_eq!(network.pass.expose(), "new password");
    assert_eq!(after.len(), 2);

    // An alias is saved as its zone.
    let zone = post(
        &fake,
        "/settings/zone",
        SAME,
        &form(&[("zone", "Asia/Calcutta")]),
    );
    assert_redirect(&zone, "/settings/wifi?msg=zone-saved");
    assert_eq!(
        fake.settings().zone.map(ZoneName::as_str),
        Some("Asia/Kolkata")
    );
    assert!(get(&fake, "/settings/wifi")
        .text()
        .contains("<option value=\"Asia/Kolkata\" selected>"));

    fake.set_change_fails(true);
    let failed = post(&fake, "/settings/zone", SAME, &form(&[("zone", "UTC")]));
    assert_redirect(&failed, "/settings/wifi?msg=not-saved");
    assert_eq!(
        fake.settings().zone.map(ZoneName::as_str),
        Some("Asia/Kolkata")
    );
    let refused = get(&fake, "/settings/wifi?msg=not-saved").text();
    assert!(refused.contains(strings::NOTICE_NOT_SAVED));
    assert!(refused.contains("role=\"alert\""));
}

#[test]
fn the_network_is_removed_after_a_confirmation() {
    let fake = FakeBackend::new(3);
    let confirm = get(&fake, "/settings/network/remove?ssid=HomeNet");
    assert_eq!(confirm.code, 200);
    let html = confirm.text();
    assert!(html.contains(&escaped(&strings::remove_question(&ssid(FAKE_SSID)))));
    assert!(
        html.contains(&escaped(strings::REMOVE_EFFECT_LAST)),
        "the only one"
    );
    assert!(html.contains("<form method=\"post\" action=\"/settings/network/remove\">"));
    assert!(html.contains("<input type=\"hidden\" name=\"ssid\" value=\"HomeNet\">"));
    assert_eq!(fake.networks().len(), 1, "nothing removed by a GET");

    let removed = post(
        &fake,
        "/settings/network/remove",
        SAME,
        &form(&[("ssid", "HomeNet")]),
    );
    assert_redirect(&removed, "/settings/wifi?msg=network-removed-last");
    assert!(fake.networks().is_empty());
    assert!(get(&fake, "/settings/wifi?msg=network-removed-last")
        .text()
        .contains(&escaped(strings::NOTICE_NETWORK_REMOVED_LAST)));
    for target in [
        "/settings/network/remove",
        "/settings/network/remove?ssid=HomeNet",
        "/settings/network/remove?ssid=Nobody",
    ] {
        assert_redirect(&get(&fake, target), "/settings/wifi");
    }
}

fn several() -> FakeBackend {
    let fake = FakeBackend::new(3);
    let mut networks = fake.networks();
    for (name, pass) in [
        ("Work", "work password"),
        ("Phone", ""),
        ("Café ☕ & Co", ""),
    ] {
        networks
            .save(NetworkInput::parse(name, pass).expect("input"))
            .expect("room");
    }
    fake.set_networks(networks);
    fake
}

#[test]
fn several_networks_are_listed_each_with_its_own_remove_link() {
    let fake = several();
    let html = get(&fake, "/settings/wifi").text();
    assert!(html.contains(&escaped(&strings::networks_saved(4))));
    let rows = html.matches("<li><strong>").count();
    assert_eq!(rows, 4);
    let names: Vec<usize> = ["HomeNet", "Work", "Phone", "Caf"]
        .iter()
        .map(|n| html.find(&format!("<li><strong>{n}")).expect(n))
        .collect();
    assert!(names.windows(2).all(|w| w[0] < w[1]), "saved order");
    assert!(html.contains("href=\"/settings/network/remove?ssid=Work\""));
    assert!(
        html.contains("href=\"/settings/network/remove?ssid=Caf%C3%A9%20%E2%98%95%20%26%20Co\""),
        "a name with spaces, symbols and an ampersand is percent-encoded"
    );
    assert!(html.contains("data-confirm=\"Remove the saved network Work?\""));
    assert!(html.contains("aria-label=\"Remove Work\""));
    assert!(!html.contains(strings::LIST_FULL), "room for one more");
    assert!(!html.contains("work password"));
}

#[test]
fn removing_one_of_several_keeps_the_others_and_the_device_set_up() {
    let fake = several();
    let confirm = get(
        &fake,
        "/settings/network/remove?ssid=Caf%C3%A9%20%E2%98%95%20%26%20Co",
    )
    .text();
    assert!(confirm.contains("Remove the saved network Café ☕ &amp; Co?"));
    assert!(confirm.contains(&escaped(strings::REMOVE_EFFECT_OTHERS)));
    assert!(confirm.contains("name=\"ssid\" value=\"Café ☕ &amp; Co\""));
    let removed = post(
        &fake,
        "/settings/network/remove",
        SAME,
        &form(&[("ssid", "Work")]),
    );
    assert_redirect(&removed, "/settings/wifi?msg=network-removed");
    let names: Vec<String> = fake.networks().iter().map(|n| n.ssid.to_string()).collect();
    assert_eq!(names, ["HomeNet", "Phone", "Café ☕ & Co"]);
    // a name that is gone or was never saved changes nothing
    for name in ["Work", "Nobody", "", "homenet"] {
        let answer = post(
            &fake,
            "/settings/network/remove",
            SAME,
            &form(&[("ssid", name)]),
        );
        assert_redirect(&answer, "/settings/wifi");
    }
    assert_eq!(fake.networks().len(), 3);
}

#[test]
fn the_sixth_network_is_refused_with_a_reason_but_a_saved_name_still_updates() {
    let fake = several();
    let post_network = |name: &str, pass: &str| {
        post(
            &fake,
            "/settings/network",
            SAME,
            &form(&[("ssid", name), ("pass", pass)]),
        )
    };
    assert_redirect(
        &post_network("Parents", ""),
        "/settings/wifi?msg=network-saved",
    );
    assert_eq!(fake.networks().len(), 5);
    let full = get(&fake, "/settings/wifi").text();
    assert!(full.contains(strings::LIST_FULL));
    let before = (fake.networks(), fake.settings());
    let refused = post_network("Sixth", "12345678");
    assert_eq!(refused.code, 400);
    let html = refused.text();
    assert!(html.contains(&escaped(&strings::not_saved(&Invalid::NetworksFull))));
    assert!(html.contains("value=\"Sixth\""));
    assert!(!html.contains("12345678"));
    assert_eq!(
        (fake.networks(), fake.settings()),
        before,
        "nothing applied"
    );
    assert_redirect(
        &post_network("Work", ""),
        "/settings/wifi?msg=network-saved",
    );
    let after = fake.networks();
    assert_eq!(after.len(), 5);
    assert_eq!(
        after.get(&ssid("Work")).expect("kept").pass.expose(),
        "work password",
        "an empty field keeps the password of the updated name"
    );
}

fn setup_without_zone() -> FakeBackend {
    let fake = setup();
    fake.set_zone(None);
    fake
}

#[test]
fn setup_saves_the_zone_of_the_form_with_the_network() {
    let fake = setup_without_zone();
    let saved = post(
        &fake,
        "/settings/network",
        SAME,
        &form(&[
            ("ssid", FAKE_SSID),
            ("pass", FAKE_PASS),
            ("zone", "Europe/Berlin"),
        ]),
    );
    assert_redirect(&saved, "/setup/join");
    assert_eq!(fake.zone(), ZoneName::parse("Europe/Berlin").ok());
    assert_eq!(fake.networks().len(), 1);
}

#[test]
fn setup_refuses_a_network_without_a_zone_and_saves_nothing() {
    for (pairs, reason) in [
        (
            vec![("ssid", FAKE_SSID), ("pass", FAKE_PASS)],
            Invalid::ZoneMissing,
        ),
        (
            vec![("ssid", FAKE_SSID), ("pass", FAKE_PASS), ("zone", "")],
            Invalid::ZoneMissing,
        ),
        (
            vec![
                ("ssid", FAKE_SSID),
                ("pass", FAKE_PASS),
                ("zone", "Mars/Olympus"),
            ],
            Invalid::UnknownZone,
        ),
    ] {
        let fake = setup_without_zone();
        let answer = post(&fake, "/settings/network", SAME, &form(&pairs));
        assert_eq!(answer.code, 400, "{pairs:?}");
        assert!(answer
            .text()
            .contains(&escaped(&strings::not_saved(&reason))));
        assert_eq!(fake.networks().len(), 0, "{pairs:?}: no network");
        assert_eq!(fake.zone(), None, "{pairs:?}: no zone");
    }
    assert_eq!(
        strings::not_saved(&Invalid::ZoneMissing),
        "Choose a time zone to continue."
    );
}

#[test]
fn setup_with_a_zone_already_saved_needs_none_in_the_form() {
    let fake = setup();
    let berlin = ZoneName::parse("Europe/Berlin").ok();
    fake.set_zone(berlin);
    let saved = post(
        &fake,
        "/settings/network",
        SAME,
        &form(&[("ssid", FAKE_SSID), ("pass", FAKE_PASS)]),
    );
    assert_redirect(&saved, "/setup/join");
    assert_eq!(fake.zone(), berlin, "kept");
}

#[test]
fn only_setup_mode_has_the_zone_in_the_network_form_and_the_page_warns_without_one() {
    let setup_page = get(&setup_without_zone(), "/settings/wifi").text();
    assert!(
        setup_page.contains("<select id=\"setup-zone\" name=\"zone\" data-browser>"),
        "pre-selected from the browser by the script"
    );
    assert!(setup_page.contains("<label for=\"setup-zone\">"));
    assert!(
        setup_page.contains("<p class=\"error\" role=\"alert\">"),
        "the setup page warns that no zone is saved"
    );
    assert!(setup_page.contains(&escaped(strings::ZONE_NONE)));

    let fake = FakeBackend::new(3);
    fake.set_zone(None);
    let page = get(&fake, "/settings/wifi").text();
    assert!(
        !page.contains("setup-zone"),
        "outside setup the zone has its own card"
    );
    assert!(page.contains("<p class=\"error\" role=\"alert\">"));

    let saved = get(&FakeBackend::new(3), "/settings/wifi").text();
    assert!(
        !saved.contains(&escaped(strings::ZONE_NONE)),
        "no warning once saved"
    );
}

#[test]
fn a_network_saved_in_setup_mode_goes_on_to_the_join() {
    let fake = setup();
    let saved = post(
        &fake,
        "/settings/network",
        SAME,
        &form(&[("ssid", FAKE_SSID), ("pass", FAKE_PASS)]),
    );
    assert_redirect(&saved, "/setup/join");
    for _ in 0..JOIN_POLLS {
        let joining = get(&fake, "/setup/join").text();
        assert!(joining.contains(&escaped(&strings::joining(&ssid(FAKE_SSID)))));
        assert!(joining.contains("<meta http-equiv=\"refresh\" content=\"2\">"));
    }
    let joined = get(&fake, "/setup/join").text();
    assert!(joined.contains(&escaped(strings::JOINED)));
    assert!(joined.contains("<a href=\"http://nota.local/\">http://nota.local/</a>"));
    assert!(joined.contains("<a href=\"http://192.168.1.50/\">"));
    assert!(!joined.contains("http-equiv"), "no more reloads");

    let failing = setup();
    failing.set_join_outcome(JoinProgress::Failed {
        ssid: ssid("Cafe"),
        error: JoinError::WrongPassword,
    });
    post(
        &failing,
        "/settings/network",
        SAME,
        &form(&[("ssid", "Cafe"), ("pass", "12345678")]),
    );
    for _ in 0..JOIN_POLLS {
        get(&failing, "/setup/join");
    }
    let failed = get(&failing, "/setup/join").text();
    assert!(failed.contains(&escaped(&strings::join_failed(
        &ssid("Cafe"),
        JoinError::WrongPassword
    ))));
    assert!(failed.contains("href=\"/settings/wifi#network\""));
    assert!(!failed.contains("http-equiv"));

    let idle = get(&FakeBackend::new(1), "/setup/join").text();
    assert!(idle.contains(strings::JOIN_IDLE));
    assert!(!idle.contains("http-equiv"));
}

#[test]
fn the_status_page_shows_every_field() {
    let fake = FakeBackend::new(3);
    let answer = get(&fake, "/status");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    let status = fake.status();
    let card = status.card.expect("card");
    for fact in [
        strings::battery(70, 3_912),
        strings::card_space(card.free, card.total),
        "<dd>3</dd>".to_string(),
        // The fake's clock is 12:13 UTC: 14:13 in Berlin (the device form).
        strings::clock_set("Wed 21 Oct 14:13", "Europe/Berlin"),
        strings::home_network(&ssid(FAKE_SSID)),
        // The fake's last sync is the newest recording's time, 12:03 UTC.
        "<dt>Last sync</dt><dd>Wed 21 Oct 14:03</dd>".to_string(),
        "<a href=\"http://nota.local/\">http://nota.local/</a>".to_string(),
        "<a href=\"http://192.168.1.50/\">http://192.168.1.50/</a>".to_string(),
        status.firmware.clone(),
    ] {
        assert!(html.contains(&fact), "{fact}");
    }
    assert!(
        html.contains("70 % · 3.91 V"),
        "shown in steps of ten, the voltage exact"
    );
    assert!(html.contains("7.9 GB free of 8.0 GB"), "{html}");
    assert!(
        !html.contains("id=\"clock\""),
        "no offer while the clock is set"
    );

    fake.set_battery(BatteryReading::none());
    fake.set_card(false);
    fake.set_clock_state(None);
    fake.set_zone(None);
    fake.set_hotspot(ap(), false);
    fake.set_last_sync(None);
    let html = get(&fake, "/status").text();
    for fact in [
        strings::NO_READING,
        strings::NO_CARD_SHORT,
        "<dd>0</dd>",
        strings::CLOCK_NOT_SET,
        strings::NEVER_SYNCED,
        &strings::hotspot("NOTA-3F2A"),
        "<a href=\"http://192.168.4.1/\">",
    ] {
        assert!(html.contains(fact), "{fact}");
    }
    assert!(!html.contains(".local"), "no name on the hotspot");
    assert!(html.contains("<input type=\"hidden\" name=\"from\" value=\"status\">"));
}

/// the page's half: the device reads the time of the last clock sync
/// from the card, so on the hotspot after a reboot the status and the header show it, not `Never`
/// (`nota-sim`'s `app_stats` is the device half). The status lists all four times.
#[test]
fn the_hotspot_page_shows_the_stored_sync_time_and_the_status_lists_four_times() {
    use nota_core::stats::LastTimes;
    let fake = FakeBackend::new(3);
    fake.set_hotspot(ap(), false);
    fake.set_last_times(LastTimes {
        clock: Some(UnixSecs::new(1_792_584_000)),
        tx: Some(UnixSecs::new(1_792_584_060)),
        delivery: Some(UnixSecs::new(1_792_584_120)),
        pull: None,
    });
    let html = get(&fake, "/status").text();
    for fact in [
        "<dt>Last sync</dt><dd>Wed 21 Oct 14:00</dd>",
        "<dt>Last service contact</dt><dd>Wed 21 Oct 14:01</dd>",
        "<dt>Last delivery</dt><dd>Wed 21 Oct 14:02</dd>",
        "<dt>Last pull</dt><dd>Never</dd>",
        "LAST SYNC<b>21 Oct 14:00</b>",
    ] {
        assert!(html.contains(fact), "{fact}\n{html}");
    }
    assert!(!html.contains("<dt>Last sync</dt><dd>Never</dd>"));

    fake.set_last_times(LastTimes::default());
    let html = get(&fake, "/status").text();
    for term in ["sync", "service contact", "delivery", "pull"] {
        let fact = format!("<dt>Last {term}</dt><dd>Never</dd>");
        assert!(html.contains(&fact), "{fact}");
    }
}

#[test]
fn the_clock_is_taken_from_the_browser_only_while_not_set() {
    let fake = FakeBackend::new(3);
    fake.set_clock_state(None);
    let list = get(&fake, "/").text();
    assert!(list.contains("<form method=\"post\" action=\"/clock\" data-clock hidden>"));
    assert!(list.contains("value=\"memos\""));
    assert!(list.contains(&escaped(strings::CLOCK_NEEDS_SCRIPT)));

    for bad in [
        "",
        "abc",
        "-1",
        "1000",
        "12345678901234567",
        "1792584000000.5",
    ] {
        let answer = post(&fake, "/clock", SAME, &form(&[("utc", bad)]));
        assert_eq!(answer.code, 400, "{bad:?}");
        assert!(answer.text().contains(&escaped(strings::BAD_CLOCK)));
    }
    assert_eq!(fake.status().clock, None);

    let set = post(&fake, "/clock", SAME, &format!("utc={NOW_MS}&from=memos"));
    assert_redirect(&set, "/?msg=clock-set");
    assert_eq!(fake.status().clock, Some(UnixSecs::new(1_792_584_000)));
    let after = get(&fake, "/?msg=clock-set").text();
    assert!(after.contains(strings::NOTICE_CLOCK_SET));
    assert!(!after.contains("id=\"clock\""), "no offer once set");

    let again = post(&fake, "/clock", SAME, &format!("utc={NOW_MS}&from=status"));
    assert_redirect(&again, "/status?msg=clock-failed");
    assert!(get(&fake, "/status?msg=clock-failed")
        .text()
        .contains(strings::NOTICE_CLOCK_FAILED));
}

#[test]
fn changes_from_another_site_are_refused() {
    let fake = FakeBackend::new(3);
    fake.set_clock_state(None);
    let before = (fake.networks(), fake.settings());
    for headers in [
        "Sec-Fetch-Site: cross-site\r\n",
        "Sec-Fetch-Site: same-site\r\n",
        "Origin: http://evil.example\r\n",
        "Referer: http://evil.example/settings\r\n",
    ] {
        for (target, body) in [
            ("/settings/network", form(&[("ssid", "Evil"), ("pass", "")])),
            ("/settings/network/remove", form(&[("ssid", FAKE_SSID)])),
            ("/settings/zone", form(&[("zone", "UTC")])),
            ("/settings/device", form(&[("hold", "600")])),
            ("/clock", format!("utc={NOW_MS}")),
        ] {
            let answer = post(&fake, target, headers, &body);
            assert_eq!(answer.code, 403, "{target} {headers}");
            assert!(answer.text().contains(strings::FORBIDDEN));
        }
    }
    assert_eq!((fake.networks(), fake.settings()), before);
    assert_eq!(fake.status().clock, None);
}

/// The page shows `DRAW MODE` read-only (no form, no way to change it), with the
/// device's word and the note that it is set on the device and experimental.
#[test]
fn the_device_block_shows_the_draw_mode_without_a_form() {
    let fake = FakeBackend::new(3);
    let html = get(&fake, "/settings/advanced").text();
    assert!(html.contains(
        "<p><span class=\"lbl\">DRAW MODE</span> <strong>NORMAL</strong> <span class=\"hint\">"
    ));
    assert!(html.contains(strings::DRAW_MODE_NOTE));
    assert!(!html.contains("name=\"draw\""), "nothing posts it");
    fake.set_ui(
        nota_core::settings::UiSettings {
            draw: nota_core::settings::DrawMode::SuperFast,
            ..nota_core::settings::UiSettings::DEFAULT
        },
        nota_core::volume::VolumeLevel::new(4).expect("level"),
    );
    let html = get(&fake, "/settings/advanced").text();
    assert!(html.contains("<strong>SUPER FAST</strong>"));
}

/// The device block shows the current values with the device's drawings, each row
/// a form whose hidden field carries the next value of its list (wrapping).
#[test]
fn the_device_block_shows_the_values_and_steps_to_the_next() {
    let fake = FakeBackend::new(3);
    let html = get(&fake, "/settings/device").text();
    assert!(html.contains("<section class=\"card\" id=\"device\"><h2>Device</h2>"));
    assert!(html.contains("<form class=\"row srow\" method=\"post\" action=\"/settings/device\"><input type=\"hidden\" name=\"volume\" value=\"100\"><span class=\"k lbl\">VOLUME</span><button type=\"submit\" class=\"v lbl\" aria-label=\"Next value of VOLUME\"><span>80</span><span class=\"stepper\" aria-hidden=\"true\"><i class=\"on\"></i><i class=\"on\"></i><i class=\"on\"></i><i class=\"on\"></i><i></i></span></button></form>"), "{html}");
    assert!(html.contains("name=\"sleep\" value=\"30\"><span class=\"k lbl\">SLEEP</span><button type=\"submit\" class=\"v lbl\" aria-label=\"Next value of SLEEP\"><span>20 S</span><span class=\"stepper\" aria-hidden=\"true\"><i class=\"on\"></i><i class=\"on\"></i><i></i><i></i></span>"));
    assert!(html.contains("name=\"invert\" value=\"1\"><span class=\"k lbl\">INVERT</span><button type=\"submit\" class=\"v lbl\" aria-label=\"Next value of INVERT\"><span>OFF</span><span class=\"toggle\" aria-hidden=\"true\"></span>"));
    assert!(html.contains("name=\"hold\" value=\"600\"><span class=\"k lbl\">HOLD</span><button type=\"submit\" class=\"v lbl\" aria-label=\"Next value of HOLD\"><span>500 MS</span><span class=\"stepper\" aria-hidden=\"true\"><i class=\"on\"></i><i class=\"on\"></i><i></i><i></i></span>"));
    assert!(html.contains("name=\"refresh\" value=\"50\"><span class=\"k lbl\">REFRESH</span><button type=\"submit\" class=\"v lbl\" aria-label=\"Next value of REFRESH\"><span>80</span><span class=\"stepper\" aria-hidden=\"true\"><i class=\"on\"></i><i></i><i></i></span>"));
    assert!(html.contains("name=\"rail\" value=\"1\"><span class=\"k lbl\">RAIL</span><button type=\"submit\" class=\"v lbl\" aria-label=\"Next value of RAIL\"><span>AUTO</span></button>"), "{html}");
    // the shortcuts step as the device steps them; a target this build lacks shows as OFF
    let ui = nota_core::settings::UiSettings::DEFAULT;
    for (row, field, index, key) in [
        (
            nota_core::settings::UiRow::ShortcutA,
            "a_short",
            0,
            "A SHORT",
        ),
        (
            nota_core::settings::UiRow::ShortcutB,
            "b_short",
            1,
            "B SHORT",
        ),
    ] {
        let next = ui.with(&ui.step(row)).shortcuts[index];
        let word = strings::shortcut_word(ui.shortcuts[index]);
        let row_html = format!("name=\"{field}\" value=\"{}\"><span class=\"k lbl\">{key}</span><button type=\"submit\" class=\"v lbl\" aria-label=\"Next value of {key}\"><span>{word}</span></button>", next.code());
        assert!(html.contains(&row_html), "{row_html}");
    }
    assert!(!html.contains("DOUBLE"), "the retired draw mode is gone");
    assert!(html.contains(strings::DEVICE_NOTE));
    // The last value wraps to the first.
    fake.set_ui(
        nota_core::settings::UiSettings {
            hold: nota_core::time::Millis::new(800),
            sleep: nota_core::time::Millis::from_secs(60),
            invert: true,
            rail: nota_core::nav::RailMode::Slim,
            shortcuts: [nota_core::nav::Shortcut::Off, nota_core::nav::Shortcut::Web],
            tutorial_seen: true,
            refresh: 30,
            advanced: false,
            ..nota_core::settings::UiSettings::DEFAULT
        },
        nota_core::volume::VolumeLevel::new(4).expect("level"),
    );
    let wrapped = get(&fake, "/settings/device").text();
    for field in [
        "name=\"hold\" value=\"400\"",
        "name=\"rail\" value=\"0\"",
        "name=\"a_short\" value=\"0\"",
        "name=\"b_short\" value=\"7\"",
        "name=\"sleep\" value=\"10\"",
        "name=\"invert\" value=\"0\"",
        "name=\"volume\" value=\"20\"",
        "name=\"refresh\" value=\"80\"",
    ] {
        assert!(wrapped.contains(field), "{field}");
    }
    assert!(wrapped.contains("<span>ON</span><span class=\"toggle on\""));
    assert!(wrapped.contains("<span>800 MS</span>"));
    assert!(wrapped.contains("<span>60 S</span>"));
    assert!(wrapped.contains("<span>SLIM</span>"));
    assert!(wrapped.contains("<span>WEB</span>"));
    assert!(wrapped.contains("<span>30</span><span class=\"stepper\" aria-hidden=\"true\"><i class=\"on\"></i><i class=\"on\"></i><i class=\"on\"></i></span>"));
    // The placeholder rows are gone, their path with them.
    for row in ["LANG", "MIC GAIN"] {
        assert!(!html.contains(row), "{row}");
    }
    assert_eq!(
        post(&fake, "/settings/placeholder", SAME, "row=LANG").code,
        404
    );
}

/// Every field's valid values are saved and shown on the next page;
/// every invalid value, two fields or none is refused with `not-saved` and nothing is applied.
#[test]
fn device_settings_are_validated_against_their_step_lists() {
    use nota_core::time::Millis;
    type Holds = fn(&FakeBackend) -> bool;
    let fake = FakeBackend::new(3);
    use nota_core::nav::{RailMode, Shortcut};
    let valid: [(&str, &str, Holds); 16] = [
        ("hold", "400", |f| f.settings().ui.hold == Millis::new(400)),
        ("hold", "800", |f| f.settings().ui.hold == Millis::new(800)),
        ("rail", "1", |f| f.settings().ui.rail == RailMode::Slim),
        ("rail", "0", |f| f.settings().ui.rail == RailMode::Auto),
        ("a_short", "1", |f| {
            f.settings().ui.shortcuts[0] == Shortcut::Memos
        }),
        ("b_short", "7", |f| {
            f.settings().ui.shortcuts[1] == Shortcut::Off
        }),
        ("sleep", "10", |f| {
            f.settings().ui.sleep == Millis::from_secs(10)
        }),
        ("sleep", "60", |f| {
            f.settings().ui.sleep == Millis::from_secs(60)
        }),
        ("invert", "1", |f| f.settings().ui.invert),
        ("invert", "0", |f| !f.settings().ui.invert),
        ("volume", "20", |f| f.settings().volume.percent() == 20),
        ("volume", "100", |f| f.settings().volume.percent() == 100),
        ("volume", "80", |f| f.settings().volume.percent() == 80),
        ("refresh", "50", |f| f.settings().ui.refresh == 50),
        ("refresh", "30", |f| f.settings().ui.refresh == 30),
        ("refresh", "80", |f| f.settings().ui.refresh == 80),
    ];
    for (field, value, holds) in valid {
        let answer = post(&fake, "/settings/device", SAME, &form(&[(field, value)]));
        assert_redirect(&answer, "/settings/device?msg=setting-saved");
        assert!(holds(&fake), "{field}={value} not applied");
        let shown = get(&fake, "/settings/device?msg=setting-saved").text();
        assert!(shown.contains(strings::NOTICE_SETTING_SAVED));
        assert!(
            !shown.contains(&format!("name=\"{field}\" value=\"{value}\"")),
            "{field}: the saved value is current, the form steps on"
        );
    }
    let before = fake.settings();
    let invalid = [
        form(&[("hold", "450")]),
        form(&[("hold", "0500")]),
        form(&[("hold", "-500")]),
        form(&[("hold", "")]),
        form(&[("hold", "500.0")]),
        form(&[("double", "350")]),
        form(&[("rail", "2")]),
        form(&[("rail", "01")]),
        form(&[("a_short", "9")]),
        form(&[("b_short", "abc")]),
        form(&[("sleep", "15")]),
        form(&[("sleep", "20000")]),
        form(&[("volume", "55")]),
        form(&[("volume", "0")]),
        form(&[("invert", "2")]),
        form(&[("invert", "true")]),
        form(&[("hold", "600"), ("rail", "1")]),
        form(&[("refresh", "16")]),
        form(&[("refresh", "0")]),
        form(&[("refresh", "080")]),
        form(&[("refresh", "336")]),
        form(&[("refresh", "50"), ("hold", "600")]),
        form(&[("invert", "1"), ("volume", "20")]),
        form(&[("other", "1")]),
        String::new(),
    ];
    for body in invalid {
        let answer = post(&fake, "/settings/device", SAME, &body);
        assert_redirect(&answer, "/settings/device?msg=not-saved");
        assert_eq!(fake.settings(), before, "{body:?} applied something");
    }
    fake.set_change_fails(true);
    let failed = post(&fake, "/settings/device", SAME, &form(&[("hold", "600")]));
    assert_redirect(&failed, "/settings/device?msg=not-saved");
    assert_eq!(fake.settings(), before);
    // the same address is the Device section for a GET and every other method is refused
    let section = get(&fake, "/settings/device");
    assert_eq!(section.code, 200);
    assert_eq!(
        request(
            &fake,
            "PUT /settings/device HTTP/1.1\r\nHost: nota.local\r\n\r\n"
        )
        .code,
        405
    );
}

/// The header's readouts and the device block are the status page's values.
#[test]
fn the_page_shows_the_battery_in_steps_of_ten_and_the_voltage_exact() {
    for (exact, shown) in [(4, 0), (5, 10), (94, 90), (95, 100)] {
        let fake = FakeBackend::new(1);
        fake.set_battery(BatteryReading::new(3_912, exact).expect("reading"));
        let html = get(&fake, "/status").text();
        assert!(html.contains(&format!("{shown} % · 3.91 V")), "{exact}");
        assert!(html.contains(&format!("BAT {shown}</a>")), "{exact}");
    }
}

#[test]
fn the_readouts_match_the_status_values() {
    let fake = FakeBackend::new(7);
    let status = fake.status();
    let html = get(&fake, "/status").text();
    let readouts = crate::pages::Readouts::of(&status, &fake.settings().tz());
    assert_eq!(readouts.memos, Some(7));
    assert_eq!(readouts.battery, Some(70));
    assert_eq!(readouts.clock.as_deref(), Some("14:13"));
    assert_eq!(readouts.last_sync.as_deref(), Some("21 Oct 14:03"));
    assert_eq!(readouts.firmware, status.firmware);
    assert!(html.contains("<span class=\"c\">7</span>"));
    assert!(html.contains("BAT 70</a><time class=\"lbl\" title=\"Device clock\">14:13</time>"));
    assert!(html.contains("LAST SYNC<b>21 Oct 14:03</b>"));
    assert!(html.contains(&format!("FW {}", status.firmware)));
    assert!(html.contains("<dd>7</dd>"));
    assert!(html.contains("<dd>Set · Wed 21 Oct 14:13 · Europe/Berlin</dd>"));
}

#[test]
fn methods_of_the_settings_paths() {
    let fake = FakeBackend::new(1);
    let get_form = get(&fake, "/settings/network");
    assert_eq!(get_form.code, 405);
    assert_eq!(get_form.header("allow"), Some("POST"));
    assert_eq!(get(&fake, "/clock").header("allow"), Some("POST"));
    let post_status = post(&fake, "/status", "", "");
    assert_eq!(post_status.code, 405);
    assert_eq!(post_status.header("allow"), Some("GET, HEAD"));
    assert_eq!(post(&fake, "/setup/join", "", "").code, 405);
    let put = request(
        &fake,
        "PUT /settings/network/remove HTTP/1.1\r\nHost: nota.local\r\n\r\n",
    );
    assert_eq!(put.header("allow"), Some("GET, HEAD, POST"));
    assert_eq!(get(&fake, "/settings/").code, 404);
}

#[test]
fn hostile_network_names_render_inert() {
    let hostile = "<script>alert(1)</script>\"'&";
    let fake = FakeBackend::new(1);
    let mut networks = Networks::new();
    networks
        .save(NetworkInput::parse(hostile, "").expect("input"))
        .expect("room");
    fake.set_networks(networks);
    fake.set_mode(
        NetworkMode::Home {
            ssid: ssid(hostile),
        },
        Ipv4Addr::new(10, 0, 0, 2),
        Some("nota"),
    );
    let remove = format!(
        "/settings/network/remove?ssid={}",
        crate::http::percent_encode(hostile)
    );
    for target in ["/settings/wifi", remove.as_str(), "/status"] {
        let html = get(&fake, target).text();
        assert!(!html.contains("<script>"), "{target}");
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;&quot;&#39;&amp;"));
    }
    let refused = post(
        &fake,
        "/settings/network",
        "",
        &form(&[("ssid", hostile), ("pass", "short")]),
    );
    assert_eq!(refused.code, 400);
    assert!(!refused.text().contains("<script>"));
}

/// Every route, every outcome, in each mode: neither the saved password, nor the
/// hotspot password, nor a password typed into the form is in any byte of any answer.
#[test]
fn no_password_in_any_response() {
    const TYPED: &str = "typed-secret-9";
    let gets = vec![
        "/",
        "/?page=2",
        "/?msg=deleted",
        "/r/3",
        "/r/3/delete?page=1",
        "/r/99/delete",
        "/settings",
        "/settings/device",
        "/settings/wifi",
        "/settings/transcription",
        "/settings/connections",
        "/settings/access",
        "/settings/data",
        "/settings/advanced",
        "/settings/wifi?msg=network-saved",
        "/settings/device?msg=setting-saved",
        "/settings/network/remove",
        "/settings/network/remove?ssid=HomeNet",
        "/status",
        "/setup/join",
        "/nothing",
        "/notes",
        "/projects?show=1",
        "/tasks",
        "/calendar",
        "/tags",
    ];
    let posts: Vec<(&str, String)> = vec![
        (
            "/settings/network",
            form(&[("ssid", "Cafe"), ("pass", TYPED)]),
        ),
        ("/settings/network", form(&[("ssid", ""), ("pass", TYPED)])),
        (
            "/settings/network",
            form(&[("ssid", &"x".repeat(40)), ("pass", TYPED)]),
        ),
        ("/settings/network", form(&[("ssid", "Cafe"), ("pass", "")])),
        ("/settings/zone", form(&[("zone", "Mars/Olympus")])),
        ("/settings/zone", form(&[("zone", "Europe/Paris")])),
        ("/clock", format!("utc={NOW_MS}")),
        ("/r/2/delete", "page=1".to_string()),
        ("/settings/network/remove", form(&[("ssid", FAKE_SSID)])),
        ("/settings/device", form(&[("hold", "600")])),
        ("/settings/device", form(&[("volume", TYPED)])),
        ("/tags/filter", form(&[("tag", TYPED)])),
    ];
    let progress = [
        JoinProgress::Idle,
        JoinProgress::Joining { ssid: ssid("Cafe") },
        JoinProgress::Joined {
            addr: Ipv4Addr::new(192, 168, 1, 50),
            host: "nota".to_string(),
        },
        JoinProgress::Failed {
            ssid: ssid("Cafe"),
            error: JoinError::Timeout,
        },
    ];
    let modes: [fn() -> FakeBackend; 3] = [
        || FakeBackend::new(60),
        || {
            let fake = FakeBackend::new(60);
            fake.set_hotspot(ap(), false);
            fake
        },
        || {
            let fake = FakeBackend::new(60);
            fake.set_hotspot(ap(), true);
            fake.set_clock_state(None);
            fake
        },
    ];
    let mut answers = 0;
    let mut check = |answer: Answer| {
        let mut bytes = answer.head.into_bytes();
        bytes.extend(answer.body);
        for secret in [FAKE_PASS, AP_PASS, TYPED] {
            assert!(
                !bytes.windows(secret.len()).any(|w| w == secret.as_bytes()),
                "{secret} in an answer"
            );
        }
        answers += 1;
    };
    for mode in modes {
        let fake = mode();
        assert!(fake.networks().iter().any(|n| n.pass.expose() == FAKE_PASS));
        check(get_with(&fake, "/r/3.wav?dl=1", "Range: bytes=0-99"));
        for stage in &progress {
            fake.set_join_progress(stage.clone());
            for target in &gets {
                check(get(&fake, target));
            }
        }
        for (target, body) in &posts {
            check(post(&fake, target, SAME, body));
            for target in &gets {
                check(get(&fake, target));
            }
        }
    }
    assert!(answers > 400, "{answers}");
}

// --- the reset ---------------------------------------------------

#[test]
fn the_settings_page_ends_with_a_reset_block_that_leads_to_the_first_question() {
    let fake = FakeBackend::new(3);
    let html = get(&fake, "/settings/advanced").text();
    assert!(html.contains("id=\"reset\""));
    assert!(html.contains("href=\"/settings/reset\""));
    assert!(html.find("id=\"reset\"") > html.find("id=\"draw\""));
    let first = get(&fake, "/settings/reset");
    assert_eq!(first.code, 200);
    let text = first.text();
    assert!(text.contains(&escaped(strings::RESET_QUESTION)));
    assert!(text.contains("name=\"step\" value=\"1\""));
    assert!(
        !text.contains("name=\"scope\""),
        "the scope is the second question's"
    );
    assert_eq!(fake.reset_requested(), None, "a GET resets nothing");
}

#[test]
fn the_first_answer_leads_to_the_second_question_and_resets_nothing() {
    let fake = FakeBackend::new(3);
    let second = post(&fake, "/settings/reset", SAME, &form(&[("step", "1")]));
    assert_eq!(second.code, 200);
    let text = second.text();
    assert!(text.contains(&escaped(strings::RESET_CARD_QUESTION)));
    assert!(text.contains("name=\"scope\" value=\"card\""));
    assert!(text.contains("name=\"scope\" value=\"device\""));
    assert!(
        text.contains("href=\"/settings/advanced#reset\""),
        "a way to cancel"
    );
    assert_eq!(fake.reset_requested(), None);
}

#[test]
fn both_answers_make_the_request_with_the_chosen_scope() {
    use nota_core::boot::ResetScope::{Device, DeviceAndCard};
    for (scope, expected) in [("card", DeviceAndCard), ("device", Device)] {
        let fake = FakeBackend::new(3);
        let done = post(
            &fake,
            "/settings/reset",
            SAME,
            &form(&[("reset", "1"), ("scope", scope)]),
        );
        assert_eq!(done.code, 200);
        assert!(done.text().contains(&escaped(strings::RESETTING_TITLE)));
        assert_eq!(fake.reset_requested(), Some(expected));
    }
}

#[test]
fn a_request_without_both_answers_or_from_another_site_does_nothing() {
    let fake = FakeBackend::new(3);
    for body in [
        form(&[("scope", "card")]),
        form(&[("reset", "1")]),
        form(&[("reset", "1"), ("scope", "everything")]),
        form(&[("reset", "0"), ("scope", "device")]),
        String::new(),
    ] {
        let answer = post(&fake, "/settings/reset", SAME, &body);
        assert_eq!(answer.code, 200, "{body}");
        assert!(answer.text().contains(&escaped(strings::RESET_QUESTION)));
    }
    let foreign = post(
        &fake,
        "/settings/reset",
        "Sec-Fetch-Site: cross-site\r\n",
        &form(&[("reset", "1"), ("scope", "card")]),
    );
    assert_eq!(foreign.code, 403);
    assert_eq!(fake.reset_requested(), None);
}

#[test]
fn the_reset_route_takes_only_get_and_post() {
    let fake = FakeBackend::new(3);
    let put = request(
        &fake,
        "PUT /settings/reset HTTP/1.1\r\nHost: nota.local\r\nContent-Length: 0\r\n\r\n",
    );
    assert_eq!(put.code, 405);
    assert_eq!(put.header("allow"), Some("GET, HEAD, POST"));
}

/// The zone card names what the first save moved and offers the undo until the
/// next zone change; the undo is a POST like every change.
#[test]
fn the_zone_card_offers_the_undo_of_the_re_read() {
    let fake = FakeBackend::new(3);
    let none = get(&fake, "/settings/wifi").text();
    assert!(!none.contains("/settings/zone/undo"), "nothing was moved");

    fake.set_zone_moved(3);
    let html = get(&fake, "/settings/wifi").text();
    let berlin = ZoneName::parse("Europe/Berlin").expect("zone");
    assert!(html.contains(&escaped(&strings::zone_moved(3, berlin))));
    assert!(html.contains("method=\"post\" action=\"/settings/zone/undo\""));
    fake.set_zone_moved(1);
    assert!(get(&fake, "/settings/wifi")
        .text()
        .contains("1 item moved to Europe/Berlin."));

    // without a saved zone there is nothing to name
    fake.set_zone(None);
    assert!(!get(&fake, "/settings/wifi")
        .text()
        .contains("/settings/zone/undo"));
}

#[test]
fn the_undo_puts_back_once_and_says_when_nothing_is_left() {
    let fake = FakeBackend::new(3);
    fake.set_zone_moved(2);
    let undone = post(&fake, "/settings/zone/undo", SAME, "");
    assert_redirect(&undone, "/settings/wifi?msg=zone-undone");
    assert_eq!(fake.zone_undos(), 1);
    let page = get(&fake, "/settings/wifi?msg=zone-undone").text();
    assert!(page.contains(strings::NOTICE_ZONE_UNDONE));
    assert!(
        !page.contains("action=\"/settings/zone/undo\""),
        "offered once"
    );

    let gone = post(&fake, "/settings/zone/undo", SAME, "");
    assert_redirect(&gone, "/settings/wifi?msg=zone-undo-gone");
    assert!(get(&fake, "/settings/wifi?msg=zone-undo-gone")
        .text()
        .contains(strings::NOTICE_ZONE_UNDO_GONE));
    assert_eq!(fake.zone_undos(), 1);

    fake.set_zone_moved(2);
    fake.set_change_fails(true);
    assert_redirect(
        &post(&fake, "/settings/zone/undo", SAME, ""),
        "/settings/wifi?msg=not-saved",
    );
    assert_eq!(fake.zone_undos(), 1);
}

#[test]
fn the_undo_takes_a_post_from_this_site_only() {
    let fake = FakeBackend::new(3);
    fake.set_zone_moved(2);
    for headers in [
        "Sec-Fetch-Site: cross-site\r\n",
        "Sec-Fetch-Site: same-site\r\n",
        "Origin: http://evil.example\r\n",
        "Referer: http://evil.example/settings\r\n",
    ] {
        let answer = post(&fake, "/settings/zone/undo", headers, "");
        assert_eq!(answer.code, 403, "{headers}");
        assert!(answer.text().contains(strings::FORBIDDEN));
    }
    assert_eq!(fake.zone_undos(), 0);
    let get = get(&fake, "/settings/zone/undo");
    assert_eq!(get.code, 405);
    assert_eq!(get.header("allow"), Some("POST"));
    assert_eq!(fake.zone_undos(), 0);
}

/// The status page's device block says whether the lock is on or off, once the device tells it, and
/// nothing more.
#[test]
fn the_status_page_says_the_device_lock_is_on_or_off_and_nothing_else() {
    let fake = FakeBackend::new(3);
    let none = get(&fake, "/status").text();
    assert!(
        !none.contains(strings::LOCK_TERM),
        "no row before the device tells"
    );
    for (lock, word) in [(true, strings::VALUE_ON), (false, strings::VALUE_OFF)] {
        fake.set_lock(Some(lock));
        let html = get(&fake, "/status").text();
        let at = html.find(strings::LOCK_TERM).expect("the row");
        assert!(html[at..].contains(&format!("<dd>{word}</dd>")), "{word}");
    }
    fake.set_lock(Some(true));
    for path in [
        "/settings/lock",
        "/lock",
        "/api/lock",
        "/settings/pattern",
        "/settings/pin",
    ] {
        let answer = post(&fake, path, SAME, "");
        assert_eq!(
            answer.code, 404,
            "{path}: the page cannot set, show or clear the lock"
        );
        assert_eq!(get(&fake, path).code, 404, "{path}");
    }
}

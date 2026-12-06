// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The side menu and the first view (the host half): a status line per section from one
//! `settings_summary()` call, the Device section as the first view with no secret and no form of
//! one, and every secret group below its section's everyday rows.

use nota_core::auth::{make_token, token_hash, PasswordHash, Tokens};
use nota_core::outlet::settings::{OutletForm, OutletUrl};
use nota_core::settings::{Networks, SettingsChange, ZoneName};
use nota_core::time::Millis;
use nota_core::volume::VolumeLevel;
use nota_core::web::WebReply;

use crate::backend::{SettingsSummary, WebBackend};
use crate::fake::FakeBackend;
use crate::pages::settings::SettingsSection;
use crate::routes::test_http::{get, post};

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const KEY: &str = "sk-MARKKEY-0001";
const PASSWORD: &str = "MARKPW-3b9e correct horse";

fn token() -> String {
    make_token([7; 20])
}

/// A device with a key, a page password, one token, an outlet that is on, and two networks.
fn full() -> FakeBackend {
    let fake = FakeBackend::new(3);
    fake.set_key(Some(KEY));
    fake.set_transcribe_on(true);
    let mut tokens = Tokens::new();
    tokens
        .add("laptop", token_hash(&token()), 1_000)
        .expect("a token");
    fake.load_auth(
        Some(PasswordHash::new(PASSWORD, [5; 16], 3).expect("a password")),
        tokens,
    );
    let mut networks = Networks::new();
    for name in ["Home", "Office"] {
        networks
            .save(nota_core::settings::NetworkInput::parse(name, "longenough1").expect("network"))
            .expect("room");
    }
    fake.set_networks(networks);
    fake.set_zone(Some(ZoneName::parse("Europe/Berlin").expect("a zone")));
    let mut ui = fake.settings().ui;
    ui.sleep = Millis::new(20_000);
    fake.set_ui(ui, VolumeLevel::new(2).expect("a level"));
    let form = OutletForm {
        on: true,
        url: Some(OutletUrl::parse("https://n8n.example/hook").expect("a URL")),
        ..OutletForm::DEFAULT
    };
    assert_eq!(fake.change(SettingsChange::Outlet(form)), WebReply::Saved);
    fake
}

/// The menu of a page: the text of each entry's name and status line.
fn entries(html: &str) -> Vec<(String, Option<String>)> {
    let nav = html
        .split("<nav class=\"smenu\"")
        .nth(1)
        .and_then(|rest| rest.split("</nav>").next())
        .expect("the menu");
    nav.split("<li>")
        .skip(1)
        .map(|item| {
            let name = item
                .split("<span class=\"sn\">")
                .nth(1)
                .and_then(|rest| rest.split("</span>").next())
                .expect("a name");
            let status = item
                .split("<span class=\"ss\">")
                .nth(1)
                .and_then(|rest| rest.split("</span>").next());
            (name.to_owned(), status.map(str::to_owned))
        })
        .collect()
}

/// The section's own part of a page: after the menu, before the page's end.
fn body_of(html: &str) -> &str {
    let body = html
        .split("<div class=\"sbody\">")
        .nth(1)
        .expect("the section's box");
    body.split("</main>").next().unwrap_or(body)
}

#[test]
fn each_entry_has_its_status_line_and_advanced_has_none() {
    let fake = full();
    let expected: [(&str, Option<&str>); 9] = [
        ("Device", Some("Volume 60 · Sleep 20 s")),
        ("Wi-Fi and time", Some("2 networks · Europe/Berlin")),
        (
            "Transcription and organising",
            Some("Key set · Transcribe on · Organise on"),
        ),
        ("Connections", Some("Outlet on")),
        ("Access", Some("Password set · 1 token")),
        ("Data and costs", Some("Export · import · prices")),
        ("Card encryption", None),
        ("Updates", None),
        ("Advanced", None),
    ];
    for section in SettingsSection::ALL {
        let html = get(&fake, &format!("/settings/{}", section.key())).text();
        let found = entries(&html);
        let found: Vec<(&str, Option<&str>)> = found
            .iter()
            .map(|(name, status)| (name.as_str(), status.as_deref()))
            .collect();
        assert_eq!(found, expected, "the menu on {}", section.key());
    }
}

#[test]
fn the_status_lines_follow_the_settings() {
    let fake = FakeBackend::new(3);
    let lines = |fake: &FakeBackend| {
        entries(&get(fake, "/settings").text())
            .into_iter()
            .map(|(_, status)| status.unwrap_or_default())
            .collect::<Vec<_>>()
    };
    let bare = lines(&fake);
    assert_eq!(bare[1], "1 network · Europe/Berlin");
    fake.set_networks(Networks::new());
    fake.set_zone(None);
    assert_eq!(lines(&fake)[1], "No network · No time zone");
    assert_eq!(bare[3], "Outlet off");
    assert_eq!(bare[4], "No password");
    assert!(
        bare[2].starts_with("No key · Transcribe off"),
        "{}",
        bare[2]
    );
    fake.set_key(Some(KEY));
    assert!(lines(&fake)[2].starts_with("Key set"));
    fake.set_tx_problem(Some(nota_core::transcribe::answer::Problem::NoCredit));
    assert!(lines(&fake)[2].starts_with("No credit"));
    fake.set_tx_problem(Some(nota_core::transcribe::answer::Problem::KeyRejected));
    assert!(lines(&fake)[2].starts_with("Key rejected"));
}

#[test]
fn the_tokens_are_counted_only_with_a_password() {
    let fake = full();
    let summary = fake.settings_summary();
    assert!(summary.password);
    assert_eq!(summary.tokens, 1);
    let line = |fake: &FakeBackend| entries(&get(fake, "/settings").text())[4].1.clone();
    assert_eq!(line(&fake).as_deref(), Some("Password set · 1 token"));
    let none = FakeBackend::new(3);
    none.load_auth(
        Some(PasswordHash::new(PASSWORD, [5; 16], 3).expect("a password")),
        Tokens::new(),
    );
    assert_eq!(line(&none).as_deref(), Some("Password set · No tokens"));
}

#[test]
fn a_page_asks_for_the_summary_once() {
    let fake = full();
    assert_eq!(fake.summary_reads(), 0);
    for (n, section) in SettingsSection::ALL.into_iter().enumerate() {
        get(&fake, &format!("/settings/{}", section.key()));
        assert_eq!(fake.summary_reads(), n + 1, "{}", section.key());
    }
    // A refused form shows its section and the menu with it, again one call.
    let before = fake.summary_reads();
    assert_eq!(post(&fake, "/settings/key", SAME, "key=").code, 400);
    assert_eq!(fake.summary_reads(), before + 1);
    // The questions around the settings are other pages with no menu.
    let before = fake.summary_reads();
    get(&fake, "/settings/reset");
    assert_eq!(fake.summary_reads(), before);
}

#[test]
fn the_summary_holds_no_secret() {
    let fake = full();
    let text = format!("{:?}", fake.settings_summary());
    for needle in [KEY, "MARKKEY", "MARKPW", &token(), "laptop"] {
        assert!(!text.contains(needle), "{needle} in {text}");
    }
    let alone = SettingsSummary::read(&FakeBackend::new(3));
    assert!(!alone.password && alone.tokens == 0 && !alone.outlet);
}

/// the host half: Settings opens on Device; no token, password or key is on screen (not their
/// values, not their forms, not their sections' groups); every section is reachable from the menu
/// without a script; `02 notes` is gone.
#[test]
fn the_first_view_is_the_device_section_with_no_secret() {
    let fake = full();
    let page = get(&fake, "/settings");
    assert_eq!(page.code, 200);
    let html = page.text();
    assert!(html.contains("id=\"device\""));
    assert!(html.contains("<a href=\"/settings/device\" aria-current=\"page\">"));
    for secret in [
        KEY,
        "MARKKEY",
        PASSWORD,
        "MARKPW",
        &token(),
        &token()["nota_".len()..],
    ] {
        assert!(!html.contains(secret), "{secret} on the first view");
    }
    let body = body_of(&html).to_lowercase();
    for needle in [
        "key",
        "password",
        "token",
        "import",
        "price",
        "reset",
        "<input type=\"password\"",
    ] {
        assert!(!body.contains(needle), "{needle} in the Device section");
    }
    for form in [
        "/settings/key",
        "/settings/password",
        "/settings/token",
        "/settings/network",
        "/settings/reset",
        "/settings/prices",
        "/settings/outlet",
        "/data/import",
    ] {
        assert!(!html.contains(&format!("action=\"{form}")), "{form}");
        assert!(!html.contains(&format!("href=\"{form}")), "{form}");
    }
    for section in SettingsSection::ALL {
        assert!(html.contains(&format!("<a href=\"/settings/{}\"", section.key())));
    }
    assert!(!html.contains("href=\"/notes\""));
    assert_eq!(get(&fake, "/notes").code, 404);
}

#[test]
fn the_menu_is_plain_links_that_need_no_script() {
    let html = get(&full(), "/settings/access").text();
    let nav = html
        .split("<nav class=\"smenu\"")
        .nth(1)
        .and_then(|rest| rest.split("</nav>").next())
        .expect("the menu");
    assert_eq!(nav.matches("<a href=\"/settings/").count(), 9);
    for script in ["<button", "onclick", "data-", "<form", "hidden", "<script"] {
        assert!(!nav.contains(script), "{script} in the menu");
    }
    assert!(nav.contains("aria-label=\"Settings sections\""));
}

fn at(html: &str, marker: &str) -> usize {
    html.find(marker)
        .unwrap_or_else(|| panic!("{marker} is not on the page"))
}

/// Keys, passwords, tokens, import, prices and the reset sit below their section's everyday rows.
#[test]
fn secrets_import_prices_and_reset_sit_below_the_everyday_rows() {
    let fake = full();
    let page = |key: &str| get(&fake, &format!("/settings/{key}")).text();

    let transcription = page("transcription");
    let key = at(&transcription, "name=\"key\"");
    for everyday in [
        "action=\"/settings/transcribe\"",
        "action=\"/settings/organise\"",
        "id=\"sending\"",
    ] {
        assert!(
            at(&transcription, everyday) < key,
            "{everyday} above the key"
        );
    }

    let wifi = page("wifi");
    assert!(at(&wifi, "class=\"networks\"") < at(&wifi, "name=\"pass\""));

    let access = page("access");
    assert!(at(&access, "id=\"password\"") < at(&access, "name=\"password\""));

    let data = page("data");
    let prices = at(&data, "id=\"prices\"");
    assert!(at(&data, "id=\"data\"") < prices);
    assert!(at(&data, "id=\"stats\"") < prices);

    let advanced = page("advanced");
    assert!(at(&advanced, "id=\"draw\"") < at(&advanced, "id=\"reset\""));
}

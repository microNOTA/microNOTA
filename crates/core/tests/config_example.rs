// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The committed example is valid, documents every key and configures nothing secret.

use std::fs;
use std::io;
use std::path::PathBuf;

use nota_core::config::BuildConfig;

fn example() -> io::Result<String> {
    fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../firmware/nota.example.toml"),
    )
}

#[test]
fn the_example_parses_to_the_defaults() -> io::Result<()> {
    let text = example()?;
    assert_eq!(BuildConfig::parse(&text), Ok(BuildConfig::default()));
    assert!(!BuildConfig::default().has_credentials());
    Ok(())
}

#[test]
fn the_example_mentions_every_key() -> io::Result<()> {
    let text = example()?;
    for key in [
        "wifi_ssid",
        "wifi_password",
        "tz",
        "ntp_servers",
        "log_level",
    ] {
        assert!(
            text.contains(&format!("{key} ")),
            "{key} missing from the example"
        );
    }
    Ok(())
}

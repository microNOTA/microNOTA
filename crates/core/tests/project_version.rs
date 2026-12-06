// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The version in `esp_app_desc_t` is `CONFIG_APP_PROJECT_VER` of `sdkconfig.defaults`, and it is
//! the firmware crate's version, which `update::image::read_version` parses and the release tag names.

use std::fs;
use std::io;
use std::path::PathBuf;

fn repo_file(name: &str) -> io::Result<String> {
    fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(name),
    )
}

fn crate_version() -> io::Result<String> {
    let manifest = repo_file("firmware/Cargo.toml")?;
    manifest
        .lines()
        .find_map(|l| l.strip_prefix("version = "))
        .map(|v| v.trim_matches('"').to_string())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no version line"))
}

#[test]
fn the_image_version_is_the_crates_version() -> io::Result<()> {
    let defaults = repo_file("sdkconfig.defaults")?;
    assert!(
        defaults
            .lines()
            .any(|l| l == "CONFIG_APP_PROJECT_VER_FROM_CONFIG=y"),
        "the version must come from the config, not from git describe"
    );
    let want = format!("CONFIG_APP_PROJECT_VER=\"{}\"", crate_version()?);
    assert!(
        defaults.lines().any(|l| l == want),
        "sdkconfig.defaults needs the line {want}"
    );
    Ok(())
}

#[test]
fn that_version_is_one_the_update_check_reads() -> io::Result<()> {
    let version = crate_version()?;
    assert!(nota_core::update::version::Version::parse(&version).is_ok());
    Ok(())
}

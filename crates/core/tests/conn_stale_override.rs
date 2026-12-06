// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! A shorter connector stale time exists only in a developer build: the firmware hands the build configuration's value to the
//! application in one place, under the `fake-service` feature, and the file is read only with `dev-prefill`.

use std::fs;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("a firmware directory") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Every line that reads the override from the build configuration or hands it to the application.
fn uses() -> Vec<(String, Vec<String>, usize)> {
    let mut files = Vec::new();
    sources(&repo().join("firmware/src"), &mut files);
    let mut found = Vec::new();
    for path in files {
        let text = fs::read_to_string(&path).expect("a source");
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        for (n, line) in lines.iter().enumerate() {
            if line.contains(".conn_stale()") || line.contains("set_conn_stale(") {
                found.push((path.display().to_string(), lines.clone(), n));
            }
        }
    }
    found
}

#[test]
fn the_override_is_read_from_the_configuration_only_in_a_fake_service_build() {
    let found: Vec<_> = uses()
        .into_iter()
        .filter(|(_, lines, n)| lines[*n].contains(".conn_stale()"))
        .collect();
    assert_eq!(found.len(), 1, "one place reads the configuration's value");
    let (file, lines, n) = &found[0];
    assert!(file.ends_with("firmware/src/main.rs"), "{file}");
    assert_eq!(
        lines[n - 1].trim(),
        r#"#[cfg(feature = "fake-service")]"#,
        "the read sits under the fake-service feature"
    );
    assert_eq!(
        lines[n + 1].trim(),
        r#"#[cfg(not(feature = "fake-service"))]"#
    );
    assert_eq!(lines[n + 2].trim(), "conn_stale: None,");
}

#[test]
fn only_the_executor_hands_the_value_to_the_application_and_only_what_it_was_given() {
    let found: Vec<_> = uses()
        .into_iter()
        .filter(|(_, lines, n)| lines[*n].contains("set_conn_stale("))
        .collect();
    assert_eq!(found.len(), 1);
    let (file, lines, n) = &found[0];
    assert!(file.ends_with("firmware/src/executor.rs"), "{file}");
    assert!(
        lines[n - 5..*n]
            .iter()
            .any(|l| l.contains("if let Some(stale) = self.parts.conn_stale")),
        "it passes on only what `Parts` was given"
    );
}

#[test]
fn the_build_script_reads_the_file_only_with_dev_prefill() {
    let build = fs::read_to_string(repo().join("firmware/build.rs")).expect("build.rs");
    let at = build
        .find("CARGO_FEATURE_DEV_PREFILL")
        .expect("the feature test");
    assert!(
        build[at..].contains("BuildConfig::default()"),
        "the product build holds the defaults"
    );
}

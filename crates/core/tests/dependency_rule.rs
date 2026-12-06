// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Dependencies point inward. `nota-core` has exactly the approved dependencies `serde` and
//! `serde_json`, the hashing crates `sha2`, `hmac` and `pbkdf2`, and the test-only `proptest` and
//! `aes` (card encryption's host tests); `nota-storage` and `nota-audio` depend only on
//! `nota-core`, `nota-ui` on `nota-core` and the approved `qrcodegen`; `nota-sim` only on the
//! portable crates; `nota-ui-snapshots` (host-only tests and the desktop runner) only on
//! `nota-core`, `nota-sim`, `nota-ui` and, for the device's page beside the panel, `nota-web` with
//! its `fake` feature; `nota-web` only on `nota-core` (and the test-only `proptest`).
//! Every host crate forbids `unsafe` code: since LVGL went only `nota-platform` may have it.

use std::fs;
use std::io;
use std::path::PathBuf;

const HOST_CRATES: [&str; 7] = [
    "core",
    "storage",
    "audio",
    "ui",
    "ui-snapshots",
    "sim",
    "web",
];

fn crate_dir(dir: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(dir)
}

/// Names listed in the sections whose header ends in `kind` (`dependencies`, `dev-dependencies`…).
fn dependency_names(dir: &str, kind: &str) -> io::Result<Vec<String>> {
    let manifest = fs::read_to_string(crate_dir(dir).join("Cargo.toml"))?;
    let mut in_deps = false;
    let mut names = Vec::new();
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            in_deps = line.trim_start_matches('[').trim_end_matches(']') == kind;
        } else if in_deps && !line.is_empty() && !line.starts_with('#') {
            let name = line.split(['=', ' ', '.']).next().unwrap_or_default();
            names.push(name.to_string());
        }
    }
    Ok(names)
}

#[test]
fn core_has_only_the_approved_dependencies() -> io::Result<()> {
    assert_eq!(
        dependency_names("core", "dependencies")?,
        ["serde", "serde_json", "sha2", "hmac", "pbkdf2"]
    );
    assert_eq!(
        dependency_names("core", "build-dependencies")?,
        Vec::<String>::new()
    );
    assert_eq!(
        dependency_names("core", "dev-dependencies")?,
        ["proptest", "aes"]
    );
    Ok(())
}

/// `nota_core::transcribe` is pure (queue, states, session machine, request
/// framing, answer parsing): no I/O, threads, sockets or other crates, and every file says what
/// it is in a `//!` line.
#[test]
fn transcribe_is_pure() -> io::Result<()> {
    const FORBIDDEN: [&str; 8] = [
        "std::fs",
        "std::io",
        "std::net",
        "std::thread",
        "std::process",
        "std::env",
        "esp_",
        "nota_",
    ];
    let mut dirs = vec![crate_dir("core").join("src/transcribe")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n != "fixtures") {
                    dirs.push(path);
                }
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let source = fs::read_to_string(&path)?;
            let first = source
                .lines()
                .find(|l| !l.starts_with("// SPDX-") && !l.is_empty())
                .unwrap_or_default();
            assert!(first.starts_with("//!"), "{}: no //! line", path.display());
            for word in FORBIDDEN {
                assert!(!source.contains(word), "{}: uses {word}", path.display());
            }
        }
    }
    Ok(())
}

#[test]
fn storage_audio_ui_depend_only_on_core() -> io::Result<()> {
    for (dir, allowed) in [
        ("storage", &["nota-core"][..]),
        ("audio", &["nota-core"]),
        ("ui", &["nota-core", "qrcodegen"]),
    ] {
        assert_eq!(
            dependency_names(dir, "dependencies")?,
            allowed,
            "crate {dir}"
        );
        assert!(
            dependency_names(dir, "build-dependencies")?.is_empty(),
            "crate {dir}"
        );
    }
    assert_eq!(dependency_names("ui", "dev-dependencies")?, ["proptest"]);
    Ok(())
}

#[test]
fn ui_snapshots_use_only_the_screen_stack_and_the_sim_and_forbid_unsafe() -> io::Result<()> {
    assert_eq!(
        dependency_names("ui-snapshots", "dependencies")?,
        ["nota-core", "nota-sim", "nota-ui", "nota-web"]
    );
    let lib = fs::read_to_string(crate_dir("ui-snapshots").join("src/lib.rs"))?;
    assert!(lib.contains("#![forbid(unsafe_code)]"));
    Ok(())
}

/// The desktop runner lives in `nota-ui-snapshots`; no other crate and no firmware
/// build reaches it (or, through it, the sim).
#[test]
fn no_crate_depends_on_the_snapshots() -> io::Result<()> {
    for dir in [
        "core",
        "storage",
        "audio",
        "ui",
        "sim",
        "web",
        "platform",
        "../firmware",
    ] {
        let manifest = fs::read_to_string(crate_dir(dir).join("Cargo.toml"))?;
        assert!(!manifest.contains("nota-ui-snapshots"), "{dir}");
    }
    Ok(())
}

#[test]
fn sim_uses_only_the_portable_crates() -> io::Result<()> {
    // serde_json: FakeOutlet decodes the bodies it records; the pin is nota-core's.
    const ALLOWED: [&str; 4] = ["nota-core", "nota-storage", "nota-audio", "serde_json"];
    for name in dependency_names("sim", "dependencies")? {
        assert!(ALLOWED.contains(&name.as_str()), "sim depends on {name}");
    }
    Ok(())
}

#[test]
fn web_depends_only_on_core() -> io::Result<()> {
    assert_eq!(dependency_names("web", "dependencies")?, ["nota-core"]);
    assert!(dependency_names("web", "build-dependencies")?.is_empty());
    assert_eq!(dependency_names("web", "dev-dependencies")?, ["proptest"]);
    Ok(())
}

/// The `default-members` of the workspace: the crates `cargo test` builds on the host.
fn host_crates() -> io::Result<Vec<String>> {
    let manifest = fs::read_to_string(crate_dir("..").join("Cargo.toml"))?;
    let line = manifest
        .lines()
        .find(|line| line.starts_with("default-members"))
        .unwrap_or_default();
    Ok(line
        .split('"')
        .filter_map(|part| part.strip_prefix("crates/"))
        .map(str::to_string)
        .collect())
}

#[test]
fn no_host_crate_allows_unsafe_code() -> io::Result<()> {
    let crates = host_crates()?;
    for dir in HOST_CRATES {
        assert!(crates.iter().any(|c| c == dir), "{dir} is not a host crate");
    }
    for dir in crates {
        let lib = fs::read_to_string(crate_dir(&dir).join("src/lib.rs"))?;
        assert!(
            lib.contains("#![forbid(unsafe_code)]"),
            "host crate {dir} must forbid unsafe code"
        );
    }
    Ok(())
}

/// A crate's `placeholders` feature reaches its dependencies only by forwarding;
/// a path dependency with default features would switch it on in every build (found when LVGL went).
#[test]
fn placeholders_are_only_forwarded() -> io::Result<()> {
    for dir in [
        "storage",
        "audio",
        "ui",
        "web",
        "sim",
        "platform",
        "../firmware",
    ] {
        let manifest = fs::read_to_string(crate_dir(dir).join("Cargo.toml"))?;
        for line in manifest.lines().filter(|line| {
            ["nota-core ", "nota-ui ", "nota-web "]
                .iter()
                .any(|name| line.starts_with(name))
        }) {
            assert!(line.contains("default-features = false"), "{dir}: {line}");
        }
    }
    Ok(())
}

#[test]
fn host_builds_never_need_the_esp_toolchain() -> io::Result<()> {
    let manifest = fs::read_to_string(crate_dir("..").join("Cargo.toml"))?;
    let default_members = manifest
        .lines()
        .find(|line| line.starts_with("default-members"))
        .unwrap_or_default();
    for esp_only in ["platform", "firmware"] {
        assert!(
            !default_members.contains(esp_only),
            "{esp_only} is a default member"
        );
    }
    Ok(())
}

#[test]
fn firmware_forbids_unsafe_code() -> io::Result<()> {
    let main = fs::read_to_string(crate_dir("..").join("firmware/src/main.rs"))?;
    assert!(main.contains("#![forbid(unsafe_code)]"));
    Ok(())
}

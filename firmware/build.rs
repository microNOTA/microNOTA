// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Build-time configuration: only with the feature `dev-prefill`
//! reads the git-ignored `nota.local.toml` (or the file named by `NOTA_CONFIG`),
//! validates it with the firmware's own parsers and generates `OUT_DIR/build_config.rs`; without
//! the feature the generated constants are the defaults. Values are never printed. It also turns the public keys of
//! `tools/release/keys/` into the key digests A trusts (`OUT_DIR/trusted_keys.rs`): project and backup
//! always, the development key only with the feature `dev-console`.
//! Build scripts run at build time, not on the device, so the panic lints do not apply here.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use nota_core::config::BuildConfig;
use nota_core::update::keys::key_digest;

const DEFAULT_PATH: &str = "nota.local.toml";

fn main() {
    embuild::espidf::sysenv::output();
    // The panic handler's wrap (crash records): A's binary only; B does not capture, and B leaves A's record alone.
    println!("cargo:rustc-link-arg-bin=firmware=-Wl,--wrap=esp_panic_handler");
    println!("cargo:rerun-if-env-changed=NOTA_CONFIG");
    emit_build_id();
    write_if_changed(
        &PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("trusted_keys.rs"),
        &trusted_keys_source(env::var_os("CARGO_FEATURE_DEV_CONSOLE").is_some()),
    );

    let config = if env::var_os("CARGO_FEATURE_DEV_PREFILL").is_some() {
        let explicit = env::var_os("NOTA_CONFIG").map(PathBuf::from);
        let path = explicit
            .clone()
            .unwrap_or_else(|| PathBuf::from(DEFAULT_PATH));
        println!("cargo:rerun-if-changed={}", path.display());
        load(&path, explicit.is_some())
    } else {
        BuildConfig::default()
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("build_config.rs");
    write_if_changed(&out, &config.to_rust_source());
}

/// `NOTA_BUILD` = short commit id, `+dirty` when the tree had changes when this script last ran
/// (it reruns on every commit and every staging, not on every edit). A device check puts it in the
/// header of its run log.
fn emit_build_id() {
    println!("cargo:rerun-if-changed=../.git/logs/HEAD");
    println!("cargo:rerun-if-changed=../.git/index");
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let id = git(&["rev-parse", "--short=10", "HEAD"]).unwrap_or_else(|| "unknown".to_string());
    let dirty =
        git(&["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty());
    println!(
        "cargo:rustc-env=NOTA_BUILD={id}{}",
        if dirty { "+dirty" } else { "" }
    );
}

/// The key digests as Rust source: `BUILT_IN`, project first. A build without `dev-console` names no development key at all.
fn trusted_keys_source(dev_console: bool) -> String {
    let mut names = vec![("project", "PROJECT"), ("backup", "BACKUP")];
    if dev_console {
        names.push(("dev", "DEV"));
    }
    let mut text = String::new();
    for (file, name) in &names {
        text += &format!("pub const {name}: [u8; 32] = {:?};\n", key_digest_of(file));
    }
    let list: Vec<&str> = names.iter().map(|(_, name)| *name).collect();
    text + &format!(
        "pub const BUILT_IN: [[u8; 32]; {}] = [{}];\n",
        list.len(),
        list.join(", ")
    )
}

fn key_digest_of(name: &str) -> [u8; 32] {
    let path = format!("../tools/release/keys/{name}.pub.pem");
    println!("cargo:rerun-if-changed={path}");
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {}", e.kind()));
    key_digest(&text).unwrap_or_else(|e| panic!("{path}: not an RSA-3072 public key ({e:?})"))
}

/// A missing default file means the defaults (nothing to pre-fill); a missing file that was asked for
/// by name is an error, so a typo never silently builds without credentials.
fn load(path: &Path, requested: bool) -> BuildConfig {
    match fs::read_to_string(path) {
        Ok(text) => BuildConfig::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !requested => BuildConfig::default(),
        Err(e) => panic!(
            "cannot read the build configuration {}: {}",
            path.display(),
            e.kind()
        ),
    }
}

/// Keeps the file untouched when nothing changed, so a build script that cargo reruns (the file
/// is missing) does not force the firmware to recompile.
fn write_if_changed(path: &Path, text: &str) {
    if fs::read_to_string(path).is_ok_and(|old| old == text) {
        return;
    }
    fs::write(path, text).unwrap();
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Build script of `nota-platform`: only with the feature
//! `fake-service` it generates `OUT_DIR/test_bundle.bin`, IDF's own certificate bundle
//! (`gen_crt_bundle.py` over `cacrt_all.pem`) plus the LAN fake's test CA, which
//! `https::Trust::BundlePlusTestCa` installs. The CA is `tools/fakeservice/ca.local.pem`
//! (git-ignored, written by `tools/fakeservice/make_ca.sh`) or the file named by
//! `NOTA_TEST_CA`. Without the feature nothing is generated, so a release image cannot
//! contain the test CA. Build scripts run at build time, not on the device, so the panic lints do
//! not apply here.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

const DEFAULT_CA: &str = "../../tools/fakeservice/ca.local.pem";
const MAX_CERTS: &str = "200";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=NOTA_TEST_CA");
    if env::var_os("CARGO_FEATURE_FAKE_SERVICE").is_none() {
        return;
    }
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let ca = env::var_os("NOTA_TEST_CA")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join(DEFAULT_CA));
    assert!(
        ca.is_file(),
        "the fake-service feature needs the test CA {}: run tools/fakeservice/make_ca.sh <LAN IP> \
         (or name another file in NOTA_TEST_CA)",
        ca.display()
    );
    println!("cargo:rerun-if-changed={}", ca.display());

    let idf = PathBuf::from(
        embuild::espidf::sysenv::idf_path().expect("the ESP-IDF path is not known to the build"),
    );
    let bundle_dir = idf.join("components/mbedtls/esp_crt_bundle");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let work = out.join("bundle");
    fs::create_dir_all(&work).unwrap();
    let status = Command::new(python(&idf))
        .arg(bundle_dir.join("gen_crt_bundle.py"))
        .arg("--input")
        .arg(bundle_dir.join("cacrt_all.pem"))
        .arg(&ca)
        .args(["--quiet", "--max-certs", MAX_CERTS])
        .current_dir(&work)
        .status()
        .expect("cannot run gen_crt_bundle.py");
    assert!(status.success(), "gen_crt_bundle.py failed");
    fs::copy(work.join("x509_crt_bundle"), out.join("test_bundle.bin")).unwrap();
}

/// IDF's own Python environment (it has `cryptography`), the one of the IDF's own `major.minor` (`idf6.0_py3.13_env`
/// for `v6.0.3`: embuild keeps one environment per IDF line side by side), else `python3`.
fn python(idf: &Path) -> PathBuf {
    let line = idf
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| {
            name.trim_start_matches('v')
                .split('.')
                .take(2)
                .collect::<Vec<_>>()
                .join(".")
        })
        .map(|line| format!("idf{line}_"));
    let envs = idf.ancestors().nth(2).map(|root| root.join("python_env"));
    envs.and_then(|dir| fs::read_dir(dir).ok())
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| match &line {
            Some(prefix) => entry
                .file_name()
                .to_string_lossy()
                .starts_with(prefix.as_str()),
            None => true,
        })
        .map(|entry| entry.path().join("bin/python"))
        .find(|python| python.is_file())
        .unwrap_or_else(|| PathBuf::from("python3"))
}

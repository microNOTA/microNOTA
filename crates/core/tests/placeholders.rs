// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sample data set exists only with the `placeholders` feature.
//! `cargo test -p nota-core --no-default-features` runs this file without the module.

use std::fs;
use std::io;
use std::path::Path;

fn src() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))
}

#[test]
fn the_sample_module_is_declared_behind_the_feature() -> io::Result<()> {
    let lib = fs::read_to_string(src().join("lib.rs"))?;
    let lines: Vec<&str> = lib.lines().map(str::trim).collect();
    let at = lines
        .iter()
        .position(|l| *l == "pub mod sample;")
        .unwrap_or_else(|| panic!("lib.rs declares the sample module"));
    assert_eq!(lines[at - 1], "#[cfg(feature = \"placeholders\")]");
    Ok(())
}

/// A file that reads the sample set imports it once, behind the feature, and refers to it only
/// through that import (the placeholder views); the build without the feature proves
/// every user of the import is gated too.
#[test]
fn nothing_else_in_core_refers_to_the_sample_set_outside_the_feature() -> io::Result<()> {
    const GATED_IMPORT: &str = "#[cfg(feature = \"placeholders\")]\nuse crate::sample::";
    for entry in fs::read_dir(src())? {
        let path = entry?.path();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name == "sample.rs" || name == "lib.rs" || !name.ends_with(".rs") {
            continue;
        }
        let source = fs::read_to_string(&path)?;
        if !source.contains("sample::") {
            continue;
        }
        assert_eq!(
            source.matches("use crate::sample::").count(),
            1,
            "{name} imports the sample set once"
        );
        assert!(
            source.contains(GATED_IMPORT),
            "{name} refers to the sample set; its import must be behind the feature"
        );
        assert_eq!(
            source.matches("crate::sample::").count(),
            1,
            "{name} refers to the sample set only through its gated import"
        );
    }
    Ok(())
}

#[cfg(feature = "placeholders")]
#[test]
fn with_the_feature_the_set_is_there() {
    assert_eq!(nota_core::sample::MEMOS.len(), 8);
    assert!(nota_core::sample::MEMOS
        .iter()
        .all(|m| m.number >= nota_core::sample::FIRST_NUMBER));
}

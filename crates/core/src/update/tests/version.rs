// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Semantic versions parse strictly and order as semver 2.0.0 §11 says.

use crate::update::version::{Version, VersionError};

fn v(text: &str) -> Version {
    Version::parse(text).unwrap_or_else(|e| panic!("{text}: {e:?}"))
}

#[test]
fn the_semver_spec_chain_is_ascending() {
    let chain = [
        "0.9.9",
        "1.0.0-alpha",
        "1.0.0-alpha.1",
        "1.0.0-alpha.beta",
        "1.0.0-beta",
        "1.0.0-beta.2",
        "1.0.0-beta.11",
        "1.0.0-rc.1",
        "1.0.0",
        "1.0.1",
        "1.1.0",
        "2.0.0",
        "10.0.0",
    ];
    for pair in chain.windows(2) {
        assert!(v(pair[0]) < v(pair[1]), "{} < {}", pair[0], pair[1]);
        assert!(v(pair[1]) > v(pair[0]), "{} > {}", pair[1], pair[0]);
    }
}

#[test]
fn a_pre_release_is_older_than_its_release() {
    assert!(v("0.1.0-test") < v("0.1.0") && v("0.1.0") > v("0.1.0-test"));
    assert!(v("0.1.0-0") < v("0.1.0") && v("0.1.0") > v("0.1.0-0"));
    assert!(v("0.1.0-test").is_prerelease() && !v("0.1.0").is_prerelease());
}

#[test]
fn numbers_compare_as_numbers_and_build_metadata_is_dropped() {
    assert!(v("1.2.10") > v("1.2.9"));
    assert_eq!(v("1.0.0+abc"), v("1.0.0+xyz"));
    assert_eq!(v("1.0.0+abc").to_string(), "1.0.0");
    assert_eq!(v("1.0.0-rc.1+b.2").to_string(), "1.0.0-rc.1");
}

#[test]
fn a_tag_may_carry_a_v() {
    assert_eq!(Version::parse_tag("v0.1.0"), Ok(Version::new(0, 1, 0)));
    assert_eq!(Version::parse_tag("0.1.0"), Ok(Version::new(0, 1, 0)));
    assert!(Version::parse_tag("vv0.1.0").is_err());
    assert!(Version::parse("v0.1.0").is_err());
}

#[test]
fn malformed_texts_are_refused_with_their_reason() {
    for (text, why) in [
        ("", VersionError::Length),
        ("1.0", VersionError::Core),
        ("1.0.0.0", VersionError::Core),
        ("01.0.0", VersionError::Core),
        ("1.0.-1", VersionError::Core),
        ("1.0.x", VersionError::Core),
        ("4294967296.0.0", VersionError::Core),
        ("1.0.0-", VersionError::PreRelease),
        ("1.0.0-a..b", VersionError::PreRelease),
        ("1.0.0-01", VersionError::PreRelease),
        ("1.0.0-a_b", VersionError::PreRelease),
        ("1.0.0-99999999999999999999", VersionError::PreRelease),
        ("1.0.0+", VersionError::Build),
        ("1.0.0+a..b", VersionError::Build),
        ("1.0.0+a b", VersionError::Build),
    ] {
        assert_eq!(Version::parse(text), Err(why), "{text:?}");
    }
    assert_eq!(
        Version::parse(&format!("1.0.0-{}", "a".repeat(80))),
        Err(VersionError::Length)
    );
}

#[test]
fn display_round_trips() {
    for text in ["0.1.0", "1.2.3-rc.1", "1.0.0-0.alpha-x.7"] {
        assert_eq!(v(text).to_string(), text);
        assert_eq!(text.parse::<Version>(), Ok(v(text)));
    }
}

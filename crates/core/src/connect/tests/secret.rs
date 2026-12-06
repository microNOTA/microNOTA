// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The secret type: bounds and content (the missing `Debug`, `Display` and `Serialize` are doc tests on the type).

use super::super::{Secret, SecretError};
use crate::params::K_CONN_SECRET_MAX;

#[test]
fn a_secret_is_one_to_the_limit_without_control_characters() {
    assert_eq!(Secret::from_text("").err(), Some(SecretError::Empty));
    assert_eq!(Secret::from_text("a\nb").err(), Some(SecretError::Control));
    assert_eq!(Secret::from_text("a\0b").err(), Some(SecretError::Control));
    assert_eq!(
        Secret::from_text("tab\there").err(),
        Some(SecretError::Control)
    );
    let longest = "x".repeat(K_CONN_SECRET_MAX);
    assert_eq!(
        Secret::from_text(&longest).unwrap().len(),
        K_CONN_SECRET_MAX
    );
    assert_eq!(
        Secret::from_text(&format!("{longest}x")).err(),
        Some(SecretError::TooLong)
    );
}

#[test]
fn spaces_and_non_ascii_are_part_of_a_password() {
    let secret = Secret::from_text("abcd efgh ïjkl").unwrap();
    assert_eq!(secret.expose(), "abcd efgh ïjkl");
    assert!(!secret.is_empty());
}

#[test]
fn stored_bytes_that_are_not_text_are_refused() {
    assert!(Secret::from_vec(b"token-1".to_vec()).is_ok());
    assert_eq!(
        Secret::from_vec(vec![0xff, 0xfe]).err(),
        Some(SecretError::Control)
    );
    assert_eq!(Secret::from_vec(Vec::new()).err(), Some(SecretError::Empty));
}

#[test]
fn a_clone_reads_the_same() {
    let secret = Secret::from_text("s3cret").unwrap();
    assert_eq!(secret.clone().expose(), secret.expose());
}

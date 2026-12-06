// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The ustar headers: every field read back from the bytes, the checksum worked out
//! again, the names and sizes a header refuses, and the archive's length.

use super::*;
use crate::card_path;

fn field(block: &[u8; BLOCK], from: usize, to: usize) -> &str {
    std::str::from_utf8(&block[from..to])
        .expect("ASCII")
        .trim_end_matches('\0')
}

fn octal_of(block: &[u8; BLOCK], from: usize, to: usize) -> u64 {
    u64::from_str_radix(field(block, from, to).trim(), 8).expect("octal")
}

#[test]
fn a_header_holds_the_fields_a_reader_checks() {
    let block = header(card_path!("R0000123.WAV"), 1_234_567, 1_793_541_731).unwrap();
    assert_eq!(field(&block, 0, 100), card_path!("R0000123.WAV"));
    assert_eq!(field(&block, 100, 108), "0000644");
    assert_eq!(octal_of(&block, 124, 136), 1_234_567);
    assert_eq!(octal_of(&block, 136, 148), 1_793_541_731);
    assert_eq!(block[156], b'0', "a regular file");
    assert_eq!(&block[257..263], b"ustar\0");
    assert_eq!(&block[263..265], b"00");
    assert_eq!(
        &block[148 + 6..148 + 8],
        b"\0 ",
        "NUL and a space close the sum"
    );
    assert!(
        block[345..].iter().all(|&b| b == 0),
        "no prefix, nothing after"
    );
}

#[test]
fn the_checksum_is_the_sum_of_the_header_with_the_field_as_spaces() {
    for (name, size, mtime) in [
        ("DATA.JSON", 0, 0),
        ("DATA.JSON", 1, 1),
        (card_path!("R0000001.WAV"), 44, 1_793_541_731),
        (card_path!("R9999999.WAV"), SIZE_MAX, SIZE_MAX),
    ] {
        let block = header(name, size, mtime).unwrap();
        let mut spaced = block;
        spaced[148..156].fill(b' ');
        let sum: u64 = spaced.iter().map(|&b| u64::from(b)).sum();
        assert_eq!(octal_of(&block, 148, 154), sum, "{name} {size}");
    }
}

#[test]
fn a_name_of_a_hundred_bytes_fits_and_one_more_is_refused() {
    let longest = "a".repeat(NAME_MAX);
    let block = header(&longest, 1, 0).unwrap();
    assert_eq!(field(&block, 0, 100), longest);
    assert_eq!(
        block[100..108],
        *b"0000644\0",
        "the name did not run into the mode"
    );
    assert_eq!(header(&"a".repeat(NAME_MAX + 1), 1, 0), Err(Refused::Name));
    assert_eq!(
        header(&format!(card_path!("{}"), "b".repeat(96)), 1, 0),
        Err(Refused::Name)
    );
}

#[test]
fn an_empty_name_or_one_with_a_control_or_non_ascii_byte_is_refused() {
    for name in ["", "a\nb", "a\0b", "é.WAV", "tab\there", "del\u{7f}"] {
        assert_eq!(header(name, 1, 0), Err(Refused::Name), "{name:?}");
    }
}

#[test]
fn a_size_over_eleven_octal_digits_is_refused() {
    assert!(header("A", SIZE_MAX, 0).is_ok());
    assert_eq!(header("A", SIZE_MAX + 1, 0), Err(Refused::Size));
    let block = header("A", SIZE_MAX, 0).unwrap();
    assert_eq!(octal_of(&block, 124, 136), SIZE_MAX);
}

#[test]
fn a_file_is_padded_to_the_next_block() {
    for (size, pad) in [(0, 0), (1, 511), (511, 1), (512, 0), (513, 511), (1024, 0)] {
        assert_eq!(padding(size), pad, "{size}");
        assert_eq!((size + pad as u64) % 512, 0);
        assert_eq!(entry_len(size), 512 + size + pad as u64);
    }
}

#[test]
fn the_archive_is_every_entry_and_two_empty_blocks() {
    assert_eq!(archive_len([]), 1024);
    assert_eq!(archive_len([0]), 512 + 1024);
    assert_eq!(archive_len([1, 512]), (512 + 512) + (512 + 512) + 1024);
    assert_eq!(
        archive_len([700, 44, 600]),
        (512 + 1024) + (512 + 512) + (512 + 1024) + 1024
    );
}

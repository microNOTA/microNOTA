// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `update::keys`: the digest of a `.pub.pem` is the one secure boot burns (espsecure's files and the blocks `update::image` reads),
//! for the committed project, backup and development keys too; damaged and foreign keys are refused.

use crate::update::image::inspect;
use crate::update::image::KEY_FIELDS_LEN;
use crate::update::keys::{key_digest, KeyError, OwnerKey};

const PROJECT: &str = include_str!("../../../../../tools/release/keys/project.pub.pem");
const BACKUP: &str = include_str!("../../../../../tools/release/keys/backup.pub.pem");
const DEV: &str = include_str!("../../../../../tools/release/keys/dev.pub.pem");

macro_rules! sig {
    ($name:literal) => {
        include_str!(concat!("../../../tests/fixtures/sig/", $name))
    };
}
macro_rules! sig_bytes {
    ($name:literal) => {
        include_bytes!(concat!("../../../tests/fixtures/sig/", $name))
    };
}

fn hex(bytes: [u8; 32]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn the_fixture_keys_have_espsecures_digests() {
    let cases: [(&str, &[u8; 32]); 4] = [
        (sig!("key1.pub.pem"), sig_bytes!("key1.digest")),
        (sig!("key2.pub.pem"), sig_bytes!("key2.digest")),
        (sig!("standin.pub.pem"), sig_bytes!("standin.digest")),
        (sig!("stranger.pub.pem"), sig_bytes!("stranger.digest")),
    ];
    for (pem, want) in cases {
        assert_eq!(key_digest(pem).expect("a key"), *want);
    }
}

#[test]
fn the_digest_equals_the_one_of_the_block_image_reads() {
    let blocks = inspect(sig_bytes!("app-0.1.0-two-keys.bin").as_slice())
        .expect("parses")
        .blocks;
    assert_eq!(key_digest(sig!("key1.pub.pem")), Ok(blocks[0].key_digest));
    assert_eq!(key_digest(sig!("key2.pub.pem")), Ok(blocks[1].key_digest));
    let dev = inspect(sig_bytes!("dev-key.bin").as_slice()).expect("parses");
    assert_eq!(key_digest(DEV), Ok(dev.blocks[0].key_digest));
    assert_eq!(&key_digest(DEV).expect("a key"), sig_bytes!("dev.digest"));
}

#[test]
fn the_committed_keys_have_the_digests_of_their_readme() {
    assert_eq!(
        hex(key_digest(PROJECT).expect("a key")),
        "b7eb82e46c3302202a64bfb267d40bd817e262e5f86c1cf0333632f7990f9cb3"
    );
    assert_eq!(
        hex(key_digest(BACKUP).expect("a key")),
        "c0fe3119c73168b84e1037f4ed23f80db9a03bae0c07ebebac52fa54858c0920"
    );
    assert_eq!(
        hex(key_digest(DEV).expect("a key")),
        "f22e7eb61761bf5141aa207b48a3d760bead3b4e2c85d8ae45027666e14af5b9"
    );
}

#[test]
fn the_three_committed_keys_differ() {
    let all = [PROJECT, BACKUP, DEV].map(|k| key_digest(k).expect("a key"));
    assert!(all[0] != all[1] && all[0] != all[2] && all[1] != all[2]);
}

#[test]
fn windows_line_ends_and_blank_lines_are_the_same_key() {
    let crlf = format!("\r\n{}\r\n\r\n", PROJECT.replace('\n', "\r\n"));
    assert_eq!(key_digest(&crlf), key_digest(PROJECT));
}

#[test]
fn not_a_public_key_pem_is_refused() {
    assert_eq!(key_digest(""), Err(KeyError::Pem));
    assert_eq!(key_digest("hello"), Err(KeyError::Pem));
    let open = PROJECT.replace("-----END PUBLIC KEY-----", "");
    assert_eq!(key_digest(&open), Err(KeyError::Pem));
    let trailing = format!("{PROJECT}AAAA\n");
    assert_eq!(key_digest(&trailing), Err(KeyError::Pem));
    let bad_char = PROJECT.replacen("MIIB", "MI!B", 1);
    assert_eq!(key_digest(&bad_char), Err(KeyError::Pem));
}

#[test]
fn another_key_shape_is_refused() {
    // Truncated: the DER is shorter than an RSA-3072 key's.
    let short: String =
        PROJECT.lines().take(6).collect::<Vec<_>>().join("\n") + "\n-----END PUBLIC KEY-----\n";
    assert_eq!(key_digest(&short), Err(KeyError::Der));
    // An exponent of 65538 (the last bytes of the DER).
    let exponent = PROJECT.replacen("29AgMBAAE=", "29AgMBAAI=", 1);
    assert_eq!(key_digest(&exponent), Err(KeyError::Der));
    // An RSA-2048 key (an ordinary public key) is no secure boot key.
    let rsa2048 = "-----BEGIN PUBLIC KEY-----\nMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAwg35RosXfV6Vtaz/e5ti\nPNBbg/oeK/3pwZmP4zsIGj00/k6yzLcnwVBWOxMRHL8LpN9hQPgSGsFsDCqL/UuO\nkuTGgoOdFGyViLBEad/Up4XUDo11xsUWjcewRGnGmy0IqjG2R1ya01IoGlF5SANf\nuPK1wtl9z51DV9bLlN+zpNdZkItw1ElBuqDcKovOqLOuMFjj1C3HEIIsSU6KMbel\nLgP5m0tYKQu6OZovplgwirerXgpGIaSqEMZw0uILrMRV76l+Rm2rJlynfaFvUI5u\nmT4HPRgKGSnZktLMKAcALoeK5/4gFdhzeRnq663+2riQTvt9GskJS5Qzn8/YRyov\n0QIDAQAB\n-----END PUBLIC KEY-----\n";
    assert_eq!(key_digest(rsa2048), Err(KeyError::Der));
}

#[test]
fn an_even_modulus_is_refused() {
    // The last byte of n is the 4th from the end of the DER: base64 characters are kept, the bytes changed by hand.
    let mut der = [0u8; 422];
    der[..33].copy_from_slice(&[
        0x30, 0x82, 0x01, 0xA2, 0x30, 0x0D, 0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01,
        0x01, 0x01, 0x05, 0x00, 0x03, 0x82, 0x01, 0x8F, 0x00, 0x30, 0x82, 0x01, 0x8A, 0x02, 0x82,
        0x01, 0x81, 0x00,
    ]);
    der[33..33 + 384].fill(0xFE);
    der[417..].copy_from_slice(&[0x02, 0x03, 0x01, 0x00, 0x01]);
    assert_eq!(key_digest(&pem(&der)), Err(KeyError::Modulus));
    der[33 + 383] = 0xFF;
    assert!(key_digest(&pem(&der)).is_ok(), "odd with the top bit set");
    der[33] = 0x7F;
    assert_eq!(key_digest(&pem(&der)), Err(KeyError::Modulus));
}

fn pem(der: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::from("-----BEGIN PUBLIC KEY-----\n");
    for chunk in der.chunks(3) {
        let mut group = [0u8; 3];
        group[..chunk.len()].copy_from_slice(chunk);
        let n = u32::from_be_bytes([0, group[0], group[1], group[2]]);
        for i in 0..=chunk.len() {
            text.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
        }
        text.push_str(&"=".repeat(3 - chunk.len()));
    }
    text.push_str("\n-----END PUBLIC KEY-----\n");
    text
}

const STANDIN_PEM: &str = sig!("standin.pub.pem");

#[test]
fn the_owners_fields_are_the_ones_a_signature_block_stores() {
    // The first block of the signature sector holds the key at byte 36: n, e, R² and m' as espsecure computed them.
    let image = sig_bytes!("good.bin");
    let sector = &image[image.len() - 4096..];
    let key = OwnerKey::parse(STANDIN_PEM).expect("a key");
    assert_eq!(&key.fields()[..], &sector[36..36 + KEY_FIELDS_LEN]);
    assert_eq!(&key.digest(), sig_bytes!("standin.digest"));
    assert_eq!(key.digest(), key_digest(STANDIN_PEM).expect("a key"));
}

#[test]
fn a_stored_key_reads_back_and_a_damaged_one_does_not() {
    let key = OwnerKey::parse(STANDIN_PEM).expect("a key");
    assert_eq!(OwnerKey::from_fields(key.fields()), Some(key.clone()));
    assert_eq!(OwnerKey::from_fields(&key.fields()[..775]), None);
    for at in [0, 383, 384, 387, 388, 600, 771, 772, 775] {
        let mut damaged = *key.fields();
        damaged[at] ^= 0x01;
        assert_eq!(OwnerKey::from_fields(&damaged), None, "byte {at}");
    }
}

#[test]
fn the_pem_of_a_key_is_the_key() {
    for text in [PROJECT, BACKUP, DEV, STANDIN_PEM, sig!("stranger.pub.pem")] {
        let key = OwnerKey::parse(text).expect("a key");
        assert_eq!(key.pem(), text.replace("\r\n", "\n"));
        assert_eq!(OwnerKey::parse(&key.pem()), Ok(key));
    }
}

#[test]
fn a_private_key_is_refused_by_name_wherever_it_stands() {
    let begin = "-----BEGIN ";
    let end = "-----END ";
    for kind in ["PRIVATE KEY", "RSA PRIVATE KEY", "ENCRYPTED PRIVATE KEY"] {
        let private = format!("{begin}{kind}-----\nAAAA\n{end}{kind}-----\n");
        assert_eq!(OwnerKey::parse(&private), Err(KeyError::Private), "{kind}");
        assert_eq!(
            OwnerKey::parse(&format!("{STANDIN_PEM}{private}")),
            Err(KeyError::Private),
            "a public key with a private one behind it"
        );
        assert_eq!(
            OwnerKey::parse(&format!("{private}{STANDIN_PEM}")),
            Err(KeyError::Private)
        );
    }
}

#[test]
fn a_key_of_another_kind_or_size_says_what_it_is() {
    assert_eq!(
        OwnerKey::parse(sig!("rsa4096.pub.pem")),
        Err(KeyError::Der),
        "RSA-4096"
    );
    assert_eq!(
        OwnerKey::parse(sig!("rsa3072-pkcs1.pub.pem")),
        Err(KeyError::Pem),
        "the PKCS#1 form is no `PUBLIC KEY` block"
    );
    assert_eq!(OwnerKey::parse(""), Err(KeyError::Pem));
    assert_eq!(OwnerKey::parse("   \n\n"), Err(KeyError::Pem));
}

#[test]
fn a_private_looking_debug_never_shows_the_key() {
    let key = OwnerKey::parse(STANDIN_PEM).expect("a key");
    let shown = format!("{key:?}");
    assert!(shown.len() < 24, "{shown}");
}

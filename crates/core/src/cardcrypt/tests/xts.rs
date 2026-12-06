// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! XTS against the standard's vectors (IEEE 1619-2007 Annex B vectors 1 to 3) and OpenSSL's output for a 512-byte sector
//! (vectors made with Python's `cryptography` on 2026-11-07, `Cipher(AES(k1 + k2), XTS(tweak))`).

use super::{hex, unhex, SoftAes};
use crate::auth::hash::sha256;
use crate::cardcrypt::{CardKeys, CardSecret, Xts, XtsError};

fn xts(key1: &str, key2: &str) -> Xts<SoftAes> {
    // The keys are set through a CardKeys built by hand: derivation is tested in `recovery`.
    let keys = CardKeys {
        data: unhex(key1).try_into().unwrap_or_default(),
        tweak: unhex(key2).try_into().unwrap_or_default(),
    };
    Xts::new(&keys)
}

#[test]
fn ieee_1619_vector_1_zero_keys() {
    let x = xts(&"00".repeat(16), &"00".repeat(16));
    let mut data = [0u8; 32];
    assert_eq!(x.encrypt_sector(0, &mut data), Ok(()));
    assert_eq!(
        hex(&data),
        "917cf69ebd68b2ec9b9fe9a3eadda692cd43d2f59598ed858c02c2652fbf922e"
    );
    assert_eq!(x.decrypt_sector(0, &mut data), Ok(()));
    assert_eq!(data, [0u8; 32]);
}

#[test]
fn ieee_1619_vectors_2_and_3_use_the_sector_number_as_a_little_endian_tweak() {
    let x = xts(&"11".repeat(16), &"22".repeat(16));
    let mut data = [0x44u8; 32];
    assert_eq!(x.encrypt_sector(0x33_3333_3333, &mut data), Ok(()));
    assert_eq!(
        hex(&data),
        "c454185e6a16936e39334038acef838bfb186fff7480adc4289382ecd6d394f0"
    );
    let x = xts("fffefdfcfbfaf9f8f7f6f5f4f3f2f1f0", &"22".repeat(16));
    let mut data = [0x44u8; 32];
    assert_eq!(x.encrypt_sector(0x33_3333_3333, &mut data), Ok(()));
    assert_eq!(
        hex(&data),
        "af85336b597afc1a900b2eb21ec949d292df4c047e0b21532186a5971a227a89"
    );
}

fn plain_512() -> Vec<u8> {
    (0..=255u8).chain(0..=255u8).collect()
}

#[test]
fn a_512_byte_sector_matches_openssl() {
    let x = xts(
        "27182818284590452353602874713526",
        "31415926535897932384626433832795",
    );
    let mut data = plain_512();
    assert_eq!(x.encrypt_sector(0xff, &mut data), Ok(()));
    assert_eq!(
        hex(&sha256(&data)),
        "700ccd32c2679233d5fc1a32118c3f0be28565cda7af84d9e44debb3d830fa8c"
    );
    let mut data = plain_512();
    assert_eq!(x.encrypt_sector(0x1122_3344_5566_7788, &mut data), Ok(()));
    assert_eq!(hex(&data[..16]), "f0fb733312e2d718b6649729c5a87a43");
    assert_eq!(
        hex(&sha256(&data)),
        "72273778a2c797071620af5dc2f1f1522a6477b70c043c0a3ce146a6b2786af9"
    );
    assert_eq!(x.decrypt_sector(0x1122_3344_5566_7788, &mut data), Ok(()));
    assert_eq!(data, plain_512());
}

#[test]
fn the_sector_number_changes_every_block_and_a_run_is_sectors_in_order() {
    let x = Xts::<SoftAes>::new(&CardSecret::from_bytes([7; 16]).keys());
    let plain = vec![0u8; 1024];
    let mut run = plain.clone();
    assert_eq!(x.encrypt_run(5, &mut run), Ok(()));
    let (a, b) = run.split_at(512);
    assert_ne!(a, b, "two sectors of zeros differ");
    assert_ne!(a[..16], a[16..32], "two blocks of zeros differ");
    let mut one = vec![0u8; 512];
    assert_eq!(x.encrypt_sector(6, &mut one), Ok(()));
    assert_eq!(b, one.as_slice());
    assert_eq!(x.decrypt_run(5, &mut run), Ok(()));
    assert_eq!(run, plain);
}

#[test]
fn a_wrong_key_or_number_does_not_decrypt() {
    let x = Xts::<SoftAes>::new(&CardSecret::from_bytes([7; 16]).keys());
    let y = Xts::<SoftAes>::new(&CardSecret::from_bytes([8; 16]).keys());
    let mut data = plain_512();
    assert_eq!(x.encrypt_sector(9, &mut data), Ok(()));
    let mut wrong_key = data.clone();
    assert_eq!(y.decrypt_sector(9, &mut wrong_key), Ok(()));
    let mut wrong_number = data.clone();
    assert_eq!(x.decrypt_sector(10, &mut wrong_number), Ok(()));
    assert_ne!(wrong_key, plain_512());
    assert_ne!(wrong_number, plain_512());
}

#[test]
fn a_unit_that_is_not_whole_blocks_is_refused() {
    let x = Xts::<SoftAes>::new(&CardSecret::from_bytes([1; 16]).keys());
    for len in [0, 1, 15, 17, 511] {
        assert_eq!(
            x.encrypt_sector(0, &mut vec![0; len]),
            Err(XtsError::Length)
        );
        assert_eq!(
            x.decrypt_sector(0, &mut vec![0; len]),
            Err(XtsError::Length)
        );
    }
    for len in [0, 16, 511, 513] {
        assert_eq!(x.encrypt_run(0, &mut vec![0; len]), Err(XtsError::Length));
        assert_eq!(x.decrypt_run(0, &mut vec![0; len]), Err(XtsError::Length));
    }
}

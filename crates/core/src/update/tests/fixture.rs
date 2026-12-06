// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The image and signature sector `espsecure` made (crates/core/tests/fixtures/sig/README.txt): the parsers read what the real
//! tool wrote, and the key digests equal `espsecure digest_sbv2_public_key`'s.

use super::build::Build;
use crate::params::{K_BOARD_ID, K_DATA_GEN};
use crate::update::image::{
    inspect, read_sig_blocks, signed_digest, signed_len, ImageError, Kind, SECTOR,
};
use crate::update::version::Version;
use sha2::{Digest, Sha256};

const IMAGE: &[u8] = include_bytes!("../../../tests/fixtures/sig/app-0.1.0-two-keys.bin");
const DIGEST1: &[u8] = include_bytes!("../../../tests/fixtures/sig/key1.digest");
const DIGEST2: &[u8] = include_bytes!("../../../tests/fixtures/sig/key2.digest");

#[test]
fn the_real_image_parses_in_every_stage() {
    let seen = inspect(IMAGE).expect("the fixture parses");
    assert_eq!(seen.header.segments, 2);
    assert_eq!(seen.header.image_len, 688);
    assert!(seen.header.hash_appended);
    assert_eq!(seen.version, Version::new(0, 1, 0));
    assert_eq!(seen.descriptor.kind, Kind::A { min_updater: 1 });
    assert_eq!(seen.descriptor.board, K_BOARD_ID);
    assert_eq!(seen.descriptor.data_gen, K_DATA_GEN);
    assert_eq!(seen.blocks.len(), 2);
}

#[test]
fn the_key_digests_are_the_ones_secure_boot_burns() {
    let blocks = inspect(IMAGE).expect("parses").blocks;
    assert_eq!(blocks[0].key_digest.as_slice(), DIGEST1);
    assert_eq!(blocks[1].key_digest.as_slice(), DIGEST2);
    assert_ne!(DIGEST1, DIGEST2);
}

#[test]
fn every_block_names_the_digest_of_the_signed_part() {
    let seen = inspect(IMAGE).expect("parses");
    let digest = signed_digest(IMAGE, &seen.header).expect("digest");
    assert_eq!(
        digest.as_slice(),
        Sha256::digest(&IMAGE[..IMAGE.len() - SECTOR as usize]).as_slice()
    );
    for block in &seen.blocks {
        assert_eq!(block.image_digest, digest);
        assert_eq!(block.e, 65537);
        assert_ne!(block.signature, [0; 384]);
    }
}

#[test]
fn our_builder_makes_the_bytes_espsecure_signed() {
    let mut build = Build::a();
    build.version = "0.1.0".into();
    assert_eq!(
        &IMAGE[..build.unsigned().len()],
        build.unsigned().as_slice()
    );
}

#[test]
fn a_changed_byte_in_the_signed_part_changes_the_digest_not_the_blocks() {
    let mut image = IMAGE.to_vec();
    image[0x300] ^= 1;
    let seen = inspect(image.as_slice()).expect("still parses");
    assert_ne!(
        seen.blocks[0].image_digest,
        signed_digest(image.as_slice(), &seen.header).expect("digest")
    );
}

#[test]
fn a_blank_or_missing_signature_sector_is_refused() {
    let header = inspect(IMAGE).expect("parses").header;
    let mut blank = IMAGE.to_vec();
    blank[IMAGE.len() - SECTOR as usize..].fill(0xFF);
    assert_eq!(
        read_sig_blocks(blank.as_slice(), &header),
        Err(ImageError::NoSignature)
    );
    assert_eq!(
        signed_len(&IMAGE[..IMAGE.len() - 1], &header),
        Err(ImageError::NotSectorAligned)
    );
    assert_eq!(
        signed_len(&IMAGE[..4096], &header),
        Err(ImageError::SignatureSector)
    );
}

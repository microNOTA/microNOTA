// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Parsing: the image header, the descriptor of both kinds, the signature sector, each refusal with its reason.

use super::build::{fake_block, Build};
use crate::params::{K_BOARD_ID, K_DATA_GEN};
use crate::update::image::{
    encode, inspect, parse_header, read_descriptor, read_sig_blocks, read_version, signed_digest,
    slot_len, Descriptor, ImageError, Kind, SigBlock, BOARD_LEN, DESC_AT, DESC_LEN, SECTOR,
};
use crate::update::version::{Version, VersionError};
use sha2::{Digest, Sha256};

fn signed(build: &Build, blocks: usize) -> Vec<u8> {
    build.signed(blocks)
}

#[test]
fn a_good_image_of_either_kind_parses() {
    let a = inspect(signed(&Build::a(), 1).as_slice()).expect("A");
    assert_eq!(
        a.descriptor,
        Descriptor {
            kind: Kind::A { min_updater: 1 },
            board: K_BOARD_ID.into(),
            data_gen: K_DATA_GEN
        }
    );
    assert_eq!(a.version, Version::parse("0.1.0-test").expect("version"));
    assert_eq!(
        (a.header.segments, a.header.chip_id, a.header.image_len),
        (2, 9, 688)
    );
    let b = inspect(signed(&Build::b(), 1).as_slice()).expect("B");
    assert_eq!(b.descriptor.kind, Kind::B { updater_version: 1 });
}

#[test]
fn the_header_refuses_what_is_not_an_s3_image() {
    let good = signed(&Build::a(), 1);
    let mut bad = good.clone();
    bad[0] = 0xE8;
    assert_eq!(parse_header(bad.as_slice()), Err(ImageError::BadMagic));
    for segments in [0u8, 17, 255] {
        let mut bad = good.clone();
        bad[1] = segments;
        assert_eq!(
            parse_header(bad.as_slice()),
            Err(ImageError::SegmentCount),
            "{segments}"
        );
    }
    let mut other_chip = Build::a();
    other_chip.chip_id = 5;
    assert_eq!(
        parse_header(signed(&other_chip, 1).as_slice()),
        Err(ImageError::WrongChip(5))
    );
    let mut bad = good.clone();
    bad[23] = 2;
    assert_eq!(parse_header(bad.as_slice()), Err(ImageError::HashFlag));
}

#[test]
fn a_segment_beyond_the_file_or_a_cut_file_is_refused() {
    let good = Build::a().unsigned();
    let mut long = good.clone();
    long[0x18 + 4..0x18 + 8].copy_from_slice(&0x00FF_FFFFu32.to_le_bytes());
    assert_eq!(
        parse_header(long.as_slice()),
        Err(ImageError::SegmentOutside)
    );
    let mut huge = good.clone();
    huge[0x18 + 4..0x18 + 8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        parse_header(huge.as_slice()),
        Err(ImageError::SegmentOutside)
    );
    assert_eq!(parse_header(&good[..23]), Err(ImageError::Truncated));
    assert_eq!(parse_header(&good[..0x1C]), Err(ImageError::Truncated));
    assert_eq!(
        parse_header(&good[..good.len() - 1]),
        Err(ImageError::Truncated)
    );
    assert!(parse_header(good.as_slice()).is_ok());
    let mut no_hash = Build::a();
    no_hash.hash_appended = false;
    let unhashed = no_hash.unsigned();
    assert_eq!(
        parse_header(unhashed.as_slice()).expect("parses").image_len,
        unhashed.len() as u64
    );
    // The last segment's data ends at 24 + (8 + 512) + (8 + 100) = 652: one byte short is outside, all of it leaves no checksum byte.
    assert_eq!(
        parse_header(&unhashed[..651]),
        Err(ImageError::SegmentOutside)
    );
    assert_eq!(parse_header(&unhashed[..652]), Err(ImageError::Truncated));
}

#[test]
fn the_version_comes_from_the_app_description() {
    let image = signed(&Build::a(), 1);
    let header = parse_header(image.as_slice()).expect("header");
    assert_eq!(
        read_version(image.as_slice(), &header),
        Ok(Version::parse("0.1.0-test").expect("version"))
    );
    let mut no_magic = image.clone();
    no_magic[0x20] ^= 1;
    assert_eq!(
        read_version(no_magic.as_slice(), &header),
        Err(ImageError::AppDesc)
    );
    let mut junk = image.clone();
    junk[0x30..0x34].copy_from_slice(b"nope");
    assert_eq!(
        read_version(junk.as_slice(), &header),
        Err(ImageError::Version(VersionError::Core))
    );
    let mut not_utf8 = image.clone();
    not_utf8[0x30] = 0xFF;
    assert!(matches!(
        read_version(not_utf8.as_slice(), &header),
        Err(ImageError::Version(_))
    ));
    let mut short = Build::a();
    short.first_len = 0x80;
    let short = short.unsigned();
    let header = parse_header(short.as_slice()).expect("header");
    assert_eq!(
        read_version(short.as_slice(), &header),
        Err(ImageError::AppDesc)
    );
    assert_eq!(
        read_descriptor(short.as_slice(), &header),
        Err(ImageError::NoDescriptor)
    );
}

#[test]
fn the_descriptor_round_trips_and_pads_the_board_to_48_bytes() {
    for kind in [Kind::A { min_updater: 7 }, Kind::B { updater_version: 9 }] {
        let descriptor = Descriptor {
            kind,
            board: K_BOARD_ID.into(),
            data_gen: 3,
        };
        let bytes = descriptor.encode().expect("encodes");
        assert_eq!(bytes.len(), DESC_LEN);
        assert_eq!(&bytes[..8], b"NOTAIMG1");
        assert_eq!(bytes[12..12 + K_BOARD_ID.len()], *K_BOARD_ID.as_bytes());
        assert!(bytes[12 + K_BOARD_ID.len()..12 + BOARD_LEN]
            .iter()
            .all(|b| *b == 0));
        assert_eq!(Descriptor::parse(&bytes), Ok(descriptor));
    }
    assert_eq!(DESC_AT, 0x120);
}

#[test]
fn the_constant_encoding_is_the_same_bytes() {
    const BYTES: Option<[u8; DESC_LEN]> = encode(Kind::A { min_updater: 2 }, K_BOARD_ID, 5);
    let descriptor = Descriptor {
        kind: Kind::A { min_updater: 2 },
        board: K_BOARD_ID.into(),
        data_gen: 5,
    };
    assert_eq!(BYTES, Some(descriptor.encode().expect("encodes")));
    assert_eq!(
        encode(Kind::B { updater_version: 1 }, &"x".repeat(49), 1),
        None
    );
    assert!(encode(Kind::B { updater_version: 1 }, &"x".repeat(48), 1).is_some());
    assert_eq!(encode(Kind::B { updater_version: 1 }, "", 1), None);
    assert_eq!(encode(Kind::B { updater_version: 1 }, "a b", 1), None);
}

#[test]
fn a_bad_descriptor_is_refused_with_its_reason() {
    let good = encode(Kind::A { min_updater: 1 }, K_BOARD_ID, 1).expect("encodes");
    let edit = |at: usize, byte: u8| {
        let mut bytes = good;
        bytes[at] = byte;
        Descriptor::parse(&bytes)
    };
    assert_eq!(edit(0, b'X'), Err(ImageError::DescriptorMagic));
    assert_eq!(edit(8, b'C'), Err(ImageError::Kind(b'C')));
    assert_eq!(edit(8, 0), Err(ImageError::Kind(0)));
    assert_eq!(edit(68, 1), Err(ImageError::KindFields));
    assert_eq!(edit(12, 0), Err(ImageError::Board));
    assert_eq!(edit(20, b' '), Err(ImageError::Board));
    assert_eq!(
        edit(12 + K_BOARD_ID.len() + 2, b'x'),
        Err(ImageError::Board)
    );
    assert_eq!(Descriptor::parse(&good[..95]), Err(ImageError::Truncated));
    let b = encode(Kind::B { updater_version: 4 }, K_BOARD_ID, 1).expect("encodes");
    let mut bytes = b;
    bytes[64] = 1;
    assert_eq!(Descriptor::parse(&bytes), Err(ImageError::KindFields));
}

#[test]
fn the_signature_sector_gives_up_to_three_blocks_and_stops_at_the_first_invalid() {
    for count in 1..=3 {
        let image = signed(&Build::a(), count);
        let header = parse_header(image.as_slice()).expect("header");
        let blocks = read_sig_blocks(image.as_slice(), &header).expect("blocks");
        assert_eq!(blocks.len(), count);
        let digest = signed_digest(image.as_slice(), &header).expect("digest");
        assert!(blocks.iter().all(|b| b.image_digest == digest));
        assert_eq!(
            blocks.iter().map(|b| b.n[0]).collect::<Vec<_>>(),
            (1..=count as u8).collect::<Vec<_>>()
        );
    }
    let mut image = signed(&Build::a(), 3);
    let header = parse_header(image.as_slice()).expect("header");
    let second = image.len() - SECTOR as usize + 1216;
    image[second + 100] ^= 1;
    assert_eq!(
        read_sig_blocks(image.as_slice(), &header)
            .expect("blocks")
            .len(),
        1
    );
}

#[test]
fn a_block_needs_magic_version_and_crc() {
    let digest = [7u8; 32];
    let block = |edit: &dyn Fn(&mut Vec<u8>)| {
        let mut raw = fake_block(0, &digest);
        edit(&mut raw);
        SigBlock::parse(raw.as_slice().try_into().expect("1216 bytes"))
    };
    assert!(block(&|_| ()).is_some());
    assert!(block(&|b| b[0] = 0xE6).is_none());
    assert!(block(&|b| b[1] = 3).is_none());
    assert!(block(&|b| b[1] = 1).is_none());
    assert!(block(&|b| b[200] ^= 1).is_none());
    assert!(block(&|b| b[1196] ^= 1).is_none());
    // The padding after the CRC is not covered.
    assert!(block(&|b| b[1210] = 9).is_some());
}

#[test]
fn the_key_digest_covers_the_key_fields_only() {
    let digest = [7u8; 32];
    let raw = fake_block(4, &digest);
    let parsed = SigBlock::parse(raw.as_slice().try_into().expect("1216 bytes")).expect("valid");
    assert_eq!(
        parsed.key_digest.as_slice(),
        Sha256::digest(&raw[36..812]).as_slice()
    );
    let mut other = fake_block(4, &[9u8; 32]);
    other[812..820].fill(1);
    let crc = crate::agenda::journal::Crc32::of(&other[..1196]);
    other[1196..1200].copy_from_slice(&crc.to_le_bytes());
    let again = SigBlock::parse(other.as_slice().try_into().expect("1216 bytes")).expect("valid");
    assert_eq!(
        again.key_digest, parsed.key_digest,
        "the image digest and the signature are not part of the key"
    );
    let mut moved = fake_block(4, &digest);
    moved[420] ^= 1;
    let crc = crate::agenda::journal::Crc32::of(&moved[..1196]);
    moved[1196..1200].copy_from_slice(&crc.to_le_bytes());
    assert_ne!(
        SigBlock::parse(moved.as_slice().try_into().expect("1216 bytes"))
            .expect("valid")
            .key_digest,
        parsed.key_digest
    );
}

#[test]
fn the_signed_part_ends_at_the_last_sector() {
    let image = signed(&Build::a(), 1);
    let header = parse_header(image.as_slice()).expect("header");
    let mut unaligned = image.clone();
    unaligned.push(0);
    assert_eq!(
        read_sig_blocks(unaligned.as_slice(), &header),
        Err(ImageError::NotSectorAligned)
    );
    let unsigned = Build::a().unsigned();
    let cut = &[unsigned.as_slice(), &vec![0xFF; 4096 - unsigned.len()]].concat();
    assert_eq!(
        read_sig_blocks(cut.as_slice(), &header),
        Err(ImageError::SignatureSector)
    );
    let mut other = image.clone();
    other[0x300] ^= 1;
    assert_ne!(
        signed_digest(other.as_slice(), &header),
        signed_digest(image.as_slice(), &header)
    );
}

#[test]
fn a_slot_holds_a_signed_image_followed_by_blank_flash() {
    let image = signed(&Build::a(), 2);
    let mut slot = image.clone();
    slot.resize(1 << 20, 0xFF);
    assert_eq!(slot_len(slot.as_slice()), Ok(image.len() as u64));
    assert_eq!(slot_len(image.as_slice()), Ok(image.len() as u64));
    let mut cut = image.clone();
    cut.truncate(image.len() - SECTOR as usize);
    assert_eq!(
        slot_len(cut.as_slice()),
        Err(ImageError::SignatureSector),
        "a slot that ends before the signature sector"
    );
}

#[test]
fn a_slot_without_a_signature_or_an_image_has_no_length() {
    let unsigned = Build::a().unsigned();
    let mut slot = unsigned.clone();
    slot.resize(1 << 20, 0xFF);
    assert_eq!(slot_len(slot.as_slice()), Err(ImageError::NoSignature));
    assert_eq!(
        slot_len(vec![0xFF; 1 << 16].as_slice()),
        Err(ImageError::BadMagic)
    );
    let mut flipped = signed(&Build::a(), 1);
    flipped[0] = 0;
    assert_eq!(slot_len(flipped.as_slice()), Err(ImageError::BadMagic));
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Synthetic ESP images: a real header, segments, checksum byte and appended hash, `esp_app_desc_t`'s version, our descriptor and
//! (optionally) signature blocks that carry a valid CRC but no real signature; `esptool image-info` accepts the unsigned bytes.

use crate::agenda::journal::Crc32;
use crate::params::{K_BOARD_ID, K_DATA_GEN};
use crate::update::image::{Descriptor, Kind, DESC_AT, RSA_BYTES, SECTOR, SIG_BLOCK_LEN};
use sha2::{Digest, Sha256};

pub(super) struct Build {
    pub version: String,
    pub descriptor: Descriptor,
    pub chip_id: u16,
    pub hash_appended: bool,
    pub first_len: usize,
    pub extra: Vec<Vec<u8>>,
}

impl Build {
    pub fn a() -> Build {
        Build::with(Kind::A { min_updater: 1 })
    }

    pub fn b() -> Build {
        Build::with(Kind::B { updater_version: 1 })
    }

    fn with(kind: Kind) -> Build {
        Build {
            version: "0.1.0-test".into(),
            descriptor: Descriptor {
                kind,
                board: K_BOARD_ID.into(),
                data_gen: K_DATA_GEN,
            },
            chip_id: 9,
            hash_appended: true,
            first_len: 0x200,
            extra: vec![vec![0x5A; 100]],
        }
    }

    /// The image proper, 16-byte aligned with its checksum byte and hash, not padded to a sector.
    pub fn unsigned(&self) -> Vec<u8> {
        let mut out = vec![0xE9, 1 + self.extra.len() as u8, 2, 0x20];
        out.extend_from_slice(&0x4037_0000u32.to_le_bytes());
        out.extend_from_slice(&[0xEE, 0, 0, 0]);
        out.extend_from_slice(&self.chip_id.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, u8::from(self.hash_appended)]);
        let mut first = vec![0u8; self.first_len];
        first[..4].copy_from_slice(&0xABCD_5432u32.to_le_bytes());
        first[16..16 + self.version.len()].copy_from_slice(self.version.as_bytes());
        if let Ok(bytes) = self.descriptor.encode() {
            let at = (DESC_AT - 0x20) as usize;
            if let Some(room) = first.get_mut(at..at + bytes.len()) {
                room.copy_from_slice(&bytes);
            }
        }
        let mut checksum = 0xEFu8;
        let mut addr = 0x3C00_0020u32;
        for data in std::iter::once(&first).chain(self.extra.iter()) {
            out.extend_from_slice(&addr.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(data);
            checksum = data.iter().fold(checksum, |c, b| c ^ b);
            addr += 0x1_0000;
        }
        let padded = (out.len() + 16) & !15;
        out.resize(padded - 1, 0);
        out.push(checksum);
        if self.hash_appended {
            let digest = Sha256::digest(&out);
            out.extend_from_slice(&digest);
        }
        out
    }

    /// The unsigned image padded with 0xFF to a sector boundary plus a signature sector of `blocks` fake blocks.
    pub fn signed(&self, blocks: usize) -> Vec<u8> {
        let mut out = self.unsigned();
        out.resize(out.len().next_multiple_of(SECTOR as usize), 0xFF);
        let digest = Sha256::digest(&out);
        let mut sector = Vec::new();
        for i in 0..blocks {
            sector.extend_from_slice(&fake_block(i as u8, &digest));
        }
        sector.resize(SECTOR as usize, 0xFF);
        out.extend_from_slice(&sector);
        out
    }
}

/// A block with a valid magic, version and CRC: its `n` is `seed` repeated, its signature is not real.
pub(super) fn fake_block(seed: u8, image_digest: &[u8]) -> Vec<u8> {
    let mut block = vec![0u8; SIG_BLOCK_LEN];
    block[0] = 0xE7;
    block[1] = 2;
    block[4..36].copy_from_slice(image_digest);
    block[36..36 + RSA_BYTES].fill(seed.wrapping_add(1));
    block[420..424].copy_from_slice(&65537u32.to_le_bytes());
    block[812..812 + RSA_BYTES].fill(0xC3);
    let crc = Crc32::of(&block[..1196]);
    block[1196..1200].copy_from_slice(&crc.to_le_bytes());
    block
}

/// Writes the unsigned image of the espsecure fixture (see the fixture README): `cargo test -p nota-core -- --ignored dump_fixture_image`.
#[test]
#[ignore = "writes /tmp/opencode/unsigned-fixture.bin for the fixture commands"]
fn dump_fixture_image() {
    let mut build = Build::a();
    build.version = "0.1.0".into();
    let _ = std::fs::create_dir_all("/tmp/opencode");
    std::fs::write("/tmp/opencode/unsigned-fixture.bin", build.unsigned()).ok();
}

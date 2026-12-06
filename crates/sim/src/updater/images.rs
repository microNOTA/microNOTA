// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Synthetic firmware images for B's scenarios: a real ESP header, one segment, our descriptor of kind `A`, a signature sector with one
//! block that has a valid CRC and a key digest but no real signature (the sim's `AcceptKey` verifier stands in for RSA). The version text
//! sits in the image, so two versions are two different files.

use nota_core::agenda::journal::Crc32;
use nota_core::auth::hash::sha256;
use nota_core::params::{K_BOARD_ID, K_DATA_GEN};
use nota_core::update::check::Verifier;
use nota_core::update::image::{
    Descriptor, Kind, SigBlock, DESC_AT, RSA_BYTES, SECTOR, SIG_BLOCK_LEN,
};
use nota_core::update::version::Version;

/// A signer: its key digest is what `Expect.trusted` lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Signer(pub u8);

impl Signer {
    pub fn digest(self) -> [u8; 32] {
        let block = block(self, &[0; 32]);
        let raw: [u8; SIG_BLOCK_LEN] = block.try_into().unwrap_or([0; SIG_BLOCK_LEN]);
        SigBlock::parse(&raw).map_or([0; 32], |parsed| parsed.key_digest)
    }
}

/// The signer every scenario trusts unless it says otherwise.
pub const OURS: Signer = Signer(1);

/// An application image of `version` signed by `signer`; `data_gen` and `board` are the device's unless changed.
#[derive(Debug, Clone)]
pub struct Image {
    pub version: String,
    pub signer: Signer,
    pub board: String,
    pub data_gen: u32,
    /// Bytes after the first segment: more of them make a longer image (a sector more every 4 KiB).
    pub body: usize,
}

impl Image {
    pub fn of(version: &str) -> Image {
        Image {
            version: version.into(),
            signer: OURS,
            board: K_BOARD_ID.into(),
            data_gen: K_DATA_GEN,
            body: 100,
        }
    }

    pub fn signed_by(mut self, signer: Signer) -> Image {
        self.signer = signer;
        self
    }

    pub fn for_board(mut self, board: &str) -> Image {
        self.board = board.into();
        self
    }

    pub fn body(mut self, body: usize) -> Image {
        self.body = body;
        self
    }

    pub fn version(&self) -> Version {
        Version::parse(&self.version).unwrap_or_else(|_| Version::new(0, 0, 0))
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut out = vec![0xE9, 2, 2, 0x20];
        out.extend_from_slice(&0x4037_0000u32.to_le_bytes());
        out.extend_from_slice(&[0xEE, 0, 0, 0]);
        out.extend_from_slice(&9u16.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
        let mut first = vec![0u8; 0x200];
        first[..4].copy_from_slice(&0xABCD_5432u32.to_le_bytes());
        first[16..16 + self.version.len()].copy_from_slice(self.version.as_bytes());
        let descriptor = Descriptor {
            kind: Kind::A { min_updater: 1 },
            board: self.board.clone(),
            data_gen: self.data_gen,
        };
        if let Ok(bytes) = descriptor.encode() {
            let at = (DESC_AT - 0x20) as usize;
            first[at..at + bytes.len()].copy_from_slice(&bytes);
        }
        let tail = vec![0x5A; self.body];
        let mut checksum = 0xEFu8;
        let mut addr = 0x3C00_0020u32;
        for data in [&first, &tail] {
            out.extend_from_slice(&addr.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(data);
            checksum = data.iter().fold(checksum, |c, b| c ^ b);
            addr += 0x1_0000;
        }
        let padded = (out.len() + 16) & !15;
        out.resize(padded - 1, 0);
        out.push(checksum);
        let digest = sha256(&out);
        out.extend_from_slice(&digest);
        out.resize(out.len().next_multiple_of(SECTOR as usize), 0xFF);
        let signed = sha256(&out);
        let mut sector = block(self.signer, &signed);
        sector.resize(SECTOR as usize, 0xFF);
        out.extend_from_slice(&sector);
        out
    }

    pub fn sha256(&self) -> [u8; 32] {
        sha256(&self.bytes())
    }
}

fn block(signer: Signer, image_digest: &[u8]) -> Vec<u8> {
    let mut block = vec![0u8; SIG_BLOCK_LEN];
    block[0] = 0xE7;
    block[1] = 2;
    block[4..36].copy_from_slice(image_digest);
    block[36..36 + RSA_BYTES].fill(signer.0.wrapping_add(1));
    block[420..424].copy_from_slice(&65537u32.to_le_bytes());
    block[812..812 + RSA_BYTES].fill(0xC3);
    let crc = Crc32::of(&block[..1196]);
    block[1196..1200].copy_from_slice(&crc.to_le_bytes());
    block
}

/// Stands in for mbedTLS: says yes to every block the check hands it (a block whose key is not trusted never gets here), or no.
#[derive(Debug, Clone, Copy)]
pub struct AcceptKey(pub bool);

impl Verifier for AcceptKey {
    fn verify(&self, _block: &SigBlock, _digest: &[u8; 32]) -> bool {
        self.0
    }
}

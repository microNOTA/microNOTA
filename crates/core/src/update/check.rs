// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The image check: `check` runs the order below over an `ImageSource`
//! and names the **first** failure as a `Refusal` (each has its text in `nota_ui::strings`). Nothing is erased or written
//! here: a caller replaces firmware only after `Ok`. The RSA step is the `Verifier` port (mbedTLS on the board; no RSA crate on
//! the host), everything else is `update::image`'s parsing plus the rules of this file.
//!
//! The order: (1) the manifest's size, then its SHA-256 over the whole file (when there is a manifest); (2) the image header
//! (magic, chip, segments); (3) `esp_app_desc_t`'s version and our descriptor; (4) the descriptor's kind (`A`), board,
//! `data_gen >= upd.gen`, `min_updater <=` B's version; (5) the signature sector; (6) a block whose key digest is trusted; (7)
//! that block names the digest of the signed part and the `Verifier` accepts its RSA signature. A block that is not trusted is
//! never handed to the verifier; the image is accepted when one trusted block passes. The verifier also hashes (`Verifier::sha256`:
//! the manifest's whole-file hash and the signed digest; the board's override uses the SHA accelerator), and
//! `trusted_digests` makes `Expect::trusted` from the built-in digests, the owner's and the chip's eFuse slots.

use super::image::{self, ImageError, ImageSource, Kind, ReadAt, SigBlock};
use super::manifest::Ota;
use super::version::Version;
use crate::chip::ChipState;

/// The RSA step of secure boot v2: RSASSA-PSS (SHA-256, MGF1-SHA-256, salt length 32) of the 32-byte image digest, which is
/// the message hash itself (not hashed again). `block.n` and `block.signature` are little-endian as stored (384 bytes, RSA-3072),
/// `block.e` the exponent. `false` for anything that does not verify, including an mbedTLS error.
pub trait Verifier {
    fn verify(&self, block: &SigBlock, digest: &[u8; 32]) -> bool;

    /// SHA-256 of the first `len` bytes `read` gives: the manifest's whole-file hash and the signed part's digest (4.5 MB each on
    /// the board). The default is the software `sha2`; the board's verifier overrides it with the SHA accelerator.
    fn sha256(&self, len: u64, read: &mut ReadAt<'_>) -> Result<[u8; 32], ImageError> {
        image::sha256_software(len, read)
    }
}

/// What the check compares the image with.
#[derive(Debug, Clone, Copy)]
pub struct Expect<'a> {
    /// `K_BOARD_ID`.
    pub board: &'a str,
    /// NVS `upd.gen`: the highest data generation this device has run.
    pub device_gen: u32,
    /// The installed updater B's version (`K_UPDATER_VERSION`): what `min_updater` is compared with.
    pub updater_version: u32,
    /// The key digests that count: the built-in ones, the owner's (open: NVS, locked: the unrevoked eFuse slots), the development
    /// key's with `dev-console`.
    pub trusted: &'a [[u8; 32]],
    /// The release's manifest of a download; `None` for a card file (its signature covers the descriptor).
    pub manifest: Option<&'a Ota>,
}

/// Why an image is refused; the first stage that fails, in the order of the module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The file's length is not the manifest's.
    Size,
    /// The file's SHA-256 is not the manifest's.
    Hash,
    /// The file could not be read.
    Unreadable,
    /// Not an ESP image (magic, segments, hash flag, truncated).
    NotAnImage,
    /// An image for another chip.
    WrongChip,
    /// An ESP image without our descriptor (or with a damaged one).
    NoDescriptor,
    /// Our descriptor, but not of the application (an updater image).
    WrongKind,
    /// Another board.
    OtherBoard,
    /// `data_gen` below the device's: "this version cannot read the device's data".
    OlderData,
    /// `min_updater` above the installed updater's version.
    UpdaterTooOld,
    /// No signature sector or no valid block in it.
    Unsigned,
    /// Signed, but no block's key is trusted.
    UnknownKey,
    /// A trusted key's block whose digest is not the image's, or whose signature does not verify.
    BadSignature,
}

impl Refusal {
    /// Every refusal, for the tests that name each one.
    pub const ALL: [Refusal; 13] = [
        Refusal::Size,
        Refusal::Hash,
        Refusal::Unreadable,
        Refusal::NotAnImage,
        Refusal::WrongChip,
        Refusal::NoDescriptor,
        Refusal::WrongKind,
        Refusal::OtherBoard,
        Refusal::OlderData,
        Refusal::UpdaterTooOld,
        Refusal::Unsigned,
        Refusal::UnknownKey,
        Refusal::BadSignature,
    ];
}

/// What an accepted image is, for the caller's offer and plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub version: Version,
    pub data_gen: u32,
    pub min_updater: u32,
    /// The digest of the key whose signature verified.
    pub key_digest: [u8; 32],
}

/// Runs the order of the module; `Ok` only when every stage passes.
pub fn check<S: ImageSource + ?Sized>(
    src: &S,
    expect: &Expect<'_>,
    verifier: &dyn Verifier,
) -> Result<Checked, Refusal> {
    if let Some(ota) = expect.manifest {
        manifest_matches(src, ota, verifier)?;
    }
    let header = image::parse_header(src).map_err(header_refusal)?;
    let version = image::read_version(src, &header).map_err(descriptor_refusal)?;
    let descriptor = image::read_descriptor(src, &header).map_err(descriptor_refusal)?;
    let Kind::A { min_updater } = descriptor.kind else {
        return Err(Refusal::WrongKind);
    };
    if descriptor.board != expect.board {
        return Err(Refusal::OtherBoard);
    }
    if descriptor.data_gen < expect.device_gen {
        return Err(Refusal::OlderData);
    }
    if min_updater > expect.updater_version {
        return Err(Refusal::UpdaterTooOld);
    }
    let blocks = image::read_sig_blocks(src, &header).map_err(signature_refusal)?;
    let mut trusted = blocks
        .iter()
        .filter(|block| expect.trusted.contains(&block.key_digest))
        .peekable();
    if trusted.peek().is_none() {
        return Err(Refusal::UnknownKey);
    }
    let digest = image::signed_digest_with(src, &header, |len, read| verifier.sha256(len, read))
        .map_err(signature_refusal)?;
    let signer = trusted
        .find(|block| block.image_digest == digest && verifier.verify(block, &digest))
        .ok_or(Refusal::BadSignature)?;
    Ok(Checked {
        version,
        data_gen: descriptor.data_gen,
        min_updater,
        key_digest: signer.key_digest,
    })
}

/// The whole file against the release's manifest: length first (no hashing for a cut download), then SHA-256.
fn manifest_matches<S: ImageSource + ?Sized>(
    src: &S,
    ota: &Ota,
    verifier: &dyn Verifier,
) -> Result<(), Refusal> {
    if src.len() != ota.size {
        return Err(Refusal::Size);
    }
    let hash = verifier
        .sha256(ota.size, &mut |at, buf| src.read_at(at, buf))
        .map_err(|_| Refusal::Unreadable)?;
    if hash == ota.sha256 {
        Ok(())
    } else {
        Err(Refusal::Hash)
    }
}

/// The key digests `Expect::trusted` takes: on a chip with secure boot on, the bootloader trusts exactly the unrevoked
/// eFuse digests, so an image signed by any other key (the built-in ones included) would install and not start: those only.
/// Otherwise the built-in digests (project, backup, with `dev-console` the development key's) and the owner's from the encrypted
/// settings. No duplicates, built-in first.
pub fn trusted_digests(
    chip: &ChipState,
    built_in: &[[u8; 32]],
    owner: Option<[u8; 32]>,
) -> Vec<[u8; 32]> {
    let mut all: Vec<[u8; 32]> = Vec::new();
    let sources: Box<dyn Iterator<Item = [u8; 32]> + '_> = if chip.secure_boot {
        Box::new(chip.trusted_digests().copied())
    } else {
        Box::new(built_in.iter().copied().chain(owner))
    };
    for digest in sources {
        if !all.contains(&digest) {
            all.push(digest);
        }
    }
    all
}

fn header_refusal(error: ImageError) -> Refusal {
    match error {
        ImageError::Read => Refusal::Unreadable,
        ImageError::WrongChip(_) => Refusal::WrongChip,
        _ => Refusal::NotAnImage,
    }
}

fn descriptor_refusal(error: ImageError) -> Refusal {
    match error {
        ImageError::Read => Refusal::Unreadable,
        _ => Refusal::NoDescriptor,
    }
}

fn signature_refusal(error: ImageError) -> Refusal {
    match error {
        ImageError::Read => Refusal::Unreadable,
        _ => Refusal::Unsigned,
    }
}

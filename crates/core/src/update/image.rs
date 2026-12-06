// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! An ESP firmware image as the update check reads it: the image header
//! (magic, chip, segments within the file), `esp_app_desc_t`'s version, our descriptor (both kinds), the secure boot
//! v2 signature sector (up to three RSA-3072 blocks, each with the key digest secure boot burns) and the digest the signature
//! covers. An image is read through `ImageSource` (the card file or a flash slot, never in RAM); every parser returns an error on
//! malformed input. The RSA step is not here (`update::check`'s `Verifier` port); the segments' checksum and the appended hash are not
//! checked either: the signature covers every byte before the sector.
//!
//! The descriptor sits at file offset `DESC_AT` (0x120, right after `esp_app_desc_t`), 96 bytes, little-endian:
//!
//! | bytes | field |
//! |-------|-------|
//! | 0..8 | magic `K_IMAGE_MAGIC` |
//! | 8 | kind, `A` or `B` |
//! | 9..12 | zero |
//! | 12..60 | `board` (`K_BOARD_ID`), zero padded to 48 bytes |
//! | 60..64 | `data_gen` |
//! | 64..68 | `min_updater` (A; zero in B) |
//! | 68..72 | `updater_version` (B; zero in A) |
//! | 72..96 | reserved, not read |

use super::version::{Version, VersionError};
use crate::agenda::journal::Crc32;
use crate::params::K_IMAGE_MAGIC;
use sha2::{Digest, Sha256};

const HEADER_MAGIC: u8 = 0xE9;
const HEADER_LEN: u64 = 24;
const SEGMENT_HEADER_LEN: u64 = 8;
/// The most segments an ESP image has (`ESP_IMAGE_MAX_SEGMENTS`).
pub const MAX_SEGMENTS: u8 = 16;
/// `ESP_CHIP_ID_ESP32S3`.
pub const CHIP_ID_ESP32S3: u16 = 9;

const APP_DESC_AT: u64 = 0x20;
const APP_DESC_LEN: u64 = 256;
const APP_DESC_MAGIC: u32 = 0xABCD_5432;
const APP_VERSION_AT: u64 = APP_DESC_AT + 16;
const APP_VERSION_LEN: usize = 32;

/// Where our descriptor starts in the file.
pub const DESC_AT: u64 = APP_DESC_AT + APP_DESC_LEN;
pub const DESC_LEN: usize = 96;
pub const BOARD_LEN: usize = 48;
const KIND_A: u8 = b'A';
const KIND_B: u8 = b'B';

/// Secure boot v2 signs up to the last 4 KiB sector, which holds the blocks.
pub const SECTOR: u64 = 4096;
pub const SIG_BLOCK_LEN: usize = 1216;
pub const MAX_SIG_BLOCKS: usize = 3;
const SIG_MAGIC: u8 = 0xE7;
const SIG_VERSION_RSA: u8 = 2;
const SIG_CRC_AT: usize = 1196;
/// The public key as the block stores it (`n`, `e`, `rinv`, `m'`): what secure boot's key digest covers.
const KEY_AT: usize = 36;
const KEY_END: usize = 812;
/// RSA-3072: `n` and the signature are 384 bytes, little-endian in the block.
pub const RSA_BYTES: usize = 384;
/// The length of those key fields (776 B): the owner's key block in NVS `key.owner`.
pub const KEY_FIELDS_LEN: usize = KEY_END - KEY_AT;

/// The key digest of stored key fields: the value `SigBlock::key_digest` has for a block that carries them.
pub fn key_fields_digest(fields: &[u8; KEY_FIELDS_LEN]) -> [u8; 32] {
    Sha256::digest(fields).into()
}

const _: () = assert!(K_IMAGE_MAGIC.len() == 8);

/// Why an image, a descriptor or a signature sector is refused; `update::check` maps each to a `Refusal` (the reason on the screen).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageError {
    /// The source could not be read.
    Read,
    /// The file ends inside something it announces.
    Truncated,
    /// The first byte is not `0xE9`.
    BadMagic,
    /// No segment, or more than `MAX_SEGMENTS`.
    SegmentCount,
    /// The chip id is not the ESP32-S3's (the id is kept).
    WrongChip(u16),
    /// The hash-appended flag is neither 0 nor 1.
    HashFlag,
    /// A segment reaches beyond the end of the file.
    SegmentOutside,
    /// `esp_app_desc_t` is missing (the first segment is too short or its magic is wrong).
    AppDesc,
    /// The image's version text is no semantic version.
    Version(VersionError),
    /// The first segment does not reach over the descriptor.
    NoDescriptor,
    /// The descriptor's magic is not `K_IMAGE_MAGIC`.
    DescriptorMagic,
    /// The kind byte is neither `A` nor `B`.
    Kind(u8),
    /// The field of the other kind is not zero.
    KindFields,
    /// The board is empty, not printable ASCII, not zero padded, or does not fit 48 bytes.
    Board,
    /// The file is not a whole number of 4 KiB sectors.
    NotSectorAligned,
    /// The image reaches into the last sector, or there is none.
    SignatureSector,
    /// The signature sector holds no valid RSA block.
    NoSignature,
}

/// Where an image's bytes come from. Reads are exact: a range beyond `len` is an error.
pub trait ImageSource {
    fn len(&self) -> u64;
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ImageError>;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// An image held in RAM: the host's and the tests' source.
impl ImageSource for Vec<u8> {
    fn len(&self) -> u64 {
        self.as_slice().len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ImageError> {
        self.as_slice().read_at(offset, buf)
    }
}

impl ImageSource for [u8] {
    fn len(&self) -> u64 {
        self.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ImageError> {
        let start = usize::try_from(offset).map_err(|_| ImageError::Read)?;
        let end = start.checked_add(buf.len()).ok_or(ImageError::Read)?;
        buf.copy_from_slice(self.get(start..end).ok_or(ImageError::Read)?);
        Ok(())
    }
}

fn read_array<S: ImageSource + ?Sized, const N: usize>(
    src: &S,
    at: u64,
) -> Result<[u8; N], ImageError> {
    let end = at.checked_add(N as u64).ok_or(ImageError::Truncated)?;
    if end > src.len() {
        return Err(ImageError::Truncated);
    }
    let mut out = [0u8; N];
    src.read_at(at, &mut out)?;
    Ok(out)
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    let mut word = [0u8; 4];
    if let Some(src) = bytes.get(at..at + 4) {
        word.copy_from_slice(src);
    }
    u32::from_le_bytes(word)
}

/// One segment's place in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    pub load_addr: u32,
    /// Offset of the segment's data (after its 8-byte header).
    pub offset: u64,
    pub len: u32,
}

/// The image header and the extent of the image proper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub segments: u8,
    pub entry: u32,
    pub chip_id: u16,
    pub hash_appended: bool,
    pub first_segment: Segment,
    /// Bytes of the image proper: the segments, the padding with its checksum byte and the appended hash.
    pub image_len: u64,
}

/// Reads the header and walks the segment headers; every segment must lie within the source.
pub fn parse_header<S: ImageSource + ?Sized>(src: &S) -> Result<Header, ImageError> {
    let h: [u8; HEADER_LEN as usize] = read_array(src, 0)?;
    if h[0] != HEADER_MAGIC {
        return Err(ImageError::BadMagic);
    }
    let segments = h[1];
    if segments == 0 || segments > MAX_SEGMENTS {
        return Err(ImageError::SegmentCount);
    }
    let chip_id = u16::from_le_bytes([h[12], h[13]]);
    if chip_id != CHIP_ID_ESP32S3 {
        return Err(ImageError::WrongChip(chip_id));
    }
    let hash_appended = match h[23] {
        0 => false,
        1 => true,
        _ => return Err(ImageError::HashFlag),
    };
    let mut at = HEADER_LEN;
    let mut first = None;
    for _ in 0..segments {
        let sh: [u8; SEGMENT_HEADER_LEN as usize] = read_array(src, at)?;
        let (load_addr, len) = (u32_at(&sh, 0), u32_at(&sh, 4));
        let offset = at + SEGMENT_HEADER_LEN;
        at = offset + u64::from(len);
        if at > src.len() {
            return Err(ImageError::SegmentOutside);
        }
        first.get_or_insert(Segment {
            load_addr,
            offset,
            len,
        });
    }
    let first_segment = first.ok_or(ImageError::SegmentCount)?;
    let padded = (at + 16) & !15;
    let image_len = padded + if hash_appended { 32 } else { 0 };
    if image_len > src.len() {
        return Err(ImageError::Truncated);
    }
    Ok(Header {
        segments,
        entry: u32_at(&h, 4),
        chip_id,
        hash_appended,
        first_segment,
        image_len,
    })
}

fn first_segment_covers(header: &Header, end: u64) -> bool {
    header.first_segment.offset == APP_DESC_AT
        && header.first_segment.len as u64 >= end - APP_DESC_AT
}

/// The version in `esp_app_desc_t` (the crate's version).
pub fn read_version<S: ImageSource + ?Sized>(
    src: &S,
    header: &Header,
) -> Result<Version, ImageError> {
    if !first_segment_covers(header, APP_DESC_AT + APP_DESC_LEN) {
        return Err(ImageError::AppDesc);
    }
    let magic: [u8; 4] = read_array(src, APP_DESC_AT)?;
    if u32::from_le_bytes(magic) != APP_DESC_MAGIC {
        return Err(ImageError::AppDesc);
    }
    let raw: [u8; APP_VERSION_LEN] = read_array(src, APP_VERSION_AT)?;
    let text = raw.split(|b| *b == 0).next().unwrap_or_default();
    let text = std::str::from_utf8(text).map_err(|_| ImageError::Version(VersionError::Core))?;
    Version::parse(text).map_err(ImageError::Version)
}

/// What kind of image, with the field that belongs to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The application: the oldest updater it needs.
    A { min_updater: u32 },
    /// The updater: its own version.
    B { updater_version: u32 },
}

/// Our descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Descriptor {
    pub kind: Kind,
    pub board: String,
    pub data_gen: u32,
}

impl Descriptor {
    /// Parses the 96 bytes at `DESC_AT`.
    pub fn parse(bytes: &[u8]) -> Result<Descriptor, ImageError> {
        let bytes: &[u8; DESC_LEN] = bytes
            .get(..DESC_LEN)
            .and_then(|b| b.try_into().ok())
            .ok_or(ImageError::Truncated)?;
        if &bytes[..8] != K_IMAGE_MAGIC.as_bytes() {
            return Err(ImageError::DescriptorMagic);
        }
        let (min_updater, updater_version) = (u32_at(bytes, 64), u32_at(bytes, 68));
        let kind = match bytes[8] {
            KIND_A if updater_version == 0 => Kind::A { min_updater },
            KIND_B if min_updater == 0 => Kind::B { updater_version },
            KIND_A | KIND_B => return Err(ImageError::KindFields),
            other => return Err(ImageError::Kind(other)),
        };
        Ok(Descriptor {
            kind,
            board: parse_board(&bytes[12..12 + BOARD_LEN])?,
            data_gen: u32_at(bytes, 60),
        })
    }

    /// The bytes of the descriptor, or `Board` when the board does not fit or is not printable ASCII.
    pub fn encode(&self) -> Result<[u8; DESC_LEN], ImageError> {
        encode(self.kind, &self.board, self.data_gen).ok_or(ImageError::Board)
    }
}

fn parse_board(field: &[u8]) -> Result<String, ImageError> {
    let end = field.iter().position(|b| *b == 0).unwrap_or(field.len());
    let (name, pad) = field.split_at(end);
    if name.is_empty() || !name.iter().all(|b| b.is_ascii_graphic()) || pad.iter().any(|b| *b != 0)
    {
        return Err(ImageError::Board);
    }
    Ok(name.iter().map(|b| char::from(*b)).collect())
}

/// The descriptor's bytes as a constant for the firmware's `#[used]` static; `None` for a board that does not fit.
pub const fn encode(kind: Kind, board: &str, data_gen: u32) -> Option<[u8; DESC_LEN]> {
    let board = board.as_bytes();
    if board.is_empty() || board.len() > BOARD_LEN {
        return None;
    }
    let mut out = [0u8; DESC_LEN];
    let mut i = 0;
    while i < 8 {
        out[i] = K_IMAGE_MAGIC.as_bytes()[i];
        i += 1;
    }
    i = 0;
    while i < board.len() {
        if !board[i].is_ascii_graphic() {
            return None;
        }
        out[12 + i] = board[i];
        i += 1;
    }
    let (letter, min_updater, updater_version) = match kind {
        Kind::A { min_updater } => (KIND_A, min_updater, 0),
        Kind::B { updater_version } => (KIND_B, 0, updater_version),
    };
    out[8] = letter;
    put_u32(&mut out, 60, data_gen);
    put_u32(&mut out, 64, min_updater);
    put_u32(&mut out, 68, updater_version);
    Some(out)
}

const fn put_u32(out: &mut [u8; DESC_LEN], at: usize, value: u32) {
    let bytes = value.to_le_bytes();
    let mut i = 0;
    while i < 4 {
        out[at + i] = bytes[i];
        i += 1;
    }
}

/// Reads our descriptor out of the first segment.
pub fn read_descriptor<S: ImageSource + ?Sized>(
    src: &S,
    header: &Header,
) -> Result<Descriptor, ImageError> {
    if !first_segment_covers(header, DESC_AT + DESC_LEN as u64) {
        return Err(ImageError::NoDescriptor);
    }
    let bytes: [u8; DESC_LEN] = read_array(src, DESC_AT)?;
    Descriptor::parse(&bytes)
}

/// One secure boot v2 signature block (RSA-3072, RSA-PSS over SHA-256), the fields a verifier needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigBlock {
    /// The image digest the block claims; the check compares it with `signed_digest`.
    pub image_digest: [u8; 32],
    /// SHA-256 over the block's public-key fields, the value secure boot burns into eFuse.
    pub key_digest: [u8; 32],
    /// The modulus, little-endian as stored.
    pub n: [u8; RSA_BYTES],
    pub e: u32,
    /// The signature, little-endian as stored.
    pub signature: [u8; RSA_BYTES],
}

impl SigBlock {
    /// `None` for a block that is not a valid RSA block (magic, version, CRC-32).
    pub fn parse(block: &[u8; SIG_BLOCK_LEN]) -> Option<SigBlock> {
        if block[0] != SIG_MAGIC
            || block[1] != SIG_VERSION_RSA
            || Crc32::of(&block[..SIG_CRC_AT]) != u32_at(block, SIG_CRC_AT)
        {
            return None;
        }
        let mut out = SigBlock {
            image_digest: [0; 32],
            key_digest: Sha256::digest(&block[KEY_AT..KEY_END]).into(),
            n: [0; RSA_BYTES],
            e: u32_at(block, KEY_AT + RSA_BYTES),
            signature: [0; RSA_BYTES],
        };
        out.image_digest.copy_from_slice(&block[4..36]);
        out.n.copy_from_slice(&block[KEY_AT..KEY_AT + RSA_BYTES]);
        out.signature
            .copy_from_slice(&block[KEY_END..KEY_END + RSA_BYTES]);
        Some(out)
    }
}

/// The signed part: everything before the last sector.
pub fn signed_len<S: ImageSource + ?Sized>(src: &S, header: &Header) -> Result<u64, ImageError> {
    if src.len() % SECTOR != 0 {
        return Err(ImageError::NotSectorAligned);
    }
    match src.len().checked_sub(SECTOR) {
        Some(signed) if signed >= header.image_len => Ok(signed),
        _ => Err(ImageError::SignatureSector),
    }
}

/// The length of the signed image at the start of an app slot (`slot` reads the whole partition, trailing bytes included): the image
/// proper rounded up to a sector, where `espsecure` puts the signature sector (with `--secure-pad-v2` the image already ends on a
/// 64 KiB boundary), plus that sector. A slot whose sector holds no valid block (an unsigned development image, a half-written
/// slot) is an error: there is no whole image to keep.
pub fn slot_len<S: ImageSource + ?Sized>(slot: &S) -> Result<u64, ImageError> {
    let header = parse_header(slot)?;
    let sector = header.image_len.next_multiple_of(SECTOR);
    let total = sector.checked_add(SECTOR).ok_or(ImageError::Truncated)?;
    if total > slot.len() {
        return Err(ImageError::SignatureSector);
    }
    let raw: [u8; SIG_BLOCK_LEN] = read_array(slot, sector)?;
    SigBlock::parse(&raw).ok_or(ImageError::NoSignature)?;
    Ok(total)
}

/// The valid signature blocks of the last sector, in order; the first invalid one ends the list (as espsecure appends them).
pub fn read_sig_blocks<S: ImageSource + ?Sized>(
    src: &S,
    header: &Header,
) -> Result<Vec<SigBlock>, ImageError> {
    let sector = signed_len(src, header)?;
    let mut blocks = Vec::new();
    for i in 0..MAX_SIG_BLOCKS {
        let raw: [u8; SIG_BLOCK_LEN] = read_array(src, sector + (i * SIG_BLOCK_LEN) as u64)?;
        match SigBlock::parse(&raw) {
            Some(block) => blocks.push(block),
            None => break,
        }
    }
    if blocks.is_empty() {
        return Err(ImageError::NoSignature);
    }
    Ok(blocks)
}

/// The reader a hash is fed from: `(offset, buffer)`, the buffer filled whole or an error.
pub type ReadAt<'a> = dyn FnMut(u64, &mut [u8]) -> Result<(), ImageError> + 'a;

/// SHA-256 of the first `len` bytes `read` gives, in 1 KiB reads (the `sha2` crate; the board's accelerator replaces it through
/// `Verifier::sha256`). Every read is a pause point: the hash of a whole image runs seconds.
pub fn sha256_software(len: u64, read: &mut ReadAt<'_>) -> Result<[u8; 32], ImageError> {
    let mut hash = Sha256::new();
    let mut buf = [0u8; 1024];
    let mut at = 0u64;
    while at < len {
        let n = buf.len().min((len - at) as usize);
        read(at, &mut buf[..n])?;
        hash.update(&buf[..n]);
        at += n as u64;
        crate::pause::point();
    }
    Ok(hash.finalize().into())
}

/// SHA-256 of everything before the last sector: the digest every block's signature covers.
pub fn signed_digest<S: ImageSource + ?Sized>(
    src: &S,
    header: &Header,
) -> Result<[u8; 32], ImageError> {
    signed_digest_with(src, header, sha256_software)
}

/// [`signed_digest`] with the caller's SHA-256 (`sha256(len, read)`).
pub fn signed_digest_with<S: ImageSource + ?Sized>(
    src: &S,
    header: &Header,
    sha256: impl FnOnce(u64, &mut ReadAt<'_>) -> Result<[u8; 32], ImageError>,
) -> Result<[u8; 32], ImageError> {
    let end = signed_len(src, header)?;
    sha256(end, &mut |at, buf| src.read_at(at, buf))
}

/// Everything the parsers read, in the check's order (a failure names the first stage that fails).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inspected {
    pub header: Header,
    pub version: Version,
    pub descriptor: Descriptor,
    pub blocks: Vec<SigBlock>,
}

pub fn inspect<S: ImageSource + ?Sized>(src: &S) -> Result<Inspected, ImageError> {
    let header = parse_header(src)?;
    let version = read_version(src, &header)?;
    let descriptor = read_descriptor(src, &header)?;
    let blocks = read_sig_blocks(src, &header)?;
    Ok(Inspected {
        header,
        version,
        descriptor,
        blocks,
    })
}

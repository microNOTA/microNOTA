// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The ustar headers of **Export everything**: an archive of `DATA.JSON` and `NOTA/R0000123.WAV` files, each a 512-byte
//! header, its bytes and zeros up to the next 512, the whole closed by two empty blocks.
//!
//! Only what the archive needs is here: regular files with a name of at most 100 bytes (**a longer
//! name is refused**, never cut or split into a prefix, so what a reader extracts is what was
//! named), a size up to 8 GiB - 1 (11 octal digits) and a modification time. No directory entries,
//! no owner names, no extended headers. The sizes are known before the first byte
//! ([`archive_len`]), so the download has a `Content-Length`.
//!
//! `header(name, size, mtime) -> Result<[u8; 512], Refused>` writes ustar (a name over 100 bytes or off
//! printable ASCII, a size over 8 GiB − 1 is refused); `padding`, `entry_len`, `archive_len` (the
//! `Content-Length` of Export everything); `export::MemoPart::total_len` is a part's bytes, for the size pass.
//!
//! The header checksum is summed with its field as spaces and written `NNNNNN\0 `.

/// The size of a header, of the unit files are padded to and of each of the two closing blocks.
pub const BLOCK: usize = 512;

/// The longest name a header holds.
pub const NAME_MAX: usize = 100;

/// The largest file a header holds: 11 octal digits.
pub const SIZE_MAX: u64 = 0o77_777_777_777;

/// Why a header was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Empty, over [`NAME_MAX`] bytes, or holding a byte outside printable ASCII.
    Name,
    /// Over [`SIZE_MAX`].
    Size,
}

/// The header of a regular file `name` of `size` bytes, modified at `mtime` (seconds since 1970;
/// 0 when the time is not known).
pub fn header(name: &str, size: u64, mtime: u64) -> Result<[u8; BLOCK], Refused> {
    if name.is_empty() || name.len() > NAME_MAX || !name.bytes().all(|b| (0x20..0x7f).contains(&b))
    {
        return Err(Refused::Name);
    }
    if size > SIZE_MAX {
        return Err(Refused::Size);
    }
    let mut block = [0u8; BLOCK];
    block[..name.len()].copy_from_slice(name.as_bytes());
    octal(&mut block[100..108], 0o644);
    octal(&mut block[108..116], 0);
    octal(&mut block[116..124], 0);
    octal(&mut block[124..136], size);
    octal(&mut block[136..148], mtime.min(SIZE_MAX));
    block[148..156].fill(b' ');
    block[156] = b'0';
    block[257..263].copy_from_slice(b"ustar\0");
    block[263..265].copy_from_slice(b"00");
    octal(&mut block[329..337], 0);
    octal(&mut block[337..345], 0);
    let sum: u32 = block.iter().map(|&b| u32::from(b)).sum();
    block[148..154].copy_from_slice(format!("{sum:06o}").as_bytes());
    block[154] = 0;
    block[155] = b' ';
    Ok(block)
}

/// `value` as zero-padded octal digits and a closing NUL, filling `field`.
fn octal(field: &mut [u8], value: u64) {
    let digits = field.len() - 1;
    let mut rest = value;
    for slot in field[..digits].iter_mut().rev() {
        *slot = b'0' + (rest & 7) as u8;
        rest >>= 3;
    }
    field[digits] = 0;
}

/// The zeros after a file of `size` bytes, up to the next block.
pub const fn padding(size: u64) -> usize {
    ((BLOCK as u64 - size % BLOCK as u64) % BLOCK as u64) as usize
}

/// The bytes one file takes in the archive: its header, its bytes and their padding.
pub const fn entry_len(size: u64) -> u64 {
    BLOCK as u64 + size + padding(size) as u64
}

/// The whole archive of files of these sizes: every entry and the two closing blocks. This is the
/// `Content-Length` of the download.
pub fn archive_len(sizes: impl IntoIterator<Item = u64>) -> u64 {
    sizes
        .into_iter()
        .map(entry_len)
        .sum::<u64>()
        .saturating_add(2 * BLOCK as u64)
}

#[cfg(test)]
mod tests;

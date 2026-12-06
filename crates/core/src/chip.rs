// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The chip's lock-down state from its eFuses: [`Fuses`] holds the raw words
//! and flags the platform reads, [`ChipState::from_fuses`] classifies them (secure boot, flash encryption with the
//! 3-bit parity rule, download mode, JTAG, the three key-digest slots and their revoke bits) into open, partial or
//! locked. Only the blocks whose purpose is a secure-boot digest carry bytes in: a key block of any other purpose
//! (the settings' HMAC key) never reaches the state or [`ChipState`]'s `Display` line.

use std::fmt;

/// This build speaks of the locked install kind (the chip lock-down) to the user: the page's account of what protects what
/// names it only with the `locked-install` feature. The chip's state is read and shown either way.
pub const LOCKED_INSTALL_OFFERED: bool = cfg!(feature = "locked-install");

/// Key blocks `KEY0` to `KEY5` of the ESP32-S3.
pub const KEY_BLOCKS: usize = 6;
/// Secure boot v2 key-digest slots (inputs §3 fact 1).
pub const DIGEST_SLOTS: usize = 3;
/// A key digest is SHA-256 over the public key's fields.
pub const DIGEST_LEN: usize = 32;
/// `esp_efuse_purpose_t` of `SECURE_BOOT_DIGEST0`; slot `n` has purpose `PURPOSE_DIGEST0 + n`.
pub const PURPOSE_DIGEST0: u8 = 9;

/// One key block as the platform read it: its purpose and, only when the purpose is a digest, the 32 bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyBlock {
    pub purpose: u8,
    pub digest: Option<[u8; DIGEST_LEN]>,
}

/// The raw eFuse values (`Default` is a blank chip).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fuses {
    pub secure_boot_en: bool,
    /// `SPI_BOOT_CRYPT_CNT`, 3 bits: an odd number of ones means flash encryption is on.
    pub spi_boot_crypt_cnt: u8,
    /// Release mode of flash encryption.
    pub dis_download_manual_encrypt: bool,
    pub dis_download_mode: bool,
    pub enable_security_download: bool,
    pub dis_usb_serial_jtag_download: bool,
    pub dis_force_download: bool,
    pub dis_pad_jtag: bool,
    pub dis_usb_jtag: bool,
    /// `SOFT_DIS_JTAG`, 3 bits: an odd number of ones disables JTAG until the HMAC key re-enables it.
    pub soft_dis_jtag: u8,
    pub key_blocks: [KeyBlock; KEY_BLOCKS],
    pub digest_revoked: [bool; DIGEST_SLOTS],
}

/// The ROM download mode, the strongest restriction first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadMode {
    Normal,
    /// Secure Download Mode: plain writes only, no read or erase.
    Secure,
    Disabled,
}

/// JTAG, the most closed state that applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Jtag {
    On,
    /// One of the two ports is off for good.
    Partial,
    /// Off until the owner's HMAC key re-enables it.
    SoftOff,
    /// Both ports off for good.
    Off,
}

/// Open, locked, or in between (a lock-down that was never finished, or a development-mode chip).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lock {
    Open,
    Partial,
    Locked,
}

/// One secure boot key-digest slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeySlot {
    /// `None`: no key block has this slot's purpose.
    pub digest: Option<[u8; DIGEST_LEN]>,
    pub revoked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChipState {
    pub secure_boot: bool,
    pub flash_encryption: bool,
    pub flash_encryption_release: bool,
    pub download: DownloadMode,
    /// The ROM download over USB-Serial-JTAG is not burned off.
    pub usb_download: bool,
    /// A restart into download mode by software is not burned off.
    pub force_download: bool,
    pub jtag: Jtag,
    pub slots: [KeySlot; DIGEST_SLOTS],
}

/// An odd number of ones in the low three bits, the encoding of both counter fields.
fn odd_ones(bits: u8) -> bool {
    (bits & 0b111).count_ones() % 2 == 1
}

impl ChipState {
    pub fn from_fuses(f: &Fuses) -> Self {
        let download = if f.dis_download_mode {
            DownloadMode::Disabled
        } else if f.enable_security_download {
            DownloadMode::Secure
        } else {
            DownloadMode::Normal
        };
        let jtag = if f.dis_pad_jtag && f.dis_usb_jtag {
            Jtag::Off
        } else if odd_ones(f.soft_dis_jtag) {
            Jtag::SoftOff
        } else if f.dis_pad_jtag || f.dis_usb_jtag {
            Jtag::Partial
        } else {
            Jtag::On
        };
        let mut slots = [KeySlot::default(); DIGEST_SLOTS];
        for (n, slot) in slots.iter_mut().enumerate() {
            let purpose = PURPOSE_DIGEST0 + n as u8;
            slot.digest = f
                .key_blocks
                .iter()
                .find(|b| b.purpose == purpose)
                .and_then(|b| b.digest);
            slot.revoked = f.digest_revoked[n];
        }
        Self {
            secure_boot: f.secure_boot_en,
            flash_encryption: odd_ones(f.spi_boot_crypt_cnt),
            flash_encryption_release: f.dis_download_manual_encrypt,
            download,
            usb_download: !f.dis_usb_serial_jtag_download,
            force_download: !f.dis_force_download,
            jtag,
            slots,
        }
    }

    /// The chip half of the lock: secure boot and flash encryption on, JTAG off for good, the download mode restricted.
    pub fn lock(&self) -> Lock {
        if self.secure_boot
            && self.flash_encryption
            && self.jtag == Jtag::Off
            && self.download != DownloadMode::Normal
        {
            Lock::Locked
        } else if !self.secure_boot
            && !self.flash_encryption
            && self.jtag == Jtag::On
            && self.download == DownloadMode::Normal
            && self.usb_download
            && self.force_download
        {
            Lock::Open
        } else {
            Lock::Partial
        }
    }

    /// The `USB FLASH` row is shown on an open device whose download path is not burned off.
    pub fn usb_flash_offered(&self) -> bool {
        self.lock() == Lock::Open
    }

    /// Slots a signature may be checked against: a digest is there and not revoked.
    pub fn trusted_digests(&self) -> impl Iterator<Item = &[u8; DIGEST_LEN]> {
        self.slots
            .iter()
            .filter(|s| !s.revoked)
            .filter_map(|s| s.digest.as_ref())
    }
}

impl fmt::Display for Lock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Lock::Open => "open",
            Lock::Partial => "partial",
            Lock::Locked => "locked",
        })
    }
}

impl fmt::Display for ChipState {
    /// The start-up log line of `dev-console` builds. Digests are public-key hashes, not secrets.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let download = match self.download {
            DownloadMode::Normal => "normal",
            DownloadMode::Secure => "secure",
            DownloadMode::Disabled => "off",
        };
        let jtag = match self.jtag {
            Jtag::On => "on",
            Jtag::Partial => "partial",
            Jtag::SoftOff => "soft-off",
            Jtag::Off => "off",
        };
        write!(
            f,
            "chip lock={} secure_boot={} flash_enc={} release={} download={download} usb_download={} force_download={} jtag={jtag}",
            self.lock(),
            u8::from(self.secure_boot),
            u8::from(self.flash_encryption),
            u8::from(self.flash_encryption_release),
            u8::from(self.usb_download),
            u8::from(self.force_download),
        )?;
        for (n, slot) in self.slots.iter().enumerate() {
            write!(f, " slot{n}=")?;
            match &slot.digest {
                None => f.write_str("none")?,
                Some(d) => d.iter().try_for_each(|b| write!(f, "{b:02x}"))?,
            }
            if slot.revoked {
                f.write_str("+revoked")?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

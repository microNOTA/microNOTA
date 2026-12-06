// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The chip's lock-down state read from the eFuses: [`read`] gathers the raw
//! values into `nota_core::chip::Fuses` and returns the classified `ChipState`; [`log_state`] is the one start-up line of
//! `dev-console` builds. Read-only: nothing here writes an eFuse. Of the key blocks only those whose purpose is a secure
//! boot digest are read (a public-key hash); the settings' HMAC key and any flash key are never touched.

use esp_idf_svc::sys;
use nota_core::chip::{
    ChipState, Fuses, KeyBlock, DIGEST_LEN, DIGEST_SLOTS, KEY_BLOCKS, PURPOSE_DIGEST0,
};

type Field = *mut *const sys::esp_efuse_desc_t;

fn bit(field: Field) -> bool {
    // SAFETY: `field` is one of the eFuse table's descriptors (a static of the efuse component), which this function
    // only reads; the call accepts a single-bit field.
    unsafe { sys::esp_efuse_read_field_bit(field) }
}

/// A field of up to eight bits (the 3-bit counters).
fn small(field: Field) -> Result<u8, sys::EspError> {
    let mut value = 0u8;
    // SAFETY: `field` is a descriptor of the efuse table; `value` is one byte, which holds the `dst_size_bits` = 8 bits
    // the call may write.
    sys::esp!(unsafe { sys::esp_efuse_read_field_blob(field, (&raw mut value).cast(), 8) })?;
    Ok(value)
}

fn key_block(index: usize) -> Result<KeyBlock, sys::EspError> {
    let block = sys::esp_efuse_block_t_EFUSE_BLK_KEY0 + index as sys::esp_efuse_block_t;
    // SAFETY: only reads the purpose field of a key block in `KEY0..KEY5`.
    let purpose = unsafe { sys::esp_efuse_get_key_purpose(block) } as u8;
    let is_digest = (PURPOSE_DIGEST0..PURPOSE_DIGEST0 + DIGEST_SLOTS as u8).contains(&purpose);
    if !is_digest {
        return Ok(KeyBlock {
            purpose,
            digest: None,
        });
    }
    let mut digest = [0u8; DIGEST_LEN];
    // SAFETY: `digest` holds the 256 bits requested; the block's purpose is a secure boot digest, which is not
    // read-protected.
    sys::esp!(unsafe {
        sys::esp_efuse_read_block(block, digest.as_mut_ptr().cast(), 0, DIGEST_LEN * 8)
    })?;
    Ok(KeyBlock {
        purpose,
        digest: Some(digest),
    })
}

/// The raw eFuse values; any read error is returned, never replaced by a guess.
fn read_fuses() -> Result<Fuses, sys::EspError> {
    // The descriptors are statics of the efuse component; only their addresses are taken here (safe), the reads
    // above carry the `// SAFETY:` comments.
    let field =
        |f: *mut [*const sys::esp_efuse_desc_t; 0]| f.cast::<*const sys::esp_efuse_desc_t>();
    let secure_boot_en = bit(field(&raw mut sys::ESP_EFUSE_SECURE_BOOT_EN));
    let dis_download_manual_encrypt =
        bit(field(&raw mut sys::ESP_EFUSE_DIS_DOWNLOAD_MANUAL_ENCRYPT));
    let dis_download_mode = bit(field(&raw mut sys::ESP_EFUSE_DIS_DOWNLOAD_MODE));
    let enable_security_download = bit(field(&raw mut sys::ESP_EFUSE_ENABLE_SECURITY_DOWNLOAD));
    let dis_usb_serial_jtag_download = bit(field(
        &raw mut sys::ESP_EFUSE_DIS_USB_SERIAL_JTAG_DOWNLOAD_MODE,
    ));
    let dis_force_download = bit(field(&raw mut sys::ESP_EFUSE_DIS_FORCE_DOWNLOAD));
    let dis_pad_jtag = bit(field(&raw mut sys::ESP_EFUSE_DIS_PAD_JTAG));
    let dis_usb_jtag = bit(field(&raw mut sys::ESP_EFUSE_DIS_USB_JTAG));
    let spi_boot_crypt_cnt = small(field(&raw mut sys::ESP_EFUSE_SPI_BOOT_CRYPT_CNT))?;
    let soft_dis_jtag = small(field(&raw mut sys::ESP_EFUSE_SOFT_DIS_JTAG))?;
    let mut key_blocks = [KeyBlock::default(); KEY_BLOCKS];
    for (index, slot) in key_blocks.iter_mut().enumerate() {
        *slot = key_block(index)?;
    }
    let mut digest_revoked = [false; DIGEST_SLOTS];
    for (n, revoked) in digest_revoked.iter_mut().enumerate() {
        // SAFETY: only reads the revoke bit of digest `n`, in range `0..3`.
        *revoked = unsafe { sys::esp_efuse_get_digest_revoke(n as u32) };
    }
    Ok(Fuses {
        secure_boot_en,
        spi_boot_crypt_cnt,
        dis_download_manual_encrypt,
        dis_download_mode,
        enable_security_download,
        dis_usb_serial_jtag_download,
        dis_force_download,
        dis_pad_jtag,
        dis_usb_jtag,
        soft_dis_jtag,
        key_blocks,
        digest_revoked,
    })
}

/// Reads the eFuses and classifies them. A few microseconds of register reads; safe to call from any thread.
pub fn read() -> Result<ChipState, sys::EspError> {
    read_fuses().map(|f| ChipState::from_fuses(&f))
}

/// Logs the state once as one `info` line, or the error. The firmware calls it at start in `dev-console` builds only
/// (a board run reads the line).
pub fn log_state() {
    match read() {
        Ok(state) => log::info!("{state}"),
        Err(e) => log::warn!("chip: eFuses unreadable: {e}"),
    }
}

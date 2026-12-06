// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! microSD card on SDMMC slot 1: 1-bit bus at 20 MHz, FAT through the VFS.
//!
//! Mounting never formats: `format_if_mount_failed` is false and no format API is called.

use std::ffi::{CStr, CString};
use std::io;

use esp_idf_svc::sys::{self, EspError};
use nota_core::cardcrypt::{CardSecret, Refusal};
use nota_storage::{Card, CardError};

use crate::cryptdisk::{self, CryptError, Mounted};

/// VFS path the card is mounted at.
pub const MOUNT_POINT: &str = "/sdcard";

const PIN_CLK: i32 = 39;
const PIN_CMD: i32 = 41;
const PIN_D0: i32 = 40;
/// Open files at once: a capture or a playback, `K_WEB_WORKERS` web readers, the `tx` reader and a
/// spare (3 were too few: one web reader next to a capture exhausted
/// them). Kept at 5 when the workers went from 3 to 2.
pub(crate) const MAX_FILES: i32 = 5;
const _: () = assert!(MAX_FILES as usize >= nota_core::params::K_WEB_WORKERS + 3);

// `BIT(n)` macros of `sd_protocol_types.h`, which bindgen cannot evaluate.
const HOST_FLAG_1BIT: u32 = 1 << 0;
const HOST_FLAG_4BIT: u32 = 1 << 1;
const HOST_FLAG_8BIT: u32 = 1 << 2;
const HOST_FLAG_DDR: u32 = 1 << 4;
const HOST_FLAG_DEINIT_ARG: u32 = 1 << 5;

/// What the card says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardInfo {
    pub name: String,
    pub manufacturer_id: i32,
    pub oem_id: i32,
    pub capacity_bytes: u64,
    pub sector_size: u32,
    /// Card's own limit and the clock the host actually runs, in kHz.
    pub max_freq_khz: u32,
    pub real_freq_khz: i32,
    pub high_capacity: bool,
}

/// A mounted card. Dropping it unmounts the file system and releases the host.
pub struct SdCard {
    card: *mut sys::sdmmc_card_t,
}

// SAFETY: the pointer is owned by this value alone and is only passed to ESP-IDF calls that take
// the card handle; the handle is not tied to the thread that created it.
unsafe impl Send for SdCard {}

pub(crate) fn host_config() -> sys::sdmmc_host_t {
    let mut host = sys::sdmmc_host_t {
        flags: HOST_FLAG_8BIT
            | HOST_FLAG_4BIT
            | HOST_FLAG_1BIT
            | HOST_FLAG_DDR
            | HOST_FLAG_DEINIT_ARG,
        slot: sys::SDMMC_HOST_SLOT_1 as i32,
        max_freq_khz: 20_000,
        io_voltage: 3.3,
        driver_strength: sys::sdmmc_driver_strength_t_SDMMC_DRIVER_STRENGTH_B,
        current_limit: sys::sdmmc_current_limit_t_SDMMC_CURRENT_LIMIT_200MA,
        init: Some(sys::sdmmc_host_init),
        set_bus_width: Some(sys::sdmmc_host_set_bus_width),
        get_bus_width: Some(sys::sdmmc_host_get_slot_width),
        set_bus_ddr_mode: Some(sys::sdmmc_host_set_bus_ddr_mode),
        set_card_clk: Some(sys::sdmmc_host_set_card_clk),
        set_cclk_always_on: Some(sys::sdmmc_host_set_cclk_always_on),
        do_transaction: Some(sys::sdmmc_host_do_transaction),
        io_int_enable: Some(sys::sdmmc_host_io_int_enable),
        io_int_wait: Some(sys::sdmmc_host_io_int_wait),
        command_timeout_ms: 0,
        get_real_freq: Some(sys::sdmmc_host_get_real_freq),
        input_delay_phase: sys::sdmmc_delay_phase_t_SDMMC_DELAY_PHASE_0,
        set_input_delay: Some(sys::sdmmc_host_set_input_delay),
        unaligned_multi_block_rw_max_chunk_size: 16,
        check_buffer_alignment: Some(sys::sdmmc_host_check_buffer_alignment),
        is_slot_set_to_uhs1: Some(sys::sdmmc_host_is_slot_set_to_uhs1),
        ..Default::default()
    };
    host.__bindgen_anon_1.deinit_p = Some(sys::sdmmc_host_deinit_slot);
    host
}

pub(crate) fn slot_config() -> sys::sdmmc_slot_config_t {
    let no_pin = sys::gpio_num_t_GPIO_NUM_NC;
    let mut slot = sys::sdmmc_slot_config_t {
        clk: PIN_CLK,
        cmd: PIN_CMD,
        d0: PIN_D0,
        d1: no_pin,
        d2: no_pin,
        d3: no_pin,
        d4: no_pin,
        d5: no_pin,
        d6: no_pin,
        d7: no_pin,
        width: 1,
        flags: 0,
        ..Default::default()
    };
    slot.__bindgen_anon_1.cd = no_pin;
    slot.__bindgen_anon_2.wp = no_pin;
    slot
}

impl SdCard {
    /// Initializes the host, the card and the FAT file system at [`MOUNT_POINT`].
    pub fn mount() -> Result<SdCard, EspError> {
        let host = host_config();
        let slot = slot_config();
        let mount = sys::esp_vfs_fat_mount_config_t {
            format_if_mount_failed: false,
            max_files: MAX_FILES,
            allocation_unit_size: 0,
            disk_status_check_enable: false,
            use_one_fat: false,
        };
        let mut card: *mut sys::sdmmc_card_t = core::ptr::null_mut();
        let path = c"/sdcard";
        // SAFETY: all pointers refer to live local values; `slot` is the SDMMC slot structure
        // this function expects (passed as `void *`); `card` receives the handle on success.
        sys::esp!(unsafe {
            sys::esp_vfs_fat_sdmmc_mount(
                path.as_ptr(),
                &host,
                (&slot as *const sys::sdmmc_slot_config_t).cast(),
                &mount,
                &mut card,
            )
        })?;
        Ok(SdCard { card })
    }

    pub fn info(&self) -> CardInfo {
        // SAFETY: `card` was returned by a successful mount and stays valid until `drop`.
        info_of(unsafe { &*self.card })
    }

    /// Cheap health check (CMD13): fails when the card is gone.
    pub fn probe(&self) -> Result<(), EspError> {
        // SAFETY: `card` is valid until `drop`; the call only talks to the card.
        sys::esp!(unsafe { sys::sdmmc_get_status(self.card) })
    }

    /// `(total, free)` bytes of the file system (`esp_vfs_fat_info`).
    pub fn fat_usage(&self) -> Result<(u64, u64), EspError> {
        mount_usage()
    }
}

/// What an initialised card says about itself (also for `cryptdisk`, whose card has no FAT mount).
pub(crate) fn info_of(card: &sys::sdmmc_card_t) -> CardInfo {
    // SAFETY: both union members describe the same bytes; the decoded `cid` is what the
    // card driver stored after initialization.
    let cid = unsafe { card.__bindgen_anon_1.cid };
    // `c_char` is `u8` on this target but `i8` elsewhere.
    #[allow(clippy::unnecessary_cast)]
    let name: Vec<u8> = cid.name.iter().map(|&c| c as u8).collect();
    let sector_size = card.csd.sector_size.max(0) as u64;
    CardInfo {
        name: String::from_utf8_lossy(&name)
            .trim_end_matches('\0')
            .trim()
            .to_string(),
        manufacturer_id: cid.mfg_id,
        oem_id: cid.oem_id,
        capacity_bytes: card.csd.capacity.max(0) as u64 * sector_size,
        sector_size: sector_size as u32,
        max_freq_khz: card.max_freq_khz,
        real_freq_khz: card.real_freq_khz,
        high_capacity: card.ocr & (1 << 30) != 0,
    }
}

/// `(total, free)` bytes of the file system at the mount point, without a card handle: for a
/// thread that only has the files (the `stream` thread re-reads the free space at checkpoints).
/// Fails when nothing is mounted.
pub fn mount_usage() -> Result<(u64, u64), EspError> {
    let (mut total, mut free) = (0u64, 0u64);
    // SAFETY: the path is a NUL-terminated literal and both out-pointers are valid.
    sys::esp!(unsafe { sys::esp_vfs_fat_info(c"/sdcard".as_ptr(), &mut total, &mut free) })?;
    Ok((total, free))
}

impl Drop for SdCard {
    fn drop(&mut self) {
        // SAFETY: `card` is the handle returned by the mount of this same value, passed once.
        // A failing unmount cannot be handled here; the next mount reports the problem.
        let _ = unsafe { sys::esp_vfs_fat_sdcard_unmount(c"/sdcard".as_ptr(), self.card) };
    }
}

/// The card as the storage layer sees it ([`Card`].6): can be mounted, unmounted and
/// mounted again, never formats by itself (`format_if_mount_failed` is false; the on/off job is `cryptdisk`'s and the store
/// thread's). The files are reached through [`crate::fatvfs::FatVfs`].
///
/// With a card key (encryption on) the mount is [`cryptdisk::mount`], which reads sector 0 and picks the driver; without
/// one it is IDF's plain mount directly, so the usual wake initialises the card once. A card the device refuses (another key,
/// a plain card while encryption is on, neither a header nor FAT) stays untouched and says why in [`PlatformCard::take_refusal`].
pub struct PlatformCard {
    mounted: Option<Mounted>,
    last_error: Option<EspError>,
    refusal: Option<Refusal>,
    key: Option<CardSecret>,
    allow_plain: bool,
}

impl Default for PlatformCard {
    fn default() -> Self {
        PlatformCard {
            mounted: None,
            last_error: None,
            refusal: None,
            key: None,
            allow_plain: true,
        }
    }
}

impl PlatformCard {
    pub fn new() -> PlatformCard {
        PlatformCard::default()
    }

    /// The card key of the settings (`None`: encryption is off) and whether a plain card may be mounted. Takes effect at the next
    /// mount; a card that is mounted stays as it is.
    pub fn set_keys(&mut self, key: Option<CardSecret>, allow_plain: bool) {
        self.key = key;
        self.allow_plain = allow_plain;
    }

    pub fn is_mounted(&self) -> bool {
        self.mounted.is_some()
    }

    pub fn info(&self) -> Option<CardInfo> {
        self.mounted.as_ref().map(Mounted::info)
    }

    /// The ESP-IDF error behind the last failed `mount` (for the log; the trait only says why).
    pub fn last_error(&self) -> Option<EspError> {
        self.last_error
    }

    /// Why the last `mount` refused a card that answered, once: the card was read and is not the device's to mount.
    pub fn take_refusal(&mut self) -> Option<Refusal> {
        self.refusal.take()
    }

    /// Whether the mounted card is the encrypted kind.
    pub fn is_encrypted(&self) -> bool {
        self.mounted.as_ref().is_some_and(Mounted::is_encrypted)
    }

    /// Takes a card the caller mounted itself (the on/off job leaves the new volume mounted).
    pub fn adopt(&mut self, mounted: Mounted) {
        self.mounted = Some(mounted);
        self.last_error = None;
        self.refusal = None;
    }

    /// Mounts by the keys: the plain driver directly without a key, [`cryptdisk::mount`] with one.
    fn mount_by_keys(&mut self) -> Result<Mounted, CardError> {
        let failed = match &self.key {
            None => match SdCard::mount() {
                Ok(card) => return Ok(Mounted::Plain(card)),
                Err(e) => CryptError::Card(e),
            },
            Some(key) => match cryptdisk::mount(Some(key), self.allow_plain) {
                Ok(mounted) => return Ok(mounted),
                Err(e) => e,
            },
        };
        let kind = match failed {
            CryptError::Refused(reason) => {
                self.refusal = Some(reason);
                CardError::Unreadable
            }
            CryptError::Card(e) => {
                self.last_error = Some(e);
                let kind = card_error(&e);
                if kind == CardError::Unreadable {
                    // a card answered but IDF found no FAT: its sector 0 says what it is
                    self.refusal =
                        Some(cryptdisk::refusal_without_key().unwrap_or(Refusal::Unreadable));
                }
                kind
            }
            other => {
                log::warn!("card mount: {other}");
                CardError::Io
            }
        };
        Err(kind)
    }
}

/// No answer from the card is a timeout; a card that answers but holds no FAT file system makes
/// the VFS mount return `ESP_FAIL`.
fn card_error(e: &EspError) -> CardError {
    match e.code() {
        sys::ESP_ERR_TIMEOUT | sys::ESP_ERR_NOT_FOUND => CardError::NoCard,
        sys::ESP_FAIL => CardError::Unreadable,
        _ => CardError::Io,
    }
}

impl Card for PlatformCard {
    fn mount(&mut self) -> Result<(), CardError> {
        if self.mounted.is_some() {
            return Ok(());
        }
        self.refusal = None;
        match self.mount_by_keys() {
            Ok(mounted) => {
                self.mounted = Some(mounted);
                self.last_error = None;
                Ok(())
            }
            Err(kind) => Err(kind),
        }
    }

    fn unmount(&mut self) {
        self.mounted = None;
    }

    fn probe(&mut self) -> bool {
        match &self.mounted {
            Some(Mounted::Plain(card)) => card.probe().is_ok(),
            Some(Mounted::Encrypted(card)) => card.probe().is_ok(),
            None => false,
        }
    }

    fn free_bytes(&mut self) -> Result<u64, CardError> {
        if self.mounted.is_none() {
            return Err(CardError::NoCard);
        }
        mount_usage().map(|(_, free)| free).map_err(|e| {
            log::warn!("free space query failed: {e}");
            CardError::Io
        })
    }
}

/// Sets the modification time of `path` with `utime`. `unix_secs` is a UTC instant; the FAT layer
/// stores local time using the process time zone.
pub fn set_modified(path: &str, unix_secs: i64) -> io::Result<()> {
    let c_path = CString::new(path).map_err(|_| io::ErrorKind::InvalidInput)?;
    let times = sys::utimbuf {
        actime: unix_secs as sys::time_t,
        modtime: unix_secs as sys::time_t,
    };
    // SAFETY: `c_path` is NUL-terminated and `times` is a valid `utimbuf`; both outlive the call.
    let rc = unsafe { sys::utime(c_path.as_ptr(), &times) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Sets the process time zone from a POSIX rule string (`setenv("TZ")` + `tzset`).
pub fn set_timezone(rule: &str) -> io::Result<()> {
    let value = CString::new(rule).map_err(|_| io::ErrorKind::InvalidInput)?;
    let name: &CStr = c"TZ";
    // SAFETY: both strings are NUL-terminated and live for the call; `setenv` copies them.
    let rc = unsafe { sys::setenv(name.as_ptr(), value.as_ptr(), 1) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `tzset` only re-reads the `TZ` variable set above.
    unsafe { sys::tzset() };
    Ok(())
}

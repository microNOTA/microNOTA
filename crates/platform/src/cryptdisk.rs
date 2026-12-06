// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The encrypted card as a FatFs drive the card is initialised
//! without a FAT mount, sector 0 is read and `nota_core::cardcrypt::pick` chooses the driver, and an encrypted volume is
//! registered with `ff_diskio_register` so that every sector FatFs reads or writes goes through AES-128-XTS on the accelerator's
//! DMA (a run of up to 8 sectors per call, a 4 KiB internal buffer and a second one for the DMA identities). A plain card is
//! mounted by [`crate::sdcard::SdCard`], unchanged. Recording, playback and the library sit above FAT and see no difference.
//!
//! FatFs's write order and `sync` are kept: a call writes its sectors in order and returns after the card has taken them (the
//! layer holds no cache, so `CTRL_SYNC` has nothing to flush). One mutex serialises every use of the card; the volume's sector
//! access ([`volume_read`], [`volume_write`], [`volume_sectors`]) is also what the USB drive's MSC callbacks call.
//!
//! The portable rules (the mapping, the choice, the erase pieces, the cipher's arithmetic and its known answer) are
//! `nota_core::cardcrypt` and are tested on the host; this file is the chip's side and is verified on the board only.

use std::cell::UnsafeCell;
use std::ffi::{c_int, c_uint, c_void, CStr, CString};
use std::fmt;
use std::sync::Mutex;

use esp_idf_svc::sys::{self, EspError};
use nota_core::cardcrypt::{
    classify, erase_pieces, known_answer, pick, BulkPort, CardClass, CardKeys, CardSecret,
    DmaError, DmaXts, Header, Layout, LayoutError, Picked, PortError, Refusal, Step,
    CLUSTER_SECTORS, RUN_BYTES, RUN_SECTORS, SECTOR_SIZE,
};

use crate::memory::InternalBuffer;
use crate::sdcard::{self, CardInfo, SdCard, MOUNT_POINT};

const SECTOR: usize = SECTOR_SIZE;
const BLOCK: usize = 16;
/// `f_mkfs`'s cluster in bytes, and the allocation unit of IDF's plain format.
const CLUSTER_BYTES: u32 = CLUSTER_SECTORS * SECTOR as u32;
/// `f_mkfs`'s work buffer.
const MKFS_WORK: usize = 32 * 1024;
const ESP_AES_ENCRYPT: c_int = 1;
const ESP_AES_DECRYPT: c_int = 0;
const STA_NOINIT: sys::DSTATUS = 0x01;

/// `esp_aes_context` of `aes/esp_aes.h` (IDF 6.0.3).
#[repr(C)]
struct AesCtx {
    key_bytes: u8,
    key_in_hardware: u8,
    key: [u8; 32],
}

// IDF's AES port (`components/mbedtls/port/aes`, built into the image with `CONFIG_MBEDTLS_HARDWARE_AES`); not in
// esp-idf-sys's bindings.
unsafe extern "C" {
    fn esp_aes_init(ctx: *mut AesCtx);
    fn esp_aes_free(ctx: *mut AesCtx);
    fn esp_aes_setkey(ctx: *mut AesCtx, key: *const u8, keybits: c_uint) -> c_int;
    fn esp_aes_crypt_ecb(ctx: *mut AesCtx, mode: c_int, input: *const u8, output: *mut u8)
        -> c_int;
    fn esp_aes_crypt_cbc(
        ctx: *mut AesCtx,
        mode: c_int,
        length: usize,
        iv: *mut u8,
        input: *const u8,
        output: *mut u8,
    ) -> c_int;
    fn esp_aes_crypt_cfb128(
        ctx: *mut AesCtx,
        mode: c_int,
        length: usize,
        iv_off: *mut usize,
        iv: *mut u8,
        input: *const u8,
        output: *mut u8,
    ) -> c_int;
}

/// Why a card operation failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CryptError {
    /// No card is open (or the layer's lock is poisoned).
    NoCard,
    /// A card is open already.
    Busy,
    /// The sectors are outside the volume, or not whole sectors.
    Range,
    /// No volume is mapped yet.
    NoMapping,
    /// The card or the host refused.
    Card(EspError),
    /// The accelerator refused a run.
    Aes(DmaError),
    /// The accelerator's known answer came out wrong: nothing is mounted or written through it.
    SelfTest,
    /// No internal RAM for the buffers.
    Memory(EspError),
    /// The card cannot carry the volume.
    Layout(LayoutError),
    /// The card is not ours to mount (it is not touched).
    Refused(Refusal),
    /// A FatFs call failed, with its `FRESULT`.
    Fat(&'static str, i32),
    /// The VFS registration failed.
    Vfs(EspError),
}

impl fmt::Display for CryptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CryptError::NoCard => f.write_str("no card is open"),
            CryptError::Busy => f.write_str("a card is open already"),
            CryptError::Range => f.write_str("sectors outside the volume"),
            CryptError::NoMapping => f.write_str("no volume is mapped"),
            CryptError::Card(e) => write!(f, "card: {e}"),
            CryptError::Aes(e) => write!(f, "aes: {e:?}"),
            CryptError::SelfTest => f.write_str("the AES known answer failed"),
            CryptError::Memory(e) => write!(f, "buffers: {e}"),
            CryptError::Layout(e) => write!(f, "layout: {e:?}"),
            CryptError::Refused(r) => write!(f, "card refused: {r:?}"),
            CryptError::Fat(what, code) => write!(f, "{what}: FRESULT {code}"),
            CryptError::Vfs(e) => write!(f, "vfs: {e}"),
        }
    }
}

impl std::error::Error for CryptError {}

// --- the chip's AES ----------------------------------------------------------------------------------------------------

/// One `esp_aes_context` with its key.
struct EspBulk(Box<UnsafeCell<AesCtx>>);

impl EspBulk {
    fn ptr(&self) -> *mut AesCtx {
        self.0.get()
    }
}

fn port(code: c_int) -> Result<(), PortError> {
    if code == 0 {
        Ok(())
    } else {
        Err(PortError(code))
    }
}

impl BulkPort for EspBulk {
    fn new(key: &[u8; 16]) -> Self {
        let ctx = Box::new(UnsafeCell::new(AesCtx {
            key_bytes: 0,
            key_in_hardware: 0,
            key: [0; 32],
        }));
        // SAFETY: `ctx` is a live, exclusively owned context of the C layout; a 128-bit key never fails `setkey` (its only
        // error is an invalid length).
        unsafe {
            esp_aes_init(ctx.get());
            esp_aes_setkey(ctx.get(), key.as_ptr(), 128);
        }
        EspBulk(ctx)
    }

    fn encrypt_block(&self, block: &mut [u8; 16]) -> Result<(), PortError> {
        let input = *block;
        // SAFETY: the context is initialised and keyed; input and output are 16-byte buffers; the layer's mutex lets one
        // thread use a cipher at a time.
        port(unsafe {
            esp_aes_crypt_ecb(
                self.ptr(),
                ESP_AES_ENCRYPT,
                input.as_ptr(),
                block.as_mut_ptr(),
            )
        })
    }

    fn cfb128_decrypt(
        &self,
        iv: &[u8; 16],
        input: &[u8],
        output: &mut [u8],
    ) -> Result<(), PortError> {
        if input.len() != output.len() || input.len() % BLOCK != 0 {
            return Err(PortError(-1));
        }
        let mut iv = *iv;
        let mut offset = 0usize;
        // SAFETY: a keyed context; `input` and `output` are distinct buffers of the same length (checked), `iv` and `offset`
        // are locals the call updates.
        port(unsafe {
            esp_aes_crypt_cfb128(
                self.ptr(),
                ESP_AES_DECRYPT,
                input.len(),
                &mut offset,
                iv.as_mut_ptr(),
                input.as_ptr(),
                output.as_mut_ptr(),
            )
        })
    }

    fn cbc_decrypt(&self, iv: &[u8; 16], input: &[u8], output: &mut [u8]) -> Result<(), PortError> {
        if input.len() != output.len() || input.len() % BLOCK != 0 {
            return Err(PortError(-1));
        }
        let mut iv = *iv;
        // SAFETY: as in `cfb128_decrypt`.
        port(unsafe {
            esp_aes_crypt_cbc(
                self.ptr(),
                ESP_AES_DECRYPT,
                input.len(),
                iv.as_mut_ptr(),
                input.as_ptr(),
                output.as_mut_ptr(),
            )
        })
    }
}

impl Drop for EspBulk {
    fn drop(&mut self) {
        // SAFETY: initialised in `new`, freed once (`esp_aes_free` zeroes the key).
        unsafe { esp_aes_free(self.ptr()) };
    }
}

/// The card's sector cipher: the keys on the accelerator and the DMA scratch buffer.
struct Cipher {
    xts: DmaXts<EspBulk>,
    scratch: InternalBuffer,
}

impl Cipher {
    /// Checks the accelerator against the known answer (using `data`, a run's buffer) before it gets the card's keys.
    fn new(keys: &CardKeys, data: &mut [u8]) -> Result<Cipher, CryptError> {
        let mut scratch = InternalBuffer::new(RUN_BYTES + BLOCK).map_err(CryptError::Memory)?;
        if !known_answer::<EspBulk>(data, &mut scratch) {
            return Err(CryptError::SelfTest);
        }
        Ok(Cipher {
            xts: DmaXts::new(keys),
            scratch,
        })
    }

    fn apply(&mut self, encrypt: bool, first: u32, data: &mut [u8]) -> Result<(), CryptError> {
        let first = u64::from(first);
        if encrypt {
            self.xts.encrypt_run(first, data, &mut self.scratch)
        } else {
            self.xts.decrypt_run(first, data, &mut self.scratch)
        }
        .map_err(CryptError::Aes)
    }
}

// --- the layer ---------------------------------------------------------------------------------------------------------

/// An `ESP_PM_APB_FREQ_MAX` lock (the CPU at 80 MHz, as during a recording, whose I2S driver holds the same lock): created
/// once, held only while a read or a write runs.
struct ApbLock(sys::esp_pm_lock_handle_t);

impl ApbLock {
    fn create(name: &'static CStr) -> Result<ApbLock, EspError> {
        let mut handle: sys::esp_pm_lock_handle_t = core::ptr::null_mut();
        // SAFETY: the name is a static C string, `handle` receives the lock.
        sys::esp!(unsafe {
            sys::esp_pm_lock_create(
                sys::esp_pm_lock_type_t_ESP_PM_APB_FREQ_MAX,
                0,
                name.as_ptr(),
                &mut handle,
            )
        })?;
        Ok(ApbLock(handle))
    }

    /// Holds the lock until the guard drops. The guard names the handle, not the lock, so the state's other fields stay
    /// usable meanwhile; it must not outlive the [`ApbLock`] (every guard lives inside one method of the state that owns it).
    fn hold(&self) -> Held {
        // SAFETY: the handle was created in `create` and lives as long as `self`.
        let acquired = unsafe { sys::esp_pm_lock_acquire(self.0) } == sys::ESP_OK;
        Held {
            handle: self.0,
            acquired,
        }
    }
}

impl Drop for ApbLock {
    fn drop(&mut self) {
        // SAFETY: created in `create`, deleted once; no guard outlives the state that owns the lock.
        unsafe {
            let _ = sys::esp_pm_lock_delete(self.0);
        }
    }
}

struct Held {
    handle: sys::esp_pm_lock_handle_t,
    acquired: bool,
}

impl Drop for Held {
    fn drop(&mut self) {
        if self.acquired {
            // SAFETY: acquired in `hold` and released once, while the lock still exists. A failure leaves the clock up
            // until the next release.
            unsafe {
                let _ = sys::esp_pm_lock_release(self.handle);
            }
        }
    }
}

/// The volume FatFs and the drive see.
enum Map {
    /// The whole card, no cipher (the USB drive over a plain card).
    Plain { sectors: u32 },
    /// From the header's `data_lba`, every sector through XTS.
    Encrypted { layout: Layout, cipher: Cipher },
}

impl Map {
    fn volume_sectors(&self) -> u32 {
        match self {
            Map::Plain { sectors } => *sectors,
            Map::Encrypted { layout, .. } => layout.volume_sectors(),
        }
    }

    /// The card sector of volume sector `first` for `count` sectors.
    fn lba(&self, first: u32, count: u32) -> Result<u32, CryptError> {
        match self {
            Map::Plain { sectors } => {
                let end = first.checked_add(count).ok_or(CryptError::Range)?;
                if count == 0 || end > *sectors {
                    return Err(CryptError::Range);
                }
                Ok(first)
            }
            Map::Encrypted { layout, .. } => layout.card_lba(first, count).ok_or(CryptError::Range),
        }
    }
}

/// Bytes and time of one direction since the last [`take_stats`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Flow {
    pub bytes: u64,
    pub calls: u32,
    pub errors: u32,
    pub card_us: u64,
    pub cipher_us: u64,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    pub read: Flow,
    pub write: Flow,
}

struct State {
    card: Box<sys::sdmmc_card_t>,
    sectors: u32,
    map: Option<Map>,
    buf: InternalBuffer,
    stats: Stats,
    apb: ApbLock,
}

// SAFETY: the card structure, the cipher, the buffers and the PM lock are owned by this value; the C calls that get pointers
// to them keep none after they return, and the static mutex serialises every use.
unsafe impl Send for State {}

static LAYER: Mutex<Option<State>> = Mutex::new(None);

fn with_state<T>(f: impl FnOnce(&mut State) -> Result<T, CryptError>) -> Result<T, CryptError> {
    let mut guard = LAYER.lock().map_err(|_| CryptError::NoCard)?;
    let state = guard.as_mut().ok_or(CryptError::NoCard)?;
    f(state)
}

fn now_us() -> i64 {
    // SAFETY: reads the running timer; callable from tasks and interrupts.
    unsafe { sys::esp_timer_get_time() }
}

impl State {
    fn read_sectors(&mut self, lba: u32, out: &mut [u8]) -> Result<(), CryptError> {
        // SAFETY: the card is initialised; the buffer holds at least `out.len()` bytes (a run at most).
        sys::esp!(unsafe {
            sys::sdmmc_read_sectors(
                &mut *self.card,
                self.buf.as_mut_ptr().cast(),
                lba as usize,
                out.len() / SECTOR,
            )
        })
        .map_err(CryptError::Card)?;
        out.copy_from_slice(&self.buf[..out.len()]);
        Ok(())
    }

    fn write_sectors(&mut self, lba: u32, data: &[u8]) -> Result<(), CryptError> {
        self.buf[..data.len()].copy_from_slice(data);
        // SAFETY: as in `read_sectors`.
        sys::esp!(unsafe {
            sys::sdmmc_write_sectors(
                &mut *self.card,
                self.buf.as_ptr().cast(),
                lba as usize,
                data.len() / SECTOR,
            )
        })
        .map_err(CryptError::Card)
    }

    /// Reads or writes the card sectors of the card itself, with no mapping and no cipher (the header area).
    fn raw_read(&mut self, lba: u32, out: &mut [u8]) -> Result<(), CryptError> {
        for (i, chunk) in out.chunks_mut(RUN_BYTES).enumerate() {
            self.read_sectors(lba + (i * RUN_SECTORS) as u32, chunk)?;
        }
        Ok(())
    }

    fn raw_write(&mut self, lba: u32, data: &[u8]) -> Result<(), CryptError> {
        for (i, chunk) in data.chunks(RUN_BYTES).enumerate() {
            self.write_sectors(lba + (i * RUN_SECTORS) as u32, chunk)?;
        }
        Ok(())
    }

    fn check_transfer(&self, sector: u32, len: usize) -> Result<u32, CryptError> {
        let map = self.map.as_ref().ok_or(CryptError::NoMapping)?;
        let count = u32::try_from(len / SECTOR).map_err(|_| CryptError::Range)?;
        let end = sector.checked_add(count).ok_or(CryptError::Range)?;
        if len % SECTOR != 0 || end > map.volume_sectors() {
            return Err(CryptError::Range);
        }
        Ok(count)
    }

    fn volume_read(&mut self, sector: u32, out: &mut [u8]) -> Result<(), CryptError> {
        if self.check_transfer(sector, out.len())? == 0 {
            return Ok(());
        }
        let _apb = self.apb.hold();
        let (mut card_us, mut cipher_us) = (0u64, 0u64);
        let result = (|| {
            for (i, chunk) in out.chunks_mut(RUN_BYTES).enumerate() {
                let first = sector + (i * RUN_SECTORS) as u32;
                let n = (chunk.len() / SECTOR) as u32;
                let lba = self
                    .map
                    .as_ref()
                    .ok_or(CryptError::NoMapping)?
                    .lba(first, n)?;
                let t0 = now_us();
                self.read_sectors(lba, chunk)?;
                let t1 = now_us();
                card_us += (t1 - t0) as u64;
                if let Some(Map::Encrypted { cipher, .. }) = self.map.as_mut() {
                    cipher.apply(false, first, chunk)?;
                    cipher_us += (now_us() - t1) as u64;
                }
            }
            Ok(())
        })();
        let flow = &mut self.stats.read;
        flow.calls += 1;
        flow.card_us += card_us;
        flow.cipher_us += cipher_us;
        match result {
            Ok(()) => flow.bytes += out.len() as u64,
            Err(_) => flow.errors += 1,
        }
        result
    }

    fn volume_write(&mut self, sector: u32, data: &[u8]) -> Result<(), CryptError> {
        if self.check_transfer(sector, data.len())? == 0 {
            return Ok(());
        }
        let _apb = self.apb.hold();
        let (mut card_us, mut cipher_us) = (0u64, 0u64);
        let result = (|| {
            for (i, chunk) in data.chunks(RUN_BYTES).enumerate() {
                let first = sector + (i * RUN_SECTORS) as u32;
                let n = (chunk.len() / SECTOR) as u32;
                let lba = self
                    .map
                    .as_ref()
                    .ok_or(CryptError::NoMapping)?
                    .lba(first, n)?;
                let t0 = now_us();
                self.buf[..chunk.len()].copy_from_slice(chunk);
                if let Some(Map::Encrypted { cipher, .. }) = self.map.as_mut() {
                    cipher.apply(true, first, &mut self.buf[..chunk.len()])?;
                }
                let t1 = now_us();
                cipher_us += (t1 - t0) as u64;
                // SAFETY: the card is initialised; the layer's buffer holds the run, already encrypted.
                sys::esp!(unsafe {
                    sys::sdmmc_write_sectors(
                        &mut *self.card,
                        self.buf.as_ptr().cast(),
                        lba as usize,
                        chunk.len() / SECTOR,
                    )
                })
                .map_err(CryptError::Card)?;
                card_us += (now_us() - t1) as u64;
            }
            Ok(())
        })();
        let flow = &mut self.stats.write;
        flow.calls += 1;
        flow.card_us += card_us;
        flow.cipher_us += cipher_us;
        match result {
            Ok(()) => flow.bytes += data.len() as u64,
            Err(_) => flow.errors += 1,
        }
        result
    }
}

/// The volume's sectors as the FatFs drive and the USB drive see them: whole sectors from volume sector `sector`, decrypted.
pub fn volume_read(sector: u32, out: &mut [u8]) -> Result<(), CryptError> {
    with_state(|s| s.volume_read(sector, out))
}

/// Writes whole sectors from volume sector `sector`, encrypted.
pub fn volume_write(sector: u32, data: &[u8]) -> Result<(), CryptError> {
    with_state(|s| s.volume_write(sector, data))
}

/// The sectors of the mapped volume, 0 without a mapping.
pub fn volume_sectors() -> u32 {
    with_state(|s| Ok(s.map.as_ref().map_or(0, Map::volume_sectors))).unwrap_or(0)
}

/// The counters since the last call.
pub fn take_stats() -> Stats {
    with_state(|s| Ok(core::mem::take(&mut s.stats))).unwrap_or_default()
}

// --- FatFs over the layer ----------------------------------------------------------------------------------------------

fn status() -> sys::DSTATUS {
    if volume_sectors() > 0 {
        0
    } else {
        STA_NOINIT
    }
}

unsafe extern "C" fn disk_init(_pdrv: u8) -> sys::DSTATUS {
    status()
}

unsafe extern "C" fn disk_status(_pdrv: u8) -> sys::DSTATUS {
    status()
}

unsafe extern "C" fn disk_read(
    _pdrv: u8,
    buff: *mut u8,
    sector: u32,
    count: c_uint,
) -> sys::DRESULT {
    // SAFETY: FatFs passes a buffer of `count` sectors.
    let out = unsafe { core::slice::from_raw_parts_mut(buff, count as usize * SECTOR) };
    match volume_read(sector, out) {
        Ok(()) => sys::DRESULT_RES_OK,
        Err(_) => sys::DRESULT_RES_ERROR,
    }
}

unsafe extern "C" fn disk_write(
    _pdrv: u8,
    buff: *const u8,
    sector: u32,
    count: c_uint,
) -> sys::DRESULT {
    // SAFETY: FatFs passes a buffer of `count` sectors.
    let data = unsafe { core::slice::from_raw_parts(buff, count as usize * SECTOR) };
    match volume_write(sector, data) {
        Ok(()) => sys::DRESULT_RES_OK,
        Err(_) => sys::DRESULT_RES_ERROR,
    }
}

unsafe extern "C" fn disk_ioctl(_pdrv: u8, cmd: u8, buff: *mut c_void) -> sys::DRESULT {
    // SAFETY: FatFs passes the out-pointer of the type each command documents (LBA_t, WORD, DWORD).
    unsafe {
        match u32::from(cmd) {
            sys::CTRL_SYNC | sys::CTRL_TRIM => sys::DRESULT_RES_OK,
            sys::GET_SECTOR_COUNT => {
                *buff.cast::<sys::LBA_t>() = volume_sectors();
                sys::DRESULT_RES_OK
            }
            sys::GET_SECTOR_SIZE => {
                *buff.cast::<u16>() = SECTOR as u16;
                sys::DRESULT_RES_OK
            }
            sys::GET_BLOCK_SIZE => {
                *buff.cast::<u32>() = CLUSTER_SECTORS;
                sys::DRESULT_RES_OK
            }
            _ => sys::DRESULT_RES_PARERR,
        }
    }
}

/// The FatFs drive of the layer while it is registered: `(pdrv, FATFS *)`.
static FAT: Mutex<Option<(u8, usize)>> = Mutex::new(None);

fn drive_path(pdrv: u8) -> CString {
    CString::new(format!("{pdrv}:")).unwrap_or_default()
}

fn fat_result(what: &'static str, code: sys::FRESULT) -> Result<(), CryptError> {
    if code == sys::FRESULT_FR_OK {
        Ok(())
    } else {
        Err(CryptError::Fat(what, code as i32))
    }
}

fn fat() -> Result<(u8, *mut sys::FATFS), CryptError> {
    FAT.lock()
        .ok()
        .and_then(|guard| *guard)
        .map(|(pdrv, fs)| (pdrv, fs as *mut sys::FATFS))
        .ok_or(CryptError::NoMapping)
}

/// Registers the layer as a FatFs drive and the VFS at [`MOUNT_POINT`] (nothing mounted yet).
fn fat_register() -> Result<(), CryptError> {
    let mut pdrv: sys::BYTE = 0xff;
    // SAFETY: an out-pointer to a local.
    sys::esp!(unsafe { sys::ff_diskio_get_drive(&mut pdrv) }).map_err(CryptError::Vfs)?;
    let calls = sys::ff_diskio_impl_t {
        init: Some(disk_init),
        status: Some(disk_status),
        read: Some(disk_read),
        write: Some(disk_write),
        ioctl: Some(disk_ioctl),
    };
    // SAFETY: IDF copies the table; the functions live for the program.
    unsafe { sys::ff_diskio_register(pdrv, &calls) };
    let base = CString::new(MOUNT_POINT).unwrap_or_default();
    let drive = drive_path(pdrv);
    let conf = sys::esp_vfs_fat_conf_t {
        base_path: base.as_ptr(),
        fat_drive: drive.as_ptr(),
        max_files: sdcard::MAX_FILES as usize,
    };
    let mut fs: *mut sys::FATFS = core::ptr::null_mut();
    // SAFETY: the strings live for the call (IDF copies them); `fs` receives the FATFS object.
    if let Err(e) = sys::esp!(unsafe { sys::esp_vfs_fat_register(&conf, &mut fs) }) {
        // SAFETY: unregisters the table registered above.
        unsafe { sys::ff_diskio_register(pdrv, core::ptr::null()) };
        return Err(CryptError::Vfs(e));
    }
    if let Ok(mut guard) = FAT.lock() {
        *guard = Some((pdrv, fs as usize));
    }
    Ok(())
}

/// Unmounts and unregisters the drive and the VFS; nothing happens when none is registered.
fn fat_unregister() {
    let Ok((pdrv, _)) = fat() else {
        return;
    };
    let drive = drive_path(pdrv);
    let base = CString::new(MOUNT_POINT).unwrap_or_default();
    // SAFETY: unmount (a null FATFS), the VFS of this base path and the table of this drive, each once.
    unsafe {
        let _ = sys::f_mount(core::ptr::null_mut(), drive.as_ptr(), 0);
        let _ = sys::esp_vfs_fat_unregister_path(base.as_ptr());
        sys::ff_diskio_register(pdrv, core::ptr::null());
    }
    if let Ok(mut guard) = FAT.lock() {
        *guard = None;
    }
}

/// `f_mkfs` through the layer: FAT32, no partition table (`FM_SFD`), two FATs, clusters of [`CLUSTER_BYTES`].
fn mkfs() -> Result<(), CryptError> {
    let (pdrv, _) = fat()?;
    let drive = drive_path(pdrv);
    let options = sys::MKFS_PARM {
        fmt: (sys::FM_FAT32 | sys::FM_SFD) as u8,
        n_fat: 2,
        align: 0,
        n_root: 0,
        au_size: CLUSTER_BYTES,
    };
    let mut work = vec![0u8; MKFS_WORK];
    // SAFETY: the drive is registered; the work buffer lives for the call.
    fat_result("f_mkfs", unsafe {
        sys::f_mkfs(
            drive.as_ptr(),
            &options,
            work.as_mut_ptr().cast(),
            MKFS_WORK as c_uint,
        )
    })
}

fn fat_mount() -> Result<(), CryptError> {
    let (pdrv, fs) = fat()?;
    let drive = drive_path(pdrv);
    // SAFETY: `fs` is the FATFS object of the registration; mount now (1).
    fat_result("f_mount", unsafe { sys::f_mount(fs, drive.as_ptr(), 1) })
}

// --- the card ----------------------------------------------------------------------------------------------------------

/// The initialised card without a FAT mount; the only owner of the layer. Dropping it unmounts a volume registered on it and
/// releases the slot (the card may be taken out after this). Opening needs the card to be mounted nowhere else.
pub struct CardLayer {
    _private: (),
}

impl CardLayer {
    /// Initialises the SD host, the slot and the card (no FAT), with no volume mapped yet.
    ///
    /// # Errors
    /// [`CryptError::Card`] when the card does not answer, [`CryptError::Memory`] without internal RAM.
    pub fn open() -> Result<CardLayer, CryptError> {
        if LAYER.lock().map_err(|_| CryptError::NoCard)?.is_some() {
            return Err(CryptError::Busy);
        }
        let host = sdcard::host_config();
        let slot = sdcard::slot_config();
        // SAFETY: `sdmmc_card_t` is a plain C struct the init fills; zero is its documented starting state.
        let mut card: Box<sys::sdmmc_card_t> = Box::new(unsafe { core::mem::zeroed() });
        // SAFETY: the steps of IDF's own `esp_vfs_fat_sdmmc_mount` (host, slot, card) without the FAT; host and slot are
        // valid locals and the card outlives the layer (`Drop` releases the slot).
        unsafe {
            sys::esp!(sys::sdmmc_host_init()).map_err(CryptError::Card)?;
            if let Err(e) = sys::esp!(sys::sdmmc_host_init_slot(host.slot, &slot))
                .and_then(|()| sys::esp!(sys::sdmmc_card_init(&host, &mut *card)))
            {
                let _ = sys::sdmmc_host_deinit();
                return Err(CryptError::Card(e));
            }
        }
        let sectors = card.csd.capacity.max(0) as u32;
        let made = (|| {
            Ok::<_, EspError>((
                InternalBuffer::new(RUN_BYTES)?,
                ApbLock::create(c"cryptlayer")?,
            ))
        })();
        let (buf, apb) = match made {
            Ok(made) => made,
            Err(e) => {
                // SAFETY: the slot was initialised above.
                unsafe {
                    let _ = sys::sdmmc_host_deinit_slot(card.host.slot);
                }
                return Err(CryptError::Memory(e));
            }
        };
        let state = State {
            card,
            sectors,
            map: None,
            buf,
            stats: Stats::default(),
            apb,
        };
        let mut guard = LAYER.lock().map_err(|_| CryptError::NoCard)?;
        *guard = Some(state);
        Ok(CardLayer { _private: () })
    }

    /// What the card says about itself.
    pub fn info(&self) -> CardInfo {
        with_state(|s| Ok(sdcard::info_of(&s.card))).unwrap_or_else(|_| CardInfo {
            name: String::new(),
            manufacturer_id: 0,
            oem_id: 0,
            capacity_bytes: 0,
            sector_size: 0,
            max_freq_khz: 0,
            real_freq_khz: 0,
            high_capacity: false,
        })
    }

    /// All sectors of the card.
    pub fn card_sectors(&self) -> u64 {
        with_state(|s| Ok(u64::from(s.sectors))).unwrap_or(0)
    }

    /// Cheap health check (CMD13): fails when the card is gone.
    pub fn probe(&self) -> Result<(), CryptError> {
        with_state(|s| {
            // SAFETY: the card is initialised; the call only talks to the card.
            sys::esp!(unsafe { sys::sdmmc_get_status(&mut *s.card) }).map_err(CryptError::Card)
        })
    }

    /// Sector 0, plain.
    pub fn sector0(&self) -> Result<[u8; SECTOR], CryptError> {
        with_state(|s| {
            let mut out = [0u8; SECTOR];
            s.raw_read(0, &mut out)?;
            Ok(out)
        })
    }

    /// What sector 0 says (`own_check` is the card key's `CardSecret::key_check`, `None` without a key).
    pub fn class(&self, own_check: Option<&[u8; 16]>) -> Result<CardClass, CryptError> {
        Ok(classify(&self.sector0()?, own_check))
    }

    /// Reads sector 0 and picks the driver; touches nothing.
    pub fn pick(
        &self,
        own_check: Option<&[u8; 16]>,
        allow_plain: bool,
    ) -> Result<Picked, CryptError> {
        Ok(pick(
            &self.class(own_check)?,
            self.card_sectors(),
            allow_plain,
        ))
    }

    /// Maps the whole card as the volume with no cipher (the USB drive over a plain card). No FAT may be mounted on the layer.
    pub fn map_plain(&self) -> Result<(), CryptError> {
        with_state(|s| {
            s.map = Some(Map::Plain { sectors: s.sectors });
            Ok(())
        })
    }

    /// Maps the volume of `layout` with `secret`'s keys on the accelerator, after the accelerator's known answer (the keys of
    /// the card are never given to a chip that failed it). The key check is the caller's: it comes from [`CardLayer::pick`].
    pub fn map_encrypted(&self, layout: Layout, secret: &CardSecret) -> Result<(), CryptError> {
        with_state(|s| {
            let keys = secret.keys();
            let cipher = Cipher::new(&keys, &mut s.buf)?;
            s.map = Some(Map::Encrypted { layout, cipher });
            Ok(())
        })
    }

    /// Registers the mapped volume as a FatFs drive at [`MOUNT_POINT`] and mounts it.
    ///
    /// # Errors
    /// [`CryptError::NoMapping`] without a mapped volume; [`CryptError::Fat`] when the volume has no file system.
    pub fn mount_fat(&self) -> Result<(), CryptError> {
        if volume_sectors() == 0 {
            return Err(CryptError::NoMapping);
        }
        fat_register()?;
        fat_mount().inspect_err(|_| fat_unregister())
    }

    /// Unmounts the FatFs drive (the mapping stays, for the USB drive).
    pub fn unmount_fat(&self) {
        fat_unregister();
    }

    /// CMD38 over the whole card in pieces of `ERASE_PIECE_SECTORS`; the time of each piece in milliseconds. Destroys the
    /// card's content; the caller has the owner's confirmation. The erased sectors may read `0x00` or `0xFF`.
    pub fn erase_all(&self) -> Result<Vec<u32>, CryptError> {
        with_state(|s| {
            let mut times = Vec::new();
            for (first, count) in erase_pieces(s.sectors) {
                let started = now_us();
                // SAFETY: the card is initialised; the range lies inside its capacity.
                sys::esp!(unsafe {
                    sys::sdmmc_erase_sectors(
                        &mut *s.card,
                        first as usize,
                        count as usize,
                        sys::sdmmc_erase_arg_t_SDMMC_ERASE_ARG,
                    )
                })
                .map_err(CryptError::Card)?;
                times.push(((now_us() - started) / 1000) as u32);
                nota_core::pause::point();
            }
            Ok(times)
        })
    }

    /// Turns the card into an empty encrypted one for `secret` and leaves it mounted: erase, sectors 1 to `data_lba - 1` as
    /// zeros (an erased card may read `0xFF`), the mapping, `f_mkfs`, the mount, and **last** the header in sector 0, so that
    /// a power cut before the end leaves a card nobody takes for ours (it reads as unreadable and is formatted again).
    /// `step` is told which part begins before it does (`Erase`, `Header` for the zeros and the mapping, `Format` for `f_mkfs` and
    /// the header). Destroys the card's content.
    pub fn format_encrypted(
        &self,
        secret: &CardSecret,
        step: &mut dyn FnMut(Step),
    ) -> Result<Layout, CryptError> {
        let layout = Layout::new_card(self.card_sectors()).map_err(CryptError::Layout)?;
        self.unmount_fat();
        step(Step::Erase);
        let pieces = self.erase_all()?;
        log::info!("cryptdisk: erased in pieces of {pieces:?} ms");
        step(Step::Header);
        self.write_zeros(1, layout.data_lba() - 1)?;
        self.map_encrypted(layout, secret)?;
        fat_register()?;
        step(Step::Format);
        let made = mkfs().and_then(|()| fat_mount()).and_then(|()| {
            let header: Header = layout.header(secret);
            self.write_header(&header.encode())
        });
        if let Err(e) = made {
            fat_unregister();
            return Err(e);
        }
        Ok(layout)
    }

    /// The layer after a successful [`CardLayer::format_encrypted`]: its volume is mapped and mounted at [`MOUNT_POINT`].
    pub fn into_encrypted(self) -> EncryptedCard {
        EncryptedCard { layer: self }
    }

    fn write_zeros(&self, first: u32, count: u32) -> Result<(), CryptError> {
        let zeros = [0u8; RUN_BYTES];
        with_state(|s| {
            let mut at = first;
            let end = first + count;
            while at < end {
                let n = (end - at).min(RUN_SECTORS as u32);
                s.raw_write(at, &zeros[..n as usize * SECTOR])?;
                at += n;
                nota_core::pause::point();
            }
            Ok(())
        })
    }

    fn write_header(&self, sector0: &[u8; SECTOR]) -> Result<(), CryptError> {
        with_state(|s| s.raw_write(0, sector0))
    }

    /// Turns encryption off: erases the card and lets IDF format it as a computer would (one partition, FAT, 32 KiB
    /// clusters). `step` is told `Erase`, then `Format`, before each. Consumes the layer (IDF's format runs its own host); mount
    /// the card plain afterwards.
    pub fn erase_and_format_plain(
        self,
        step: &mut dyn FnMut(Step),
    ) -> Result<Vec<u32>, CryptError> {
        step(Step::Erase);
        let times = self.erase_all()?;
        drop(self);
        step(Step::Format);
        format_plain_idf()?;
        Ok(times)
    }

    /// The counters since the last call.
    pub fn take_stats(&self) -> Stats {
        take_stats()
    }
}

impl Drop for CardLayer {
    fn drop(&mut self) {
        fat_unregister();
        let state = LAYER.lock().ok().and_then(|mut guard| guard.take());
        if let Some(state) = state {
            // SAFETY: the slot was initialised by `open`; the host's deinit with the slot argument, as the FAT unmount does. A
            // failure cannot be handled here; the next init reports a card problem.
            unsafe {
                let _ = sys::sdmmc_host_deinit_slot(state.card.host.slot);
            }
        }
    }
}

/// IDF's own mount with `format_if_mount_failed`: on an erased card a partition table (one partition) and FAT, as a computer
/// makes them; unmounted again after. The layer must be closed.
fn format_plain_idf() -> Result<(), CryptError> {
    let host = sdcard::host_config();
    let slot = sdcard::slot_config();
    let config = sys::esp_vfs_fat_mount_config_t {
        format_if_mount_failed: true,
        max_files: sdcard::MAX_FILES,
        allocation_unit_size: CLUSTER_BYTES as usize,
        disk_status_check_enable: false,
        use_one_fat: false,
    };
    let mut card: *mut sys::sdmmc_card_t = core::ptr::null_mut();
    // SAFETY: as `SdCard::mount`.
    sys::esp!(unsafe {
        sys::esp_vfs_fat_sdmmc_mount(
            c"/sdcard".as_ptr(),
            &host,
            (&slot as *const sys::sdmmc_slot_config_t).cast(),
            &config,
            &mut card,
        )
    })
    .map_err(CryptError::Card)?;
    // SAFETY: the handle of the mount above.
    sys::esp!(unsafe { sys::esp_vfs_fat_sdcard_unmount(c"/sdcard".as_ptr(), card) })
        .map_err(CryptError::Card)
}

// --- the mount ---------------------------------------------------------------------------------------------------------

/// A mounted encrypted card: the layer with its volume registered at [`MOUNT_POINT`]. Dropping it unmounts and releases the
/// slot.
pub struct EncryptedCard {
    layer: CardLayer,
}

impl EncryptedCard {
    pub fn info(&self) -> CardInfo {
        self.layer.info()
    }

    /// Cheap health check (CMD13): fails when the card is gone.
    pub fn probe(&self) -> Result<(), CryptError> {
        self.layer.probe()
    }

    /// `(total, free)` bytes of the file system.
    pub fn fat_usage(&self) -> Result<(u64, u64), CryptError> {
        sdcard::mount_usage().map_err(CryptError::Vfs)
    }

    /// The counters since the last call (the AES share of a recording is `cipher_us` against the wall time).
    pub fn take_stats(&self) -> Stats {
        self.layer.take_stats()
    }

    /// Unmounts the files and gives the layer back with its mapping (the USB drive reads the volume through it).
    pub fn release(self) -> CardLayer {
        self.layer.unmount_fat();
        self.layer
    }
}

/// A card mounted by [`mount`].
pub enum Mounted {
    /// IDF's plain driver, [`SdCard`] unchanged.
    Plain(SdCard),
    Encrypted(EncryptedCard),
}

impl Mounted {
    pub fn is_encrypted(&self) -> bool {
        matches!(self, Mounted::Encrypted(_))
    }

    pub fn info(&self) -> CardInfo {
        match self {
            Mounted::Plain(card) => card.info(),
            Mounted::Encrypted(card) => card.info(),
        }
    }
}

/// Mounts the card by what its sector 0 says: an encrypted card of this key through the XTS driver, a plain card (when
/// `allow_plain`) through [`SdCard`], anything else not at all and not touched ([`CryptError::Refused`]). `key` is the card
/// key in the settings, `None` when encryption is off.
pub fn mount(key: Option<&CardSecret>, allow_plain: bool) -> Result<Mounted, CryptError> {
    let layer = CardLayer::open()?;
    let check = key.map(CardSecret::key_check);
    match layer.pick(check.as_ref(), allow_plain)? {
        Picked::Encrypted(layout) => {
            let secret = key.ok_or(CryptError::Refused(Refusal::AnotherDevice))?;
            layer.map_encrypted(layout, secret)?;
            layer.mount_fat()?;
            Ok(Mounted::Encrypted(EncryptedCard { layer }))
        }
        Picked::Plain => {
            drop(layer);
            SdCard::mount()
                .map(Mounted::Plain)
                .map_err(CryptError::Card)
        }
        Picked::Refused(reason) => Err(CryptError::Refused(reason)),
    }
}

/// Why a card that answers but has no FAT the plain driver mounts is not mounted: its sector 0 classified without a key. A header
/// is another device's card; neither a header nor FAT, or FAT that did not mount, is unreadable. Touches nothing.
pub fn refusal_without_key() -> Result<Refusal, CryptError> {
    let layer = CardLayer::open()?;
    Ok(match layer.pick(None, true)? {
        Picked::Refused(reason) => reason,
        Picked::Plain | Picked::Encrypted(_) => Refusal::Unreadable,
    })
}

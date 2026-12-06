// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The card as a USB drive: TinyUSB's MSC class answered by our own
//! SCSI callbacks over [`crate::cryptdisk`]'s volume (plain or encrypted, the computer sees the volume's sectors), the internal PHY
//! moved to the OTG controller by esp_tinyusb's install and given back to the USB-Serial/JTAG by one register write, and the
//! start-of-frame signal ([`SofWatch`]: a one-shot interrupt that wakes the thread waiting on it, [`host_present`]: IDF's flag).
//!
//! The drive owns the [`CardLayer`] (no FAT mounted on it) from [`Drive::start`] to [`Drive::stop`], holds an `ESP_PM_APB_FREQ_MAX`
//! lock and, when the power configuration allows it, the CPU at 160 MHz while it runs (the encrypted read rate was 3 % over the
//! floor at 80 MHz). The ends are `nota_core::usbdrive::EndRule`'s: the bus's signals feed it from TinyUSB's task, its one `esp_timer`
//! timer fires the end, and the hook given to `start` is called from the timer's task; it must only hand the end to the thread that
//! calls `stop`. Nothing polls. Verified on the board only.

use std::ffi::{c_void, CStr};
use std::fmt;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use esp_idf_svc::hal::delay::TickType;
use esp_idf_svc::hal::task::notification::{Notification, Notifier};
use esp_idf_svc::sys::{self, EspError};
use nota_core::usbdrive::{End, EndRule, Signal, Timer};

use crate::cryptdisk::{self, CardLayer, Stats};

// soc/esp32s3/register/soc/reg_base.h, usb_serial_jtag_reg.h and rtc_cntl_reg.h (IDF 6.0.3).
const USJ_INT_ENA: usize = 0x6003_8010;
const USJ_INT_CLR: usize = 0x6003_8014;
const USJ_SOF: u32 = 1 << 1;
const RTC_USB_CONF: usize = 0x6000_8120;
/// The internal PHY's owner chosen by software (bit 20), and which: 1 = the OTG controller, 0 = the USB-Serial/JTAG (bit 19).
const SW_HW_USB_PHY_SEL: u32 = 1 << 20;
const SW_USB_PHY_SEL: u32 = 1 << 19;
/// `ETS_USB_SERIAL_JTAG_INTR_SOURCE` of soc/esp32s3/include/soc/interrupts.h (the enum is not in the bindings).
const USJ_INTR_SOURCE: i32 = 96;

/// TinyUSB's task: 4 KiB kept 2 564 B free plain and 2 132 B over the XTS layer, so 3 KiB keeps about 1.1 KB.
const TASK_STACK: usize = 3 * 1024;
const TASK_PRIORITY: u8 = 5;
const TASK_CORE: i32 = 1;
const TASK_NAME: &CStr = c"TinyUSB";
const SECTOR: u32 = 512;
const CPU_BOOST_MHZ: i32 = 160;

const SCSI_SYNCHRONIZE_CACHE_10: u8 = 0x35;
const SENSE_NOT_READY: u8 = 0x02;
const SENSE_MEDIUM_ERROR: u8 = 0x03;
const SENSE_ILLEGAL_REQUEST: u8 = 0x05;
const ASC_UNRECOVERED_READ: u8 = 0x11;
const ASC_WRITE_FAULT: u8 = 0x03;
const ASC_INVALID_COMMAND: u8 = 0x20;
const ASC_MEDIUM_NOT_PRESENT: u8 = 0x3a;

fn read_reg(address: usize) -> u32 {
    // SAFETY: every address passed here is one of the aligned 32-bit peripheral registers named above.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn write_reg(address: usize, value: u32) {
    // SAFETY: as `read_reg`; the registers written (interrupt enable and clear, the PHY select) take any value of these bits.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) }
}

/// IDF's own connection flag: its FreeRTOS tick hook reads and clears the USB-Serial/JTAG's SOF bit every tick, so a host that
/// sends frames (a computer, not a phone charger) keeps it true. Current at every wake, no polling of ours.
pub fn host_present() -> bool {
    // SAFETY: reads a flag the tick hook keeps.
    unsafe { sys::usb_serial_jtag_is_connected() }
}

/// Hands the internal PHY back to the USB-Serial/JTAG (IDF's `usb_serial_jtag_ll_phy_enable_external(false)`): esp_tinyusb's
/// uninstall disables the OTG side but leaves the select bit on the OTG controller, and the console stays cut off without this.
fn phy_to_usj() {
    write_reg(
        RTC_USB_CONF,
        (read_reg(RTC_USB_CONF) | SW_HW_USB_PHY_SEL) & !SW_USB_PHY_SEL,
    );
}

/// The one-shot start-of-frame interrupt, as a wait. It lives in the thread that waits (the notification belongs to that task),
/// so it cannot be sent away. The handler disables its own enable bit and leaves the raw bit to IDF's tick hook (an own clear
/// would make the hook call the host gone); [`SofWatch::arm`] again for the next one. Fails while IDF's interrupt-driven
/// console driver (the Improv reader's port) holds the source.
pub struct SofWatch {
    notification: Notification,
    handle: sys::intr_handle_t,
    arg: *mut Arc<Notifier>,
}

unsafe extern "C" fn sof_isr(arg: *mut c_void) {
    write_reg(USJ_INT_ENA, read_reg(USJ_INT_ENA) & !USJ_SOF);
    // SAFETY: `arg` is the box `SofWatch` made; it is freed only after the interrupt is, and the notifier's task is the
    // thread that owns the watch.
    let notifier = unsafe { &*arg.cast::<Arc<Notifier>>() };
    // SAFETY: as above, the notifier does not outlive the task that made its notification (the watch is `!Send`).
    let _ = unsafe { notifier.notify_and_yield(NonZeroU32::MIN) };
}

impl SofWatch {
    pub fn arm() -> Result<SofWatch, EspError> {
        let notification = Notification::new();
        let arg = Box::into_raw(Box::new(notification.notifier()));
        let mut handle: sys::intr_handle_t = core::ptr::null_mut();
        // SAFETY: the source is this chip's USB-Serial/JTAG interrupt; the handler only touches the registers above and
        // notifies; `arg` stays valid until `Drop` has freed the interrupt; `handle` receives the allocation.
        let allocated = sys::esp!(unsafe {
            sys::esp_intr_alloc(USJ_INTR_SOURCE, 0, Some(sof_isr), arg.cast(), &mut handle)
        });
        if let Err(e) = allocated {
            // SAFETY: made above by `Box::into_raw` and not handed to an interrupt.
            drop(unsafe { Box::from_raw(arg) });
            return Err(e);
        }
        let watch = SofWatch {
            notification,
            handle,
            arg,
        };
        watch.enable();
        Ok(watch)
    }

    fn enable(&self) {
        write_reg(USJ_INT_CLR, USJ_SOF);
        write_reg(USJ_INT_ENA, read_reg(USJ_INT_ENA) | USJ_SOF);
    }

    /// Arms the interrupt again after it fired.
    pub fn rearm(&self) {
        self.enable();
    }

    /// Blocks until the first frame (a task notification; the thread sleeps, nothing polls), or until `timeout`: whether a frame
    /// came.
    pub fn wait(&self, timeout: Option<Duration>) -> bool {
        match timeout {
            None => {
                self.notification.wait_any();
                true
            }
            Some(timeout) => self
                .notification
                .wait(TickType::from(timeout).ticks())
                .is_some(),
        }
    }
}

impl Drop for SofWatch {
    fn drop(&mut self) {
        write_reg(USJ_INT_ENA, read_reg(USJ_INT_ENA) & !USJ_SOF);
        // SAFETY: `handle` came from the allocation in `arm` and is freed once; no handler runs after it.
        unsafe {
            let _ = sys::esp_intr_free(self.handle);
        }
        // SAFETY: made by `Box::into_raw` in `arm`; the interrupt that read it is gone.
        drop(unsafe { Box::from_raw(self.arg) });
    }
}

/// Why the drive did not start or stop cleanly.
#[derive(Debug)]
pub enum DriveError {
    /// The layer has no volume mapped (`map_plain` or `map_encrypted` first).
    NoMapping,
    /// A drive runs already.
    Busy,
    Timer(EspError),
    Lock(EspError),
    Install(EspError),
    Uninstall(EspError),
}

impl fmt::Display for DriveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DriveError::NoMapping => f.write_str("no volume is mapped for the drive"),
            DriveError::Busy => f.write_str("the drive runs already"),
            DriveError::Timer(e) => write!(f, "the drive's timer: {e}"),
            DriveError::Lock(e) => write!(f, "the drive's power lock: {e}"),
            DriveError::Install(e) => write!(f, "the USB driver did not install: {e}"),
            DriveError::Uninstall(e) => write!(f, "the USB driver did not uninstall: {e}"),
        }
    }
}

impl std::error::Error for DriveError {}

/// A drive that did not start, with the layer it was given.
pub struct Refused {
    pub layer: CardLayer,
    pub error: DriveError,
}

impl fmt::Debug for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Refused")
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

/// What a run cost and moved, for the run log.
#[derive(Debug, Default, Clone, Copy)]
pub struct Report {
    pub stats: Stats,
    pub install_ms: u32,
    pub uninstall_ms: u32,
    /// The least free bytes of the TinyUSB task's stack, 0 when it was not found.
    pub task_stack_free: u32,
    /// Transfers TinyUSB gave that were not whole sectors from offset 0 (refused).
    pub refused: u32,
    pub cpu_boosted: bool,
}

/// A power-management lock held until dropped.
struct PmLock(sys::esp_pm_lock_handle_t);

// SAFETY: the handle is a heap object of the PM component, which takes it from any task.
unsafe impl Send for PmLock {}

impl PmLock {
    fn hold(kind: sys::esp_pm_lock_type_t, name: &'static CStr) -> Result<PmLock, EspError> {
        let mut handle: sys::esp_pm_lock_handle_t = core::ptr::null_mut();
        // SAFETY: the name is a static C string, `handle` receives the lock.
        sys::esp!(unsafe { sys::esp_pm_lock_create(kind, 0, name.as_ptr(), &mut handle) })?;
        let lock = PmLock(handle);
        // SAFETY: created above; `Drop` releases it once.
        sys::esp!(unsafe { sys::esp_pm_lock_acquire(handle) })?;
        Ok(lock)
    }
}

impl Drop for PmLock {
    fn drop(&mut self) {
        // SAFETY: created in `hold`, deleted once; releasing a lock that was not acquired only returns an error.
        unsafe {
            let _ = sys::esp_pm_lock_release(self.0);
            let _ = sys::esp_pm_lock_delete(self.0);
        }
    }
}

/// The CPU at [`CPU_BOOST_MHZ`] while held: the power configuration's maximum is raised and a lock keeps the CPU there; dropping
/// it releases the lock and restores the configuration it found.
struct CpuBoost {
    previous: sys::esp_pm_config_t,
    lock: Option<PmLock>,
}

fn pm_configure(config: &sys::esp_pm_config_t) -> bool {
    // SAFETY: `config` is a valid `esp_pm_config_t` for the call, the structure ESP32-S3 expects behind the `void *`.
    unsafe { sys::esp_pm_configure(core::ptr::from_ref(config).cast()) == sys::ESP_OK }
}

impl CpuBoost {
    /// `None` when the configuration cannot be read or changed, or the maximum is that high already: the drive then runs at
    /// the clock it found.
    fn take() -> Option<CpuBoost> {
        let mut previous = sys::esp_pm_config_t {
            max_freq_mhz: 0,
            min_freq_mhz: 0,
            light_sleep_enable: false,
        };
        // SAFETY: `previous` is a valid `esp_pm_config_t`, as in `pm_configure`.
        let read =
            unsafe { sys::esp_pm_get_configuration(core::ptr::from_mut(&mut previous).cast()) };
        if read != sys::ESP_OK || previous.max_freq_mhz >= CPU_BOOST_MHZ {
            return None;
        }
        let raised = sys::esp_pm_config_t {
            max_freq_mhz: CPU_BOOST_MHZ,
            ..previous
        };
        if !pm_configure(&raised) {
            return None;
        }
        match PmLock::hold(sys::esp_pm_lock_type_t_ESP_PM_CPU_FREQ_MAX, c"usbdrive_cpu") {
            Ok(lock) => Some(CpuBoost {
                previous,
                lock: Some(lock),
            }),
            Err(_) => {
                pm_configure(&previous);
                None
            }
        }
    }
}

impl Drop for CpuBoost {
    fn drop(&mut self) {
        self.lock = None;
        pm_configure(&self.previous);
    }
}

type EndHook = Arc<dyn Fn(End) + Send + Sync>;

/// The running drive's state the C callbacks reach: the end rule, its one timer and the hook.
struct Run {
    rule: EndRule,
    timer: sys::esp_timer_handle_t,
    on_end: EndHook,
}

// SAFETY: the timer handle is used only under the mutex that owns this value (and by `esp_timer_*`, which takes it from any
// task).
unsafe impl Send for Run {}

static RUN: Mutex<Option<Run>> = Mutex::new(None);
static EJECTED: AtomicBool = AtomicBool::new(false);
static REFUSED: AtomicU32 = AtomicU32::new(0);

fn with_run<T>(f: impl FnOnce(&mut Run) -> T) -> Option<T> {
    RUN.lock().ok()?.as_mut().map(f)
}

fn apply(timer: sys::esp_timer_handle_t, action: Timer) {
    match action {
        Timer::Keep => {}
        Timer::Disarm => stop_timer(timer),
        Timer::Arm(after) => {
            stop_timer(timer);
            // SAFETY: `timer` is the drive's timer, alive while `RUN` holds it; a failure leaves the drive without that end,
            // which the next signal or the eject path still covers.
            unsafe {
                let _ = sys::esp_timer_start_once(timer, after.as_micros() as u64);
            }
        }
    }
}

fn stop_timer(timer: sys::esp_timer_handle_t) {
    // SAFETY: as `apply`; stopping a timer that is not running only returns an error.
    unsafe {
        let _ = sys::esp_timer_stop(timer);
    }
}

fn signal(signal: Signal) {
    with_run(|run| {
        let action = run.rule.signal(signal);
        apply(run.timer, action);
    });
}

unsafe extern "C" fn timer_fired(_arg: *mut c_void) {
    let ended = with_run(|run| run.rule.expired().map(|end| (end, run.on_end.clone())));
    if let Some(Some((end, hook))) = ended {
        hook(end);
    }
}

unsafe extern "C" fn on_event(event: *mut sys::tinyusb_event_t, _arg: *mut c_void) {
    // SAFETY: esp_tinyusb passes a valid event for the duration of the call.
    let Some(event) = (unsafe { event.as_ref() }) else {
        return;
    };
    match event.id {
        sys::tinyusb_event_id_t_TINYUSB_EVENT_ATTACHED => signal(Signal::Attached),
        sys::tinyusb_event_id_t_TINYUSB_EVENT_DETACHED => signal(Signal::Detached),
        sys::tinyusb_event_id_t_TINYUSB_EVENT_SUSPENDED => signal(Signal::Suspended),
        sys::tinyusb_event_id_t_TINYUSB_EVENT_RESUMED => signal(Signal::Resumed),
        _ => {}
    }
}

/// The running drive. [`Drive::stop`] gives the PHY and the card layer back; dropping it does the same and loses the report.
pub struct Drive {
    layer: CardLayer,
    running: Running,
}

/// What the run holds besides the layer; its drop is the teardown when the drive is dropped without `stop`.
struct Running {
    apb: Option<PmLock>,
    cpu: Option<CpuBoost>,
    install_ms: u32,
    done: bool,
}

impl Drive {
    /// Offers the layer's mapped volume to the computer. No FAT may be mounted on the layer. `on_end` is called once, from the
    /// timer's task, when the computer ejects or the cable is pulled; it should only pass the end on (a channel, a flag) to the
    /// thread that then calls [`Drive::stop`].
    ///
    /// # Errors
    /// The layer comes back in [`Refused`] with the reason.
    pub fn start(
        layer: CardLayer,
        on_end: impl Fn(End) + Send + Sync + 'static,
    ) -> Result<Drive, Refused> {
        if cryptdisk::volume_sectors() == 0 {
            return Err(Refused {
                layer,
                error: DriveError::NoMapping,
            });
        }
        match Self::install(Arc::new(on_end)) {
            Ok((apb, cpu, install_ms)) => Ok(Drive {
                layer,
                running: Running {
                    apb: Some(apb),
                    cpu,
                    install_ms,
                    done: false,
                },
            }),
            Err(error) => Err(Refused { layer, error }),
        }
    }

    fn install(on_end: EndHook) -> Result<(PmLock, Option<CpuBoost>, u32), DriveError> {
        Self::publish(on_end)?;
        let installed = (|| {
            let apb = PmLock::hold(sys::esp_pm_lock_type_t_ESP_PM_APB_FREQ_MAX, c"usbdrive")
                .map_err(DriveError::Lock)?;
            let cpu = CpuBoost::take();
            EJECTED.store(false, Ordering::Relaxed);
            REFUSED.store(0, Ordering::Relaxed);
            let began = Instant::now();
            // SAFETY: an all-zero `tinyusb_config_t` is the full-speed port, the PHY set up by the driver, no VBUS monitor,
            // the component's default descriptors (null pointers, the strings and ids of the sdkconfig) and no PM lock; the
            // fields set below complete it.
            let mut config: sys::tinyusb_config_t = unsafe { core::mem::zeroed() };
            config.task.size = TASK_STACK;
            config.task.priority = TASK_PRIORITY;
            config.task.xCoreID = TASK_CORE;
            config.event_cb = Some(on_event);
            // SAFETY: `config` is complete; the callbacks it names live for the program.
            sys::esp!(unsafe { sys::tinyusb_driver_install(&config) })
                .map_err(DriveError::Install)?;
            Ok((apb, cpu, began.elapsed().as_millis() as u32))
        })();
        if installed.is_err() {
            // a failed install may have moved the PHY already
            phy_to_usj();
            Self::retire_run();
        }
        installed
    }

    /// Makes the rule and its timer the drive's state and arms the wait for the host's enumeration.
    fn publish(on_end: EndHook) -> Result<(), DriveError> {
        let mut slot = RUN.lock().map_err(|_| DriveError::Busy)?;
        if slot.is_some() {
            return Err(DriveError::Busy);
        }
        let args = sys::esp_timer_create_args_t {
            callback: Some(timer_fired),
            dispatch_method: sys::esp_timer_dispatch_t_ESP_TIMER_TASK,
            name: c"usbdrive".as_ptr(),
            ..Default::default()
        };
        let mut timer: sys::esp_timer_handle_t = core::ptr::null_mut();
        // SAFETY: `args` is valid for the call (the library copies it); `timer` is a valid out-pointer.
        sys::esp!(unsafe { sys::esp_timer_create(&args, &mut timer) })
            .map_err(DriveError::Timer)?;
        let mut rule = EndRule::new();
        apply(timer, rule.start());
        *slot = Some(Run {
            rule,
            timer,
            on_end,
        });
        Ok(())
    }

    /// Stops and deletes the timer and forgets the rule, so no later signal or timer reaches the hook.
    fn retire_run() {
        let run = RUN.lock().ok().and_then(|mut slot| slot.take());
        if let Some(run) = run {
            stop_timer(run.timer);
            // SAFETY: stopped above and no longer reachable from `RUN`; the callback uses statics only.
            unsafe {
                let _ = sys::esp_timer_delete(run.timer);
            }
        }
    }

    /// Stops the driver, gives the PHY back to the USB-Serial/JTAG (the console is back about 280 ms later), releases the
    /// locks and returns the layer with what the run cost. The layer keeps its mapping: mount the FAT again with
    /// `CardLayer::mount_fat`, or drop it and mount the card as usual.
    pub fn stop(self) -> Stopped {
        let Drive { layer, mut running } = self;
        let (report, error) = running.teardown();
        Stopped {
            layer,
            report,
            error,
        }
    }
}

impl Running {
    fn teardown(&mut self) -> (Report, Option<DriveError>) {
        Drive::retire_run();
        let mut report = Report {
            install_ms: self.install_ms,
            cpu_boosted: self.cpu.is_some(),
            refused: REFUSED.load(Ordering::Relaxed),
            ..Report::default()
        };
        // SAFETY: the name is a C string; a task that is not found gives a null handle, checked before the second call.
        let task = unsafe { sys::xTaskGetHandle(TASK_NAME.as_ptr()) };
        if !task.is_null() {
            // SAFETY: `task` is the live TinyUSB task (the driver is still installed).
            report.task_stack_free = unsafe { sys::uxTaskGetStackHighWaterMark(task) };
        }
        let began = Instant::now();
        // SAFETY: the driver was installed by `install`.
        let uninstalled = sys::esp!(unsafe { sys::tinyusb_driver_uninstall() });
        phy_to_usj();
        report.uninstall_ms = began.elapsed().as_millis() as u32;
        EJECTED.store(false, Ordering::Relaxed);
        self.done = true;
        self.cpu = None;
        self.apb = None;
        report.stats = cryptdisk::take_stats();
        (report, uninstalled.err().map(DriveError::Uninstall))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if !self.done {
            self.teardown();
        }
    }
}

/// A stopped drive.
pub struct Stopped {
    pub layer: CardLayer,
    pub report: Report,
    /// The uninstall's failure, if any (the PHY was given back anyway).
    pub error: Option<DriveError>,
}

fn sense(lun: u8, key: u8, asc: u8) {
    // SAFETY: TinyUSB's own setter for the sense data of the current command.
    unsafe { sys::tud_msc_set_sense(lun, key, asc, 0) };
}

/// Whether a transfer starts and ends on a sector (TinyUSB gives whole sectors at offset 0 with its 4 KiB buffer; anything
/// else is refused and counted).
fn whole_sectors(offset: u32, bufsize: u32) -> bool {
    offset == 0 && bufsize % SECTOR == 0
}

/// # Safety
/// Called by TinyUSB's MSC class with a buffer of `bufsize` bytes.
#[no_mangle]
pub unsafe extern "C" fn tud_msc_read10_cb(
    lun: u8,
    lba: u32,
    offset: u32,
    buffer: *mut c_void,
    bufsize: u32,
) -> i32 {
    if !whole_sectors(offset, bufsize) {
        REFUSED.fetch_add(1, Ordering::Relaxed);
        return -1;
    }
    // SAFETY: TinyUSB's buffer holds `bufsize` writable bytes for the call.
    let out = unsafe { core::slice::from_raw_parts_mut(buffer.cast::<u8>(), bufsize as usize) };
    match cryptdisk::volume_read(lba, out) {
        Ok(()) => bufsize as i32,
        Err(_) => {
            sense(lun, SENSE_MEDIUM_ERROR, ASC_UNRECOVERED_READ);
            -1
        }
    }
}

/// # Safety
/// Called by TinyUSB's MSC class with a buffer of `bufsize` bytes.
#[no_mangle]
pub unsafe extern "C" fn tud_msc_write10_cb(
    lun: u8,
    lba: u32,
    offset: u32,
    buffer: *mut u8,
    bufsize: u32,
) -> i32 {
    if !whole_sectors(offset, bufsize) {
        REFUSED.fetch_add(1, Ordering::Relaxed);
        return -1;
    }
    // SAFETY: TinyUSB's buffer holds `bufsize` readable bytes for the call.
    let data = unsafe { core::slice::from_raw_parts(buffer.cast_const(), bufsize as usize) };
    match cryptdisk::volume_write(lba, data) {
        Ok(()) => bufsize as i32,
        Err(_) => {
            sense(lun, SENSE_MEDIUM_ERROR, ASC_WRITE_FAULT);
            -1
        }
    }
}

/// # Safety
/// Called by TinyUSB's MSC class with two valid out-pointers.
#[no_mangle]
pub unsafe extern "C" fn tud_msc_capacity_cb(
    _lun: u8,
    block_count: *mut u32,
    block_size: *mut u16,
) {
    // SAFETY: TinyUSB passes valid out-pointers.
    unsafe {
        *block_count = cryptdisk::volume_sectors();
        *block_size = SECTOR as u16;
    }
}

/// # Safety
/// Called by TinyUSB's MSC class.
#[no_mangle]
pub unsafe extern "C" fn tud_msc_test_unit_ready_cb(lun: u8) -> bool {
    if EJECTED.load(Ordering::Relaxed) || cryptdisk::volume_sectors() == 0 {
        sense(lun, SENSE_NOT_READY, ASC_MEDIUM_NOT_PRESENT);
        return false;
    }
    true
}

/// # Safety
/// Called by TinyUSB's MSC class.
#[no_mangle]
pub unsafe extern "C" fn tud_msc_start_stop_cb(
    _lun: u8,
    _power_condition: u8,
    start: bool,
    load_eject: bool,
) -> bool {
    if load_eject && !start {
        EJECTED.store(true, Ordering::Relaxed);
        signal(Signal::Ejected);
    }
    true
}

/// # Safety
/// Called by TinyUSB's MSC class with buffers of 8, 16 and 4 bytes.
#[no_mangle]
pub unsafe extern "C" fn tud_msc_inquiry_cb(
    _lun: u8,
    vendor_id: *mut u8,
    product_id: *mut u8,
    product_rev: *mut u8,
) {
    // SAFETY: the three buffers are TinyUSB's fixed-size INQUIRY fields.
    unsafe {
        core::ptr::copy_nonoverlapping(b"NOTA    ".as_ptr(), vendor_id, 8);
        core::ptr::copy_nonoverlapping(b"microNOTA drive ".as_ptr(), product_id, 16);
        core::ptr::copy_nonoverlapping(b"0.1 ".as_ptr(), product_rev, 4);
    }
}

/// Every SCSI command TinyUSB does not answer itself: SYNCHRONIZE CACHE succeeds (the layer writes through, a write returns
/// after the card has taken it), the rest is refused.
///
/// # Safety
/// Called by TinyUSB's MSC class with the 16-byte command block.
#[no_mangle]
pub unsafe extern "C" fn tud_msc_scsi_cb(
    lun: u8,
    scsi_cmd: *const u8,
    _buffer: *mut c_void,
    _bufsize: u16,
) -> i32 {
    // SAFETY: the command block is 16 bytes; its first is the opcode.
    let opcode = unsafe { *scsi_cmd };
    if opcode == SCSI_SYNCHRONIZE_CACHE_10 {
        return 0;
    }
    sense(lun, SENSE_ILLEGAL_REQUEST, ASC_INVALID_COMMAND);
    -1
}

/// esp_tinyusb's `tud_mount_cb`/`tud_umount_cb` call these with `CONFIG_TINYUSB_MSC_ENABLED`; ours do nothing, so its own MSC
/// storage layer (which defines the callbacks above too) is never linked.
#[no_mangle]
pub extern "C" fn msc_storage_mount_to_usb() {}

#[no_mangle]
pub extern "C" fn msc_storage_mount_to_app() {}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The boot that erases the device.
//!
//! `main` asks [`requested`] right after the peripherals are taken and, when the `rst` entry is
//! there, calls [`run`] **before the boot sequence and every thread**: nothing else holds the
//! card, the settings storage or the display. The steps are `nota_core::boot::reset_plan`'s, in
//! its order: the `RESETTING` frame, the card (only when the user chose it), the crash dump, the
//! clock chip, and the settings storage last, which removes `rst` itself, so a power cut before
//! that step makes the next boot repeat all of them. A step that fails is logged and the rest
//! still run (a card that will not mount must not keep the settings); the device then restarts
//! into the state of a new one. No setting value is logged here.
//!
//! Order of the steps: RESETTING screen, the card key, the card, crash dump, clock chip, NVS last; it runs in `main` before any
//! thread.
//!
//! The card key goes first: from then on nobody can read an encrypted card, even if the erase that
//! follows is cut. The card step decides by the card's sector 0, never by the settings: a header (the device's or another's) is erased with
//! the card's own command and formatted plain, a plain card has its files deleted, a card the device does not know is left alone. The
//! `RESETTING` screen has no wording for the erase's wait (seconds on a big card), so it stays as it is.

use nota_core::boot::{reset_plan, ResetScope, ResetStep};
use nota_core::cardcrypt::{wipe_of, Wipe};
use nota_core::ports::{Panel, RefreshMode, Settings};
use nota_core::{Frame, Theme, UnixSecs};
use nota_platform::cryptdisk::CardLayer;
use nota_platform::fatvfs::FatVfs;
use nota_platform::i2c::Bus;
use nota_platform::panel::PlatformPanel;
use nota_platform::rtc::PlatformRtc;
use nota_platform::sdcard::SdCard;
use nota_platform::settings::{self as nvs, PlatformSettings};
use nota_platform::{clock, crashcap, power, reset as chip, rtc_mem};
use nota_storage::{wipe_tree_counted, WipeReport};
use nota_ui::draw::Renderer;

use crate::ui::PanelPins;

/// The stored request, `None` when there is none (or the storage cannot be read: the boot then
/// goes on as any other).
pub fn requested(settings: &mut PlatformSettings) -> Option<u8> {
    match settings.reset_request() {
        Ok(code) => code,
        Err(e) => {
            log::error!("reset: the request could not be read: {e}");
            None
        }
    }
}

/// Files removed between two updates of the count on the screen: a file costs about 23 ms
/// (measured: 1 000 files removed in 22.9 s), so a card of `P_CAPACITY` memos takes minutes and a partial refresh every 500
/// files (about 11 s) shows that it lives.
const COUNT_EVERY: u32 = 500;

/// Runs the plan for `code` and restarts. Never returns.
pub fn run(settings: PlatformSettings, code: u8, pins: PanelPins) -> ! {
    let steps = reset_plan(Some(code));
    log::warn!(
        "reset: {} steps, card {}",
        steps.len(),
        code == ResetScope::DeviceAndCard.code()
    );
    let mut settings = Some(settings);
    let mut screen = None;
    let mut pins = Some(pins);
    for step in steps {
        match step {
            ResetStep::ShowScreen => {
                screen = pins.take().and_then(Screen::open);
                if let Some(screen) = screen.as_mut() {
                    screen.show(None, RefreshMode::Full);
                }
            }
            ResetStep::DestroyCardKey => destroy_card_key(settings.as_mut()),
            ResetStep::WipeCard => wipe_card(&mut screen),
            ResetStep::EraseCoreDump => match chip::erase_core_dump() {
                Ok(()) => log::info!("reset: crash dump erased"),
                Err(e) => log::error!("reset: crash dump not erased: {e}"),
            },
            ResetStep::ClearClock => clear_clock(),
            ResetStep::EraseSettings => {
                if let Some(settings) = settings.take() {
                    match nvs::erase_all(settings) {
                        Ok(()) => log::info!("reset: settings erased"),
                        Err(e) => log::error!("reset: settings not erased: {e}"),
                    }
                }
            }
        }
    }
    log::warn!("reset: done, restarting");
    crashcap::clear();
    rtc_mem::mark_after_reset();
    power::restart()
}

/// The display of the reset boot: the panel driver and one frame, no thread.
struct Screen {
    panel: PlatformPanel<'static>,
    frame: Box<Frame>,
    renderer: Renderer,
}

impl Screen {
    fn open(pins: PanelPins) -> Option<Screen> {
        match PlatformPanel::new(pins.spi, pins.sclk, pins.mosi, pins.cs, pins.busy) {
            Ok(panel) => Some(Screen {
                panel,
                frame: Box::new(Frame::white()),
                renderer: Renderer::new(Theme::NORMAL),
            }),
            Err(e) => {
                log::error!("reset: panel not created: {e}");
                None
            }
        }
    }

    /// The `RESETTING` scene, with the count of erased files once there is one.
    fn show(&mut self, erased: Option<u32>, mode: RefreshMode) {
        let scene = nota_ui::resetting_scene(erased);
        if let Err(e) = self.renderer.render_into(&scene, &mut self.frame) {
            log::error!("reset: screen not rendered: {e}");
            return;
        }
        if let Err(e) = self.panel.present(&self.frame, mode, None) {
            log::error!("reset: screen not shown: {e}");
        }
        self.panel.release();
    }
}

/// Erases `card.key` from the encrypted settings before the card is touched; no key is not an error. A key that cannot be erased is
/// logged and the card step still runs (it erases a card with a header whatever the settings say).
fn destroy_card_key(settings: Option<&mut PlatformSettings>) {
    let Some(settings) = settings else {
        log::warn!("reset: the settings are gone, no card key to destroy");
        return;
    };
    match settings.destroy_card_key() {
        Ok(()) => log::info!("reset: card key destroyed"),
        Err(_) => log::error!("reset: card key not destroyed"),
    }
}

/// The card by what its sector 0 says (`wipe_of`); no card is not an error.
fn wipe_card(screen: &mut Option<Screen>) {
    let layer = match CardLayer::open() {
        Ok(layer) => layer,
        Err(e) => {
            log::warn!("reset: no card to erase ({e})");
            return;
        }
    };
    let class = match layer.class(None) {
        Ok(class) => class,
        Err(e) => {
            log::error!("reset: the card's first sector was not read ({e})");
            return;
        }
    };
    match wipe_of(&class) {
        Wipe::EraseAndFormat => erase_and_format(layer),
        Wipe::Files => {
            drop(layer);
            delete_files(screen);
        }
        Wipe::Skip => log::warn!("reset: the card is not the device's and not plain, left alone"),
    }
}

/// An encrypted card: the card's own erase over all of it, then a plain format (the card is unreadable without the key anyway; the
/// erase is what makes the old content unrecoverable).
fn erase_and_format(layer: CardLayer) {
    let started = std::time::Instant::now();
    match layer.erase_and_format_plain(&mut |_| {}) {
        Ok(pieces) => log::info!(
            "reset: encrypted card erased in pieces of {pieces:?} ms and formatted plain, {} ms in all",
            started.elapsed().as_millis()
        ),
        Err(e) => log::error!("reset: encrypted card not erased: {e}"),
    }
}

/// Everything on a plain card, never a format.
fn delete_files(screen: &mut Option<Screen>) {
    let _card = match SdCard::mount() {
        Ok(card) => card,
        Err(e) => {
            log::warn!("reset: no card to erase ({e})");
            return;
        }
    };
    let started = std::time::Instant::now();
    let mut count = |report: &WipeReport| {
        if let Some(screen) = screen.as_mut() {
            screen.show(Some(report.files), RefreshMode::Partial);
        }
    };
    match wipe_tree_counted(&mut FatVfs::new(), "", COUNT_EVERY, &mut count) {
        Ok(report) => log::info!(
            "reset: card erased, {} files, {} folders, {} left over, {} ms",
            report.files,
            report.dirs,
            report.failed,
            started.elapsed().as_millis()
        ),
        Err(e) => log::error!("reset: card wipe stopped: {e}"),
    }
}

/// The clock chip's time and alarm, the RTC memory and the system time.
fn clear_clock() {
    rtc_mem::clear();
    if let Err(e) = clock::set_system_time(UnixSecs::new(0)) {
        log::error!("reset: system time not cleared: {e}");
    }
    let bus = match Bus::new(true) {
        Ok(bus) => bus,
        Err(e) => {
            log::error!("reset: clock bus not opened: {e}");
            return;
        }
    };
    let result = PlatformRtc::new(&bus).map(|mut rtc| rtc.reset_clock());
    match result {
        Ok(Ok(())) => log::info!("reset: clock chip cleared"),
        Ok(Err(e)) => log::error!("reset: clock chip not cleared: {e}"),
        Err(e) => log::error!("reset: clock chip not opened: {e}"),
    }
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! B's start: claims the battery latch, marks itself valid first (a power cut in B boots B
//! again), then runs `nota_core::update::updater`'s machine on a thread of its own (the image check wants a 16 KiB stack) over
//! `ota_0`, `otadata`, the card, the panel and the settings. No Wi-Fi, audio, web or USB: the symbol check of B's ELF holds that.

mod card;
mod keys;
mod screen;
mod settings;
mod sleep;

use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::hal::task::thread::ThreadSpawnConfiguration;
use nota_core::params::{K_BOARD_ID, K_UPDATER_VERSION};
use nota_core::update::check::{Expect, Verifier};
use nota_core::update::image::{Descriptor, SigBlock};
use nota_core::update::updater::{Card, Ports, Power, Updater, Wake};
use nota_platform::imagecheck::Mbedtls;
use nota_platform::ota::{Ota0Flash, OtaData};
use nota_platform::{image_desc, logging, ota, power, wdt};

use self::screen::PanelScreens;
use self::settings::Store;

/// The machine's thread: `check` takes 16 KiB and the copy loop another few; internal RAM, since it writes to flash.
const STACK: usize = 32 * 1024;

pub fn run() {
    // First statement, as in A: the battery latch must be asserted within the key-press time.
    let pins = power::claim_pins_after_boot();
    logging::init();
    nota_core::pause::install(wdt::pass_point);
    if let Err(e) = pins {
        log::error!("pins not claimed after boot: {e}");
    }
    log::info!(
        "microNOTA updater {K_UPDATER_VERSION} (build {})",
        env!("NOTA_BUILD")
    );
    // Before anything that can fail or take long: a cut or a crash after this boots B again, not a half-copied A.
    match ota::mark_running_valid() {
        Ok(()) => log::info!("updater marked valid"),
        Err(e) => log::error!("updater not marked valid: {e}"),
    }
    match Descriptor::parse(image_desc::bytes()) {
        Ok(d) => log::info!("image: {:?}, data generation {}", d.kind, d.data_gen),
        Err(e) => log::error!("image descriptor unreadable: {e:?}"),
    }
    if let Err(e) = power::init_buttons() {
        log::error!("buttons not set up: {e}");
    }
    let wake = sleep::wake();
    log::info!("wake: {wake:?}");
    match spawn(wake) {
        Ok(()) => log::info!("the updater's thread ended"),
        Err(e) => log::error!("the updater's thread did not run: {e}"),
    }
    sleep::Board.deep_sleep();
    power::restart()
}

/// Runs `work` on a thread with an internal stack and waits for it.
fn spawn(wake: Wake) -> Result<(), String> {
    let config = ThreadSpawnConfiguration {
        name: Some(c"updater"),
        stack_size: STACK,
        pin_to_core: Some(Core::Core0),
        ..Default::default()
    };
    config.set().map_err(|e| e.to_string())?;
    let spawned = std::thread::Builder::new()
        .name("updater".into())
        .stack_size(STACK)
        .spawn(move || work(wake));
    ThreadSpawnConfiguration::default()
        .set()
        .map_err(|e| e.to_string())?;
    spawned
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|_| "panicked".to_owned())
}

/// With the verifier gone (the crypto core would not start) every image is refused: B then restarts a good `ota_0` and otherwise
/// shows the last resort.
struct Unavailable;

impl Verifier for Unavailable {
    fn verify(&self, _block: &SigBlock, _digest: &[u8; 32]) -> bool {
        false
    }
}

fn work(wake: Wake) {
    let mut store = Store::open();
    let trusted = store.trusted();
    let expect = Expect {
        board: K_BOARD_ID,
        device_gen: store.data_gen(),
        updater_version: K_UPDATER_VERSION,
        trusted: &trusted,
        manifest: None,
    };
    let (mbedtls, unavailable);
    let verifier: &dyn Verifier = match Mbedtls::new() {
        Ok(v) => {
            mbedtls = v;
            &mbedtls
        }
        Err(e) => {
            log::error!("image check unavailable: {e}");
            unavailable = Unavailable;
            &unavailable
        }
    };
    let (flash, otadata) = (Ota0Flash::new(), OtaData::new());
    let (Ok(mut flash), Ok(mut otadata)) = (flash, otadata) else {
        log::error!("ota_0 or otadata not reachable, nothing to do");
        sleep::Board.deep_sleep();
        return;
    };
    let mut screens = match Peripherals::take() {
        Ok(peripherals) => PanelScreens::new(peripherals),
        Err(e) => {
            log::error!("peripherals not taken: {e}");
            sleep::Board.deep_sleep();
            return;
        }
    };
    // The mount lives as long as the card is used.
    let mounted = card::mount(&store.card_setting());
    let (mut files, mut absent);
    let card: &mut dyn Card = match &mounted {
        Ok(_) => {
            files = card::files();
            &mut files
        }
        Err(e) => {
            log::info!("card not mounted: {e}");
            absent = card::Absent;
            &mut absent
        }
    };
    let ports = Ports {
        flash: &mut flash,
        otadata: &mut otadata,
        card,
        power: &mut sleep::Board,
        screens: &mut screens,
        settings: &mut store,
    };
    let ended = Updater::new(ports, expect, verifier).run(wake);
    log::info!("updater ended: {ended:?}");
}

// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![forbid(unsafe_code)]

//! The firmware binary: the wake gate and boot sequence of `boot`, then the threads
//! of `runtime`.

/// A line of the device trace, only in a build with the feature `trace`: every event, effect and
/// frame, to follow a run on the serial console. The arguments are not evaluated otherwise.
macro_rules! trace {
    ($($arg:tt)*) => {
        if cfg!(feature = "trace") {
            log::info!($($arg)*);
        }
    };
}

mod audio;
mod boot;
mod build_config;
mod devlock;
mod drive;
mod executor;
mod improv;
mod net;
mod org;
mod probe;
mod reset;
mod runtime;
mod store;
mod stream;
mod telemetry;
mod trust;
mod tx;
mod ui;
mod upd;
mod web;

use std::thread;

use esp_idf_svc::hal::peripherals::Peripherals;
use nota_core::params::P_HOLD;
use nota_core::update::image::Descriptor;
use nota_platform::crashcap;
use nota_platform::image_desc;
use nota_platform::power;
use nota_platform::settings::PlatformSettings;
use nota_platform::wifi::Radio;
use nota_platform::{logging, sysinfo};

use crate::runtime::Start;
use crate::ui::PanelPins;

fn main() {
    // First statement: the battery latch must be asserted within the key-press time.
    let pins = power::claim_pins_after_boot();
    #[cfg(feature = "fieldlog")]
    nota_platform::fieldlog::stage(nota_core::fieldlog::Stage::Main);
    // Before anything sets the system time from the clock chip: the timer wake's drift.
    #[cfg(feature = "fieldlog")]
    nota_platform::fieldlog::note_system_time_at_start();
    logging::init();
    crashcap::install(env!("CARGO_PKG_VERSION"));
    nota_core::pause::install(nota_platform::wdt::pass_point);
    if let Err(e) = pins {
        log::error!("pins not claimed after boot: {e}");
    }
    // The wake gate: a lone press goes back to sleep from here, with nothing else
    // started; the NVS is opened only if A is held long enough to need its P_HOLD.
    let mut settings = PlatformSettings::new();
    let gate = boot::wake_gate(&mut settings);
    #[cfg(feature = "fieldlog")]
    nota_platform::fieldlog::stage(nota_core::fieldlog::Stage::Gate);
    let config = match build_config::embedded() {
        Ok(config) => config,
        Err(e) => {
            log::error!("build configuration rejected, using defaults: {e}");
            nota_core::config::BuildConfig::default()
        }
    };
    logging::apply(config.log_level());
    log::info!(
        "microNOTA {} (build {}), hold = {} ms",
        env!("CARGO_PKG_VERSION"),
        env!("NOTA_BUILD"),
        P_HOLD.get()
    );
    match Descriptor::parse(image_desc::bytes()) {
        Ok(d) => log::info!("image: {:?}, data generation {}", d.kind, d.data_gen),
        Err(e) => log::error!("image descriptor unreadable: {e:?}"),
    }
    #[cfg(feature = "dev-console")]
    trust::log_dev_console(&mut settings);
    if cfg!(feature = "fake-unsupported") {
        log::warn!("FAKE-UNSUPPORTED is on: the PSRAM is reported as missing (debug builds only)");
    }
    let supported = match sysinfo::check_hardware() {
        Ok(facts) => {
            log::info!(
                "hardware: flash {} B, PSRAM {} B",
                facts.flash_bytes,
                facts.psram_bytes
            );
            true
        }
        Err(unsupported) => {
            // The application shows the "unsupported hardware" screen.
            log::error!("{unsupported}");
            false
        }
    };
    log::info!("build configuration: {config:?}");
    let peripherals = match Peripherals::take() {
        Ok(peripherals) => peripherals,
        Err(e) => {
            log::error!("peripherals not available: {e}");
            idle();
        }
    };
    let reset_code = reset::requested(&mut settings);
    #[cfg(feature = "fieldlog")]
    nota_platform::fieldlog::stage(nota_core::fieldlog::Stage::Nvs);
    if let Some(code) = reset_code {
        let pins = peripherals.pins;
        reset::run(
            settings,
            code,
            PanelPins {
                spi: peripherals.spi2,
                sclk: pins.gpio12,
                mosi: pins.gpio13,
                cs: pins.gpio11,
                busy: pins.gpio8,
            },
        );
    }
    #[cfg(feature = "dev-prefill")]
    {
        let done = nota_core::config::prefill(&config, &mut settings);
        log::info!(
            "dev-prefill: network {:?}, zone {:?}, key {:?}",
            done.network,
            done.zone,
            done.key
        );
    }
    let boot = match boot::run(&mut settings, gate) {
        Ok(boot) => boot,
        Err(e) => {
            log::error!("boot sequence failed: {e}");
            idle();
        }
    };
    #[cfg(feature = "fieldlog")]
    nota_platform::fieldlog::stage(nota_core::fieldlog::Stage::BootRun);
    // The clock is set and the settings are open: what the last run's crash left in RTC memory is kept now.
    crashcap::save_previous(&mut settings);
    for line in boot.report.lines() {
        log::info!("{line}");
    }
    #[cfg(feature = "trace")]
    trace_settings(&mut settings);
    #[cfg(feature = "telemetry-timer-wake")]
    {
        use nota_core::{Power, WakeReason};
        if boot
            .power
            .as_ref()
            .is_some_and(|power| power.wake_reason() == WakeReason::Timer)
        {
            telemetry::standby_wake(boot);
        }
    }
    let tz = boot.tz;
    let pins = peripherals.pins;
    let started = runtime::start(Start {
        boot,
        settings,
        radio: Radio::new(peripherals.modem),
        ntp_servers: config.ntp_servers().to_vec(),
        tx_url: config.tx_service_url().map(str::to_string),
        #[cfg(feature = "fake-service")]
        conn_stale: config.conn_stale(),
        #[cfg(not(feature = "fake-service"))]
        conn_stale: None,
        #[cfg(feature = "fake-service")]
        conn_forwarding: connectors_stand_in(&config),
        #[cfg(not(feature = "fake-service"))]
        conn_forwarding: None,
        tz,
        supported,
        panel: PanelPins {
            spi: peripherals.spi2,
            sclk: pins.gpio12,
            mosi: pins.gpio13,
            cs: pins.gpio11,
            busy: pins.gpio8,
        },
        b: pins.gpio0,
        a: pins.gpio18,
    });
    match started {
        Ok(()) => {
            #[cfg(feature = "fieldlog")]
            nota_platform::fieldlog::own_stack(nota_core::fieldlog::Thread::Main);
            let memory = sysinfo::memory();
            log::info!(
                "runtime started: heap free {} B, lowest ever {} B, main stack never below {} B free",
                memory.internal_free,
                memory.internal_min_free,
                sysinfo::current_task().stack_min_free
            );
        }
        Err(e) => log::error!("runtime not started: {e}"),
    }
    // `main` could return and free its 8 KiB stack; parking is the form that cannot go
    // wrong until a device run shows that returning is harmless (no wake-up either way).
    idle();
}

/// One line with every stored setting, to compare two boots; the
/// networks only as a count, never a name or a password.
#[cfg(feature = "trace")]
fn trace_settings(settings: &mut PlatformSettings) {
    use nota_core::ports::Settings;
    log::info!(
        "settings: volume {:?}, ui {:?}, zone {:?}, networks {:?}, sync failure {:?}",
        settings.volume(),
        settings.ui_settings(),
        settings.zone().map(|zone| zone.map(|z| z.to_string())),
        settings.networks().map(|n| n.len()),
        settings.last_sync_failure()
    );
}

fn idle() -> ! {
    loop {
        thread::park();
    }
}

/// A `fake-service` build points Microsoft's and Google's sign-in, token, revoke and API hosts at the LAN stand-in named by `tx_service_url` and
/// `conn_browser_port` (once, before any order), and returns the address of the stand-in's copy of the forwarding page for the
/// sign-in to return to. A configuration without both leaves the providers' own hosts.
#[cfg(feature = "fake-service")]
fn connectors_stand_in(config: &nota_core::config::BuildConfig) -> Option<String> {
    let (url, port) = (config.tx_service_url()?, config.conn_browser_port()?);
    let (stand_in, forwarding) =
        nota_core::connect::endpoints::StandIn::from_service_url(url, port)?;
    if !nota_core::connect::endpoints::use_stand_in(stand_in) {
        return None;
    }
    log::info!("connectors: Microsoft's and Google's hosts are the LAN stand-in (developer build)");
    Some(forwarding)
}

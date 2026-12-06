// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `improv` thread: answers the Improv Wi-Fi
//! serial protocol on the USB console while the first setup is not reached.
//!
//! It exists only on a device whose `setup.done` is not set and whose password and zone are not
//! both set; it feeds `nota_core::improv::serve` from the USB-Serial/JTAG driver and ends, giving
//! the console back, when `setup::reached` says so (the page may finish the setup while it waits:
//! the facts are read again at every pass, with a handle of its own on the settings). A join goes
//! to the `net` thread (`Net::provision`); the network is saved through the application after it
//! worked, so a failed join keeps nothing. The thread reads the console and waits: no timer but
//! the port's own read deadline (`READ_WAIT`), and only while the device is awake in its first
//! setup. Nothing here logs a network name, a password or the bytes of a frame.

use std::time::Duration;

use nota_core::improv::{self, Console, Session, Setup, CHUNK};
use nota_core::params::P_HOSTNAME;
use nota_core::ports::Settings;
use nota_core::settings::NetworkInput;
use nota_core::setup::{self, Facts};
use nota_platform::settings::PlatformSettings;
use nota_platform::sysinfo;
use nota_platform::usjserial::Port;

use crate::net::Net;
use crate::runtime::{spawn_thread, RuntimeError};
use crate::web::Web;

const THREAD_NAME: &std::ffi::CStr = c"improv";
/// Below every thread that does work; the reader mostly waits in the driver.
const THREAD_PRIORITY: u8 = 2;
/// Internal RAM, as the thread reads the settings (NVS) from its own stack. Not measured yet: the
/// thread logs its margin when it ends.
const THREAD_STACK: usize = 8 * 1024;
/// The port's read deadline, and so the longest the end of the setup waits to be noticed.
const READ_WAIT: Duration = Duration::from_secs(2);

struct Usb(Port);

impl Console for Usb {
    fn read(&mut self, buf: &mut [u8; CHUNK]) -> usize {
        self.0.read(buf, READ_WAIT)
    }

    fn write(&mut self, bytes: &[u8]) {
        self.0.write(bytes);
    }
}

/// What the loop asks of the device: the settings, the radio and the application.
struct Device {
    settings: PlatformSettings,
    net: Net,
    web: Web,
}

impl Setup for Device {
    /// A value that cannot be read counts as not set; the page writes the mark again. Password
    /// and zone without the mark (set by another path than the page's last step) get it here, once
    /// (`setup::to_store`), so clearing a forgotten password later does not wake this reader.
    fn facts(&mut self) -> Facts {
        let done = self.settings.setup_done().unwrap_or(false);
        if done {
            return Facts {
                done,
                ..Facts::default()
            };
        }
        let mut facts = Facts {
            password: matches!(self.settings.password(), Ok(Some(_))),
            zone: matches!(self.settings.zone(), Ok(Some(_))),
            ..Facts::default()
        };
        if setup::to_store(&facts) {
            match self.settings.set_setup_done() {
                Ok(()) => facts.done = true,
                Err(e) => log::error!("improv: setup.done not stored: {e}"),
            }
        }
        facts
    }

    fn join(&mut self, network: NetworkInput) -> Option<String> {
        let ip = match self.net.provision(network.clone()) {
            Ok(ip) => ip,
            Err(e) => {
                log::warn!("improv: join failed: {e}");
                return None;
            }
        };
        if !self.web.save_joined(network) {
            log::warn!("improv: the joined network was not saved");
            return None;
        }
        log::info!("improv: joined and saved");
        Some(format!("http://{ip}/"))
    }
}

/// Starts the reader unless the first setup is reached already (or the settings cannot give a
/// second handle). The thread opens the console driver itself and drops it when it ends. Whether
/// it started: only without it is the console's interrupt free for the USB drive's watch.
pub fn spawn(settings: &PlatformSettings, net: Net, web: Web) -> Result<bool, RuntimeError> {
    let Some(settings) = settings.sibling() else {
        log::warn!("improv: no settings handle, the reader does not start");
        return Ok(false);
    };
    let mut device = Device { settings, net, web };
    if setup::reached(&device.facts()) {
        return Ok(false);
    }
    spawn_thread(THREAD_NAME, THREAD_PRIORITY, THREAD_STACK, move || {
        run(&mut device);
    })?;
    Ok(true)
}

fn run(device: &mut Device) {
    let port = match Port::open() {
        Ok(port) => port,
        Err(e) => return log::error!("improv: console driver not installed: {e}"),
    };
    log::info!("improv: reader started");
    let mut session = Session::new(env!("CARGO_PKG_VERSION"), P_HOSTNAME);
    improv::serve(&mut session, &mut Usb(port), device);
    log::info!(
        "improv: first setup reached, reader ends, stack never below {} B free",
        sysinfo::current_task().stack_min_free
    );
}

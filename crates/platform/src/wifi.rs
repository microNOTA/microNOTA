// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Wi-Fi radio of the time sync, setup mode and web mode.
//!
//! [`Radio`] owns the modem token and at most one driver at a time. A *station* run scans once,
//! tries the saved networks the scan found, strongest first, and everything (scan and attempts)
//! ends at one deadline of our own: the event loop's own waits restart their timeout at every
//! event. A *hotspot* run starts `NOTA-XXXX` with a fresh password drawn from
//! `esp_random` after the radio is on (the generator is only a true one then), WPA2/WPA3,
//! `P_AP_CLIENTS` devices, the address `K_AP_ADDR`, and no route to any other network.
//! [`Radio::both`] joins a saved network next to a running hotspot (setup join: the
//! access point follows the station's channel) and [`Radio::close_hotspot`] ends the access
//! point and keeps the station. [`Radio::stop`] de-initializes everything and reports what is
//! left.
//!
//! Network names and passwords go to the driver and nowhere else: not into the log, not into a
//! report, not into `Debug`. Only counts, signal strengths and times are logged.

use std::fmt;
use std::net::Ipv4Addr;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use esp_idf_svc::eventloop::{EspSubscription, EspSystemEventLoop, System};
use esp_idf_svc::hal::modem::{Modem, WifiModem};
use esp_idf_svc::ipv4::{
    ClientConfiguration as IpClient, Configuration as IpConfiguration, DHCPClientSettings, Mask,
    RouterConfiguration, Subnet,
};
use esp_idf_svc::netif::{EspNetif, IpEvent, NetifConfiguration};
use esp_idf_svc::sys::{self, EspError};
use esp_idf_svc::wifi::{
    AccessPointConfiguration, AuthMethod, BlockingWifi, ClientConfiguration, Configuration,
    EspWifi, WifiDriver, WifiEvent,
};
use nota_core::params::{K_AP_ADDR, P_AP_CLIENTS, P_HOSTNAME};
use nota_core::settings::{Network, Networks, Seen, Sighting, Ssid};
use nota_core::web::{ap_name, ap_password, ApInfo, JoinError};

use crate::radio;

/// The channel of a hotspot that has no station to follow.
const AP_CHANNEL: u8 = 6;
/// How long the access point may take to report that it started.
const AP_START_WAIT: Duration = Duration::from_secs(3);
/// Settling time between two attempts, for the events of the one before.
const ATTEMPT_GAP: Duration = Duration::from_millis(50);

/// Disconnect reasons of the driver that tell a wrong password from the rest (`wifi_err_reason_t`).
const REASON_AUTH_EXPIRE: u16 = 2;
const REASON_4WAY_HANDSHAKE_TIMEOUT: u16 = 15;
const REASON_NO_AP_FOUND: u16 = 201;
const REASON_AUTH_FAIL: u16 = 202;
const REASON_HANDSHAKE_TIMEOUT: u16 = 204;

/// A radio call failed (the text is an `esp_err_t` name, never a credential).
#[derive(Debug)]
pub enum RadioError {
    /// No driver after it was created (cannot happen under the `Radio` lock).
    Busy,
    Esp(EspError),
    /// The hotspot did not report that it started.
    ApNotStarted,
    /// A call that needs the hotspot found none.
    NoHotspot,
}

impl fmt::Display for RadioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RadioError::Busy => f.write_str("the radio has no driver"),
            RadioError::Esp(e) => write!(f, "radio call failed: {e}"),
            RadioError::ApNotStarted => f.write_str("the hotspot did not report that it started"),
            RadioError::NoHotspot => f.write_str("no hotspot is running"),
        }
    }
}

impl From<EspError> for RadioError {
    fn from(e: EspError) -> RadioError {
        RadioError::Esp(e)
    }
}

/// The Wi-Fi power-save modes the device uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerSave {
    None,
    MinModem,
    MaxModem,
}

impl PowerSave {
    fn raw(self) -> sys::wifi_ps_type_t {
        match self {
            PowerSave::None => sys::wifi_ps_type_t_WIFI_PS_NONE,
            PowerSave::MinModem => sys::wifi_ps_type_t_WIFI_PS_MIN_MODEM,
            PowerSave::MaxModem => sys::wifi_ps_type_t_WIFI_PS_MAX_MODEM,
        }
    }

    /// The word the field log and the probe's query use.
    pub const fn name(self) -> &'static str {
        match self {
            PowerSave::None => "none",
            PowerSave::MinModem => "min",
            PowerSave::MaxModem => "max",
        }
    }

    pub fn from_name(name: &str) -> Option<PowerSave> {
        [PowerSave::None, PowerSave::MinModem, PowerSave::MaxModem]
            .into_iter()
            .find(|mode| mode.name() == name)
    }

    fn from_raw(raw: sys::wifi_ps_type_t) -> Option<PowerSave> {
        match raw {
            sys::wifi_ps_type_t_WIFI_PS_NONE => Some(PowerSave::None),
            sys::wifi_ps_type_t_WIFI_PS_MIN_MODEM => Some(PowerSave::MinModem),
            sys::wifi_ps_type_t_WIFI_PS_MAX_MODEM => Some(PowerSave::MaxModem),
            _ => None,
        }
    }
}

/// How one attempt to join a network ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptEnd {
    Joined,
    /// The driver gave up with this disconnect reason; `wrong_password` is our reading of it.
    Refused {
        reason: u16,
        wrong_password: bool,
    },
    /// Associated, but no address came before the deadline.
    NoAddress,
    /// The deadline ran out first.
    Timeout,
}

/// One saved network that the scan found and that was tried (no name: a network's name is never logged).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attempt {
    /// Position of the network among the saved ones (the field log names it by this number).
    #[cfg(feature = "fieldlog")]
    pub network: u8,
    pub rssi: i8,
    pub channel: u8,
    pub took_ms: u64,
    pub end: AttemptEnd,
}

/// What a station run measured.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JoinReport {
    pub driver_ms: u64,
    pub scan_ms: u64,
    /// Access points the scan returned.
    pub scanned: usize,
    /// Saved networks among them.
    pub saved_found: usize,
    pub attempts: Vec<Attempt>,
    pub total_ms: u64,
}

/// A station run that ended with an address.
#[derive(Debug, Clone)]
pub struct Joined {
    pub ssid: Ssid,
    pub ip: Ipv4Addr,
    pub report: JoinReport,
}

/// A station run that did not (the caller starts the hotspot).
#[derive(Debug)]
pub struct JoinFailure {
    pub error: JoinError,
    pub report: JoinReport,
    /// The `esp_err_t` text when a radio call failed.
    pub detail: Option<String>,
}

/// What is left after [`Radio::stop`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Teardown {
    pub took_ms: u64,
    pub wifi_initialized: bool,
    pub netifs: usize,
    pub notes: Vec<String>,
}

/// What the event handlers have seen. Waits are on the condition variable with the real
/// deadline, never on the event loop's own waits.
#[derive(Default)]
struct Link {
    connected: bool,
    address: bool,
    /// The reason of the first disconnect since the last [`Link::reset`].
    disconnect: Option<u16>,
    ap_started: bool,
}

impl Link {
    fn reset(&mut self) {
        self.connected = false;
        self.address = false;
        self.disconnect = None;
    }
}

type Shared = Arc<(Mutex<Link>, Condvar)>;

struct Driver {
    wifi: BlockingWifi<EspWifi<'static>>,
    /// The access point's configuration while the hotspot runs; the station runs next to it
    /// when it is set again unchanged (esp-idf-svc skips an unchanged access point, so the
    /// phones on it are not disturbed).
    ap: Option<AccessPointConfiguration>,
    shared: Shared,
    // Dropped after `wifi` so that no event arrives at a handler that is gone.
    _wifi_events: EspSubscription<'static, System>,
    _ip_events: EspSubscription<'static, System>,
}

/// Called from the system event loop when the link changed: the station connected or lost its
/// connection or address, or a device joined or left the hotspot. It must not block.
pub type LinkNotifier = Arc<dyn Fn() + Send + Sync>;

pub struct Radio {
    /// Kept so that no second driver can be created from the same token.
    _modem: Modem<'static>,
    driver: Option<Driver>,
    notifier: Option<LinkNotifier>,
}

impl Radio {
    /// Keeps the modem token; starts nothing.
    pub fn new(modem: Modem<'static>) -> Radio {
        Radio {
            _modem: modem,
            driver: None,
            notifier: None,
        }
    }

    /// Tells `notifier` about every link change of the drivers started later, so the owner waits
    /// on its own channel instead of polling.
    pub fn set_notifier(&mut self, notifier: LinkNotifier) {
        self.notifier = Some(notifier);
    }

    /// Whether the station is associated (it may not have an address yet).
    pub fn station_connected(&self) -> bool {
        self.driver
            .as_ref()
            .is_some_and(|d| d.wifi.is_connected().unwrap_or(false))
    }

    /// Asks the driver to connect again with the station configuration of the last join (the
    /// driver does not do it by itself). Errors mean a connect is under way already.
    pub fn reconnect(&mut self) {
        if let Some(driver) = self.driver.as_mut() {
            if let Err(e) = driver.wifi.wifi_mut().connect() {
                log::debug!("wifi: reconnect not started: {e}");
            }
        }
    }

    /// Whether a driver exists (a station or a hotspot run is on).
    pub fn is_running(&self) -> bool {
        self.driver.is_some()
    }

    /// One scan, then the saved networks that were found, strongest first, until one has an
    /// address; all of it before `deadline`. On success the power-save mode
    /// is `MIN_MODEM`. The driver stays up either way: the caller starts the
    /// hotspot on failure or calls [`Radio::stop`].
    pub fn station(
        &mut self,
        networks: &Networks,
        deadline: Instant,
    ) -> Result<Joined, JoinFailure> {
        let started = Instant::now();
        let mut report = JoinReport::default();
        let outcome = self.join(networks, deadline, &mut report);
        finish(started, report, outcome)
    }

    /// The setup join: a station next to the running hotspot, same scan and order
    /// as [`Radio::station`]. On success the access point has moved to the station's channel
    /// (one radio, one channel) and stays up until [`Radio::close_hotspot`]. On failure the
    /// hotspot is as it was before: access point only, same name and password (the
    /// setup screen stays).
    pub fn both(&mut self, networks: &Networks, deadline: Instant) -> Result<Joined, JoinFailure> {
        let started = Instant::now();
        let mut report = JoinReport::default();
        let outcome = self.join_beside_hotspot(networks, deadline, &mut report);
        finish(started, report, outcome)
    }

    /// The hotspot ends and the station stays (`K_AP_LINGER` after a setup join is over). Does
    /// nothing when no hotspot runs.
    pub fn close_hotspot(&mut self) -> Result<(), RadioError> {
        let driver = self.driver.as_mut().ok_or(RadioError::Busy)?;
        if driver.ap.take().is_none() {
            return Ok(());
        }
        set_mode(sys::wifi_mode_t_WIFI_MODE_STA)?;
        Ok(())
    }

    /// Whether a hotspot is up.
    pub fn hotspot_open(&self) -> bool {
        self.driver.as_ref().is_some_and(|d| d.ap.is_some())
    }

    /// The station's address while it is connected and has one.
    pub fn station_ip(&self) -> Option<Ipv4Addr> {
        let driver = self.driver.as_ref()?;
        if !driver.wifi.is_connected().ok()? {
            return None;
        }
        let ip = driver.wifi.wifi().sta_netif().get_ip_info().ok()?.ip;
        (!ip.is_unspecified()).then_some(ip)
    }

    fn join(
        &mut self,
        networks: &Networks,
        deadline: Instant,
        report: &mut JoinReport,
    ) -> Result<(Ssid, Ipv4Addr), (JoinError, Option<String>)> {
        let step = Instant::now();
        self.start_driver().map_err(failed)?;
        let driver = self
            .driver
            .as_mut()
            .ok_or_else(|| failed(RadioError::Busy))?;
        driver
            .wifi
            .set_configuration(&Configuration::Client(ClientConfiguration::default()))
            .map_err(|e| failed(RadioError::Esp(e)))?;
        driver
            .wifi
            .start()
            .map_err(|e| failed(RadioError::Esp(e)))?;
        report.driver_ms = elapsed_ms(step);
        driver.run_station(networks, deadline, report)
    }

    fn join_beside_hotspot(
        &mut self,
        networks: &Networks,
        deadline: Instant,
        report: &mut JoinReport,
    ) -> Result<(Ssid, Ipv4Addr), (JoinError, Option<String>)> {
        let step = Instant::now();
        let driver = self
            .driver
            .as_mut()
            .filter(|d| d.ap.is_some())
            .ok_or_else(|| failed(RadioError::NoHotspot))?;
        driver
            .set_station(ClientConfiguration::default())
            .map_err(failed)?;
        report.driver_ms = elapsed_ms(step);
        let outcome = driver.run_station(networks, deadline, report);
        if outcome.is_err() {
            // Back to the access point alone, so that the setup screen's hotspot is as it was.
            let _ = driver.wifi.wifi_mut().disconnect();
            if let Err(e) = set_mode(sys::wifi_mode_t_WIFI_MODE_AP) {
                log::warn!("wifi: hotspot not restored after a failed join: {e}");
            }
        }
        outcome
    }

    /// The hotspot: `NOTA-XXXX`, a new random password, WPA2/WPA3, `K_AP_ADDR`.
    /// The password is in the returned [`ApInfo`] (a `Secret`) and nowhere else.
    pub fn hotspot(&mut self) -> Result<ApInfo, RadioError> {
        self.start_driver()?;
        let driver = self.driver.as_mut().ok_or(RadioError::Busy)?;
        // The radio runs once the station side has started; only then is `esp_random` a true
        // random source.
        driver
            .wifi
            .set_configuration(&Configuration::Client(ClientConfiguration::default()))?;
        driver.wifi.start()?;
        let mac = driver.wifi.wifi().sta_netif().get_mac()?;
        let pass = ap_password(random);
        let ssid = ap_name(mac);
        lock(&driver.shared).ap_started = false;
        // esp-idf-svc prints the whole access point configuration, password included, at debug
        // level (dev builds only; release builds compile debug out): keep it off the console.
        let ap = AccessPointConfiguration {
            ssid: ssid.as_str().try_into().map_err(|_| invalid())?,
            password: pass.expose().as_str().try_into().map_err(|_| invalid())?,
            auth_method: AuthMethod::WPA2WPA3Personal,
            channel: AP_CHANNEL,
            max_connections: u16::from(P_AP_CLIENTS),
            ..Default::default()
        };
        let quiet = QuietLog::new();
        let stored = driver
            .wifi
            .set_configuration(&Configuration::AccessPoint(ap))
            .and_then(|()| driver.wifi.get_configuration());
        drop(quiet);
        // Keep the driver's own reading (it leaves out the protocol set): handed back unchanged
        // it compares equal, so a later station configuration does not touch the access point.
        match stored? {
            Configuration::AccessPoint(ap) => driver.ap = Some(ap),
            _ => return Err(RadioError::NoHotspot),
        }
        driver.wait_ap_started()?;
        let addr = driver.wifi.wifi().ap_netif().get_ip_info()?.ip;
        Ok(ApInfo { ssid, pass, addr })
    }

    /// Devices joined to the hotspot now.
    pub fn ap_stations(&self) -> u8 {
        ap_station_count()
    }

    /// Everything down: association, driver, network interfaces, event handlers.
    /// Safe to call when nothing runs.
    pub fn stop(&mut self) -> Teardown {
        let started = Instant::now();
        let mut notes = Vec::new();
        if let Some(mut driver) = self.driver.take() {
            if let Err(e) = driver.wifi.disconnect() {
                notes.push(format!("disconnect: {e}"));
            }
            if let Err(e) = driver.wifi.stop() {
                notes.push(format!("stop: {e}"));
            }
            drop(driver);
        }
        Teardown {
            took_ms: elapsed_ms(started),
            wifi_initialized: radio::wifi_initialized(),
            netifs: radio::netif_count(),
            notes,
        }
    }

    fn start_driver(&mut self) -> Result<(), RadioError> {
        // A failed station run leaves its driver up for the caller (the hotspot is
        // the next run); every run starts from a clean driver.
        if self.driver.is_some() {
            let left = self.stop();
            log::info!(
                "wifi: earlier driver torn down first ({} ms, wifi_initialized={})",
                left.took_ms,
                left.wifi_initialized
            );
        }
        let sysloop = EspSystemEventLoop::take()?;
        let shared: Shared = Arc::default();
        let wifi_state = Arc::clone(&shared);
        let wifi_notify = self.notifier.clone();
        let wifi_events = sysloop.subscribe::<WifiEvent, _>(move |event| {
            let mut link = lock(&wifi_state);
            match event {
                WifiEvent::StaConnected(_) => link.connected = true,
                WifiEvent::StaDisconnected(info) => {
                    link.connected = false;
                    link.address = false;
                    link.disconnect.get_or_insert(info.reason());
                }
                WifiEvent::ApStarted => link.ap_started = true,
                WifiEvent::ApStopped => link.ap_started = false,
                WifiEvent::ApStaConnected(_) | WifiEvent::ApStaDisconnected(_) => {}
                _ => return,
            }
            drop(link);
            wifi_state.1.notify_all();
            if let Some(notify) = &wifi_notify {
                notify();
            }
        })?;
        let ip_state = Arc::clone(&shared);
        let ip_notify = self.notifier.clone();
        let ip_events = sysloop.subscribe::<IpEvent, _>(move |event| {
            if let IpEvent::DhcpIpAssigned(_) = event {
                lock(&ip_state).address = true;
                ip_state.1.notify_all();
                if let Some(notify) = &ip_notify {
                    notify();
                }
            }
        })?;
        // SAFETY: `Radio` owns the only modem token and keeps at most one driver (`self.driver`
        // is `None` here), so at most one Wi-Fi driver is built from this handle at a time.
        let modem = unsafe { WifiModem::steal() };
        let driver = WifiDriver::new(modem, sysloop.clone(), None)?;
        crate::radio::note_started();
        let wifi = EspWifi::wrap_all(driver, station_netif()?, access_point_netif()?)?;
        self.driver = Some(Driver {
            wifi: BlockingWifi::wrap(wifi, sysloop)?,
            ap: None,
            shared,
            _wifi_events: wifi_events,
            _ip_events: ip_events,
        });
        Ok(())
    }
}

impl Driver {
    /// Sets the station side. With a hotspot up the access point is passed along unchanged, so
    /// the mode is access point plus station and the access point is not restarted.
    fn set_station(&mut self, client: ClientConfiguration) -> Result<(), RadioError> {
        let configuration = match &self.ap {
            Some(ap) => Configuration::Mixed(client, ap.clone()),
            None => Configuration::Client(client),
        };
        // The driver's debug lines print the whole configuration, passwords included.
        let quiet = QuietLog::new();
        let set = self.wifi.set_configuration(&configuration);
        drop(quiet);
        Ok(set?)
    }

    /// One scan, then the saved networks that were found, strongest first, until one has an
    /// address (the driver is started and in a mode with a station).
    fn run_station(
        &mut self,
        networks: &Networks,
        deadline: Instant,
        report: &mut JoinReport,
    ) -> Result<(Ssid, Ipv4Addr), (JoinError, Option<String>)> {
        let step = Instant::now();
        let found = self.wifi.scan().map_err(|e| failed(RadioError::Esp(e)))?;
        report.scan_ms = elapsed_ms(step);
        report.scanned = found.len();
        let scan: Vec<Seen<'_>> = found
            .iter()
            .map(|ap| Seen {
                ssid: ap.ssid.as_str(),
                bssid: ap.bssid,
                channel: ap.channel,
                rssi: ap.signal_strength,
            })
            .collect();
        let sightings = networks.sightings(&scan);
        report.saved_found = sightings.len();
        if sightings.is_empty() {
            return Err((JoinError::NotFound, None));
        }
        let mut first_error = None;
        for candidate in sightings {
            let Some(network) = networks.at(candidate.network) else {
                continue;
            };
            if Instant::now() >= deadline {
                first_error.get_or_insert(JoinError::Timeout);
                break;
            }
            let attempt = self
                .attempt(network, &candidate, deadline)
                .map_err(failed)?;
            report.attempts.push(attempt);
            match attempt.end {
                AttemptEnd::Joined => {
                    let ip = self
                        .wifi
                        .wifi()
                        .sta_netif()
                        .get_ip_info()
                        .map_err(|e| failed(RadioError::Esp(e)))?
                        .ip;
                    if let Err(e) = set_power_save(PowerSave::MinModem) {
                        log::warn!("power save not set: {e}");
                    }
                    return Ok((network.ssid.clone(), ip));
                }
                end => {
                    first_error.get_or_insert(join_error(end));
                }
            }
        }
        Err((first_error.unwrap_or(JoinError::Failed), None))
    }

    /// One try at one network: connect, then wait for an address, the driver's refusal or the
    /// deadline.
    fn attempt(
        &mut self,
        network: &Network,
        candidate: &Sighting,
        deadline: Instant,
    ) -> Result<Attempt, RadioError> {
        let started = Instant::now();
        // A refused earlier attempt may still deliver its events: let them pass, then forget them.
        let _ = self.wifi.wifi_mut().disconnect();
        std::thread::sleep(ATTEMPT_GAP);
        let pass = network.pass.expose();
        self.set_station(ClientConfiguration {
            ssid: network.ssid.as_str().try_into().map_err(|_| invalid())?,
            bssid: Some(candidate.bssid),
            password: pass.try_into().map_err(|_| invalid())?,
            // A saved password never joins an open network (an imitation of the real one).
            auth_method: if pass.is_empty() {
                AuthMethod::None
            } else {
                AuthMethod::WPA2Personal
            },
            channel: Some(candidate.channel),
            ..Default::default()
        })?;
        lock(&self.shared).reset();
        self.wifi.wifi_mut().connect()?;
        let end = self.wait_link(deadline);
        Ok(Attempt {
            #[cfg(feature = "fieldlog")]
            network: u8::try_from(candidate.network).unwrap_or(u8::MAX),
            rssi: candidate.rssi,
            channel: candidate.channel,
            took_ms: elapsed_ms(started),
            end,
        })
    }

    fn wait_link(&self, deadline: Instant) -> AttemptEnd {
        let (_, condvar) = &*self.shared;
        let mut link = lock(&self.shared);
        loop {
            if link.address {
                return AttemptEnd::Joined;
            }
            if let Some(reason) = link.disconnect {
                return AttemptEnd::Refused {
                    reason,
                    wrong_password: is_wrong_password(reason),
                };
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return if link.connected {
                    AttemptEnd::NoAddress
                } else {
                    AttemptEnd::Timeout
                };
            }
            link = condvar
                .wait_timeout(link, left)
                .map(|(guard, _)| guard)
                .unwrap_or_else(|poisoned| poisoned.into_inner().0);
        }
    }

    fn wait_ap_started(&self) -> Result<(), RadioError> {
        let (_, condvar) = &*self.shared;
        let deadline = Instant::now() + AP_START_WAIT;
        let mut link = lock(&self.shared);
        while !link.ap_started {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(RadioError::ApNotStarted);
            }
            link = condvar
                .wait_timeout(link, left)
                .map(|(guard, _)| guard)
                .unwrap_or_else(|poisoned| poisoned.into_inner().0);
        }
        Ok(())
    }
}

/// Lowers the `log` maximum to warnings while it lives, so that a library's debug line with a
/// secret in it is not printed. The maximum is global: other threads' info lines
/// are lost for the few milliseconds of the call.
struct QuietLog(log::LevelFilter);

impl QuietLog {
    fn new() -> QuietLog {
        let before = log::max_level();
        log::set_max_level(before.min(log::LevelFilter::Warn));
        QuietLog(before)
    }
}

impl Drop for QuietLog {
    fn drop(&mut self) {
        log::set_max_level(self.0);
    }
}

fn is_wrong_password(reason: u16) -> bool {
    matches!(
        reason,
        REASON_AUTH_EXPIRE
            | REASON_4WAY_HANDSHAKE_TIMEOUT
            | REASON_AUTH_FAIL
            | REASON_HANDSHAKE_TIMEOUT
    )
}

/// The error an attempt that did not join stands for.
pub fn join_error(end: AttemptEnd) -> JoinError {
    match end {
        AttemptEnd::Joined => JoinError::Failed,
        AttemptEnd::Refused {
            wrong_password: true,
            ..
        } => JoinError::WrongPassword,
        AttemptEnd::Refused {
            reason: REASON_NO_AP_FOUND,
            ..
        } => JoinError::NotFound,
        AttemptEnd::Refused { .. } => JoinError::Failed,
        AttemptEnd::NoAddress => JoinError::NoAddress,
        AttemptEnd::Timeout => JoinError::Timeout,
    }
}

/// The station side, with the host name `P_HOSTNAME` for DHCP.
fn station_netif() -> Result<EspNetif, EspError> {
    let hostname = P_HOSTNAME.try_into().map_err(|_| invalid())?;
    EspNetif::new_with_conf(&NetifConfiguration {
        ip_configuration: Some(IpConfiguration::Client(IpClient::DHCP(
            DHCPClientSettings {
                hostname: Some(hostname),
            },
        ))),
        ..NetifConfiguration::wifi_default_client()
    })
}

/// The access point side at `K_AP_ADDR` with a DHCP server that names the device as the name
/// server (the captive portal) and no forwarding (esp-idf-svc would use
/// 192.168.71.1).
fn access_point_netif() -> Result<EspNetif, EspError> {
    EspNetif::new_with_conf(&NetifConfiguration {
        ip_configuration: Some(IpConfiguration::Router(RouterConfiguration {
            subnet: Subnet {
                gateway: K_AP_ADDR,
                mask: Mask(24),
            },
            dhcp_enabled: true,
            dns: Some(K_AP_ADDR),
            secondary_dns: None,
        })),
        ..NetifConfiguration::wifi_default_router()
    })
}

type JoinOutcome = Result<(Ssid, Ipv4Addr), (JoinError, Option<String>)>;

fn failed(e: RadioError) -> (JoinError, Option<String>) {
    (JoinError::Failed, Some(e.to_string()))
}

fn finish(
    started: Instant,
    mut report: JoinReport,
    outcome: JoinOutcome,
) -> Result<Joined, JoinFailure> {
    report.total_ms = elapsed_ms(started);
    match outcome {
        Ok((ssid, ip)) => Ok(Joined { ssid, ip, report }),
        Err((error, detail)) => Err(JoinFailure {
            error,
            report,
            detail,
        }),
    }
}

/// Changes only the mode; the stored station and access point configurations stay.
fn set_mode(mode: sys::wifi_mode_t) -> Result<(), EspError> {
    // SAFETY: the call only stores a mode in the driver, or reports `ESP_ERR_WIFI_NOT_INIT`.
    sys::esp!(unsafe { sys::esp_wifi_set_mode(mode) })
}

/// Devices joined to the hotspot now (0 when it is not running).
pub fn ap_station_count() -> u8 {
    let mut list = sys::wifi_sta_list_t::default();
    // SAFETY: `list` is a valid out-pointer for the call; the call only reads driver state and
    // reports an error code when the access point is not running.
    let code = unsafe { sys::esp_wifi_ap_get_sta_list(&mut list) };
    if code == sys::ESP_OK {
        u8::try_from(list.num).unwrap_or(u8::MAX)
    } else {
        0
    }
}

/// The station MAC address, read from the chip's base address (no driver needed): the unique part
/// of the hotspot name and of the fallback name on the home network.
pub fn station_mac() -> Result<[u8; 6], EspError> {
    let mut mac = [0u8; 6];
    // SAFETY: `mac` is the 6 bytes the call writes.
    sys::esp!(unsafe {
        sys::esp_read_mac(mac.as_mut_ptr(), sys::esp_mac_type_t_ESP_MAC_WIFI_STA)
    })?;
    Ok(mac)
}

/// Sets the power-save mode of the station.
pub fn set_power_save(mode: PowerSave) -> Result<(), EspError> {
    // SAFETY: the call only stores a mode in the driver, or reports `ESP_ERR_WIFI_NOT_INIT`.
    sys::esp!(unsafe { sys::esp_wifi_set_ps(mode.raw()) })
}

/// The power-save mode the driver reports.
pub fn power_save() -> Option<PowerSave> {
    let mut raw: sys::wifi_ps_type_t = 0;
    // SAFETY: `raw` is a valid out-pointer; the call only reads driver state.
    let code = unsafe { sys::esp_wifi_get_ps(&mut raw) };
    (code == sys::ESP_OK)
        .then(|| PowerSave::from_raw(raw))
        .flatten()
}

/// The signal of the access point the station is joined to, in dBm (the field log's upload line);
/// `None` when it is not joined.
pub fn station_rssi() -> Option<i8> {
    // SAFETY: an all-zero `wifi_ap_record_t` is a valid value of that plain C struct.
    let mut info: sys::wifi_ap_record_t = unsafe { std::mem::zeroed() };
    // SAFETY: `info` is a valid out-pointer; the call only reads driver state.
    let code = unsafe { sys::esp_wifi_sta_get_ap_info(&mut info) };
    (code == sys::ESP_OK).then_some(info.rssi)
}

fn random() -> u32 {
    // SAFETY: `esp_random` has no preconditions.
    unsafe { sys::esp_random() }
}

fn lock(shared: &Shared) -> std::sync::MutexGuard<'_, Link> {
    shared
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn invalid() -> EspError {
    EspError::from_infallible::<{ sys::ESP_ERR_INVALID_ARG }>()
}

fn elapsed_ms(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}
